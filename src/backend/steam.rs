//! Steam / GOG 安装位置探测。
//!
//! 只用来做两件事：
//!   1. 「自动检测」按钮：按主程序文件找出机器上所有《空洞骑士》/《丝之歌》目录；
//!   2. 判断用户选的目录是不是 Steam 官方安装位 —— 只有官方位才应该走
//!      `steam://` 启动，自定义副本必须直启用户指定的 exe。

use std::path::{Path, PathBuf};

use crate::backend::paths::{game_exe, normalize, same_path};

pub const STEAM_APPID: &str = "367520";

/// HKLM 下 Steam 的安装根目录。
pub fn steam_root() -> Option<PathBuf> {
    if let Ok(key) = windows_registry::CURRENT_USER.open(r"SOFTWARE\Valve\Steam") {
        if let Ok(path) = key.get_string("SteamPath") {
            let path = PathBuf::from(normalize(&path));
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
    candidates.into_iter().find(|p| p.is_dir())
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
            let path = PathBuf::from(normalize(&value.replace("\\\\", "\\")));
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

/// 空洞骑士根目录判定：认主程序，不认文件夹名。
/// 用户的目录可能叫 `Hollow.Knight.v1.5.78.11833` 之类的名字。
pub fn is_hollow_root(root: &Path) -> bool {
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

/// 自动检测的起点：只按常见文件夹名递归，不读任何启动器配置/注册表。
/// 学习版、手动解压版、其他平台客户端的副本都能扫到。
fn common_scan_roots() -> Vec<(PathBuf, usize)> {
    let mut roots: Vec<(PathBuf, usize)> = Vec::new();

    for drive in fixed_drives() {
        // 盘符根只查一层，覆盖直接解压在 D:\Hollow Knight 这类情况；
        // 更深的目录交给下面各常见根目录，避免重复遍历。
        roots.push((drive.clone(), 1));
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
                roots.push((candidate, 5));
            }
        }
    }

    if let Ok(profile) = std::env::var("USERPROFILE") {
        let profile = PathBuf::from(normalize(&profile));
        for rel in ["Desktop", "Documents", "Downloads", "Games", "我的游戏"] {
            let candidate = profile.join(rel);
            if candidate.is_dir() {
                roots.push((candidate, 5));
            }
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
    root.join("Hollow Knight Silksong.exe").is_file() || root.join("Silksong.exe").is_file()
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
    if is_hollow_root(root) {
        found.hollow.push(root.to_path_buf());
        return;
    }
    if is_silksong_root(root) {
        found.silksong.push(root.to_path_buf());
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
    let roots = common_scan_roots();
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
    fn auto_detect_does_not_depend_on_steam_or_gog() {
        let src = include_str!("steam.rs");
        let end = src.find("mod tests {").unwrap_or(src.len());
        let code = &src[..end];
        let start = code.find("/// 自动检测的起点").unwrap();
        let detection = &code[start..];
        assert!(!detection.contains("steam_root"));
        assert!(!detection.contains("steam_libraries"));
        assert!(!detection.contains("GOG.com"));
        assert!(detection.contains("fixed_drives"));
        assert!(detection.contains("is_hollow_root"));
        assert!(detection.contains("is_silksong_root"));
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
