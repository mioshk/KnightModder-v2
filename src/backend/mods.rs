//! 本地 Mod 的扫描与启停 / 删除。
//!
//! 目录约定与 Modding API 一致：
//!   `Managed/Mods/<名字>/`（或散装 `<名字>.dll`）= 已启用
//!   `Managed/Mods/Disabled/<名字>/`               = 已停用
//! 停用就是移动目录/文件，不做任何压缩或重命名。

use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// 并发安装多个 Mod 时，安装元数据是 read-modify-write 的共享文件，必须串行写。
static RECORD_LOCK: Mutex<()> = Mutex::new(());

use serde_json::Value;

use crate::backend::fsutil;
use crate::backend::paths::{disabled_dir, metadata_file, mods_dir};
use crate::backend::{Msg, Reporter};

/// 本地 Mod 的来源：只有软件从在线目录一键安装才会写元数据，其余都算手动安装。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModSource {
    OneClick,
    Manual,
}

#[derive(Clone, Debug)]
pub struct LocalMod {
    pub name: String,
    pub enabled: bool,
    /// 新规则下每个 Mod 都必须是一个子文件夹，这里恒为 true。
    pub is_dir: bool,
    pub version: String,
    pub source: ModSource,
}

/// 本地模组列表的只读指纹快照：只保留界面会展示的字段，供实时刷新比较使用。
pub fn local_snapshot(game_path: &str) -> Vec<(String, bool, String, ModSource)> {
    scan(game_path)
        .into_iter()
        .map(|mod_| (mod_.name, mod_.enabled, mod_.version, mod_.source))
        .collect()
}

/// 扫描 Mods 与 Mods/Disabled。
/// 只有 `<base>/<Mod名>/*.dll` 才算一个 Mod：根目录下的 dll 和更深层的 dll 都不生效。
pub fn scan(game_path: &str) -> Vec<LocalMod> {
    if game_path.trim().is_empty() {
        return Vec::new();
    }
    let root = Path::new(game_path);
    let mut mods = Vec::new();
    collect(&mods_dir(root), true, &mut mods);
    collect(&disabled_dir(root), false, &mut mods);

    let versions = read_metadata(root);
    for entry in &mut mods {
        entry.version = lookup_version(&versions, &entry.name);
        entry.source = lookup_source(&versions, &entry.name);
    }

    mods.sort_by(|a, b| {
        b.enabled
            .cmp(&a.enabled)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    mods
}

fn collect(dir: &Path, enabled: bool, out: &mut Vec<LocalMod>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name.eq_ignore_ascii_case("disabled") {
            continue;
        }
        let path = entry.path();
        if !path.is_dir() || !has_direct_dll(&path) {
            continue;
        }
        out.push(LocalMod {
            name,
            enabled,
            is_dir: true,
            version: String::new(),
            source: ModSource::Manual,
        });
    }
}

fn has_direct_dll(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let path = entry.path();
        path.is_file()
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| ext.eq_ignore_ascii_case("dll"))
                .unwrap_or(false)
    })
}

fn read_metadata(root: &Path) -> serde_json::Map<String, Value> {
    std::fs::read_to_string(metadata_file(root))
        .ok()
        .map(|raw| raw.trim_start_matches('\u{feff}').to_string())
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn lookup_version(metadata: &serde_json::Map<String, Value>, name: &str) -> String {
    if let Some(found) = metadata
        .get(name)
        .and_then(|v| v.get("version"))
        .and_then(|v| v.as_str())
    {
        return found.to_string();
    }
    // 兜底：大小写/空格不同的同一个 Mod
    let key = normalize_key(name);
    metadata
        .iter()
        .find(|(k, _)| normalize_key(k) == key)
        .and_then(|(_, v)| v.get("version"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_default()
}

fn lookup_source(metadata: &serde_json::Map<String, Value>, name: &str) -> ModSource {
    let key = normalize_key(name);
    if metadata.contains_key(name)
        || metadata.keys().any(|existing| normalize_key(existing) == key)
    {
        ModSource::OneClick
    } else {
        ModSource::Manual
    }
}

fn normalize_key(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// 启用 / 停用：把目录或 dll 在 Mods 与 Mods/Disabled 之间移动。
pub fn set_enabled(game_path: &str, name: &str, enabled: bool) -> Result<(), String> {
    let root = Path::new(game_path);
    let mods = mods_dir(root);
    let disabled = disabled_dir(root);

    let (from_dir, to_dir) = if enabled { (&disabled, &mods) } else { (&mods, &disabled) };
    let file_name = if mods.join(name).is_dir() || disabled.join(name).is_dir() {
        name.to_string()
    } else {
        format!("{name}.dll")
    };

    let from = from_dir.join(&file_name);
    let to = to_dir.join(&file_name);
    if !from.exists() {
        // 目标位置已经有它就是已经处于该状态
        if to.exists() {
            return Ok(());
        }
        return Err(format!("未找到 {name}（可能已被移动或删除）"));
    }

    if !to_dir.is_dir() {
        std::fs::create_dir_all(to_dir).map_err(|e| format!("创建目录失败：{e}"))?;
    }
    if to.exists() {
        fsutil::remove_path(&to)?;
    }
    fsutil::move_path(&from, &to).map_err(|e| format!("移动失败（文件被占用或没有权限）：{e}"))
}

/// 永久删除（Mods 与 Mods/Disabled 两处都删），并清掉元数据。
pub fn remove(game_path: &str, name: &str) -> Result<(), String> {
    let root = Path::new(game_path);
    let mut deleted = false;

    for base in [mods_dir(root), disabled_dir(root)] {
        for candidate in [base.join(name), base.join(format!("{name}.dll"))] {
            if candidate.exists() {
                fsutil::remove_path(&candidate)?;
                deleted = true;
            }
        }
    }

    if !deleted {
        return Err(format!("未找到 {name}"));
    }
    forget_metadata(root, name);
    Ok(())
}




fn forget_metadata(root: &Path, name: &str) {
    let file = metadata_file(root);
    let Ok(raw) = std::fs::read_to_string(&file) else {
        return;
    };
    let Ok(mut value) = serde_json::from_str::<Value>(raw.trim_start_matches('\u{feff}')) else {
        return;
    };
    if let Some(map) = value.as_object_mut() {
        map.remove(name);
        if let Ok(text) = serde_json::to_string_pretty(&value) {
            let _ = std::fs::write(&file, text);
        }
    }
}

/// 在线安装完成后写一条元数据（版本 + 包 sha256），本地列表和「已安装/待更新」都靠它。
pub fn record_install(
    game_path: &str,
    name: &str,
    version: &str,
    sha256: &str,
    repository: &str,
) {
    let _guard = RECORD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = Path::new(game_path);
    let file = metadata_file(root);
    let mut map = read_metadata(root);
    map.insert(
        name.to_string(),
        serde_json::json!({
            "package_sha256": sha256.to_uppercase(),
            "version": version,
            "install_time": crate::backend::now_hms(),
            "repository": repository,
        }),
    );
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string_pretty(&Value::Object(map)) {
        let _ = std::fs::write(&file, text);
    }
}

/// 从本地文件安装 Mod：zip 解压到 `Mods/<文件名>/`，单个 dll 放进 `Mods/<文件名>/`。
/// 与 Python 版 install_mods 的行为一致（每个 Mod 一个目录，便于启停时整目录移动）。
pub fn install_files(
    game_path: &str,
    files: &[PathBuf],
    report: Reporter<'_>,
) -> Result<usize, String> {
    if files.is_empty() {
        return Ok(0);
    }
    let mods = mods_dir(Path::new(game_path));
    std::fs::create_dir_all(&mods).map_err(|e| format!("创建 Mods 目录失败：{e}"))?;

    let mut installed = 0usize;
    for file in files {
        let Some(stem) = file.file_stem().map(|s| s.to_string_lossy().to_string()) else {
            continue;
        };
        let ext = file
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let dest = mods.join(&stem);

        let result = match ext.as_str() {
            "zip" => {
                std::fs::create_dir_all(&dest)
                    .map_err(|e| format!("创建目录失败：{e}"))
                    .and_then(|_| fsutil::unzip_to(file, &dest))
            }
            "dll" => std::fs::create_dir_all(&dest)
                .map_err(|e| format!("创建目录失败：{e}"))
                .and_then(|_| {
                    let name = file.file_name().unwrap_or_default();
                    std::fs::copy(file, dest.join(name))
                        .map(|_| ())
                        .map_err(|e| format!("复制失败：{e}"))
                }),
            _ => std::fs::copy(file, mods.join(file.file_name().unwrap_or_default()))
                .map(|_| ())
                .map_err(|e| format!("复制失败：{e}")),
        };

        match result {
            Ok(()) => {
                installed += 1;
                report(Msg::success(format!("已安装 {stem}")));
            }
            Err(e) => report(Msg::error(format!("{stem} 安装失败：{e}"))),
        }
    }
    Ok(installed)
}

/// Mod 的落地位置：目录（`Mods/<名>/`）或散装 dll，启用/停用两处都找。
pub fn mod_path(game_path: &str, name: &str) -> Option<PathBuf> {
    let root = Path::new(game_path);
    for base in [mods_dir(root), disabled_dir(root)] {
        let dir = base.join(name);
        if dir.is_dir() {
            return Some(dir);
        }
        let dll = base.join(format!("{name}.dll"));
        if dll.is_file() {
            return Some(dll);
        }
    }
    // 名字带空格/符号差异时再走一遍归一化匹配
    let key = normalize_key(name);
    for base in [mods_dir(root), disabled_dir(root)] {
        let Ok(entries) = std::fs::read_dir(&base) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            if normalize_key(&stem) == key {
                return Some(path);
            }
        }
    }
    None
}

/// 元数据里登记过的版本 / 包哈希 / 安装时间 / 仓库地址。
pub fn metadata_for(game_path: &str, name: &str) -> Option<(String, String, String, String)> {
    let map = read_metadata(Path::new(game_path));
    let entry = map.get(name)?;
    Some((
        entry.get("version").and_then(Value::as_str).unwrap_or("").to_string(),
        entry
            .get("package_sha256")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        entry
            .get("install_time")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        entry
            .get("repository")
            .or_else(|| entry.get("Repository"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    ))
}

/// Unity 的持久化目录：Mod 的 `*.GlobalSettings.json` 都写在这里，与 ModLog.txt 同级。
pub fn settings_dir() -> PathBuf {
    let profile = std::env::var("USERPROFILE").unwrap_or_default();
    Path::new(&profile)
        .join("AppData")
        .join("LocalLow")
        .join("Team Cherry")
        .join("Hollow Knight")
}

/// 设置文件名候选：Mod 显示名与文件名常不一致（ItemChanger → ItemChangerMod、
/// Randomizer 4 → RandomizerMod），按「原名 / 加 Mod / 去尾部版本号 / 去空格」逐一试。
fn config_stems(name: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let base = name.trim();
    if base.is_empty() {
        return out;
    }
    let mut push = |value: String| {
        if !value.is_empty() && !out.iter().any(|v| *v == value) {
            out.push(value);
        }
    };
    push(base.to_string());
    push(format!("{base}Mod"));
    if base.to_lowercase().ends_with("mod") && base.len() > 3 {
        push(base[..base.len() - 3].to_string());
    }
    let stripped: String = base
        .chars()
        .rev()
        .skip_while(|c| c.is_whitespace() || c.is_numeric() || matches!(c, '.' | '_' | '-'))
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    if !stripped.is_empty() && stripped != base {
        push(stripped.clone());
        push(format!("{stripped}Mod"));
    }
    let no_space = base.replace(' ', "");
    if no_space != base {
        push(no_space.clone());
        push(format!("{no_space}Mod"));
    }
    out
}

/// 找 Mod 的配置文件（`<名>.GlobalSettings.json` 优先，其次 Mod 目录里的 json）。
/// 与 Lumafly / Python 版同一套匹配顺序。
pub fn find_config_file(game_path: &str, name: &str) -> Option<PathBuf> {
    let stems = config_stems(name);

    // 1) 持久化目录里的 *.GlobalSettings.json
    let settings = settings_dir();
    if settings.is_dir() {
        let mut files: Vec<(String, PathBuf)> = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&settings) {
            for entry in entries.flatten() {
                let path = entry.path();
                let file_name = path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                if !file_name.to_lowercase().ends_with(".globalsettings.json") {
                    continue;
                }
                let stem = file_name.trim_end_matches(".GlobalSettings.json")
                    .trim_end_matches(".globalsettings.json")
                    .to_string();
                files.push((stem, path));
            }
        }
        for wanted in &stems {
            // 先精确，再忽略大小写，最后归一化
            if let Some((_, path)) = files.iter().find(|(stem, _)| stem == wanted) {
                return Some(path.clone());
            }
            if let Some((_, path)) = files
                .iter()
                .find(|(stem, _)| stem.to_lowercase() == wanted.to_lowercase())
            {
                return Some(path.clone());
            }
            if let Some((_, path)) = files
                .iter()
                .find(|(stem, _)| normalize_key(stem) == normalize_key(wanted))
            {
                return Some(path.clone());
            }
        }
    }

    // 2) 兜底：Mod 安装目录里的 json（只有一个 .json 时才认，避免打开无关资源）
    let dir = mod_path(game_path, name).filter(|p| p.is_dir());
    let Some(dir) = dir else {
        return None;
    };
    for candidate in [
        format!("{name}.GlobalSettings.json"),
        format!("{name}.json"),
        "GlobalSettings.json".to_string(),
        "Settings.json".to_string(),
        "settings.json".to_string(),
        "Config.json".to_string(),
        "config.json".to_string(),
    ] {
        let path = dir.join(&candidate);
        if path.is_file() {
            return Some(path);
        }
    }
    let mut found: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let file_name = path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            if file_name.starts_with('.') {
                continue;
            }
            if file_name.to_lowercase().ends_with(".json") {
                found.push(path);
            }
        }
    }
    if found.len() == 1 {
        return found.pop();
    }
    None
}

/// Mod 目录里的说明文件。
pub fn find_readme(game_path: &str, name: &str) -> Option<PathBuf> {
    let dir = mod_path(game_path, name)?;
    let dir = if dir.is_dir() { dir } else { dir.parent()?.to_path_buf() };
    let entries = std::fs::read_dir(&dir).ok()?;
    for entry in entries.flatten() {
        let file_name = entry.file_name().to_string_lossy().to_string();
        let lower = file_name.to_lowercase();
        if lower.starts_with("readme") && (lower.ends_with(".md") || lower.ends_with(".txt")) {
            return Some(entry.path());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "km-hk-mods-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn scan_only_accepts_dll_directly_inside_mod_folder() {
        let root = temp_root("layers");
        let mods = mods_dir(&root);
        let disabled = disabled_dir(&root);
        std::fs::create_dir_all(mods.join("Good")).unwrap();
        std::fs::write(mods.join("Good").join("main.dll"), b"dll").unwrap();
        std::fs::write(mods.join("RootLevel.dll"), b"dll").unwrap();
        std::fs::create_dir_all(mods.join("Deep").join("nested")).unwrap();
        std::fs::write(mods.join("Deep").join("nested").join("deep.dll"), b"dll").unwrap();
        std::fs::create_dir_all(mods.join("NoDll")).unwrap();
        std::fs::write(mods.join("NoDll").join("readme.txt"), b"txt").unwrap();
        std::fs::create_dir_all(disabled.join("Old")).unwrap();
        std::fs::write(disabled.join("Old").join("old.dll"), b"dll").unwrap();

        let list = scan(root.to_str().unwrap());
        let actual: Vec<(&str, bool)> = list
            .iter()
            .map(|mod_| (mod_.name.as_str(), mod_.enabled))
            .collect();
        assert_eq!(actual, vec![("Good", true), ("Old", false)]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scan_marks_one_click_only_for_recorded_mods() {
        let root = temp_root("source");
        let mods = mods_dir(&root);
        std::fs::create_dir_all(mods.join("Online")).unwrap();
        std::fs::write(mods.join("Online").join("online.dll"), b"dll").unwrap();
        std::fs::create_dir_all(mods.join("Manual")).unwrap();
        std::fs::write(mods.join("Manual").join("manual.dll"), b"dll").unwrap();
        std::fs::write(
            metadata_file(&root),
            r#"{"Online":{"version":"2.0.0","package_sha256":"ABC"}}"#,
        )
        .unwrap();

        let list = scan(root.to_str().unwrap());
        let online = list.iter().find(|mod_| mod_.name == "Online").unwrap();
        assert_eq!(online.source, ModSource::OneClick);
        assert_eq!(online.version, "2.0.0");
        let manual = list.iter().find(|mod_| mod_.name == "Manual").unwrap();
        assert_eq!(manual.source, ModSource::Manual);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn manual_file_install_does_not_write_one_click_metadata() {
        let src = include_str!("mods.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let start = code.find("pub fn install_files(").unwrap();
        let end = start + code[start..]
            .find("/// Mod 的落地位置")
            .unwrap_or(code.len() - start);
        assert!(!code[start..end].contains("record_install"));
    }

    #[test]
    fn local_rows_show_both_install_sources() {
        let src = include_str!("../pages/local.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        assert!(code.contains("common::source_badge("));

        let common = include_str!("../pages/local_common.rs");
        let common = common.split("#[cfg(test)]").next().unwrap_or(common);
        assert!(common.contains("\"一键安装\""));
        assert!(common.contains("\"手动安装\""));
    }
}
