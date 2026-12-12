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

pub fn data_dir(game: &Path) -> PathBuf {
    game.join("hollow_knight_Data")
}

pub fn managed_dir(game: &Path) -> PathBuf {
    data_dir(game).join("Managed")
}

pub fn mods_dir(game: &Path) -> PathBuf {
    managed_dir(game).join("Mods")
}

pub fn disabled_dir(game: &Path) -> PathBuf {
    mods_dir(game).join("Disabled")
}

pub fn metadata_file(game: &Path) -> PathBuf {
    mods_dir(game).join(".metadata.json")
}

/// 本地模组笔记：与安装元数据分开，避免一键安装覆盖笔记或把手动 Mod 误判为一键安装。
pub fn notes_file(game: &Path) -> PathBuf {
    mods_dir(game).join(".notes.json")
}

pub fn game_exe(game: &Path) -> PathBuf {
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
