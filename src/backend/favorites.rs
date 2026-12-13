//! Mod 收藏夹：独立 `favorites.json`，与 config.json 完全分离。
//!
//! 这里只做「一串 key 的读写」，不认识 Mod、不关心游戏。key 的构造由界面层
//! 负责（`hk:<name_key>` / `silk:<namespace-name>`），这样两款游戏的 Mod 不会
//! 因为同名而互相串。文件损坏时按空收藏处理，不让启动失败。

use std::path::Path;
use std::path::PathBuf;

use serde_json::Value;

use super::config;

pub fn favorites_path() -> PathBuf {
    config::app_root().join("favorites.json")
}

fn load_from(path: &Path) -> Vec<String> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let raw = raw.trim_start_matches('\u{feff}');
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let mut out: Vec<String> = items
        .into_iter()
        .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
        .filter(|s| !s.is_empty())
        .collect();
    out.sort();
    out.dedup();
    out
}

fn save_to(path: &Path, keys: &[String]) -> Result<(), String> {
    let mut sorted = keys.to_vec();
    sorted.sort();
    sorted.dedup();
    let raw = serde_json::to_string_pretty(&Value::Array(
        sorted.into_iter().map(Value::String).collect(),
    ))
    .map_err(|e| format!("序列化收藏夹失败：{e}"))?;
    std::fs::write(path, raw).map_err(|e| format!("写入收藏夹失败：{e}"))
}

/// 读取全部收藏 key。文件不存在、坏 JSON、不是数组一律返回空。
pub fn load() -> Vec<String> {
    load_from(&favorites_path())
}

/// 整份写回（调用方传已去重的集合）。
pub fn save(keys: &[String]) -> Result<(), String> {
    save_to(&favorites_path(), keys)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_lives_next_to_config() {
        assert_eq!(favorites_path().file_name().unwrap(), "favorites.json");
        assert_eq!(favorites_path().parent(), Some(config::app_root().as_path()));
    }

    #[test]
    fn save_then_load_roundtrip_sorts_and_dedups() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("km-favorites-{nanos}.json"));
        let keys = vec![
            "silk:Abc-Arb".to_string(),
            "hk:abc".to_string(),
            "hk:name".to_string(),
            "hk:abc".to_string(),
        ];
        save_to(&path, &keys).expect("写入临时收藏应成功");
        let loaded = load_from(&path);
        let _ = std::fs::remove_file(&path);
        assert_eq!(loaded, vec!["hk:abc".to_string(), "hk:name".to_string(), "silk:Abc-Arb".to_string()]);
    }

    #[test]
    fn corrupt_file_is_treated_as_empty() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("km-favorites-bad-{nanos}.json"));
        std::fs::write(&path, b"{ not json").unwrap();
        assert!(load_from(&path).is_empty());
        let _ = std::fs::remove_file(&path);
    }
}
