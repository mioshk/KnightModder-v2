//! Steam / GOG 安装位置探测。
//!
//! 只用来做两件事：
//!   1. 「自动检测」按钮：找出机器上所有《空洞骑士》目录；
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

/// 自动检测：Steam 各库的 steamapps/common/Hollow Knight、GOG 注册表与常见位置。
pub fn detect_games() -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();

    if let Some(root) = steam_root() {
        for library in steam_libraries(&root) {
            let base = library.join("steamapps").join("common").join("Hollow Knight");
            if game_exe(&base).is_file() {
                found.push(base);
            }
        }
    }

    // 非标准库：常见盘符下的 SteamLibrary / GOG Games
    for drive in ["C:", "D:", "E:", "F:", "G:"] {
        let base = Path::new(drive).join("\\");
        if !base.exists() {
            continue;
        }
        for rel in [
            "SteamLibrary\\steamapps\\common\\Hollow Knight",
            "Steam\\steamapps\\common\\Hollow Knight",
            "GOG Games\\Hollow Knight",
            "GOG Galaxy\\Games\\Hollow Knight",
            "Programs\\Steam\\steamapps\\common\\Hollow Knight",
        ] {
            let candidate = Path::new(drive).join(rel);
            if game_exe(&candidate).is_file() {
                found.push(candidate);
            }
        }
    }

    // GOG 注册表
    if let Ok(key) = windows_registry::LOCAL_MACHINE.open(r"SOFTWARE\WOW6432Node\GOG.com\Games") {
        if let Ok(subkeys) = key.keys() {
            for subkey_name in subkeys {
                let Ok(sub) = key.open(subkey_name.as_str()) else {
                    continue;
                };
                let name = sub.get_string("gameName").unwrap_or_default().to_lowercase();
                if !(name.contains("hollow") || name.contains("knight")) {
                    continue;
                }
                if let Ok(path) = sub.get_string("path") {
                    let dir = PathBuf::from(normalize(&path));
                    if game_exe(&dir).is_file() {
                        found.push(dir);
                    }
                }
            }
        }
    }

    let mut unique: Vec<PathBuf> = Vec::new();
    for path in found {
        let text = path.to_string_lossy().to_string();
        if !unique.iter().any(|p| same_path(&p.to_string_lossy(), &text)) {
            unique.push(path);
        }
    }
    unique
}
