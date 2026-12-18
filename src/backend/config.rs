//! config.json 读写。
//!
//! 与 Python 版共用同一份文件（仓库根目录 / exe 同级），所以字段名必须完全一致：
//! `game_path`（空洞骑士）、`silksong_game_path`（丝之歌）、`quark_cookie`、`download_dir`、
//! `silksong_download_dir`、`last_game`（上次使用的游戏，仅本版使用）；下载缓存默认分别是
//! `downloads-hk-mapi` / `downloads-ss-bepinex`，下载并行数固定为 1。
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

/// 笔记图片独立落盘目录：默认 KnightModder 自己的文件夹（exe 同级 / 项目根）下的 note-images，
/// 用户可在首页改成任意目录；配置为空时回到默认。
pub fn note_images_dir() -> PathBuf {
    let custom = get("note_images_dir_override")
        .and_then(|v| v.as_str().map(|s| s.trim().to_string()))
        .unwrap_or_default();
    if custom.is_empty() {
        app_root().join("note-images")
    } else {
        PathBuf::from(custom)
    }
}

/// 设置笔记图片目录；传空字符串表示恢复默认。
pub fn set_note_images_dir(path: &str) -> Result<(), String> {
    put("note_images_dir_override", Value::String(path.trim().to_string()))
}

/// 读取某个游戏的笔记文件路径覆盖值；空表示用默认（游戏目录下的 .notes.json）。
/// game_key 取 "hk" / "silk"。
pub fn notes_file_override(game_key: &str) -> String {
    let key = format!("notes_file_{game_key}_override");
    get(&key)
        .and_then(|v| v.as_str().map(|s| s.trim().to_string()))
        .unwrap_or_default()
}

/// 设置某个游戏的笔记文件路径；传空字符串表示恢复默认。
pub fn set_notes_file_path(game_key: &str, path: &str) -> Result<(), String> {
    let key = format!("notes_file_{game_key}_override");
    put(&key, Value::String(path.trim().to_string()))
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

/// 上次使用的游戏："hollow" / "silksong"。去掉首页选择页后，启动直接进入这款游戏。
pub fn last_game() -> String {
    get("last_game")
        .and_then(|v| v.as_str().map(|s| s.to_string()))
        .unwrap_or_default()
}

pub fn set_last_game(game: &str) -> Result<(), String> {
    put("last_game", Value::String(game.to_string()))
}

/// 丝之歌在线详情是否自动执行一键翻译。默认关闭，开关勾选后写回配置长期保留。
pub fn silk_detail_auto_translate() -> bool {
    get("silk_detail_auto_translate")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

pub fn set_silk_detail_auto_translate(enabled: bool) -> Result<(), String> {
    put("silk_detail_auto_translate", Value::Bool(enabled))
}

/// 空洞骑士在线详情是否自动执行一键翻译。默认关闭，勾选后写回配置长期保留。
pub fn hollow_detail_auto_translate() -> bool {
    get("hollow_detail_auto_translate")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

pub fn set_hollow_detail_auto_translate(enabled: bool) -> Result<(), String> {
    put("hollow_detail_auto_translate", Value::Bool(enabled))
}

/// 通知中心已读公告 id 集合（存在本地 config.json，重启后保留）。
pub fn notice_read_ids() -> Vec<String> {
    get("notice_read_ids")
        .and_then(|v| {
            v.as_array().map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(|s| s.to_string()))
                    .collect()
            })
        })
        .unwrap_or_default()
}

pub fn set_notice_read_ids(ids: &[String]) -> Result<(), String> {
    put(
        "notice_read_ids",
        Value::Array(ids.iter().map(|id| Value::String(id.clone())).collect()),
    )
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

/// 空洞骑士的非 mod 缓存统一放在下载目录下的 `cache/`。
pub fn hollow_cache_dir() -> PathBuf {
    download_dir().join("cache")
}

/// 丝之歌的非 mod 缓存统一放在下载目录下的 `cache/`。
pub fn silksong_cache_dir() -> PathBuf {
    silksong_download_dir().join("cache")
}

fn move_file_to_cache(src: &std::path::Path, dst: &std::path::Path) {
    if !src.is_file() || src == dst {
        return;
    }
    if let Some(parent) = dst.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if dst.exists() {
        let _ = std::fs::remove_file(src);
        return;
    }
    if std::fs::rename(src, dst).is_ok() {
        return;
    }
    if std::fs::copy(src, dst).is_ok() {
        let _ = std::fs::remove_file(src);
    }
}

fn move_dir_files_to_cache(src_dir: &std::path::Path, dst_dir: &std::path::Path) {
    if !src_dir.is_dir() || src_dir == dst_dir {
        return;
    }
    // 整目录改名是一步操作；大量图标逐文件搬会把启动卡住好几秒。
    if !dst_dir.exists() {
        if let Some(parent) = dst_dir.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if std::fs::rename(src_dir, dst_dir).is_ok() {
            return;
        }
    }
    let _ = std::fs::create_dir_all(dst_dir);
    let Ok(entries) = std::fs::read_dir(src_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            move_file_to_cache(&path, &dst_dir.join(entry.file_name()));
        }
    }
}

/// 把旧版本散落在下载目录根部的元数据缓存搬进各自的 `cache/`。
/// 只搬 `.cache` / `.json` / API 安装包和详情、图标缓存，不碰下载的 mod `.zip`。
pub fn migrate_cache_files() {
    let hollow_root = download_dir();
    let hollow_cache = hollow_cache_dir();
    for name in [
        "ModLinksCN.activity.json",
        "ModLinksCN.cache.xml",
        "ModLinksCN.etag.json",
        "ModLinksCN.sizes.json",
        "translations.cache.json",
        "refs.cache.json",
        "nexus-hollowknight-mods.cache.json",
        "nexus-hollowknightsilksong-mods.cache.json",
    ] {
        move_file_to_cache(&hollow_root.join(name), &hollow_cache.join(name));
    }
    move_dir_files_to_cache(&hollow_root.join("api"), &hollow_cache.join("api"));

    let silk_root = silksong_download_dir();
    let silk_cache = silksong_cache_dir();
    for name in [
        "thunderstore-hollow-knight-silksong.cache.json",
        "thunderstore-hollow-knight-silksong.filters.json",
        "thunderstore-hollow-knight-silksong.meta.json",
        "nexus-hollowknight-mods.cache.json",
        "nexus-hollowknightsilksong-mods.cache.json",
    ] {
        move_file_to_cache(&silk_root.join(name), &silk_cache.join(name));
    }
    move_file_to_cache(
        &silk_root.join("thunderstore").join("package-index.json"),
        &silk_cache.join("thunderstore").join("package-index.json"),
    );
    move_dir_files_to_cache(
        &silk_root.join("thunderstore").join("details"),
        &silk_cache.join("thunderstore").join("details"),
    );
    move_dir_files_to_cache(
        &silk_root.join("thunderstore").join("icons"),
        &silk_cache.join("thunderstore").join("icons"),
    );
}

pub fn parallel_downloads() -> u32 {
    // 下载固定单路；旧配置里的 parallel_downloads / parallel_downloads_user_set 一律忽略。
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_dirs_live_under_download_dirs() {
        assert!(hollow_cache_dir().ends_with("cache"));
        assert!(hollow_cache_dir().starts_with(download_dir()));
        assert!(silksong_cache_dir().ends_with("cache"));
        assert!(silksong_cache_dir().starts_with(silksong_download_dir()));
    }

    #[test]
    fn moving_cache_files_keeps_mod_zips_in_place() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("km-cache-move-{nanos}"));
        let src = root.join("source");
        let dst = root.join("cache");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("ModLinksCN.cache.xml"), b"xml").unwrap();
        std::fs::write(src.join("Some Mod.zip"), b"mod").unwrap();

        move_file_to_cache(&src.join("ModLinksCN.cache.xml"), &dst.join("ModLinksCN.cache.xml"));

        assert!(dst.join("ModLinksCN.cache.xml").is_file());
        assert!(!src.join("ModLinksCN.cache.xml").exists());
        assert!(src.join("Some Mod.zip").is_file());
        assert!(!dst.join("Some Mod.zip").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn metadata_cache_paths_use_cache_subdirs() {
        let net = include_str!("net.rs");
        let api = include_str!("api.rs");
        let refs = include_str!("refs.rs");
        let thunderstore = include_str!("thunderstore.rs");
        let app = include_str!("../app.rs");

        assert!(net.contains("hollow_cache_dir()"));
        assert!(!net.contains("download_dir().join(\"ModLinksCN.cache.xml\")"));
        assert!(api.contains("hollow_cache_dir().join(\"api\")"));
        assert!(refs.contains("hollow_cache_dir().join(\"refs.cache.json\")"));

        assert!(thunderstore.contains("silksong_cache_dir()"));
        assert!(thunderstore.contains("config::silksong_download_dir().join(\"thunderstore\")"));
        assert!(!thunderstore.contains("silksong_download_dir().join(format!(\"thunderstore-"));

        assert!(app.contains("config::migrate_cache_files();"));
    }

    #[test]
    fn directory_cache_migration_uses_bulk_rename() {
        let src = include_str!("config.rs");
        assert!(
            src.contains("std::fs::rename(src_dir, dst_dir).is_ok()"),
            "大量图标缓存必须整目录改名，避免启动时逐文件搬运"
        );
    }
}
