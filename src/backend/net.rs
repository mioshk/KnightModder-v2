//! 在线 Mod 目录拉取与解析。
//!
//! 数据源与 Python 版完全一致：先试实时源（ghproxy / raw / gitmirror），
//! 全都失败再退到 jsDelivr 的 CDN 兜底。国内网络下 raw.githubusercontent 常年不通，
//! 所以顺序不能反。

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::backend::refs;

const MODLINKS_PATH: &str = "ModLinks.xml";

/// GitHub 加速节点。前四个和 gh-proxy 官网当前转换器完全一致，
/// 官网把 v4.gh-proxy.org 标为推荐节点；老域名留在后面兜底，不删。
const GITHUB_PROXIES: &[&str] = &[
    "https://v4.gh-proxy.org/",
    "https://gh-proxy.org/",
    "https://v6.gh-proxy.org/",
    "https://cdn.gh-proxy.org/",
    "https://gh-proxy.com/",
    "https://ghfast.top/",
    "https://ghproxy.net/",
    "https://mirror.ghproxy.com/",
];

fn is_github_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    [
        "github.com/",
        "api.github.com/",
        "raw.githubusercontent.com/",
        "objects.githubusercontent.com/",
        "codeload.github.com/",
    ]
    .iter()
    .any(|host| lower.contains(host))
}

fn already_proxied(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    GITHUB_PROXIES.iter().any(|prefix| lower.starts_with(prefix))
}

fn host_of(url: &str) -> String {
    url.split("//")
        .nth(1)
        .and_then(|s| s.split('/').next())
        .unwrap_or(url)
        .to_string()
}

/// 把任意 GitHub 链接展开为「多个国内代理 + 原地址」的候选列表。
/// 已经是代理地址、非 GitHub 地址、空地址都原样返回，防止二次代理。
pub(crate) fn proxy_candidates(url: &str) -> Vec<String> {
    let original = url.trim();
    if original.is_empty() || !is_github_url(original) || already_proxied(original) {
        return vec![original.to_string()];
    }

    let mut urls = Vec::with_capacity(GITHUB_PROXIES.len() + 1);
    for prefix in GITHUB_PROXIES {
        let candidate = format!("{prefix}{original}");
        if !urls.contains(&candidate) {
            urls.push(candidate);
        }
    }
    if !urls.iter().any(|item| item == original) {
        urls.push(original.to_string());
    }
    urls
}

fn unique_urls(urls: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    urls.into_iter().filter(|url| seen.insert(url.clone())).collect()
}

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

/// 更新检查源：优先用 refs 里写死的 version.json 完整地址；
/// 老版本 refs 没有这个字段时，再退回 repo + version_path 拼多源。
fn update_sources(version_url: &str, path: &str, owner_repo: &str) -> Vec<String> {
    let url = version_url.trim();
    if !url.is_empty() {
        return vec![url.to_string()];
    }
    repo_sources(owner_repo, path)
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

/// 把代理值规范成 ureq 能用的 HTTP 代理。
/// 当前没开 socks-proxy feature，socks5:// 必须跳过，不能拼成 http://socks5://...。
fn normalize_proxy(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.to_ascii_lowercase().starts_with("socks") {
        return None;
    }
    if raw.starts_with("http://") || raw.starts_with("https://") {
        Some(raw.to_string())
    } else {
        Some(format!("http://{raw}"))
    }
}

/// 环境变量代理。ureq 编译时没开 proxy-from-env，必须自己读，
/// 否则只在终端/启动器里设了 HTTPS_PROXY 的用户会一直走直连超时。
fn env_proxy() -> Option<String> {
    for key in ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"] {
        if let Ok(raw) = std::env::var(key) {
            if let Some(proxy) = normalize_proxy(&raw) {
                return Some(proxy);
            }
        }
    }
    None
}

/// 从 WinINET 设置或环境变量里取 HTTP 代理。
/// 镜像是否走代理由 DownloadRoute 决定，这里只负责拿到地址。
fn system_proxy() -> Option<String> {
    let key = match windows_registry::CURRENT_USER
        .open(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Internet Settings")
    {
        Ok(key) => key,
        Err(_) => return env_proxy(),
    };
    let enabled = key.get_u32("ProxyEnable").unwrap_or(0);
    if enabled == 0 {
        return env_proxy();
    }
    let raw = key.get_string("ProxyServer").ok()?;
    let raw = raw.trim().to_string();
    if raw.is_empty() {
        return env_proxy();
    }
    // 可能是 "127.0.0.1:7890"，也可能是 "http=127.0.0.1:7890;https=127.0.0.1:7890"
    let host = if let Some(rest) = raw.split("https=").nth(1) {
        rest.split(';').next().unwrap_or(rest).to_string()
    } else if let Some(rest) = raw.split("http=").nth(1) {
        rest.split(';').next().unwrap_or(rest).to_string()
    } else {
        raw
    };
    normalize_proxy(&host).or_else(env_proxy)
}

/// XML / JSON 等元数据请求：失败要快，别让用户等。
const METADATA_TIMEOUT: Duration = Duration::from_secs(15);
/// 小文件一次性下载的总超时；大文件不再用它，改用读空闲超时 + Range 续传。
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(180);
/// 单个下载源连续多少秒没有新数据就判定卡死，立刻续传或换源。
const DOWNLOAD_STALL_TIMEOUT: Duration = Duration::from_secs(12);
/// 单个下载源（含续传）最多占用的时间，避免候选多时整体等太久。
const DOWNLOAD_CANDIDATE_BUDGET: Duration = Duration::from_secs(75);
/// 同一个源拿到部分数据后最多续传几次。
const MAX_RESUME_ATTEMPTS: usize = 3;
pub(crate) const CANCELLED: &str = "下载已取消";

/// 单个下载任务的暂停/取消开关。UI 和后台线程各持一个克隆。
#[derive(Clone, Default)]
pub(crate) struct DownloadControl {
    inner: Arc<DownloadControlInner>,
}

#[derive(Default)]
struct DownloadControlInner {
    canceled: AtomicBool,
    paused: AtomicBool,
}

impl DownloadControl {
    pub(crate) fn cancel(&self) {
        self.inner.canceled.store(true, Ordering::Relaxed);
        // 取消时顺手解除暂停，避免后台线程卡在暂停等待里收不到取消事件。
        self.inner.paused.store(false, Ordering::Relaxed);
    }

    pub(crate) fn is_canceled(&self) -> bool {
        self.inner.canceled.load(Ordering::Relaxed)
    }

    pub(crate) fn set_paused(&self, paused: bool) {
        if !self.is_canceled() {
            self.inner.paused.store(paused, Ordering::Relaxed);
        }
    }

    pub(crate) fn is_paused(&self) -> bool {
        self.inner.paused.load(Ordering::Relaxed)
    }

    /// 暂停期间就地等待，不关闭连接；用户继续后从当前字节接着读。
    fn wait_while_paused(&self) -> Result<(), String> {
        while self.is_paused() {
            if self.is_canceled() {
                return Err(CANCELLED.to_string());
            }
            thread::sleep(Duration::from_millis(50));
        }
        if self.is_canceled() {
            Err(CANCELLED.to_string())
        } else {
            Ok(())
        }
    }
}

pub(crate) fn is_cancelled(error: &str) -> bool {
    error == CANCELLED || error.contains(CANCELLED)
}

fn with_native_tls(mut builder: ureq::AgentBuilder) -> ureq::AgentBuilder {
    // ureq 2 的 `native-tls` feature 只是允许你自带连接器，不会默认启用；
    // 不显式设置的话所有 https 都会报 "no TLS backend is configured"。
    // Windows 下 native-tls 用系统的 Schannel，顺带用上了系统证书库。
    if let Ok(connector) = native_tls::TlsConnector::builder().build() {
        builder = builder.tls_connector(std::sync::Arc::new(connector));
    }
    builder
}

fn agent_builder(timeout: Duration) -> ureq::AgentBuilder {
    with_native_tls(
        ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(6))
            .timeout(timeout),
    )
}

/// 大文件下载专用：只设读空闲超时，不设 `.timeout()`。
/// ureq 2 文档明确 `.timeout()` 优先级高于 `.timeout_read()`，
/// 一旦设了总超时，针对半死连接的空闲检测就会被覆盖掉。
fn download_agent_builder() -> ureq::AgentBuilder {
    with_native_tls(
        ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(6))
            .timeout_read(DOWNLOAD_STALL_TIMEOUT),
    )
}

/// 一次大文件下载尝试使用的出口。镜像两种都试，不再硬编码成只能直连。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DownloadRoute {
    Direct,
    SystemProxy,
}

impl DownloadRoute {
    fn label(self) -> &'static str {
        match self {
            DownloadRoute::Direct => "直连",
            DownloadRoute::SystemProxy => "系统代理",
        }
    }
}

/// 元数据请求仍按域名判断是否绕代理；大文件请直接用 agent_with_route。
fn agent_with(builder: ureq::AgentBuilder, url: &str) -> ureq::Agent {
    let route = if bypass_system_proxy(url) {
        DownloadRoute::Direct
    } else {
        DownloadRoute::SystemProxy
    };
    agent_with_route(builder, route)
}

fn agent_with_route(builder: ureq::AgentBuilder, route: DownloadRoute) -> ureq::Agent {
    if route == DownloadRoute::Direct {
        return builder.build();
    }
    let mut builder = builder;
    if let Some(proxy) = system_proxy() {
        if let Ok(proxy) = ureq::Proxy::new(&proxy) {
            builder = builder.proxy(proxy);
        }
    }
    builder.build()
}

fn agent_with_proxy(timeout: Duration) -> ureq::Agent {
    // 这里只给非国内加速域名用，实际代理由 agent_with 按 URL 决定。
    agent_with(agent_builder(timeout), "https://github.com/")
}

/// 判断下载时是否应该直连优先。
/// 国内镜像与实测直连稳定的 Thunderstore 域名都先直连；另一条路仍然保留兜底。
fn bypass_system_proxy(url: &str) -> bool {
    const DIRECT_HOSTS: &[&str] = &[
        "v4.gh-proxy.org",
        "gh-proxy.org",
        "v6.gh-proxy.org",
        "cdn.gh-proxy.org",
        "ghfast.top",
        "gh-proxy.com",
        "ghproxy.net",
        "mirror.ghproxy.com",
        "raw.gitmirror.com",
        "fastly.jsdelivr.net",
        "gcore.jsdelivr.net",
        "cdn.jsdelivr.net",
        "thunderstore.io",
        "ccdn.thunderstore.io",
    ];
    let host = host_of(url).to_ascii_lowercase();
    DIRECT_HOSTS.contains(&host.as_str())
}

/// 带系统代理的 agent，只留给最后的 GitHub 原链兜底使用。
pub(crate) fn agent() -> ureq::Agent {
    agent_with_proxy(METADATA_TIMEOUT)
}

fn agent_direct() -> ureq::Agent {
    agent_builder(METADATA_TIMEOUT).build()
}

pub(crate) fn agent_for(url: &str) -> ureq::Agent {
    if bypass_system_proxy(url) {
        agent_direct()
    } else {
        agent()
    }
}

fn download_agent_for_timeout(url: &str, timeout: Duration) -> ureq::Agent {
    if bypass_system_proxy(url) {
        agent_builder(timeout).build()
    } else {
        agent_with_proxy(timeout)
    }
}

pub(crate) fn fetch(url: &str) -> Result<String, String> {
    let bytes = fetch_bytes(url)?;
    Ok(String::from_utf8_lossy(&bytes).to_string())
}

/// 只访问一个地址，不展开代理候选。供已经展开过候选的并行拉取使用。
fn fetch_once(url: &str) -> Result<String, String> {
    let bytes = fetch_once_bytes_with_progress(url, &mut |_, _| {})?;
    Ok(String::from_utf8_lossy(&bytes).to_string())
}

/// 下载原始字节：文档图片是二进制，不能走 `String::from_utf8_lossy`。
pub(crate) fn fetch_bytes(url: &str) -> Result<Vec<u8>, String> {
    fetch_bytes_with_progress(url, &mut |_, _| {})
}

/// 小文件（如 Mod 封面）用较短超时，避免一张坏图拖住整批预取。
pub(crate) fn fetch_bytes_timeout(url: &str, timeout: Duration) -> Result<Vec<u8>, String> {
    let mut errors = Vec::new();
    for candidate in proxy_candidates(url) {
        match fetch_once_bytes_with_timeout(&candidate, timeout, &mut |_, _| {}) {
            Ok(bytes) => return Ok(bytes),
            Err(e) => errors.push(format!("{}: {e}", host_of(&candidate))),
        }
    }
    Err(format!("所有下载源都失败（{}）", errors.join("；")))
}

/// 单次下载拿到的片段。`replace=true` 表示服务端忽略了 Range，从头重发了整包。
#[derive(Debug)]
struct FetchPiece {
    bytes: Vec<u8>,
    total: u64,
    replace: bool,
}

/// 下载失败时也可能已经拿到一部分数据，交给上层决定是否从断点续传。
#[derive(Debug)]
struct FetchFailure {
    partial: Vec<u8>,
    error: String,
    replace: bool,
}

/// 同一个 URL 的一次尝试，带明确的出口类型。
#[derive(Clone, Debug, PartialEq, Eq)]
struct FetchTarget {
    url: String,
    route: DownloadRoute,
}

/// 把每个候选 URL 展开成「直连 + 系统代理」两条路。
/// 镜像优先直连（避免把国内域名送去境外节点），GitHub 原链优先代理。
fn download_targets(url: &str, proxy_available: bool) -> Vec<FetchTarget> {
    let mut targets = Vec::new();
    for candidate in proxy_candidates(url) {
        let mirror = bypass_system_proxy(&candidate);
        let routes: &[DownloadRoute] = if mirror {
            &[DownloadRoute::Direct, DownloadRoute::SystemProxy]
        } else {
            &[DownloadRoute::SystemProxy, DownloadRoute::Direct]
        };
        for &route in routes {
            if route == DownloadRoute::SystemProxy && !proxy_available {
                continue;
            }
            targets.push(FetchTarget { url: candidate.clone(), route });
        }
    }
    targets
}

/// 把网络请求抽象出来，便于用脚本模拟「下到一半卡住」的回归测试。
trait ChunkFetcher {
    fn fetch(
        &mut self,
        url: &str,
        start: u64,
        route: DownloadRoute,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<FetchPiece, FetchFailure>;
}

fn content_range_start(header: Option<&str>) -> Option<u64> {
    let range = header?.split_whitespace().nth(1)?;
    range.split('-').next()?.parse::<u64>().ok()
}

fn content_range_total(header: Option<&str>) -> Option<u64> {
    header?.rsplit('/').next()?.parse::<u64>().ok()
}

struct UreqChunkFetcher {
    control: DownloadControl,
}

impl ChunkFetcher for UreqChunkFetcher {
    fn fetch(
        &mut self,
        url: &str,
        start: u64,
        route: DownloadRoute,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<FetchPiece, FetchFailure> {
        let cancelled = |error: String| FetchFailure {
            partial: Vec::new(),
            error,
            replace: false,
        };
        self.control.wait_while_paused().map_err(cancelled)?;
        let mut request = agent_with_route(download_agent_builder(), route)
            .get(url)
            .set("User-Agent", "KnightModder/0.1 (Rust)");
        if start > 0 {
            let range = format!("bytes={start}-");
            request = request.set("Range", &range);
        }
        let response = request.call().map_err(|e| FetchFailure {
            partial: Vec::new(),
            error: e.to_string(),
            replace: false,
        })?;
        let status = response.status();
        let resumed = status == 206;
        let range = response.header("Content-Range");

        // 代理偶尔会返回 200 的错误说明页；把它当成功会污染 sha 校验和安装包缓存。
        let content_type = response.header("Content-Type").unwrap_or("").to_ascii_lowercase();
        if is_github_url(url) && content_type.contains("text/html") {
            return Err(FetchFailure {
                partial: Vec::new(),
                error: "代理返回了网页而不是文件内容".to_string(),
                replace: false,
            });
        }

        if resumed && content_range_start(range) != Some(start) {
            return Err(FetchFailure {
                partial: Vec::new(),
                error: format!("Range 响应起点不符（期望 {start}）"),
                replace: true,
            });
        }
        let replace = start > 0 && !resumed;
        let base = if replace { 0 } else { start };
        let total = if resumed {
            content_range_total(range).unwrap_or(0)
        } else {
            response
                .header("Content-Length")
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0)
        };

        let mut reader = response.into_reader();
        let mut bytes = Vec::new();
        let mut buf = vec![0u8; 64 * 1024];
        progress(base, total);
        loop {
            if let Err(e) = self.control.wait_while_paused() {
                return Err(FetchFailure { partial: bytes, error: e, replace });
            }
            let read = match reader.read(&mut buf) {
                Ok(read) => read,
                Err(e) => {
                    return Err(FetchFailure {
                        partial: bytes,
                        error: e.to_string(),
                        replace,
                    })
                }
            };
            if read == 0 {
                break;
            }
            bytes.extend_from_slice(&buf[..read]);
            progress(base + bytes.len() as u64, total);
        }
        Ok(FetchPiece { bytes, total, replace })
    }
}

/// 列表体积探测：HEAD 或 1 字节 Range 就够，不要把 Mod 包下载下来。
/// ModLinks 上游没有 size 字段，但 GitHub/CDN 的 Content-Length 是准的。
const SIZE_PROBE_TIMEOUT: Duration = Duration::from_secs(8);
const SIZE_PROBE_TARGET_LIMIT: usize = 6;
const MAX_REASONABLE_SIZE: u64 = 4 * 1024 * 1024 * 1024;

fn valid_remote_size(size: u64) -> Option<u64> {
    (size > 0 && size <= MAX_REASONABLE_SIZE).then_some(size)
}

fn content_length_of(response: &ureq::Response) -> Option<u64> {
    response
        .header("Content-Length")
        .and_then(|value| value.parse::<u64>().ok())
        .and_then(valid_remote_size)
}

fn is_html_response(response: &ureq::Response) -> bool {
    response
        .header("Content-Type")
        .unwrap_or("")
        .to_ascii_lowercase()
        .contains("text/html")
}

/// 取远端文件体积；HEAD 被拒时退回 `Range: bytes=0-0` 读 Content-Range。
/// 只试前几条最可能成功的线路，避免 700 个 Mod 全部把八条代理轮流撞一遍。
pub(crate) fn fetch_remote_size(url: &str) -> Option<u64> {
    let url = url.trim();
    if url.is_empty() {
        return None;
    }
    let targets = download_targets(url, system_proxy().is_some());
    for target in targets.into_iter().take(SIZE_PROBE_TARGET_LIMIT) {
        let builder = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(6))
            .timeout_read(SIZE_PROBE_TIMEOUT);
        let agent = agent_with_route(with_native_tls(builder), target.route);

        if let Ok(response) = agent
            .head(&target.url)
            .set("User-Agent", "KnightModder/0.1 (Rust)")
            .call()
        {
            if !is_html_response(&response) {
                if let Some(size) = content_length_of(&response) {
                    return Some(size);
                }
            }
        }

        if let Ok(response) = agent
            .get(&target.url)
            .set("User-Agent", "KnightModder/0.1 (Rust)")
            .set("Range", "bytes=0-0")
            .call()
        {
            if is_html_response(&response) {
                continue;
            }
            if let Some(size) = content_range_total(response.header("Content-Range"))
                .and_then(valid_remote_size)
            {
                return Some(size);
            }
            if let Some(size) = content_length_of(&response) {
                return Some(size);
            }
        }
    }
    None
}

/// 大文件下载：每个「URL × 出口」先整包试一次，拿到部分数据后改用 Range 续传；
/// 卡死、内容不完整或续传次数用尽才切下一条路。API 包和 Thunderstore 包都走这里。
fn download_with_fetcher(
    targets: &[FetchTarget],
    fetcher: &mut dyn ChunkFetcher,
    progress: &mut dyn FnMut(u64, u64),
    control: &DownloadControl,
) -> Result<Vec<u8>, String> {
    let mut errors = Vec::new();
    for target in targets {
        if control.is_canceled() {
            return Err(CANCELLED.to_string());
        }
        // 换源/换出口时把进度清零，避免界面停在上一路卡住时的百分比。
        progress(0, 0);
        let started = Instant::now();
        let mut bytes = Vec::new();
        let mut attempts = 0usize;
        let label = format!("{}({})", host_of(&target.url), target.route.label());
        loop {
            if control.is_canceled() {
                return Err(CANCELLED.to_string());
            }
            if started.elapsed() >= DOWNLOAD_CANDIDATE_BUDGET {
                errors.push(format!(
                    "{label}: 下载超过 {} 秒，已切换下一条线路",
                    DOWNLOAD_CANDIDATE_BUDGET.as_secs()
                ));
                break;
            }
            let start = bytes.len() as u64;
            match fetcher.fetch(&target.url, start, target.route, progress) {
                Ok(piece) => {
                    if piece.replace {
                        bytes = piece.bytes;
                    } else {
                        bytes.extend_from_slice(&piece.bytes);
                    }
                    // 有些源不给 Content-Length；正常读到 EOF 就当完成，交给调用方校验哈希。
                    if piece.total == 0 || bytes.len() as u64 >= piece.total {
                        return Ok(bytes);
                    }
                    attempts += 1;
                    if attempts >= MAX_RESUME_ATTEMPTS {
                        errors.push(format!(
                            "{label}: 内容不完整（{}/{} 字节）",
                            bytes.len(),
                            piece.total
                        ));
                        break;
                    }
                }
                Err(failure) => {
                    if is_cancelled(&failure.error) {
                        return Err(failure.error);
                    }
                    if failure.replace {
                        bytes.clear();
                    } else {
                        bytes.extend(failure.partial);
                    }
                    attempts += 1;
                    // 一个字节都没拿到就别在同一条线路上反复撞连接失败了。
                    if bytes.is_empty() || attempts >= MAX_RESUME_ATTEMPTS {
                        errors.push(format!("{label}: {}", failure.error));
                        break;
                    }
                }
            }
        }
    }
    Err(format!("所有下载线路都失败（{}）", errors.join("；")))
}

/// 带进度回调的字节下载：每个候选都尝试直连和系统代理两种出口。
/// 有的用户直连 gh-proxy 快，有的用户只有走代理才快，这里不再替他们二选一。
pub(crate) fn fetch_bytes_with_progress(
    url: &str,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<Vec<u8>, String> {
    fetch_bytes_with_progress_control(url, progress, &DownloadControl::default())
}

/// 可暂停/取消的大文件下载。控制开关由 UI 持有，后台读循环会协作检查。
pub(crate) fn fetch_bytes_with_progress_control(
    url: &str,
    progress: &mut dyn FnMut(u64, u64),
    control: &DownloadControl,
) -> Result<Vec<u8>, String> {
    let targets = download_targets(url, system_proxy().is_some());
    download_with_fetcher(
        &targets,
        &mut UreqChunkFetcher { control: control.clone() },
        progress,
        control,
    )
}

/// 单次请求。`total` 来自 Content-Length，读不到时用 0 表示未知。
fn fetch_once_bytes_with_progress(
    url: &str,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<Vec<u8>, String> {
    fetch_once_bytes_with_timeout(url, DOWNLOAD_TIMEOUT, progress)
}

fn fetch_once_bytes_with_timeout(
    url: &str,
    timeout: Duration,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<Vec<u8>, String> {
    let response = download_agent_for_timeout(url, timeout)
        .get(url)
        .set("User-Agent", "KnightModder/0.1 (Rust)")
        .call()
        .map_err(|e| e.to_string())?;
    // 代理偶尔会返回 200 的错误说明页；把它当成功会污染 sha 校验和安装包缓存。
    let content_type = response.header("Content-Type").unwrap_or("").to_ascii_lowercase();
    if is_github_url(url) && content_type.contains("text/html") {
        return Err("代理返回了网页而不是文件内容".to_string());
    }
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
/// GitHub 源同样先走代理候选，避免国内网络直接卡在 raw.githubusercontent。
fn fetch_bytes_conditional(url: &str, etag: Option<&str>) -> Result<ConditionalFetch, String> {
    let mut errors = Vec::new();
    for candidate in proxy_candidates(url) {
        match fetch_bytes_conditional_once(&candidate, etag) {
            Ok(result) => return Ok(result),
            Err(e) => errors.push(format!("{}: {e}", host_of(&candidate))),
        }
    }
    Err(format!("所有源都失败了（{}）", errors.join("；")))
}

fn fetch_bytes_conditional_once(url: &str, etag: Option<&str>) -> Result<ConditionalFetch, String> {
    let mut request = agent_for(url)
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
            let content_type = response.header("Content-Type").unwrap_or("").to_ascii_lowercase();
            if is_github_url(url) && content_type.contains("text/html") {
                return Err("代理返回了网页而不是文件内容".to_string());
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
    crate::backend::config::hollow_cache_dir().join("ModLinksCN.etag.json")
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

/// 按给定源顺序拉取仓库文件（GitHub 源先展开成代理候选，逐个去重）。
fn fetch_repo_from(urls: Vec<String>) -> Result<(String, String), String> {
    let expanded = unique_urls(urls.iter().flat_map(|url| proxy_candidates(url)).collect());
    let mut errors = Vec::new();
    for url in expanded {
        let host = host_of(&url);
        match fetch_once(&url) {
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

/// 拉取在线 Mod 目录：所有候选（含 GitHub 代理）并行竞速，先成功先返回。
pub fn fetch_urls(urls: &[String], timeout: Duration) -> Result<(String, String), String> {
    let expanded = unique_urls(urls.iter().flat_map(|url| proxy_candidates(url)).collect());
    let (tx, rx) = mpsc::channel();
    let started = Instant::now();
    for url in expanded.iter().cloned() {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let host = host_of(&url);
            let result = match fetch_once(&url) {
                Ok(text) if !text.trim().is_empty() => Ok((text, url)),
                Ok(_) => Err(format!("{host}: 内容为空")),
                Err(e) => Err(format!("{host}: {e}")),
            };
            let _ = tx.send(result);
        });
    }
    drop(tx);

    let mut errors = Vec::new();
    for _ in 0..expanded.len() {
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
    let lower = url.to_ascii_lowercase();
    // README 的基准地址是 raw.githubusercontent.com，旧实现只找 "github.com"，
    // 点详情页里的相对链接时必然报“仓库地址不是可识别的 GitHub 地址”。
    // api.github.com 要排在通用 github.com 前面，否则会把 repos 误当成 owner。
    let markers = [
        "api.github.com/repos/",
        "git@github.com:",
        "github.com/",
        "raw.githubusercontent.com/",
        "raw.gitmirror.com/",
        "jsdelivr.net/gh/",
        "/gh/",
    ];
    for marker in markers {
        let Some(pos) = lower.find(marker) else { continue };
        let tail = &url[pos + marker.len()..];
        let mut parts = tail
            .trim_start_matches([':', '/'])
            .split(['/', '\\'])
            .filter(|part| !part.is_empty());
        let owner = parts.next()?.trim();
        let repo = parts
            .next()?
            .split(['?', '#', '@'])
            .next()
            .unwrap_or_default()
            .trim_end_matches(".git")
            .trim();
        if !owner.is_empty() && !repo.is_empty() {
            return Some(format!("{owner}/{repo}"));
        }
    }
    None
}

/// 从仓库地址或 raw 基准地址得到 GitHub 网页地址，供页内锚点在浏览器里定位标题。
pub(crate) fn github_web_url(url: &str) -> Option<String> {
    github_owner_repo(url).map(|owner_repo| format!("https://github.com/{owner_repo}"))
}

/// 把竞速命中的文档源地址还原成 raw.githubusercontent 基准地址。
/// README 里的相对图片必须挂在稳定的 canonical 地址上，再交给代理候选列表，
/// 否则「README 从 ghproxy 命中、图片却只走同一个 ghproxy」会因节点差异漏图。
pub(crate) fn github_raw_base(source_url: &str) -> Option<String> {
    let lower = source_url.to_ascii_lowercase();
    for marker in ["raw.githubusercontent.com/", "raw.gitmirror.com/"] {
        let Some(pos) = lower.find(marker) else { continue };
        let tail = &source_url[pos + marker.len()..];
        let parts: Vec<&str> = tail.split('/').filter(|part| !part.is_empty()).collect();
        if parts.len() < 3 {
            continue;
        }
        let branch = if parts.get(2).is_some_and(|part| part.eq_ignore_ascii_case("refs"))
            && parts.get(3).is_some_and(|part| part.eq_ignore_ascii_case("heads"))
            && parts.len() >= 5
        {
            parts[4]
        } else {
            parts[2]
        };
        return Some(format!(
            "https://raw.githubusercontent.com/{}/{}/{}/",
            parts[0], parts[1], branch
        ));
    }
    if let Some(pos) = lower.find("/gh/") {
        let tail = &source_url[pos + 4..];
        let mut parts = tail.split('/').filter(|part| !part.is_empty());
        let owner = parts.next().unwrap_or_default();
        let repo_branch = parts.next().unwrap_or_default();
        if let Some((repo, branch)) = repo_branch.split_once('@') {
            if !owner.is_empty() && !repo.is_empty() && !branch.is_empty() {
                return Some(format!(
                    "https://raw.githubusercontent.com/{owner}/{repo}/{branch}/"
                ));
            }
        }
    }
    None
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
    fetch_modlinks_inner(false)
}

/// 用户显式点「刷新数据」：忽略旧 ETag，避免代理 304 把缓存锁在旧版本。
pub fn fetch_modlinks_forced() -> Result<ModlinksFetch, String> {
    fetch_modlinks_inner(true)
}

fn fetch_modlinks_inner(force: bool) -> Result<ModlinksFetch, String> {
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
        let etag = if force {
            None
        } else {
            etags.get(&url).map(String::as_str)
        };
        match fetch_bytes_conditional(&url, etag) {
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
    crate::backend::config::hollow_cache_dir().join("ModLinksCN.cache.xml")
}

fn translations_cache_path() -> PathBuf {
    crate::backend::config::hollow_cache_dir().join("translations.cache.json")
}

pub fn load_cached_modlinks() -> Option<Vec<OnlineMod>> {
    let xml = std::fs::read_to_string(modlinks_cache_path()).ok()?;
    let translations = std::fs::read_to_string(translations_cache_path()).ok();
    parse_modlinks_with_translations(&xml, translations.as_deref()).ok()
}

pub fn save_cached_modlinks(xml: &str, translations: Option<&str>) {
    let parent = crate::backend::config::hollow_cache_dir();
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

fn mod_size_cache_path() -> PathBuf {
    crate::backend::config::hollow_cache_dir().join("ModLinksCN.sizes.json")
}

/// 体积探测结果缓存：下次启动列表一开始就带大小，不必再等网络。
pub fn load_cached_mod_sizes() -> HashMap<String, u64> {
    let Ok(text) = std::fs::read_to_string(mod_size_cache_path()) else {
        return HashMap::new();
    };
    let Ok(raw) = serde_json::from_str::<HashMap<String, u64>>(&text) else {
        return HashMap::new();
    };
    raw.into_iter()
        .filter_map(|(name, size)| valid_remote_size(size).map(|size| (name, size)))
        .collect()
}

pub fn save_cached_mod_sizes(sizes: &HashMap<String, u64>) {
    let parent = crate::backend::config::hollow_cache_dir();
    let _ = std::fs::create_dir_all(&parent);
    let clean: HashMap<&str, u64> = sizes
        .iter()
        .filter_map(|(name, size)| {
            valid_remote_size(*size).map(|size| (name.as_str(), size))
        })
        .collect();
    if let Ok(text) = serde_json::to_string_pretty(&clean) {
        let _ = std::fs::write(mod_size_cache_path(), text);
    }
}

/// 在线目录本身没有日期字段：真实更新时间从 ModLinks.xml 的提交历史取，
/// 本地只兜底记录「首次出现 / 版本变化」时间，避免没抓到上游历史时完全没顺序。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModActivity {
    pub first_seen: u64,
    pub version_changed: u64,
    pub version: String,
    #[serde(default)]
    pub upstream_updated: u64,
}

impl ModActivity {
    pub fn latest(&self) -> u64 {
        if self.upstream_updated == 0 {
            self.first_seen.max(self.version_changed)
        } else {
            // 本地「首次看到」不是更新时间，不能盖过上游真实时间。
            self.upstream_updated.max(self.version_changed)
        }
    }
}

fn modlinks_activity_path() -> PathBuf {
    crate::backend::config::hollow_cache_dir().join("ModLinksCN.activity.json")
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 旧版本把「首次看到」误写成「版本变化」，导致所有 Mod 的 latest() 都变成同一时刻，
/// 「按最新更新」于是退化成按名字排。读盘时把这种同秒种子数据清掉。
fn sanitize_activity(entry: &mut ModActivity) {
    if entry.version_changed == entry.first_seen {
        entry.version_changed = 0;
    }
}

pub fn load_mod_activity() -> HashMap<String, ModActivity> {
    let Ok(text) = std::fs::read_to_string(modlinks_activity_path()) else {
        return HashMap::new();
    };
    let mut activity: HashMap<String, ModActivity> =
        serde_json::from_str(&text).unwrap_or_default();
    for entry in activity.values_mut() {
        sanitize_activity(entry);
    }
    activity
}

pub fn save_mod_activity(mods: &[OnlineMod]) {
    let mut activity = load_mod_activity();
    let now = now_secs();
    let mut present = HashSet::new();
    for m in mods {
        present.insert(m.name.clone());
        let entry = activity.entry(m.name.clone()).or_insert(ModActivity {
            first_seen: now,
            version_changed: 0,
            version: m.version.clone(),
            upstream_updated: 0,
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

/// 上游提交历史里，ModLinks.xml 每改一次就是一个 Mod 新增/更新的时间戳。
/// 拉最近 3000 条能覆盖约 610/710 个 Mod；其余老 Mod 退回本地首次出现时间。
const UPSTREAM_COMMIT_PAGES: usize = 30;
const UPSTREAM_REFRESH_INTERVAL: Duration = Duration::from_secs(6 * 3600);

#[derive(Deserialize)]
struct GhCommitListEntry {
    commit: GhCommitMeta,
}

#[derive(Deserialize)]
struct GhCommitMeta {
    author: GhCommitAuthor,
    message: String,
}

#[derive(Deserialize)]
struct GhCommitAuthor {
    date: String,
}

fn upstream_activity_path() -> PathBuf {
    crate::backend::config::hollow_cache_dir().join("ModLinksCN.upstream.json")
}

fn load_upstream_activity() -> HashMap<String, u64> {
    let Ok(text) = std::fs::read_to_string(upstream_activity_path()) else {
        return HashMap::new();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

fn days_from_civil(year: i64, month: u32, day: u32) -> Option<i64> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = month as i64 + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146097 + doe - 719468)
}

fn parse_iso8601_secs(text: &str) -> Option<u64> {
    let b = text.as_bytes();
    if b.len() < 20 {
        return None;
    }
    let number = |range: std::ops::Range<usize>| -> Option<u64> {
        std::str::from_utf8(&b[range]).ok()?.parse().ok()
    };
    let year = number(0..4)? as i64;
    let month = number(5..7)? as u32;
    let day = number(8..10)? as u32;
    let hour = number(11..13)?;
    let minute = number(14..16)?;
    let second = number(17..19)?;
    let days = days_from_civil(year, month, day)?;
    Some((days as u64) * 86400 + hour * 3600 + minute * 60 + second)
}

fn normalize_mod_name(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// 提交信息多是「Add X / Update X to v…」，去掉符号后直接用内部 Mod 名匹配。
/// 命中多个一样长的名字时宁可不认，避免把「Update ModLinks.xml」误判成某个 Mod。
fn mod_name_from_commit_message(message: &str, mods: &[OnlineMod]) -> Option<String> {
    let first_line = message.lines().next().unwrap_or("");
    let normalized = normalize_mod_name(first_line);
    let mut best: Option<(usize, String)> = None;
    let mut ambiguous = false;
    for m in mods {
        let key = normalize_mod_name(&m.name);
        if key.len() < 3 || !normalized.contains(&key) {
            continue;
        }
        match best.as_ref() {
            None => {
                best = Some((key.len(), m.name.clone()));
                ambiguous = false;
            }
            Some((len, _)) if key.len() > *len => {
                best = Some((key.len(), m.name.clone()));
                ambiguous = false;
            }
            Some((len, _)) if key.len() == *len => ambiguous = true,
            _ => {}
        }
    }
    if ambiguous {
        None
    } else {
        best.map(|(_, name)| name)
    }
}

fn merge_upstream_activity(mods: &[OnlineMod], upstream: &HashMap<String, u64>) {
    if upstream.is_empty() {
        return;
    }
    // 先把所有 Mod 补进活动表，再写上游时间。
    save_mod_activity(mods);
    let mut activity = load_mod_activity();
    for m in mods {
        if let (Some(entry), Some(&updated)) = (activity.get_mut(&m.name), upstream.get(&m.name)) {
            entry.upstream_updated = updated;
        }
    }
    let path = modlinks_activity_path();
    if let (Some(parent), Ok(raw)) = (path.parent(), serde_json::to_string_pretty(&activity)) {
        let _ = std::fs::create_dir_all(parent);
        let _ = std::fs::write(path, raw);
    }
}

/// GitHub API 不走那套 GitHub 下载加速候选：那些节点不代理 API，挨个撞会拖垮启动。
/// 这里只试直连 + 系统代理两条路，超时也压短。
fn fetch_api_text(url: &str) -> Result<String, String> {
    let timeout = Duration::from_secs(8);
    let mut errors = Vec::new();
    for agent in [
        agent_builder(timeout).build(),
        agent_with(agent_builder(timeout), "https://github.com/"),
    ] {
        match agent
            .get(url)
            .set("User-Agent", "KnightModder/0.1 (Rust)")
            .set("Accept", "application/vnd.github+json")
            .call()
        {
            Ok(response) => return response.into_string().map_err(|e| e.to_string()),
            Err(e) => errors.push(e.to_string()),
        }
    }
    Err(format!("GitHub API 请求失败（{}）", errors.join("；")))
}

/// 从 GitHub 提交历史刷新「最近更新」时间；失败时保留旧缓存，不影响目录显示。
pub fn refresh_upstream_activity(mods: &[OnlineMod]) {
    if mods.is_empty() {
        return;
    }
    let path = upstream_activity_path();
    if let Ok(meta) = std::fs::metadata(&path) {
        if let Ok(modified) = meta.modified() {
            if let Ok(age) = SystemTime::now().duration_since(modified) {
                if age < UPSTREAM_REFRESH_INTERVAL {
                    merge_upstream_activity(mods, &load_upstream_activity());
                    return;
                }
            }
        }
    }

    let mut upstream = HashMap::new();
    for page in 1..=UPSTREAM_COMMIT_PAGES {
        let url = format!(
            "https://api.github.com/repos/hk-modding/modlinks/commits?path=ModLinks.xml&per_page=100&page={page}"
        );
        let Ok(text) = fetch_api_text(&url) else { break };
        let Ok(entries) = serde_json::from_str::<Vec<GhCommitListEntry>>(&text) else {
            break;
        };
        if entries.is_empty() {
            break;
        }
        for entry in entries {
            let Some(updated) = parse_iso8601_secs(&entry.commit.author.date) else {
                continue;
            };
            if let Some(name) = mod_name_from_commit_message(&entry.commit.message, mods) {
                // 提交列表是新的在前，第一次命中就是该 Mod 最近一次变化。
                upstream.entry(name).or_insert(updated);
            }
        }
    }

    if upstream.is_empty() {
        return;
    }
    if let (Some(parent), Ok(raw)) = (path.parent(), serde_json::to_string_pretty(&upstream)) {
        let _ = std::fs::create_dir_all(parent);
        let _ = std::fs::write(path, raw);
    }
    merge_upstream_activity(mods, &upstream);
}

pub struct UpdateInfo {
    pub version: String,
    pub changelog: String,
    /// 直链下载；为空时界面退回 release_page。
    pub link: String,
    pub release_page: String,
}

/// 检查更新：读 refs 指定的新项目 version.json；整条链路走国内代理。
pub fn check_update() -> Result<UpdateInfo, String> {
    let refs = refs::load();
    let (owner, repo) = refs.update_owner_repo();
    let owner_repo = format!("{owner}/{repo}");
    let (text, _) = fetch_repo_from(update_sources(
        &refs.update.version_url,
        &refs.update.version_path,
        &owner_repo,
    ))?;
    parse_version_json(&text)
}

fn parse_version_json(text: &str) -> Result<UpdateInfo, String> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("version.json 解析失败：{e}"))?;
    let version = value
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    if version.is_empty() {
        return Err("version.json 里没有 version 字段".to_string());
    }
    let link = value
        .get("download_url")
        .and_then(|v| v.as_str())
        .filter(|v| !v.trim().is_empty())
        .or_else(|| value.get("quark_link").and_then(|v| v.as_str()))
        .unwrap_or_default()
        .to_string();
    Ok(UpdateInfo {
        version,
        changelog: value
            .get("changelog")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        link,
        release_page: value
            .get("release_page")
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

/// ModLinks.xml 里 `<Tag>` 英文值 → 界面中文标签的映射表（用户维护，28 条）。
/// 标签来源已从 translate.json 的 TagCN 改为 XML 的 Tag，中文统一在软件内映射。
const HK_TAG_CN: &[(&str, &str)] = &[
    ("Gameplay", "玩法"),
    ("Utility", "工具"),
    ("Bugfix", "修复"),
    ("Quality of Life", "便利"),
    ("Enemy", "敌人"),
    ("Boss", "BOSS"),
    ("Skin", "皮肤"),
    ("Sound", "音效"),
    ("Accessibility", "辅助"),
    ("API", "接口"),
    ("Randomizer", "随机"),
    ("Speedrun", "速通"),
    ("Charm", "护符"),
    ("Joke", "整活"),
    ("Cosmetic", "装饰"),
    ("Library", "前置"),
    ("Expansion", "扩展"),
    ("Map", "地图"),
    ("Item", "物品"),
    ("Boss Rush", "BOSS RUSH"),
    ("Music", "音乐"),
    ("Performance", "性能"),
    ("Multiplayer", "联机"),
    ("Tool", "工具"),
    ("Challenge", "挑战"),
    ("Misc", "杂项"),
    ("Optimization", "优化"),
    ("LLM-Assisted", "AI辅助"),
];

/// 英文标签转中文：先精确匹配，再忽略大小写兜底；未知标签保留原文，不丢信息。
pub fn hk_tag_cn(tag: &str) -> String {
    let t = tag.trim();
    if t.is_empty() {
        return String::new();
    }
    if let Some((_, cn)) = HK_TAG_CN.iter().find(|(en, _)| *en == t) {
        return (*cn).to_string();
    }
    if let Some((_, cn)) = HK_TAG_CN.iter().find(|(en, _)| en.eq_ignore_ascii_case(t)) {
        return (*cn).to_string();
    }
    t.to_string()
}

#[derive(Default)]
struct Translation {
    name_cn: String,
    desc_cn: String,
    /// 旧版 translate.json 的 TagCN；新版已不再依赖，保留字段仅为兼容旧缓存解析。
    #[allow(dead_code)]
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
        // 标签一律来自 ModLinks.xml 的 <Tag>（translate.json 已不再提供 TagCN），
        // 在软件内按 HK_TAG_CN 映射成中文；未知标签保留英文原文。
        let tags = nested_texts(&node, "Tags", "Tag")
            .iter()
            .map(|t| hk_tag_cn(t))
            .collect::<Vec<_>>()
            .join("; ");

        let (link, sha256) = download_link(&node);
        mods.push(OnlineMod {
            name,
            name_cn,
            version: child_text(&node, "Version"),
            desc_cn,
            desc_en: child_text(&node, "Description"),
            tags,
            link,
            repository: child_text(&node, "Repository"),
            dependencies: nested_texts(&node, "Dependencies", "Dependency"),
            integrations: nested_texts(&node, "Integrations", "Integration"),
            sha256,
            // 新版目录是单直链按平台分列，没有分享包挑文件的概念。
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

fn child_element<'a, 'b>(
    node: &roxmltree::Node<'a, 'b>,
    tag: &str,
) -> Option<roxmltree::Node<'a, 'b>> {
    node.children()
        .find(|c| c.is_element() && c.tag_name().name().eq_ignore_ascii_case(tag))
}

fn element_text(node: &roxmltree::Node<'_, '_>) -> String {
    node.text().unwrap_or("").trim().to_string()
}

fn sha256_attr(node: &roxmltree::Node<'_, '_>) -> String {
    node.attributes()
        .find(|a| a.name().eq_ignore_ascii_case("sha256"))
        .map(|a| a.value().trim().to_string())
        .unwrap_or_default()
}

fn preferred_platform_tags() -> &'static [&'static str] {
    if cfg!(target_os = "windows") {
        &["Windows", "Win"]
    } else if cfg!(target_os = "macos") {
        &["Mac", "MacOS", "OSX"]
    } else if cfg!(target_os = "linux") {
        &["Linux"]
    } else {
        &["Windows", "Win"]
    }
}

/// 兼容两种目录格式：
/// - 新格式 `<Links><Windows SHA256="...">链接</Windows>...</Links>`：按当前平台取；
/// - 旧格式 `<Link SHA256="...">链接</Link>`：原样读取。
/// 当前平台缺包时退到目录里第一个可用平台，避免整条 Mod 变成「没有下载链接」。
fn download_link(node: &roxmltree::Node<'_, '_>) -> (String, String) {
    if let Some(links) = child_element(node, "Links") {
        for tag in preferred_platform_tags() {
            if let Some(platform) = child_element(&links, tag) {
                let link = element_text(&platform);
                if !link.is_empty() {
                    return (link, sha256_attr(&platform));
                }
            }
        }
        for tag in ["Windows", "Win", "Mac", "MacOS", "OSX", "Linux"] {
            if let Some(platform) = child_element(&links, tag) {
                let link = element_text(&platform);
                if !link.is_empty() {
                    return (link, sha256_attr(&platform));
                }
            }
        }
        for platform in links.children().filter(|c| c.is_element()) {
            let link = element_text(&platform);
            if !link.is_empty() {
                return (link, sha256_attr(&platform));
            }
        }
    }

    let link = child_text(node, "Link");
    let sha256 = child_element(node, "Link")
        .map(|node| sha256_attr(&node))
        .unwrap_or_default();
    (link, sha256)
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
    use std::collections::VecDeque;

    #[test]
    fn github_owner_repo_accepts_raw_and_proxy_bases() {
        for url in [
            "https://github.com/TheMulhima/AdditionalChallenge",
            "https://github.com/TheMulhima/AdditionalChallenge#available-effects",
            "git@github.com:TheMulhima/AdditionalChallenge.git",
            "https://raw.githubusercontent.com/TheMulhima/AdditionalChallenge/master/",
            "https://raw.gitmirror.com/TheMulhima/AdditionalChallenge/main/",
            "https://ghproxy.net/https://raw.githubusercontent.com/TheMulhima/AdditionalChallenge/master/README.md",
            "https://fastly.jsdelivr.net/gh/TheMulhima/AdditionalChallenge@main/README.md",
            "https://api.github.com/repos/TheMulhima/AdditionalChallenge",
        ] {
            assert_eq!(
                github_owner_repo(url).as_deref(),
                Some("TheMulhima/AdditionalChallenge"),
                "{url}"
            );
        }
    }

    #[test]
    fn github_web_url_uses_canonical_repo_page() {
        assert_eq!(
            github_web_url("https://raw.githubusercontent.com/TheMulhima/AdditionalChallenge/master/").as_deref(),
            Some("https://github.com/TheMulhima/AdditionalChallenge")
        );
    }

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
    fn github_raw_base_normalizes_proxy_and_cdn_sources() {
        let expected = "https://raw.githubusercontent.com/AngelSassin/Abskoth/master/";
        for source in [
            "https://raw.githubusercontent.com/AngelSassin/Abskoth/master/readme.md",
            "https://ghproxy.net/https://raw.githubusercontent.com/AngelSassin/Abskoth/master/readme.md",
            "https://v4.gh-proxy.org/https://raw.githubusercontent.com/AngelSassin/Abskoth/master/readme.md",
            "https://raw.gitmirror.com/AngelSassin/Abskoth/master/readme.md",
            "https://fastly.jsdelivr.net/gh/AngelSassin/Abskoth@master/readme.md",
            "https://raw.githubusercontent.com/AngelSassin/Abskoth/refs/heads/master/readme.md",
        ] {
            assert_eq!(github_raw_base(source).as_deref(), Some(expected), "{source}");
        }
    }

    #[test]
    fn legacy_activity_seed_does_not_mask_upstream_update_time() {
        let mut legacy = ModActivity {
            first_seen: 1000,
            version_changed: 1000,
            version: "1".into(),
            upstream_updated: 100,
        };
        sanitize_activity(&mut legacy);
        assert_eq!(legacy.latest(), 100);

        let mut fresh = ModActivity {
            first_seen: 1000,
            version_changed: 0,
            version: "1".into(),
            upstream_updated: 0,
        };
        sanitize_activity(&mut fresh);
        assert_eq!(fresh.latest(), 1000);

        let src = include_str!("net.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        assert!(code.contains("pub fn fetch_modlinks_forced()"));
        assert!(code.contains("let etag = if force {"));
        assert!(code.contains("version_changed: 0,"));
    }

    #[test]
    fn parses_github_commit_timestamp() {
        assert_eq!(
            parse_iso8601_secs("2026-12-08T11:36:51Z"),
            Some(1796729811)
        );
        assert_eq!(parse_iso8601_secs("not-a-date"), None);
    }

    #[test]
    fn maps_commit_message_to_mod_internal_name() {
        let mods = vec![
            OnlineMod { name: "CinematicAspect".into(), ..Default::default() },
            OnlineMod { name: "Architect".into(), ..Default::default() },
            OnlineMod { name: "HKMP.Timer".into(), ..Default::default() },
        ];
        assert_eq!(
            mod_name_from_commit_message(
                "Add Cinematic Aspect (AI-assisted) (#2923)",
                &mods
            )
            .as_deref(),
            Some("CinematicAspect")
        );
        assert_eq!(
            mod_name_from_commit_message("Updated Architect to 3.42.0.1 (#2925)", &mods)
                .as_deref(),
            Some("Architect")
        );
        assert_eq!(
            mod_name_from_commit_message(
                "Update HKMP.Timer version to 1.2.0.1 (#2922)",
                &mods
            )
            .as_deref(),
            Some("HKMP.Timer")
        );
        assert_eq!(mod_name_from_commit_message("Update ModLinks.xml (#2920)", &mods), None);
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
        // 新版 translate.json 已不再带 TagCN，标签全部来自 ModLinks.xml 的 <Tag>。
        let translations = r#"{
            "CustomMenuBackground": {
                "NameCN": "自定义菜单背景",
                "DescriptionCN": "替换主菜单背景。"
            },
            "PlainMod": { "NameCN": "", "DescriptionCN": "" }
        }"#;
        let mods = parse_modlinks_with_translations(xml, Some(translations)).unwrap();
        assert_eq!(mods.len(), 2);
        let custom = mods.iter().find(|m| m.name == "CustomMenuBackground").unwrap();
        assert_eq!(custom.name_cn, "自定义菜单背景");
        assert_eq!(custom.desc_cn, "替换主菜单背景。");
        // Cosmetic→装饰、LLM-Assisted→AI辅助，均来自 XML <Tag> 的软件内映射。
        assert_eq!(custom.tags, "装饰; AI辅助");
        assert_eq!(custom.desc_en, "Replace the main menu background.");
        assert_eq!(custom.sha256, "abc123");
        assert_eq!(custom.dependencies, vec!["Satchel".to_string()]);
        assert_eq!(custom.integrations, vec!["ItemChanger".to_string()]);
        assert_eq!(custom.link, "https://github.com/example/repo/releases/download/v1/Mod.zip");
        assert_eq!(custom.repository, "https://github.com/example/repo");

        let plain = mods.iter().find(|m| m.name == "PlainMod").unwrap();
        assert_eq!(plain.name_cn, "");
        assert_eq!(plain.tags, "玩法");
        assert!(plain.sha256.is_empty());
    }

    #[test]
    fn tag_mapping_covers_table_and_keeps_unknown() {
        // 映射表里的 28 条都能命中，Boss 与 Boss Rush 不会互相误匹配。
        assert_eq!(super::hk_tag_cn("Gameplay"), "玩法");
        assert_eq!(super::hk_tag_cn("Boss"), "BOSS");
        assert_eq!(super::hk_tag_cn("Boss Rush"), "BOSS RUSH");
        assert_eq!(super::hk_tag_cn("Utility"), "工具");
        assert_eq!(super::hk_tag_cn("Tool"), "工具");
        assert_eq!(super::hk_tag_cn("LLM-Assisted"), "AI辅助");
        assert_eq!(super::hk_tag_cn("Quality of Life"), "便利");
        assert_eq!(super::hk_tag_cn("Misc"), "杂项");
        // 大小写兜底与未知标签保留原文。
        assert_eq!(super::hk_tag_cn("gameplay"), "玩法");
        assert_eq!(super::hk_tag_cn("BrandNewTag"), "BrandNewTag");
        assert_eq!(super::hk_tag_cn("  "), "");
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

    #[test]
    fn github_urls_expand_to_proxies_then_direct() {
        let original = "https://github.com/o/r/releases/download/v1/Mod.zip";
        let urls = proxy_candidates(original);
        assert_eq!(urls.len(), GITHUB_PROXIES.len() + 1);
        assert_eq!(
            urls[0],
            "https://v4.gh-proxy.org/https://github.com/o/r/releases/download/v1/Mod.zip"
        );
        assert!(urls.iter().any(|url| url
            == "https://gh-proxy.org/https://github.com/o/r/releases/download/v1/Mod.zip"));
        assert!(urls.iter().any(|url| url
            == "https://gh-proxy.com/https://github.com/o/r/releases/download/v1/Mod.zip"));
        assert_eq!(urls.last().unwrap(), original);
    }

    #[test]
    fn api_and_raw_urls_are_proxied_without_double_proxying() {
        for original in [
            "https://api.github.com/repos/hk-modding/api/releases/latest",
            "https://raw.githubusercontent.com/hk-modding/modlinks/main/ModLinks.xml",
        ] {
            let urls = proxy_candidates(original);
            assert_eq!(urls.len(), GITHUB_PROXIES.len() + 1);
            assert_eq!(proxy_candidates(&urls[0]), vec![urls[0].clone()]);
        }
    }

    #[test]
    fn non_github_urls_stay_unchanged() {
        let original = "https://example.com/files/Mod.zip";
        assert_eq!(proxy_candidates(original), vec![original.to_string()]);
    }

    #[test]
    fn parses_links_block_for_current_platform() {
        let xml = r#"<?xml version="1.0"?>
<ModLinks>
  <Manifest>
    <Name>Pale Court</Name>
    <Description>Challenge Hallownest's mightiest champions!</Description>
    <Version>1.1.1.7</Version>
    <Links>
      <Linux SHA256="32328DA0903CDE25173DC4C885B068A1EBC91329506D63BE863A24EB35E72945"><![CDATA[https://github.com/PaleCourt/PaleCourt/releases/download/1.1.1.7/PaleCourt-Lin.zip]]></Linux>
      <Mac SHA256="57B81A833E2EEA8C6D63AF50144A71D2F2A9FC97423F5CCDA4B513EC49F112E0"><![CDATA[https://github.com/PaleCourt/PaleCourt/releases/download/1.1.1.7/PaleCourt-Mac.zip]]></Mac>
      <Windows SHA256="1646CE8DB5B16A49A04B7DF13D3B15BBCFD8034809EB8974A2455D6BA1ED1855"><![CDATA[https://github.com/PaleCourt/PaleCourt/releases/download/1.1.1.7/PaleCourt-Win.zip]]></Windows>
    </Links>
  </Manifest>
</ModLinks>"#;
        let mods = parse_modlinks(xml).unwrap();
        let pale = mods.iter().find(|m| m.name == "Pale Court").unwrap();
        let (expected_link, expected_sha) = if cfg!(target_os = "windows") {
            (
                "https://github.com/PaleCourt/PaleCourt/releases/download/1.1.1.7/PaleCourt-Win.zip",
                "1646CE8DB5B16A49A04B7DF13D3B15BBCFD8034809EB8974A2455D6BA1ED1855",
            )
        } else if cfg!(target_os = "macos") {
            (
                "https://github.com/PaleCourt/PaleCourt/releases/download/1.1.1.7/PaleCourt-Mac.zip",
                "57B81A833E2EEA8C6D63AF50144A71D2F2A9FC97423F5CCDA4B513EC49F112E0",
            )
        } else {
            (
                "https://github.com/PaleCourt/PaleCourt/releases/download/1.1.1.7/PaleCourt-Lin.zip",
                "32328DA0903CDE25173DC4C885B068A1EBC91329506D63BE863A24EB35E72945",
            )
        };
        assert_eq!(pale.link, expected_link);
        assert_eq!(pale.sha256, expected_sha);
    }

    #[test]
    fn links_block_falls_back_when_platform_package_is_missing() {
        let xml = r#"<?xml version="1.0"?>
<ModLinks>
  <Manifest>
    <Name>OnlyLinux</Name>
    <Version>1.0.0.0</Version>
    <Links>
      <Linux SHA256="lin"><![CDATA[https://example.com/OnlyLinux-Lin.zip]]></Linux>
    </Links>
  </Manifest>
</ModLinks>"#;
        let mods = parse_modlinks(xml).unwrap();
        assert_eq!(mods[0].link, "https://example.com/OnlyLinux-Lin.zip");
        assert_eq!(mods[0].sha256, "lin");
    }

    #[test]
    fn domestic_mirrors_bypass_system_proxy() {
        for url in [
            "https://v4.gh-proxy.org/https://github.com/o/r/releases/download/v1/x.zip",
            "https://gh-proxy.org/https://github.com/o/r/releases/download/v1/x.zip",
            "https://v6.gh-proxy.org/https://github.com/o/r/releases/download/v1/x.zip",
            "https://cdn.gh-proxy.org/https://github.com/o/r/releases/download/v1/x.zip",
            "https://ghfast.top/https://github.com/o/r/releases/download/v1/x.zip",
            "https://gh-proxy.com/https://github.com/o/r/releases/download/v1/x.zip",
            "https://ghproxy.net/https://raw.githubusercontent.com/o/r/main/x.md",
            "https://mirror.ghproxy.com/https://github.com/o/r/releases/download/v1/x.zip",
            "https://raw.gitmirror.com/o/r/main/x.md",
            "https://fastly.jsdelivr.net/gh/o/r@main/x.md",
        ] {
            assert!(bypass_system_proxy(url), "should bypass: {url}");
        }
    }

    #[test]
    fn thunderstore_download_prefers_direct_route() {
        for url in [
            "https://thunderstore.io/package/download/ebkr/r2modman/3.2.21/",
            "https://ccdn.thunderstore.io/live/repository/packages/ebkr-r2modman-3.2.21.zip",
        ] {
            assert!(bypass_system_proxy(url), "should prefer direct: {url}");
        }
        let targets = download_targets(
            "https://ccdn.thunderstore.io/live/repository/packages/ebkr-r2modman-3.2.21.zip",
            true,
        );
        assert!(matches!(
            targets.first().map(|target| target.route),
            Some(DownloadRoute::Direct)
        ));
        assert!(targets
            .iter()
            .any(|target| matches!(target.route, DownloadRoute::SystemProxy)));
    }

    #[test]
    fn direct_github_keeps_system_proxy() {
        assert!(!bypass_system_proxy(
            "https://github.com/o/r/releases/download/v1/x.zip"
        ));
        assert!(!bypass_system_proxy(
            "https://api.github.com/repos/hk-modding/api/releases/latest"
        ));
    }

    #[derive(Debug)]
    enum ScriptStep {
        Fail { partial: Vec<u8>, error: &'static str },
        Done { bytes: Vec<u8>, total: u64, replace: bool },
    }

    struct ScriptedFetcher {
        steps: VecDeque<ScriptStep>,
        calls: Vec<(String, u64, DownloadRoute)>,
    }

    impl ScriptedFetcher {
        fn new(steps: Vec<ScriptStep>) -> Self {
            Self { steps: steps.into(), calls: Vec::new() }
        }
    }

    impl ChunkFetcher for ScriptedFetcher {
        fn fetch(
            &mut self,
            url: &str,
            start: u64,
            route: DownloadRoute,
            progress: &mut dyn FnMut(u64, u64),
        ) -> Result<FetchPiece, FetchFailure> {
            self.calls.push((url.to_string(), start, route));
            match self.steps.pop_front().expect("scripted fetcher ran out of steps") {
                ScriptStep::Fail { partial, error } => {
                    if !partial.is_empty() {
                        progress(start + partial.len() as u64, partial.len() as u64 * 2);
                    }
                    Err(FetchFailure { partial, error: error.to_string(), replace: false })
                }
                ScriptStep::Done { bytes, total, replace } => {
                    let base = if replace { 0 } else { start };
                    progress(base, total);
                    progress(base + bytes.len() as u64, total);
                    Ok(FetchPiece { bytes, total, replace })
                }
            }
        }
    }

    #[test]
    fn partial_download_resumes_from_same_candidate() {
        let targets = vec![FetchTarget {
            url: "https://gh-proxy.com/https://github.com/o/r/releases/download/v1/x.zip".to_string(),
            route: DownloadRoute::Direct,
        }];
        let mut fetcher = ScriptedFetcher::new(vec![
            ScriptStep::Fail {
                partial: b"abc".to_vec(),
                error: "timed out reading response",
            },
            ScriptStep::Done { bytes: b"def".to_vec(), total: 6, replace: false },
        ]);
        let mut progress = Vec::new();
        let bytes = download_with_fetcher(
            &targets,
            &mut fetcher,
            &mut |done, total| progress.push((done, total)),
            &DownloadControl::default(),
        )
        .unwrap();

        assert_eq!(bytes, b"abcdef".to_vec());
        assert_eq!(
            fetcher.calls,
            vec![(targets[0].url.clone(), 0, DownloadRoute::Direct), (targets[0].url.clone(), 3, DownloadRoute::Direct)]
        );
        assert_eq!(progress.last(), Some(&(6, 6)));
    }

    #[test]
    fn remote_size_bounds_reject_invalid_values() {
        assert_eq!(valid_remote_size(0), None);
        assert_eq!(valid_remote_size(4_850), Some(4_850));
        assert_eq!(valid_remote_size(MAX_REASONABLE_SIZE + 1), None);
    }

    #[test]
    fn download_control_pause_and_cancel_are_observed() {
        let control = DownloadControl::default();
        assert!(!control.is_paused());
        assert!(!control.is_canceled());

        control.set_paused(true);
        assert!(control.is_paused());
        control.set_paused(false);
        assert!(!control.is_paused());

        control.cancel();
        assert!(control.is_canceled());
        // 取消会顺手解除暂停，避免后台线程卡在暂停等待里。
        control.set_paused(true);
        assert!(!control.is_paused());
        assert!(control.wait_while_paused().is_err());
    }

    #[test]
    fn proxy_ignoring_range_replaces_partial_bytes() {
        let targets = vec![FetchTarget {
            url: "https://ghproxy.net/https://github.com/o/r/x.zip".to_string(),
            route: DownloadRoute::SystemProxy,
        }];
        let mut fetcher = ScriptedFetcher::new(vec![
            ScriptStep::Fail { partial: b"junk".to_vec(), error: "stalled" },
            ScriptStep::Done { bytes: b"good".to_vec(), total: 4, replace: true },
        ]);
        let mut progress = Vec::new();
        let bytes = download_with_fetcher(
            &targets,
            &mut fetcher,
            &mut |done, total| progress.push((done, total)),
            &DownloadControl::default(),
        )
        .unwrap();

        assert_eq!(bytes, b"good".to_vec());
        assert_eq!(fetcher.calls[1].1, 4);
        assert!(progress.contains(&(0, 4)));
    }

    #[test]
    fn direct_failure_retries_same_mirror_through_system_proxy() {
        let url = "https://gh-proxy.com/https://github.com/o/r/x.zip".to_string();
        let targets = vec![
            FetchTarget { url: url.clone(), route: DownloadRoute::Direct },
            FetchTarget { url: url.clone(), route: DownloadRoute::SystemProxy },
        ];
        let mut fetcher = ScriptedFetcher::new(vec![
            ScriptStep::Fail { partial: Vec::new(), error: "timed out reading response" },
            ScriptStep::Done { bytes: b"payload".to_vec(), total: 7, replace: false },
        ]);
        let mut progress = Vec::new();
        let bytes = download_with_fetcher(
            &targets,
            &mut fetcher,
            &mut |done, total| progress.push((done, total)),
            &DownloadControl::default(),
        )
        .unwrap();

        assert_eq!(bytes, b"payload".to_vec());
        assert_eq!(
            fetcher.calls,
            vec![(url.clone(), 0, DownloadRoute::Direct), (url, 0, DownloadRoute::SystemProxy)]
        );
        assert_eq!(progress.iter().filter(|(done, total)| *done == 0 && *total == 0).count(), 2);
    }

    #[test]
    fn download_targets_try_both_routes_in_the_right_order() {
        let mirror = download_targets(
            "https://gh-proxy.com/https://github.com/o/r/x.zip",
            true,
        );
        // 已经是 gh-proxy 的地址不会再叠加前缀，只有这一条 URL，但两种出口都要试。
        assert_eq!(mirror.len(), 2);
        assert_eq!(mirror[0].route, DownloadRoute::Direct);
        assert_eq!(mirror[1].route, DownloadRoute::SystemProxy);
        assert_eq!(mirror[0].url, mirror[1].url);

        let original = download_targets("https://github.com/o/r/x.zip", true);
        let github = original
            .iter()
            .position(|target| target.url == "https://github.com/o/r/x.zip")
            .unwrap();
        assert_eq!(original[github].route, DownloadRoute::SystemProxy);
        assert_eq!(original[github + 1].route, DownloadRoute::Direct);
        assert_eq!(original[github].url, original[github + 1].url);

        let no_proxy = download_targets("https://github.com/o/r/x.zip", false);
        assert!(no_proxy.iter().all(|target| target.route == DownloadRoute::Direct));
    }

    #[test]
    fn proxy_values_are_normalized_without_breaking_socks() {
        assert_eq!(normalize_proxy("127.0.0.1:7890").as_deref(), Some("http://127.0.0.1:7890"));
        assert_eq!(normalize_proxy(" http://127.0.0.1:7890 ").as_deref(), Some("http://127.0.0.1:7890"));
        assert_eq!(normalize_proxy("socks5://127.0.0.1:7890"), None);
        assert_eq!(normalize_proxy("  "), None);
    }

    #[test]
    fn content_range_header_is_parsed() {
        let header = Some("bytes 1048576-2097151/4194304");
        assert_eq!(content_range_start(header), Some(1048576));
        assert_eq!(content_range_total(header), Some(4194304));
        assert_eq!(content_range_start(None), None);
        assert_eq!(content_range_total(Some("bytes 0-1/*")), None);
    }

    #[test]
    fn update_sources_prefers_explicit_version_url() {
        let url = "https://raw.githubusercontent.com/mioshk/KnightModder-v2/main/version.json";
        assert_eq!(
            update_sources(url, "version.json", "mioshk/KnightModder-v2"),
            vec![url.to_string()]
        );
    }

    #[test]
    fn update_sources_falls_back_to_repo_sources() {
        let urls = update_sources("", "version.json", "mioshk/KnightModder-v2");
        assert!(urls.iter().all(|url| url.contains("mioshk/KnightModder-v2")));
        assert_eq!(
            urls.first().unwrap(),
            "https://ghproxy.net/https://raw.githubusercontent.com/mioshk/KnightModder-v2/refs/heads/main/version.json"
        );
    }

    #[test]
    fn parses_new_version_json() {
        let body = r#"{
            "version": "0.2.0",
            "changelog": "新版本",
            "download_url": "https://github.com/mioshk/KnightModder-v2/releases/latest/download/KnightModder.exe",
            "release_page": "https://github.com/mioshk/KnightModder-v2/releases/latest"
        }"#;
        let info = parse_version_json(body).unwrap();
        assert_eq!(info.version, "0.2.0");
        assert_eq!(info.changelog, "新版本");
        assert!(info.link.ends_with("KnightModder.exe"));
        assert!(info.release_page.ends_with("/releases/latest"));

        let legacy = r#"{"version":"0.1.0","quark_link":"https://pan.quark.cn/s/abc"}"#;
        assert_eq!(
            parse_version_json(legacy).unwrap().link,
            "https://pan.quark.cn/s/abc"
        );
        assert!(parse_version_json(r#"{}"#).is_err());
    }
}
