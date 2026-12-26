//! Thunderstore 服务层：丝之歌 BepInEx Mod 的列表、详情、README、下载与安装。
//!
//! 全部读取端点都匿名可用。社区列表/详情用 Cyberstorm API（community 作用域），
//! README 用 Experimental API（Cyberstorm 的 readme 端点在本机实测返回网页）。
//! 包体下载走官方 `download_url` 并跟随重定向，不猜 CDN 路径。

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::backend::net::DownloadControl;
use crate::backend::{config, fsutil, net, paths, profile_store, Msg};

/// 多个 Mod 并发安装时，`.km-thunderstore.json` 的读-改-写必须串行。
static RECORD_LOCK: Mutex<()> = Mutex::new(());
/// 整次安装（下载 + 解压 + 写记录）串行：并发装同一个框架包会抢同一个 `.part`/目标文件，
/// 并在 `load_installed` 快照里都判定框架缺失，导致重复解压把 BepInEx 根目录写坏。
static INSTALL_LOCK: Mutex<()> = Mutex::new(());
/// r2modman 的做法：整站包索引只在启动时预热一次，安装时依赖树全在本地算。
static PACKAGE_INDEX: OnceLock<Mutex<Option<Arc<PackageIndex>>>> = OnceLock::new();

pub const COMMUNITY: &str = "hollow-knight-silksong";
/// 丝之歌社区的 BepInEx 框架包，命名空间和包名都和初代社区的不同。
const FRAMEWORK_NAMESPACE: &str = "silksong_modding";
const FRAMEWORK_NAME: &str = "BepInExPack_Silksong";
const BASE: &str = "https://thunderstore.io";
/// 这个接口一次给出所有包的所有版本（含 dependencies / download_url），整站索引约 53 MB。
/// 只在后台刷新，安装路径不再为每个依赖单独请求详情。
const PACKAGE_INDEX_URL: &str = "https://thunderstore.io/api/v1/package/";
const PACKAGE_INDEX_TTL_SECS: u64 = 6 * 60 * 60;
const USER_AGENT: &str = "KnightModder/2.0 (Silksong BepInEx)";
/// Cyberstorm 社区列表固定每页 20 条，接口忽略 page_size/limit。
const LIST_PAGE_SIZE: usize = 20;
/// 全量加载时并发页数；实测 8 路能在 5 秒内取完丝之歌社区全部页面。
const LIST_FETCH_WORKERS: usize = 8;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct ThunderMod {
    #[serde(default)]
    pub namespace: String,
    #[serde(default)]
    pub name: String,
    /// 社区列表里的简短介绍
    #[serde(default)]
    pub description: String,
    /// README 原文（详情加载后才有）
    #[serde(default)]
    pub readme: String,
    #[serde(default)]
    pub icon_url: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub download_url: String,
    #[serde(default)]
    pub website_url: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub download_count: u64,
    #[serde(default)]
    pub rating_count: i64,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub categories: Vec<String>,
    /// 分类 ID，用于本地即时包含/排除筛选。
    #[serde(default)]
    pub category_ids: Vec<u32>,
    /// 依赖字符串 `Owner-Name-Version`
    #[serde(default)]
    pub dependencies: Vec<String>,
    /// 依赖是否已完整加载。列表页可能只有版本号，不能拿空依赖数组当“无依赖”。
    #[serde(default)]
    pub deps_loaded: bool,
    #[serde(default)]
    pub updated: String,
    /// Thunderstore `datetime_created`，本地“最新发布”排序用。
    #[serde(default)]
    pub created: String,
    #[serde(default)]
    pub is_pinned: bool,
    #[serde(default)]
    pub is_deprecated: bool,
    #[serde(default)]
    pub nsfw: bool,
}

pub fn page_url_for(namespace: &str, name: &str) -> String {
    format!("{BASE}/c/{COMMUNITY}/p/{namespace}/{name}/")
}

impl ThunderMod {
    pub fn key(&self) -> String {
        format!("{}-{}", self.namespace, self.name)
    }

    pub fn page_url(&self) -> String {
        page_url_for(&self.namespace, &self.name)
    }

    pub fn size_text(&self) -> String {
        if self.size >= 1024 * 1024 {
            format!("{:.1} MB", self.size as f64 / (1024.0 * 1024.0))
        } else if self.size > 0 {
            format!("{} KB", self.size / 1024)
        } else {
            "未知大小".to_string()
        }
    }
}

fn mod_version_label(namespace: &str, name: &str, version: &str) -> String {
    let version = version.trim();
    if version.is_empty() {
        format!("{namespace}-{name}")
    } else {
        format!("{namespace}-{name} v{version}")
    }
}

fn dependency_resolve_error(
    namespace: &str,
    name: &str,
    version: Option<&str>,
    error: &str,
) -> String {
    let label = mod_version_label(namespace, name, version.unwrap_or(""));
    format!("解析依赖 {label} 失败：{error}")
}

fn install_step_error(verb: &str, role: &str, item: &ThunderMod, error: &str) -> String {
    format!(
        "{verb}{role} {} 失败：{error}",
        mod_version_label(&item.namespace, &item.name, &item.version)
    )
}

/// v1 包索引里的单个版本。安装只需要版本、依赖串、直链和大小，README 不参与安装。
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct PackageIndexVersion {
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub created: String,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub dependencies: Vec<String>,
    #[serde(default)]
    pub download_url: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub website_url: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub icon_url: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct PackageIndexEntry {
    #[serde(default)]
    pub namespace: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub versions: Vec<PackageIndexVersion>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct PackageIndex {
    #[serde(default)]
    pub saved_at: u64,
    #[serde(default)]
    pub entries: Vec<PackageIndexEntry>,
}

/// 一次 Cyberstorm 列表请求的结果。全量加载时 `page` 表示已合并的页数。
#[derive(Clone, Debug, Default)]
pub struct ThunderListPage {
    pub mods: Vec<ThunderMod>,
    pub page: u32,
    pub total: usize,
}

/// Cyberstorm 列表的服务端查询条件；分页请求必须携带同一份条件。
#[derive(Clone, Debug)]
pub struct ThunderListFilter {
    pub query: String,
    pub ordering: String,
    pub included_categories: Vec<u32>,
    pub excluded_categories: Vec<u32>,
    pub section: String,
    pub deprecated: bool,
    pub nsfw: bool,
}

impl Default for ThunderListFilter {
    fn default() -> Self {
        Self {
            query: String::new(),
            ordering: "last-updated".to_string(),
            included_categories: Vec::new(),
            excluded_categories: Vec::new(),
            section: String::new(),
            deprecated: false,
            nsfw: false,
        }
    }
}

impl ThunderListFilter {
    /// 只有默认列表才写入本地缓存，避免搜索结果污染缓存。
    pub fn is_default(&self) -> bool {
        self.query.trim().is_empty()
            && self.ordering == "last-updated"
            && self.included_categories.is_empty()
            && self.excluded_categories.is_empty()
            && self.section.is_empty()
            && !self.deprecated
            && !self.nsfw
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct ThunderCategory {
    #[serde(default)]
    pub id: u32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub slug: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct ThunderSection {
    #[serde(default)]
    pub uuid: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub slug: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct ThunderFilters {
    pub categories: Vec<ThunderCategory>,
    pub sections: Vec<ThunderSection>,
}

/// 列表缓存指纹：启动时只需一页请求就能判断缓存是否还有效。
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct ThunderListMeta {
    pub total: usize,
    pub newest_updated: String,
    pub saved_at: u64,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct InstalledFile {
    /// 相对游戏根目录，统一用 `/` 分隔
    pub rel: String,
    pub sha256: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct InstalledRecord {
    pub key: String,
    pub name: String,
    pub namespace: String,
    pub version: String,
    pub folder: String,
    pub installed_at: String,
    /// BepInExPack 这类框架包：文件平铺在游戏根目录，不能按 plugins 子目录卸载。
    #[serde(default)]
    pub framework: bool,
    /// 本次安装实际写入的文件；卸载时按内容和路径精确删除。
    #[serde(default)]
    pub files: Vec<InstalledFile>,
    /// 详情简介：Thunderstore 包保存社区简介，本地安装的包保存 README 摘要或自动生成的说明。
    #[serde(default)]
    pub description: String,
    /// 完整说明：Thunderstore 详情 README 或本地包 README 全文，本地详情卡按在线页样式渲染。
    #[serde(default)]
    pub readme: String,
    /// 是否启用。停用按 r2modman 的做法给包内文件加 `.old` 后缀，BepInEx 只加载 `*.dll`。
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

fn default_enabled() -> bool {
    true
}

fn http_error(error: ureq::Error) -> String {
    match error {
        ureq::Error::Status(code, response) => {
            let body = response.into_string().unwrap_or_default();
            let message = serde_json::from_str::<Value>(&body)
                .ok()
                .and_then(|v| v.get("detail").and_then(Value::as_str).map(str::to_string))
                .unwrap_or_else(|| body.chars().take(160).collect());
            format!("Thunderstore 返回 HTTP {code}：{message}")
        }
        ureq::Error::Transport(transport) => format!("连接 Thunderstore 失败：{transport}"),
    }
}

fn get_json(url: &str) -> Result<Value, String> {
    // 必须按目标 URL 选路：thunderstore.io 在直连白名单里，不能固定走系统代理，
    // 否则用户代理规则一拦，所有列表/详情/README 页面都变成 HTTP 503。
    let mut last_error = String::new();
    for attempt in 0..3u32 {
        let response = net::agent_for(url)
            .get(url)
            .set("Accept", "application/json")
            .set("User-Agent", USER_AGENT)
            .call();
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                let retryable = matches!(
                    &error,
                    ureq::Error::Status(502 | 503 | 504, _)
                );
                last_error = http_error(error);
                if !retryable || attempt == 2 {
                    return Err(last_error);
                }
                std::thread::sleep(std::time::Duration::from_millis(200 * (attempt as u64 + 1)));
                continue;
            }
        };
        let text = response
            .into_string()
            .map_err(|e| format!("读取 Thunderstore 响应失败：{e}"))?;
        return serde_json::from_str::<Value>(&text).map_err(|e| {
            format!(
                "解析 Thunderstore 数据失败：{e}（前 120 字：{}）",
                text.chars().take(120).collect::<String>()
            )
        });
    }
    Err(last_error)
}

fn jstr(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

/// Thunderstore 查询参数编码；项目里没有 url 依赖，这里只做最小实现。
fn url_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn ju64(value: &Value, key: &str) -> u64 {
    value
        .get(key)
        .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
        .unwrap_or(0)
}

fn cache_path() -> PathBuf {
    // v2：旧文件名里的条目被旧版 merge_mods 锁死成首次下载的 updated/version，
    // 首屏用它排序、后台刷新后再按新值重排会瞬间跳变。换名让旧缓存一次性作废，
    // 由启动静默拉取重新写入「新值胜出」的缓存。
    config::silksong_cache_dir().join(format!("thunderstore-{COMMUNITY}.cache.v2.json"))
}

fn filters_cache_path() -> PathBuf {
    config::silksong_cache_dir().join(format!("thunderstore-{COMMUNITY}.filters.json"))
}

pub fn load_filters_cache() -> ThunderFilters {
    let text = std::fs::read_to_string(filters_cache_path()).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

fn save_filters_cache(filters: &ThunderFilters) {
    let path = filters_cache_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string(filters) {
        let _ = std::fs::write(path, text);
    }
}

/// 社区列表缓存常驻内存：安装时每个依赖都要查列表版本，不能每次都读盘解析 JSON。
static LIST_CACHE: OnceLock<Mutex<Option<Arc<Vec<ThunderMod>>>>> = OnceLock::new();

fn list_cache_slot() -> &'static Mutex<Option<Arc<Vec<ThunderMod>>>> {
    LIST_CACHE.get_or_init(|| Mutex::new(None))
}

fn ensure_list_cache() -> Arc<Vec<ThunderMod>> {
    let slot = list_cache_slot();
    if let Some(list) = slot.lock().unwrap().clone() {
        return list;
    }
    let text = std::fs::read_to_string(cache_path()).unwrap_or_default();
    let list = Arc::new(serde_json::from_str::<Vec<ThunderMod>>(&text).unwrap_or_default());
    *slot.lock().unwrap() = Some(list.clone());
    list
}

pub fn load_cache() -> Vec<ThunderMod> {
    ensure_list_cache().as_ref().clone()
}

/// 只查单个包的列表版本，不克隆整份列表（安装解析里每个依赖都会调用）。
fn cached_list_version(namespace: &str, name: &str) -> Option<String> {
    let target = format!("{namespace}-{name}");
    let list = ensure_list_cache();
    list.iter()
        .find(|m| m.key().eq_ignore_ascii_case(&target))
        .map(|m| m.version.clone())
        .filter(|version| !version.trim().is_empty())
}

fn save_cache(mods: &[ThunderMod]) {
    *list_cache_slot().lock().unwrap() = Some(Arc::new(mods.to_vec()));
    let path = cache_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(mods) {
        let _ = std::fs::write(path, text);
    }
}

fn cache_meta_path() -> PathBuf {
    config::silksong_cache_dir().join(format!("thunderstore-{COMMUNITY}.meta.json"))
}

pub fn load_cache_meta() -> ThunderListMeta {
    let text = std::fs::read_to_string(cache_meta_path()).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

fn save_cache_meta(meta: &ThunderListMeta) {
    let path = cache_meta_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string(meta) {
        let _ = std::fs::write(path, text);
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

fn list_meta_from_page(page: &ThunderListPage) -> ThunderListMeta {
    ThunderListMeta {
        total: page.total,
        newest_updated: page
            .mods
            .iter()
            .map(|m| m.updated.as_str())
            .max()
            .unwrap_or_default()
            .to_string(),
        saved_at: now_secs(),
    }
}

fn detail_cache_path(namespace: &str, name: &str) -> PathBuf {
    let safe = |s: &str| -> String {
        s.chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
            .collect()
    };
    config::silksong_cache_dir()
        .join("thunderstore")
        .join("details")
        .join(format!("{}-{}.json", safe(namespace), safe(name)))
}

/// 上次看过的包详情（含 README），用于选中时先显示、后台再刷新。
pub fn cached_detail(namespace: &str, name: &str) -> Option<ThunderMod> {
    let text = std::fs::read_to_string(detail_cache_path(namespace, name)).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let mut item: ThunderMod = serde_json::from_value(value.clone()).ok()?;
    if value.get("dependencies").is_some() {
        item.deps_loaded = true;
    }
    Some(item)
}

fn save_detail_cache(item: &ThunderMod) {
    let path = detail_cache_path(&item.namespace, &item.name);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string(item) {
        let _ = std::fs::write(path, text);
    }
}

fn package_index_path() -> PathBuf {
    config::silksong_cache_dir()
        .join("thunderstore")
        .join("package-index.json")
}

fn set_cached_package_index(index: PackageIndex) -> Arc<PackageIndex> {
    let shared = Arc::new(index);
    let slot = PACKAGE_INDEX.get_or_init(|| Mutex::new(None));
    *slot.lock().unwrap() = Some(shared.clone());
    shared
}

/// 启动时调用：磁盘上有 6 小时内的索引就直接用，否则后台刷新一次。
pub fn refresh_package_index_if_stale() {
    if cached_package_index().is_some() {
        return;
    }
    let _ = refresh_package_index();
}

pub fn cached_package_index() -> Option<Arc<PackageIndex>> {
    let slot = PACKAGE_INDEX.get_or_init(|| Mutex::new(None));
    if let Some(index) = slot.lock().unwrap().clone() {
        return Some(index);
    }
    let text = std::fs::read_to_string(package_index_path()).ok()?;
    let index: PackageIndex = serde_json::from_str(&text).ok()?;
    if now_secs().saturating_sub(index.saved_at) > PACKAGE_INDEX_TTL_SECS {
        return None;
    }
    Some(set_cached_package_index(index))
}

fn parse_package_index(value: &Value) -> PackageIndex {
    let list = value.as_array().cloned().unwrap_or_default();
    let mut entries = Vec::with_capacity(list.len());
    for package in list {
        let namespace = jstr(&package, "owner");
        let name = jstr(&package, "name");
        if namespace.is_empty() || name.is_empty() {
            continue;
        }
        let mut versions: Vec<PackageIndexVersion> = package
            .get("versions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|v| {
                let version = jstr(&v, "version_number");
                let download_url = jstr(&v, "download_url");
                if version.is_empty() || download_url.is_empty() {
                    return None;
                }
                let dependencies = v
                    .get("dependencies")
                    .and_then(Value::as_array)
                    .map(|list| {
                        list.iter()
                            .filter_map(|dep| dep.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                Some(PackageIndexVersion {
                    version,
                    created: jstr(&v, "date_created"),
                    active: v
                        .get("is_active")
                        .and_then(Value::as_bool)
                        .unwrap_or(true),
                    dependencies,
                    download_url,
                    size: ju64(&v, "file_size"),
                    website_url: jstr(&v, "website_url"),
                    description: jstr(&v, "description"),
                    icon_url: jstr(&v, "icon"),
                })
            })
            .collect();
        if versions.is_empty() {
            continue;
        }
        versions.sort_by(|a, b| b.created.cmp(&a.created).then_with(|| b.version.cmp(&a.version)));
        entries.push(PackageIndexEntry {
            namespace,
            name,
            versions,
        });
    }
    PackageIndex {
        saved_at: now_secs(),
        entries,
    }
}

pub fn refresh_package_index() -> Result<(), String> {
    // 这个响应约 53 MB，不能走元数据的 15 秒总超时；改用下载通道的读空闲超时。
    // r2modman 也是把整份包目录先落到本地，安装时只在本地查依赖。
    let bytes = net::fetch_bytes_with_progress_control(
        PACKAGE_INDEX_URL,
        &mut |_, _| {},
        &DownloadControl::default(),
    )?;
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|e| format!("解析 Thunderstore 包索引失败：{e}"))?;
    let index = parse_package_index(&value);
    if index.entries.is_empty() {
        return Err("Thunderstore 包索引是空的".to_string());
    }
    let path = package_index_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建索引目录失败：{e}"))?;
    }
    let text = serde_json::to_string(&index)
        .map_err(|e| format!("序列化 Thunderstore 包索引失败：{e}"))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("写入索引临时文件失败：{e}"))?;
    let _ = std::fs::remove_file(&path);
    std::fs::rename(&tmp, &path).map_err(|e| format!("保存 Thunderstore 包索引失败：{e}"))?;
    set_cached_package_index(index);
    Ok(())
}

fn thunder_mod_from_index(
    index: &PackageIndex,
    namespace: &str,
    name: &str,
    wanted_version: Option<&str>,
) -> Option<ThunderMod> {
    let entry = index.entries.iter().find(|entry| {
        entry.namespace.eq_ignore_ascii_case(namespace)
            && entry.name.eq_ignore_ascii_case(name)
    })?;
    // versions 已按 created 由新到旧排序，`find(active)` 即当前最新可用版本。
    // 依赖串里的版本只是「发布时快照」，通常落后于线上；若按它精确安装，会出现
    // 刚装完依赖就立刻显示「更新」的问题（例如 MonoDetour 被钉在 0.7.9）。
    // 因此优先取最新 active 版本，仅当该包没有 active 版本时才退回依赖串钉死的版本。
    let version = match wanted_version {
        Some(wanted) => entry
            .versions
            .iter()
            .find(|v| v.active)
            .or_else(|| {
                entry
                    .versions
                    .iter()
                    .find(|v| v.version.eq_ignore_ascii_case(wanted))
            })
            .or_else(|| entry.versions.first())?,
        None => entry
            .versions
            .iter()
            .find(|v| v.active)
            .or_else(|| entry.versions.first())?,
    };
    if version.download_url.is_empty() {
        return None;
    }
    Some(ThunderMod {
        namespace: entry.namespace.clone(),
        name: entry.name.clone(),
        version: version.version.clone(),
        download_url: version.download_url.clone(),
        size: version.size,
        website_url: version.website_url.clone(),
        description: version.description.clone(),
        icon_url: version.icon_url.clone(),
        author: entry.namespace.clone(),
        dependencies: version.dependencies.clone(),
        deps_loaded: true,
        ..Default::default()
    })
}

fn icon_cache_path(url: &str) -> PathBuf {
    config::silksong_cache_dir()
        .join("thunderstore")
        .join("icons")
        .join(format!("{}.png", sha256_hex(url.as_bytes())))
}

/// 图标按 URL 哈希落盘，重复启动不再逐张重新下载。
pub fn cached_icon_bytes(url: &str) -> Option<Vec<u8>> {
    let bytes = std::fs::read(icon_cache_path(url)).ok()?;
    (bytes.len() > 64).then_some(bytes)
}

pub fn cache_icon_bytes(url: &str, bytes: &[u8]) {
    if bytes.len() <= 64 {
        return;
    }
    let path = icon_cache_path(url);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, bytes);
}

/// Thunderstore 图标文件名形如 `Owner-Package-1.2.3.png`，列表接口本身不带版本字段。
pub fn version_from_icon_url(url: &str) -> String {
    let Some(file) = url.rsplit('/').next() else {
        return String::new();
    };
    let stem = file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file);
    stem.rsplit_once('-')
        .map(|(_, version)| version.to_string())
        .unwrap_or_default()
}

fn merge_mods(existing: Vec<ThunderMod>, incoming: Vec<ThunderMod>) -> Vec<ThunderMod> {
    let mut seen = HashSet::new();
    let mut list = Vec::new();
    // 新拉取的数据必须覆盖缓存同名条目：否则 updated/version/download_count 会被
    // 首次写入的旧值永久锁死。启动时先渲染旧缓存排序、后台拉取完成后又按新值重排，
    // 用户就会看到列表顺序瞬间跳变，「已安装」也会误跳成「更新」。
    // incoming 在前保证新值胜出；只在服务端这次没返回的缓存条目留作兜底。
    for m in incoming.into_iter().chain(existing) {
        if seen.insert(m.key().to_ascii_lowercase()) {
            list.push(m);
        }
    }
    list
}

fn parse_list_page(value: &Value, page: u32) -> ThunderListPage {
    let list = value
        .get("results")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mods: Vec<ThunderMod> = list
        .iter()
        .map(|v| {
            let category_list = v.get("categories").and_then(Value::as_array);
            let categories = category_list
                .map(|list| {
                    list.iter()
                        .filter_map(|c| c.get("name").and_then(Value::as_str).map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let category_ids = category_list
                .map(|list| list.iter().map(|c| ju64(c, "id") as u32).filter(|id| *id > 0).collect())
                .unwrap_or_default();
            let icon_url = jstr(v, "icon_url");
            ThunderMod {
                namespace: jstr(v, "namespace"),
                name: jstr(v, "name"),
                description: jstr(v, "description"),
                version: version_from_icon_url(&icon_url),
                icon_url,
                author: jstr(v, "namespace"),
                download_count: ju64(v, "download_count"),
                rating_count: ju64(v, "rating_count") as i64,
                size: ju64(v, "size"),
                categories,
                category_ids,
                updated: jstr(v, "last_updated"),
                created: jstr(v, "datetime_created"),
                is_pinned: v.get("is_pinned").and_then(Value::as_bool).unwrap_or(false),
                is_deprecated: v.get("is_deprecated").and_then(Value::as_bool).unwrap_or(false),
                // 列表接口用 is_nsfw；详情缓存里的旧字段名是 nsfw，两者都兼容。
                nsfw: v
                    .get("is_nsfw")
                    .or_else(|| v.get("nsfw"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                ..Default::default()
            }
        })
        .filter(|m| !m.name.is_empty() && !m.namespace.is_empty())
        .collect();
    ThunderListPage {
        mods,
        page,
        total: ju64(value, "count") as usize,
    }
}

/// 把列表条件编码进 URL；翻页时必须复用同一份构造结果。
fn listing_url(page: u32, filter: &ThunderListFilter) -> String {
    let mut params = vec![
        format!("page={page}"),
        format!("ordering={}", url_encode(&filter.ordering)),
    ];
    let query = filter.query.trim();
    if !query.is_empty() {
        params.push(format!("q={}", url_encode(query)));
    }
    for id in &filter.included_categories {
        params.push(format!("included_categories={id}"));
    }
    for id in &filter.excluded_categories {
        params.push(format!("excluded_categories={id}"));
    }
    if !filter.section.is_empty() {
        params.push(format!("section={}", url_encode(&filter.section)));
    }
    if filter.deprecated {
        params.push("deprecated=true".to_string());
    }
    if filter.nsfw {
        params.push("nsfw=true".to_string());
    }
    format!(
        "{BASE}/api/cyberstorm/listing/{COMMUNITY}/?{}",
        params.join("&")
    )
}

fn fetch_page_raw(page: u32, filter: &ThunderListFilter) -> Result<ThunderListPage, String> {
    let value = get_json(&listing_url(page, filter))?;
    Ok(parse_list_page(&value, page))
}

fn cached_page(page: u32, total: usize) -> Result<ThunderListPage, String> {
    let cached = load_cache();
    if cached.is_empty() {
        Err("Thunderstore 社区列表是空的".to_string())
    } else {
        Ok(ThunderListPage {
            mods: cached,
            page,
            total,
        })
    }
}

fn page_count(total: usize) -> u32 {
    total.div_ceil(LIST_PAGE_SIZE).max(1) as u32
}

fn combine_pages(mut pages: Vec<ThunderListPage>, total: usize) -> ThunderListPage {
    pages.sort_by_key(|p| p.page);
    let fetched = pages.len() as u32;
    let mut seen = HashSet::new();
    let mods = pages
        .into_iter()
        .flat_map(|p| p.mods)
        .filter(|m| seen.insert(m.key().to_ascii_lowercase()))
        .collect();
    ThunderListPage {
        mods,
        page: fetched,
        total,
    }
}

/// 一次性取回当前条件下的全部包：首页确定总数后，其余页并发拉取。
/// 接口不支持 page_size/limit，只能并行翻页；8 路并发实测 471 个包约 4.4 秒。
pub fn fetch_all_filtered(filter: &ThunderListFilter) -> Result<ThunderListPage, String> {
    let first = match fetch_page_raw(1, filter) {
        Ok(page) => page,
        Err(error) => {
            if filter.is_default() {
                return cached_page(1, 0);
            }
            return Err(error);
        }
    };
    let total = first.total;
    let fresh_meta = list_meta_from_page(&first);
    let pages = page_count(total);
    let mut collected = vec![first];

    if pages > 1 {
        let (tx, rx) = mpsc::channel::<u32>();
        for page in 2..=pages {
            let _ = tx.send(page);
        }
        drop(tx);

        let rx = Arc::new(Mutex::new(rx));
        let fetched = Arc::new(Mutex::new(Vec::new()));
        thread::scope(|scope| {
            for _ in 0..LIST_FETCH_WORKERS.min((pages - 1) as usize) {
                let rx = Arc::clone(&rx);
                let fetched = Arc::clone(&fetched);
                let filter = filter.clone();
                scope.spawn(move || loop {
                    let Ok(page) = rx.lock().unwrap().recv() else {
                        break;
                    };
                    // 单页偶发失败时重试一次；仍失败就跳过，不让整批列表被一页拖垮。
                    for _ in 0..2 {
                        if let Ok(data) = fetch_page_raw(page, &filter) {
                            fetched.lock().unwrap().push(data);
                            break;
                        }
                    }
                });
            }
        });
        if let Ok(rest) = Arc::try_unwrap(fetched) {
            if let Ok(rest) = rest.into_inner() {
                collected.extend(rest);
            }
        }
    }

    let combined = combine_pages(collected, total);
    // 只有默认列表写缓存，搜索/筛选结果不能污染下次启动的首屏。
    if filter.is_default() && !combined.mods.is_empty() {
        save_cache(&merge_mods(load_cache(), combined.mods.clone()));
        save_cache_meta(&fresh_meta);
    }
    Ok(combined)
}

/// 社区可用的分类 ID 与预设分区，用于填充筛选菜单。
pub fn fetch_filters() -> Result<ThunderFilters, String> {
    let value = get_json(&format!(
        "{BASE}/api/cyberstorm/community/{COMMUNITY}/filters/"
    ))?;
    let data = value.get("data").unwrap_or(&value);
    let categories = data
        .get("package_categories")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .map(|v| ThunderCategory {
                    id: ju64(v, "id") as u32,
                    name: jstr(v, "name"),
                    slug: jstr(v, "slug"),
                })
                .filter(|c| c.id > 0 && !c.name.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let sections = data
        .get("sections")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .map(|v| ThunderSection {
                    uuid: jstr(v, "uuid"),
                    name: jstr(v, "name"),
                    slug: jstr(v, "slug"),
                })
                .filter(|s| !s.uuid.is_empty() && !s.name.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let filters = ThunderFilters { categories, sections };
    save_filters_cache(&filters);
    Ok(filters)
}

/// 包详情：Cyberstorm 给版本/依赖/下载直链，Experimental 给 README 原文。
pub fn fetch_detail(namespace: &str, name: &str) -> Result<ThunderMod, String> {
    fetch_detail_with_hint(namespace, name, "")
}

/// Experimental 包接口返回的是 `Namespace-Name-Version` 字符串数组。
fn experimental_dependencies(value: &Value) -> Vec<String> {
    value
        .get("dependencies")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .filter(|dep| !dep.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Cyberstorm 偶尔会给出 `dependency_count > dependencies.len()`（包数组漏项）。
/// 这时用 Experimental 列表补全，否则保持原列表和顺序。
fn reconcile_dependencies(
    primary: Vec<String>,
    declared_count: Option<usize>,
    fallback: Vec<String>,
) -> Vec<String> {
    let incomplete = declared_count.map(|count| primary.len() < count).unwrap_or(false);
    let chosen = if incomplete && fallback.len() > primary.len() {
        fallback
    } else {
        primary
    };
    let mut seen = HashSet::new();
    chosen
        .into_iter()
        .filter(|dep| seen.insert(dep.clone()))
        .collect()
}

/// 把 Cyberstorm listing 接口返回的 JSON 解析成统一结构（不含 README）。
fn parse_cyberstorm_detail(namespace: &str, name: &str, value: &Value) -> ThunderMod {
    let data = value.get("data").unwrap_or(value);
    let version = jstr(data, "latest_version_number");
    let dependencies: Vec<String> = data
        .get("dependencies")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|v| {
                    serde_json::from_value::<ThunderDep>(v.clone())
                        .ok()
                        .map(|d| format!("{}-{}-{}", d.namespace, d.name, d.version_number))
                })
                .collect()
        })
        .unwrap_or_default();
    let categories = data
        .get("categories")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|c| c.get("name").and_then(Value::as_str).map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    ThunderMod {
        namespace: namespace.to_string(),
        name: name.to_string(),
        description: jstr(data, "description"),
        icon_url: jstr(data, "icon_url"),
        version,
        download_url: jstr(data, "download_url"),
        website_url: jstr(data, "website_url"),
        author: data
            .get("team")
            .and_then(|t| t.get("name").and_then(Value::as_str))
            .unwrap_or(namespace)
            .to_string(),
        download_count: ju64(data, "download_count"),
        rating_count: ju64(data, "rating_count") as i64,
        size: ju64(data, "size"),
        categories,
        dependencies,
        deps_loaded: true,
        updated: jstr(data, "version_created"),
        is_pinned: data.get("is_pinned").and_then(Value::as_bool).unwrap_or(false),
        is_deprecated: data.get("is_deprecated").and_then(Value::as_bool).unwrap_or(false),
        nsfw: data.get("nsfw").and_then(Value::as_bool).unwrap_or(false),
        ..Default::default()
    }
}

fn declared_dependency_count(value: &Value) -> Option<usize> {
    let data = value.get("data").unwrap_or(value);
    data.get("dependency_count")
        .and_then(Value::as_u64)
        .map(|count| count as usize)
}

/// Cyberstorm 的 dependency_count 偶尔大于实际依赖数组（包数组漏项），用 Experimental 补全。
fn fill_missing_dependencies(item: &mut ThunderMod, value: &Value, declared_count: Option<usize>) {
    if declared_count
        .map(|count| item.dependencies.len() < count)
        .unwrap_or(false)
        && !item.version.is_empty()
    {
        let package_url = format!(
            "{BASE}/api/experimental/package/{}/{}/{}/",
            item.namespace, item.name, item.version
        );
        if let Ok(package_value) = get_json(&package_url) {
            item.dependencies = reconcile_dependencies(
                item.dependencies.clone(),
                declared_count,
                experimental_dependencies(&package_value),
            );
        }
    }
}

/// 安装路径专用：只取版本 / 依赖 / 下载直链，不拉 README，少一次请求。
/// 写入详情缓存供后续安装复用；若缓存里已有同版本的 README 则保留，详情页后台刷新时再补齐。
fn fetch_install_detail(namespace: &str, name: &str) -> Result<ThunderMod, String> {
    let detail_url = format!(
        "{BASE}/api/cyberstorm/listing/{COMMUNITY}/{namespace}/{name}/"
    );
    let value = get_json(&detail_url)?;
    let mut item = parse_cyberstorm_detail(namespace, name, &value);
    fill_missing_dependencies(&mut item, &value, declared_dependency_count(&value));
    if let Some(old) = cached_detail(namespace, name) {
        if old.version.eq_ignore_ascii_case(&item.version) && !old.readme.trim().is_empty() {
            item.readme = old.readme;
        }
    }
    save_detail_cache(&item);
    Ok(item)
}

/// 已知版本时把详情和 README 两个请求并行发出，省掉一次往返等待。
pub fn fetch_detail_with_hint(
    namespace: &str,
    name: &str,
    version_hint: &str,
) -> Result<ThunderMod, String> {
    let detail_url = format!(
        "{BASE}/api/cyberstorm/listing/{COMMUNITY}/{namespace}/{name}/"
    );
    let hinted_readme_url = if version_hint.is_empty() {
        None
    } else {
        Some(format!(
            "{BASE}/api/experimental/package/{namespace}/{name}/{version_hint}/readme/"
        ))
    };

    // 两个请求互不依赖（版本已从列表图标 URL 得到），并行发出。
    let (value, readme_result) = if let Some(readme_url) = &hinted_readme_url {
        let (detail, readme) = std::thread::scope(|scope| {
            let detail = scope.spawn(|| get_json(&detail_url));
            let readme = scope.spawn(|| get_json(readme_url));
            (detail.join(), readme.join())
        });
        let detail = detail.map_err(|_| "Thunderstore 详情请求线程异常".to_string())?;
        (detail, readme.ok().and_then(Result::ok))
    } else {
        (Ok(get_json(&detail_url)?), None)
    };
    let value = value?;

    let mut item = parse_cyberstorm_detail(namespace, name, &value);
    fill_missing_dependencies(&mut item, &value, declared_dependency_count(&value));
    let version = item.version.clone();

    let mut readme = readme_result.and_then(|value| {
        let markdown = jstr(&value, "markdown");
        (!markdown.is_empty()).then_some(markdown)
    });
    // 图标 URL 里的版本可能滞后；详情返回的版本不同就补拉一次。
    if readme.is_none() && !version.is_empty() && version != version_hint {
        let url = format!(
            "{BASE}/api/experimental/package/{namespace}/{name}/{version}/readme/"
        );
        readme = get_json(&url).ok().and_then(|value| {
            let markdown = jstr(&value, "markdown");
            (!markdown.is_empty()).then_some(markdown)
        });
    }
    item.readme = readme.unwrap_or_default();
    save_detail_cache(&item);
    Ok(item)
}

#[derive(Deserialize)]
struct ThunderDep {
    #[serde(default)]
    namespace: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    version_number: String,
}

/// Thunderstore 包体实际放在 ccdn，不依赖 `thunderstore.io/package/download/...` 的 302 跳转。
fn thunderstore_cdn_url(file_name: &str) -> Option<String> {
    let name = file_name.trim();
    if name.len() <= 4
        || !name.ends_with(".zip")
        || name.chars().any(|c| matches!(c, '/' | '\\' | '?' | '#' | ' '))
    {
        return None;
    }
    Some(format!(
        "https://ccdn.thunderstore.io/live/repository/packages/{name}"
    ))
}

/// 下载到丝之歌专用缓存目录的 `thunderstore/`，带进度；`.part` 写完原子改名。
/// urls 按顺序尝试：CDN 直链优先，官方跳转入口兜底。
pub fn download_package(
    urls: &[String],
    file_name: &str,
    progress: &mut dyn FnMut(u64, u64),
    control: &DownloadControl,
) -> Result<PathBuf, String> {
    let dir = config::silksong_download_dir().join("thunderstore");
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建下载目录失败：{e}"))?;
    let safe: String = file_name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '_' })
        .collect();
    let safe = if safe.is_empty() { "mod.zip".to_string() } else { safe };
    let target = dir.join(&safe);
    let part = dir.join(format!("{safe}.part"));
    if target.is_file() && std::fs::metadata(&target).map(|m| m.len() > 128).unwrap_or(false) {
        let len = std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
        progress(len, len);
        return Ok(target);
    }
    let mut errors = Vec::new();
    let mut downloaded = None;
    for url in urls {
        if url.trim().is_empty() {
            continue;
        }
        match net::fetch_bytes_with_progress_control(url, progress, control) {
            Ok(bytes) => {
                downloaded = Some(bytes);
                break;
            }
            Err(e) if net::is_cancelled(&e) => {
                let _ = std::fs::remove_file(&part);
                return Err(e);
            }
            Err(e) => errors.push(e),
        }
    }
    let bytes = downloaded.ok_or_else(|| {
        if errors.is_empty() {
            "没有可用的下载源".to_string()
        } else {
            format!("所有下载源都失败（{}）", errors.join("；"))
        }
    })?;
    if bytes.len() < 128 || bytes.starts_with(b"<") {
        return Err("下载到的不是 Mod 压缩包（服务器返回了网页）".to_string());
    }
    std::fs::write(&part, &bytes).map_err(|e| format!("写入下载文件失败：{e}"))?;
    let _ = std::fs::remove_file(&target);
    std::fs::rename(&part, &target).map_err(|e| format!("保存下载文件失败：{e}"))?;
    Ok(target)
}

fn metadata_path(game_root: &Path) -> PathBuf {
    paths::thunderstore_meta_file(game_root)
}

/// 旧版安装记录位置：`BepInEx/plugins/.km-thunderstore.json`；只用于读取迁移前的数据。
fn legacy_metadata_path(game_root: &Path) -> PathBuf {
    game_root
        .join("BepInEx")
        .join("plugins")
        .join(".km-thunderstore.json")
}

/// 读取安装记录：优先 `BepInEx/.km-thunderstore.json`，没有时兼容读取旧版 plugins 下的文件。
fn read_records_at(game_root: &Path) -> HashMap<String, InstalledRecord> {
    let new_path = metadata_path(game_root);
    if new_path.is_file() {
        return read_records(&new_path);
    }
    read_records(&legacy_metadata_path(game_root))
}

/// 当前生效的框架本体是否在磁盘上（方案模式下只看当前方案自己的 BepInEx 和加载器）。
fn framework_on_disk(root: &Path) -> bool {
    root.join("BepInEx").join("core").is_dir()
        || root.join("winhttp.dll").is_file()
        || root.join("doorstop_config.ini").is_file()
}

fn doorstop_enabled_on_disk(root: &Path) -> bool {
    let text = std::fs::read_to_string(root.join("doorstop_config.ini")).unwrap_or_default();
    let mut in_general = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_general = trimmed[1..trimmed.len() - 1].eq_ignore_ascii_case("general");
            continue;
        }
        if in_general {
            if let Some((key, value)) = trimmed.split_once('=') {
                if key.trim().eq_ignore_ascii_case("enabled") {
                    return !value.trim().eq_ignore_ascii_case("false");
                }
            }
        }
    }
    true
}

/// 框架在磁盘上但当前方案记录里没有框架条目时（例如手动放了 BepInEx），
/// 补一条固定 key 的框架记录；不再跨方案借用，避免新旧框架包随机切换。
fn synthetic_framework_record(root: &Path) -> InstalledRecord {
    InstalledRecord {
        key: "silksong_modding-BepInExPack_Silksong".to_string(),
        name: "BepInExPack_Silksong".to_string(),
        namespace: "silksong_modding".to_string(),
        version: String::new(),
        folder: "BepInExPack".to_string(),
        installed_at: String::new(),
        framework: true,
        files: Vec::new(),
        description: "BepInEx modloader, preconfigured and ready to use for Silksong".to_string(),
        readme: String::new(),
        enabled: doorstop_enabled_on_disk(root),
    }
}

/// 同一个方案里可能同时留着旧包和新包两条框架记录；固定保留当前社区那条，
/// 避免本地列表出现重复框架，也避免遍历顺序随机导致「已安装」状态闪烁。
fn normalize_framework_records(list: &mut Vec<InstalledRecord>) {
    let is_framework = |record: &InstalledRecord| record.framework || is_framework_key(&record.key);
    if list.iter().filter(|r| is_framework(r)).count() <= 1 {
        return;
    }
    let mut keep: Option<usize> = None;
    let mut fallback: Option<(usize, String)> = None;
    let mut index = 0usize;
    for record in list.iter().filter(|r| is_framework(r)) {
        if record
            .key
            .eq_ignore_ascii_case("silksong_modding-BepInExPack_Silksong")
        {
            keep = Some(index);
            break;
        }
        if fallback
            .as_ref()
            .map_or(true, |(_, key)| record.key < *key)
        {
            fallback = Some((index, record.key.clone()));
        }
        index += 1;
    }
    let keep = keep.or_else(|| fallback.map(|(index, _)| index)).unwrap_or(0);
    let mut index = 0usize;
    list.retain(|record| {
        if !is_framework(record) {
            return true;
        }
        let keep_it = index == keep;
        index += 1;
        keep_it
    });
}

fn read_records(path: &Path) -> HashMap<String, InstalledRecord> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    serde_json::from_str::<HashMap<String, InstalledRecord>>(&text).unwrap_or_default()
}

/// 用户在文件夹里手动删掉 Mod 后，安装记录不能继续把它显示为“已安装”。
/// 有 files 时按文件是否还在判断；老记录按 BepInEx 常见子目录判断；无法判断的保留。
fn record_still_installed(root: &Path, record: &InstalledRecord) -> bool {
    if !record.files.is_empty() {
        return record
            .files
            .iter()
            .any(|file| root.join(&file.rel).is_file());
    }
    if record.framework {
        return framework_on_disk(root);
    }
    if !record.folder.is_empty() && !record.folder.starts_with('(') {
        return ["plugins", "patchers", "core", "monomod"]
            .into_iter()
            .any(|sub| root.join("BepInEx").join(sub).join(&record.folder).is_dir());
    }
    true
}

fn record_covers_plugin_dir(record: &InstalledRecord, folder: &str) -> bool {
    if record.framework || record.folder.starts_with('(') {
        return false;
    }
    if record.folder.eq_ignore_ascii_case(folder) {
        return true;
    }
    let prefix = format!("BepInEx/plugins/{folder}/").to_ascii_lowercase();
    record.files.iter().any(|file| {
        file.rel.replace('\\', "/").to_ascii_lowercase().starts_with(&prefix)
    })
}

fn record_covers_loose_dll(record: &InstalledRecord, rel: &str) -> bool {
    let rel = rel.replace('\\', "/").to_ascii_lowercase();
    record.files.iter().any(|file| {
        let known = file.rel.replace('\\', "/").to_ascii_lowercase();
        known == rel
            || known.strip_suffix(".old") == Some(rel.as_str())
            || rel.strip_suffix(".old") == Some(known.as_str())
    })
}

fn plugin_files_enabled(files: &[PathBuf]) -> bool {
    let dll_name = |path: &Path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .map(|name| name.to_ascii_lowercase())
            .unwrap_or_default()
    };
    if files.iter().any(|path| dll_name(path).ends_with(".dll")) {
        return true;
    }
    !files.iter().any(|path| dll_name(path).ends_with(".dll.old"))
}

/// 扫描 `BepInEx/plugins` 本身，把用户手动放进去的 Mod 也纳入本地列表。
/// 丝之歌与空洞骑士不同：插件可以直接是散装 `*.dll`，不必先套一层文件夹。
fn scan_plugins(root: &Path, known: &[InstalledRecord]) -> Vec<InstalledRecord> {
    let plugins = root.join("BepInEx").join("plugins");
    let Ok(entries) = std::fs::read_dir(&plugins) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let mut loose: Vec<(String, String, bool)> = Vec::new();

    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            let files = collect_files_recursive(&path);
            if files.is_empty() {
                continue;
            }
            if known.iter().any(|record| record_covers_plugin_dir(record, &name)) {
                continue;
            }
            let key = format!("local-dir-{name}");
            if !seen.insert(key.clone()) {
                continue;
            }
            found.push(InstalledRecord {
                key,
                name: name.clone(),
                namespace: "手动安装".to_string(),
                version: String::new(),
                folder: name,
                installed_at: String::new(),
                framework: false,
                files: Vec::new(),
                description: "手动放入 BepInEx/plugins 的 Mod。".to_string(),
                readme: String::new(),
                enabled: plugin_files_enabled(&files),
            });
            continue;
        }
        if !path.is_file() {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        let (stem, enabled) = if lower.ends_with(".dll.old") {
            (name[..name.len() - 8].to_string(), false)
        } else if lower.ends_with(".dll") {
            (name[..name.len() - 4].to_string(), true)
        } else {
            continue;
        };
        if stem.is_empty() {
            continue;
        }
        let rel = path_to_rel(root, &path)
            .unwrap_or_else(|| format!("BepInEx/plugins/{name}"));
        if known.iter().any(|record| record_covers_loose_dll(record, &rel)) {
            continue;
        }
        if let Some(slot) = loose.iter_mut().find(|(existing, _, _)| {
            existing.eq_ignore_ascii_case(&stem)
        }) {
            if enabled {
                *slot = (stem, rel, true);
            }
        } else {
            loose.push((stem, rel, enabled));
        }
    }

    for (stem, rel, enabled) in loose {
        let key = format!("local-dll-{stem}");
        if !seen.insert(key.clone()) {
            continue;
        }
        found.push(InstalledRecord {
            key,
            name: stem,
            namespace: "手动安装".to_string(),
            version: String::new(),
            folder: String::new(),
            installed_at: String::new(),
            framework: false,
            files: vec![InstalledFile { rel, sha256: String::new() }],
            description: "手动放入 BepInEx/plugins 的 DLL。".to_string(),
            readme: String::new(),
            enabled,
        });
    }
    found
}

fn stored_records(root: &Path) -> Vec<InstalledRecord> {
    let map = read_records_at(root);
    let mut list: Vec<InstalledRecord> = map
        .into_values()
        .filter(|record| record_still_installed(root, record))
        .collect();
    normalize_framework_records(&mut list);
    if !list.iter().any(|r| r.framework || is_framework_key(&r.key)) && framework_on_disk(root) {
        list.push(synthetic_framework_record(root));
    }
    list
}

fn is_scanned_key(key: &str) -> bool {
    key.starts_with("local-dir-") || key.starts_with("local-dll-")
}

/// 扫描记录只用于展示用户手动放入的文件，不能和真实安装记录并存。
/// 否则同一个 Mod 会多出一条“手动安装”的重复项，盖掉真正的一键安装角标。
fn drop_shadowed_scanned(records: &mut Vec<InstalledRecord>) {
    let real: Vec<InstalledRecord> = records
        .iter()
        .filter(|record| !is_scanned_key(&record.key))
        .cloned()
        .collect();
    if real.is_empty() {
        return;
    }
    records.retain(|record| {
        if !is_scanned_key(&record.key) {
            return true;
        }
        let folder = record.key.strip_prefix("local-dir-").unwrap_or(&record.folder);
        let covered_by_folder = !folder.is_empty()
            && real
                .iter()
                .any(|r| !r.framework && r.folder.eq_ignore_ascii_case(folder));
        let covered_by_files = record.files.iter().any(|scanned| {
            real.iter()
                .any(|r| record_covers_loose_dll(r, &scanned.rel))
        });
        !(covered_by_folder || covered_by_files)
    });
}

fn installed_records(game_root: &str) -> Vec<InstalledRecord> {
    if game_root.trim().is_empty() {
        return Vec::new();
    }
    let root = Path::new(game_root);
    let mut list = stored_records(root);
    drop_shadowed_scanned(&mut list);
    let scanned = scan_plugins(root, &list);
    list.extend(scanned);
    sort_installed_records(&mut list);
    list
}

pub fn load_installed(game_root: &str) -> Vec<InstalledRecord> {
    let list = installed_records(game_root);
    cleanup_empty_dirs(game_root);
    list
}

/// 只读的已安装快照：给实时刷新判断“外部是否新增/删除 Mod”用。
/// 不调用 `cleanup_empty_dirs`，避免后台轮询替用户删掉刚建好还没放文件的空目录。
pub fn installed_snapshot(game_root: &str) -> Vec<(String, String, String, bool)> {
    let mut list: Vec<_> = installed_records(game_root)
        .into_iter()
        .map(|record| (record.key, record.name, record.version, record.enabled))
        .collect();
    list.sort();
    list
}

/// 安装来源：Thunderstore 在线安装算一键安装；本地文件导入和插件目录扫描都算手动安装。
pub fn install_source(record: &InstalledRecord) -> crate::backend::mods::ModSource {
    use crate::backend::mods::ModSource;

    let key = record.key.to_ascii_lowercase();
    if key.starts_with("local-") || matches!(record.namespace.as_str(), "本地安装" | "手动安装") {
        ModSource::Manual
    } else {
        ModSource::OneClick
    }
}

/// 配置文件会被游戏或配置管理器正常改写，不能当成「手动覆盖」的证据。
fn is_user_editable_install_file(rel: &str) -> bool {
    let normalized = rel.replace('\\', "/").to_ascii_lowercase();
    normalized.starts_with("bepinex/config/")
}

/// 在线安装后文件被手动覆盖时，元数据虽在，也不能再算「一键安装」。
/// 老记录没有文件哈希时保持原判定；框架包可能共享文件，不参与这个判定。
pub fn effective_source(
    game_root: &std::path::Path,
    record: &InstalledRecord,
) -> crate::backend::mods::ModSource {
    use crate::backend::mods::ModSource;

    if install_source(record) == ModSource::Manual || record.files.is_empty() || record.framework {
        return install_source(record);
    }
    // 同一路径被包内重复条目覆盖时，记录里可能留下多条 rel；只有最后写入的那条代表磁盘内容。
    let mut latest: HashMap<String, &InstalledFile> = HashMap::new();
    for file in &record.files {
        latest.insert(file.rel.to_ascii_lowercase(), file);
    }
    let intact = latest.values().all(|file| {
        if file.sha256.trim().is_empty()
            || is_user_editable_install_file(&file.rel)
            || is_metadata_entry(std::path::Path::new(&file.rel))
        {
            return true;
        }
        file_sha256(&game_root.join(&file.rel))
            .as_deref()
            .is_some_and(|hash| hash.eq_ignore_ascii_case(&file.sha256))
    });
    if intact {
        ModSource::OneClick
    } else {
        ModSource::Manual
    }
}

/// 安装时间相同的包必须再按唯一键排序：记录底层是 HashMap，
/// 只按 installed_at 排会把同日安装项的相对顺序交给随机哈希，刷新一次就乱一次。
fn sort_installed_records(list: &mut [InstalledRecord]) {
    list.sort_by(|a, b| {
        b.installed_at
            .cmp(&a.installed_at)
            .then_with(|| a.key.cmp(&b.key))
    });
}

fn load_records_map(game_root: &Path) -> HashMap<String, InstalledRecord> {
    let mut map = read_records_at(game_root);
    if !map
        .values()
        .any(|r| r.framework || is_framework_key(&r.key))
        && framework_on_disk(game_root)
    {
        let framework = synthetic_framework_record(game_root);
        map.insert(framework.key.clone(), framework);
    }
    map
}

fn local_plugin_targets(root: &Path, key: &str) -> Option<Vec<PathBuf>> {
    let safe = |name: &str| {
        !name.is_empty()
            && name != "."
            && name != ".."
            && !name.contains('/')
            && !name.contains('\\')
            && !name.contains('\0')
    };
    if let Some(folder) = key.strip_prefix("local-dir-") {
        if !safe(folder) {
            return None;
        }
        let dir = root.join("BepInEx").join("plugins").join(folder);
        if !dir.is_dir() {
            return None;
        }
        return Some(collect_files_recursive(&dir));
    }
    if let Some(stem) = key.strip_prefix("local-dll-") {
        if !safe(stem) {
            return None;
        }
        let plugins = root.join("BepInEx").join("plugins");
        let mut paths = Vec::new();
        let dll = plugins.join(format!("{stem}.dll"));
        let old = plugins.join(format!("{stem}.dll.old"));
        if dll.is_file() {
            paths.push(dll);
        }
        if old.is_file() {
            paths.push(old);
        }
        return Some(paths);
    }
    None
}

fn set_local_plugin_enabled(root: &Path, key: &str, enabled: bool) -> Result<(), String> {
    let paths = local_plugin_targets(root, key)
        .ok_or_else(|| format!("找不到本地 Mod：{key}"))?;
    for path in paths {
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let disabled = name.to_ascii_lowercase().ends_with(".old");
        let target = if enabled {
            if !disabled {
                continue;
            }
            path.with_file_name(&name[..name.len() - 4])
        } else {
            if disabled {
                continue;
            }
            path.with_file_name(format!("{name}.old"))
        };
        if target.exists() {
            return Err(format!("目标文件已存在：{}", target.display()));
        }
        std::fs::rename(&path, &target)
            .map_err(|e| format!("重命名 {} 失败：{e}", path.display()))?;
    }
    Ok(())
}

/// BepInEx 5 只加载 `BepInEx/plugins` 下递归找到的 `*.dll`（见 TypeLoader::FindPluginTypes）。
/// 因此停用一个 Mod 最稳妥的办法和 r2modman 一样：给包内每个文件名加 `.old` 后缀，
/// 启用时再去掉。文件还在原位置，安装记录、打开文件夹、卸载都不需要改路径规则。
pub fn set_mod_enabled(game_root: &str, key: &str, enabled: bool) -> Result<(), String> {
    if game_root.trim().is_empty() {
        return Err("还没有选择游戏目录".to_string());
    }
    let root = Path::new(game_root);
    // 启停会重写整份安装记录，必须与安装/卸载串行，否则会读旧表覆盖掉并发写入的记录。
    let _guard = RECORD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut map = load_records_map(root);
    if !map.contains_key(key) {
        return set_local_plugin_enabled(root, key, enabled);
    }
    let current = map
        .get(key)
        .ok_or_else(|| format!("安装记录里没有 {key}"))?;
    if current.enabled == enabled {
        return Ok(());
    }
    let is_framework = current.framework;

    if is_framework {
        // BepInExPack 是框架包，没有独立的 plugins 子目录；通过 Doorstop 总开关停用。
        set_doorstop_enabled(root, enabled)?;
        // 记录里可能有多个框架包条目，它们共用这一个开关。
        for record in map.values_mut().filter(|r| r.framework) {
            record.enabled = enabled;
        }
    } else {
        let record = map.get_mut(key).ok_or_else(|| format!("安装记录里没有 {key}"))?;
        let mut paths: Vec<PathBuf> = if record.files.is_empty() {
            // 老记录没有 files，只能按约定目录兜底；但 BepInEx 不只会装到 plugins，
            // patchers / core / monomod 下的包同样要能右键停用。
            let folder = if record.folder.is_empty() || record.folder.starts_with('(') {
                key.split_once('-').map(|(_, name)| name.to_string()).unwrap_or_default()
            } else {
                record.folder.clone()
            };
            let bases: Vec<PathBuf> = ["plugins", "patchers", "core", "monomod"]
                .into_iter()
                .map(|sub| root.join("BepInEx").join(sub).join(&folder))
                .filter(|dir| dir.is_dir())
                .collect();
            if bases.is_empty() {
                return Err(format!("找不到 {folder} 的安装目录"));
            }
            let mut found = Vec::new();
            for base in bases {
                found.extend(collect_files_recursive(&base));
            }
            found
        } else {
            // 新记录带 rel，直接用真实安装路径；不要假设它一定在 plugins 下。
            record.files.iter().map(|f| root.join(&f.rel)).collect()
        };
        paths.sort();
        let mut rel_updates: Vec<(String, String)> = Vec::new();
        for path in paths {
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let disabled = name.to_ascii_lowercase().ends_with(".old");
            let target = if enabled {
                if !disabled {
                    continue;
                }
                path.with_file_name(&name[..name.len() - 4])
            } else {
                if disabled {
                    continue;
                }
                path.with_file_name(format!("{name}.old"))
            };
            if target == path {
                continue;
            }
            if !path.is_file() {
                // 已经改过名的文件：记录里的 rel 仍然要同步，避免卸载时漏掉。
                if target.is_file() {
                    if let (Some(from), Some(to)) = (path_to_rel(root, &path), path_to_rel(root, &target)) {
                        rel_updates.push((from, to));
                    }
                }
                continue;
            }
            if target.exists() {
                return Err(format!("目标文件已存在：{}", target.display()));
            }
            std::fs::rename(&path, &target)
                .map_err(|e| format!("重命名 {} 失败：{e}", path.display()))?;
            if let (Some(from), Some(to)) = (path_to_rel(root, &path), path_to_rel(root, &target)) {
                rel_updates.push((from, to));
            }
        }
        for file in &mut record.files {
            if let Some((_, to)) = rel_updates.iter().find(|(from, _)| *from == file.rel) {
                file.rel = to.clone();
            }
        }
        record.enabled = enabled;
    }
    let list: Vec<InstalledRecord> = map.into_values().collect();
    save_installed(root, &list)
}

/// 找到某个已安装 Mod 在 `BepInEx/config` 下的 `.cfg` 配置文件。
///
/// 优先用安装记录里真实落地的相对路径——停用后的文件会变成 `*.cfg.old`；
/// 老记录没有 `files` 时再按插件目录名 / 包名扫描配置目录。框架包没有自己的配置，直接返回 None。
pub fn find_config_file(game_root: &str, record: &InstalledRecord) -> Option<PathBuf> {
    if record.framework || game_root.trim().is_empty() {
        return None;
    }
    let root = Path::new(game_root);
    let config_dir = root.join("BepInEx").join("config");

    for file in &record.files {
        let rel = file.rel.replace('\\', "/");
        let Some(inside) = rel.strip_prefix("BepInEx/config/") else {
            continue;
        };
        let plain = inside.strip_suffix(".old").unwrap_or(inside);
        if !plain.to_ascii_lowercase().ends_with(".cfg") {
            continue;
        }
        let recorded = root.join(&rel);
        if recorded.is_file() {
            return Some(recorded);
        }
        let fallback = config_dir.join(plain);
        if fallback.is_file() {
            return Some(fallback);
        }
    }

    let entries = std::fs::read_dir(&config_dir).ok()?;
    let mut candidates: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .map(|name| {
                    let lower = name.to_ascii_lowercase();
                    lower.ends_with(".cfg") || lower.ends_with(".cfg.old")
                })
                .unwrap_or(false)
        })
        .collect();
    candidates.sort();

    let mut wanted: Vec<String> = Vec::new();
    if !record.folder.trim().is_empty() {
        wanted.push(record.folder.trim().to_ascii_lowercase());
    }
    if let Some((_, mod_part)) = record.key.split_once('-') {
        if !mod_part.trim().is_empty() {
            wanted.push(mod_part.trim().to_ascii_lowercase());
        }
    }
    if !record.name.trim().is_empty() {
        wanted.push(record.name.trim().to_ascii_lowercase());
    }

    for name in wanted {
        if let Some(path) = candidates.iter().find(|path| {
            let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
                return false;
            };
            let lower = file_name.to_ascii_lowercase();
            let stem = lower.strip_suffix(".old").unwrap_or(&lower);
            let stem = stem.strip_suffix(".cfg").unwrap_or(stem);
            stem == name || stem.contains(name.as_str()) || name.contains(stem)
        }) {
            return Some(path.clone());
        }
    }

    if candidates.len() == 1 {
        return Some(candidates[0].clone());
    }
    None
}

fn path_to_rel(root: &Path, path: &Path) -> Option<String> {
    path.strip_prefix(root)
        .ok()?
        .to_str()
        .map(|s| s.replace('\\', "/"))
}

fn collect_files_recursive(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(collect_files_recursive(&path));
        } else if path.is_file() {
            out.push(path);
        }
    }
    out
}

/// Doorstop 4 的 `doorstop_config.ini` 里 `[General] enabled` 控制是否加载 BepInEx。
fn set_doorstop_enabled(root: &Path, enabled: bool) -> Result<(), String> {
    let profile = profile_store::active_silk_profile_dir(root);
    let path = match &profile {
        Some(profile_dir) => profile_dir.join("doorstop_config.ini"),
        None => root.join("doorstop_config.ini"),
    };
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("读取 doorstop_config.ini 失败：{e}"))?;
    let mut in_general = false;
    let mut found = false;
    let mut out = String::with_capacity(text.len() + 16);
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_general = trimmed[1..trimmed.len() - 1].eq_ignore_ascii_case("general");
            out.push_str(line);
            out.push('\n');
            continue;
        }
        if in_general && !found && trimmed.to_ascii_lowercase().starts_with("enabled") {
            if let Some((_, value)) = line.split_once('=') {
                let _ = value;
                out.push_str(&format!("enabled = {}\n", if enabled { "true" } else { "false" }));
                found = true;
                continue;
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    if !found {
        out.push_str(&format!(
            "\n[General]\nenabled = {}\n",
            if enabled { "true" } else { "false" }
        ));
    }
    std::fs::write(&path, out).map_err(|e| format!("写入 doorstop_config.ini 失败：{e}"))?;
    if let Some(profile_dir) = profile {
        profile_store::sync_root_loader_files(root, &profile_dir)?;
    }
    Ok(())
}

/// 元数据临时文件名：固定名字在并发写（安装 + 卸载/启停）时会互相覆盖，
/// 写出半截 JSON 后下一次读取会得到空记录表，把已安装记录全部抹掉。
fn metadata_tmp_path(path: &Path) -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "thunderstore.json".to_string());
    path.with_file_name(format!(
        "{name}.{}.{seq}.tmp",
        std::process::id()
    ))
}

fn save_installed(game_root: &Path, list: &[InstalledRecord]) -> Result<(), String> {
    let path = metadata_path(game_root);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建数据目录失败：{e}"))?;
    }
    let map: HashMap<&str, &InstalledRecord> = list.iter().map(|r| (r.key.as_str(), r)).collect();
    let text = serde_json::to_string_pretty(&map).map_err(|e| format!("写入安装记录失败：{e}"))?;
    // 先写唯一名字的临时文件再原子改名：强退/中断或并发写都不会留下半截 JSON。
    let tmp = metadata_tmp_path(&path);
    let written = std::fs::write(&tmp, &text).and_then(|_| std::fs::rename(&tmp, &path));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("保存安装记录失败：{e}"));
    }
    Ok(())
}

/// Thunderstore 依赖串是 `Owner-Name-Version`，名字本身可能带 `-`，从右往左拆。
pub fn parse_dependency(dep: &str) -> Option<(String, String, String)> {
    let (namespace, rest) = dep.trim().split_once('-')?;
    let (name, version) = rest.rsplit_once('-')?;
    if namespace.is_empty() || name.is_empty() || version.is_empty() {
        return None;
    }
    Some((namespace.to_string(), name.to_string(), version.to_string()))
}

/// 框架包只允许装一份：BepInExPack 平铺到游戏根目录，多个副本会互相覆盖。
pub fn is_framework_key(key: &str) -> bool {
    key.eq_ignore_ascii_case("BepInEx-BepInExPack")
        || key.eq_ignore_ascii_case("silksong_modding-BepInExPack_Silksong")
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn file_sha256(path: &Path) -> Option<String> {
    std::fs::read(path).ok().map(|bytes| sha256_hex(&bytes))
}

fn sanitize_component(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    while out.contains("..") {
        out = out.replace("..", ".");
    }
    let trimmed = out.trim_matches(|c| c == '.' || c == ' ');
    if trimmed.is_empty() { "_".to_string() } else { trimmed.to_string() }
}

fn safe_component(name: &str) -> String {
    sanitize_component(name)
}

fn normal_parts(rel: &Path) -> Vec<String> {
    rel.components()
        .filter_map(|c| match c {
            Component::Normal(part) => Some(sanitize_component(&part.to_string_lossy())),
            _ => None,
        })
        .collect()
}

fn rel_string(path: &Path) -> String {
    normal_parts(path).join("/")
}

fn is_junk_entry(rel: &Path) -> bool {
    let Some(name) = rel.file_name() else { return false };
    let lower = name.to_string_lossy().to_ascii_lowercase();
    lower == ".ds_store" || lower == "ds_store" || lower == "thumbs.db"
}

fn is_metadata_entry(rel: &Path) -> bool {
    let Some(name) = rel.file_name() else { return false };
    let lower = name.to_string_lossy().to_ascii_lowercase();
    lower == "manifest.json"
        || lower == "icon.png"
        || is_junk_entry(rel)
        || lower.starts_with("readme")
        || lower.starts_with("changelog")
        || lower.starts_with("license")
}

/// 同一个安装包里的多个条目可能被平铺到同一路径（例如不同目录下的 .DS_Store / README）；
/// 安装记录只保留最后一次写入的哈希，否则旧条目的哈希永远对不上、被误判成手动覆盖。
fn push_installed_file(files: &mut Vec<InstalledFile>, rel: String, sha256: String) {
    if let Some(existing) = files
        .iter_mut()
        .find(|file| file.rel.eq_ignore_ascii_case(&rel))
    {
        existing.rel = rel;
        existing.sha256 = sha256;
    } else {
        files.push(InstalledFile { rel, sha256 });
    }
}

fn read_zip_entries(package: &Path) -> Result<Vec<(PathBuf, Vec<u8>)>, String> {
    let file = std::fs::File::open(package).map_err(|e| format!("打开 Mod 压缩包失败：{e}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("解析 Mod 压缩包失败：{e}"))?;
    let mut entries = Vec::new();
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("读取压缩包条目失败：{e}"))?;
        if entry.is_dir() {
            continue;
        }
        let Some(enclosed) = entry.enclosed_name() else { continue };
        let mut bytes = Vec::new();
        entry
            .read_to_end(&mut bytes)
            .map_err(|e| format!("解压 {} 失败：{e}", enclosed.display()))?;
        entries.push((enclosed, bytes));
    }
    Ok(entries)
}

/// BepInExPack 顶层是 `BepInExPack/`，里面有 `winhttp.dll` / `doorstop_config.ini`。
fn framework_root(entries: &[(PathBuf, Vec<u8>)]) -> Option<String> {
    for (rel, _) in entries {
        let mut components = rel.components();
        let Some(first) = components.next() else { continue };
        if !first.as_os_str().to_string_lossy().eq_ignore_ascii_case("BepInExPack") {
            continue;
        }
        let rest: Vec<_> = components.collect();
        let Some(Component::Normal(name)) = rest.last() else { continue };
        let lower = name.to_string_lossy().to_ascii_lowercase();
        if lower == "winhttp.dll" || lower == "doorstop_config.ini" {
            return Some(first.as_os_str().to_string_lossy().into_owned());
        }
    }
    None
}

fn root_relative(parts: Vec<String>) -> Option<PathBuf> {
    if parts.is_empty() {
        return None;
    }
    let mut out = PathBuf::new();
    for part in parts {
        out.push(part);
    }
    Some(out)
}

fn route_framework(rel: &Path, root: &str) -> Option<PathBuf> {
    let mut parts = normal_parts(rel);
    if parts.is_empty() || !parts[0].eq_ignore_ascii_case(root) {
        return None;
    }
    parts.remove(0);
    root_relative(parts)
}

/// 有些框架包直接以 `BepInEx/` 或根目录形式打包，没有 `BepInExPack/` 外壳。
fn route_framework_fallback(rel: &Path) -> Option<PathBuf> {
    let mut parts = normal_parts(rel);
    if parts.is_empty() {
        return None;
    }
    if parts[0].eq_ignore_ascii_case("BepInEx") {
        parts.remove(0);
    }
    root_relative(parts)
}

/// 普通包按 BepInEx 约定分流；散落文件统一进 plugins/<包>。
fn route_ordinary(rel: &Path, folder: &str) -> Option<PathBuf> {
    let mut parts = normal_parts(rel);
    if parts.is_empty() {
        return None;
    }
    if parts[0].eq_ignore_ascii_case("BepInEx") {
        parts.remove(0);
        if parts.is_empty() {
            return None;
        }
    }
    let file_name = parts.last()?.clone();
    if file_name.to_ascii_lowercase().ends_with(".mm.dll")
        && !parts[0].eq_ignore_ascii_case("monomod")
    {
        return Some(Path::new("BepInEx").join("monomod").join(folder).join(file_name));
    }

    let first = parts[0].to_ascii_lowercase();
    let rest = &parts[1..];
    let mut out = PathBuf::from("BepInEx");
    match first.as_str() {
        "plugins" | "core" | "patchers" | "monomod" => {
            out.push(&first);
            out.push(folder);
            for part in rest {
                out.push(part);
            }
        }
        "config" => {
            out.push("config");
            for part in rest {
                out.push(part);
            }
        }
        _ => {
            out.push("plugins");
            out.push(folder);
            for part in &parts {
                out.push(part);
            }
        }
    }
    Some(out)
}

/// 把简介 / README 压成适合详情卡显示的一小段文字：去掉 Markdown 标记、折叠空白。
fn short_description(text: &str, limit: usize) -> String {
    let flat: String = text
        .lines()
        .map(|line| {
            line.trim()
                .trim_start_matches(|c| matches!(c, '#' | '>' | '*' | '-' | '_'))
                .trim()
        })
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let flat = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= limit {
        return flat;
    }
    let cut: String = flat.chars().take(limit).collect();
    format!("{}…", cut.trim_end())
}

/// Thunderstore 包优先用社区简介，缺失时用 README 开头兜底。
fn thunderstore_description(item: &ThunderMod) -> String {
    let source = if !item.description.trim().is_empty() {
        &item.description
    } else {
        &item.readme
    };
    short_description(source, 360)
}

/// 从本地压缩包里找 README 全文，供详情卡按在线页样式渲染。
fn readme_full(entries: &[(PathBuf, Vec<u8>)]) -> String {
    for (rel, bytes) in entries {
        let Some(name) = rel.file_name() else { continue };
        let lower = name.to_string_lossy().to_ascii_lowercase();
        if lower.starts_with("readme") && (lower.ends_with(".md") || lower.ends_with(".txt")) {
            let text = String::from_utf8_lossy(bytes);
            // 极端情况下 README 可能非常大，限制到足够展示的长度，避免安装记录膨胀。
            let capped: String = text.chars().take(50_000).collect();
            if !capped.trim().is_empty() {
                return capped;
            }
        }
    }
    String::new()
}

/// 从本地压缩包里找 README，取开头作为详情说明。
fn readme_excerpt(entries: &[(PathBuf, Vec<u8>)]) -> String {
    for (rel, bytes) in entries {
        let Some(name) = rel.file_name() else { continue };
        let lower = name.to_string_lossy().to_ascii_lowercase();
        if lower.starts_with("readme") && (lower.ends_with(".md") || lower.ends_with(".txt")) {
            let text = short_description(&String::from_utf8_lossy(bytes), 360);
            if !text.is_empty() {
                return text;
            }
        }
    }
    String::new()
}

/// 本地包版本优先取 BepInEx manifest 的 version_number。
fn manifest_version(entries: &[(PathBuf, Vec<u8>)]) -> String {
    for (rel, bytes) in entries {
        let Some(name) = rel.file_name() else { continue };
        if !name.to_string_lossy().eq_ignore_ascii_case("manifest.json") {
            continue;
        }
        let Ok(value) = serde_json::from_slice::<Value>(bytes) else { continue };
        for key in ["version_number", "version"] {
            if let Some(version) = value.get(key).and_then(Value::as_str) {
                if !version.trim().is_empty() {
                    return version.trim().to_string();
                }
            }
        }
    }
    String::new()
}

/// 把包体按 BepInEx 目录约定装进 `<游戏目录>`，逐文件记录哈希供精确卸载。
pub fn install_package(
    package: &Path,
    game_root: &str,
    item: &ThunderMod,
) -> Result<InstalledRecord, String> {
    if game_root.trim().is_empty() {
        return Err("还没有选择游戏目录".to_string());
    }
    let root = Path::new(game_root);
    let entries = read_zip_entries(package)?;
    let pack_root = framework_root(&entries);
    let framework = pack_root.is_some() || is_framework_key(&item.key());
    let folder = format!("{}-{}", safe_component(&item.namespace), safe_component(&item.name));

    let mut files = Vec::new();
    for (rel, bytes) in entries {
        if is_junk_entry(&rel) {
            continue;
        }
        // 与 r2modman 一致：非框架包即使 DLL 在 core / patchers，
        // 也在 plugins/<包> 保留 README、manifest 等元数据，便于识别包目录。
        let dest_rel = if is_metadata_entry(&rel) {
            if framework {
                None
            } else {
                normal_parts(&rel).last().map(|name| {
                    Path::new("BepInEx").join("plugins").join(&folder).join(name)
                })
            }
        } else if let Some(pack_root) = &pack_root {
            route_framework(&rel, pack_root)
        } else if framework {
            route_framework_fallback(&rel)
        } else {
            route_ordinary(&rel, &folder)
        };
        let Some(dest_rel) = dest_rel else { continue };
        let dest = root.join(&dest_rel);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("创建 {} 失败：{e}", parent.display()))?;
        }
        std::fs::write(&dest, &bytes).map_err(|e| format!("写入 {} 失败：{e}", dest.display()))?;
        push_installed_file(&mut files, rel_string(&dest_rel), sha256_hex(&bytes));
    }
    if files.is_empty() {
        return Err("这个压缩包里没有可安装的文件".to_string());
    }
    // 方案模式下框架包会往游戏根目录写 winhttp.dll / doorstop_config.ini 等加载器文件，
    // 立刻吸收进当前方案目录，让这些文件也随方案隔离。
    profile_store::absorb_root_loader_files(root)?;

    let record = InstalledRecord {
        key: item.key(),
        name: item.name.clone(),
        namespace: item.namespace.clone(),
        version: item.version.clone(),
        folder: if framework { "BepInExPack".to_string() } else { folder },
        installed_at: chrono_like_now(),
        framework,
        files,
        description: thunderstore_description(item),
        readme: item.readme.clone(),
        enabled: true,
    };
    let _guard = RECORD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // 只持久化真实安装记录；插件目录扫描出来的临时记录不能被写回元数据，
    // 否则会在一键安装后留下重复的“手动安装”条目。
    let mut list = stored_records(root);
    list.retain(|r| !r.key.eq_ignore_ascii_case(&record.key));
    list.push(record.clone());
    drop_shadowed_scanned(&mut list);
    save_installed(root, &list)?;
    Ok(record)
}

/// 本地手动安装：`.zip` 按 BepInEx 目录约定解包，`.dll` 放进 `plugins/<名字>/`。
/// 与 Thunderstore 包一样写入安装记录，所以能统一出现在本地模组列表并精确卸载。
pub fn install_local_files<F>(
    game_root: &str,
    files: &[PathBuf],
    report: &mut F,
) -> Result<Vec<InstalledRecord>, String>
where
    F: FnMut(Msg),
{
    if game_root.trim().is_empty() {
        return Err("还没有选择游戏目录".to_string());
    }
    let root = Path::new(game_root);
    // 本地安装同样重写整份安装记录，与在线安装/卸载/启停串行。
    let _guard = RECORD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut list = stored_records(root);
    let mut installed = Vec::new();

    for file in files {
        let name = file
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let ext = file
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext != "zip" && ext != "dll" {
            report(Msg::warning(format!("跳过不支持的文件：{name}（仅支持 .zip / .dll）")));
            continue;
        }
        let stem = file
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("local-mod")
            .to_string();
        let folder = safe_component(&stem);

        let mut version = String::new();
        let mut description = String::new();
        let mut readme = String::new();
        let mut framework = false;
        let mut to_write: Vec<(PathBuf, Vec<u8>)> = Vec::new();

        if ext == "zip" {
            let entries = read_zip_entries(file)?;
            version = manifest_version(&entries);
            description = readme_excerpt(&entries);
            readme = readme_full(&entries);
            let pack_root = framework_root(&entries);
            framework = pack_root.is_some();
            for (rel, bytes) in entries {
                if is_metadata_entry(&rel) || is_junk_entry(&rel) {
                    continue;
                }
                let dest_rel = if framework {
                    match &pack_root {
                        Some(pack) => route_framework(&rel, pack),
                        None => route_framework_fallback(&rel),
                    }
                } else {
                    route_ordinary(&rel, &folder)
                };
                if let Some(dest_rel) = dest_rel {
                    to_write.push((dest_rel, bytes));
                }
            }
        } else {
            let bytes = std::fs::read(file)
                .map_err(|e| format!("读取 {name} 失败：{e}"))?;
            let dest = Path::new("BepInEx").join("plugins").join(&folder).join(&name);
            to_write.push((dest, bytes));
        }
        if to_write.is_empty() {
            report(Msg::warning(format!("{name} 里没有可安装的文件，已跳过")));
            continue;
        }

        let mut written = Vec::new();
        let mut rel_names = Vec::new();
        for (dest_rel, bytes) in to_write {
            let dest = root.join(&dest_rel);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("创建 {} 失败：{e}", parent.display()))?;
            }
            std::fs::write(&dest, &bytes)
                .map_err(|e| format!("写入 {} 失败：{e}", dest.display()))?;
            rel_names.push(rel_string(&dest_rel));
            written.push(InstalledFile {
                rel: rel_string(&dest_rel),
                sha256: sha256_hex(&bytes),
            });
        }
        profile_store::absorb_root_loader_files(root)?;

        // 本地包用 local- 前缀，避免和 Thunderstore 的 namespace-name 键冲突。
        let base = format!("local-{}", folder.to_ascii_lowercase());
        let mut key = base.clone();
        let mut suffix = 2;
        while list.iter().any(|r| r.key.eq_ignore_ascii_case(&key)) {
            key = format!("{base}-{suffix}");
            suffix += 1;
        }
        if description.is_empty() {
            let preview = rel_names[..rel_names.len().min(4)].join("、");
            description = format!(
                "本地手动安装的 Mod，压缩包里没有 README。已安装：{preview}。可在插件目录查看随包附带的说明文件。"
            );
        } else {
            description = format!("本地手动安装：{description}");
        }

        let record = InstalledRecord {
            key,
            name: stem,
            namespace: "本地安装".to_string(),
            version: if version.is_empty() { "—".to_string() } else { version },
            folder: if framework { "BepInExPack".to_string() } else { folder },
            installed_at: chrono_like_now(),
            framework,
            files: written,
            description,
            readme,
            enabled: true,
        };
        report(Msg::info(format!("已安装本地 Mod：{}", record.name)));
        list.retain(|r| !r.key.eq_ignore_ascii_case(&record.key));
        list.push(record.clone());
        installed.push(record);
    }

    if installed.is_empty() {
        return Err("没有可安装的 Mod 文件（仅支持 .zip / .dll）".to_string());
    }
    drop_shadowed_scanned(&mut list);
    save_installed(root, &list)?;
    Ok(installed)
}

/// 递归清理 BepInEx / mods 下真正为空的目录。
/// 只删空目录；含有其它文件或子目录的目录全部保留。
fn prune_empty_dirs(base: &Path) {
    fn collect(path: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(path) else { return };
        for entry in entries.flatten() {
            let child = entry.path();
            // 方案模式下 `BepInEx/plugins` 是指向方案目录的联接，绝不能跟着进去删目录。
            let is_link = std::fs::symlink_metadata(&child)
                .map(|meta| meta.file_type().is_symlink())
                .unwrap_or(false);
            if is_link {
                continue;
            }
            if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                collect(&child, out);
                out.push(child);
            }
        }
    }
    if !base.is_dir() {
        return;
    }
    let mut dirs = Vec::new();
    collect(base, &mut dirs);
    for dir in dirs {
        if std::fs::read_dir(&dir).map(|mut it| it.next().is_none()).unwrap_or(false) {
            let _ = std::fs::remove_dir(&dir);
        }
    }
}

/// 读取本地列表时顺手清掉遗留空目录，修复前卸载残留的目录下次启动即消失。
pub fn cleanup_empty_dirs(game_root: &str) {
    if game_root.trim().is_empty() {
        return;
    }
    let root = Path::new(game_root);
    prune_empty_dirs(&root.join("BepInEx"));
    prune_empty_dirs(&root.join("mods"));
}

/// 删除框架本体文件时保留 `plugins`（其它 Mod 的目录）和安装记录文件，
/// 否则框架卸载会连带删掉 `.km-thunderstore.json`，让剩余 Mod 全变成「手动安装 · 未登记」。
fn remove_framework_files(bepinex_dir: &Path) {
    let Ok(entries) = std::fs::read_dir(bepinex_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.eq_ignore_ascii_case("plugins")
            || name.eq_ignore_ascii_case(".km-thunderstore.json")
        {
            continue;
        }
        let _ = fsutil::remove_path(&entry.path());
    }
}

/// 卸载时按记录删除整个包目录树，而不只是记录里列出的文件。
/// 框架包移除 BepInEx 框架文件，但保留 plugins 与安装记录；普通包移除
/// plugins / patchers / core / monomod / mods 下的同名目录。
fn remove_record_dirs(root: &Path, record: &InstalledRecord) {
    if record.framework {
        if let Some(profile) = profile_store::active_silk_profile_dir(root) {
            // 方案模式：BepInEx 整个目录都属于当前方案。卸载框架只清掉 core/config 等
            // 框架文件和方案自己的加载器文件，保留 plugins 里的 Mod、安装记录与方案联接。
            let profile_bepinex = profile.join("BepInEx");
            remove_framework_files(&profile_bepinex);
            for name in profile_store::SILK_LOADER_FILES {
                let path = profile.join(name);
                if path.exists() {
                    let _ = fsutil::remove_path(&path);
                }
            }
            let _ = profile_store::sync_root_loader_files(root, &profile);
            return;
        }
        let bepinex = root.join("BepInEx");
        if bepinex.exists() {
            remove_framework_files(&bepinex);
        }
        let mut targets: Vec<String> = vec!["mods".into()];
        targets.extend(profile_store::SILK_LOADER_FILES.iter().map(|s| s.to_string()));
        for rel in targets {
            let path = root.join(rel);
            if path.exists() {
                let _ = fsutil::remove_path(&path);
            }
        }
        return;
    }
    let folder = if record.folder.is_empty() {
        record.key.as_str()
    } else {
        record.folder.as_str()
    };
    if folder.is_empty() || folder.starts_with('(') {
        return;
    }
    for sub in ["plugins", "patchers", "core", "monomod"] {
        let path = root.join("BepInEx").join(sub).join(folder);
        if path.exists() {
            let _ = fsutil::remove_path(&path);
        }
    }
    let mod_path = root.join("mods").join(folder);
    if mod_path.exists() {
        let _ = fsutil::remove_path(&mod_path);
    }
}

fn remove_local_plugin(root: &Path, key: &str) -> bool {
    let safe = |name: &str| {
        !name.is_empty()
            && name != "."
            && name != ".."
            && !name.contains('/')
            && !name.contains('\\')
            && !name.contains('\0')
    };
    if let Some(folder) = key.strip_prefix("local-dir-") {
        if !safe(folder) {
            return false;
        }
        let path = root.join("BepInEx").join("plugins").join(folder);
        if path.exists() {
            let _ = fsutil::remove_path(&path);
            return true;
        }
        return false;
    }
    if let Some(stem) = key.strip_prefix("local-dll-") {
        if !safe(stem) {
            return false;
        }
        let plugins = root.join("BepInEx").join("plugins");
        let mut removed = false;
        for name in [format!("{stem}.dll"), format!("{stem}.dll.old")] {
            let path = plugins.join(name);
            if path.is_file() {
                let _ = std::fs::remove_file(&path);
                removed = true;
            }
        }
        return removed;
    }
    false
}

pub fn uninstall(game_root: &str, key: &str) -> Result<(), String> {
    if game_root.trim().is_empty() {
        return Err("还没有选择游戏目录".to_string());
    }
    let root = Path::new(game_root);
    if key.starts_with("local-dir-") || key.starts_with("local-dll-") {
        let _guard = RECORD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        remove_local_plugin(root, key);
        cleanup_empty_dirs(game_root);
        return Ok(());
    }
    // 读记录 → 删文件 → 写回记录整段与安装/启停共用同一把锁，
    // 避免并发写把别的安装记录覆盖丢失，只留下文件夹变成「手动安装 · 未登记」。
    let _guard = RECORD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let list = load_installed(game_root);
    let Some(record) = list.iter().find(|r| r.key.eq_ignore_ascii_case(key)).cloned() else {
        return Ok(());
    };
    // 先按卸载前的磁盘状态算出剩余记录，不能等删完再读元数据：
    // 框架卸载会清掉 core/config 等文件，之后重新探测可能漏掉其它 Mod 的记录。
    let mut remain: Vec<_> = stored_records(root)
        .into_iter()
        .filter(|r| !r.key.eq_ignore_ascii_case(key))
        .collect();
    drop_shadowed_scanned(&mut remain);
    for file in &record.files {
        let path = root.join(&file.rel);
        if !path.is_file() {
            continue;
        }
        // 文件被另一个 Mod 覆盖过就不删；多个 Mod 共用的同一份文件也留给其它记录。
        if !file.sha256.is_empty() && file_sha256(&path).as_deref() != Some(file.sha256.as_str()) {
            continue;
        }
        let shared = list.iter().filter(|r| !r.key.eq_ignore_ascii_case(key)).any(|other| {
            other.files.iter().any(|f| f.rel == file.rel && f.sha256 == file.sha256)
        });
        if shared {
            continue;
        }
        let _ = std::fs::remove_file(&path);
    }
    // 整个包目录树一起删；框架包只清框架文件，保留 plugins 与安装记录。
    remove_record_dirs(root, &record);
    cleanup_empty_dirs(game_root);
    if remain.is_empty() {
        // 全部卸完时不要再写回元数据，否则会把刚删空的 BepInEx 又创建出来。
        let _ = std::fs::remove_file(metadata_path(root));
        let _ = std::fs::remove_file(legacy_metadata_path(root));
        // 方案模式下根目录 BepInEx 是指向方案目录的联接，绝不能在这里删掉联接本身。
        if !profile_store::is_link(&root.join("BepInEx")) {
            let _ = std::fs::remove_dir(root.join("BepInEx"));
        }
        let _ = std::fs::remove_dir(root.join("mods"));
        return Ok(());
    }
    save_installed(root, &remain)
}

#[allow(clippy::too_many_arguments)]
fn collect_dependencies<R, F>(
    item: &ThunderMod,
    game_root: &str,
    visited: &mut HashSet<String>,
    installed: &HashMap<String, String>,
    framework_installed: &mut bool,
    order: &mut Vec<ThunderMod>,
    resolver: &mut R,
    report: &mut F,
    depth: usize,
) -> Result<(), String>
where
    R: DependencyResolver,
    F: FnMut(Msg),
{
    if depth > 12 {
        return Err("Thunderstore 依赖层级过深，已停止安装".to_string());
    }
    // 同层依赖里需要联网的包一次性并发预取，避免十多个依赖串行各等一次往返。
    let mut batch: Vec<(String, String, Option<String>)> = Vec::new();
    let mut seen_batch = HashSet::new();
    for dep_text in &item.dependencies {
        let Some((namespace, name, version)) = parse_dependency(dep_text) else { continue };
        let raw_key = format!("{namespace}-{name}");
        let (namespace, name) = if is_framework_key(&raw_key) {
            (FRAMEWORK_NAMESPACE.to_string(), FRAMEWORK_NAME.to_string())
        } else {
            (namespace, name)
        };
        let key = format!("{namespace}-{name}").to_ascii_lowercase();
        if visited.contains(&key) || (is_framework_key(&key) && *framework_installed) {
            continue;
        }
        if !seen_batch.insert(key) {
            continue;
        }
        let wanted = if version.is_empty() { None } else { Some(version) };
        batch.push((namespace, name, wanted));
    }
    if !batch.is_empty() {
        resolver.prefetch(&batch);
    }
    for dep_text in &item.dependencies {
        let Some((namespace, name, version)) = parse_dependency(dep_text) else { continue };
        let raw_key = format!("{namespace}-{name}");
        // 依赖里可能写的是初代社区的 BepInExPack 别名，统一映射到丝之歌框架包。
        let (namespace, name) = if is_framework_key(&raw_key) {
            (FRAMEWORK_NAMESPACE.to_string(), FRAMEWORK_NAME.to_string())
        } else {
            (namespace, name)
        };
        let key = format!("{namespace}-{name}").to_ascii_lowercase();
        if !visited.insert(key.clone()) {
            continue;
        }
        if is_framework_key(&key) && *framework_installed {
            continue;
        }
        let wanted = if version.is_empty() { None } else { Some(version.as_str()) };
        let cached = cached_detail(&namespace, &name).is_some()
            || cached_package_index().and_then(|idx| {
                thunder_mod_from_index(idx.as_ref(), &namespace, &name, wanted)
            }).is_some();
        if !cached {
            report(Msg::info(format!("正在解析依赖 {name}…")));
        }
        let mut dep = resolver
            .resolve(&namespace, &name, wanted)
            .map_err(|e| dependency_resolve_error(&namespace, &name, wanted, &e))?;
        if dep.namespace.is_empty() {
            dep.namespace = namespace.clone();
        }
        if dep.name.is_empty() {
            dep.name = name.clone();
        }
        // 已安装依赖：只有当前版本已不低于将要安装的版本才跳过；否则继续安装以实现升级，
        // 避免「依赖旧版已存在就永远不更新」而一直显示「更新」。
        if let Some(installed_version) = installed.get(&key) {
            if !crate::state::version_gt(&dep.version, installed_version) {
                continue;
            }
        }
        collect_dependencies(
            &dep,
            game_root,
            visited,
            installed,
            framework_installed,
            order,
            resolver,
            report,
            depth + 1,
        )?;
        order.push(dep);
        if is_framework_key(&key) {
            *framework_installed = true;
        }
    }
    Ok(())
}

/// 本地「最新版本线索」：取多个已知版本里最高的一个。
fn newest_version<'a>(versions: impl IntoIterator<Item = Option<&'a str>>) -> Option<String> {
    versions.into_iter().flatten().fold(None, |best, version| {
        match best {
            None => Some(version.to_string()),
            Some(best) if crate::state::version_gt(version, &best) => Some(version.to_string()),
            Some(best) => Some(best),
        }
    })
}

/// 本地候选是否已经追平最新线索；追平就不必联网。
fn local_candidate_up_to_date(candidate: &str, newest: Option<&str>) -> bool {
    newest.map_or(true, |newest| !crate::state::version_gt(newest, candidate))
}

/// 首屏列表缓存里记的版本（就是卡片上显示、决定「更新」按钮的那个版本号）。
/// 它由启动时的静默刷新写入，通常比寿命数小时的全量包索引新。
fn listed_version(namespace: &str, name: &str) -> Option<String> {
    cached_list_version(namespace, name)
}

/// 本地数据能定版本就用本地，落后则要求联网：返回 `None` 表示本地都过期了。
/// 索引和详情缓存都可能停留在旧快照，而安装必须与列表卡片显示的版本一致，
/// 否则依赖会被装成旧版，装完立刻又出现「更新」。
fn pick_local_dependency(
    indexed: Option<&ThunderMod>,
    cached: Option<&ThunderMod>,
    listed: Option<&str>,
) -> Option<ThunderMod> {
    let newest = newest_version([
        indexed.map(|m| m.version.as_str()),
        cached.map(|m| m.version.as_str()),
        listed,
    ]);
    let newest = newest.as_deref();
    if let Some(item) = indexed {
        if local_candidate_up_to_date(&item.version, newest) {
            return Some(item.clone());
        }
    }
    if let Some(item) = cached {
        if local_candidate_up_to_date(&item.version, newest) {
            return Some(item.clone());
        }
    }
    None
}

fn fill_missing_identity(item: &mut ThunderMod, namespace: &str, name: &str) {
    if item.namespace.is_empty() {
        item.namespace = namespace.to_string();
    }
    if item.name.is_empty() {
        item.name = name.to_string();
    }
}

/// 本地线索（索引 / 详情缓存 / 列表缓存）是否已足够定版本；不够就必须联网刷新。
fn local_dependency_ready(namespace: &str, name: &str, wanted_version: Option<&str>) -> bool {
    let indexed = cached_package_index()
        .and_then(|index| thunder_mod_from_index(index.as_ref(), namespace, name, wanted_version));
    let cached = cached_detail(namespace, name)
        .filter(|item| !item.download_url.trim().is_empty());
    let listed = listed_version(namespace, name);
    pick_local_dependency(indexed.as_ref(), cached.as_ref(), listed.as_deref()).is_some()
}

/// 安装路径的详情解析顺序：本地（追平最新线索时）→ 网络 → 本地兜底。
/// 本地数据没过期就完全不联网，做到点击即下载；本地落后（或没有）时才问一次线上，
/// 保证依赖装的是列表上显示的当前版本。
fn resolve_dependency_detail(
    namespace: &str,
    name: &str,
    wanted_version: Option<&str>,
) -> Result<ThunderMod, String> {
    let indexed = cached_package_index()
        .and_then(|index| thunder_mod_from_index(index.as_ref(), namespace, name, wanted_version));
    let cached = cached_detail(namespace, name)
        .filter(|item| !item.download_url.trim().is_empty());
    let listed = listed_version(namespace, name);

    if let Some(mut found) =
        pick_local_dependency(indexed.as_ref(), cached.as_ref(), listed.as_deref())
    {
        fill_missing_identity(&mut found, namespace, name);
        return Ok(found);
    }

    // 本地线索追不上线上版本：联网取一次最新详情，顺带拿到该版本的依赖列表。
    // 安装只需要版本 / 依赖 / 下载直链，不拉 README。
    let fresh = fetch_install_detail(namespace, name);
    if let Ok(fresh) = &fresh {
        if !fresh.version.trim().is_empty() && !fresh.download_url.trim().is_empty() {
            return Ok(fresh.clone());
        }
    }
    // 离线兜底：宁可装本地已知的版本，也不让整次安装失败。
    let fallback = match (indexed, cached) {
        (Some(a), Some(b)) => Some(if crate::state::version_gt(&b.version, &a.version) { b } else { a }),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };
    match fallback {
        Some(mut item) => {
            fill_missing_identity(&mut item, namespace, name);
            Ok(item)
        }
        None => fresh,
    }
}

/// 依赖解析器：逐个解析之外，允许在进入下一层前并发预取同层依赖。
/// 普通闭包自动实现，预取默认什么也不做。
trait DependencyResolver {
    fn resolve(
        &mut self,
        namespace: &str,
        name: &str,
        wanted: Option<&str>,
    ) -> Result<ThunderMod, String>;

    fn prefetch(&mut self, deps: &[(String, String, Option<String>)]) {
        let _ = deps;
    }
}

impl<F> DependencyResolver for F
where
    F: FnMut(&str, &str, Option<&str>) -> Result<ThunderMod, String>,
{
    fn resolve(
        &mut self,
        namespace: &str,
        name: &str,
        wanted: Option<&str>,
    ) -> Result<ThunderMod, String> {
        self(namespace, name, wanted)
    }
}

/// 真实安装用的解析器：需要联网的依赖并发请求详情（最多 6 路），
/// 把「逐个依赖串行等一次往返」压成几批，同时保证每个依赖拿到的仍是最新版本。
struct NetResolver {
    prefetched: HashMap<(String, String, Option<String>), Result<ThunderMod, String>>,
}

impl NetResolver {
    fn new() -> Self {
        Self {
            prefetched: HashMap::new(),
        }
    }

    fn cache_key(namespace: &str, name: &str, wanted: Option<&str>) -> (String, String, Option<String>) {
        (
            namespace.to_ascii_lowercase(),
            name.to_ascii_lowercase(),
            wanted.map(str::to_string),
        )
    }
}

impl DependencyResolver for NetResolver {
    fn resolve(
        &mut self,
        namespace: &str,
        name: &str,
        wanted: Option<&str>,
    ) -> Result<ThunderMod, String> {
        if let Some(found) = self
            .prefetched
            .remove(&Self::cache_key(namespace, name, wanted))
        {
            return found;
        }
        resolve_dependency_detail(namespace, name, wanted)
    }

    fn prefetch(&mut self, deps: &[(String, String, Option<String>)]) {
        let pending: Vec<(String, String, Option<String>)> = deps
            .iter()
            .filter(|(namespace, name, wanted)| {
                let key = Self::cache_key(namespace, name, wanted.as_deref());
                !self.prefetched.contains_key(&key)
                    && !local_dependency_ready(namespace, name, wanted.as_deref())
            })
            .cloned()
            .collect();
        if pending.len() < 2 {
            return;
        }
        const WORKERS: usize = 6;
        let queue = Mutex::new(pending);
        let results = Mutex::new(Vec::new());
        let workers = WORKERS.min(queue.lock().unwrap().len());
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| loop {
                    let next = {
                        let mut queue = queue.lock().unwrap();
                        queue.pop()
                    };
                    let Some((namespace, name, wanted)) = next else {
                        break;
                    };
                    let key = Self::cache_key(&namespace, &name, wanted.as_deref());
                    let result = resolve_dependency_detail(&namespace, &name, wanted.as_deref());
                    results.lock().unwrap().push((key, result));
                });
            }
        });
        for (key, result) in results.into_inner().unwrap() {
            self.prefetched.insert(key, result);
        }
    }
}

/// 目标包优先用同版本的详情缓存；列表项若已带完整依赖也能直接用。
fn resolve_install_target<R>(
    item: &ThunderMod,
    resolver: &mut R,
) -> Result<ThunderMod, String>
where
    R: DependencyResolver,
{
    let cached = cached_detail(&item.namespace, &item.name)
        .filter(|m| item.version.is_empty() || m.version.eq_ignore_ascii_case(&item.version))
        .filter(|m| !m.download_url.trim().is_empty());
    let mut target = if let Some(mut found) = cached {
        if found.namespace.is_empty() {
            found.namespace = item.namespace.clone();
        }
        if found.name.is_empty() {
            found.name = item.name.clone();
        }
        found
    } else if item.deps_loaded && !item.download_url.trim().is_empty() {
        item.clone()
    } else {
        // 目标包永远取最新可用版本；精确版本只用于依赖解析。
        match resolver.resolve(&item.namespace, &item.name, None) {
            Ok(fresh) => fresh,
            Err(e) if item.download_url.is_empty() || item.version.is_empty() => return Err(e),
            Err(_) => item.clone(),
        }
    };
    if target.namespace.is_empty() {
        target.namespace = item.namespace.clone();
    }
    if target.name.is_empty() {
        target.name = item.name.clone();
    }
    Ok(target)
}

/// 下载目标包及其缺失依赖，按「依赖在前、目标在后」安装。
/// 已安装的 BepInEx 框架不会重复平铺，避免多份 winhttp.dll / doorstop_config.ini。
pub fn install_from_thunderstore<F>(
    item: &ThunderMod,
    game_root: &str,
    report: &mut F,
    progress: &mut dyn FnMut(u64, u64),
    control: &DownloadControl,
    on_plan: &mut dyn FnMut(Vec<String>),
) -> Result<InstalledRecord, String>
where
    F: FnMut(Msg),
{
    // 整次安装串行：先拿快照再决定要不要装框架，若并发解压同一份 BepInExPack
    // 会互相覆盖文件、抢同一个 .part，界面还会因反复触发 notify 卡死。
    let _install_guard = INSTALL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if control.is_canceled() {
        return Err(net::CANCELLED.to_string());
    }
    if game_root.trim().is_empty() {
        return Err("还没有选择游戏目录".to_string());
    }
    // 安装路径不再同步重建全量索引：它约 53 MB，在弱网下会直接卡住点击后的十秒。
    // 索引只在启动后台预热；这里能拿到就用，拿不到就并发查详情/详情缓存。
    let mut resolver = NetResolver::new();
    report(Msg::info(format!("正在准备 {}…", item.name)));
    let target = resolve_install_target(item, &mut resolver).map_err(|e| {
        format!(
            "解析目标包 {} 失败：{e}",
            mod_version_label(&item.namespace, &item.name, &item.version)
        )
    })?;

    let installed_list = load_installed(game_root);
    let installed: HashMap<String, String> = installed_list
        .iter()
        .map(|r| (r.key.to_ascii_lowercase(), r.version.clone()))
        .collect();
    let mut framework_installed = installed_list
        .iter()
        .any(|r| r.framework || is_framework_key(&r.key))
        || framework_on_disk(Path::new(game_root));

    let target_key = target.key().to_ascii_lowercase();
    let mut visited = HashSet::new();
    visited.insert(target_key.clone());
    let mut order = Vec::new();

    // 大部分 Mod 的依赖列表并不声明 BepInExPack，但没框架就一个都跑不起来。
    if !is_framework_key(&target_key) && !framework_installed {
        report(Msg::info("正在准备 BepInEx 框架包…"));
        let framework = resolver
            .resolve(FRAMEWORK_NAMESPACE, FRAMEWORK_NAME, None)
            .map_err(|e| dependency_resolve_error(FRAMEWORK_NAMESPACE, FRAMEWORK_NAME, None, &e))?;
        visited.insert(framework.key().to_ascii_lowercase());
        collect_dependencies(
            &framework,
            game_root,
            &mut visited,
            &installed,
            &mut framework_installed,
            &mut order,
            &mut resolver,
            report,
            0,
        )?;
        order.push(framework);
        framework_installed = true;
    }

    collect_dependencies(
        &target,
        game_root,
        &mut visited,
        &installed,
        &mut framework_installed,
        &mut order,
        &mut resolver,
        report,
        0,
    )?;
    order.push(target.clone());

    // 安装顺序（依赖在前、目标包在后）交给界面，进度胶囊按它显示「第几个 / 共几个」。
    on_plan(order.iter().map(|m| m.name.clone()).collect());

    let mut installed_target = None;
    for mod_item in order {
        if control.is_canceled() {
            return Err(net::CANCELLED.to_string());
        }
        let is_target = mod_item.key().eq_ignore_ascii_case(&target_key);
        let role = if is_target { "目标 Mod" } else { "依赖" };
        report(Msg::info(format!(
            "开始下载 {} v{}",
            mod_item.name, mod_item.version
        )));
        let file_name = format!(
            "{}-{}-{}.zip",
            safe_component(&mod_item.namespace),
            safe_component(&mod_item.name),
            safe_component(&mod_item.version)
        );
        let mut urls = Vec::new();
        if let Some(cdn) = thunderstore_cdn_url(&file_name) {
            urls.push(cdn);
        }
        if !urls.iter().any(|url| url == &mod_item.download_url) {
            urls.push(mod_item.download_url.clone());
        }
        let package = download_package(&urls, &file_name, progress, control)
            .map_err(|e| install_step_error("下载", role, &mod_item, &e))?;
        report(Msg::info(format!("正在安装 {} 到 BepInEx…", mod_item.name)));
        let record = install_package(&package, game_root, &mod_item)
            .map_err(|e| install_step_error("安装", role, &mod_item, &e))?;
        if is_target {
            installed_target = Some(record);
        }
    }
    installed_target.ok_or_else(|| "安装完成但没有找到目标包记录".to_string())
}

/// `2026-12-07 21:30:00` 形式，排序够用，不引第三方时间库。
fn chrono_like_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    (y + if m <= 2 { 1 } else { 0 }, m, d)
}

/// 读取安装目录里随包附带的 README（优先安装记录里的文件清单，其次扫描插件目录）。
pub fn read_installed_readme(game_path: &str, record: &InstalledRecord) -> Option<String> {
    let root = Path::new(game_path);
    let mut candidates: Vec<(bool, String)> = record
        .files
        .iter()
        .filter_map(|file| {
            let name = file.rel.rsplit(['/', '\\']).next()?.to_ascii_lowercase();
            // 停用 Mod 后包内文件会带 .old 后缀，README 也要能读到。
            let name = name.strip_suffix(".old").unwrap_or(&name);
            if !name.starts_with("readme") {
                return None;
            }
            let is_md = name.ends_with(".md") || name.ends_with(".markdown");
            let is_txt = name.ends_with(".txt") || name.ends_with(".rst");
            if !is_md && !is_txt {
                return None;
            }
            Some((is_md, file.rel.clone()))
        })
        .collect();
    candidates.sort_by_key(|(is_md, rel)| (!*is_md, rel.clone()));
    for (_, rel) in candidates {
        let path = root.join(rel.replace(['/', '\\'], std::path::MAIN_SEPARATOR_STR));
        if let Ok(bytes) = std::fs::read(&path) {
            let text = String::from_utf8_lossy(&bytes).to_string();
            if !text.trim().is_empty() {
                return Some(text);
            }
        }
    }
    if record.framework {
        return None;
    }
    let dir = root.join("BepInEx").join("plugins").join(&record.folder);
    if dir.is_dir() {
        crate::backend::mods::readme_in_dir(&dir)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn dependency_404_error_names_the_dependency_not_only_target() {
        let target = ThunderMod {
            namespace: "team".into(),
            name: "JohnSorrow".into(),
            version: "1.0.0".into(),
            dependencies: vec!["other-MissingDep-2.3.4".into()],
            ..Default::default()
        };
        let mut visited = HashSet::new();
        let installed = HashMap::new();
        let mut framework_installed = false;
        let mut order = Vec::new();
        let mut resolver = |_namespace: &str, _name: &str, _version: Option<&str>| {
            Err::<ThunderMod, String>("Thunderstore 返回 HTTP 404：Not Found".to_string())
        };
        let mut report = |_msg: Msg| {};

        let error = collect_dependencies(
            &target,
            "",
            &mut visited,
            &installed,
            &mut framework_installed,
            &mut order,
            &mut resolver,
            &mut report,
            0,
        )
        .unwrap_err();

        assert!(error.contains("other-MissingDep"), "{error}");
        assert!(error.contains("v2.3.4"), "{error}");
        assert!(error.contains("HTTP 404"), "{error}");
        assert!(!error.contains("JohnSorrow"), "{error}");
    }

    #[test]
    fn install_step_error_distinguishes_dependency_from_target() {
        let dependency = ThunderMod {
            namespace: "other".into(),
            name: "MissingDep".into(),
            version: "2.3.4".into(),
            ..Default::default()
        };
        let target = ThunderMod {
            namespace: "team".into(),
            name: "JohnSorrow".into(),
            version: "1.0.0".into(),
            ..Default::default()
        };

        let dependency_error =
            install_step_error("下载", "依赖", &dependency, "Thunderstore 返回 HTTP 404");
        let target_error =
            install_step_error("下载", "目标 Mod", &target, "Thunderstore 返回 HTTP 404");

        assert_eq!(
            dependency_error,
            "下载依赖 other-MissingDep v2.3.4 失败：Thunderstore 返回 HTTP 404"
        );
        assert_eq!(
            target_error,
            "下载目标 Mod team-JohnSorrow v1.0.0 失败：Thunderstore 返回 HTTP 404"
        );
    }

    #[test]
    fn thunderstore_install_wraps_package_errors_with_identity() {
        let src = include_str!("thunderstore.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let start = code
            .find("pub fn install_from_thunderstore")
            .expect("应有 Thunderstore 安装入口");
        let end = code[start..]
            .find("\n}\n")
            .map(|offset| start + offset)
            .unwrap_or(code.len());
        let block = &code[start..end];

        assert!(block.contains("let role = if is_target"), "{block}");
        assert!(block.contains("install_step_error(\"下载\", role"), "{block}");
        assert!(block.contains("install_step_error(\"安装\", role"), "{block}");
    }

    fn temp_root(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!("km-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn cfg_record(
        key: &str,
        name: &str,
        folder: &str,
        files: Vec<InstalledFile>,
        framework: bool,
    ) -> InstalledRecord {
        InstalledRecord {
            key: key.into(),
            name: name.into(),
            namespace: "team".into(),
            version: "1.0.0".into(),
            folder: folder.into(),
            installed_at: "2026-12-10".into(),
            framework,
            files,
            description: String::new(),
            readme: String::new(),
            enabled: true,
        }
    }

    #[test]
    fn load_installed_scans_manual_plugins_and_loose_dll() {
        let root = temp_root("manual-scan");
        let plugins = root.join("BepInEx").join("plugins");
        std::fs::create_dir_all(plugins.join("Manual-Mod")).unwrap();
        std::fs::write(plugins.join("Manual-Mod").join("Main.dll"), b"dll").unwrap();
        std::fs::write(plugins.join("Loose.dll"), b"dll").unwrap();

        let list = load_installed(root.to_str().unwrap());
        assert!(list.iter().any(|record| {
            record.key == "local-dir-Manual-Mod" && record.enabled
        }));
        assert!(list.iter().any(|record| {
            record.key == "local-dll-Loose" && record.enabled
        }));
        let snapshot = installed_snapshot(root.to_str().unwrap());
        assert!(snapshot.iter().any(|(key, _, _, _)| key == "local-dir-Manual-Mod"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn overwritten_online_files_become_manual_source() {
        use crate::backend::mods::ModSource;

        let root = temp_root("silk-overwrite");
        let rel = "BepInEx/plugins/Alpha/main.dll";
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"online").unwrap();
        let record = InstalledRecord {
            key: "team-alpha".into(),
            name: "Alpha".into(),
            namespace: "team".into(),
            version: "1.0".into(),
            files: vec![InstalledFile {
                rel: rel.into(),
                sha256: sha256_hex(b"online"),
            }],
            ..Default::default()
        };
        assert_eq!(effective_source(&root, &record), ModSource::OneClick);
        std::fs::write(&path, b"manual overwrite").unwrap();
        assert_eq!(effective_source(&root, &record), ModSource::Manual);

        let legacy = InstalledRecord {
            files: Vec::new(),
            ..record
        };
        assert_eq!(effective_source(&root, &legacy), ModSource::OneClick);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn config_file_changes_do_not_turn_online_install_manual() {
        use crate::backend::mods::ModSource;

        let root = temp_root("silk-config-change");
        let config_rel = "BepInEx/config/Alpha.cfg";
        let dll_rel = "BepInEx/plugins/Alpha/main.dll";
        let config = root.join(config_rel);
        let dll = root.join(dll_rel);
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        std::fs::create_dir_all(dll.parent().unwrap()).unwrap();
        std::fs::write(&config, b"original config").unwrap();
        std::fs::write(&dll, b"original dll").unwrap();

        let record = InstalledRecord {
            key: "team-alpha".into(),
            name: "Alpha".into(),
            namespace: "team".into(),
            version: "1.0".into(),
            files: vec![
                InstalledFile {
                    rel: config_rel.into(),
                    sha256: sha256_hex(b"original config"),
                },
                InstalledFile {
                    rel: dll_rel.into(),
                    sha256: sha256_hex(b"original dll"),
                },
            ],
            ..Default::default()
        };
        assert_eq!(effective_source(&root, &record), ModSource::OneClick);

        // 游戏/配置管理器改写配置是正常行为，不能因此显示「手动安装」或常驻更新按钮。
        std::fs::write(&config, b"rewritten by game").unwrap();
        assert_eq!(effective_source(&root, &record), ModSource::OneClick);

        // 真正的插件文件被改过，仍然要判定为手动覆盖。
        std::fs::write(&dll, b"manual dll overwrite").unwrap();
        assert_eq!(effective_source(&root, &record), ModSource::Manual);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn metadata_file_hash_mismatch_does_not_turn_online_install_manual() {
        use crate::backend::mods::ModSource;

        let root = temp_root("silk-readme-hash");
        let readme_rel = "BepInEx/plugins/Alpha/README.md";
        let dll_rel = "BepInEx/plugins/Alpha/main.dll";
        let readme = root.join(readme_rel);
        let dll = root.join(dll_rel);
        std::fs::create_dir_all(readme.parent().unwrap()).unwrap();
        std::fs::create_dir_all(dll.parent().unwrap()).unwrap();
        std::fs::write(&readme, b"final readme").unwrap();
        std::fs::write(&dll, b"original dll").unwrap();

        // 包里两个不同目录的 README 被平铺到同一路径时，记录会留下两个不同哈希。
        let record = InstalledRecord {
            key: "team-alpha".into(),
            name: "Alpha".into(),
            namespace: "team".into(),
            version: "1.0".into(),
            files: vec![
                InstalledFile {
                    rel: readme_rel.into(),
                    sha256: sha256_hex(b"old readme"),
                },
                InstalledFile {
                    rel: readme_rel.into(),
                    sha256: sha256_hex(b"final readme"),
                },
                InstalledFile {
                    rel: dll_rel.into(),
                    sha256: sha256_hex(b"original dll"),
                },
            ],
            ..Default::default()
        };
        assert_eq!(effective_source(&root, &record), ModSource::OneClick);

        std::fs::write(&dll, b"manual dll overwrite").unwrap();
        assert_eq!(effective_source(&root, &record), ModSource::Manual);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn install_source_matches_hollow_badge_semantics() {
        use crate::backend::mods::ModSource;

        let one_click = InstalledRecord {
            key: "team-one-click".into(),
            namespace: "team".into(),
            ..Default::default()
        };
        assert_eq!(install_source(&one_click), ModSource::OneClick);

        for key in ["local-manual", "local-dir-Manual-Mod", "local-dll-Loose"] {
            let record = InstalledRecord {
                key: key.into(),
                ..Default::default()
            };
            assert_eq!(install_source(&record), ModSource::Manual, "{key} 应算手动安装");
        }

        let legacy_manual = InstalledRecord {
            key: "some-key".into(),
            namespace: "本地安装".into(),
            ..Default::default()
        };
        assert_eq!(install_source(&legacy_manual), ModSource::Manual);
    }

    #[test]
    fn installs_are_serialized_and_metadata_writes_are_atomic() {
        let src = include_str!("thunderstore.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        assert!(
            code.contains("static INSTALL_LOCK: Mutex<()> = Mutex::new(());"),
            "应有整次安装的串行锁"
        );
        let start = code
            .find("pub fn install_from_thunderstore")
            .expect("应有在线安装入口");
        let block = &code[start..start + 1600];
        assert!(
            block.contains("INSTALL_LOCK.lock()"),
            "下载 + 解压 + 写记录必须整段串行，避免抢同一 .part 和重复装框架"
        );
        let save = code
            .find("fn save_installed(")
            .expect("应有安装记录落盘函数");
        let save_block = &code[save..save + 900];
        assert!(
            save_block.contains("std::fs::rename(&tmp, &path)"),
            "安装记录须先写临时文件再原子改名，避免半截 JSON 把已安装记录清空"
        );
    }

    #[test]
    fn duplicate_scanned_record_does_not_override_online_badge() {
        use crate::backend::mods::ModSource;

        let root = temp_root("duplicate-scanned-badge");
        let plugin = root.join("BepInEx/plugins/SilksongSkinCreators-Stitchwork");
        std::fs::create_dir_all(&plugin).unwrap();
        std::fs::write(plugin.join("Stitchwork.dll"), b"dll").unwrap();

        let real = cfg_record(
            "SilksongSkinCreators-Stitchwork",
            "Stitchwork",
            "SilksongSkinCreators-Stitchwork",
            vec![InstalledFile {
                rel: "BepInEx/plugins/SilksongSkinCreators-Stitchwork/Stitchwork.dll".into(),
                sha256: String::new(),
            }],
            false,
        );
        let mut scanned = real.clone();
        scanned.key = "local-dir-SilksongSkinCreators-Stitchwork".into();
        scanned.namespace = "手动安装".into();
        scanned.files.clear();
        scanned.installed_at.clear();
        save_installed(&root, &[real, scanned]).unwrap();

        let list = load_installed(root.to_str().unwrap());
        let matches: Vec<_> = list.iter().filter(|r| r.name == "Stitchwork").collect();
        assert_eq!(matches.len(), 1, "同一个 Mod 不应同时有手动和一键安装记录");
        assert_eq!(install_source(matches[0]), ModSource::OneClick);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn one_click_install_does_not_persist_scanned_manual_record() {
        use crate::backend::mods::ModSource;

        let root = temp_root("install-no-scanned-record");
        let existing = root.join("BepInEx/plugins/Owner-Stitch");
        std::fs::create_dir_all(&existing).unwrap();
        std::fs::write(existing.join("Old.dll"), b"old").unwrap();

        let package = root.join("Stitch.zip");
        {
            let file = std::fs::File::create(&package).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let options: zip::write::FileOptions<'_, ()> = zip::write::FileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            zip.start_file("README.md", options).unwrap();
            zip.write_all(b"# Stitch").unwrap();
            zip.finish().unwrap();
        }
        let item = ThunderMod {
            namespace: "Owner".into(),
            name: "Stitch".into(),
            version: "1.0.0".into(),
            ..Default::default()
        };
        let record = install_package(&package, root.to_str().unwrap(), &item).unwrap();
        assert_eq!(install_source(&record), ModSource::OneClick);

        let saved = read_records(&metadata_path(&root));
        assert!(
            !saved.keys().any(|key| key.starts_with("local-dir-") && key.ends_with("-Stitch")),
            "一键安装不能把扫描出来的手动记录写回元数据"
        );
        let list = load_installed(root.to_str().unwrap());
        let matches: Vec<_> = list.iter().filter(|r| r.name == "Stitch").collect();
        assert_eq!(matches.len(), 1);
        assert_eq!(install_source(matches[0]), ModSource::OneClick);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn manual_plugin_dir_disabled_state_follows_old_files() {
        let root = temp_root("manual-disable");
        let dir = root.join("BepInEx").join("plugins").join("Manual");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Main.dll.old"), b"dll").unwrap();

        let key = "local-dir-Manual";
        let disabled = load_installed(root.to_str().unwrap())
            .into_iter()
            .find(|record| record.key == key)
            .unwrap();
        assert!(!disabled.enabled);

        set_mod_enabled(root.to_str().unwrap(), key, true).unwrap();
        assert!(dir.join("Main.dll").is_file());
        let enabled = load_installed(root.to_str().unwrap())
            .into_iter()
            .find(|record| record.key == key)
            .unwrap();
        assert!(enabled.enabled);

        set_mod_enabled(root.to_str().unwrap(), key, false).unwrap();
        assert!(dir.join("Main.dll.old").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn loose_dll_can_toggle_and_uninstall() {
        let root = temp_root("loose-dll");
        let plugins = root.join("BepInEx").join("plugins");
        std::fs::create_dir_all(&plugins).unwrap();
        std::fs::write(plugins.join("Loose.dll"), b"dll").unwrap();
        let key = "local-dll-Loose";

        assert!(load_installed(root.to_str().unwrap())
            .iter()
            .any(|record| record.key == key && record.enabled));
        set_mod_enabled(root.to_str().unwrap(), key, false).unwrap();
        assert!(plugins.join("Loose.dll.old").is_file());
        assert!(!load_installed(root.to_str().unwrap())
            .iter()
            .find(|record| record.key == key)
            .unwrap()
            .enabled);

        uninstall(root.to_str().unwrap(), key).unwrap();
        assert!(!plugins.join("Loose.dll.old").exists());
        assert!(installed_snapshot(root.to_str().unwrap()).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scanned_plugins_do_not_duplicate_recorded_mods() {
        let root = temp_root("scan-dedup");
        let dir = root.join("BepInEx").join("plugins").join("Known");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Known.dll"), b"dll").unwrap();
        save_installed(
            &root,
            &[cfg_record(
                "team-Known",
                "Known",
                "Known",
                vec![InstalledFile {
                    rel: "BepInEx/plugins/Known/Known.dll".into(),
                    sha256: String::new(),
                }],
                false,
            )],
        )
        .unwrap();

        let list = load_installed(root.to_str().unwrap());
        assert_eq!(list.iter().filter(|record| record.key == "team-Known").count(), 1);
        assert!(!list.iter().any(|record| record.key == "local-dir-Known"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn installed_snapshot_sees_external_plugin_addition_and_removal() {
        let root = temp_root("snapshot-add");
        let plugins = root.join("BepInEx").join("plugins");
        std::fs::create_dir_all(&plugins).unwrap();
        assert!(installed_snapshot(root.to_str().unwrap()).is_empty());

        std::fs::write(plugins.join("NewMod.dll"), b"dll").unwrap();
        assert!(installed_snapshot(root.to_str().unwrap())
            .iter()
            .any(|(key, _, _, enabled)| key == "local-dll-NewMod" && *enabled));

        std::fs::remove_file(plugins.join("NewMod.dll")).unwrap();
        assert!(installed_snapshot(root.to_str().unwrap()).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn find_config_file_prefers_recorded_bepinex_config_path() {
        let root = temp_root("cfg-record");
        let dir = root.join("BepInEx").join("config");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("other.cfg"), "other").unwrap();
        let wanted = dir.join("CoolMod.cfg");
        std::fs::write(&wanted, "enabled = true").unwrap();
        let record = cfg_record(
            "team-CoolMod",
            "Cool Mod",
            "team-CoolMod",
            vec![
                InstalledFile {
                    rel: "BepInEx/plugins/CoolMod/CoolMod.dll".into(),
                    sha256: String::new(),
                },
                InstalledFile {
                    rel: "BepInEx/config/CoolMod.cfg".into(),
                    sha256: String::new(),
                },
            ],
            false,
        );
        assert_eq!(find_config_file(&root.to_string_lossy(), &record), Some(wanted));
    }

    #[test]
    fn find_config_file_matches_disabled_cfg_old_from_record() {
        let root = temp_root("cfg-old");
        let dir = root.join("BepInEx").join("config");
        std::fs::create_dir_all(&dir).unwrap();
        let wanted = dir.join("CoolMod.cfg.old");
        std::fs::write(&wanted, "enabled = true").unwrap();
        let record = cfg_record(
            "team-CoolMod",
            "Cool Mod",
            "team-CoolMod",
            vec![InstalledFile {
                rel: "BepInEx/config/CoolMod.cfg.old".into(),
                sha256: String::new(),
            }],
            false,
        );
        assert_eq!(find_config_file(&root.to_string_lossy(), &record), Some(wanted));
    }

    #[test]
    fn find_config_file_falls_back_to_stem_for_old_records() {
        let root = temp_root("cfg-stem");
        let dir = root.join("BepInEx").join("config");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("unrelated.cfg"), "x").unwrap();
        let wanted = dir.join("cool_mod.cfg");
        std::fs::write(&wanted, "x").unwrap();
        let record = cfg_record("team-CoolMod", "Cool Mod", "cool_mod", vec![], false);
        assert_eq!(find_config_file(&root.to_string_lossy(), &record), Some(wanted));
    }

    #[test]
    fn find_config_file_skips_framework_packages() {
        let root = temp_root("cfg-framework");
        let dir = root.join("BepInEx").join("config");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("only.cfg"), "x").unwrap();
        let record = cfg_record(
            "silksong_modding-BepInExPack_Silksong",
            "BepInExPack",
            "BepInExPack",
            vec![],
            true,
        );
        assert_eq!(find_config_file(&root.to_string_lossy(), &record), None);
    }

    #[test]
    fn installed_records_have_stable_order_when_timestamps_tie() {
        let record = |key: &str, installed_at: &str| InstalledRecord {
            key: key.into(),
            name: key.into(),
            namespace: "team".into(),
            version: "1.0.0".into(),
            folder: key.into(),
            installed_at: installed_at.into(),
            framework: false,
            files: vec![],
            description: String::new(),
            readme: String::new(),
            enabled: true,
        };
        let mut list = vec![
            record("team-Zulu", "2026-12-08"),
            record("team-Old", "2026-12-01"),
            record("team-Alpha", "2026-12-08"),
        ];
        sort_installed_records(&mut list);
        assert_eq!(
            list.iter().map(|r| r.key.as_str()).collect::<Vec<_>>(),
            vec!["team-Alpha", "team-Zulu", "team-Old"]
        );
    }

    #[test]
    fn load_installed_skips_manually_deleted_mods() {
        let root = temp_root("stale-mods");
        let alive = InstalledRecord {
            key: "team-Alive".into(),
            name: "Alive".into(),
            namespace: "team".into(),
            version: "1.0".into(),
            folder: "Alive".into(),
            installed_at: "2026-12-08".into(),
            framework: false,
            files: vec![InstalledFile {
                rel: "BepInEx/plugins/Alive/Alive.dll".into(),
                sha256: String::new(),
            }],
            description: String::new(),
            readme: String::new(),
            enabled: true,
        };
        let dead = InstalledRecord {
            key: "team-Dead".into(),
            name: "Dead".into(),
            namespace: "team".into(),
            version: "1.0".into(),
            folder: "Dead".into(),
            installed_at: "2026-12-08".into(),
            framework: false,
            files: vec![InstalledFile {
                rel: "BepInEx/plugins/Dead/Dead.dll".into(),
                sha256: String::new(),
            }],
            description: String::new(),
            readme: String::new(),
            enabled: true,
        };
        save_installed(&root, &[alive, dead]).unwrap();
        let kept = root.join("BepInEx/plugins/Alive/Alive.dll");
        std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
        std::fs::write(&kept, b"dll").unwrap();

        let loaded = load_installed(&root.to_string_lossy());
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].key, "team-Alive");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn installed_snapshot_tracks_manual_deletion_without_cleaning_dirs() {
        let root = temp_root("snapshot-mods");
        let record = InstalledRecord {
            key: "team-Snapshot".into(),
            name: "Snapshot".into(),
            namespace: "team".into(),
            version: "1.0".into(),
            folder: "Snapshot".into(),
            installed_at: "2026-12-10".into(),
            framework: false,
            files: vec![InstalledFile {
                rel: "BepInEx/plugins/Snapshot/Snapshot.dll".into(),
                sha256: String::new(),
            }],
            description: String::new(),
            readme: String::new(),
            enabled: true,
        };
        save_installed(&root, &[record]).unwrap();
        let dll = root.join("BepInEx/plugins/Snapshot/Snapshot.dll");
        std::fs::create_dir_all(dll.parent().unwrap()).unwrap();
        std::fs::write(&dll, b"dll").unwrap();
        let empty_dir = root.join("BepInEx/plugins/MyEmptyFolder");
        std::fs::create_dir_all(&empty_dir).unwrap();

        assert_eq!(installed_snapshot(&root.to_string_lossy()).len(), 1);
        std::fs::remove_file(&dll).unwrap();
        assert!(installed_snapshot(&root.to_string_lossy()).is_empty());
        assert!(
            empty_dir.is_dir(),
            "后台快照不能替用户删掉还没放 Mod 的空目录"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn old_installed_records_without_readme_still_load() {
        let raw = r#"{"key":"team-Mod","name":"Mod","namespace":"team","version":"1.0","folder":"Mod","installed_at":"2026-12-08","framework":false,"files":[]}"#;
        let record: InstalledRecord = serde_json::from_str(raw).unwrap();
        assert!(record.description.is_empty());
        assert!(record.readme.is_empty());
    }

    #[test]
    fn local_zip_install_keeps_readme_as_description() {
        let root = temp_root("local-zip");
        let package = root.join("DemoMod.zip");
        {
            let file = std::fs::File::create(&package).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let options: zip::write::FileOptions<'_, ()> = zip::write::FileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            zip.start_file("README.md", options).unwrap();
            zip.write_all("# Demo Mod\n一个本地测试 Mod，用于验证简介。".as_bytes()).unwrap();
            zip.start_file("manifest.json", options).unwrap();
            zip.write_all(br#"{"name":"DemoMod","version_number":"1.2.3"}"#).unwrap();
            zip.start_file("plugins/DemoMod.dll", options).unwrap();
            zip.write_all(b"dll bytes").unwrap();
            zip.finish().unwrap();
        }

        let records = install_local_files(
            &root.to_string_lossy(),
            &[package],
            &mut |_msg: Msg| {},
        )
        .unwrap();
        assert_eq!(records.len(), 1);
        let record = &records[0];
        assert!(record.key.starts_with("local-"));
        assert_eq!(record.version, "1.2.3");
        assert_eq!(record.namespace, "本地安装");
        assert!(record.description.contains("本地手动安装"));
        assert!(record.description.contains("一个本地测试 Mod"));
        assert!(record.readme.contains("# Demo Mod"));
        assert!(record.readme.contains("用于验证简介"));
        assert!(record.files.iter().any(|f| f.rel == "BepInEx/plugins/DemoMod/DemoMod.dll"));
        assert!(root.join("BepInEx/plugins/DemoMod/DemoMod.dll").is_file());

        uninstall(&root.to_string_lossy(), &record.key).unwrap();
        assert!(!root.join("BepInEx/plugins/DemoMod/DemoMod.dll").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn uninstall_removes_leftover_empty_directories() {
        let root = temp_root("prune-empty-dirs");
        let nested = root.join("BepInEx/plugins/Demo/nested");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("Demo.dll"), b"dll").unwrap();
        std::fs::create_dir_all(root.join("BepInEx/config/Stitchwork/Profiles")).unwrap();
        std::fs::create_dir_all(root.join("BepInEx/patchers")).unwrap();
        std::fs::create_dir_all(root.join("BepInEx/cache/Keep")).unwrap();
        std::fs::write(root.join("BepInEx/cache/Keep/data.bin"), b"keep").unwrap();
        let record = InstalledRecord {
            key: "team-Demo".into(),
            name: "Demo".into(),
            namespace: "team".into(),
            version: "1.0".into(),
            folder: "Demo".into(),
            installed_at: "2026-12-09".into(),
            framework: false,
            files: vec![InstalledFile {
                rel: "BepInEx/plugins/Demo/nested/Demo.dll".into(),
                sha256: String::new(),
            }],
            description: String::new(),
            readme: String::new(),
            enabled: true,
        };
        save_installed(&root, &[record.clone()]).unwrap();

        uninstall(&root.to_string_lossy(), &record.key).unwrap();
        assert!(!root.join("BepInEx/plugins/Demo").exists());
        assert!(!root.join("BepInEx/config/Stitchwork").exists());
        assert!(!root.join("BepInEx/patchers").exists());
        assert!(root.join("BepInEx/cache/Keep/data.bin").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn uninstall_removes_whole_package_and_framework_trees() {
        let root = temp_root("full-tree-uninstall");
        for sub in ["plugins", "core", "patchers", "monomod"] {
            let dir = root.join("BepInEx").join(sub).join("team-Demo");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(format!("{sub}.dll")), b"dll").unwrap();
        }
        std::fs::create_dir_all(root.join("mods/team-Demo")).unwrap();
        let record = InstalledRecord {
            key: "team-Demo".into(),
            name: "Demo".into(),
            namespace: "team".into(),
            version: "1.0".into(),
            folder: "team-Demo".into(),
            installed_at: "2026-12-09".into(),
            framework: false,
            files: vec![InstalledFile {
                rel: "BepInEx/plugins/team-Demo/plugins.dll".into(),
                sha256: String::new(),
            }],
            description: String::new(),
            readme: String::new(),
            enabled: true,
        };
        save_installed(&root, &[record.clone()]).unwrap();
        uninstall(&root.to_string_lossy(), &record.key).unwrap();
        for sub in ["plugins", "core", "patchers", "monomod"] {
            assert!(!root.join("BepInEx").join(sub).join("team-Demo").exists());
        }
        assert!(!root.join("mods/team-Demo").exists());

        std::fs::create_dir_all(root.join("BepInEx/config")).unwrap();
        std::fs::write(root.join("BepInEx/config/game.cfg"), b"cfg").unwrap();
        std::fs::create_dir_all(root.join("mods")).unwrap();
        std::fs::write(root.join("winhttp.dll"), b"dll").unwrap();
        std::fs::write(root.join("doorstop_config.ini"), b"ini").unwrap();
        let framework = InstalledRecord {
            key: "silksong_modding-BepInExPack_Silksong".into(),
            name: "BepInExPack_Silksong".into(),
            namespace: "silksong_modding".into(),
            version: "1.0.3".into(),
            folder: "BepInExPack".into(),
            installed_at: "2026-12-09".into(),
            framework: true,
            files: vec![],
            description: String::new(),
            readme: String::new(),
            enabled: true,
        };
        save_installed(&root, &[framework.clone()]).unwrap();
        uninstall(&root.to_string_lossy(), &framework.key).unwrap();
        assert!(!root.join("BepInEx").exists());
        assert!(!root.join("mods").exists());
        assert!(!root.join("winhttp.dll").exists());
        assert!(!root.join("doorstop_config.ini").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn batch_uninstall_in_profile_removes_plugin_folders_without_scanned_leftovers() {
        let root = temp_root("batch-uninstall-profile");
        let game = root.to_string_lossy().to_string();
        crate::backend::profile_store::enter_silk_profile_mode(&game, "测试").unwrap();

        let mut zips = Vec::new();
        for (namespace, name) in [
            ("danielstegink", "WishUtil"),
            ("MonoDetour", "MonoDetour"),
            ("SFGrenade", "WavLib"),
        ] {
            let package = root.join(format!("{namespace}-{name}.zip"));
            {
                let file = std::fs::File::create(&package).unwrap();
                let mut zip = zip::ZipWriter::new(file);
                let options: zip::write::FileOptions<'_, ()> =
                    zip::write::FileOptions::default()
                        .compression_method(zip::CompressionMethod::Deflated);
                zip.start_file("manifest.json", options).unwrap();
                zip.write_all(format!(r#"{{"name":"{name}","version_number":"1.0.0"}}"#).as_bytes()).unwrap();
                zip.start_file("icon.png", options).unwrap();
                zip.write_all(b"png").unwrap();
                zip.start_file("README.md", options).unwrap();
                zip.write_all(format!("# {name}\nreadme").as_bytes()).unwrap();
                zip.start_file(format!("plugins/{name}.dll"), options).unwrap();
                zip.write_all(b"dll bytes").unwrap();
                zip.start_file(format!("plugins/{name}/assets/data.json"), options).unwrap();
                zip.write_all(b"{}").unwrap();
                zip.finish().unwrap();
            }
            let item = ThunderMod {
                namespace: namespace.into(),
                name: name.into(),
                version: "1.0.0".into(),
                ..Default::default()
            };
            install_package(&package, &game, &item).unwrap();
            zips.push(item.key());
        }

        let before = load_installed(&game);
        assert_eq!(before.len(), 3, "安装后应有三条记录：{:?}", before.iter().map(|r| &r.key).collect::<Vec<_>>());
        let keys: Vec<String> = before.iter().map(|r| r.key.clone()).collect();
        for key in &keys {
            if !before.iter().any(|r| &r.key == key) {
                continue;
            }
            uninstall(&game, key).unwrap();
        }
        let after = load_installed(&game);
        assert!(
            after.is_empty(),
            "批量卸载后不应残留扫描记录：{:?}",
            after.iter().map(|r| (&r.key, &r.folder)).collect::<Vec<_>>()
        );
        assert!(!root.join("BepInEx/plugins/danielstegink-WishUtil").exists());
        assert!(!root.join("BepInEx/plugins/MonoDetour-MonoDetour").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn batch_uninstall_with_framework_first_leaves_no_manual_leftovers() {
        let root = temp_root("batch-uninstall-framework-first");
        let game = root.to_string_lossy().to_string();
        crate::backend::profile_store::enter_silk_profile_mode(&game, "测试").unwrap();

        let framework_zip = root.join("framework.zip");
        {
            let file = std::fs::File::create(&framework_zip).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let options: zip::write::FileOptions<'_, ()> = zip::write::FileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            for (name, bytes) in [
                ("BepInExPack/BepInEx/core/Core.dll", &b"core"[..]),
                ("BepInExPack/BepInEx/config/BepInEx.cfg", &b"[General]\nenabled = true\n"[..]),
                ("BepInExPack/winhttp.dll", &b"winhttp"[..]),
                ("BepInExPack/doorstop_config.ini", &b"[General]\nenabled = true\n"[..]),
            ] {
                zip.start_file(name, options).unwrap();
                zip.write_all(bytes).unwrap();
            }
            zip.finish().unwrap();
        }
        let framework_item = ThunderMod {
            namespace: "silksong_modding".into(),
            name: "BepInExPack_Silksong".into(),
            version: "1.0.3".into(),
            ..Default::default()
        };
        install_package(&framework_zip, &game, &framework_item).unwrap();

        for (namespace, name) in [("danielstegink", "WishUtil"), ("MonoDetour", "MonoDetour")] {
            let package = root.join(format!("{namespace}-{name}.zip"));
            {
                let file = std::fs::File::create(&package).unwrap();
                let mut zip = zip::ZipWriter::new(file);
                let options: zip::write::FileOptions<'_, ()> = zip::write::FileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated);
                zip.start_file("manifest.json", options).unwrap();
                zip.write_all(format!(r#"{{"name":"{name}","version_number":"1.0.0"}}"#).as_bytes()).unwrap();
                zip.start_file("icon.png", options).unwrap();
                zip.write_all(b"png").unwrap();
                zip.start_file("README.md", options).unwrap();
                zip.write_all(format!("# {name}\nreadme").as_bytes()).unwrap();
                zip.start_file(format!("plugins/{name}.dll"), options).unwrap();
                zip.write_all(b"dll bytes").unwrap();
                zip.start_file(format!("plugins/{name}/assets/data.json"), options).unwrap();
                zip.write_all(b"{}").unwrap();
                zip.finish().unwrap();
            }
            let item = ThunderMod {
                namespace: namespace.into(),
                name: name.into(),
                version: "1.0.0".into(),
                ..Default::default()
            };
            install_package(&package, &game, &item).unwrap();
        }

        let before = load_installed(&game);
        assert_eq!(
            before.len(),
            3,
            "安装后应有框架和两个 Mod 三条记录：{:?}",
            before.iter().map(|r| &r.key).collect::<Vec<_>>()
        );
        let mut keys: Vec<String> = before.iter().map(|r| r.key.clone()).collect();
        keys.sort_by_key(|k| !k.contains("BepInExPack"));
        assert!(keys[0].contains("BepInExPack"));
        for (index, key) in keys.iter().enumerate() {
            uninstall(&game, key).unwrap();
            if index == 0 {
                let mid = load_installed(&game);
                assert_eq!(
                    mid.len(),
                    2,
                    "先卸载框架后其余 Mod 记录必须还在：{:?}",
                    mid.iter().map(|r| (&r.key, &r.namespace)).collect::<Vec<_>>()
                );
                assert!(
                    mid.iter().all(|r| !r.key.starts_with("local-")),
                    "其余 Mod 不能被扫成手动安装：{:?}",
                    mid.iter().map(|r| (&r.key, &r.namespace)).collect::<Vec<_>>()
                );
            }
        }
        let after = load_installed(&game);
        assert!(
            after.is_empty(),
            "批量卸载后不应残留扫描记录：{:?}",
            after.iter().map(|r| (&r.key, &r.folder)).collect::<Vec<_>>()
        );
        assert!(!root.join("KMProfiles/测试/BepInEx/plugins/danielstegink-WishUtil").exists());
        assert!(!root.join("KMProfiles/测试/BepInEx/plugins/MonoDetour-MonoDetour").exists());
        assert!(!root.join("KMProfiles/测试/BepInEx/.km-thunderstore.json").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn install_skips_junk_entries_and_dedupes_identical_target_paths() {
        let root = temp_root("junk-dedupe");
        let package = root.join("Plasmid.zip");
        {
            let file = std::fs::File::create(&package).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let options: zip::write::FileOptions<'_, ()> = zip::write::FileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            for (name, bytes) in [
                ("manifest.json", &b"{}"[..]),
                ("plugins/.DS_Store", &b"junk one"[..]),
                ("plugins/Architect/.DS_Store", &b"junk two"[..]),
                ("plugins/Architect/data.json", &b"{}"[..]),
            ] {
                zip.start_file(name, options).unwrap();
                zip.write_all(bytes).unwrap();
            }
            zip.finish().unwrap();
        }
        let item = ThunderMod {
            namespace: "Angeliciasky".into(),
            name: "PlasmidiaEX".into(),
            version: "1.0.0".into(),
            ..Default::default()
        };
        let record = install_package(&package, &root.to_string_lossy(), &item).unwrap();
        assert!(
            record.files.iter().all(|f| !f.rel.to_ascii_lowercase().contains(".ds_store")),
            "系统垃圾文件不应写进游戏目录或安装记录：{:?}",
            record.files.iter().map(|f| &f.rel).collect::<Vec<_>>()
        );
        let mut seen = HashSet::new();
        for file in &record.files {
            assert!(seen.insert(file.rel.to_ascii_lowercase()), "同一目标路径只保留最后写入的一条：{}", file.rel);
        }
        assert_eq!(
            effective_source(&root, &record),
            crate::backend::mods::ModSource::OneClick,
            "刚安装完必须是「一键安装」，不能因重复条目被判成手动覆盖"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn concurrent_metadata_writes_never_corrupt_install_records() {
        let root = temp_root("concurrent-meta-writes");
        let base = cfg_record(
            "team-Keep",
            "Keep",
            "team-Keep",
            vec![InstalledFile {
                rel: "BepInEx/plugins/team-Keep/Keep.dll".into(),
                sha256: String::new(),
            }],
            false,
        );
        let keep_file = root.join("BepInEx/plugins/team-Keep/Keep.dll");
        std::fs::create_dir_all(keep_file.parent().unwrap()).unwrap();
        std::fs::write(&keep_file, b"keep").unwrap();
        save_installed(&root, &[base.clone()]).unwrap();

        std::thread::scope(|scope| {
            for worker in 0..6 {
                let root = root.clone();
                let base = base.clone();
                scope.spawn(move || {
                    for round in 0..30 {
                        let mut list = stored_records(&root);
                        let key = format!("team-Mod{worker}-{round}");
                        list.retain(|r| !r.key.eq_ignore_ascii_case(&key));
                        list.push(cfg_record(
                            &key,
                            &format!("Mod{worker}-{round}"),
                            &key,
                            vec![InstalledFile {
                                rel: format!("BepInEx/plugins/{key}/{key}.dll"),
                                sha256: String::new(),
                            }],
                            false,
                        ));
                        list.push(base.clone());
                        save_installed(&root, &list).unwrap();
                    }
                });
            }
        });

        let text = std::fs::read_to_string(metadata_path(&root)).unwrap();
        let map: HashMap<String, InstalledRecord> =
            serde_json::from_str(&text).expect("并发写入后安装记录必须是完整合法的 JSON");
        assert!(map.contains_key("team-Keep"), "并发写入不能丢掉其它记录");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn record_writers_share_the_metadata_lock() {
        let src = include_str!("thunderstore.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        for name in [
            "pub fn uninstall(",
            "pub fn set_mod_enabled(",
            "pub fn install_local_files<",
        ] {
            let start = code.find(name).unwrap_or_else(|| panic!("找不到 {name}"));
            let block: String = code[start..].chars().take(1600).collect();
            assert!(
                block.contains("RECORD_LOCK.lock()"),
                "{name} 重写安装记录前必须获取 RECORD_LOCK，避免覆盖并发写入的记录"
            );
        }
        let save = code.find("fn metadata_tmp_path(").expect("应有唯一临时文件名函数");
        let save_block: String = code[save..].chars().take(900).collect();
        assert!(
            save_block.contains("fetch_add") || save_block.contains("AtomicU64"),
            "安装记录临时文件必须用唯一名字，不能多个写者共用同一路径"
        );
    }

    #[test]
    fn install_detail_fetch_skips_readme_requests() {
        let src = include_str!("thunderstore.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let start = code
            .find("fn fetch_install_detail(")
            .expect("应有安装专用详情请求");
        let rest = &code[start + 1..];
        let end = rest
            .find("\nfn ")
            .into_iter()
            .chain(rest.find("\npub fn "))
            .min()
            .map(|offset| start + 1 + offset)
            .unwrap_or(code.len());
        let block = &code[start..end];
        assert!(
            block.contains("/api/cyberstorm/listing/"),
            "安装详情只请求一次 Cyberstorm 列表详情"
        );
        assert!(
            !block.contains("/readme/"),
            "安装路径不应再拉 README，省掉一次网络请求"
        );
    }

    #[test]
    fn local_dll_install_generates_description_without_readme() {
        let root = temp_root("local-dll");
        let dll = root.join("SoloMod.dll");
        std::fs::write(&dll, b"dll bytes").unwrap();

        let records = install_local_files(
            &root.to_string_lossy(),
            &[dll],
            &mut |_msg: Msg| {},
        )
        .unwrap();
        let record = &records[0];
        assert!(record.description.contains("没有 README"));
        assert!(record.description.contains("SoloMod.dll"));
        assert!(root.join("BepInEx/plugins/SoloMod/SoloMod.dll").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn thunderstore_json_requests_use_per_url_route_and_retry_5xx() {
        let src = include_str!("thunderstore.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let start = code
            .find("fn get_json(")
            .expect("应有 Thunderstore JSON 请求入口");
        let end = code[start..]
            .find("\nfn ")
            .map(|offset| start + offset)
            .unwrap_or(code.len());
        let block = &code[start..end];
        assert!(
            block.contains("net::agent_for(url)"),
            "必须按目标 URL 选路，不能固定走系统代理"
        );
        assert!(!block.contains("net::agent()"), "不能再用 GitHub 路由请求 Thunderstore");
        assert!(block.contains("for attempt in 0..3u32"), "5xx 应自动重试");
        assert!(block.contains("ureq::Error::Status(502 | 503 | 504, _)"));
    }

    #[test]
    fn listing_url_carries_every_filter_to_next_page() {
        let filter = ThunderListFilter {
            query: "Bep In Ex".into(),
            ordering: "most-downloaded".into(),
            included_categories: vec![1683, 1685],
            excluded_categories: vec![1614],
            section: "section-uuid".into(),
            deprecated: true,
            nsfw: true,
        };
        let url = listing_url(3, &filter);
        assert!(url.starts_with("https://thunderstore.io/api/cyberstorm/listing/hollow-knight-silksong/?"));
        assert!(url.contains("page=3"));
        assert!(url.contains("ordering=most-downloaded"));
        assert!(url.contains("q=Bep%20In%20Ex"));
        assert!(url.contains("included_categories=1683"));
        assert!(url.contains("included_categories=1685"));
        assert!(url.contains("excluded_categories=1614"));
        assert!(url.contains("section=section-uuid"));
        assert!(url.contains("deprecated=true"));
        assert!(url.contains("nsfw=true"));
    }

    #[test]
    fn listing_url_omits_inactive_filters() {
        let url = listing_url(1, &ThunderListFilter::default());
        assert!(url.contains("page=1"));
        assert!(url.contains("ordering=last-updated"));
        assert!(!url.contains("q="));
        assert!(!url.contains("included_categories"));
        assert!(!url.contains("excluded_categories"));
        assert!(!url.contains("section="));
        assert!(!url.contains("deprecated"));
        assert!(!url.contains("nsfw"));
    }

    #[test]
    fn page_count_covers_full_listing() {
        assert_eq!(page_count(0), 1);
        assert_eq!(page_count(1), 1);
        assert_eq!(page_count(20), 1);
        assert_eq!(page_count(21), 2);
        assert_eq!(page_count(471), 24);
    }

    #[test]
    #[ignore = "需要联网，手动运行"]
    fn fetch_filters_reads_sections_and_categories() {
        let filters = fetch_filters().expect("筛选元数据拉取失败");
        assert!(filters.categories.iter().any(|c| c.name == "Mods"));
        assert!(filters.sections.iter().any(|s| s.name == "Mods"));
        assert!(filters.sections.iter().any(|s| s.name == "Modpacks"));
    }

    #[test]
    #[ignore = "需要联网，手动运行"]
    fn fetch_all_default_listing_returns_every_package() {
        let started = std::time::Instant::now();
        let page = fetch_all_filtered(&ThunderListFilter::default()).expect("列表拉取失败");
        println!(
            "fetched {}/{} mods in {:?}",
            page.mods.len(),
            page.total,
            started.elapsed()
        );
        assert_eq!(page.mods.len(), page.total);
        assert!(!page.mods.is_empty());
    }

    #[test]
    fn merge_mods_fresh_listing_overrides_stale_cache_fields() {
        let stale = ThunderMod {
            namespace: "ns".into(),
            name: "demo".into(),
            updated: "2020-01-01T00:00:00Z".into(),
            version: "1.0.0".into(),
            download_count: 10,
            ..Default::default()
        };
        let fresh = ThunderMod {
            namespace: "ns".into(),
            name: "demo".into(),
            updated: "2026-12-14T00:00:00Z".into(),
            version: "2.0.0".into(),
            download_count: 999,
            ..Default::default()
        };
        // 服务端这次没返回的缓存条目必须保留兜底，但同名字段以新数据为准，
        // 否则缓存被旧值锁死，启动渲染与后台刷新排序不一致产生瞬间跳变。
        let only_cached = ThunderMod {
            namespace: "ns".into(),
            name: "old-only".into(),
            ..Default::default()
        };
        let mut merged = merge_mods(vec![stale, only_cached.clone()], vec![fresh]);
        assert_eq!(merged.len(), 2);
        let demo = merged.iter().find(|m| m.name == "demo").unwrap();
        assert_eq!(demo.updated, "2026-12-14T00:00:00Z");
        assert_eq!(demo.version, "2.0.0");
        assert_eq!(demo.download_count, 999);
        assert!(merged.iter().any(|m| m.name == "old-only"));

        // 同名只保留一条，不因合并而重复。
        merged.retain(|m| m.name == "demo");
        assert_eq!(merged.len(), 1);
    }

    #[test]
    fn combine_pages_keeps_server_order_and_deduplicates() {
        let mk = |page, names: &[&str]| ThunderListPage {
            mods: names
                .iter()
                .map(|name| ThunderMod {
                    namespace: "ns".into(),
                    name: (*name).into(),
                    ..Default::default()
                })
                .collect(),
            page,
            total: 3,
        };
        let combined = combine_pages(vec![mk(2, &["c", "a"]), mk(1, &["b", "a"])], 3);
        assert_eq!(
            combined.mods.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(),
            vec!["b", "a", "c"]
        );
        assert_eq!(combined.page, 2);
        assert_eq!(combined.total, 3);
    }

    #[test]
    fn cyberstorm_missing_dependency_is_filled_from_experimental() {
        let cyberstorm = vec![
            "silksong_modding-AssetHelper-1.3.2".to_string(),
            "silksong_modding-BepInExPack_Silksong-1.0.3".to_string(),
            "silksong_modding-FsmUtil-0.3.16".to_string(),
            "silksong_modding-UnityHelper-1.2.0".to_string(),
        ];
        let experimental = vec![
            "silksong_modding-BepInExPack_Silksong-1.0.3".to_string(),
            "Voidlings-Needleforge-0.10.0".to_string(),
            "silksong_modding-FsmUtil-0.3.16".to_string(),
            "silksong_modding-AssetHelper-1.3.2".to_string(),
            "silksong_modding-UnityHelper-1.2.0".to_string(),
        ];

        let merged = reconcile_dependencies(cyberstorm.clone(), Some(5), experimental.clone());
        assert_eq!(merged.len(), 5);
        assert!(merged.iter().any(|dep| dep.contains("Needleforge")));

        let unchanged = reconcile_dependencies(cyberstorm.clone(), Some(4), experimental);
        assert_eq!(unchanged, cyberstorm);
    }

    #[test]
    fn package_index_resolves_install_and_dependencies_without_network() {
        let raw = r#"[
            {"owner":"km-index","name":"SilkLegacy","versions":[
                {"version_number":"0.1.2","date_created":"2026-12-09T00:00:00Z","is_active":true,
                 "dependencies":["ns-Dep-1.2.3"],"download_url":"https://cdn/new.zip","file_size":456},
                {"version_number":"0.1.1","date_created":"2026-12-01T00:00:00Z","is_active":false,
                 "dependencies":[],"download_url":"https://cdn/old.zip","file_size":123}
            ]},
            {"owner":"ns","name":"Dep","versions":[
                {"version_number":"1.2.3","date_created":"2026-11-01T00:00:00Z","is_active":true,
                 "dependencies":[],"download_url":"https://cdn/dep.zip","file_size":789}
            ]}
        ]"#;
        let value: Value = serde_json::from_str(raw).unwrap();
        let index = parse_package_index(&value);
        let stale = ThunderMod {
            namespace: "km-index".into(),
            name: "SilkLegacy".into(),
            version: "0.1.1".into(),
            download_url: "https://old.zip".into(),
            ..Default::default()
        };

        let mut resolver = |namespace: &str, name: &str, wanted: Option<&str>| {
            thunder_mod_from_index(&index, namespace, name, wanted)
                .ok_or_else(|| "本地索引未命中".to_string())
        };
        let target = resolve_install_target(&stale, &mut resolver).unwrap();
        assert_eq!(target.version, "0.1.2");
        assert_eq!(target.download_url, "https://cdn/new.zip");

        let root = temp_root("package-index-install");
        let installed = HashMap::new();
        let mut visited = HashSet::new();
        let mut framework_installed = false;
        let mut order = Vec::new();
        let mut report = |_: Msg| {};
        collect_dependencies(
            &target,
            &root.to_string_lossy(),
            &mut visited,
            &installed,
            &mut framework_installed,
            &mut order,
            &mut resolver,
            &mut report,
            0,
        )
        .unwrap();
        assert_eq!(order.len(), 1);
        assert_eq!(order[0].key(), "ns-Dep");
        assert_eq!(order[0].version, "1.2.3");
    }

    #[test]
    fn dependency_pinned_to_old_version_installs_latest_active() {
        // 依赖串把 MonoDetour 钉在旧版 0.7.9，但包索引里已有更新的 active 0.7.1901。
        // 修复前会精确装 0.7.9，导致刚装完就显示「更新」；修复后应装最新 active 版本。
        let raw = r#"[
            {"owner":"km-pin","name":"Parent","versions":[
                {"version_number":"1.0.0","date_created":"2026-12-10T00:00:00Z","is_active":true,
                 "dependencies":["ns-Dep-0.7.9"],"download_url":"https://cdn/parent.zip","file_size":100}
            ]},
            {"owner":"ns","name":"Dep","versions":[
                {"version_number":"0.7.1901","date_created":"2026-11-20T00:00:00Z","is_active":true,
                 "dependencies":[],"download_url":"https://cdn/dep-new.zip","file_size":200},
                {"version_number":"0.7.9","date_created":"2026-11-01T00:00:00Z","is_active":false,
                 "dependencies":[],"download_url":"https://cdn/dep-old.zip","file_size":150}
            ]}
        ]"#;
        let value: Value = serde_json::from_str(raw).unwrap();
        let index = parse_package_index(&value);
        let target = ThunderMod {
            namespace: "km-pin".into(),
            name: "Parent".into(),
            version: "1.0.0".into(),
            dependencies: vec!["ns-Dep-0.7.9".into()],
            ..Default::default()
        };
        let installed = HashMap::new();
        let mut visited = HashSet::new();
        let mut framework_installed = true; // 跳过框架注入，聚焦依赖版本
        let mut order = Vec::new();
        let mut resolver = |namespace: &str, name: &str, wanted: Option<&str>| {
            thunder_mod_from_index(&index, namespace, name, wanted)
                .ok_or_else(|| "本地索引未命中".to_string())
        };
        let mut report = |_: Msg| {};
        collect_dependencies(
            &target,
            "",
            &mut visited,
            &installed,
            &mut framework_installed,
            &mut order,
            &mut resolver,
            &mut report,
            0,
        )
        .unwrap();
        assert_eq!(order.len(), 1);
        assert_eq!(order[0].key(), "ns-Dep");
        assert_eq!(
            order[0].version, "0.7.1901",
            "依赖应装最新 active 版本，而不是依赖串钉死的旧版本"
        );
        assert_eq!(order[0].download_url, "https://cdn/dep-new.zip");
    }

    #[test]
    fn outdated_installed_dependency_is_upgraded() {
        // 已装旧版依赖 0.7.9，安装父包时应把它升级到最新版，而不是直接跳过。
        let raw = r#"[
            {"owner":"ns","name":"Dep","versions":[
                {"version_number":"0.7.1901","date_created":"2026-11-20T00:00:00Z","is_active":true,
                 "dependencies":[],"download_url":"https://cdn/dep-new.zip","file_size":200},
                {"version_number":"0.7.9","date_created":"2026-11-01T00:00:00Z","is_active":false,
                 "dependencies":[],"download_url":"https://cdn/dep-old.zip","file_size":150}
            ]}
        ]"#;
        let value: Value = serde_json::from_str(raw).unwrap();
        let index = parse_package_index(&value);
        let target = ThunderMod {
            namespace: "km-pin".into(),
            name: "Parent".into(),
            version: "1.0.0".into(),
            dependencies: vec!["ns-Dep-0.7.9".into()],
            ..Default::default()
        };
        let mut installed = HashMap::new();
        installed.insert("ns-dep".to_string(), "0.7.9".to_string());
        let mut visited = HashSet::new();
        let mut framework_installed = true;
        let mut order = Vec::new();
        let mut resolver = |namespace: &str, name: &str, wanted: Option<&str>| {
            thunder_mod_from_index(&index, namespace, name, wanted)
                .ok_or_else(|| "本地索引未命中".to_string())
        };
        let mut report = |_: Msg| {};
        collect_dependencies(
            &target,
            "",
            &mut visited,
            &installed,
            &mut framework_installed,
            &mut order,
            &mut resolver,
            &mut report,
            0,
        )
        .unwrap();
        assert_eq!(order.len(), 1);
        assert_eq!(order[0].version, "0.7.1901");
    }

    #[test]
    fn stale_package_index_yields_to_listed_version() {
        // 实测场景：包索引是几小时前的全量快照，最高只到 0.7.1900，
        // 而首屏列表缓存（卡片上显示的那个版本）已经是 0.7.1901。
        // 依赖必须按列表版本装，否则装完立刻显示「更新」。
        let stale = ThunderMod {
            namespace: "MonoDetour".into(),
            name: "MonoDetour".into(),
            version: "0.7.1900".into(),
            download_url: "https://cdn/old.zip".into(),
            ..Default::default()
        };
        assert_eq!(
            newest_version([Some("0.7.1900"), Some("0.7.1901"), None]).as_deref(),
            Some("0.7.1901")
        );
        assert!(!local_candidate_up_to_date("0.7.1900", Some("0.7.1901")));
        assert!(local_candidate_up_to_date("0.7.1901", Some("0.7.1901")));

        assert!(
            pick_local_dependency(Some(&stale), None, Some("0.7.1901")).is_none(),
            "索引落后于列表版本时必须走联网刷新"
        );
        let fresh = ThunderMod {
            version: "0.7.1901".into(),
            download_url: "https://cdn/new.zip".into(),
            ..stale.clone()
        };
        let chosen = pick_local_dependency(Some(&fresh), None, Some("0.7.1901")).unwrap();
        assert_eq!(chosen.version, "0.7.1901");
        assert_eq!(chosen.download_url, "https://cdn/new.zip");

        // 没有列表线索时保持原来「索引命中就不联网」的行为。
        let offline = pick_local_dependency(Some(&stale), None, None).unwrap();
        assert_eq!(offline.version, "0.7.1900");
    }

    #[test]
    fn install_uses_package_index_without_cached_detail_or_network() {
        use std::io::Write;

        let raw = r#"[
            {"owner":"kmindexinstall","name":"Target","versions":[
                {"version_number":"1.0.0","date_created":"2026-12-10T00:00:00Z","is_active":true,
                 "dependencies":["kmindexinstall-Dep-9.9.9"],"download_url":"https://invalid.example/target.zip","file_size":456}
            ]},
            {"owner":"kmindexinstall","name":"Dep","versions":[
                {"version_number":"9.9.9","date_created":"2026-12-10T00:00:00Z","is_active":true,
                 "dependencies":[],"download_url":"https://invalid.example/dep.zip","file_size":789}
            ]}
        ]"#;
        let value: Value = serde_json::from_str(raw).unwrap();
        let _index = set_cached_package_index(parse_package_index(&value));

        let root = temp_root("index-install");
        let cache_dir = config::silksong_download_dir().join("thunderstore");
        std::fs::create_dir_all(&cache_dir).unwrap();
        let target_zip = cache_dir.join("kmindexinstall-Target-1.0.0.zip");
        let dep_zip = cache_dir.join("kmindexinstall-Dep-9.9.9.zip");
        for (path, name) in [(&target_zip, "Target"), (&dep_zip, "Dep")] {
            let file = std::fs::File::create(path).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let options: zip::write::FileOptions<'_, ()> = zip::write::FileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            zip.start_file("manifest.json", options).unwrap();
            zip.write_all(format!(r#"{{"name":"{name}","version_number":"1.0.0"}}"#).as_bytes())
                .unwrap();
            zip.start_file(format!("plugins/{name}/{name}.dll"), options)
                .unwrap();
            zip.write_all(b"dll bytes").unwrap();
            zip.finish().unwrap();
        }

        let framework = InstalledRecord {
            key: "silksong_modding-BepInExPack_Silksong".into(),
            name: "BepInExPack_Silksong".into(),
            namespace: "silksong_modding".into(),
            version: "1.0.3".into(),
            folder: "BepInExPack_Silksong".into(),
            installed_at: "2026-12-08".into(),
            framework: true,
            files: vec![InstalledFile {
                rel: "BepInEx/winhttp.dll".into(),
                sha256: String::new(),
            }],
            description: String::new(),
            readme: String::new(),
            enabled: true,
        };
        save_installed(&root, &[framework]).unwrap();
        std::fs::create_dir_all(root.join("BepInEx")).unwrap();
        std::fs::write(root.join("BepInEx/winhttp.dll"), b"doorstop").unwrap();

        let item = ThunderMod {
            namespace: "kmindexinstall".into(),
            name: "Target".into(),
            version: "0.0.1".into(),
            download_url: String::new(),
            dependencies: vec![],
            ..Default::default()
        };
        let mut lines = Vec::new();
        let result = install_from_thunderstore(
            &item,
            &root.to_string_lossy(),
            &mut |msg: Msg| lines.push(msg.text),
            &mut |_, _| {},
            &DownloadControl::default(),
            &mut |_| {},
        );
        assert!(result.is_ok(), "索引命中应可直接安装：{:?}；日志={lines:?}", result.err());
        assert!(
            !lines.iter().any(|text| text.contains("正在解析依赖")),
            "索引命中不应再联网解析依赖：{lines:?}"
        );

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_file(&target_zip);
        let _ = std::fs::remove_file(&dep_zip);
    }

    #[test]
    fn install_reuses_cached_details_without_network() {
        use std::io::Write;

        let root = temp_root("cached-detail-install");
        let cache_dir = config::silksong_download_dir().join("thunderstore");
        std::fs::create_dir_all(&cache_dir).unwrap();
        let target = ThunderMod {
            namespace: "km-cacheprobe".into(),
            name: "Target".into(),
            version: "1.0.0".into(),
            download_url: "https://invalid.example/target.zip".into(),
            dependencies: vec!["km-cacheprobe-Dep-1.0.0".into()],
            ..Default::default()
        };
        let dep = ThunderMod {
            namespace: "km-cacheprobe".into(),
            name: "Dep".into(),
            version: "1.0.0".into(),
            download_url: "https://invalid.example/dep.zip".into(),
            ..Default::default()
        };
        save_detail_cache(&target);
        save_detail_cache(&dep);

        let target_zip = cache_dir.join("km-cacheprobe-Target-1.0.0.zip");
        let dep_zip = cache_dir.join("km-cacheprobe-Dep-1.0.0.zip");
        for (path, name) in [(&target_zip, "Target"), (&dep_zip, "Dep")] {
            let file = std::fs::File::create(path).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let options: zip::write::FileOptions<'_, ()> = zip::write::FileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            zip.start_file("manifest.json", options).unwrap();
            zip.write_all(format!(r#"{{"name":"{name}","version_number":"1.0.0"}}"#).as_bytes())
                .unwrap();
            zip.start_file(format!("plugins/{name}/{name}.dll"), options)
                .unwrap();
            zip.write_all(b"dll bytes").unwrap();
            zip.finish().unwrap();
        }

        // 假装框架已安装，避免测试被无关的框架包详情请求带偏。
        let framework = InstalledRecord {
            key: "silksong_modding-BepInExPack_Silksong".into(),
            name: "BepInExPack_Silksong".into(),
            namespace: "silksong_modding".into(),
            version: "1.0.3".into(),
            folder: "BepInExPack_Silksong".into(),
            installed_at: "2026-12-08".into(),
            framework: true,
            files: vec![InstalledFile {
                rel: "BepInEx/winhttp.dll".into(),
                sha256: String::new(),
            }],
            description: String::new(),
            readme: String::new(),
            enabled: true,
        };
        save_installed(&root, &[framework]).unwrap();
        std::fs::create_dir_all(root.join("BepInEx")).unwrap();
        std::fs::write(root.join("BepInEx/winhttp.dll"), b"doorstop").unwrap();

        let mut lines = Vec::new();
        let result = install_from_thunderstore(
            &target,
            &root.to_string_lossy(),
            &mut |msg: Msg| lines.push(msg.text),
            &mut |_, _| {},
            &DownloadControl::default(),
            &mut |_| {},
        );
        assert!(result.is_ok(), "缓存详情+缓存 zip 应可离线安装：{:?}", result.err());
        assert!(
            !lines.iter().any(|text| text.contains("正在解析依赖")),
            "缓存命中的依赖不应再联网解析：{lines:?}"
        );

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_file(detail_cache_path(&target.namespace, &target.name));
        let _ = std::fs::remove_file(detail_cache_path(&dep.namespace, &dep.name));
        let _ = std::fs::remove_file(&target_zip);
        let _ = std::fs::remove_file(&dep_zip);
    }

    #[test]
    fn install_target_refreshes_stale_but_complete_detail() {
        let stale = ThunderMod {
            namespace: "km-fresh-probe".into(),
            name: "Missing".into(),
            version: "0.1.1".into(),
            download_url: "https://old.example/Missing.zip".into(),
            dependencies: vec!["silksong_modding-FsmUtil-0.3.16".into()],
            ..Default::default()
        };
        let fresh = ThunderMod {
            version: "0.1.2".into(),
            download_url: "https://new.example/Missing.zip".into(),
            dependencies: vec!["Voidlings-Needleforge-0.10.0".into()],
            ..Default::default()
        };

        let target = resolve_install_target(
            &stale,
            &mut |namespace: &str, name: &str, wanted: Option<&str>| {
                assert_eq!(namespace, "km-fresh-probe");
                assert_eq!(name, "Missing");
                assert_eq!(wanted, None);
                Ok(fresh.clone())
            },
        )
        .unwrap();
        assert_eq!(target.version, "0.1.2");
        assert_eq!(target.download_url, "https://new.example/Missing.zip");
        assert!(target.dependencies.iter().any(|dep| dep.contains("Needleforge")));

        let offline = resolve_install_target(
            &stale,
            &mut |namespace: &str, name: &str, wanted: Option<&str>| {
                let _ = (namespace, name, wanted);
                Err("离线".into())
            },
        )
        .unwrap();
        assert_eq!(offline.version, "0.1.1");
    }

    #[test]
    fn parses_community_listing() {
        let raw = r#"{"count":471,"results":[{"namespace":"ebkr","name":"r2modman","description":"mod manager","icon_url":"https://cdn/a.png","download_count":10943454,"rating_count":1502,"size":363970040,"last_updated":"2026-10-29T00:53:41Z","is_pinned":true,"categories":[{"name":"Utility"}]}]}"#;
        let value: Value = serde_json::from_str(raw).unwrap();
        let list = value.get("results").and_then(Value::as_array).unwrap();
        let item = ThunderMod {
            namespace: jstr(&list[0], "namespace"),
            name: jstr(&list[0], "name"),
            description: jstr(&list[0], "description"),
            icon_url: jstr(&list[0], "icon_url"),
            author: jstr(&list[0], "namespace"),
            download_count: ju64(&list[0], "download_count"),
            is_pinned: list[0].get("is_pinned").and_then(Value::as_bool).unwrap_or(false),
            ..Default::default()
        };
        assert_eq!(item.key(), "ebkr-r2modman");
        assert_eq!(item.download_count, 10_943_454);
        assert!(item.is_pinned);
    }

    #[test]
    fn page_url_uses_silksong_community() {
        let item = ThunderMod { namespace: "a".into(), name: "b".into(), ..Default::default() };
        assert_eq!(item.page_url(), "https://thunderstore.io/c/hollow-knight-silksong/p/a/b/");
    }

    #[test]
    fn safe_component_strips_slashes() {
        assert_eq!(safe_component("some/name"), "some_name");
    }

    #[test]
    fn thunderstore_cdn_url_points_to_actual_package_zip() {
        assert_eq!(
            thunderstore_cdn_url("ebkr-r2modman-3.2.21.zip").as_deref(),
            Some("https://ccdn.thunderstore.io/live/repository/packages/ebkr-r2modman-3.2.21.zip")
        );
        assert!(thunderstore_cdn_url("../bad.zip").is_none());
        assert!(thunderstore_cdn_url("bad").is_none());
    }

    #[test]
    fn mod_install_tries_cdn_before_official_download_url() {
        let src = include_str!("thunderstore.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let start = code
            .find("let mut urls = Vec::new();")
            .expect("安装流程应准备多个下载源");
        let end = code
            .find("download_package(&urls, &file_name")
            .expect("安装流程应把候选源交给下载函数");
        assert!(start < end);
        let block = &code[start..end];
        assert!(block.contains("thunderstore_cdn_url(&file_name)"));
        assert!(block.contains("urls.push(cdn)"));
        assert!(block.contains("urls.push(mod_item.download_url.clone())"));
        assert!(block.find("urls.push(cdn)").unwrap() < block.find("urls.push(mod_item.download_url.clone())").unwrap());

        let download_start = code
            .find("pub fn download_package(")
            .expect("应有包体下载函数");
        let download_end = download_start + code[download_start..]
            .find("fn metadata_path(")
            .expect("应能定位到后续函数");
        let download = &code[download_start..download_end];
        assert!(download.contains("for url in urls"));
        assert!(download.contains("net::is_cancelled(&e)"));
        assert!(download.contains("所有下载源都失败"));
    }

    #[test]
    fn list_page_reads_count_and_items() {
        let raw = r#"{"count":471,"next":"https://thunderstore.io/api/cyberstorm/listing/hollow-knight-silksong/?page=2","previous":null,"results":[{"namespace":"a","name":"b","download_count":12}]}"#;
        let value: Value = serde_json::from_str(raw).unwrap();
        let page = parse_list_page(&value, 1);
        assert_eq!(page.total, 471);
        assert_eq!(page.mods.len(), 1);
    }

    #[test]
    fn dependency_splits_from_the_right() {
        assert_eq!(
            parse_dependency("BepInEx-BepInExPack-5.4.2100"),
            Some(("BepInEx".into(), "BepInExPack".into(), "5.4.2100".into()))
        );
        assert_eq!(
            parse_dependency("hk-mod-name-1.2.3"),
            Some(("hk".into(), "mod-name".into(), "1.2.3".into()))
        );
        assert!(parse_dependency("broken").is_none());
        assert!(is_framework_key("BepInEx-BepInExPack"));
        assert!(is_framework_key("silksong_modding-BepInExPack_Silksong"));
        assert!(!is_framework_key("BepInEx-SomeMod"));
    }

    #[test]
    fn ordinary_package_routes_to_bepinex_layout() {
        assert_eq!(
            route_ordinary(Path::new("plugins/Main.dll"), "Owner-Mod"),
            Some(PathBuf::from("BepInEx/plugins/Owner-Mod/Main.dll"))
        );
        assert_eq!(
            route_ordinary(Path::new("BepInEx/core/Core.dll"), "Owner-Mod"),
            Some(PathBuf::from("BepInEx/core/Owner-Mod/Core.dll"))
        );
        assert_eq!(
            route_ordinary(Path::new("config/mod.cfg"), "Owner-Mod"),
            Some(PathBuf::from("BepInEx/config/mod.cfg"))
        );
        assert_eq!(
            route_ordinary(Path::new("README/monkey.mm.dll"), "Owner-Mod"),
            Some(PathBuf::from("BepInEx/monomod/Owner-Mod/monkey.mm.dll"))
        );
        assert_eq!(
            route_ordinary(Path::new("resources/icon.dat"), "Owner-Mod"),
            Some(PathBuf::from("BepInEx/plugins/Owner-Mod/resources/icon.dat"))
        );
    }

    #[test]
    fn metadata_only_plugin_folder_matches_r2modman_layout() {
        let root = temp_root("metadata-plugin-folder");
        let package = root.join("MonoDetour_BepInEx_5.zip");
        {
            let file = std::fs::File::create(&package).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let options: zip::write::FileOptions<'_, ()> = zip::write::FileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            zip.start_file("README.md", options).unwrap();
            zip.write_all(b"# MonoDetour").unwrap();
            zip.start_file("manifest.json", options).unwrap();
            zip.write_all(br#"{"name":"MonoDetour_BepInEx_5"}"#).unwrap();
            zip.start_file("core/Core.dll", options).unwrap();
            zip.write_all(b"core dll").unwrap();
            zip.start_file("patchers/Patcher.dll", options).unwrap();
            zip.write_all(b"patcher dll").unwrap();
            zip.finish().unwrap();
        }
        let item = ThunderMod {
            namespace: "MonoDetour".into(),
            name: "MonoDetour_BepInEx_5".into(),
            version: "0.7.1900".into(),
            ..Default::default()
        };

        let record = install_package(&package, &root.to_string_lossy(), &item).unwrap();
        let plugin = root.join("BepInEx/plugins/MonoDetour-MonoDetour_BepInEx_5");
        assert!(plugin.join("README.md").is_file());
        assert!(plugin.join("manifest.json").is_file());
        assert!(!plugin.join("Core.dll").exists());
        assert!(root.join("BepInEx/core/MonoDetour-MonoDetour_BepInEx_5/Core.dll").is_file());
        assert!(root.join("BepInEx/patchers/MonoDetour-MonoDetour_BepInEx_5/Patcher.dll").is_file());
        assert!(record.files.iter().any(|f| f.rel.ends_with("MonoDetour_BepInEx_5/README.md")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn disable_mod_appends_old_and_enable_restores_it() {
        let root = temp_root("toggle-mod");
        let plugin = root.join("BepInEx/plugins/DemoMod");
        std::fs::create_dir_all(&plugin).unwrap();
        std::fs::write(plugin.join("DemoMod.dll"), b"dll").unwrap();
        std::fs::write(plugin.join("README.txt"), b"readme").unwrap();
        let record = InstalledRecord {
            key: "team-DemoMod".into(),
            name: "DemoMod".into(),
            namespace: "team".into(),
            version: "1.0".into(),
            folder: "DemoMod".into(),
            installed_at: "2026-12-08".into(),
            framework: false,
            files: vec![
                InstalledFile {
                    rel: "BepInEx/plugins/DemoMod/DemoMod.dll".into(),
                    sha256: String::new(),
                },
                InstalledFile {
                    rel: "BepInEx/plugins/DemoMod/README.txt".into(),
                    sha256: String::new(),
                },
            ],
            description: String::new(),
            readme: String::new(),
            enabled: true,
        };
        save_installed(&root, &[record]).unwrap();

        set_mod_enabled(&root.to_string_lossy(), "team-DemoMod", false).unwrap();
        assert!(!plugin.join("DemoMod.dll").exists());
        assert!(plugin.join("DemoMod.dll.old").exists());
        assert!(plugin.join("README.txt.old").exists());
        let saved = load_installed(&root.to_string_lossy());
        assert!(!saved[0].enabled);
        assert!(saved[0].files.iter().all(|f| f.rel.ends_with(".old")));

        set_mod_enabled(&root.to_string_lossy(), "team-DemoMod", true).unwrap();
        assert!(plugin.join("DemoMod.dll").exists());
        assert!(plugin.join("README.txt").exists());
        let saved = load_installed(&root.to_string_lossy());
        assert!(saved[0].enabled);
        assert!(saved[0].files.iter().all(|f| !f.rel.ends_with(".old")));
    }

    #[test]
    fn disable_mod_without_plugins_dir_still_toggles_patcher_files() {
        let root = temp_root("toggle-patcher-only");
        let patcher = root.join("BepInEx/patchers/OnlyPatcher");
        std::fs::create_dir_all(&patcher).unwrap();
        std::fs::write(patcher.join("Patcher.dll"), b"dll").unwrap();
        let record = InstalledRecord {
            key: "team-OnlyPatcher".into(),
            name: "OnlyPatcher".into(),
            namespace: "team".into(),
            version: "1.0".into(),
            folder: "OnlyPatcher".into(),
            installed_at: "2026-12-09".into(),
            framework: false,
            files: vec![InstalledFile {
                rel: "BepInEx/patchers/OnlyPatcher/Patcher.dll".into(),
                sha256: String::new(),
            }],
            description: String::new(),
            readme: String::new(),
            enabled: true,
        };
        save_installed(&root, &[record]).unwrap();

        set_mod_enabled(&root.to_string_lossy(), "team-OnlyPatcher", false).unwrap();
        assert!(!patcher.join("Patcher.dll").exists());
        assert!(patcher.join("Patcher.dll.old").exists());
        let saved = load_installed(&root.to_string_lossy());
        assert!(!saved[0].enabled);
        assert!(saved[0].files[0].rel.ends_with(".old"));

        set_mod_enabled(&root.to_string_lossy(), "team-OnlyPatcher", true).unwrap();
        assert!(patcher.join("Patcher.dll").exists());
        let saved = load_installed(&root.to_string_lossy());
        assert!(saved[0].enabled);
        assert!(!saved[0].files[0].rel.ends_with(".old"));
    }

    #[test]
    fn framework_disable_writes_doorstop_config() {
        let root = temp_root("toggle-framework");
        std::fs::create_dir_all(root.join("BepInEx")).unwrap();
        std::fs::write(
            root.join("doorstop_config.ini"),
            "[General]\nenabled = true\ntarget_assembly=BepInEx\\core\\BepInEx.Preloader.dll\n",
        )
        .unwrap();
        let record = InstalledRecord {
            key: "team-BepInExPack".into(),
            name: "BepInExPack".into(),
            namespace: "team".into(),
            version: "5.4".into(),
            folder: "BepInExPack".into(),
            installed_at: "2026-12-08".into(),
            framework: true,
            files: vec![],
            description: String::new(),
            readme: String::new(),
            enabled: true,
        };
        save_installed(&root, &[record]).unwrap();

        set_mod_enabled(&root.to_string_lossy(), "team-BepInExPack", false).unwrap();
        let config = std::fs::read_to_string(root.join("doorstop_config.ini")).unwrap();
        assert!(config.contains("enabled = false"));
        assert!(config.contains("target_assembly="));
        assert!(!load_installed(&root.to_string_lossy())[0].enabled);

        set_mod_enabled(&root.to_string_lossy(), "team-BepInExPack", true).unwrap();
        let config = std::fs::read_to_string(root.join("doorstop_config.ini")).unwrap();
        assert!(config.contains("enabled = true"));
    }

    #[test]
    fn framework_pack_flattens_to_game_root() {
        let entries = vec![
            (PathBuf::from("BepInExPack/winhttp.dll"), Vec::new()),
            (PathBuf::from("BepInExPack/BepInEx/core/Core.dll"), Vec::new()),
        ];
        assert_eq!(framework_root(&entries).as_deref(), Some("BepInExPack"));
        assert_eq!(
            route_framework(Path::new("BepInExPack/winhttp.dll"), "BepInExPack"),
            Some(PathBuf::from("winhttp.dll"))
        );
        assert_eq!(
            route_framework(Path::new("BepInExPack/BepInEx/core/Core.dll"), "BepInExPack"),
            Some(PathBuf::from("BepInEx/core/Core.dll"))
        );
    }

    #[test]
    fn silk_profile_mode_isolates_plugins_and_metadata_through_junction() {
        let root = temp_root("silk-profile-isolation");
        let game = root.to_string_lossy().to_string();
        crate::backend::profile_store::enter_silk_profile_mode(&game, "A").unwrap();
        let dll = root.join("Solo.dll");
        std::fs::write(&dll, b"dll bytes").unwrap();
        let records = install_local_files(&game, &[dll], &mut |_msg: Msg| {}).unwrap();
        assert_eq!(records.len(), 1);
        assert!(root.join("BepInEx/plugins/Solo/Solo.dll").is_file());
        assert!(
            root.join("BepInEx/.km-thunderstore.json").is_file(),
            "方案模式下安装记录沿用老路径 BepInEx/.km-thunderstore.json（经联接落在当前方案内）"
        );
        assert!(root.join("KMProfiles/A/BepInEx/.km-thunderstore.json").is_file());

        // 第二套方案完全独立：看不到 A 的插件和安装记录。
        crate::backend::profile_store::create_silk_profile_dir(&game, "B").unwrap();
        crate::backend::profile_store::switch_silk_to(&game, "B").unwrap();
        assert!(load_installed(&game).is_empty());
        assert!(!root.join("BepInEx/plugins/Solo").exists());

        // 切回 A：插件、记录、启停和卸载都通过联接正常工作。
        crate::backend::profile_store::switch_silk_to(&game, "A").unwrap();
        let list = load_installed(&game);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "Solo");
        set_mod_enabled(&game, &list[0].key, false).unwrap();
        assert!(!root.join("BepInEx/plugins/Solo/Solo.dll").exists());
        assert!(root.join("BepInEx/plugins/Solo/Solo.dll.old").exists());
        uninstall(&game, &list[0].key).unwrap();
        assert!(!root.join("KMProfiles/A/Solo").exists());
        assert!(
            profile_store::is_link(&root.join("BepInEx")),
            "卸载插件不能把方案联接一起删掉"
        );

        crate::backend::profile_store::switch_silk_to(&game, "B").unwrap();
        crate::backend::profile_store::restore_silk_plain_mods(&game).unwrap();
        crate::backend::profile_store::remove_silk_profile_dir(&game, "A").unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn silk_profiles_isolate_whole_bepinex_framework_and_records() {
        let root = temp_root("silk-profile-framework");
        let game = root.to_string_lossy().to_string();
        crate::backend::profile_store::enter_silk_profile_mode(&game, "A").unwrap();

        let package = root.join("framework.zip");
        {
            let file = std::fs::File::create(&package).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let options: zip::write::FileOptions<'_, ()> = zip::write::FileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            for (name, bytes) in [
                ("BepInExPack/BepInEx/core/Core.dll", &b"core"[..]),
                ("BepInExPack/BepInEx/config/BepInEx.cfg", &b"[General]\nenabled = true\n"[..]),
                ("BepInExPack/winhttp.dll", &b"winhttp"[..]),
                ("BepInExPack/doorstop_config.ini", &b"[General]\nenabled = true\n"[..]),
            ] {
                zip.start_file(name, options).unwrap();
                zip.write_all(bytes).unwrap();
            }
            zip.finish().unwrap();
        }
        let item = ThunderMod {
            namespace: "silksong_modding".into(),
            name: "BepInExPack_Silksong".into(),
            version: "1.0.3".into(),
            ..Default::default()
        };
        let record = install_package(&package, &game, &item).unwrap();
        assert!(record.framework);
        assert!(root.join("KMProfiles/A/BepInEx/core/Core.dll").is_file());
        assert!(root.join("KMProfiles/A/BepInEx/config/BepInEx.cfg").is_file());
        assert!(
            root.join("KMProfiles/A/winhttp.dll").is_file(),
            "框架加载器文件应吸收进方案目录"
        );
        assert!(root.join("winhttp.dll").is_file());
        assert!(root.join("KMProfiles/A/BepInEx/.km-thunderstore.json").is_file());
        assert_eq!(
            load_installed(&game).iter().filter(|r| r.framework).count(),
            1
        );

        let dll = root.join("Solo.dll");
        std::fs::write(&dll, b"dll bytes").unwrap();
        install_local_files(&game, &[dll], &mut |_msg: Msg| {}).unwrap();

        // 第二套空方案：不能看到也不能借用 A 的框架和加载器。
        crate::backend::profile_store::create_silk_profile_dir(&game, "B").unwrap();
        crate::backend::profile_store::switch_silk_to(&game, "B").unwrap();
        assert!(load_installed(&game).is_empty(), "空方案不能借用别的方案的框架记录");
        assert!(!root.join("BepInEx/core").exists());
        assert!(!root.join("winhttp.dll").exists());
        for _ in 0..20 {
            assert!(installed_snapshot(&game).is_empty());
        }

        // 切回 A：框架、配置、加载器和插件都随方案恢复。
        crate::backend::profile_store::switch_silk_to(&game, "A").unwrap();
        let list = load_installed(&game);
        assert!(list.iter().any(|r| r.framework));
        assert!(list.iter().any(|r| r.name == "Solo"));

        // 停用框架只改 A 自己的 doorstop_config.ini，并同步到根目录。
        set_mod_enabled(&game, "silksong_modding-BepInExPack_Silksong", false).unwrap();
        assert!(std::fs::read_to_string(root.join("KMProfiles/A/doorstop_config.ini"))
            .unwrap()
            .contains("enabled = false"));
        assert!(std::fs::read_to_string(root.join("doorstop_config.ini"))
            .unwrap()
            .contains("enabled = false"));
        assert!(!load_installed(&game)
            .iter()
            .find(|r| r.framework)
            .unwrap()
            .enabled);

        // 同一方案里同时有旧包和新包两条框架记录时，始终归一为当前社区包，不会随机闪烁。
        let meta_path = root.join("KMProfiles/A/BepInEx/.km-thunderstore.json");
        let mut map: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&meta_path).unwrap()).unwrap();
        map.as_object_mut().unwrap().insert(
            "BepInEx-BepInExPack_Silksong".into(),
            serde_json::json!({
                "key": "BepInEx-BepInExPack_Silksong",
                "name": "BepInExPack_Silksong",
                "namespace": "BepInEx",
                "version": "5.4.75304",
                "folder": "BepInExPack",
                "installed_at": "",
                "framework": true,
                "files": [],
                "enabled": true
            }),
        );
        std::fs::write(&meta_path, serde_json::to_string_pretty(&map).unwrap()).unwrap();
        for _ in 0..20 {
            let snapshot = installed_snapshot(&game);
            let frameworks: Vec<_> = snapshot
                .iter()
                .filter(|(key, _, _, _)| key.contains("BepInExPack"))
                .collect();
            assert_eq!(frameworks.len(), 1, "重复框架记录应归一到一条");
            assert!(frameworks[0]
                .0
                .eq_ignore_ascii_case("silksong_modding-BepInExPack_Silksong"));
        }

        // 卸载框架：删核心和加载器，保留插件、安装记录和方案联接。
        uninstall(&game, "silksong_modding-BepInExPack_Silksong").unwrap();
        assert!(!root.join("KMProfiles/A/BepInEx/core").exists());
        assert!(root.join("KMProfiles/A/BepInEx/plugins/Solo/Solo.dll").is_file());
        assert!(profile_store::is_link(&root.join("BepInEx")));
        assert!(!root.join("winhttp.dll").exists());
        assert!(
            root.join("KMProfiles/A/BepInEx/.km-thunderstore.json").is_file(),
            "卸载框架不能删掉安装记录"
        );
        let list = load_installed(&game);
        assert!(!list.iter().any(|r| r.framework));
        assert!(
            list.iter().any(|r| r.key == "local-solo" && r.namespace == "本地安装"),
            "其它 Mod 的安装记录必须保留，不能被扫成手动安装：{:?}",
            list.iter().map(|r| (&r.key, &r.namespace)).collect::<Vec<_>>()
        );
        assert!(!list.iter().any(|r| r.key.starts_with("local-dir-")));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn read_installed_readme_prefers_recorded_readme_file() {
        let root = temp_root("readme-record");
        let dir = root.join("BepInEx/plugins/Demo");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("README.md"), "# Recorded\n来自安装记录").unwrap();
        let record = cfg_record(
            "team-Demo",
            "Demo",
            "Demo",
            vec![InstalledFile {
                rel: "BepInEx/plugins/Demo/README.md".into(),
                sha256: String::new(),
            }],
            false,
        );
        let text = read_installed_readme(root.to_str().unwrap(), &record).unwrap();
        assert!(text.contains("来自安装记录"), "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn read_installed_readme_scans_plugin_folder_for_legacy_records() {
        let root = temp_root("readme-legacy");
        let dir = root.join("BepInEx/plugins/OldMod");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("README.md"), "# Old\n旧记录也能读到 README").unwrap();
        let record = cfg_record("team-OldMod", "OldMod", "OldMod", vec![], false);
        let text = read_installed_readme(root.to_str().unwrap(), &record).unwrap();
        assert!(text.contains("旧记录也能读到"), "{text}");

        let framework = cfg_record(
            "team-BepInEx",
            "BepInEx",
            "BepInEx",
            vec![],
            true,
        );
        assert!(read_installed_readme(root.to_str().unwrap(), &framework).is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn read_installed_readme_supports_disabled_old_suffix() {
        let root = temp_root("readme-old");
        let dir = root.join("BepInEx/plugins/Disabled");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("README.md.old"), "# Disabled\n停用后仍显示完整说明").unwrap();
        let record = cfg_record(
            "team-Disabled",
            "Disabled",
            "Disabled",
            vec![InstalledFile {
                rel: "BepInEx/plugins/Disabled/README.md.old".into(),
                sha256: String::new(),
            }],
            false,
        );
        let text = read_installed_readme(root.to_str().unwrap(), &record).unwrap();
        assert!(text.contains("停用后仍显示完整说明"), "{text}");
        let legacy = cfg_record("team-Old", "Old", "Disabled", vec![], false);
        let text = read_installed_readme(root.to_str().unwrap(), &legacy).unwrap();
        assert!(text.contains("停用后仍显示完整说明"), "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
