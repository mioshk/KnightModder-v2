//! 夸克网盘客户端：解析分享 → 转存到自己的网盘 → 取直链 → 下载。
//!
//! 与 Python 版 `core/quark.py` 的流程保持一致（只保留在线 Mod 安装需要的那条路径）：
//! 1. 分享链接 `/s/<pwd_id>` + 提取码 → `sharepage/token` 换 stoken；
//! 2. `sharepage/detail` 递归列出分享里的文件；
//! 3. 不是自己的分享：先在网盘根目录建 `KnightModder/`，再 `sharepage/save` 转存，
//!    轮询 `task` 直到 `status == 2`（自己的分享不能转存，直接取直链下载）；
//! 4. `file/download` 取直链，流式下载到本地；
//! 5. 直链被 CDN 拒绝（403/412/429 = 登录令牌过期）时刷新 `__puus`/`ctoken` 后
//!    重新取直链再试，而不是让用户换账号。

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::backend::config;
use crate::backend::{Msg, Reporter};

const PC_UA: &str = "Mozilla/5.0 (Windows NT 10.0; WOW64) AppleWebKit/537.36 \
(KHTML, like Gecko) Chrome/94.0.4606.71 Safari/537.36 Core/1.94.225.400 QQBrowser/12.2.5544.400";
const CLIENT_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
(KHTML, like Gecko) quark-cloud-drive/2.5.56 Chrome/100.0.4896.160 Electron/18.3.5.12-a038f7b798 \
Safari/537.36 Channel/pckk_other_ch";
const DL_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
(KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36 Edg/143.0.0.0";

const CLOUD_ROOT: &str = "KnightModder";

#[derive(Clone, Debug)]
pub struct ShareFile {
    pub fid: String,
    pub name: String,
    pub size: u64,
    pub dir: bool,
    pub rel: String,
    /// 转存时需要，和 fid 一一对应
    pub token: String,
}

pub struct Quark {
    cookie: String,
    agent: ureq::Agent,
    refreshed: bool,
}

impl Quark {
    pub fn new(cookie: &str) -> Self {
        let mut builder = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout(Duration::from_secs(60));
        if let Ok(connector) = native_tls::TlsConnector::builder().build() {
            builder = builder.tls_connector(std::sync::Arc::new(connector));
        }
        // 夸克是国内服务：故意不走系统代理（与 Python 版 trust_env=False 一致），
        // 否则用户开着 Clash 但代理没起来时会把所有分享链接拖死。
        Self {
            cookie: cookie.trim().to_string(),
            agent: builder.build(),
            refreshed: false,
        }
    }

    fn base_headers(&self, req: ureq::Request) -> ureq::Request {
        req.set("user-agent", PC_UA)
            .set("origin", "https://pan.quark.cn")
            .set("referer", "https://pan.quark.cn/")
            .set("accept-language", "zh-CN,zh;q=0.9")
            .set("cookie", &self.cookie)
    }

    // ---------------- 登录态 ----------------

    pub fn login_ok(&self) -> bool {
        self.account().is_ok()
    }

    /// 账号昵称。能读到 `data.nickname` 就说明 Cookie 有效（登录弹窗与设置页共用）。
    pub fn account(&self) -> Result<String, String> {
        if self.cookie.trim().is_empty() {
            return Err("还没有保存夸克 Cookie".to_string());
        }
        let data = self.get_json("https://pan.quark.cn/account/info?fr=pc&platform=pc")?;
        if let Some(nick) = data.pointer("/data/nickname").and_then(Value::as_str) {
            if !nick.trim().is_empty() {
                return Ok(nick.to_string());
            }
        }
        if data.get("data").map(|d| !d.is_null()).unwrap_or(false) {
            return Ok("夸克用户".to_string());
        }
        Err("Cookie 无效或已过期，请重新登录".to_string())
    }

    /// 向服务端换一轮新的 `__puus` / `ctoken`。成功时把新 Cookie 写回 config.json。
    pub fn refresh_session(&mut self, persist: bool) -> bool {
        let apis = [
            "https://drive-pc.quark.cn/1/clouddrive/config?pr=ucpro&fr=pc&uc_param_str=",
            "https://pan.quark.cn/account",
        ];
        let mut updated: Vec<(String, String)> = Vec::new();
        for url in apis {
            let Ok(resp) = self.base_headers(self.agent.get(url)).call() else {
                continue;
            };
            for raw in resp.all("set-cookie") {
                let kv = raw.split(';').next().unwrap_or("").trim();
                let Some((name, val)) = kv.split_once('=') else {
                    continue;
                };
                // 空值是删除指令，不能把有效令牌抹掉
                if !name.is_empty() && !val.is_empty() {
                    updated.push((name.to_string(), val.to_string()));
                }
            }
        }
        if updated.is_empty() {
            return false;
        }
        let mut pairs = parse_cookie(&self.cookie);
        let mut changed = false;
        for (k, v) in updated {
            if pairs.get(&k) != Some(&v) {
                changed = true;
            }
            pairs.insert(k, v);
        }
        if !changed {
            return false;
        }
        self.cookie = pairs
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ");
        if persist {
            let _ = config::set_quark_cookie(&self.cookie);
        }
        true
    }

    fn ensure_session(&mut self, force: bool) {
        if !force && self.refreshed {
            return;
        }
        self.refreshed = true;
        self.refresh_session(true);
    }

    // ---------------- 分享 ----------------

    pub fn parse_share_url(url: &str) -> Result<(String, String), String> {
        let text = url.trim();
        let pwd_id = text
            .split("/s/")
            .nth(1)
            .map(|rest| {
                rest.split(['?', '#', '/'])
                    .next()
                    .unwrap_or("")
                    .to_string()
            })
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "无效的夸克分享链接".to_string())?;
        let passcode = text
            .split("pwd=")
            .nth(1)
            .map(|rest| {
                rest.split(['&', '#', ' '])
                    .next()
                    .unwrap_or("")
                    .to_string()
            })
            .unwrap_or_default();
        Ok((pwd_id, passcode))
    }

    fn stoken(&self, pwd_id: &str, passcode: &str) -> Result<String, String> {
        let url = format!(
            "https://drive-pc.quark.cn/1/clouddrive/share/sharepage/token?{}",
            common_query()
        );
        let data = self.post_json(&url, &json!({ "pwd_id": pwd_id, "passcode": passcode }))?;
        if data.get("status").and_then(Value::as_i64) == Some(200) {
            if let Some(token) = data.pointer("/data/stoken").and_then(Value::as_str) {
                return Ok(token.to_string());
            }
        }
        Err(format!(
            "链接解析失败：{}",
            data.get("message").and_then(Value::as_str).unwrap_or("未知错误")
        ))
    }

    /// 列出分享某层的文件（自动翻页）。
    fn detail(
        &self,
        pwd_id: &str,
        stoken: &str,
        pdir_fid: &str,
    ) -> Result<(bool, Vec<ShareFile>), String> {
        let mut page = 1;
        let mut out = Vec::new();
        let mut is_owner: Option<bool> = None;
        loop {
            let url = format!(
                "https://drive-pc.quark.cn/1/clouddrive/share/sharepage/detail?{}&\
                 pwd_id={}&stoken={}&pdir_fid={}&force=0&_page={page}&_size=50\
                 &_sort=file_type%3Aasc%2Cupdated_at%3Adesc&__dt={}&__t={}",
                common_query(),
                enc(pwd_id),
                enc(stoken),
                enc(pdir_fid),
                rand_dt(),
                ts13()
            );
            let data = self.get_json(&url)?;
            let payload = data.get("data").cloned().unwrap_or(Value::Null);
            let meta = data.get("metadata").cloned().unwrap_or(Value::Null);
            if is_owner.is_none() {
                is_owner = Some(payload.get("is_owner").and_then(Value::as_i64) == Some(1));
            }
            let total = meta.get("_total").and_then(Value::as_i64).unwrap_or(0);
            if total < 1 {
                return Ok((is_owner.unwrap_or(false), out));
            }
            let size = meta.get("_size").and_then(Value::as_i64).unwrap_or(50);
            let count = meta.get("_count").and_then(Value::as_i64).unwrap_or(0);
            if let Some(list) = payload.get("list").and_then(Value::as_array) {
                for f in list {
                    let name = f.get("file_name").and_then(Value::as_str).unwrap_or("");
                    out.push(ShareFile {
                        fid: f.get("fid").and_then(Value::as_str).unwrap_or("").to_string(),
                        name: name.to_string(),
                        size: f.get("size").and_then(Value::as_u64).unwrap_or(0),
                        dir: f.get("dir").and_then(Value::as_bool).unwrap_or(false),
                        rel: String::new(),
                        token: f
                            .get("share_fid_token")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                    });
                }
            }
            if total <= size || count < size {
                return Ok((is_owner.unwrap_or(false), out));
            }
            page += 1;
        }
    }

    /// 递归遍历分享内容，文件带上相对路径。
    fn walk(
        &self,
        pwd_id: &str,
        stoken: &str,
        pdir_fid: &str,
        rel: &str,
    ) -> Result<(Vec<ShareFile>, bool), String> {
        let (is_owner, items) = self.detail(pwd_id, stoken, pdir_fid)?;
        let mut files = Vec::new();
        for mut item in items {
            if item.dir {
                let sub_rel = if rel.is_empty() {
                    item.name.clone()
                } else {
                    format!("{rel}/{}", item.name)
                };
                let (sub_files, _) = self.walk(pwd_id, stoken, &item.fid, &sub_rel)?;
                files.extend(sub_files);
            } else {
                item.rel = rel.to_string();
                files.push(item);
            }
        }
        Ok((files, is_owner))
    }

    // ---------------- 自己的网盘 ----------------

    fn list_dir(&self, pdir_fid: &str) -> Result<Vec<(String, String, bool, u64)>, String> {
        let mut page = 1;
        let mut out = Vec::new();
        loop {
            let url = format!(
                "https://drive-pc.quark.cn/1/clouddrive/file/sort?{}&\
                 pdir_fid={}&_page={page}&_size=100&_fetch_total=false\
                 &_fetch_sub_dirs=1&_sort=&__dt={}&__t={}",
                common_query(),
                enc(pdir_fid),
                rand_dt(),
                ts13()
            );
            let data = self.get_json(&url)?;
            let items = data
                .pointer("/data/list")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for f in &items {
                out.push((
                    f.get("file_name").and_then(Value::as_str).unwrap_or("").to_string(),
                    f.get("fid").and_then(Value::as_str).unwrap_or("").to_string(),
                    f.get("dir").and_then(Value::as_bool).unwrap_or(false),
                    f.get("size").and_then(Value::as_u64).unwrap_or(0),
                ));
            }
            if items.len() < 100 {
                return Ok(out);
            }
            page += 1;
        }
    }

    fn create_dir(&self, name: &str, parent: &str) -> Result<String, String> {
        let url = format!(
            "https://drive-pc.quark.cn/1/clouddrive/file?{}&\
             __dt={}&__t={}",
            common_query(),
            rand_dt(),
            ts13()
        );
        let body = json!({
            "pdir_fid": parent,
            "file_name": name,
            "dir_path": "",
            "dir_init_lock": false,
        });
        let data = self.post_json(&url, &body)?;
        if let Some(fid) = data.pointer("/data/fid").and_then(Value::as_str) {
            return Ok(fid.to_string());
        }
        // 23008 = 同名冲突：直接在父目录里找
        if data.get("code").and_then(Value::as_i64) == Some(23008) {
            for (fname, fid, is_dir, _) in self.list_dir(parent)? {
                if is_dir && fname == name {
                    return Ok(fid);
                }
            }
        }
        Err(format!(
            "创建网盘目录失败：{}",
            data.get("message").and_then(Value::as_str).unwrap_or("未知错误")
        ))
    }

    fn cloud_root(&self) -> Result<String, String> {
        for (name, fid, is_dir, _) in self.list_dir("0")? {
            if is_dir && name == CLOUD_ROOT {
                return Ok(fid);
            }
        }
        self.create_dir(CLOUD_ROOT, "0")
    }

    fn save_share(
        &self,
        pwd_id: &str,
        stoken: &str,
        files: &[&ShareFile],
        to_pdir_fid: &str,
    ) -> Result<String, String> {
        let url = format!(
            "https://drive.quark.cn/1/clouddrive/share/sharepage/save?{}&\
             __dt={}&__t={}",
            common_query(),
            rand_dt(),
            ts13()
        );
        let body = json!({
            "fid_list": files.iter().map(|f| f.fid.clone()).collect::<Vec<_>>(),
            "fid_token_list": files.iter().map(|f| f.token.clone()).collect::<Vec<_>>(),
            "to_pdir_fid": to_pdir_fid,
            "pwd_id": pwd_id,
            "stoken": stoken,
            "pdir_fid": "0",
            "scene": "link",
        });
        let data = self.post_json(&url, &body)?;
        if data.get("status").and_then(Value::as_i64) == Some(200) {
            if let Some(task) = data.pointer("/data/task_id").and_then(Value::as_str) {
                return Ok(task.to_string());
            }
        }
        Err(format!(
            "转存失败：{}",
            data.get("message").and_then(Value::as_str).unwrap_or("未知错误")
        ))
    }

    fn poll_task(&self, task_id: &str, report: Reporter<'_>) -> Result<(), String> {
        for i in 0..60 {
            std::thread::sleep(Duration::from_millis(800));
            if i % 5 == 0 {
                report(Msg::info("正在转存到网盘…服务器仍在处理，请稍等"));
            }
            let url = format!(
                "https://drive-pc.quark.cn/1/clouddrive/task?pr=ucpro&fr=pc&uc_param_str=\
                 &task_id={}&retry_index={i}&__dt=21192&__t={}",
                enc(task_id),
                ts13()
            );
            let data = self.get_json(&url)?;
            if data.get("message").and_then(Value::as_str) == Some("ok")
                && data.pointer("/data/status").and_then(Value::as_i64) == Some(2)
            {
                return Ok(());
            }
            let msg = data.get("message").and_then(Value::as_str).unwrap_or("");
            if msg.contains("capacity limit") {
                return Err("转存失败：网盘容量不足".to_string());
            }
        }
        Err("云端任务处理超时，请稍后重试".to_string())
    }

    fn download_urls(&self, fids: &[String]) -> Result<HashMap<String, (String, u64)>, String> {
        let url = "https://drive-pc.quark.cn/1/clouddrive/file/download?\
                   pr=ucpro&fr=pc&sys=win32&ve=2.5.56&ut=&guid=";
        let body = json!({ "fids": fids });
        let mut ua = DL_UA;
        let mut last = String::new();
        for attempt in 0..2 {
            let data = self.post_json_with_ua(url, &body, ua)?;
            if data.get("code").and_then(Value::as_i64) == Some(23018) && attempt == 0 {
                ua = CLIENT_UA;
                continue;
            }
            if data.get("status").and_then(Value::as_i64) != Some(200) {
                last = data
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("未知错误")
                    .to_string();
                continue;
            }
            let mut out = HashMap::new();
            if let Some(items) = data.get("data").and_then(Value::as_array) {
                for item in items {
                    let fid = item.get("fid").and_then(Value::as_str).unwrap_or("");
                    let dl = item.get("download_url").and_then(Value::as_str).unwrap_or("");
                    if !fid.is_empty() && !dl.is_empty() {
                        out.insert(
                            fid.to_string(),
                            (dl.to_string(), item.get("size").and_then(Value::as_u64).unwrap_or(0)),
                        );
                    }
                }
            }
            return Ok(out);
        }
        Err(format!("获取下载地址失败：{last}"))
    }

    // ---------------- 下载 ----------------

    pub fn download_share(
        &mut self,
        url: &str,
        dest: &Path,
        mod_name: &str,
        report: Reporter<'_>,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<Vec<PathBuf>, String> {
        self.ensure_session(false);
        let (pwd_id, passcode) = Self::parse_share_url(url)?;
        report(Msg::info("正在解析分享链接…"));
        let stoken = self.stoken(&pwd_id, &passcode)?;
        let (files, is_owner) = self.walk(&pwd_id, &stoken, "0", "")?;
        let targets: Vec<ShareFile> = files
            .into_iter()
            .filter(|f| {
                let lower = f.name.to_lowercase();
                lower.ends_with(".zip") || lower.ends_with(".dll")
            })
            .collect();
        if targets.is_empty() {
            return Err("分享里没有 zip / dll 安装包".to_string());
        }
        report(Msg::info(format!(
            "分享里找到 {} 个文件，开始准备下载",
            targets.len()
        )));

        std::fs::create_dir_all(dest).map_err(|e| format!("创建下载目录失败：{e}"))?;

        // 自己的分享不能转存：fid 就是网盘里的真实文件，直接取直链。
        if is_owner {
            report(Msg::info("这是您自己的分享，跳过转存直接下载"));
            return self.fetch_and_download(&targets, dest, report, progress);
        }

        // 不是自己的分享：先看云端已有哪些同名同大小的文件可复用，剩下的转存。
        let root = self.cloud_root()?;
        let before = self.list_dir(&root)?;
        let mut reused: HashMap<String, String> = HashMap::new();
        let mut to_save: Vec<&ShareFile> = Vec::new();
        for f in &targets {
            let hit = before
                .iter()
                .find(|(name, _, is_dir, size)| !is_dir && name == &f.name && *size == f.size)
                .map(|(_, fid, _, _)| fid.clone());
            match hit {
                Some(fid) => {
                    reused.insert(f.name.clone(), fid);
                }
                None => to_save.push(f),
            }
        }
        if to_save.is_empty() {
            report(Msg::success("安装包已在网盘里，直接复用，无需重新转存"));
        } else {
            report(Msg::info(format!(
                "正在转存 {} 个文件到网盘「{CLOUD_ROOT}」…",
                to_save.len()
            )));
            let task = self.save_share(&pwd_id, &stoken, &to_save, &root)?;
            self.poll_task(&task, report)?;
            report(Msg::success("转存完成，正在获取下载地址"));
        }

        let after = self.list_dir(&root)?;
        let mut resolved: Vec<(ShareFile, String)> = Vec::new();
        for f in targets {
            let fid = reused.get(&f.name).cloned().or_else(|| {
                after
                    .iter()
                    .filter(|(name, _, is_dir, size)| {
                        !is_dir && name == &f.name && (*size == f.size || f.size == 0)
                    })
                    .map(|(_, fid, _, _)| fid.clone())
                    .next()
            });
            match fid {
                Some(fid) => resolved.push((f, fid)),
                None => return Err(format!("转存后未在网盘里找到：{}", f.name)),
            }
        }
        // 保留 Mod 名参数只为日志可读，暂不参与选择
        let _ = mod_name;

        let mut out = Vec::new();
        for (file, fid) in resolved {
            let info = self.download_urls(std::slice::from_ref(&fid))?;
            let Some((dl, size)) = info.get(&fid).cloned() else {
                return Err(format!("获取下载地址失败：{}", file.name));
            };
            let path = self
                .download_one(&fid, &dl, size, &dest.join(&file.name), report, progress)
                .map_err(|e| format!("{} 下载失败：{e}", file.name))?;
            out.push(path);
        }
        report(Msg::success("全部文件下载完成"));
        Ok(out)
    }

    fn fetch_and_download(
        &mut self,
        targets: &[ShareFile],
        dest: &Path,
        report: Reporter<'_>,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<Vec<PathBuf>, String> {
        let fids: Vec<String> = targets.iter().map(|f| f.fid.clone()).collect();
        let urls = self.download_urls(&fids)?;
        let mut out = Vec::new();
        for file in targets {
            let Some((dl, size)) = urls.get(&file.fid).cloned() else {
                return Err(format!("获取下载地址失败：{}", file.name));
            };
            let path = self
                .download_one(&file.fid, &dl, size, &dest.join(&file.name), report, progress)
                .map_err(|e| format!("{} 下载失败：{e}", file.name))?;
            out.push(path);
        }
        Ok(out)
    }

    fn download_one(
        &mut self,
        fid: &str,
        url: &str,
        size: u64,
        dest: &Path,
        report: Reporter<'_>,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<PathBuf, String> {
        let mut current = url.to_string();
        let mut last = String::new();
        for attempt in 0..2 {
            match self.stream_to(&current, dest, size, progress) {
                Ok(path) => return Ok(path),
                Err((code, msg)) => {
                    last = msg;
                    if !matches!(code, 403 | 412 | 429) || attempt == 1 {
                        return Err(last);
                    }
                    // 直链被拒 = 登录令牌过期：换新令牌并重新取直链再试
                    report(Msg::warning("下载直链被 CDN 拒绝，正在刷新登录令牌后重试…"));
                    std::thread::sleep(Duration::from_secs(3));
                    self.ensure_session(true);
                    if let Ok(map) = self.download_urls(std::slice::from_ref(&fid.to_string())) {
                        if let Some((fresh, _)) = map.get(fid) {
                            current = fresh.clone();
                        }
                    }
                }
            }
        }
        Err(last)
    }

    /// 返回 Err((HTTP 状态码, 消息))，上层据此判断是否需要刷新令牌。
    fn stream_to(
        &self,
        url: &str,
        dest: &Path,
        expect: u64,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<PathBuf, (u16, String)> {
        let part = PathBuf::from(format!("{}.part", dest.display()));
        let resp = self
            .agent
            .get(url)
            .set("user-agent", DL_UA)
            .set("origin", "https://pan.quark.cn")
            .set("referer", "https://pan.quark.cn/")
            .set("cookie", &self.cookie)
            .timeout(Duration::from_secs(600))
            .call()
            .map_err(|e| match e {
                ureq::Error::Status(code, _) => (code as u16, format!("HTTP {code}")),
                other => (0, format!("网络请求失败：{other}")),
            })?;
        let total = resp
            .header("content-length")
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|v| *v > 0)
            .unwrap_or(expect);
        let mut reader = resp.into_reader();
        let mut file = std::fs::File::create(&part)
            .map_err(|e| (0, format!("创建临时文件失败：{e}")))?;
        let mut buf = vec![0u8; 256 * 1024];
        let mut done = 0u64;
        loop {
            let n = reader.read(&mut buf).map_err(|e| (0, format!("读取数据失败：{e}")))?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n])
                .map_err(|e| (0, format!("写入文件失败：{e}")))?;
            done += n as u64;
            if total > 0 {
                progress(done, total);
            }
        }
        drop(file);
        if total > 0 && done < total {
            let _ = std::fs::remove_file(&part);
            return Err((0, format!("下载不完整（{done}/{total} 字节）")));
        }
        std::fs::rename(&part, dest).map_err(|e| (0, format!("重命名失败：{e}")))?;
        Ok(dest.to_path_buf())
    }

    // ---------------- HTTP 小工具 ----------------

    fn get_json(&self, url: &str) -> Result<Value, String> {
        match self.base_headers(self.agent.get(url)).call() {
            Ok(resp) => read_json(resp),
            Err(ureq::Error::Status(code, resp)) => {
                Err(format!("HTTP {code}：{}", body_snippet(resp)))
            }
            Err(e) => Err(format!("网络请求失败：{e}")),
        }
    }

    fn post_json(&self, url: &str, body: &Value) -> Result<Value, String> {
        self.post_json_with_ua(url, body, PC_UA)
    }

    fn post_json_with_ua(&self, url: &str, body: &Value, ua: &str) -> Result<Value, String> {
        let req = self
            .agent
            .post(url)
            .set("user-agent", ua)
            .set("content-type", "application/json")
            .set("accept", "application/json, text/plain, */*")
            .set("accept-language", "zh-CN,zh;q=0.9")
            .set("origin", "https://pan.quark.cn")
            .set("referer", "https://pan.quark.cn/")
            .set("cookie", &self.cookie);
        match req.send_string(&body.to_string()) {
            Ok(resp) => read_json(resp),
            Err(ureq::Error::Status(code, resp)) => {
                Err(format!("HTTP {code}：{}", body_snippet(resp)))
            }
            Err(e) => Err(format!("网络请求失败：{e}")),
        }
    }
}

/// 把粘贴进来的 Cookie 整理成一行：去掉换行、首尾空白与多余分号。
/// 用户从浏览器复制时经常带 `\r\n`，直接塞进请求头会被服务端拒掉。
pub fn normalize_cookie(raw: &str) -> String {
    let joined = raw
        .replace("\r", "")
        .replace("\n", "")
        .trim()
        .trim_end_matches(';')
        .to_string();
    joined
        .split(';')
        .map(|part| part.trim())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("; ")
}

/// 校验 Cookie 并取回昵称（登录弹窗用）。
pub fn login(cookie: &str) -> Result<String, String> {
    let cookie = normalize_cookie(cookie);
    if cookie.is_empty() {
        return Err("Cookie 是空的".to_string());
    }
    if !cookie.contains("__pus") && !cookie.contains("__puus") {
        return Err(
            "这段内容不像夸克 Cookie（缺少 __pus / __puus）。\n             请确认复制的是 pan.quark.cn 的整条 Cookie。"
                .to_string(),
        );
    }
    let mut client = Quark::new(&cookie);
    let nickname = client.account()?;
    // 顺手把服务端刚轮换的 __puus 存下来，不然过一会儿下载又会被 CDN 拒。
    // 落盘统一用刷新后的 client.cookie，避免把新令牌覆盖回旧值。
    client.refresh_session(false);
    config::set_quark_cookie(&client.cookie)
        .map_err(|e| format!("写入 config.json 失败：{e}"))?;
    Ok(nickname)
}

/// 打开登录页用的地址（浏览器里登录后复制 Cookie）。
pub const LOGIN_URL: &str = "https://pan.quark.cn/";

fn read_json(resp: ureq::Response) -> Result<Value, String> {
    let mut buf = Vec::new();
    resp.into_reader()
        .read_to_end(&mut buf)
        .map_err(|e| format!("读取响应失败：{e}"))?;
    serde_json::from_slice(&buf).map_err(|e| {
        format!(
            "返回内容不是 JSON：{e}（{}）",
            String::from_utf8_lossy(&buf[..buf.len().min(120)]).replace('\n', " ")
        )
    })
}

fn body_snippet(resp: ureq::Response) -> String {
    let mut buf = Vec::new();
    let _ = resp.into_reader().read_to_end(&mut buf);
    String::from_utf8_lossy(&buf[..buf.len().min(160)]).replace('\n', " ")
}

fn parse_cookie(header: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for part in header.split(';') {
        let part = part.trim();
        let Some((k, v)) = part.split_once('=') else {
            continue;
        };
        if !k.is_empty() {
            out.insert(k.to_string(), v.to_string());
        }
    }
    out
}

fn common_query() -> String {
    format!("pr=ucpro&fr=pc&uc_param_str=&__dt={}&__t={}", rand_dt(), ts13())
}

fn ts13() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// 夸克接口要求一个 100~9999 的随机 `__dt`（防缓存用）。
fn rand_dt() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    100 + (nanos as u64 % 9900)
}

/// 只保留 unreserved 字符，其余百分号编码（stoken 里带 `=` `/` 时必须编）。
fn enc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}
