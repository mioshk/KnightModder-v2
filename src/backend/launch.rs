//! 启动游戏、打开目录 / 链接，以及「游戏是否已在运行」的探测。

use std::path::Path;

use crate::backend::paths::game_exe;
use crate::backend::{steam, version};

pub const STEAM_RUN_URL: &str = "steam://rungameid/367520";

/// 网页版 GitHub 镜像：用于界面「打开仓库 / 打开文档」，不影响程序化下载。
const GITHUB_WEB_MIRROR: &str = "https://bgithub.xyz/";

/// 启动游戏。Steam 版必须走 steam:// —— 直接 Popen 会触发 Steamworks DRM 让游戏
/// 自我重启，撞上 Unity 单实例锁后弹 "another instance is already running"。
pub fn launch(game_path: &str) -> Result<String, String> {
    let check = version::check(game_path);
    if !check.ok {
        return Err(check.detail);
    }

    let root = Path::new(game_path);
    if game_running() {
        return Err(
            "检测到游戏已经在运行（或单实例锁被占用），无法重复启动。请先退出游戏。".to_string(),
        );
    }

    if steam::is_official_install(game_path) {
        open_url(STEAM_RUN_URL)?;
        return Ok("已请求 Steam 启动《空洞骑士》".to_string());
    }

    let exe = game_exe(root);
    if !exe.is_file() {
        return Err("未找到 hollow_knight.exe，请确认游戏路径设置正确".to_string());
    }
    std::process::Command::new(&exe)
        .current_dir(root)
        .spawn()
        .map_err(|e| format!("启动游戏失败：{e}"))?;
    Ok("游戏已启动".to_string())
}

/// 用资源管理器打开目录 / 用默认程序打开文件。
pub fn open_path(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("路径不存在：{}", path.display()));
    }
    shell_open(&path.to_string_lossy())
}

/// GitHub 网页链接改走国内可访问的镜像；其它链接（Steam、夸克、普通网页）保持原样。
pub(crate) fn browser_url(url: &str) -> String {
    let trimmed = url.trim();
    trimmed
        .strip_prefix("https://github.com/")
        .or_else(|| trimmed.strip_prefix("http://github.com/"))
        .map(|rest| format!("{GITHUB_WEB_MIRROR}{rest}"))
        .unwrap_or_else(|| trimmed.to_string())
}

pub fn open_url(url: &str) -> Result<(), String> {
    shell_open(&browser_url(url))
}

/// Unity 单实例 Mutex 探测。用 OpenMutexW 只查询、不创建，零副作用，
/// 能发现「没有可见进程但锁被占用」的残留实例。
pub fn game_running() -> bool {
    const PRODUCTS: [&str; 4] = ["Hollow Knight", "HollowKnight", "Hollow_Knight", "hollowknight"];
    const COMPANIES: [&str; 4] = ["Team Cherry", "TeamCherry", "Team_Cherry", "teamcherry"];
    for product in PRODUCTS {
        for company in COMPANIES {
            let name = format!("Local\\Unity_{product}_{company}");
            if mutex_exists(&name) {
                return true;
            }
        }
    }
    false
}

#[cfg(target_os = "windows")]
fn shell_open(target: &str) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;

    let wide: Vec<u16> = std::ffi::OsStr::new(target)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let op: Vec<u16> = "open\0".encode_utf16().collect();

    let result = unsafe {
        win::ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            wide.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            win::SW_SHOWNORMAL,
        )
    };
    // ShellExecuteW 返回值大于 32 才算成功
    if result as isize > 32 {
        Ok(())
    } else {
        Err(format!("无法打开：{target}"))
    }
}

#[cfg(target_os = "windows")]
fn mutex_exists(name: &str) -> bool {
    const SYNCHRONIZE: u32 = 0x0010_0000;
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let handle = win::OpenMutexW(SYNCHRONIZE, 0, wide.as_ptr());
        if handle.is_null() {
            false
        } else {
            win::CloseHandle(handle);
            true
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn shell_open(_target: &str) -> Result<(), String> {
    Err("当前平台不支持".to_string())
}

#[cfg(not(target_os = "windows"))]
fn mutex_exists(_name: &str) -> bool {
    false
}

#[cfg(target_os = "windows")]
mod win {
    pub const SW_SHOWNORMAL: i32 = 1;

    #[link(name = "shell32")]
    extern "system" {
        pub fn ShellExecuteW(
            hwnd: *mut core::ffi::c_void,
            operation: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show_cmd: i32,
        ) -> *mut core::ffi::c_void;
    }

    #[link(name = "kernel32")]
    extern "system" {
        pub fn OpenMutexW(access: u32, inherit: i32, name: *const u16) -> *mut core::ffi::c_void;
        pub fn CloseHandle(handle: *mut core::ffi::c_void) -> i32;
    }
}

#[cfg(test)]
mod tests {
    use super::{browser_url, GITHUB_WEB_MIRROR};

    #[test]
    fn github_pages_open_through_mirror() {
        assert_eq!(
            browser_url("https://github.com/hk-modding/api/releases"),
            format!("{GITHUB_WEB_MIRROR}hk-modding/api/releases")
        );
    }

    #[test]
    fn other_links_are_not_rewritten() {
        assert_eq!(browser_url("steam://rungameid/367520"), "steam://rungameid/367520");
        assert_eq!(
            browser_url("https://example.com/download"),
            "https://example.com/download"
        );
    }
}
