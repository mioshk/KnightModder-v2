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

/// 国内可直连的 GitHub 加速前缀。顺序按「raw/release 都可用且较快」优先；
/// 直连只作为最后一个兜底，避免无代理用户卡在第一个候选上。
const GITHUB_PROXIES: &[&str] = &[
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

/// XML / JSON 等元数据请求：失败要快，别让用户等。
const METADATA_TIMEOUT: Duration = Duration::from_secs(15);
/// 安装包动辄几十 MB，15 秒会在下载途中被掐断，报出误导性的 os error 10060。
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(180);

fn agent_builder(timeout: Duration) -> ureq::AgentBuilder {
    let mut builder = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(6))
        .timeout(timeout);

    // ureq 2 的 `native-tls` feature 只是允许你自带连接器，不会默认启用；
    // 不显式设置的话所有 https 都会报 "no TLS backend is configured"。
    // Windows 下 native-tls 用系统的 Schannel，顺带用上了系统证书库。
    if let Ok(connector) = native_tls::TlsConnector::builder().build() {
        builder = builder.tls_connector(std::sync::Arc::new(connector));
    }
    builder
}

fn agent_with_proxy(timeout: Duration) -> ureq::Agent {
    let mut builder = agent_builder(timeout);
    if let Some(proxy) = system_proxy() {
        if let Ok(proxy) = ureq::Proxy::new(&proxy) {
            builder = builder.proxy(proxy);
        }
    }
    builder.build()
}

/// 国内加速域名必须绕过系统代理：用户的 Clash/VPN 常把这些域名也送去境外节点，
/// 结果就是 ghfast / gh-proxy / ghproxy 全部 os error 10060，而 curl 直连却是 206。
fn bypass_system_proxy(url: &str) -> bool {
    const DIRECT_HOSTS: &[&str] = &[
        "ghfast.top",
        "gh-proxy.com",
        "ghproxy.net",
        "mirror.ghproxy.com",
        "raw.gitmirror.com",
        "fastly.jsdelivr.net",
        "gcore.jsdelivr.net",
        "cdn.jsdelivr.net",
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

fn agent_for(url: &str) -> ureq::Agent {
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

/// 带进度回调的字节下载：GitHub 地址自动走多个国内代理，全部失败才退到直连。
pub(crate) fn fetch_bytes_with_progress(
    url: &str,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<Vec<u8>, String> {
    let mut errors = Vec::new();
    for candidate in proxy_candidates(url) {
        match fetch_once_bytes_with_timeout(&candidate, DOWNLOAD_TIMEOUT, progress) {
            Ok(bytes) => return Ok(bytes),
            Err(e) => errors.push(format!("{}: {e}", host_of(&candidate))),
        }
    }
    Err(format!("所有下载源都失败（{}）", errors.join("；")))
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

    #[test]
    fn github_urls_expand_to_proxies_then_direct() {
        let original = "https://github.com/o/r/releases/download/v1/Mod.zip";
        let urls = proxy_candidates(original);
        assert_eq!(urls.len(), GITHUB_PROXIES.len() + 1);
        assert_eq!(
            urls[0],
            "https://gh-proxy.com/https://github.com/o/r/releases/download/v1/Mod.zip"
        );
        assert!(urls.iter().any(|url| url
            == "https://ghfast.top/https://github.com/o/r/releases/download/v1/Mod.zip"));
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
    fn direct_github_keeps_system_proxy() {
        assert!(!bypass_system_proxy(
            "https://github.com/o/r/releases/download/v1/x.zip"
        ));
        assert!(!bypass_system_proxy(
            "https://api.github.com/repos/hk-modding/api/releases/latest"
        ));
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
