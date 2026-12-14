//! Modding API 的下载 / 安装 / 还原。
//!
//! - 安装包来自 GitHub `hk-modding/api` 的最新 release（走国内代理），按运行平台选 zip；
//! - 下载后缓存在 `<下载目录>/api/`，用户删掉后下次点安装会重新下载；
//! - 首次安装前把当前原版 `Assembly-CSharp.dll` 备份到游戏目录的 `hollow_knight_Data/Managed/`；
//! - 安装完成后把 Modding API 版 `Assembly-CSharp.dll` 也备份在同一个 Managed 目录，
//!   下载目录里的 API 包被删掉后，下次安装可直接用这份备份，不必重新下载；
//! - 还原时优先用原版备份，备份缺失才退回随软件分发的原版 dll。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::backend::config;
use crate::backend::fsutil;
use crate::backend::net::{self, DownloadControl};
use crate::backend::paths::{builtin, managed_dir, same_path};
use crate::backend::refs;
use crate::backend::version;
use crate::backend::{Msg, MsgLevel, Reporter};

const BUILTIN_VANILLA_DLL: &str = "Assembly-CSharp.1.5.78.vanilla.dll";
const DLL_NAME: &str = "Assembly-CSharp.dll";
const BACKUP_DLL: &str = "Assembly-CSharp.vanilla.backup.dll";
/// Modding API 版 dll 的备份：安装包被删掉时也用它直接恢复安装。
const MODDED_BACKUP_DLL: &str = "Assembly-CSharp.moddingapi.backup.dll";

/// GitHub API 不可用时的兜底：当前 release 的资产名和官方 sha256。
const FALLBACK_ASSETS: &[(&str, &str, &str, u64)] = &[
    (
        "windows",
        "moddingapi.v77.windows.zip",
        "bc9f0db3d0916b05cd5a2420bb602fb1b239ce3ff6c289fd84bffb682fb8f1d6",
        7_024_251,
    ),
    (
        "linux",
        "moddingapi.v77.linux.zip",
        "5d2327d76b2c48e2694e43e90689d867eaa9ac1d9e6fd2998c93087de7b61ddb",
        7_222_836,
    ),
    (
        "macos",
        "moddingapi.v77.macos.zip",
        "6f636af4d831d8892aea984c74d154d558fb23cc0c5b768ab6d7ce4655afac25",
        8_093_911,
    ),
];

/// 安装与还原共用一把锁：两者改的是同一个 dll，并发会把游戏目录改乱。
static BUSY: AtomicBool = AtomicBool::new(false);

struct BusyGuard;

impl Drop for BusyGuard {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::SeqCst);
    }
}

fn acquire() -> Result<BusyGuard, String> {
    if BUSY
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("已有 API 安装/还原任务在进行中，请等它结束后再操作".to_string());
    }
    Ok(BusyGuard)
}

fn read_all(path: &Path) -> Option<Vec<u8>> {
    std::fs::read(path).ok()
}

/// 判断 dll 是否已被注入 Modding API。
pub fn is_modded_dll(path: &Path) -> bool {
    let Some(bytes) = read_all(path) else {
        return false;
    };
    contains(&bytes, b"ModHooks") || contains(&bytes, b"ModLoader")
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

pub fn is_enabled(game_path: &str) -> bool {
    if game_path.trim().is_empty() {
        return false;
    }
    is_modded_dll(&managed_dir(Path::new(game_path)).join(DLL_NAME))
}

/// 点击安装前用：本地已有可用安装包时不需要显示下载状态。
pub fn has_cached_zip() -> bool {
    find_cached_api_zip(target_platform()).is_some()
}

fn target_platform() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        "windows"
    }
}

fn fallback_asset(
    platform: &str,
) -> Option<&'static (&'static str, &'static str, &'static str, u64)> {
    FALLBACK_ASSETS.iter().find(|(key, _, _, _)| *key == platform)
}

fn api_cache_dir() -> PathBuf {
    config::hollow_cache_dir().join("api")
}

fn api_zip_path(name: &str) -> PathBuf {
    api_cache_dir().join(name)
}

fn api_sha_path(zip: &Path) -> PathBuf {
    let name = zip
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "api.zip".to_string());
    zip.with_file_name(format!("{name}.sha256"))
}

/// 备份直接放在游戏自己的 Managed 目录里，和 Assembly-CSharp.dll 同目录。
fn backup_dll_path(game_path: &str) -> PathBuf {
    managed_dir(Path::new(game_path)).join(BACKUP_DLL)
}

/// Modding API 版 dll 的备份路径：同样放在 Managed，和原版备份并列。
fn modded_backup_dll_path(game_path: &str) -> PathBuf {
    managed_dir(Path::new(game_path)).join(MODDED_BACKUP_DLL)
}

/// 点击安装前用：Managed 里已有可用的 Modding API 版 dll 备份时，
/// 即使下载目录里的 API 包被删掉也不需要重新下载。
pub fn has_modded_backup(game_path: &str) -> bool {
    if game_path.trim().is_empty() {
        return false;
    }
    let path = modded_backup_dll_path(game_path);
    path.is_file() && is_modded_dll(&path)
}

struct ReleaseAsset {
    name: String,
    sha256: String,
    download_url: String,
    size: u64,
}

/// 已记录的官方资产信息：不联网，用于点击后立即开始下载。
fn fallback_release_asset(platform: &str) -> ReleaseAsset {
    let (_, name, sha256, size) = fallback_asset(platform)
        .copied()
        .unwrap_or_else(|| FALLBACK_ASSETS[0]);
    let base = refs::load().api.download_base.trim_end_matches('/').to_string();
    ReleaseAsset {
        name: name.to_string(),
        sha256: sha256.to_string(),
        download_url: format!("{base}/{name}"),
        size,
    }
}

/// 从 GitHub Releases API 取当前平台资产；只在内置下载地址失败时才调用。
fn release_asset_from_api(platform: &str) -> Option<ReleaseAsset> {
    let refs = refs::load();
    net::fetch(&refs.api.releases_api)
        .ok()
        .and_then(|body| parse_latest_release(&body, platform))
}

fn parse_latest_release(body: &str, platform: &str) -> Option<ReleaseAsset> {
    let value: Value = serde_json::from_str(body).ok()?;
    let suffix = format!(".{platform}.zip");
    let asset = value.get("assets")?.as_array()?.iter().find(|asset| {
        asset
            .get("name")
            .and_then(Value::as_str)
            .map(|name| name.to_ascii_lowercase().ends_with(&suffix))
            .unwrap_or(false)
    })?;
    let name = asset.get("name")?.as_str()?.to_string();
    let download_url = asset.get("browser_download_url")?.as_str()?.to_string();
    let digest = asset.get("digest")?.as_str()?;
    let sha256 = digest.strip_prefix("sha256:").unwrap_or(digest).to_string();
    if sha256.len() != 64 {
        return None;
    }
    let size = asset.get("size").and_then(Value::as_u64).unwrap_or(0);
    Some(ReleaseAsset { name, sha256, download_url, size })
}

/// 缓存包可用：zip 合法，而且哈希要么等于已知官方值，要么等于它自己的校验文件。
fn cached_zip_ok(path: &Path, expected_sha: Option<&str>) -> bool {
    if !path.is_file() || !fsutil::is_zip(path) {
        return false;
    }
    let Some(hash) = version::sha256_file(path) else {
        return false;
    };
    let known_ok = expected_sha
        .map(|expected| hash.eq_ignore_ascii_case(expected))
        .unwrap_or(false);
    let sidecar_ok = std::fs::read_to_string(api_sha_path(path))
        .ok()
        .map(|saved| saved.trim().eq_ignore_ascii_case(&hash))
        .unwrap_or(false);
    known_ok || sidecar_ok
}

/// 只在本地找，不联网。先认官方文件名，其次认任何带正确校验文件的 API 包。
fn find_cached_api_zip_in(dir: &Path, platform: &str) -> Option<PathBuf> {
    if let Some((_, name, sha256, _)) = fallback_asset(platform).copied() {
        let preferred = dir.join(name);
        if cached_zip_ok(&preferred, Some(sha256)) {
            return Some(preferred);
        }
    }

    let mut candidates: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.is_file()
                && path.extension().and_then(|ext| ext.to_str()) == Some("zip")
                && !path.to_string_lossy().ends_with(".part")
        })
        .collect();
    candidates.sort();
    candidates.into_iter().find(|path| cached_zip_ok(path, None))
}

fn find_cached_api_zip(platform: &str) -> Option<PathBuf> {
    let primary = api_cache_dir();
    if let Some(path) = find_cached_api_zip_in(&primary, platform) {
        return Some(path);
    }

    // 自定义下载目录里没有时，再看程序自带的默认目录；否则明明有包也会误判成需要下载。
    let default = config::app_root().join("downloads").join("api");
    if !same_path(&primary.to_string_lossy(), &default.to_string_lossy()) {
        if let Some(path) = find_cached_api_zip_in(&default, platform) {
            return Some(path);
        }
    }

    // 从项目根目录双击 dist 里的 exe 时，当前目录仍在项目根，也认这一份缓存。
    let cwd = std::env::current_dir().ok()?.join("downloads").join("api");
    if same_path(&cwd.to_string_lossy(), &primary.to_string_lossy())
        || same_path(&cwd.to_string_lossy(), &default.to_string_lossy())
    {
        return None;
    }
    find_cached_api_zip_in(&cwd, platform)
}

fn download_api_asset(
    asset: &ReleaseAsset,
    report: Reporter<'_>,
    progress: &mut dyn FnMut(u64, u64),
    control: &DownloadControl,
) -> Result<PathBuf, String> {
    report(Msg::info("正在下载 Modding API 安装包…"));
    let fallback_size = asset.size;
    progress(0, fallback_size);
    if control.is_canceled() {
        return Err(net::CANCELLED.to_string());
    }
    // API 包只有约 7MB 且带官方 sha256：并行竞速所有代理节点，谁先下到完整且
    // 校验通过的包谁胜出。串行方案会被排在前面的慢/死节点拖住（实测 ghproxy.net
    // 只有 ~12KB/s、cdn.gh-proxy.org 直接卡死），竞速让快节点先返回。
    // 校验放进 net 层的线程里：内容不符（代理错误页 / 损坏包）的候选直接淘汰，
    // 不会让一个先到的坏包冒充成功。
    let expected_sha = asset.sha256.clone();
    let bytes = net::fetch_bytes_race_checked(
        &asset.download_url,
        Duration::from_secs(40),
        fallback_size,
        &mut *progress,
        control,
        move |candidate| {
            let mut hasher = Sha256::new();
            hasher.update(candidate);
            let actual = version::hex(&hasher.finalize());
            actual.eq_ignore_ascii_case(&expected_sha)
        },
    )
    .map_err(|e| format!("下载 Modding API 安装包失败：{e}"))?;
    progress(bytes.len() as u64, bytes.len() as u64);
    if control.is_canceled() {
        return Err(net::CANCELLED.to_string());
    }
    let zip_path = api_zip_path(&asset.name);
    let sha_path = api_sha_path(&zip_path);
    let part = zip_path.with_extension("zip.part");
    std::fs::write(&part, &bytes).map_err(|e| format!("写入 API 安装包失败：{e}"))?;
    let actual = version::sha256_file(&part).unwrap_or_default();
    if !actual.eq_ignore_ascii_case(&asset.sha256) {
        let _ = std::fs::remove_file(&part);
        return Err("Modding API 安装包校验失败（sha256 不匹配），已拒绝使用".to_string());
    }
    let _ = std::fs::remove_file(&zip_path);
    std::fs::rename(&part, &zip_path)
        .map_err(|e| format!("保存 API 安装包失败：{e}"))?;
    std::fs::write(&sha_path, &asset.sha256)
        .map_err(|e| format!("写入 API 校验信息失败：{e}"))?;
    report(Msg::success("Modding API 安装包已下载到本地"));
    Ok(zip_path)
}

fn ensure_api_zip(
    report: Reporter<'_>,
    progress: &mut dyn FnMut(u64, u64),
    control: &DownloadControl,
) -> Result<PathBuf, String> {
    let platform = target_platform();
    let _ = std::fs::create_dir_all(api_cache_dir());

    // 先查本地缓存：这一步不联网，命中时点击后可以直接进入解压安装。
    if let Some(zip_path) = find_cached_api_zip(platform) {
        report(Msg::info("使用已下载的 Modding API 安装包"));
        return Ok(zip_path);
    }

    // 取消后不要再去查最新地址重试，那是无谓的联网。
    if control.is_canceled() {
        return Err(net::CANCELLED.to_string());
    }

    // 没缓存时直接用已知地址开始下载，不先请求 GitHub Releases API 浪费时间。
    let asset = fallback_release_asset(platform);
    match download_api_asset(&asset, &mut *report, &mut *progress, control) {
        Ok(zip_path) => Ok(zip_path),
        Err(first_error) if net::is_cancelled(&first_error) => Err(first_error),
        Err(first_error) => {
            // 内置地址失败（比如官方发布了新版本）才去查最新资产并重试一次。
            report(Msg::info("内置下载地址不可用，正在查询最新下载地址…"));
            let latest = release_asset_from_api(platform)
                .ok_or_else(|| format!("{first_error}；查询最新下载地址也失败"))?;
            if latest.name == asset.name && latest.sha256 == asset.sha256 {
                return Err(first_error);
            }
            download_api_asset(&latest, &mut *report, &mut *progress, control)
        }
    }
}

fn ensure_vanilla_backup(game_path: &str, report: Reporter<'_>) -> Result<PathBuf, String> {
    let backup = backup_dll_path(game_path);
    if backup.is_file() {
        return Ok(backup);
    }
    let managed = managed_dir(Path::new(game_path));
    let _ = std::fs::create_dir_all(&managed);
    let current = managed.join(DLL_NAME);
    if current.is_file() && !is_modded_dll(&current) {
        std::fs::copy(&current, &backup)
            .map_err(|e| format!("备份原版 Assembly-CSharp.dll 失败：{e}"))?;
        report(Msg::success("已备份原版 Assembly-CSharp.dll"));
        return Ok(backup);
    }
    if let Some(builtin) = builtin(BUILTIN_VANILLA_DLL) {
        if version::builtin_vanilla_ok(&builtin) {
            std::fs::copy(&builtin, &backup)
                .map_err(|e| format!("建立原版 dll 备份失败：{e}"))?;
            report(Msg::info("当前 dll 已被注入，已用内置原版 dll 建立备份"));
            return Ok(backup);
        }
    }
    Err("无法备份原版 Assembly-CSharp.dll：当前 dll 已被注入，且没有可用的原版 dll".to_string())
}

/// 安装完成后把 Modding API 版 dll 备份一份：下次下载包不在时直接复制它，
/// 不再联网下载、也不再解压。备份失败不影响本次安装，只提示一行警告。
fn save_modded_backup(game_path: &str, report: Reporter<'_>) {
    let managed = managed_dir(Path::new(game_path));
    let current = managed.join(DLL_NAME);
    if !current.is_file() || !is_modded_dll(&current) {
        return;
    }
    let backup = modded_backup_dll_path(game_path);
    if backup.is_file() {
        let same = match (version::sha256_file(&current), version::sha256_file(&backup)) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(&b),
            _ => false,
        };
        if same {
            return;
        }
    }
    match std::fs::copy(&current, &backup) {
        Ok(_) => report(Msg::success("已备份 Modding API 版 Assembly-CSharp.dll")),
        Err(e) => report(Msg::warning(format!(
            "备份 Modding API 版 Assembly-CSharp.dll 失败（不影响本次启动）：{e}"
        ))),
    }
}

/// 安装 / 启用 Modding API，并把下载进度回传给界面。
/// 已启用时是幂等的，不会重复解压。
pub fn install(
    game_path: &str,
    report: Reporter<'_>,
    progress: &mut dyn FnMut(u64, u64),
    control: &DownloadControl,
) -> Result<(), String> {
    let _guard = acquire()?;

    // 版本门禁放最前面：连「已启用」这个幂等分支也要挡住。
    let check = version::check(game_path);
    if !check.ok {
        report(Msg { text: check.message.clone(), level: MsgLevel::Error });
        return Err(check.detail);
    }

    let root = Path::new(game_path);
    let managed = managed_dir(root);
    if !managed.is_dir() {
        return Err(format!("未找到 Managed 目录：{}", managed.display()));
    }

    if is_enabled(game_path) {
        report(Msg::info("Modding API 已处于启用状态，无需重复安装"));
        return Ok(());
    }

    ensure_vanilla_backup(game_path, report)?;

    // 下载包可能已被用户删掉：Managed 里有 Modding API 版 dll 备份时直接还原安装，
    // 完全不联网、也不解压。
    if has_modded_backup(game_path) {
        let target = managed.join(DLL_NAME);
        std::fs::copy(modded_backup_dll_path(game_path), &target)
            .map_err(|e| format!("从本地 Modding API 备份恢复安装失败：{e}"))?;
        report(Msg::success(
            "已用本地 Modding API 备份完成安装，无需重新下载",
        ));
        return Ok(());
    }

    let zip_path = ensure_api_zip(report, progress, control)?;
    if !fsutil::is_zip(&zip_path) {
        return Err("下载的 Modding API 安装包不是有效 zip，请删除后重试".to_string());
    }
    fsutil::unzip_to(&zip_path, &managed)?;
    // 解压出的 Modding API 版 dll 也留一份在 Managed，供下次离线恢复。
    save_modded_backup(game_path, report);
    report(Msg::success("Modding API 安装完成，可以启动游戏了"));
    Ok(())
}

pub enum RestoreOutcome {
    Restored,
    AlreadyVanilla,
}

/// 还原原版。与安装一样要求 1.5.78.11833，避免把非目标版本误当成可恢复状态。
pub fn restore(game_path: &str, report: Reporter<'_>) -> Result<RestoreOutcome, String> {
    let _guard = acquire()?;

    let check = version::check(game_path);
    if !check.ok {
        report(Msg { text: check.message.clone(), level: MsgLevel::Error });
        return Err(check.detail);
    }
    if game_path.trim().is_empty() {
        return Err("请先选择游戏路径".to_string());
    }
    if !is_enabled(game_path) {
        report(Msg::info("当前已是原版游戏，无需还原"));
        return Ok(RestoreOutcome::AlreadyVanilla);
    }

    let backup = backup_dll_path(game_path);
    let vanilla = if backup.is_file() {
        backup
    } else if let Some(builtin) = builtin(BUILTIN_VANILLA_DLL) {
        if !version::builtin_vanilla_ok(&builtin) {
            return Err("内置原版 dll 校验失败（不是已知的 1.5.78 原版），已拒绝写入游戏目录".to_string());
        }
        builtin
    } else {
        return Err("没有找到原版 Assembly-CSharp.dll 备份，且软件内置原版 dll 缺失".to_string());
    };

    let target = managed_dir(Path::new(game_path)).join(DLL_NAME);
    std::fs::copy(&vanilla, &target).map_err(|e| format!("复制原版 dll 失败：{e}"))?;
    report(Msg::success("已还原原版游戏（Modding API 已关闭）"));
    Ok(RestoreOutcome::Restored)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_assets_are_distinct() {
        assert_eq!(fallback_asset("windows").unwrap().1, "moddingapi.v77.windows.zip");
        assert_eq!(fallback_asset("linux").unwrap().1, "moddingapi.v77.linux.zip");
        assert_eq!(fallback_asset("macos").unwrap().1, "moddingapi.v77.macos.zip");
        assert!(fallback_asset("freebsd").is_none());
    }

    #[test]
    fn cached_api_zip_is_found_without_network() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("km-api-cache-test-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let zip = dir.join("moddingapi.test.zip");
        std::fs::write(&zip, b"PK\x03\x04test").unwrap();
        let hash = version::sha256_file(&zip).unwrap();
        std::fs::write(api_sha_path(&zip), hash).unwrap();

        assert_eq!(find_cached_api_zip_in(&dir, "windows"), Some(zip.clone()));

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn parses_latest_release_asset_by_platform() {
        let body = r#"{
            "assets": [
                {
                    "name": "moddingapi.v77.linux.zip",
                    "browser_download_url": "https://example.com/linux.zip",
                    "digest": "sha256:1111111111111111111111111111111111111111111111111111111111111111"
                },
                {
                    "name": "moddingapi.v77.windows.zip",
                    "browser_download_url": "https://example.com/windows.zip",
                    "digest": "sha256:2222222222222222222222222222222222222222222222222222222222222222",
                    "size": 12345
                }
            ]
        }"#;
        let asset = parse_latest_release(body, "windows").unwrap();
        assert_eq!(asset.name, "moddingapi.v77.windows.zip");
        assert_eq!(asset.download_url, "https://example.com/windows.zip");
        assert!(asset.sha256.starts_with("2222"));
        assert_eq!(asset.size, 12345);
        assert!(parse_latest_release(body, "macos").is_none());
    }

    #[test]
    fn backup_lives_in_managed_dir() {
        let path = backup_dll_path("game");
        assert_eq!(path.file_name().unwrap(), BACKUP_DLL);
        assert_eq!(path.parent().unwrap().file_name().unwrap(), "Managed");
        assert_eq!(
            path.parent().unwrap().parent().unwrap().file_name().unwrap(),
            "hollow_knight_Data"
        );
    }

    #[test]
    fn modded_backup_lives_in_managed_dir() {
        let path = modded_backup_dll_path("game");
        assert_eq!(path.file_name().unwrap(), MODDED_BACKUP_DLL);
        assert_eq!(path.parent().unwrap().file_name().unwrap(), "Managed");
    }

    #[test]
    fn modded_backup_is_recognized_without_download_cache() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let game = std::env::temp_dir().join(format!("km-api-modded-backup-{nanos}"));
        let managed = managed_dir(&game);
        std::fs::create_dir_all(&managed).unwrap();
        let game_path = game.to_string_lossy().to_string();

        std::fs::write(managed.join(DLL_NAME), b"vanilla assembly").unwrap();
        assert!(!has_modded_backup(&game_path), "原版 dll 不能被当成 API 备份");

        std::fs::write(modded_backup_dll_path(&game_path), b"ModHooks.ModLoader").unwrap();
        assert!(
            has_modded_backup(&game_path),
            "Managed 里的 Modding API 版 dll 备份应被识别"
        );

        std::fs::remove_dir_all(&game).unwrap();
    }

    #[test]
    fn install_reuses_modded_backup_before_any_download() {
        let src = include_str!("api.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let start = code.find("pub fn install(").expect("应有安装入口");
        let end = code[start..]
            .find("pub enum RestoreOutcome")
            .map(|offset| start + offset)
            .unwrap_or(code.len());
        let block = &code[start..end];

        let backup_at = block
            .find("has_modded_backup(game_path)")
            .expect("安装应先查 Modding API 版 dll 备份");
        let download_at = block.find("ensure_api_zip(").expect("应有下载/缓存逻辑");
        assert!(
            backup_at < download_at,
            "有 Managed 备份时必须先走离线还原，不能先下载 API 包"
        );
        assert!(
            block.contains("save_modded_backup(game_path, report)"),
            "解压安装完成后必须把 Modding API 版 dll 备份到 Managed"
        );
    }
}
