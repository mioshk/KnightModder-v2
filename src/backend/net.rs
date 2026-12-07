//! 在线 Mod 目录拉取与解析。
//!
//! 数据源与 Python 版完全一致：先试实时源（ghproxy / raw / gitmirror），
//! 全都失败再退到 jsDelivr 的 CDN 兜底。国内网络下 raw.githubusercontent 常年不通，
//! 所以顺序不能反。

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::backend::refs;

const MODLINKS_PATH: &str = "ModLinks.xml";

/// Mod 目录拉取结果：内容未变化时不重新解析、不重建列表。
pub enum ModlinksFetch {
    Updated {
        xml: String,
        /// 与 XML 一起缓存的中文翻译表原文；为空表示本次没拉到翻译。
        translations: String,
        host: String,
        mods: Vec<OnlineMod>,
    },
    Unchanged {
        host: String,
    },
}

/// 按 owner/repo 拼多源顺序：实时源优先，jsDelivr CDN 兜底。
fn repo_sources(owner_repo: &str, path: &str) -> Vec<String> {
    let path = path.trim_start_matches('/');
    vec![
        format!("https://ghproxy.net/https://raw.githubusercontent.com/{owner_repo}/refs/heads/main/{path}"),
        format!("https://raw.githubusercontent.com/{owner_repo}/refs/heads/main/{path}"),
        format!("https://raw.gitmirror.com/{owner_repo}/main/{path}"),
        format!("https://fastly.jsdelivr.net/gh/{owner_repo}@main/{path}"),
        format!("https://gcore.jsdelivr.net/gh/{owner_repo}@main/{path}"),
        format!("https://cdn.jsdelivr.net/gh/{owner_repo}@main/{path}"),
    ]
}

/// 更新检查专用源，固定读程序仓库的 version.json。
fn update_sources(path: &str) -> Vec<String> {
    let (owner, repo) = refs::load().update_owner_repo();
    repo_sources(&format!("{owner}/{repo}"), path)
}

/// `refs.json` 自身的引导源固定写死，避免清单换仓库后找不到自己。
fn bootstrap_sources(path: &str) -> Vec<String> {
    let (owner, repo) = refs::parse_owner_repo(refs::DEFAULT_BOOTSTRAP_REPO)
        .unwrap_or_else(|| ("mioshk".into(), "KnightModder-v2".into()));
    repo_sources(&format!("{owner}/{repo}"), path)
}

/// ModLinks 专用源顺序：六源之后追加 mirror.ghproxy 兜底。
fn modlinks_sources_for(owner_repo: &str, path: &str) -> Vec<String> {
    let mut urls = repo_sources(owner_repo, path);
    urls.push(format!(
        "https://mirror.ghproxy.com/https://raw.githubusercontent.com/{owner_repo}/refs/heads/main/{path}"
    ));
    urls
}

/// 实际使用的 ModLinks 源，仓库和路径来自 refs.json。
fn modlinks_sources() -> Vec<String> {
    let refs = refs::load();
    let (owner, repo) = refs.owner_repo();
    modlinks_sources_for(&format!("{owner}/{repo}"), &refs.modlinks_path())
}

/// 中文翻译表源，仓库和路径来自 refs.json 的 online_mods.translations。
fn translations_sources() -> Vec<String> {
    let refs = refs::load();
    let (owner, repo) = refs.translations_owner_repo();
    modlinks_sources_for(&format!("{owner}/{repo}"), &refs.translations_path())
}

/// 从系统代理设置里取 HTTP 代理（Clash 之类默认只设 WinINET，不设环境变量）。
fn system_proxy() -> Option<String> {
    let key = windows_registry::CURRENT_USER
        .open(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Internet Settings")
        .ok()?;
    let enabled = key.get_u32("ProxyEnable").unwrap_or(0);
    if enabled == 0 {
        return None;
    }
    let raw = key.get_string("ProxyServer").ok()?;
    let raw = raw.trim().to_string();
    if raw.is_empty() {
        return None;
    }
    // 可能是 "127.0.0.1:7890"，也可能是 "http=127.0.0.1:7890;https=127.0.0.1:7890"
    let host = if let Some(rest) = raw.split("https=").nth(1) {
        rest.split(';').next().unwrap_or(rest).to_string()
    } else if let Some(rest) = raw.split("http=").nth(1) {
        rest.split(';').next().unwrap_or(rest).to_string()
    } else {
        raw
    };
    let host = host.trim().to_string();
    if host.is_empty() {
        None
    } else if host.starts_with("http://") || host.starts_with("https://") {
        Some(host)
    } else {
        Some(format!("http://{host}"))
    }
}

pub(crate) fn agent() -> ureq::Agent {
    let mut builder = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(6))
        .timeout(Duration::from_secs(15));

    // ureq 2 的 `native-tls` feature 只是允许你自带连接器，不会默认启用；
    // 不显式设置的话所有 https 都会报 "no TLS backend is configured"。
    // Windows 下 native-tls 用系统的 Schannel，顺带用上了系统证书库。
    if let Ok(connector) = native_tls::TlsConnector::builder().build() {
        builder = builder.tls_connector(std::sync::Arc::new(connector));
    }
    if let Some(proxy) = system_proxy() {
        if let Ok(proxy) = ureq::Proxy::new(&proxy) {
            builder = builder.proxy(proxy);
        }
    }
    builder.build()
}

pub(crate) fn fetch(url: &str) -> Result<String, String> {
    let bytes = fetch_bytes(url)?;
    Ok(String::from_utf8_lossy(&bytes).to_string())
}

/// 下载原始字节：文档图片是二进制，不能走 `String::from_utf8_lossy`。
pub(crate) fn fetch_bytes(url: &str) -> Result<Vec<u8>, String> {
    fetch_bytes_with_progress(url, &mut |_, _| {})
}

/// 带进度回调的字节下载。`total` 来自 Content-Length，读不到时用 0 表示未知。
pub(crate) fn fetch_bytes_with_progress(
    url: &str,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<Vec<u8>, String> {
    let response = agent()
        .get(url)
        .set("User-Agent", "KnightModder/0.1 (Rust)")
        .call()
        .map_err(|e| e.to_string())?;
    let total = response
        .header("Content-Length")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    let mut reader = response.into_reader();
    let mut bytes = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut done = 0u64;
    progress(done, total);
    loop {
        let read = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if read == 0 {
            break;
        }
        bytes.extend_from_slice(&buf[..read]);
        done += read as u64;
        progress(done, total);
    }
    Ok(bytes)
}

/// 条件请求结果：304 表示服务端确认本地缓存仍是最新的。
enum ConditionalFetch {
    NotModified,
    Downloaded(Vec<u8>, Option<String>),
}

/// 和 Python 版一样带上 `If-None-Match`，让服务端用 304 跳过整份 XML 下载。
fn fetch_bytes_conditional(url: &str, etag: Option<&str>) -> Result<ConditionalFetch, String> {
    let mut request = agent()
        .get(url)
        .set("User-Agent", "KnightModder/0.1 (Rust)");
    if let Some(tag) = etag {
        request = request.set("If-None-Match", tag);
    }
    match request.call() {
        Ok(response) => {
            // ureq 某些版本会把 304 当成功响应返回，别把空 body 当新内容去解析。
            if response.status() == 304 {
                return Ok(ConditionalFetch::NotModified);
            }
            let new_etag = response.header("ETag").map(str::to_string);
            let mut bytes = Vec::new();
            response
                .into_reader()
                .read_to_end(&mut bytes)
                .map_err(|e| e.to_string())?;
            Ok(ConditionalFetch::Downloaded(bytes, new_etag))
        }
        Err(ureq::Error::Status(304, _)) => Ok(ConditionalFetch::NotModified),
        Err(e) => Err(e.to_string()),
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut text = String::with_capacity(64);
    for byte in digest.iter() {
        use std::fmt::Write;
        let _ = write!(text, "{byte:02x}");
    }
    text
}

#[allow(dead_code)]
fn cached_modlinks_sha256() -> Option<String> {
    let bytes = std::fs::read(modlinks_cache_path()).ok()?;
    Some(sha256_hex(&bytes))
}

#[allow(dead_code)]
fn cached_translations_sha256() -> Option<String> {
    let bytes = std::fs::read(translations_cache_path()).ok()?;
    Some(sha256_hex(&bytes))
}

fn modlinks_etag_path() -> PathBuf {
    crate::backend::config::download_dir().join("ModLinksCN.etag.json")
}

fn load_modlinks_etags() -> HashMap<String, String> {
    let Ok(text) = std::fs::read_to_string(modlinks_etag_path()) else {
        return HashMap::new();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

fn save_modlinks_etags(etags: &HashMap<String, String>) {
    let path = modlinks_etag_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string(etags) {
        let _ = std::fs::write(path, text);
    }
}

/// 按给定源顺序拉取仓库文件。
fn fetch_repo_from(urls: Vec<String>) -> Result<(String, String), String> {
    let mut errors = Vec::new();
    for url in urls {
        let host = url
            .split("//")
            .nth(1)
            .and_then(|s| s.split('/').next())
            .unwrap_or(&url)
            .to_string();
        match fetch(&url) {
            Ok(text) if !text.trim().is_empty() => return Ok((text, host)),
            Ok(_) => errors.push(format!("{host}: 内容为空")),
            Err(e) => errors.push(format!("{host}: {e}")),
        }
    }
    Err(format!("所有源都失败了（{}）", errors.join("；")))
}

/// 用固定引导源拉取 `refs.json` 自身。
pub(crate) fn fetch_bootstrap_repo(path: &str) -> Result<(String, String), String> {
    fetch_repo_from(bootstrap_sources(path))
}

/// 拉取在线 Mod 目录。
pub fn fetch_urls(urls: &[String], timeout: Duration) -> Result<(String, String), String> {
    let (tx, rx) = mpsc::channel();
    let started = Instant::now();
    for url in urls.iter().cloned() {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let host = url
                .split("//")
                .nth(1)
                .and_then(|s| s.split('/').next())
                .unwrap_or(&url)
                .to_string();
            let result = match fetch(&url) {
                Ok(text) if !text.trim().is_empty() => Ok((text, url)),
                Ok(_) => Err(format!("{host}: 内容为空")),
                Err(e) => Err(format!("{host}: {e}")),
            };
            let _ = tx.send(result);
        });
    }
    drop(tx);

    let mut errors = Vec::new();
    for _ in 0..urls.len() {
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            break;
        }
        match rx.recv_timeout(remaining) {
            Ok(Ok(result)) => return Ok(result),
            Ok(Err(error)) => errors.push(error),
            Err(_) => break,
        }
    }
    Err(if errors.is_empty() {
        format!("没有可用文档源（等待 {} 秒后超时）", timeout.as_secs())
    } else {
        format!("候选文档源均失败（{}）", errors.join("；"))
    })
}

fn github_owner_repo(url: &str) -> Option<String> {
    let marker = url.to_lowercase().find("github.com")?;
    let tail = &url[marker + "github.com".len()..];
    let mut parts = tail
        .trim_start_matches([':', '/'])
        .split(['/', '\\'])
        .filter(|part| !part.is_empty());
    let owner = parts.next()?.trim();
    let repo = parts
        .next()?
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .trim_end_matches(".git")
        .trim();
    if owner.is_empty() || repo.is_empty() {
        None
    } else {
        Some(format!("{owner}/{repo}"))
    }
}

fn document_names(path: &str) -> Vec<String> {
    let lower = path.to_ascii_lowercase();
    if lower == "readme.md" || lower == "readme.markdown" {
        vec![
            "README.md",
            "readme.md",
            "Readme.md",
            "ReadMe.md",
            "README.MD",
            "readme.MD",
            "Readme.MD",
            "ReadMe.MD",
            "README.markdown",
            "readme.markdown",
            "Readme.markdown",
            "ReadMe.markdown",
        ]
        .into_iter()
        .map(str::to_string)
        .collect()
    } else {
        let stem = path.rsplit_once('.').map(|(stem, _)| stem).unwrap_or(path);
        let ext = path.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("md");
        vec![path.to_string(), format!("{stem}.{}", ext.to_ascii_uppercase())]
    }
}

/// 拉取 GitHub 仓库文档：实时源并行竞速，jsDelivr 仅作为最终兜底。
pub fn fetch_github_file(repo_url: &str, path: &str) -> Result<(String, String), String> {
    let owner_repo = github_owner_repo(repo_url)
        .ok_or_else(|| "仓库地址不是可识别的 GitHub 地址".to_string())?;
    let names = document_names(path);
    let mut fresh = Vec::new();
    for branch in ["main", "master", "HEAD"] {
        for name in &names {
            fresh.push(format!(
                "https://ghproxy.net/https://raw.githubusercontent.com/{owner_repo}/{branch}/{name}"
            ));
            fresh.push(format!(
                "https://raw.gitmirror.com/{owner_repo}/{branch}/{name}"
            ));
            if name == "README.md" || name == "readme.md" || branch == "main" || branch == "master" {
                fresh.push(format!(
                    "https://raw.githubusercontent.com/{owner_repo}/{branch}/{name}"
                ));
            }
        }
    }
    let mut cdn = Vec::new();
    for host in ["fastly.jsdelivr.net", "gcore.jsdelivr.net", "cdn.jsdelivr.net"] {
        for name in &names {
            cdn.push(format!("https://{host}/gh/{owner_repo}@main/{name}"));
        }
    }

    match fetch_urls(&fresh, Duration::from_secs(25)) {
        Ok((text, source)) => Ok((text, source)),
        Err(fresh_error) => fetch_urls(&cdn, Duration::from_secs(10))
            .map_err(|cdn_error| format!("实时源失败：{fresh_error}；CDN 源失败：{cdn_error}")),
    }
}

/// 拉取中文翻译表。它独立于 ModLinks.xml 更新，所以每次刷新目录都要试一次。
fn fetch_translations() -> Result<(String, String), String> {
    let (text, source) = fetch_urls(&translations_sources(), Duration::from_secs(10))?;
    if text.trim().is_empty() {
        Err("中文翻译表内容为空".to_string())
    } else {
        Ok((text, source))
    }
}

/// 旧版缓存没有 `<Manifest>`，不能拿它当“XML 未变化”的依据。
fn cached_modlinks_usable(xml: Option<&str>, translations: Option<&str>) -> bool {
    match xml {
        Some(text) => parse_modlinks_with_translations(text, translations).is_ok(),
        None => false,
    }
}

/// 拉取在线 Mod 目录 + 中文翻译：
/// 1. XML 带 ETag 条件请求，304 或 SHA256 未变化都算未更新；
/// 2. 翻译表并行竞速拉取，失败时退回本地缓存，不丢已显示的中文；
/// 3. 任一方有变化都重新解析合并，解析成功再交给调用方写缓存。
pub fn fetch_modlinks_if_changed() -> Result<ModlinksFetch, String> {
    let cached_xml = std::fs::read_to_string(modlinks_cache_path()).ok();
    let cached_sha = cached_xml.as_deref().map(|s| sha256_hex(s.as_bytes()));
    let cached_translations = std::fs::read_to_string(translations_cache_path())
        .ok()
        .filter(|s| !s.trim().is_empty());
    let cached_translations_sha = cached_translations
        .as_deref()
        .map(|s| sha256_hex(s.as_bytes()));
    let mut etags = load_modlinks_etags();
    let mut errors = Vec::new();
    let mut fresh_xml: Option<(String, String)> = None;
    let mut xml_host: Option<String> = None;

    for url in modlinks_sources() {
        let host = url
            .split("//")
            .nth(1)
            .and_then(|s| s.split('/').next())
            .unwrap_or(&url)
            .to_string();
        match fetch_bytes_conditional(&url, etags.get(&url).map(String::as_str)) {
            Ok(ConditionalFetch::NotModified) => {
                if cached_modlinks_usable(cached_xml.as_deref(), cached_translations.as_deref()) {
                    xml_host = Some(host);
                    break;
                }
                etags.remove(&url);
                save_modlinks_etags(&etags);
                errors.push(format!("{host}: 本地缓存不是新版目录，忽略 304 重新下载"));
            }
            Ok(ConditionalFetch::Downloaded(bytes, new_etag)) => {
                let current_sha = sha256_hex(&bytes);
                if cached_sha.as_deref() == Some(current_sha.as_str())
                    && cached_modlinks_usable(
                        cached_xml.as_deref(),
                        cached_translations.as_deref(),
                    )
                {
                    if let Some(tag) = new_etag {
                        etags.insert(url.clone(), tag);
                        save_modlinks_etags(&etags);
                    }
                    xml_host = Some(host);
                    break;
                }

                let text = String::from_utf8_lossy(&bytes).into_owned();
                match parse_modlinks_with_translations(
                    &text,
                    cached_translations.as_deref(),
                ) {
                    Ok(_) => {
                        if let Some(tag) = new_etag {
                            etags.insert(url.clone(), tag);
                            save_modlinks_etags(&etags);
                        }
                        fresh_xml = Some((text, host.clone()));
                        xml_host = Some(host);
                        break;
                    }
                    Err(e) => errors.push(format!("{host}: 解析失败：{e}")),
                }
            }
            Err(e) => errors.push(format!("{host}: {e}")),
        }
    }

    let fetched_translations = fetch_translations().ok();
    let translations = fetched_translations
        .as_ref()
        .map(|(text, _)| text.clone())
        .or_else(|| cached_translations.clone())
        .unwrap_or_default();
    let translations_changed = !translations.is_empty()
        && cached_translations_sha.as_deref()
            != Some(sha256_hex(translations.as_bytes()).as_str());

    if let Some((xml, host)) = fresh_xml {
        let mods = parse_modlinks_with_translations(&xml, Some(&translations))?;
        return Ok(ModlinksFetch::Updated { xml, translations, host, mods });
    }
    if let Some(host) = xml_host.clone() {
        if !translations_changed {
            return Ok(ModlinksFetch::Unchanged { host });
        }
    }

    let Some(xml) = cached_xml else {
        return Err(format!("所有源都失败了（{}）", errors.join("；")));
    };
    if xml_host.is_none() && !translations_changed {
        return Err(format!("所有源都失败了（{}）", errors.join("；")));
    }

    let host = xml_host
        .or_else(|| fetched_translations.map(|(_, source)| source))
        .unwrap_or_else(|| "本地缓存".to_string());
    let mods = parse_modlinks_with_translations(&xml, Some(&translations))?;
    Ok(ModlinksFetch::Updated { xml, translations, host, mods })
}

/// 成功拉到的目录存一份到下载目录：下次启动先读它，中文名不用等网络。
fn modlinks_cache_path() -> PathBuf {
    crate::backend::config::download_dir().join("ModLinksCN.cache.xml")
}

fn translations_cache_path() -> PathBuf {
    crate::backend::config::download_dir().join("translations.cache.json")
}

pub fn load_cached_modlinks() -> Option<Vec<OnlineMod>> {
    let xml = std::fs::read_to_string(modlinks_cache_path()).ok()?;
    let translations = std::fs::read_to_string(translations_cache_path()).ok();
    parse_modlinks_with_translations(&xml, translations.as_deref()).ok()
}

pub fn save_cached_modlinks(xml: &str, translations: Option<&str>) {
    let parent = crate::backend::config::download_dir();
    let _ = std::fs::create_dir_all(&parent);
    let _ = std::fs::write(modlinks_cache_path(), xml);
    if let Some(text) = translations {
        if !text.trim().is_empty() {
            let _ = std::fs::write(translations_cache_path(), text);
        }
    }
    if let Ok(mods) = parse_modlinks_with_translations(xml, translations) {
        save_mod_activity(&mods);
    }
}

/// 在线目录里没有日期字段，本地记录「首次出现 / 版本变化」时间供「最近更新」排序用。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModActivity {
    pub first_seen: u64,
    pub version_changed: u64,
    pub version: String,
}

impl ModActivity {
    pub fn latest(&self) -> u64 {
        self.first_seen.max(self.version_changed)
    }
}

fn modlinks_activity_path() -> PathBuf {
    crate::backend::config::download_dir().join("ModLinksCN.activity.json")
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn load_mod_activity() -> HashMap<String, ModActivity> {
    let Ok(text) = std::fs::read_to_string(modlinks_activity_path()) else {
        return HashMap::new();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

pub fn save_mod_activity(mods: &[OnlineMod]) {
    let mut activity = load_mod_activity();
    let now = now_secs();
    let mut present = HashSet::new();
    for m in mods {
        present.insert(m.name.clone());
        let entry = activity.entry(m.name.clone()).or_insert(ModActivity {
            first_seen: now,
            version_changed: now,
            version: m.version.clone(),
        });
        if entry.version != m.version {
            entry.version = m.version.clone();
            entry.version_changed = now;
        }
    }
    activity.retain(|name, _| present.contains(name));
    let path = modlinks_activity_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(raw) = serde_json::to_string_pretty(&activity) {
        let _ = std::fs::write(path, raw);
    }
}

pub struct UpdateInfo {
    pub version: String,
    pub changelog: String,
    pub link: String,
}

/// 检查更新：读仓库里的 version.json。
pub fn check_update() -> Result<UpdateInfo, String> {
    let version_path = refs::load().update.version_path;
    let (text, _) = fetch_repo_from(update_sources(&version_path))?;
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("version.json 解析失败：{e}"))?;
    let version = value
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    if version.is_empty() {
        return Err("version.json 里没有 version 字段".to_string());
    }
    Ok(UpdateInfo {
        version,
        changelog: value
            .get("changelog")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        link: value
            .get("quark_link")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
    })
}

#[derive(Clone, Debug, Default)]
pub struct OnlineMod {
    pub name: String,
    pub name_cn: String,
    pub version: String,
    pub desc_cn: String,
    pub desc_en: String,
    pub tags: String,
    pub link: String,
    pub repository: String,
    pub dependencies: Vec<String>,
    /// XML `<Integrations>`：联动 Mod（分号分隔）
    pub integrations: Vec<String>,
    /// XML `<Sha256>`：用来判断下载包是否与目录登记的一致
    pub sha256: String,
    /// 旧分享目录遗留字段；新版单直链目录不再使用。
    #[allow(dead_code)]
    pub download_name: String,
}

impl OnlineMod {
    pub fn display_name(&self) -> &str {
        if self.name_cn.is_empty() {
            &self.name
        } else {
            &self.name_cn
        }
    }

    /// 界面显示用：英文名在前，中文名在后（没有中文名就只显示英文名）。
    pub fn display_label(&self) -> String {
        if self.name_cn.is_empty() || self.name_cn == self.name {
            self.name.clone()
        } else {
            format!("{} · {}", self.name, self.name_cn)
        }
    }

    pub fn summary(&self) -> &str {
        if !self.desc_cn.is_empty() {
            &self.desc_cn
        } else {
            &self.desc_en
        }
    }
}

#[derive(Default)]
struct Translation {
    name_cn: String,
    desc_cn: String,
    tags: String,
}

fn parse_translations(text: &str) -> Option<HashMap<String, Translation>> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let object = value.as_object()?;
    let mut map = HashMap::new();
    for (name, entry) in object {
        let field = |key: &str| {
            entry
                .get(key)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .trim()
                .to_string()
        };
        map.insert(
            name.clone(),
            Translation {
                name_cn: field("NameCN"),
                desc_cn: field("DescriptionCN"),
                tags: field("TagCN"),
            },
        );
    }
    Some(map)
}

/// 兼容入口：没有翻译表时按英文目录解析。
#[allow(dead_code)]
pub fn parse_modlinks(xml: &str) -> Result<Vec<OnlineMod>, String> {
    parse_modlinks_with_translations(xml, None)
}

/// 解析新版 ModLinks.xml（`<Manifest>` + 默认命名空间），并按内部名合并中文翻译。
pub fn parse_modlinks_with_translations(
    xml: &str,
    translations: Option<&str>,
) -> Result<Vec<OnlineMod>, String> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| format!("XML 解析失败：{e}"))?;
    let translations = translations.and_then(parse_translations).unwrap_or_default();
    let mut mods = Vec::new();

    for node in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case("Manifest"))
    {
        let name = child_text(&node, "Name");
        if name.is_empty() {
            continue;
        }
        let translated = translations.get(&name);
        let name_cn = translated
            .and_then(|t| non_empty(&t.name_cn))
            .unwrap_or_default()
            .to_string();
        let desc_cn = translated
            .and_then(|t| non_empty(&t.desc_cn))
            .unwrap_or_default()
            .to_string();
        let tags = translated
            .and_then(|t| non_empty(&t.tags))
            .map(str::to_string)
            .unwrap_or_else(|| nested_texts(&node, "Tags", "Tag").join("; "));

        mods.push(OnlineMod {
            name,
            name_cn,
            version: child_text(&node, "Version"),
            desc_cn,
            desc_en: child_text(&node, "Description"),
            tags,
            link: child_text(&node, "Link"),
            repository: child_text(&node, "Repository"),
            dependencies: nested_texts(&node, "Dependencies", "Dependency"),
            integrations: nested_texts(&node, "Integrations", "Integration"),
            sha256: link_sha256(&node),
            // 新版目录只有单个直链，没有分享包挑文件的概念。
            download_name: String::new(),
        });
    }

    if mods.is_empty() {
        return Err("目录里没有任何 Mod 条目".to_string());
    }
    mods.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(mods)
}

fn non_empty(text: &str) -> Option<&str> {
    if text.trim().is_empty() {
        None
    } else {
        Some(text.trim())
    }
}

fn child_texts(node: &roxmltree::Node<'_, '_>, tag: &str) -> Vec<String> {
    node.children()
        .filter(|c| c.is_element() && c.tag_name().name().eq_ignore_ascii_case(tag))
        .filter_map(|c| c.text())
        .filter_map(non_empty)
        .map(str::to_string)
        .collect()
}

fn nested_texts(node: &roxmltree::Node<'_, '_>, parent: &str, child: &str) -> Vec<String> {
    node.children()
        .find(|c| c.is_element() && c.tag_name().name().eq_ignore_ascii_case(parent))
        .map(|p| child_texts(&p, child))
        .unwrap_or_default()
}

fn link_sha256(node: &roxmltree::Node<'_, '_>) -> String {
    node.children()
        .find(|c| c.is_element() && c.tag_name().name().eq_ignore_ascii_case("Link"))
        .and_then(|link| {
            link.attributes()
                .find(|a| a.name().eq_ignore_ascii_case("sha256"))
        })
        .map(|a| a.value().trim().to_string())
        .unwrap_or_default()
}

fn child_text(node: &roxmltree::Node<'_, '_>, tag: &str) -> String {
    node.children()
        .find(|c| c.is_element() && c.tag_name().name().eq_ignore_ascii_case(tag))
        .and_then(|c| c.text())
        .map(|t| t.trim().to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modlinks_sources_use_new_repository() {
        assert_eq!(
            modlinks_sources_for("hk-modding/modlinks", MODLINKS_PATH),
            vec![
                "https://ghproxy.net/https://raw.githubusercontent.com/hk-modding/modlinks/refs/heads/main/ModLinks.xml".to_string(),
                "https://raw.githubusercontent.com/hk-modding/modlinks/refs/heads/main/ModLinks.xml".to_string(),
                "https://raw.gitmirror.com/hk-modding/modlinks/main/ModLinks.xml".to_string(),
                "https://fastly.jsdelivr.net/gh/hk-modding/modlinks@main/ModLinks.xml".to_string(),
                "https://gcore.jsdelivr.net/gh/hk-modding/modlinks@main/ModLinks.xml".to_string(),
                "https://cdn.jsdelivr.net/gh/hk-modding/modlinks@main/ModLinks.xml".to_string(),
                "https://mirror.ghproxy.com/https://raw.githubusercontent.com/hk-modding/modlinks/refs/heads/main/ModLinks.xml".to_string(),
            ]
        );
    }

    #[test]
    fn parses_new_manifest_and_merges_translations() {
        let xml = r#"<?xml version="1.0"?>
<ModLinks xmlns="https://github.com/HollowKnight-Modding/HollowKnight.ModLinks/HollowKnight.ModManager">
  <Manifest>
    <Name>CustomMenuBackground</Name>
    <DisplayName>Custom Menu Background</DisplayName>
    <Description>Replace the main menu background.</Description>
    <Version>0.2.0.0</Version>
    <Link SHA256="abc123"><![CDATA[https://github.com/example/repo/releases/download/v1/Mod.zip]]></Link>
    <Dependencies><Dependency>Satchel</Dependency></Dependencies>
    <Integrations><Integration>ItemChanger</Integration></Integrations>
    <Tags><Tag>Cosmetic</Tag><Tag>LLM-Assisted</Tag></Tags>
    <Repository><![CDATA[https://github.com/example/repo]]></Repository>
  </Manifest>
  <Manifest>
    <Name>PlainMod</Name>
    <Description>No translation yet.</Description>
    <Version>1.0.0.0</Version>
    <Link><![CDATA[https://example.com/PlainMod.dll]]></Link>
    <Tags><Tag>Gameplay</Tag></Tags>
  </Manifest>
</ModLinks>"#;
        let translations = r#"{
            "CustomMenuBackground": {
                "NameCN": "自定义菜单背景",
                "DescriptionCN": "替换主菜单背景。",
                "TagCN": "装饰; AI辅助"
            },
            "PlainMod": { "NameCN": "", "DescriptionCN": "", "TagCN": "" }
        }"#;
        let mods = parse_modlinks_with_translations(xml, Some(translations)).unwrap();
        assert_eq!(mods.len(), 2);
        let custom = mods.iter().find(|m| m.name == "CustomMenuBackground").unwrap();
        assert_eq!(custom.name_cn, "自定义菜单背景");
        assert_eq!(custom.desc_cn, "替换主菜单背景。");
        assert_eq!(custom.tags, "装饰; AI辅助");
        assert_eq!(custom.desc_en, "Replace the main menu background.");
        assert_eq!(custom.sha256, "abc123");
        assert_eq!(custom.dependencies, vec!["Satchel".to_string()]);
        assert_eq!(custom.integrations, vec!["ItemChanger".to_string()]);
        assert_eq!(custom.link, "https://github.com/example/repo/releases/download/v1/Mod.zip");
        assert_eq!(custom.repository, "https://github.com/example/repo");

        let plain = mods.iter().find(|m| m.name == "PlainMod").unwrap();
        assert_eq!(plain.name_cn, "");
        assert_eq!(plain.tags, "Gameplay");
        assert!(plain.sha256.is_empty());
    }

    #[test]
    fn bootstrap_sources_point_to_v2_repo() {
        let urls = bootstrap_sources("refs.json");
        assert_eq!(
            urls.first().unwrap(),
            "https://ghproxy.net/https://raw.githubusercontent.com/mioshk/KnightModder-v2/refs/heads/main/refs.json"
        );
        assert!(urls.iter().all(|u| u.contains("mioshk/KnightModder-v2")));
    }

    #[test]
    fn sha256_hex_matches_standard_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
