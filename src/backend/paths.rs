//! 游戏目录内的固定路径，以及随软件分发的内置资源定位。

use std::path::{Path, PathBuf};

/// 统一成 Windows 原生写法：正斜杠转反斜杠、盘符大写、盘符后补反斜杠。
pub fn normalize(path: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
    let mut out: Vec<char> = path.replace('/', "\\").chars().collect();
    if out.len() >= 2 && out[1] == ':' {
        out[0] = out[0].to_ascii_uppercase();
        if out.len() == 2 || out[2] != '\\' {
            out.insert(2, '\\');
        }
    }
    out.into_iter().collect()
}

/// 按磁盘上的真实名称还原路径大小写（Windows 不区分大小写，注册表/配置里常是小写）。
/// 已存在的层级读取目录里的真实名字，尚未创建的部分保留原有写法；盘符始终转为大写。
pub fn real_case(path: &str) -> String {
    let normalized = path.replace('/', "\\");
    let mut out = String::new();
    let mut rest: &str = &normalized;
    if rest.len() >= 2 && rest.as_bytes()[0].is_ascii_alphabetic() && rest.as_bytes()[1] == b':' {
        out.push(rest.as_bytes()[0].to_ascii_uppercase() as char);
        out.push(':');
        rest = &rest[2..];
        if let Some(stripped) = rest.strip_prefix('\\') {
            out.push('\\');
            rest = stripped;
        }
    } else if let Some(stripped) = rest.strip_prefix("\\\\") {
        out.push_str("\\\\");
        rest = stripped;
    }
    for part in rest.split('\\').filter(|p| !p.is_empty()) {
        let parent = if out.is_empty() {
            ".".to_string()
        } else {
            out.clone()
        };
        let actual = std::fs::read_dir(&parent).ok().and_then(|entries| {
            entries.flatten().find_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                name.eq_ignore_ascii_case(part).then_some(name)
            })
        });
        let chosen = actual.unwrap_or_else(|| part.to_string());
        if !out.is_empty() && !out.ends_with('\\') {
            out.push('\\');
        }
        out.push_str(&chosen);
    }
    if out.is_empty() {
        path.to_string()
    } else {
        out
    }
}

/// 去掉末尾分隔符，用于比较两个目录是否同一个。
fn trim_tail(path: &str) -> &str {
    let p = path.trim_end_matches(['\\', '/']);
    if p.is_empty() {
        path
    } else {
        p
    }
}

/// Windows 路径大小写不敏感比较。
pub fn same_path(a: &str, b: &str) -> bool {
    normalize(trim_tail(a)).to_lowercase() == normalize(trim_tail(b)).to_lowercase()
}

fn normalized_name(name: &str) -> String {
    name.chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_lowercase())
        .collect()
}

/// 真正的 Unity 数据目录必须至少有一个标志性文件；只有空 Managed 的诱饵目录不算。
fn looks_like_unity_data_dir(path: &Path) -> bool {
    path.join("globalgamemanagers").is_file()
        || path.join("Managed").join("Assembly-CSharp.dll").is_file()
}

/// `.data` 目录：Steam 版叫 `hollow_knight_Data`，GOG 版叫 `Hollow Knight_Data`。
/// 优先选真正包含游戏数据的目录：之前误建的空 `hollow_knight_Data` 不能再抢占
/// GOG 的 `Hollow Knight_Data`，否则版本校验会去空目录找 globalgamemanagers。
pub fn data_dir(game: &Path) -> PathBuf {
    let standard = game.join("hollow_knight_Data");
    let alt = game.join("Hollow Knight_Data");
    let mut candidates: Vec<PathBuf> = Vec::new();
    for path in [standard.clone(), alt.clone()] {
        if path.is_dir() && !candidates.iter().any(|p| p == &path) {
            candidates.push(path);
        }
    }
    if let Ok(entries) = std::fs::read_dir(game) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if normalized_name(&name) == "hollowknightdata"
                && !candidates.iter().any(|p| p == &path)
            {
                candidates.push(path);
            }
        }
    }
    if let Some(real) = candidates.iter().find(|p| looks_like_unity_data_dir(p)) {
        return real.clone();
    }
    if let Some(first) = candidates.first() {
        return first.clone();
    }
    standard
}

pub fn managed_dir(game: &Path) -> PathBuf {
    data_dir(game).join("Managed")
}

pub fn mods_dir(game: &Path) -> PathBuf {
    managed_dir(game).join("Mods")
}

/// 预设方案目录根：每套方案一个真实的 Mods 目录，切换时让 `Mods` 指向其中一套。
pub fn profiles_root(game: &Path) -> PathBuf {
    managed_dir(game).join("KMProfiles")
}

/// 方案名 → 合法目录名：Windows 非法字符换 `_`，去掉结尾的空格和点。
pub fn profile_dir_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if (c as u32) < 0x20 => '_',
            c => c,
        })
        .collect();
    let trimmed = cleaned.trim_end_matches([' ', '.']);
    if trimmed.is_empty() {
        "profile".to_string()
    } else {
        trimmed.to_string()
    }
}

/// 某个方案的独立目录。
pub fn profile_dir(game: &Path, name: &str) -> PathBuf {
    profiles_root(game).join(profile_dir_name(name))
}

/// 丝之歌方案根目录：放在游戏根目录，卸载 BepInEx 框架时不会被一起删掉。
pub fn silk_profiles_root(game: &Path) -> PathBuf {
    game.join("KMProfiles")
}

/// 丝之歌某个方案的独立目录：像 r2modman 的配置档一样，里面放整套 BepInEx 和根目录加载器文件。
pub fn silk_profile_dir(game: &Path, name: &str) -> PathBuf {
    silk_profiles_root(game).join(profile_dir_name(name))
}

/// 丝之歌某个方案自己的完整 BepInEx 目录（core / config / plugins / patchers 等都在里面）。
pub fn silk_profile_bepinex_dir(game: &Path, name: &str) -> PathBuf {
    silk_profile_dir(game, name).join("BepInEx")
}

/// 丝之歌某个方案自己的插件目录。
pub fn silk_profile_plugins_dir(game: &Path, name: &str) -> PathBuf {
    silk_profile_bepinex_dir(game, name).join("plugins")
}

/// 丝之歌游戏根目录的 BepInEx 目录；方案模式下它是指向当前方案 `BepInEx` 的目录联接。
pub fn silk_bepinex_dir(game: &Path) -> PathBuf {
    game.join("BepInEx")
}

/// 丝之歌实际被 BepInEx 加载的插件目录；方案模式下经由 `BepInEx` 联接落到当前方案里。
pub fn silk_plugins_dir(game: &Path) -> PathBuf {
    silk_bepinex_dir(game).join("plugins")
}

pub fn disabled_dir(game: &Path) -> PathBuf {
    mods_dir(game).join("Disabled")
}

/// 游戏目录下的 KnightModder 配置文件夹：除 config.json 外，所有配置文件都集中放这里。
pub fn km_data_dir(game: &Path) -> PathBuf {
    game.join("KMData")
}

/// 方案元数据文件：`<游戏目录>/KMData/profiles.json`。
pub fn profiles_meta_file(game: &Path) -> PathBuf {
    km_data_dir(game).join("profiles.json")
}

/// 收藏夹文件：`<游戏目录>/KMData/favorites.json`。
pub fn favorites_file(game: &Path) -> PathBuf {
    km_data_dir(game).join("favorites.json")
}

/// 空洞骑士安装记录：保持老路径 `<游戏目录>/hollow_knight_Data/Managed/Mods/.metadata.json`。
pub fn metadata_file(game: &Path) -> PathBuf {
    mods_dir(game).join(".metadata.json")
}

/// 本地模组笔记：与安装元数据分开，避免一键安装覆盖笔记或把手动 Mod 误判为一键安装。
pub fn notes_file(game: &Path) -> PathBuf {
    km_data_dir(game).join(".notes.json")
}

/// 丝之歌安装记录：保持老路径 `<游戏目录>/BepInEx/.km-thunderstore.json`。
/// 方案模式下 `BepInEx` 是指向当前方案的联接，记录自然落在当前方案的 `BepInEx` 内。
pub fn thunderstore_meta_file(game: &Path) -> PathBuf {
    silk_bepinex_dir(game).join(".km-thunderstore.json")
}

/// 丝之歌某个方案自己的安装记录：`<方案目录>/BepInEx/.km-thunderstore.json`。
pub fn thunderstore_profile_meta_file(profile_dir: &Path) -> PathBuf {
    profile_dir.join("BepInEx").join(".km-thunderstore.json")
}

fn move_file_if_missing(src: &Path, dst: &Path) {
    if !src.is_file() || dst.exists() {
        return;
    }
    if let Some(parent) = dst.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if std::fs::rename(src, dst).is_err() && std::fs::copy(src, dst).is_ok() {
        let _ = std::fs::remove_file(src);
    }
}

/// 启动时把旧版散落在 Mods / KMProfiles 里的配置文件搬进游戏目录 `KMData`。
/// 只搬旧位置还在、新位置还没有的文件，可重复调用。
pub fn migrate_game_data_files(game: &Path) {
    if game.as_os_str().is_empty() {
        return;
    }
    let mods = mods_dir(game);
    move_file_if_missing(&mods.join(".notes.json"), &notes_file(game));

    // 旧版方案元数据：空洞骑士在 Managed/KMProfiles，丝之歌在游戏根 KMProfiles。
    move_file_if_missing(
        &profiles_root(game).join("profiles.json"),
        &profiles_meta_file(game),
    );
    move_file_if_missing(
        &silk_profiles_root(game).join("profiles.json"),
        &profiles_meta_file(game),
    );

    // 空洞骑士方案模式下 Mods 是指向当前方案的联接，旧笔记可能还留在某个方案目录里。
    for root in [profiles_root(game), silk_profiles_root(game)] {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            move_file_if_missing(&dir.join(".notes.json"), &notes_file(game));
        }
    }

    // 安装记录保持老路径（空洞骑士 Mods/.metadata.json，丝之歌 BepInEx/.km-thunderstore.json）：
    // 若上一版曾把它们集中搬进 KMData，这里搬回老位置。
    let old_meta = mods.join(".metadata.json");
    let moved_meta = km_data_dir(game).join(".metadata.json");
    if !old_meta.is_file() && moved_meta.is_file() {
        move_file_if_missing(&moved_meta, &old_meta);
    }
    if let Ok(entries) = std::fs::read_dir(silk_profiles_root(game)) {
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let Some(name) = dir.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let old = km_data_dir(game).join(format!("thunderstore-{name}.json"));
            move_file_if_missing(&old, &thunderstore_profile_meta_file(&dir));
        }
    }
    let old_plain = km_data_dir(game).join("thunderstore.json");
    let plain_meta = thunderstore_meta_file(game);
    if !plain_meta.is_file() && old_plain.is_file() {
        move_file_if_missing(&old_plain, &plain_meta);
    }
}

/// 游戏主程序：Steam 版是 `hollow_knight.exe`，GOG 版是 `Hollow Knight.exe`（带空格）。
/// 按大小写/空格/下划线不敏感匹配，找不到时退回标准名。
pub fn game_exe(game: &Path) -> PathBuf {
    for name in ["hollow_knight.exe", "Hollow Knight.exe"] {
        let candidate = game.join(name);
        if candidate.is_file() {
            return candidate;
        }
    }
    if let Ok(entries) = std::fs::read_dir(game) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let is_exe = path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
            if !is_exe {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            // 只认空洞骑士主程序，排除 Hollow Knight Silksong.exe 等。
            if normalized_name(stem) == "hollowknight" {
                return path;
            }
        }
    }
    game.join("hollow_knight.exe")
}

/// 随软件打包的内置资源（内置 API 包、1.5.78 原版 dll）。
/// 开发时在仓库 `assets/builtin/`；onedir 打包后在 `_internal/assets/builtin/`。
pub fn builtin(name: &str) -> Option<PathBuf> {
    let root = crate::backend::config::app_root();
    let candidates = [
        root.join("assets").join("builtin").join(name),
        root.join("_internal").join("assets").join("builtin").join(name),
    ];
    candidates.into_iter().find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_game(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "km-paths-{tag}-{}-{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn finds_gog_hollow_knight_exe_and_data_dir() {
        let root = temp_game("gog");
        std::fs::create_dir_all(root.join("Hollow Knight_Data/Managed")).unwrap();
        std::fs::write(root.join("Hollow Knight.exe"), b"exe").unwrap();
        assert_eq!(game_exe(&root), root.join("Hollow Knight.exe"));
        assert_eq!(data_dir(&root), root.join("Hollow Knight_Data"));
        assert_eq!(managed_dir(&root), root.join("Hollow Knight_Data/Managed"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ignores_stray_empty_data_dir_when_gog_data_exists() {
        let root = temp_game("gog-decoy");
        std::fs::create_dir_all(root.join("Hollow Knight_Data/Managed")).unwrap();
        std::fs::write(root.join("Hollow Knight_Data/globalgamemanagers"), b"data").unwrap();
        // 之前误建的空 hollow_knight_Data 只有 Managed/Mods，不能抢占 GOG 的真实数据目录。
        std::fs::create_dir_all(root.join("hollow_knight_Data/Managed/Mods")).unwrap();
        std::fs::write(root.join("Hollow Knight.exe"), b"exe").unwrap();
        assert_eq!(data_dir(&root), root.join("Hollow Knight_Data"));
        assert_eq!(managed_dir(&root), root.join("Hollow Knight_Data/Managed"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn real_case_restores_disk_casing_and_uppercases_drive() {
        let base = temp_game("case");
        let dir = base.join("Programs").join("Steam");
        std::fs::create_dir_all(&dir).unwrap();
        let lower = base.join("programs").join("steam");
        let resolved = real_case(&lower.to_string_lossy());
        let resolved = Path::new(&resolved);
        assert_eq!(resolved.file_name().and_then(|n| n.to_str()), Some("Steam"));
        assert_eq!(
            resolved
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str()),
            Some("Programs")
        );
        let missing = lower.join("KnightModderInstances").join("HollowKnight");
        let resolved_missing = real_case(&missing.to_string_lossy());
        assert!(resolved_missing.ends_with("KnightModderInstances\\HollowKnight"));
        assert!(real_case(r"d:\nonexistent-km-test-dir").starts_with(r"D:\"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn prefers_steam_names_when_present() {
        let root = temp_game("steam");
        std::fs::create_dir_all(root.join("hollow_knight_Data")).unwrap();
        std::fs::write(root.join("hollow_knight.exe"), b"exe").unwrap();
        assert_eq!(game_exe(&root), root.join("hollow_knight.exe"));
        assert_eq!(data_dir(&root), root.join("hollow_knight_Data"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
