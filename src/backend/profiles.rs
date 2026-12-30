//! Mod 方案（Profile）：一套独立的 Mod 组合，带名称与描述。
//!
//! 管理器进入后始终处于方案模式：每套方案有自己的独立目录（空洞骑士是
//! `KMProfiles/<方案名>/`，丝之歌是 `KMProfiles/<方案名>/BepInEx/`），游戏读取的
//! `Managed/Mods` 或 `BepInEx` 只是指向当前方案目录的联接；用户停留在哪个已应用
//! 方案上，新装的 Mod 就落到哪个目录。
//!
//! 方案列表永远非空：没有方案记录（首次使用、旧版普通模式、坏文件）时，进入管理器
//! 会自动创建并启用「默认方案」（`DEFAULT_PROFILE_NAME`）接管现有目录，不再走普通模式。
//! 至少保留一个方案，不允许删掉最后一个。
//!
//! 每个游戏的方案元数据统一写在该游戏根目录的 `KMData/profiles.json` 里，
//! 不再放在 KnightModder 程序目录或 `KMProfiles` 方案目录里，这样不同位置的
//! KnightModder 可以共用同一套方案，配置文件也集中在一处。旧版放在
//! `KMProfiles/profiles.json` 或程序目录的 `profiles.json` 会在首次读取时自动
//! 迁移过来。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{config, paths};

/// 进入管理器时自动创建并启用的默认方案名（列表为空时使用）。
pub const DEFAULT_PROFILE_NAME: &str = "默认方案";

/// 一个方案 = 名字 + 描述 + 归属它的 Mod 名列表。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub mods: Vec<String>,
}

impl Profile {
    pub fn new(name: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            mods: Vec::new(),
        }
    }

    /// 当前启用列表是否恰好等于这个方案（顺序无关），用于启动时判定「已应用」。
    pub fn matches(&self, enabled: &[String]) -> bool {
        let mut saved: Vec<&str> = self.mods.iter().map(String::as_str).collect();
        let mut current: Vec<&str> = enabled.iter().map(String::as_str).collect();
        saved.sort_unstable();
        current.sort_unstable();
        saved == current
    }
}

/// 单个游戏的方案元数据（落盘结构）：方案列表 + 当前所在方案 + 已应用方案。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameProfiles {
    #[serde(default)]
    pub profiles: Vec<Profile>,
    #[serde(default)]
    pub current: String,
    #[serde(default)]
    pub applied: String,
}

/// 旧版集中放在程序目录的 `profiles.json` 结构，仅用于一次性迁移读取。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profiles {
    #[serde(default)]
    pub hollow: Vec<Profile>,
    #[serde(default)]
    pub silk: Vec<Profile>,
    #[serde(default)]
    pub hollow_current: String,
    #[serde(default)]
    pub hollow_applied: String,
    #[serde(default)]
    pub silk_current: String,
    #[serde(default)]
    pub silk_applied: String,
}

/// 空洞骑士方案元数据文件：`<游戏目录>/KMData/profiles.json`。
pub fn hollow_profiles_path(game_path: &str) -> PathBuf {
    paths::profiles_meta_file(Path::new(game_path))
}

/// 丝之歌方案元数据文件：`<游戏目录>/KMData/profiles.json`。
pub fn silk_profiles_path(game_path: &str) -> PathBuf {
    paths::profiles_meta_file(Path::new(game_path))
}

/// 上一版位置：`KMProfiles/profiles.json`（空洞骑士在 Managed 下，丝之歌在游戏根）。
pub fn previous_profiles_path(game_path: &str, silk: bool) -> PathBuf {
    if silk {
        paths::silk_profiles_root(Path::new(game_path)).join("profiles.json")
    } else {
        paths::profiles_root(Path::new(game_path)).join("profiles.json")
    }
}

/// 更早版本集中在程序目录的 `profiles.json`，只用于迁移读取。
pub fn legacy_profiles_path() -> PathBuf {
    config::app_root().join("profiles.json")
}

/// 去掉空白名、重复名和重复 Mod。空列表由进入管理器时的默认方案逻辑补齐，
/// 这里不凭空造方案，避免只是读取文件时产生副作用。
fn sanitize_game(mut game: GameProfiles) -> GameProfiles {
    let mut seen_names = std::collections::HashSet::new();
    game.profiles.retain_mut(|profile| {
        profile.name = profile.name.trim().to_string();
        if profile.name.is_empty() || !seen_names.insert(profile.name.clone()) {
            return false;
        }
        profile.description = profile.description.trim().to_string();
        profile
            .mods
            .iter_mut()
            .for_each(|name| *name = name.trim().to_string());
        profile.mods.retain(|name| !name.is_empty());
        profile.mods.sort();
        profile.mods.dedup();
        true
    });

    game.current = valid_name_or_first(&game.profiles, &game.current);
    // applied 为空表示「还没应用过」；指向不存在的方案时同样清空，避免状态栏乱报。
    if !game.applied.is_empty() && !game.profiles.iter().any(|p| p.name == game.applied) {
        game.applied.clear();
    }
    game
}

fn valid_name_or_first(list: &[Profile], current: &str) -> String {
    if list.iter().any(|p| p.name == current) {
        return current.to_string();
    }
    list.first().map(|p| p.name.clone()).unwrap_or_default()
}

/// 一键复制方案时给副本挑一个不重名的名字：在原名字后加「 (副本)」「 (副本 2)」等后缀，
/// 并保证总长度仍不超过 24 个字符。
pub fn unique_copy_name(existing: &[Profile], original: &str) -> String {
    let base: String = original.trim().chars().take(24).collect();
    let base = if base.trim().is_empty() {
        "方案".to_string()
    } else {
        base
    };
    for index in 1..=999usize {
        let suffix = if index == 1 {
            " (副本)".to_string()
        } else {
            format!(" (副本 {index})")
        };
        let keep = 24usize.saturating_sub(suffix.chars().count());
        let stem: String = base.chars().take(keep).collect();
        let candidate = format!("{}{}", stem.trim_end(), suffix);
        if !existing.iter().any(|p| p.name == candidate) {
            return candidate;
        }
    }
    base
}

/// 导入分享码时给新方案挑一个不重名的名字：原名字没被占用就照用；
/// 重名时自动加「(导入)」「(导入 2)」等后缀，并保证总长度仍不超过 24 个字符。
pub fn unique_profile_name(existing: &[Profile], wanted: &str) -> String {
    let base: String = wanted.trim().chars().take(24).collect();
    let base = if base.trim().is_empty() {
        "导入的方案".to_string()
    } else {
        base
    };
    if !existing.iter().any(|p| p.name == base) {
        return base;
    }
    for index in 1..=999usize {
        let suffix = if index == 1 {
            " (导入)".to_string()
        } else {
            format!(" (导入 {index})")
        };
        let keep = 24usize.saturating_sub(suffix.chars().count());
        let stem: String = base.chars().take(keep).collect();
        let candidate = format!("{}{}", stem.trim_end(), suffix);
        if !existing.iter().any(|p| p.name == candidate) {
            return candidate;
        }
    }
    base
}

fn read_text(path: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(path).ok()?;
    Some(raw.trim_start_matches('\u{feff}').to_string())
}

/// 读取旧版文件：可能是上一版的单游戏结构（GameProfiles），也可能是更早的双游戏合并结构（Profiles）。
fn read_legacy_game_profiles(path: &Path, silk: bool) -> Option<GameProfiles> {
    let raw = read_text(path)?;
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
    if value.get("profiles").is_some() {
        return serde_json::from_value::<GameProfiles>(value).ok();
    }
    let p: Profiles = serde_json::from_value(value).ok()?;
    Some(if silk {
        GameProfiles {
            profiles: p.silk,
            current: p.silk_current,
            applied: p.silk_applied,
        }
    } else {
        GameProfiles {
            profiles: p.hollow,
            current: p.hollow_current,
            applied: p.hollow_applied,
        }
    })
}

fn load_game_from(path: &Path, previous: Option<&Path>, legacy: &Path, silk: bool) -> GameProfiles {
    if let Some(raw) = read_text(path) {
        return serde_json::from_str::<GameProfiles>(&raw)
            .map(sanitize_game)
            .unwrap_or_else(|_| sanitize_game(GameProfiles::default()));
    }
    let mut migrated = None;
    if let Some(prev) = previous {
        if let Some(game) = read_legacy_game_profiles(prev, silk) {
            migrated = Some(game);
            // 迁移成功后删掉上一版位置的文件，避免配置文件散落在 KMProfiles 里。
            let _ = std::fs::remove_file(prev);
        }
    }
    if migrated.is_none() {
        migrated = read_legacy_game_profiles(legacy, silk);
    }
    let migrated = migrated.map(sanitize_game).unwrap_or_default();
    if !migrated.profiles.is_empty() {
        let _ = save_game_to(path, &migrated);
    }
    migrated
}

fn save_game_to(path: &Path, game: &GameProfiles) -> Result<(), String> {
    let game = sanitize_game(game.clone());
    let raw = serde_json::to_string_pretty(&game)
        .map_err(|e| format!("序列化模组预设方案失败：{e}"))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建模组预设方案目录失败：{e}"))?;
    }
    let part = path.with_extension("json.part");
    std::fs::write(&part, raw).map_err(|e| format!("写入模组预设方案失败：{e}"))?;
    std::fs::rename(&part, path).map_err(|e| format!("保存模组预设方案失败：{e}"))
}

/// 读取空洞骑士方案（文件在游戏目录 KMData 下，旧文件会自动迁移）。
pub fn load_hollow(game_path: &str) -> GameProfiles {
    if game_path.trim().is_empty() {
        return GameProfiles::default();
    }
    load_game_from(
        &hollow_profiles_path(game_path),
        Some(&previous_profiles_path(game_path, false)),
        &legacy_profiles_path(),
        false,
    )
}

/// 读取丝之歌方案（文件在游戏目录 KMData 下，旧文件会自动迁移）。
pub fn load_silk(game_path: &str) -> GameProfiles {
    if game_path.trim().is_empty() {
        return GameProfiles::default();
    }
    load_game_from(
        &silk_profiles_path(game_path),
        Some(&previous_profiles_path(game_path, true)),
        &legacy_profiles_path(),
        true,
    )
}

/// 整份写回空洞骑士方案；游戏路径为空时跳过（没有落盘位置）。
pub fn save_hollow(game_path: &str, game: &GameProfiles) -> Result<(), String> {
    if game_path.trim().is_empty() {
        return Ok(());
    }
    save_game_to(&hollow_profiles_path(game_path), game)
}

/// 整份写回丝之歌方案；游戏路径为空时跳过（没有落盘位置）。
pub fn save_silk(game_path: &str, game: &GameProfiles) -> Result<(), String> {
    if game_path.trim().is_empty() {
        return Ok(());
    }
    save_game_to(&silk_profiles_path(game_path), game)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!("km-profiles-{tag}-{nanos}"))
    }

    fn temp_path(tag: &str) -> PathBuf {
        temp_dir(tag).join("profiles.json")
    }

    #[test]
    fn paths_live_under_each_games_kmdata() {
        let hk_game = Path::new("E:\\Games\\Hollow Knight");
        let hk = hollow_profiles_path(&hk_game.to_string_lossy());
        assert_eq!(hk.file_name().unwrap(), "profiles.json");
        assert_eq!(hk, paths::km_data_dir(hk_game).join("profiles.json"));

        let silk_game = Path::new("E:\\Games\\Silksong");
        let silk = silk_profiles_path(&silk_game.to_string_lossy());
        assert_eq!(silk.file_name().unwrap(), "profiles.json");
        assert_eq!(silk, paths::km_data_dir(silk_game).join("profiles.json"));

        assert!(!hk.starts_with(config::app_root()));
        assert!(!silk.starts_with(config::app_root()));
    }

    #[test]
    fn previous_kmprofiles_metadata_migrates_into_kmdata() {
        let dir = temp_dir("prev");
        let hk_game = dir.join("hk");
        let silk_game = dir.join("silk");
        let hk_prev = paths::profiles_root(&hk_game).join("profiles.json");
        let silk_prev = paths::silk_profiles_root(&silk_game).join("profiles.json");
        for (path, name) in [(&hk_prev, "FPS 优化"), (&silk_prev, "纯净档")] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let data = GameProfiles {
                profiles: vec![Profile::new(name, "")],
                current: name.into(),
                applied: name.into(),
            };
            std::fs::write(path, serde_json::to_string_pretty(&data).unwrap()).unwrap();
        }

        let hk = load_game_from(
            &paths::profiles_meta_file(&hk_game),
            Some(&previous_profiles_path(&hk_game.to_string_lossy(), false)),
            &dir.join("no-legacy.json"),
            false,
        );
        assert_eq!(hk.profiles[0].name, "FPS 优化");
        assert!(paths::profiles_meta_file(&hk_game).is_file());
        assert!(!hk_prev.exists(), "旧位置文件迁移后应清掉");

        let silk = load_game_from(
            &paths::profiles_meta_file(&silk_game),
            Some(&previous_profiles_path(&silk_game.to_string_lossy(), true)),
            &dir.join("no-legacy.json"),
            true,
        );
        assert_eq!(silk.profiles[0].name, "纯净档");
        assert!(paths::profiles_meta_file(&silk_game).is_file());
        assert!(!silk_prev.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_then_load_roundtrip_cleans_names_and_mods() {
        let path = temp_path("roundtrip");
        let legacy = temp_path("roundtrip-legacy");
        let game = GameProfiles {
            profiles: vec![
                Profile {
                    name: "  FPS 优化  ".into(),
                    description: "  只留帧数优化  ".into(),
                    mods: vec!["B".into(), "A".into(), "A".into(), "  ".into()],
                },
                Profile {
                    name: "".into(),
                    description: String::new(),
                    mods: vec!["X".into()],
                },
            ],
            current: "FPS 优化".into(),
            applied: "FPS 优化".into(),
        };
        save_game_to(&path, &game).expect("写入方案应成功");
        let loaded = load_game_from(&path, None, &legacy, false);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());

        assert_eq!(loaded.profiles.len(), 1, "空名方案应被丢弃");
        assert_eq!(loaded.profiles[0].name, "FPS 优化");
        assert_eq!(loaded.profiles[0].description, "只留帧数优化");
        assert_eq!(
            loaded.profiles[0].mods,
            vec!["A".to_string(), "B".to_string()]
        );
        assert_eq!(loaded.current, "FPS 优化");
        assert_eq!(loaded.applied, "FPS 优化");
    }

    #[test]
    fn corrupt_file_yields_empty_list_for_default_profile_fallback() {
        let dir = temp_dir("bad");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("profiles.json");
        std::fs::write(&path, b"{ not json").unwrap();
        let loaded = load_game_from(&path, None, &dir.join("legacy.json"), false);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(loaded.profiles.is_empty(), "坏文件不应凭空造出方案，由进入时补默认方案");
        assert!(loaded.current.is_empty());
        assert!(loaded.applied.is_empty(), "坏文件不应假装已应用");
    }

    #[test]
    fn empty_profiles_stay_empty_until_enter_creates_default() {
        let loaded = sanitize_game(GameProfiles {
            current: "不存在的方案".into(),
            ..GameProfiles::default()
        });
        assert!(loaded.profiles.is_empty(), "sanitize 不自动补方案，进入管理器时再补默认方案");
        assert!(loaded.current.is_empty());
        assert!(loaded.applied.is_empty());
    }

    #[test]
    fn unknown_applied_is_cleared_but_kept_when_valid() {
        let kept = sanitize_game(GameProfiles {
            profiles: vec![Profile::new("A", ""), Profile::new("B", "")],
            current: "B".into(),
            applied: "A".into(),
        });
        assert_eq!(kept.applied, "A");
        assert_eq!(kept.current, "B");

        let cleared = sanitize_game(GameProfiles {
            profiles: vec![Profile::new("A", "")],
            applied: "已删除".into(),
            ..GameProfiles::default()
        });
        assert!(cleared.applied.is_empty());
    }

    #[test]
    fn legacy_profiles_migrate_into_each_games_kmprofiles() {
        let dir = temp_dir("migrate");
        std::fs::create_dir_all(&dir).unwrap();
        let legacy = dir.join("profiles.json");
        let legacy_data = Profiles {
            hollow: vec![Profile {
                name: "FPS 优化".into(),
                description: "只留帧数优化".into(),
                mods: vec!["A".into()],
            }],
            silk: vec![Profile {
                name: "纯净档".into(),
                description: "不开任何插件".into(),
                mods: vec!["team-a".into()],
            }],
            hollow_current: "FPS 优化".into(),
            hollow_applied: "FPS 优化".into(),
            silk_current: "纯净档".into(),
            silk_applied: "纯净档".into(),
        };
        std::fs::write(&legacy, serde_json::to_string_pretty(&legacy_data).unwrap()).unwrap();

        let hk_path = dir.join("hk/KMData/profiles.json");
        let hk = load_game_from(&hk_path, None, &legacy, false);
        assert_eq!(hk.profiles.len(), 1);
        assert_eq!(hk.profiles[0].name, "FPS 优化");
        assert_eq!(hk.current, "FPS 优化");
        assert!(hk_path.is_file(), "空洞骑士方案应迁移到游戏 KMData 下");
        let saved_hk: GameProfiles =
            serde_json::from_str(&std::fs::read_to_string(&hk_path).unwrap()).unwrap();
        assert_eq!(saved_hk.profiles[0].name, "FPS 优化");

        let silk_path = dir.join("silk/KMData/profiles.json");
        let silk = load_game_from(&silk_path, None, &legacy, true);
        assert_eq!(silk.profiles.len(), 1);
        assert_eq!(silk.profiles[0].name, "纯净档");
        assert!(silk_path.is_file(), "丝之歌方案应迁移到游戏 KMData 下");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn profile_matches_enabled_set_in_any_order() {
        let mut profile = Profile::new("P", "");
        profile.mods = vec!["A".into(), "B".into()];
        assert!(profile.matches(&["B".to_string(), "A".to_string()]));
        assert!(!profile.matches(&["A".to_string()]));
        assert!(!profile.matches(&["A".to_string(), "B".to_string(), "C".to_string()]));
    }

    #[test]
    fn unique_profile_name_avoids_collisions_and_keeps_limit() {
        let existing = vec![Profile::new("通关档", ""), Profile::new("通关档 (导入)", "")];
        assert_eq!(unique_profile_name(&[], "  新档  "), "新档");
        assert_eq!(unique_profile_name(&existing, "通关档"), "通关档 (导入 2)");
        assert_eq!(unique_profile_name(&existing, "其它"), "其它");
        let long = "一二三四五六七八九十一二三四五六七八九十一二三四五";
        assert_eq!(unique_profile_name(&[], long).chars().count(), 24);
        let base: String = long.chars().take(24).collect();
        let occupied = vec![Profile::new(&base, "")];
        let picked = unique_profile_name(&occupied, long);
        assert!(picked.chars().count() <= 24, "导入方案名不能超过 24 字: {picked}");
        assert!(picked.ends_with(" (导入)"));
        assert_eq!(unique_profile_name(&[], "   "), "导入的方案");
    }

    #[test]
    fn unique_copy_name_appends_suffix_and_keeps_limit() {
        let existing = vec![Profile::new("通关档", ""), Profile::new("通关档 (副本)", "")];
        assert_eq!(unique_copy_name(&[], "通关档"), "通关档 (副本)");
        assert_eq!(unique_copy_name(&existing, "通关档"), "通关档 (副本 2)");
        assert_eq!(unique_copy_name(&[], "   "), "方案 (副本)");
        let long = "一二三四五六七八九十一二三四五六七八九十一二三四五";
        let picked = unique_copy_name(&[], long);
        assert!(picked.chars().count() <= 24, "副本方案名不能超过 24 字: {picked}");
        assert!(picked.ends_with(" (副本)"));
    }
}
