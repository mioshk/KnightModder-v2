//! Mod 收藏夹：每个游戏目录下的 `KMData/favorites.json`，与 config.json 完全分离。
//!
//! 这里只做「一串 key 的读写」，不认识 Mod、不关心游戏。key 的构造由界面层
//! 负责（`hk:<name_key>` / `silk:<namespace-name>`），这样两款游戏的 Mod 不会
//! 因为同名而互相串；写回时按前缀只写当前游戏自己的 key。旧版放在程序目录的
//! 共享 `favorites.json` 会在首次读取时按前缀拆分迁移。文件损坏时按空收藏处理，
//! 不让启动失败。

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{config, paths};

/// 收藏夹文件：`<游戏目录>/KMData/favorites.json`。
pub fn favorites_path(game: &Path) -> PathBuf {
    paths::favorites_file(game)
}

/// 旧版程序目录里的共享收藏夹，只用于迁移读取。
pub fn legacy_favorites_path() -> PathBuf {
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
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建收藏夹目录失败：{e}"))?;
    }
    std::fs::write(path, raw).map_err(|e| format!("写入收藏夹失败：{e}"))
}

/// 读取某个游戏的收藏 key（只保留该游戏前缀）。新文件不存在时，从旧版程序目录
/// 的共享 `favorites.json` 按前缀拆分迁移到该游戏的 `KMData/favorites.json`。
pub fn load(game_key: &str, game_path: &str) -> Vec<String> {
    if game_path.trim().is_empty() {
        return Vec::new();
    }
    let prefix = format!("{game_key}:");
    let path = favorites_path(Path::new(game_path));
    if path.is_file() {
        return load_from(&path)
            .into_iter()
            .filter(|k| k.starts_with(&prefix))
            .collect();
    }
    let legacy: Vec<String> = load_from(&legacy_favorites_path())
        .into_iter()
        .filter(|k| k.starts_with(&prefix))
        .collect();
    if !legacy.is_empty() {
        let _ = save_to(&path, &legacy);
    }
    legacy
}

/// 整份写回某个游戏的收藏（只写该游戏前缀的 key）。
pub fn save(game_key: &str, game_path: &str, keys: &[String]) -> Result<(), String> {
    if game_path.trim().is_empty() {
        return Err("尚未设置游戏目录，无法保存收藏".to_string());
    }
    let prefix = format!("{game_key}:");
    let own: Vec<String> = keys
        .iter()
        .filter(|k| k.starts_with(&prefix))
        .cloned()
        .collect();
    save_to(&favorites_path(Path::new(game_path)), &own)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_lives_under_game_kmdata() {
        let game = Path::new("E:\\Games\\Hollow Knight");
        let path = favorites_path(game);
        assert_eq!(path.file_name().unwrap(), "favorites.json");
        assert_eq!(path, paths::km_data_dir(game).join("favorites.json"));
        assert!(!path.starts_with(config::app_root()));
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
    fn each_game_keeps_only_its_own_keys() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let hk_game = std::env::temp_dir().join(format!("km-favorites-hk-{nanos}"));
        let silk_game = std::env::temp_dir().join(format!("km-favorites-silk-{nanos}"));
        let hk_str = hk_game.to_string_lossy().to_string();
        let silk_str = silk_game.to_string_lossy().to_string();
        let keys = vec![
            "silk:Abc-Arb".to_string(),
            "hk:abc".to_string(),
            "hk:name".to_string(),
        ];
        save("hk", &hk_str, &keys).expect("写入空洞骑士收藏应成功");
        save("silk", &silk_str, &keys).expect("写入丝之歌收藏应成功");
        assert_eq!(load("hk", &hk_str), vec!["hk:abc".to_string(), "hk:name".to_string()]);
        assert_eq!(load("silk", &silk_str), vec!["silk:Abc-Arb".to_string()]);
        assert!(favorites_path(&hk_game).is_file());
        assert!(favorites_path(&silk_game).is_file());
        let _ = std::fs::remove_dir_all(&hk_game);
        let _ = std::fs::remove_dir_all(&silk_game);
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
