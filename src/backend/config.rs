//! config.json 读写。
//!
//! 与 Python 版共用同一份文件（仓库根目录 / exe 同级），所以字段名必须完全一致：
//! `game_path`、`quark_cookie`、`download_dir`；下载并行数固定为 1。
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

/// 下载缓存目录：用户自定义过就用自定义的，否则用 `<程序目录>/downloads`。
pub fn download_dir() -> PathBuf {
    let custom = get("download_dir")
        .and_then(|v| v.as_str().map(|s| s.trim().to_string()))
        .unwrap_or_default();
    if custom.is_empty() {
        app_root().join("downloads")
    } else {
        PathBuf::from(custom)
    }
}

/// 与 Python 版一致：若传入的正是默认目录，就把配置项清空而不是写死，
/// 免得以后软件换位置了还指向旧的 downloads。
pub fn set_download_dir(path: &str) -> Result<(), String> {
    let trimmed = path.trim();
    let default = app_root().join("downloads");
    let is_default = !trimmed.is_empty()
        && crate::backend::paths::same_path(trimmed, &default.to_string_lossy());
    let value = if trimmed.is_empty() || is_default { "" } else { trimmed };
    put("download_dir", Value::String(value.to_string()))
}

pub fn parallel_downloads() -> u32 {
    // 下载固定单路；旧配置里的 parallel_downloads / parallel_downloads_user_set 一律忽略。
    1
}
