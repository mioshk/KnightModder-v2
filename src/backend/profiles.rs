//! Mod 方案（Profile）：一套独立的 Mod 组合，带名称与描述。
//!
//! 与旧版「启用列表快照」不同，方案现在拥有自己的一组 Mod：用户停留在哪个
//! 方案上，新安装的 Mod 就归到哪个方案（见 `state::refresh_mods`）；应用某个
//! 方案时，只有它名下的 Mod 处于启用状态。
//!
//! 独立 `profiles.json`，与 config.json / favorites.json 分离；按游戏分数组，
//! 空洞骑士先接入，丝之歌直接复用同一份结构。文件损坏按「只有默认方案」处理，
//! 不让一次坏文件挡住启动。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::config;

/// 第一次使用（或方案文件损坏）时自动建立的方案名。
pub const DEFAULT_PROFILE_NAME: &str = "默认方案";
/// 默认方案的描述：告诉用户它从哪来、Mod 会落到这里。
pub const DEFAULT_PROFILE_DESC: &str = "自动创建的方案，新安装的 Mod 会归到这里";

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

/// 两款游戏各存一组方案；current = 当前所在方案，applied = 已经落到磁盘的方案。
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

pub fn profiles_path() -> PathBuf {
    config::app_root().join("profiles.json")
}

/// 去掉空白名、重复名和重复 Mod，并保证空洞骑士始终至少有一个方案。
fn sanitize(mut profiles: Profiles) -> Profiles {
    for list in [&mut profiles.hollow, &mut profiles.silk] {
        let mut seen_names = std::collections::HashSet::new();
        list.retain_mut(|profile| {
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
    }

    // 空洞骑士：打开软件就应该有一个「默认方案」可用。
    if profiles.hollow.is_empty() {
        profiles.hollow.push(Profile::new(
            DEFAULT_PROFILE_NAME,
            DEFAULT_PROFILE_DESC,
        ));
    }
    profiles.hollow_current =
        valid_name_or_first(&profiles.hollow, &profiles.hollow_current);
    // applied 为空表示「还没应用过」；指向不存在的方案时同样清空，避免状态栏乱报。
    if !profiles.hollow_applied.is_empty()
        && !profiles.hollow.iter().any(|p| p.name == profiles.hollow_applied)
    {
        profiles.hollow_applied.clear();
    }

    profiles.silk_current = if profiles.silk.is_empty() {
        String::new()
    } else {
        valid_name_or_first(&profiles.silk, &profiles.silk_current)
    };
    if !profiles.silk_applied.is_empty()
        && !profiles.silk.iter().any(|p| p.name == profiles.silk_applied)
    {
        profiles.silk_applied.clear();
    }
    profiles
}

fn valid_name_or_first(list: &[Profile], current: &str) -> String {
    if list.iter().any(|p| p.name == current) {
        return current.to_string();
    }
    list.first().map(|p| p.name.clone()).unwrap_or_default()
}

fn load_from(path: &Path) -> Profiles {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return sanitize(Profiles::default());
    };
    let raw = raw.trim_start_matches('\u{feff}');
    serde_json::from_str::<Profiles>(raw)
        .map(sanitize)
        .unwrap_or_else(|_| sanitize(Profiles::default()))
}

fn save_to(path: &Path, profiles: &Profiles) -> Result<(), String> {
    let profiles = sanitize(profiles.clone());
    let raw = serde_json::to_string_pretty(&profiles)
        .map_err(|e| format!("序列化 Mod 方案失败：{e}"))?;
    let part = path.with_extension("json.part");
    std::fs::write(&part, raw).map_err(|e| format!("写入 Mod 方案失败：{e}"))?;
    std::fs::rename(&part, path).map_err(|e| format!("保存 Mod 方案失败：{e}"))
}

pub fn load() -> Profiles {
    load_from(&profiles_path())
}

/// 整份写回；调用方负责已改好的内存列表。
pub fn save(profiles: &Profiles) -> Result<(), String> {
    save_to(&profiles_path(), profiles)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!("km-profiles-{tag}-{nanos}.json"))
    }

    #[test]
    fn path_lives_next_to_config() {
        assert_eq!(profiles_path().file_name().unwrap(), "profiles.json");
        assert_eq!(profiles_path().parent(), Some(config::app_root().as_path()));
    }

    #[test]
    fn save_then_load_roundtrip_cleans_names_and_mods() {
        let path = temp_path("roundtrip");
        let profiles = Profiles {
            hollow: vec![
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
            silk: vec![Profile {
                name: "纯净档".into(),
                description: "不开任何插件".into(),
                mods: vec!["team-a".into()],
            }],
            hollow_current: "FPS 优化".into(),
            hollow_applied: "FPS 优化".into(),
            silk_current: "纯净档".into(),
            silk_applied: String::new(),
        };
        save_to(&path, &profiles).expect("写入方案应成功");
        let loaded = load_from(&path);
        let _ = std::fs::remove_file(&path);

        assert_eq!(loaded.hollow.len(), 1, "空名方案应被丢弃");
        assert_eq!(loaded.hollow[0].name, "FPS 优化");
        assert_eq!(loaded.hollow[0].description, "只留帧数优化");
        assert_eq!(
            loaded.hollow[0].mods,
            vec!["A".to_string(), "B".to_string()]
        );
        assert_eq!(loaded.hollow_current, "FPS 优化");
        assert_eq!(loaded.hollow_applied, "FPS 优化");
        assert_eq!(loaded.silk[0].name, "纯净档");
    }

    #[test]
    fn corrupt_file_falls_back_to_default_profile() {
        let path = temp_path("bad");
        std::fs::write(&path, b"{ not json").unwrap();
        let loaded = load_from(&path);
        let _ = std::fs::remove_file(&path);
        assert_eq!(loaded.hollow.len(), 1);
        assert_eq!(loaded.hollow[0].name, DEFAULT_PROFILE_NAME);
        assert_eq!(loaded.hollow_current, DEFAULT_PROFILE_NAME);
        assert!(loaded.hollow_applied.is_empty(), "坏文件不应假装已应用");
    }

    #[test]
    fn default_profile_is_created_and_becomes_current() {
        let loaded = sanitize(Profiles {
            hollow_current: "不存在的方案".into(),
            ..Profiles::default()
        });
        assert_eq!(loaded.hollow.len(), 1);
        assert_eq!(loaded.hollow[0].name, DEFAULT_PROFILE_NAME);
        assert_eq!(loaded.hollow_current, DEFAULT_PROFILE_NAME);
        assert!(loaded.silk.is_empty(), "丝之歌暂不自动建默认方案");
        assert!(loaded.silk_current.is_empty());
    }

    #[test]
    fn unknown_applied_is_cleared_but_kept_when_valid() {
        let kept = sanitize(Profiles {
            hollow: vec![Profile::new("A", ""), Profile::new("B", "")],
            hollow_current: "B".into(),
            hollow_applied: "A".into(),
            ..Profiles::default()
        });
        assert_eq!(kept.hollow_applied, "A");
        assert_eq!(kept.hollow_current, "B");

        let cleared = sanitize(Profiles {
            hollow: vec![Profile::new("A", "")],
            hollow_applied: "已删除".into(),
            ..Profiles::default()
        });
        assert!(cleared.hollow_applied.is_empty());
    }

    #[test]
    fn profile_matches_enabled_set_in_any_order() {
        let mut profile = Profile::new("P", "");
        profile.mods = vec!["A".into(), "B".into()];
        assert!(profile.matches(&["B".to_string(), "A".to_string()]));
        assert!(!profile.matches(&["A".to_string()]));
        assert!(!profile.matches(&["A".to_string(), "B".to_string(), "C".to_string()]));
    }
}
