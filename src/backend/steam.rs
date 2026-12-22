//! Steam / GOG 安装位置探测。
//!
//! 只用来做两件事：
//!   1. 「自动检测」按钮：按主程序文件找出机器上所有《空洞骑士》/《丝之歌》目录；
//!   2. 判断用户选的目录是不是 Steam 官方安装位 —— 只有官方位才应该走
//!      `steam://` 启动，自定义副本必须直启用户指定的 exe。

use std::path::{Path, PathBuf};

use crate::backend::paths::{game_exe, normalize, real_case, same_path};

pub const STEAM_APPID: &str = "367520";

/// HKLM 下 Steam 的安装根目录。
pub fn steam_root() -> Option<PathBuf> {
    if let Ok(key) = windows_registry::CURRENT_USER.open(r"SOFTWARE\Valve\Steam") {
        if let Ok(path) = key.get_string("SteamPath") {
            let path = PathBuf::from(real_case(&path));
            if path.is_dir() {
                return Some(path);
            }
        }
    }
    let mut candidates = Vec::new();
    if let Ok(pf86) = std::env::var("ProgramFiles(x86)") {
        candidates.push(PathBuf::from(pf86).join("Steam"));
    }
    if let Ok(pf) = std::env::var("ProgramFiles") {
        candidates.push(PathBuf::from(pf).join("Steam"));
    }
    candidates
        .into_iter()
        .map(|p| PathBuf::from(real_case(&p.to_string_lossy())))
        .find(|p| p.is_dir())
}

/// 所有 Steam 库（首个是 Steam 根目录自己）。
fn steam_libraries(root: &Path) -> Vec<PathBuf> {
    let mut libraries = vec![root.to_path_buf()];
    let vdf = root.join("steamapps").join("libraryfolders.vdf");
    let Ok(text) = std::fs::read_to_string(&vdf) else {
        return libraries;
    };
    for line in text.lines() {
        let line = line.trim();
        if !line.starts_with("\"path\"") {
            continue;
        }
        // "path"     "D:\\SteamLibrary"
        let mut quoted = line.split('"').filter(|s| !s.trim().is_empty());
        let _ = quoted.next(); // path
        if let Some(value) = quoted.next() {
            let path = PathBuf::from(real_case(&value.replace("\\\\", "\\")));
            if path.is_dir() && !libraries.iter().any(|p| same_path(&p.to_string_lossy(), &path.to_string_lossy())) {
                libraries.push(path);
            }
        }
    }
    libraries
}

/// 按 AppID 查官方安装目录（丝之歌 1030300 / 空洞骑士 367520）。
pub fn official_install_dir_for(appid: &str) -> Option<PathBuf> {
    let root = steam_root()?;
    let manifest_name = format!("appmanifest_{appid}.acf");
    for library in steam_libraries(&root) {
        let manifest = library.join("steamapps").join(&manifest_name);
        let Ok(text) = std::fs::read_to_string(&manifest) else {
            continue;
        };
        for line in text.lines() {
            let line = line.trim();
            if !line.starts_with("\"installdir\"") {
                continue;
            }
            let mut quoted = line.split('"').filter(|s| !s.trim().is_empty());
            let _ = quoted.next();
            if let Some(dir) = quoted.next() {
                let full = library
                    .join("steamapps")
                    .join("common")
                    .join(dir.replace("\\\\", "\\"));
                let full = PathBuf::from(real_case(&full.to_string_lossy()));
                if full.is_dir() {
                    return Some(full);
                }
            }
        }
    }
    None
}

/// 用户选的目录是否就是 Steam 官方的那个（决定走 steam:// 还是直启）。
pub fn is_official_install(game_path: &str) -> bool {
    is_official_install_for(game_path, STEAM_APPID)
}

/// 指定 AppID 的官方安装判定，供丝之歌启动器复用。
pub fn is_official_install_for(game_path: &str, appid: &str) -> bool {
    let Some(official) = official_install_dir_for(appid) else {
        return false;
    };
    same_path(game_path, &official.to_string_lossy())
}

/// r2modman 在 Windows 上启动原版游戏时用的是 `Steam.exe -applaunch <appid> …`，
/// 而不是 `steam://`（后者不方便传 Doorstop 参数）。这里给出 Steam.exe 路径。
pub fn steam_executable() -> Option<PathBuf> {
    let exe = steam_root()?.join("steam.exe");
    exe.is_file().then_some(exe)
}

/// 目录名是否明显属于丝之歌。用于把两款游戏互斥开，避免丝之歌目录里的
/// `hollow_knight_Data` 被误认成《空洞骑士》。
fn looks_like_silksong_name(root: &Path) -> bool {
    let Some(name) = root.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    lower.contains("silksong")
        || (lower.contains("hollow") && lower.contains("knight") && lower.contains("silk"))
}

/// 空洞骑士根目录判定：必须真的有 `hollow_knight.exe`。
/// 只有 `hollow_knight_Data/Managed/` 残留、哪怕目录名像版本目录，也不是游戏，不能扫出来。
/// 明显属于丝之歌的目录一律不认成空洞骑士，即使里面有 `hollow_knight_Data`。
pub fn is_hollow_root(root: &Path) -> bool {
    if looks_like_silksong_name(root) {
        return false;
    }
    game_exe(root).is_file()
}

fn should_skip_scan_dir(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.starts_with('.') || lower.starts_with('$') {
        return true;
    }
    matches!(
        lower.as_str(),
        "windows"
            | "programdata"
            | "system volume information"
            | "appdata"
            | "android"
            | "node_modules"
            | "target"
            | "__pycache__"
            | "venv"
            | "site-packages"
            | "temp"
            | "logs"
            | "cache"
            | "caches"
            | "indexeddb"
            | "local storage"
            | "crashdumps"
    )
}

fn child_dirs(root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .filter_map(|entry| entry.file_type().ok().map(|ft| (entry, ft)))
        .filter(|(_, ft)| ft.is_dir())
        .filter(|(entry, _)| !should_skip_scan_dir(&entry.file_name().to_string_lossy()))
        .map(|(entry, _)| entry.path())
        .collect();
    dirs.sort();
    dirs
}

#[cfg(test)]
fn scan_dir_tree(
    root: &Path,
    depth_left: usize,
    is_root: &dyn Fn(&Path) -> bool,
    out: &mut Vec<PathBuf>,
) {
    if is_root(root) {
        out.push(root.to_path_buf());
        return;
    }
    if depth_left == 0 || !root.is_dir() {
        return;
    }
    for dir in child_dirs(root) {
        if is_root(&dir) {
            out.push(dir);
        } else {
            scan_dir_tree(&dir, depth_left - 1, is_root, out);
        }
    }
}

fn fixed_drives() -> Vec<PathBuf> {
    ('A'..='Z')
        .map(|letter| PathBuf::from(format!("{}:\\", letter)))
        .filter(|path| path.is_dir())
        .collect()
}

/// 自动检测起点：盘符根三层 + 常见游戏目录三层。
/// Steam 官方目录另外走 manifest 精确定位（见 `detect_all_once`），
/// 插件创建的实例目录（`<Steam>\KnightModderInstances\<游戏>\<版本>` 等）再按已知根深层扫描。
fn common_scan_roots() -> Vec<(PathBuf, usize)> {
    let mut roots: Vec<(PathBuf, usize)> = Vec::new();

    for drive in fixed_drives() {
        // 盘符根扫三层：E:\07_Games\Hollow.Knight.v1.5.78.11833 这种自定义目录也能命中。
        // 跳过系统/缓存目录，后台线程内完成，不会卡住界面。
        roots.push((drive.clone(), 3));
        for rel in [
            "Program Files",
            "Program Files (x86)",
            "Programs",
            "Games",
            "Game",
            "Software",
            "Apps",
        ] {
            let candidate = drive.join(rel);
            if candidate.is_dir() {
                roots.push((candidate, 3));
            }
        }
    }

    if let Ok(profile) = std::env::var("USERPROFILE") {
        let profile = PathBuf::from(normalize(&profile));
        for rel in ["Desktop", "Documents", "Downloads", "Games", "我的游戏"] {
            let candidate = profile.join(rel);
            if candidate.is_dir() {
                roots.push((candidate, 3));
            }
        }
    }

    roots
}

/// 从插件配置 `%LOCALAPPDATA%\KnightModder\game-instances\config.json` 读取
/// 用户自定义的实例根目录（结构：`{"roots":{"hk":"D:\\...","ss":"D:\\..."}}`）。
fn plugin_instance_roots_from(config_path: &Path) -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string(config_path) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    let Some(map) = value.get("roots").and_then(|roots| roots.as_object()) else {
        return Vec::new();
    };
    let mut roots: Vec<PathBuf> = Vec::new();
    for raw in map.values().filter_map(|v| v.as_str()) {
        let text = raw.trim();
        if text.is_empty() {
            continue;
        }
        let path = PathBuf::from(real_case(text));
        if path.is_dir()
            && !roots
                .iter()
                .any(|p| same_path(&p.to_string_lossy(), &path.to_string_lossy()))
        {
            roots.push(path);
        }
    }
    roots
}

/// 已知的游戏实例深层目录：插件默认把实例放到 `<Steam>\KnightModderInstances\<游戏>\<版本>`，
/// 也可以由用户在插件里指定自定义根目录；这些路径层级较深，单独按已知根扫描。
fn extra_scan_roots() -> Vec<(PathBuf, usize)> {
    let mut roots: Vec<(PathBuf, usize)> = Vec::new();
    if let Some(steam) = steam_root() {
        for library in steam_libraries(&steam) {
            for path in [
                library.join("KnightModderInstances"),
                library.join("steamapps").join("common"),
            ] {
                if path.is_dir() {
                    roots.push((path, 4));
                }
            }
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let config = PathBuf::from(local)
            .join("KnightModder")
            .join("game-instances")
            .join("config.json");
        for path in plugin_instance_roots_from(&config) {
            roots.push((path, 4));
        }
    }
    roots
}

/// 用统一的目录遍历找出所有匹配的游戏根目录。
#[cfg(test)]
fn scan_game_roots(roots: &[(PathBuf, usize)], is_root: &dyn Fn(&Path) -> bool) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    for (root, depth) in roots {
        scan_dir_tree(root, *depth, is_root, &mut found);
    }
    dedup_paths(found)
}

/// 自动检测：只按 `hollow_knight.exe` 这个文件名找出机器上所有《空洞骑士》根目录。
pub fn detect_games() -> Vec<PathBuf> {
    detect_all_once().hollow
}

/// 丝之歌根目录的判定：不同版本/发行渠道的主程序名不完全一致。
pub fn is_silksong_root(root: &Path) -> bool {
    if root.join("Hollow Knight Silksong.exe").is_file() || root.join("Silksong.exe").is_file() {
        return true;
    }
    looks_like_silksong_name(root)
        && (root.join("Hollow Knight Silksong_Data").is_dir()
            || root.join("Silksong_Data").is_dir()
            || root.join("BepInEx").is_dir())
}

/// 一次遍历同时收集两款游戏的候选，避免各扫一遍磁盘。
#[derive(Clone, Debug, Default)]
pub struct DetectedGames {
    pub hollow: Vec<PathBuf>,
    pub silksong: Vec<PathBuf>,
}

fn scan_dir_tree_both(
    root: &Path,
    depth_left: usize,
    found: &mut DetectedGames,
) {
    // 两款游戏用各自的判定独立收集；分类器内部已互斥，丝之歌目录不会再被 HK 认领。
    let mut matched = false;
    if is_hollow_root(root) {
        found.hollow.push(root.to_path_buf());
        matched = true;
    }
    if is_silksong_root(root) {
        found.silksong.push(root.to_path_buf());
        matched = true;
    }
    if matched {
        return;
    }
    if depth_left == 0 || !root.is_dir() {
        return;
    }
    for dir in child_dirs(root) {
        scan_dir_tree_both(&dir, depth_left - 1, found);
    }
}

/// 一次遍历找出本机所有《空洞骑士》/《丝之歌》候选目录。
pub fn detect_all_once() -> DetectedGames {
    let mut roots = common_scan_roots();
    // 深层实例目录（KnightModderInstances、插件自定义根目录、steamapps\common）。
    roots.extend(extra_scan_roots());
    // Steam 官方目录直接读 manifest 定位，避免为了 D:\Programs\Steam\... 深扫整个 Program Files。
    for appid in ["367520", "1030300"] {
        if let Some(dir) = official_install_dir_for(appid) {
            roots.push((dir, 0));
        }
    }
    let batches = std::thread::scope(|scope| {
        let handles: Vec<_> = roots
            .iter()
            .map(|(root, depth)| {
                scope.spawn(move || {
                    let mut batch = DetectedGames::default();
                    scan_dir_tree_both(root, *depth, &mut batch);
                    batch
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap_or_default())
            .collect::<Vec<_>>()
    });

    let mut found = DetectedGames::default();
    for batch in batches {
        found.hollow.extend(batch.hollow);
        found.silksong.extend(batch.silksong);
    }
    found.hollow = dedup_paths(found.hollow);
    found.silksong = dedup_paths(found.silksong);
    // 扫描根的顺序不等于展示顺序：Steam manifest 根是后追加的。
    // 最终结果统一按盘符 + 完整路径排，保证 D: 永远在 E: 前面。
    sort_paths(&mut found.hollow);
    sort_paths(&mut found.silksong);
    found
}

fn dedup_paths(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut unique: Vec<PathBuf> = Vec::new();
    for path in paths {
        let text = path.to_string_lossy().to_string();
        if !unique
            .iter()
            .any(|p| same_path(&p.to_string_lossy(), &text))
        {
            unique.push(path);
        }
    }
    unique
}

/// 按盘符优先、再按完整路径排序；大小写不敏感，符合 Windows 路径习惯。
fn sort_paths(paths: &mut [PathBuf]) {
    paths.sort_by(|a, b| {
        a.to_string_lossy()
            .to_ascii_lowercase()
            .cmp(&b.to_string_lossy().to_ascii_lowercase())
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silksong_root_accepts_both_executable_names() {
        let root = std::env::temp_dir().join(format!("km-silk-root-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        assert!(!is_silksong_root(&root));

        std::fs::write(root.join("Silksong.exe"), b"exe").unwrap();
        assert!(is_silksong_root(&root));

        std::fs::remove_file(root.join("Silksong.exe")).unwrap();
        std::fs::write(root.join("Hollow Knight Silksong.exe"), b"exe").unwrap();
        assert!(is_silksong_root(&root));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn hollow_and_silksong_classifiers_are_mutually_exclusive() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("km-exclusive-{}-{nonce}", std::process::id()));
        // 丝之歌目录也带 hollow_knight_Data，不能被 HK 兜底规则误认。
        let silk = root.join("Hollow Knight Silksong");
        std::fs::create_dir_all(silk.join("hollow_knight_Data")).unwrap();
        std::fs::create_dir_all(silk.join("BepInEx")).unwrap();
        assert!(!is_hollow_root(&silk), "丝之歌目录不能被空洞骑士扫描认领");
        assert!(is_silksong_root(&silk));

        let hollow = root.join("Hollow.Knight.v1.5.78.11833");
        std::fs::create_dir_all(hollow.join("hollow_knight_Data/Managed/Mods")).unwrap();
        assert!(
            !is_hollow_root(&hollow),
            "只有 hollow_knight_Data/Managed 残留、没有主程序的目录不能算游戏"
        );
        std::fs::write(hollow.join("hollow_knight.exe"), b"exe").unwrap();
        assert!(is_hollow_root(&hollow));
        assert!(!is_silksong_root(&hollow), "空洞骑士目录不能被丝之歌扫描认领");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn dedup_paths_keeps_separate_installs() {
        let first = PathBuf::from("C:\\Games\\Hollow Knight");
        let same = PathBuf::from("c:\\games\\HOLLOW KNIGHT");
        let second = PathBuf::from("D:\\Games\\Hollow Knight");
        assert_eq!(
            dedup_paths(vec![first.clone(), same, second.clone()]),
            vec![first, second]
        );
    }

    #[test]
    fn detected_paths_are_sorted_by_drive_then_path() {
        let e = PathBuf::from("E:\\07_Games\\Hollow.Knight.v1.5.78.11833");
        let d = PathBuf::from("D:\\Programs\\Steam\\steamapps\\common\\Hollow Knight");
        let c = PathBuf::from("C:\\Games\\Hollow Knight");
        let mut paths = vec![e.clone(), d.clone(), c.clone()];
        sort_paths(&mut paths);
        assert_eq!(paths, vec![c, d, e]);
    }

    #[test]
    fn scan_finds_renamed_hollow_install_dirs() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("km-hk-scan-{}-{nonce}", std::process::id()));
        let first = root.join("Hollow Knight");
        let second = root.join("Hollow.Knight.v1.5.78.11833");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        std::fs::write(first.join("hollow_knight.exe"), b"exe").unwrap();
        std::fs::write(second.join("hollow_knight.exe"), b"exe").unwrap();

        let found = scan_game_roots(&[(root.clone(), 5)], &is_hollow_root);
        assert_eq!(found, vec![first, second]);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn drive_root_depth_two_finds_custom_game_folders() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let drive = std::env::temp_dir().join(format!("km-drive-{}-{nonce}", std::process::id()));
        let games = drive.join("07_Games");
        let hollow = games.join("Hollow.Knight.v1.5.78.11833");
        let silk = games.join("Hollow.Knight.Silksong");
        std::fs::create_dir_all(&hollow).unwrap();
        std::fs::create_dir_all(&silk).unwrap();
        std::fs::write(hollow.join("hollow_knight.exe"), b"exe").unwrap();
        // 丝之歌故意不放 exe：靠目录名 + BepInEx 也能识别。
        std::fs::create_dir_all(silk.join("BepInEx")).unwrap();

        let found = scan_game_roots(&[(drive.clone(), 2)], &is_hollow_root);
        assert_eq!(found, vec![hollow]);
        let found_silk = scan_game_roots(&[(drive.clone(), 2)], &is_silksong_root);
        assert_eq!(found_silk, vec![silk]);

        let _ = std::fs::remove_dir_all(&drive);
    }

    #[test]
    fn stale_data_only_folder_is_not_detected_as_hollow() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("km-stale-hk-{}-{nonce}", std::process::id()));
        let stale = root.join("Hollow.Knight.v1.5.78.11833");
        let real = root.join("Hollow.Knight v1.5.78.11833");
        std::fs::create_dir_all(stale.join("hollow_knight_Data/Managed/Mods")).unwrap();
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("hollow_knight.exe"), b"exe").unwrap();

        let found = scan_game_roots(&[(root.clone(), 2)], &is_hollow_root);
        assert_eq!(found, vec![real], "只剩数据目录的旧路径不能再出现在检测结果里");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scan_finds_silksong_dirs_under_arbitrary_names() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("km-silk-scan-{}-{nonce}", std::process::id()));
        let first = root.join("Hollow Knight Silksong");
        let second = root.join("Silksong Port");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        std::fs::write(first.join("Silksong.exe"), b"exe").unwrap();
        std::fs::write(second.join("Hollow Knight Silksong.exe"), b"exe").unwrap();

        let found = scan_game_roots(&[(root.clone(), 5)], &is_silksong_root);
        assert_eq!(found, vec![first, second]);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn auto_detect_uses_manifests_and_shallow_drive_scan() {
        let src = include_str!("steam.rs");
        let end = src.find("mod tests {").unwrap_or(src.len());
        let code = &src[..end];
        let start = code.find("自动检测起点").unwrap();
        let detection = &code[start..];
        assert!(detection.contains("official_install_dir_for(appid)"));
        assert!(detection.contains("[\"367520\", \"1030300\"]"));
        assert!(!detection.contains("GOG.com"));
        assert!(detection.contains("fixed_drives"));
        assert!(detection.contains("roots.push((drive.clone(), 3))"));
        assert!(detection.contains("roots.push((candidate, 3))"));
        assert!(detection.contains("extra_scan_roots"));
        assert!(detection.contains("KnightModderInstances"));
        assert!(detection.contains("plugin_instance_roots_from"));
        assert!(detection.contains("sort_paths(&mut found.hollow)"));
        assert!(detection.contains("sort_paths(&mut found.silksong)"));
        assert!(detection.contains("looks_like_silksong_name"));
        assert!(detection.contains("is_hollow_root"));
        assert!(detection.contains("is_silksong_root"));
    }

    #[test]
    fn deep_instance_folders_are_detected() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("km-deep-inst-{}-{nonce}", std::process::id()));
        let instances = base.join("KnightModderInstances");
        let hk = instances.join("HollowKnight").join("1.4.3.2");
        let ss = instances.join("Silksong").join("1.0.30000");
        std::fs::create_dir_all(&hk).unwrap();
        std::fs::create_dir_all(&ss).unwrap();
        std::fs::write(hk.join("hollow_knight.exe"), b"exe").unwrap();
        std::fs::write(ss.join("Hollow Knight Silksong.exe"), b"exe").unwrap();

        let mut found = DetectedGames::default();
        scan_dir_tree_both(&instances, 4, &mut found);
        assert_eq!(found.hollow, vec![hk]);
        assert_eq!(found.silksong, vec![ss]);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn plugin_custom_instance_roots_are_read_from_config() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("km-inst-cfg-{}-{nonce}", std::process::id()));
        let custom = base.join("MyInstances");
        std::fs::create_dir_all(&custom).unwrap();
        let config = base.join("config.json");
        let json = format!(
            "{{\"roots\":{{\"hk\":\"{}\",\"ss\":\"\"}}}}",
            custom.to_string_lossy().replace('\\', "\\\\")
        );
        std::fs::write(&config, json).unwrap();
        assert_eq!(plugin_instance_roots_from(&config), vec![custom]);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn one_pass_scan_collects_both_games() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("km-both-scan-{}-{nonce}", std::process::id()));
        let hollow = root.join("Hollow.Knight.v1.5.78.11833");
        let silk = root.join("Silksong");
        std::fs::create_dir_all(&hollow).unwrap();
        std::fs::create_dir_all(&silk).unwrap();
        std::fs::write(hollow.join("hollow_knight.exe"), b"exe").unwrap();
        std::fs::write(silk.join("Silksong.exe"), b"exe").unwrap();

        let mut found = DetectedGames::default();
        scan_dir_tree_both(&root, 5, &mut found);
        assert_eq!(found.hollow, vec![hollow]);
        assert_eq!(found.silksong, vec![silk]);

        let _ = std::fs::remove_dir_all(&root);
    }
}
