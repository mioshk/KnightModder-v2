//! 启动游戏、打开目录 / 链接，以及「游戏是否已在运行」的探测。

use std::path::Path;

use crate::backend::paths::game_exe;
use crate::backend::{steam, version};

pub const STEAM_RUN_URL: &str = "steam://rungameid/367520";
pub const SILKSONG_STEAM_APPID: &str = "1030300";
pub const SILKSONG_STEAM_RUN_URL: &str = "steam://rungameid/1030300";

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
    let running = game_running();
    if running {
        return Err(
            "检测到游戏已经在运行（或单实例锁被占用），无法重复启动。请先退出游戏。".to_string(),
        );
    }

    let official = steam::is_official_install(game_path);
    if official {
        let result = open_url(STEAM_RUN_URL);
        return result.map(|_| "已请求 Steam 启动《空洞骑士》".to_string());
    }

    let exe = game_exe(root);
    if !exe.is_file() {
        return Err("未找到 hollow_knight.exe / Hollow Knight.exe，请确认游戏路径设置正确".to_string());
    }
    // 启动前先体检 UnityPlayer.dll：损坏或被替换成非法映像时，Windows 只会弹
    // 「0xc000012f / 没有被指定在 Windows 上运行」的天书错误。这里提前拦截并给出
    // 可操作的修复指引，两个「开始游戏」按钮都会经过同一入口，体验一致。
    if let Some(hint) = unity_player_diagnostic(root) {
        return Err(hint);
    }
    let spawned = std::process::Command::new(&exe)
        .current_dir(root)
        .spawn()
        .map(|child| child.id())
        .map_err(|e| format!("启动游戏失败：{e}"));
    spawned.map(|_| "游戏已启动".to_string())
}

/// 校验 UnityPlayer.dll 是否是合法的 Windows PE 映像（开头必须是 MZ）。
/// 只做最轻量的头部检查，不解析加壳内容，避免误伤正常加壳的游戏。
/// 返回 Some(诊断文案) 表示不应启动。
pub fn unity_player_diagnostic(root: &Path) -> Option<String> {
    let dll = root.join("UnityPlayer.dll");
    if !dll.is_file() {
        return Some(format!(
            "游戏目录缺少 UnityPlayer.dll（{}）。\
             请用 Steam 的「验证游戏文件完整性」或从游戏来源重新获取完整文件后再启动。",
            dll.display()
        ));
    }
    let mut head = [0u8; 2];
    let readable = std::fs::File::open(&dll)
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head))
        .is_ok();
    if !readable {
        return Some(format!(
            "UnityPlayer.dll（{}）读取失败，可能文件损坏或正被占用。\
             请关闭杀毒软件实时防护后重试，或用 Steam「验证游戏文件完整性」修复。",
            dll.display()
        ));
    }
    if head != [b'M', b'Z'] {
        return Some(format!(
            "UnityPlayer.dll（{}）不是有效的 Windows 程序文件（开头 0x{:02X}{:02X}，\
             正常应为 MZ）。这正是「0xc000012f / 没有被指定在 Windows 上运行」的原因。\
             本软件不会修改该文件，请删除后用游戏来源的完好版本替换，\
             或用 Steam「验证游戏文件完整性」修复后重启。",
            dll.display(), head[0], head[1]
        ));
    }
    None
}

/// 丝之歌启动器。Mod 版沿用游戏根目录里已有的 BepInEx（winhttp.dll 自动注入）；
/// 原版按 r2modman 的做法给游戏传一个 Doorstop 关闭参数，而不是删/改名 BepInEx 文件。
///
/// r2modman 的做法（BepInExGameInstructions + SteamGameRunner_Windows）：
///   - modded: Steam.exe -applaunch <appid> --doorstop-enable true …
///   - vanilla: Steam.exe -applaunch <appid> --doorstop-enable false
/// 非 Steam 安装则直接给游戏 exe 传同样的参数（DirectGameRunner）。
pub fn launch_silksong(game_path: &str, vanilla: bool) -> Result<String, String> {
    let root = Path::new(game_path);
    let exe = root.join("Hollow Knight Silksong.exe");
    if !exe.is_file() {
        return Err("未找到 Hollow Knight Silksong.exe，请确认游戏路径设置正确".to_string());
    }
    let running = silksong_running();
    if running {
        return Err("检测到《丝之歌》已经在运行，无法重复启动。请先退出游戏。".to_string());
    }

    let args: Vec<&str> = if vanilla {
        vec![doorstop_disable_arg(root), "false"]
    } else {
        Vec::new()
    };

    let official = steam::is_official_install_for(game_path, SILKSONG_STEAM_APPID);
    if official {
        if !vanilla {
            // Mod 版不需要额外参数：根目录的 winhttp.dll 会让 Doorstop 自动加载 BepInEx。
            let result = open_url(SILKSONG_STEAM_RUN_URL);
            return result.map(|_| "已请求 Steam 启动《丝之歌》Mod 版".to_string());
        }
        // steam:// 不方便传启动参数，和 r2modman 一样直接调 Steam.exe -applaunch。
        let steam = steam::steam_executable()
            .ok_or_else(|| "找不到 steam.exe，无法向游戏传递原版启动参数".to_string())?;
        let spawned = std::process::Command::new(steam)
            .arg("-applaunch")
            .arg(SILKSONG_STEAM_APPID)
            .args(&args)
            .spawn()
            .map(|child| child.id())
            .map_err(|e| format!("请求 Steam 启动原版游戏失败：{e}"));
        spawned?;
        return Ok("已请求 Steam 以原版模式启动《丝之歌》".to_string());
    }

    let spawned = std::process::Command::new(&exe)
        .current_dir(root)
        .args(&args)
        .spawn()
        .map(|child| child.id())
        .map_err(|e| format!("启动游戏失败：{e}"));
    spawned?;
    if vanilla {
        Ok("原版游戏已启动（BepInEx 已跳过）".to_string())
    } else {
        Ok("《丝之歌》Mod 版已启动".to_string())
    }
}

/// Doorstop 3 用 `--doorstop-enable`，Doorstop 4 改名为 `--doorstop-enabled`。
/// 丝之歌当前安装的是 4.x，传错名字原版按钮会失效，所以按版本文件选参数。
fn doorstop_disable_arg(root: &Path) -> &'static str {
    let version = [".doorstop_version", "doorstop_version"]
        .iter()
        .find_map(|name| std::fs::read_to_string(root.join(name)).ok())
        .unwrap_or_default();
    doorstop_disable_arg_for(&version)
}

fn doorstop_disable_arg_for(version: &str) -> &'static str {
    let major: u32 = version
        .trim()
        .split('.')
        .next()
        .unwrap_or_default()
        .parse()
        .unwrap_or(3);
    if major >= 4 {
        "--doorstop-enabled"
    } else {
        "--doorstop-enable"
    }
}

/// 丝之歌 Unity 单实例锁：和空洞骑士用同一个约定，只是产品名不同。
pub fn silksong_running() -> bool {
    const PRODUCTS: [&str; 4] = [
        "Hollow Knight Silksong",
        "HollowKnightSilksong",
        "Hollow_Knight_Silksong",
        "hollowknightsilksong",
    ];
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

/// 用资源管理器打开目录 / 用默认程序打开文件。
pub fn open_path(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("路径不存在：{}", path.display()));
    }
    if path.is_dir() {
        return open_directory(path);
    }
    shell_open(&path.to_string_lossy())
}

/// 用资源管理器打开目录。直接启动 explorer.exe 并立刻返回，不等待进程退出；
/// 不走 ShellExecuteW：它在没有消息泵的后台线程里可能一直阻塞，而 UI 线程又在
/// join 等它，表现为点击「打开 Mod 文件夹」后整个程序卡死。
#[cfg(target_os = "windows")]
fn open_directory(path: &Path) -> Result<(), String> {
    std::process::Command::new("explorer.exe")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("无法打开文件夹：{e}"))
}

#[cfg(not(target_os = "windows"))]
fn open_directory(path: &Path) -> Result<(), String> {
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

/// 用户明确要求打开原始网址时用这个：例如 Mod 仓库按钮必须打开 github.com，
/// 不能被浏览器镜像替换成 bgithub.xyz。
pub(crate) fn original_url(url: &str) -> String {
    url.trim().to_string()
}

pub fn open_url_direct(url: &str) -> Result<(), String> {
    shell_open(&original_url(url))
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
    // ShellExecuteW 会同步泵窗口消息；在 UI 线程的 gpui 事件回调里调用，
    // gpui 正持有 RefCell 借用，重入触发 "RefCell already borrowed" panic。
    // 该 panic 出现在 CallWindowProcW 的 FFI 边界上无法展开，直接 fast-fail（0xc0000409）。
    // 放到无窗口的后台线程调用，消息泵不会回到 gpui 的窗口过程，彻底断开重入。
    let target = target.to_string();
    let handle = std::thread::spawn(move || shell_open_on_thread(&target));
    handle
        .join()
        .map_err(|_| "打开链接的线程异常退出".to_string())?
}

#[cfg(target_os = "windows")]
fn shell_open_on_thread(target: &str) -> Result<(), String> {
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
    use super::{
        browser_url, doorstop_disable_arg_for, original_url, unity_player_diagnostic,
        GITHUB_WEB_MIRROR,
    };

    #[test]
    fn github_pages_open_through_mirror() {
        assert_eq!(
            browser_url("https://github.com/hk-modding/api/releases"),
            format!("{GITHUB_WEB_MIRROR}hk-modding/api/releases")
        );
    }

    #[test]
    fn repository_link_keeps_original_github_url() {
        let repo = "https://github.com/AngelSassin/Abskoth/";
        assert_eq!(original_url(repo), repo);
        assert_ne!(browser_url(repo), repo);
    }

    #[test]
    fn other_links_are_not_rewritten() {
        assert_eq!(browser_url("steam://rungameid/367520"), "steam://rungameid/367520");
        assert_eq!(
            browser_url("https://example.com/download"),
            "https://example.com/download"
        );
    }

    #[test]
    fn doorstop_disable_flag_follows_installed_version() {
        assert_eq!(doorstop_disable_arg_for("4.4.1"), "--doorstop-enabled");
        assert_eq!(doorstop_disable_arg_for("3.3.0"), "--doorstop-enable");
        assert_eq!(doorstop_disable_arg_for(""), "--doorstop-enable");
    }

    #[test]
    fn unity_player_diagnostic_catches_missing_and_broken_dll() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("km-unity-check-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();

        // 缺失 DLL：应提示补齐。
        let missing = unity_player_diagnostic(&dir).expect("缺失 DLL 应给出诊断");
        assert!(missing.contains("UnityPlayer.dll") && missing.contains("验证游戏文件完整性"));

        // 损坏 DLL（开头不是 MZ）：应给出 0xc000012f 的可操作诊断。
        std::fs::write(dir.join("UnityPlayer.dll"), [0x00, 0x22, 0x2A, 0x25]).unwrap();
        let broken = unity_player_diagnostic(&dir).expect("损坏 DLL 应给出诊断");
        assert!(broken.contains("0xc000012f") && broken.contains("不是有效的 Windows 程序文件"));

        // 合法 DLL（MZ 头）：不拦截。
        std::fs::write(dir.join("UnityPlayer.dll"), [b'M', b'Z', 0x90, 0x00]).unwrap();
        assert!(unity_player_diagnostic(&dir).is_none(), "合法 PE 头不应拦截");

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
