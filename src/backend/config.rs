//! config.json 读写。
//!
//! 与 Python 版共用同一份文件（仓库根目录 / exe 同级），所以字段名必须完全一致：
//! `game_path`（空洞骑士）、`silksong_game_path`（丝之歌）、`quark_cookie`、`download_dir`、
//! `silksong_download_dir`；下载缓存默认分别是 `downloads-hk-mapi` /
//! `downloads-ss-bepinex`，下载并行数固定为 1。
//! 读取时永远整份读、整份写，保留未知字段（用户可能用旧版本、或手改过）。

use std::path::PathBuf;

use serde_json::{Map, Value};

/// 程序根目录：开发时就是 Cargo.toml 所在的项目根，发布后是 exe 所在目录。
pub fn app_root() -> PathBuf {
    if cfg!(debug_assertions) {
        return PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn config_path() -> PathBuf {
    app_root().join("config.json")
}

pub fn load() -> Map<String, Value> {
    std::fs::read_to_string(config_path())
        .ok()
        // 记事本 / PowerShell 写出的 UTF-8 可能带 BOM，serde_json 会直接失败，
        // 结果是「明明有配置却当成没配置」。这里先剥掉。
        .map(|raw| raw.trim_start_matches('\u{feff}').to_string())
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

pub fn save(map: &Map<String, Value>) -> Result<(), String> {
    let raw = serde_json::to_string_pretty(&Value::Object(map.clone()))
        .map_err(|e| format!("序列化 config.json 失败：{e}"))?;
    std::fs::write(config_path(), raw).map_err(|e| format!("写入 config.json 失败：{e}"))
}

fn get(key: &str) -> Option<Value> {
    load().get(key).cloned()
}

fn put(key: &str, value: Value) -> Result<(), String> {
    let mut map = load();
    map.insert(key.to_string(), value);
    save(&map)
}

pub fn game_path() -> String {
    get("game_path")
        .and_then(|v| v.as_str().map(|s| s.to_string()))
        .unwrap_or_default()
}

pub fn set_game_path(path: &str) -> Result<(), String> {
    put("game_path", Value::String(path.to_string()))
}

/// 丝之歌使用独立目录，不复用《空洞骑士》的 game_path。
pub fn silksong_game_path() -> String {
    get("silksong_game_path")
        .and_then(|v| v.as_str().map(|s| s.to_string()))
        .unwrap_or_default()
}

pub fn set_silksong_game_path(path: &str) -> Result<(), String> {
    put("silksong_game_path", Value::String(path.to_string()))
}

pub fn quark_cookie() -> String {
    get("quark_cookie")
        .and_then(|v| v.as_str().map(|s| s.to_string()))
        .unwrap_or_default()
}

pub fn set_quark_cookie(cookie: &str) -> Result<(), String> {
    put("quark_cookie", Value::String(cookie.trim().to_string()))
}

pub fn quark_logged_in() -> bool {
    !quark_cookie().trim().is_empty()
}

/// 空洞骑士 Modding API 的下载缓存目录：默认 `<程序目录>/downloads-hk-mapi`。
/// 旧版共用 `downloads` 的缓存首次运行时会复制过来，不删除旧目录。
pub fn download_dir() -> PathBuf {
    static MIGRATED: std::sync::Once = std::sync::Once::new();
    MIGRATED.call_once(|| {
        if !download_dir_config().is_empty() {
            return;
        }
        let old = legacy_download_dir();
        let new = app_root().join("downloads-hk-mapi");
        if let Ok(entries) = std::fs::read_dir(&old) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                // Thunderstore 专属文件留给丝之歌目录，其余都是空洞骑士的缓存。
                if name.starts_with("thunderstore") {
                    continue;
                }
                let path = entry.path();
                let target = new.join(entry.file_name());
                if path.is_dir() {
                    copy_dir_if_missing(&path, &target);
                } else {
                    copy_file_if_missing(&path, &target);
                }
            }
        }
    });
    let custom = download_dir_config();
    if custom.is_empty() {
        app_root().join("downloads-hk-mapi")
    } else {
        PathBuf::from(custom)
    }
}

fn download_dir_config() -> String {
    get("download_dir")
        .and_then(|v| v.as_str().map(|s| s.trim().to_string()))
        .unwrap_or_default()
}

/// 更早版本两个游戏共用的缓存目录，只用于迁移，不再作为默认值。
fn legacy_download_dir() -> PathBuf {
    app_root().join("downloads")
}

/// 上一版丝之歌专用目录，只用于迁移。
fn previous_silksong_download_dir() -> PathBuf {
    app_root().join("downloads-silksong")
}

/// 若传入的正是默认目录，就把配置项清空而不是写死，免得以后软件换位置还指向旧路径。
pub fn set_download_dir(path: &str) -> Result<(), String> {
    let trimmed = path.trim();
    let default = app_root().join("downloads-hk-mapi");
    let is_default = !trimmed.is_empty()
        && crate::backend::paths::same_path(trimmed, &default.to_string_lossy());
    let value = if trimmed.is_empty() || is_default { "" } else { trimmed };
    put("download_dir", Value::String(value.to_string()))
}

/// 丝之歌 BepInEx 的下载缓存目录：默认 `<程序目录>/downloads-ss-bepinex`。
/// 旧版 `downloads` / `downloads-silksong` 里的 Thunderstore 缓存会复制过来，
/// 避免封面、详情和安装包重新下载。
pub fn silksong_download_dir() -> PathBuf {
    static MIGRATED: std::sync::Once = std::sync::Once::new();
    MIGRATED.call_once(|| {
        if !silksong_download_dir_config().is_empty() {
            return;
        }
        let new = app_root().join("downloads-ss-bepinex");
        // 先搬上一版专用目录，再补齐最早共用目录里的 Thunderstore 文件。
        for old in [previous_silksong_download_dir(), legacy_download_dir()] {
            for name in [
                "thunderstore-hollow-knight-silksong.cache.json",
                "thunderstore-hollow-knight-silksong.filters.json",
                "thunderstore-hollow-knight-silksong.meta.json",
            ] {
                copy_file_if_missing(&old.join(name), &new.join(name));
            }
            copy_dir_if_missing(&old.join("thunderstore"), &new.join("thunderstore"));
        }
    });
    let custom = silksong_download_dir_config();
    if custom.is_empty() {
        app_root().join("downloads-ss-bepinex")
    } else {
        PathBuf::from(custom)
    }
}

fn silksong_download_dir_config() -> String {
    get("silksong_download_dir")
        .and_then(|v| v.as_str().map(|s| s.trim().to_string()))
        .unwrap_or_default()
}

fn copy_file_if_missing(src: &std::path::Path, dst: &std::path::Path) {
    if !src.is_file() || dst.exists() {
        return;
    }
    if let Some(parent) = dst.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::copy(src, dst);
}

fn copy_dir_if_missing(src: &std::path::Path, dst: &std::path::Path) {
    if !src.is_dir() || dst.exists() {
        return;
    }
    let _ = std::fs::create_dir_all(dst);
    if let Ok(entries) = std::fs::read_dir(src) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let target = dst.join(name);
            let path = entry.path();
            if path.is_dir() {
                copy_dir_if_missing(&path, &target);
            } else {
                copy_file_if_missing(&path, &target);
            }
        }
    }
}

/// 与空洞骑士的设置互相独立：改这个不会动 `download_dir`。
pub fn set_silksong_download_dir(path: &str) -> Result<(), String> {
    let trimmed = path.trim();
    let default = app_root().join("downloads-ss-bepinex");
    let is_default = !trimmed.is_empty()
        && crate::backend::paths::same_path(trimmed, &default.to_string_lossy());
    let value = if trimmed.is_empty() || is_default { "" } else { trimmed };
    put("silksong_download_dir", Value::String(value.to_string()))
}

pub fn parallel_downloads() -> u32 {
    // 下载固定单路；旧配置里的 parallel_downloads / parallel_downloads_user_set 一律忽略。
    1
}
