//! 游戏多版本管理器 —— 插件包 DLL（cdylib）+ 自带 WebView2 界面。
//!
//! 功能：
//!   1. 列出《空洞骑士》/《丝之歌》可通过 Steam 下载的历史版本（Steam 分支 / manifest）；
//!   2. 生成 `download_depot <appid> <depot> [manifest]` 命令，复制到剪贴板并打开
//!      Steam 控制台（steam://open/console），由 Steam 把指定版本下载到
//!      `<Steam>/steamapps/content/app_<appid>/depot_<depot>`；
//!   3. 轮询检测 Steam 下载完成，自动把下载目录移动/复制为独立实例目录，并写入
//!      `.km-instance.json` 元数据；
//!   4. 管理实例：启动、打开目录、删除。
//!
//! 注意：这是 cdylib 库，不链接 gpui；编译产物为 game_instances.dll，
//! 打包进插件包时命名为 plugin.dll。

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::fs;
use std::os::raw::c_char;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

// ---------- 传给 DLL 的 JSON ----------

#[derive(Deserialize, Default)]
#[allow(dead_code)]
struct Request {
    #[serde(default)]
    action: String,
    #[serde(default)]
    arg: String,
    #[serde(default)]
    value: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    payload: Value,
    #[serde(default)]
    game_path: String,
    #[serde(default)]
    silksong_path: String,
    #[serde(default)]
    app_dir: String,
    #[serde(default)]
    plugin_dir: String,
}

impl Request {
    fn payload_str(&self, key: &str) -> &str {
        self.payload
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
    }
}

// ---------- 游戏与版本数据 ----------

#[derive(Clone, Copy)]
struct VersionOption {
    key: &'static str,
    label: &'static str,
    description: &'static str,
    /// `None` 表示不带 manifest 下载 Steam 当前 public 分支（始终最新）。
    manifest: Option<&'static str>,
    /// 安装后占用字节数（旧版本为 Steam API 给出的精确大小；最新版为近似值，仅用于展示）。
    approx_size: u64,
    size_label: &'static str,
}

#[derive(Clone, Copy)]
struct GameMeta {
    key: &'static str,
    appid: &'static str,
    depot: &'static str,
    folder: &'static str,
    exe_names: &'static [&'static str],
    versions: &'static [VersionOption],
}

const HK_VERSIONS: &[VersionOption] = &[
    VersionOption {
        key: "public",
        label: "最新公开版",
        description: "Steam 默认分支",
        manifest: None,
        approx_size: 5_231_995_691,
        size_label: "约 5.2 GB",
    },
    VersionOption {
        key: "1.5.78.11833",
        label: "1.5.78.11833",
        description: "上一稳定版本",
        manifest: Some("4539921744901848404"),
        approx_size: 7_972_880_344,
        size_label: "约 8.0 GB",
    },
    VersionOption {
        key: "1.4.3.2",
        label: "1.4.3.2",
        description: "32 位兼容分支",
        manifest: Some("7100970131266256005"),
        approx_size: 7_933_142_294,
        size_label: "约 7.9 GB",
    },
    VersionOption {
        key: "1.2.2.1",
        label: "1.2.2.1",
        description: "Grimm Troupe 分支",
        manifest: Some("648876203478229944"),
        approx_size: 9_569_012_393,
        size_label: "约 9.6 GB",
    },
];

const SS_VERSIONS: &[VersionOption] = &[
    VersionOption {
        key: "public",
        label: "最新公开版",
        description: "Steam 默认分支",
        manifest: None,
        approx_size: 9_870_488_007,
        size_label: "约 9.9 GB",
    },
    VersionOption {
        key: "public-beta",
        label: "public-beta",
        description: "公开测试分支",
        manifest: Some("394668200301630423"),
        approx_size: 9_870_673_165,
        size_label: "约 9.9 GB",
    },
    VersionOption {
        key: "1.0.30000",
        label: "1.0.30000",
        description: "上一稳定版本",
        manifest: Some("4421626056705534276"),
        approx_size: 8_207_380_004,
        size_label: "约 8.2 GB",
    },
];

const HK_META: GameMeta = GameMeta {
    key: "hk",
    appid: "367520",
    depot: "367521",
    folder: "HollowKnight",
    exe_names: &["hollow_knight.exe"],
    versions: HK_VERSIONS,
};

const SS_META: GameMeta = GameMeta {
    key: "ss",
    appid: "1030300",
    depot: "1030301",
    folder: "Silksong",
    exe_names: &["Hollow Knight Silksong.exe", "Silksong.exe"],
    versions: SS_VERSIONS,
};

fn games() -> [&'static GameMeta; 2] {
    [&HK_META, &SS_META]
}

fn game_meta(key: &str) -> Option<&'static GameMeta> {
    match key.trim().to_ascii_lowercase().as_str() {
        "hk" | "hollow" => Some(&HK_META),
        "ss" | "silksong" => Some(&SS_META),
        _ => None,
    }
}

/// 宿主只会把当前游戏对应的路径传进来：丝之歌路径非空则视为丝之歌，否则空洞骑士。
fn context_game(req: &Request) -> &'static str {
    if !req.silksong_path.trim().is_empty() {
        "ss"
    } else {
        "hk"
    }
}

fn request_game(req: &Request) -> &'static str {
    let from_payload = req.payload_str("game");
    if let Some(meta) = game_meta(from_payload) {
        return meta.key;
    }
    context_game(req)
}

fn find_version(meta: &GameMeta, key: &str) -> Option<&'static VersionOption> {
    meta.versions
        .iter()
        .find(|v| v.key.eq_ignore_ascii_case(key.trim()))
}

fn depot_command(meta: &GameMeta, version: &VersionOption) -> String {
    match version.manifest {
        Some(manifest) if !manifest.trim().is_empty() => {
            format!("download_depot {} {} {}", meta.appid, meta.depot, manifest)
        }
        _ => format!("download_depot {} {}", meta.appid, meta.depot),
    }
}

// ---------- 时间与路径辅助 ----------

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn data_dir(req: &Request) -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        PathBuf::from(local).join("KnightModder").join("game-instances")
    } else {
        let base = if req.app_dir.trim().is_empty() {
            std::env::temp_dir()
        } else {
            PathBuf::from(&req.app_dir)
        };
        base.join("game-instances-data")
    }
}

fn config_path(req: &Request) -> PathBuf {
    data_dir(req).join("config.json")
}

fn pending_path(req: &Request) -> PathBuf {
    data_dir(req).join("pending.json")
}

// ---------- 实例配置 ----------

#[derive(Serialize, Deserialize, Default, Clone)]
struct Config {
    #[serde(default)]
    roots: HashMap<String, String>,
}

fn load_config(req: &Request) -> Config {
    fs::read_to_string(config_path(req))
        .ok()
        .and_then(|text| serde_json::from_str::<Config>(&text).ok())
        .unwrap_or_default()
}

fn save_config(req: &Request, cfg: &Config) -> Result<(), String> {
    let path = config_path(req);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建插件数据目录失败：{e}"))?;
    }
    let text = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    fs::write(&path, text).map_err(|e| format!("保存配置失败：{e}"))
}

// ---------- Steam 探测 ----------

/// 按磁盘上的真实名称还原路径大小写（Windows 不区分大小写，注册表里的 SteamPath 常是小写，
/// 但实际目录可能是 `Programs\Steam`）。已存在的层级用目录里的真实名字，尚未创建的部分保留
/// 原有写法；盘符始终转为大写。
fn real_path_case(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    let normalized = raw.replace('/', "\\");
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
            PathBuf::from(".")
        } else {
            PathBuf::from(&out)
        };
        let actual = fs::read_dir(&parent).ok().and_then(|entries| {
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
        path.to_path_buf()
    } else {
        PathBuf::from(out)
    }
}

fn steam_root() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if let Ok(key) = windows_registry::CURRENT_USER.open(r"SOFTWARE\Valve\Steam") {
            if let Ok(path) = key.get_string("SteamPath") {
                let path = real_path_case(Path::new(&path.replace('/', "\\")));
                if path.is_dir() {
                    return Some(path);
                }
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
        .map(|p| real_path_case(&p))
        .find(|p| p.is_dir())
}

fn same_path_key(a: &Path) -> String {
    a.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_ascii_lowercase()
}

fn steam_libraries(root: &Path) -> Vec<PathBuf> {
    let mut libraries = vec![root.to_path_buf()];
    let vdf = root.join("steamapps").join("libraryfolders.vdf");
    let Ok(text) = fs::read_to_string(&vdf) else {
        return libraries;
    };
    for line in text.lines() {
        let line = line.trim();
        if !line.starts_with("\"path\"") {
            continue;
        }
        let mut quoted = line.split('"').filter(|s| !s.trim().is_empty());
        let _ = quoted.next();
        if let Some(value) = quoted.next() {
            let path = real_path_case(Path::new(&value.replace("\\\\", "\\")));
            if path.is_dir()
                && !libraries
                    .iter()
                    .any(|p| same_path_key(p) == same_path_key(&path))
            {
                libraries.push(path);
            }
        }
    }
    libraries
}

fn depot_relative(appid: &str, depot: &str) -> PathBuf {
    Path::new("steamapps")
        .join("content")
        .join(format!("app_{appid}"))
        .join(format!("depot_{depot}"))
}

fn depot_dir_for(meta: &GameMeta, steam_root: &Path) -> PathBuf {
    let rel = depot_relative(meta.appid, meta.depot);
    for library in steam_libraries(steam_root) {
        let candidate = library.join(&rel);
        if candidate.is_dir() {
            return candidate;
        }
    }
    steam_root.join(rel)
}

fn default_root(req: &Request, meta: &GameMeta, steam: Option<&Path>) -> PathBuf {
    if let Some(root) = steam {
        return real_path_case(&root.join("KnightModderInstances").join(meta.folder));
    }
    let base = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .map(|p| p.join("Documents"))
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| {
            if req.app_dir.trim().is_empty() {
                std::env::temp_dir()
            } else {
                PathBuf::from(&req.app_dir)
            }
        });
    real_path_case(&base.join("KnightModderInstances").join(meta.folder))
}

fn instance_root(req: &Request, meta: &GameMeta, steam: Option<&Path>) -> PathBuf {
    let cfg = load_config(req);
    if let Some(saved) = cfg.roots.get(meta.key).map(|s| s.trim()).filter(|s| !s.is_empty()) {
        return real_path_case(Path::new(saved));
    }
    default_root(req, meta, steam)
}

// ---------- 实例文件操作 ----------

fn find_game_exe(dir: &Path, meta: &GameMeta) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if meta
            .exe_names
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(&name))
        {
            return Some(path);
        }
    }
    None
}

fn total_size(dir: &Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                stack.push(entry.path());
            } else if file_type.is_file() {
                if let Ok(meta) = entry.metadata() {
                    total = total.saturating_add(meta.len());
                }
            }
        }
    }
    total
}

fn safe_instance_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err("请输入版本名称。".to_string());
    }
    if name.chars().count() > 60 {
        return Err("版本名称不能超过 60 个字符。".to_string());
    }
    if name == "." || name == ".." || name.starts_with('.') {
        return Err("版本名称不能以 . 开头。".to_string());
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Err("版本名称不能以点或空格结尾。".to_string());
    }
    if name
        .chars()
        .any(|c| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'))
    {
        return Err("版本名称不能包含 \\ / : * ? \" < > | 等字符。".to_string());
    }
    let upper = name.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
    let reserved = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.len() == 4
            && upper[3..].chars().all(|c| c.is_ascii_digit()));
    if reserved {
        return Err("版本名称不能使用 Windows 保留名称。".to_string());
    }
    Ok(name.to_string())
}

// ---------- 剪贴板 ----------

#[cfg(windows)]
fn set_clipboard_text(text: &str) -> bool {
    use core::ffi::c_void;
    #[link(name = "user32")]
    extern "system" {
        fn OpenClipboard(hwnd: *mut c_void) -> i32;
        fn EmptyClipboard() -> i32;
        fn SetClipboardData(format: u32, h_mem: *mut c_void) -> *mut c_void;
        fn CloseClipboard() -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalAlloc(flags: u32, bytes: usize) -> *mut c_void;
        fn GlobalLock(h_mem: *mut c_void) -> *mut c_void;
        fn GlobalUnlock(h_mem: *mut c_void) -> i32;
        fn GlobalFree(h_mem: *mut c_void) -> *mut c_void;
    }
    const CF_UNICODETEXT: u32 = 13;
    const GMEM_MOVEABLE: u32 = 0x0002;
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = wide.len() * 2;
    unsafe {
        let h_mem = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if h_mem.is_null() {
            return false;
        }
        let buffer = GlobalLock(h_mem) as *mut u16;
        if buffer.is_null() {
            GlobalFree(h_mem);
            return false;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), buffer, wide.len());
        GlobalUnlock(h_mem);
        let mut opened = false;
        for _ in 0..5 {
            if OpenClipboard(std::ptr::null_mut()) != 0 {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        if !opened {
            GlobalFree(h_mem);
            return false;
        }
        EmptyClipboard();
        let ok = !SetClipboardData(CF_UNICODETEXT, h_mem).is_null();
        CloseClipboard();
        if !ok {
            GlobalFree(h_mem);
        }
        ok
    }
}

#[cfg(not(windows))]
fn set_clipboard_text(_text: &str) -> bool {
    false
}

// ---------- 下载任务状态 ----------

#[derive(Serialize, Deserialize, Default, Clone)]
struct Pending {
    #[serde(default)]
    game: String,
    #[serde(default)]
    instance: String,
    #[serde(default)]
    version_key: String,
    #[serde(default)]
    version_label: String,
    #[serde(default)]
    appid: String,
    #[serde(default)]
    depot: String,
    #[serde(default)]
    manifest: String,
    /// manifest 已知时的精确安装大小；最新版为 0（靠稳定性判断完成）。
    #[serde(default)]
    expected_size: u64,
    /// 展示用近似大小。
    #[serde(default)]
    approx_size: u64,
    #[serde(default)]
    size_label: String,
    #[serde(default)]
    depot_dir: String,
    #[serde(default)]
    target_dir: String,
    #[serde(default)]
    created_ms: u64,
    /// waiting / importing
    #[serde(default)]
    step: String,
    #[serde(default)]
    command: String,
    #[serde(default)]
    last_size: u64,
    #[serde(default)]
    stable_at_ms: u64,
    /// 导入阶段源目录总字节数（用于进度展示）。
    #[serde(default)]
    bytes_total: u64,
    /// 跨盘复制时外部进程完成后写入的标记文件。
    #[serde(default)]
    import_marker: String,
}

fn load_pending(req: &Request) -> Option<Pending> {
    fs::read_to_string(pending_path(req))
        .ok()
        .and_then(|text| serde_json::from_str::<Pending>(&text).ok())
}

fn save_pending(req: &Request, pending: &Pending) -> Result<(), String> {
    let path = pending_path(req);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建插件数据目录失败：{e}"))?;
    }
    let text = serde_json::to_string_pretty(pending).map_err(|e| e.to_string())?;
    fs::write(&path, text).map_err(|e| format!("保存任务状态失败：{e}"))
}

fn clear_pending(req: &Request) {
    if let Some(pending) = load_pending(req) {
        if !pending.import_marker.trim().is_empty() {
            let marker = PathBuf::from(&pending.import_marker);
            let _ = fs::remove_file(&marker);
            let _ = fs::remove_file(marker.with_extension("bat"));
        }
    }
    let _ = fs::remove_file(pending_path(req));
}

fn cmd_quote(path: &Path) -> String {
    format!("\"{}\"", path.to_string_lossy().replace('"', ""))
}

/// 跨盘导入：宿主每次调用插件都会重新加载 DLL，不能在 DLL 里留下后台线程，
/// 改用系统 robocopy 进程搬移文件，完成后再写标记文件供下一次轮询判断。
/// 注意不能把带引号的整段脚本直接塞给 `cmd /C`（Rust 的转义会破坏 cmd 解析），
/// 先写一个 .bat 文件再让 cmd 执行它。
#[cfg(windows)]
fn spawn_robocopy_move(source: &Path, target: &Path, marker: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    if let Some(parent) = marker.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建任务目录失败：{e}"))?;
    }
    let _ = fs::remove_file(marker);
    let bat = marker.with_extension("bat");
    let script = format!(
        "@echo off\r\nrobocopy {} {} /E /MOVE /NFL /NDL /NJH /NJS /NP /R:2 /W:2 >nul 2>&1\r\necho done>\"{}\"\r\n",
        cmd_quote(source),
        cmd_quote(target),
        marker.display()
    );
    fs::write(&bat, script).map_err(|e| format!("写入跨盘复制脚本失败：{e}"))?;
    std::process::Command::new("cmd")
        .arg("/D")
        .arg("/C")
        .arg(&bat)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("启动跨盘复制失败：{e}"))
}

#[cfg(not(windows))]
fn spawn_robocopy_move(source: &Path, target: &Path, marker: &Path) -> Result<(), String> {
    copy_tree_sync(source, target).map_err(|e| format!("复制版本文件失败：{e}"))?;
    let _ = fs::remove_dir_all(source);
    if let Some(parent) = marker.parent() {
        let _ = fs::create_dir_all(parent);
    }
    fs::write(marker, "done").map_err(|e| format!("写入导入标记失败：{e}"))
}

#[cfg(not(windows))]
fn copy_tree_sync(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let path = entry.path();
        let target = dst.join(entry.file_name());
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            copy_tree_sync(&path, &target)?;
        } else if file_type.is_file() {
            fs::copy(&path, &target)?;
        }
    }
    Ok(())
}

#[cfg(windows)]
fn spawn_remove_dir(dir: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    let bat = dir.with_extension("delete.bat");
    let script = format!("@echo off\r\nrd /s /q {}\r\ndel /f /q \"%~f0\" >nul 2>&1\r\n", cmd_quote(dir));
    fs::write(&bat, script).map_err(|e| e.to_string())?;
    std::process::Command::new("cmd")
        .arg("/D")
        .arg("/C")
        .arg(&bat)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(not(windows))]
fn spawn_remove_dir(dir: &Path) -> Result<(), String> {
    fs::remove_dir_all(dir).map_err(|e| e.to_string())
}

/// 写入 `steam_appid.txt`。旧版本游戏（含带 SteamStub 外壳的 1.2.2.1）直接启动时，
/// Steamworks 的 `RestartAppIfNecessary` / DRMP 外壳会通过 `steam://run/<appid>` 把游戏
/// 重启成 Steam 官方安装目录里的最新版；存在 `steam_appid.txt` 时该检查直接返回 false，
/// 游戏便从当前实例目录以自身版本运行。
fn ensure_steam_appid(dir: &Path, meta: &GameMeta) -> Result<(), String> {
    let path = dir.join("steam_appid.txt");
    let same = fs::read_to_string(&path)
        .map(|s| s.trim() == meta.appid)
        .unwrap_or(false);
    if same {
        return Ok(());
    }
    fs::write(&path, meta.appid).map_err(|e| format!("写入 steam_appid.txt 失败：{e}"))
}

fn write_instance_meta(target: &Path, pending: &Pending) -> Result<(), String> {
    let meta = json!({
        "name": pending.instance,
        "game": pending.game,
        "version_key": pending.version_key,
        "version_label": pending.version_label,
        "manifest": pending.manifest,
        "created_at": pending.created_ms,
    });
    let text = serde_json::to_string_pretty(&meta).map_err(|e| e.to_string())?;
    fs::write(target.join(".km-instance.json"), text)
        .map_err(|e| format!("写入版本信息失败：{e}"))?;
    if let Some(game) = game_meta(&pending.game) {
        ensure_steam_appid(target, game)?;
    }
    Ok(())
}

enum BeginImport {
    Done(String),
    Importing(Pending),
}

/// 开始把 Steam 下载目录导入为实例：同盘 rename 瞬间完成并直接返回结果；
/// 跨盘等 rename 失败时交给 robocopy 后台搬移，返回 Importing 供界面继续轮询。
fn begin_import(req: &Request, pending: &mut Pending, total: u64) -> Result<BeginImport, String> {
    let source = PathBuf::from(&pending.depot_dir);
    let target = PathBuf::from(&pending.target_dir);
    let meta = game_meta(&pending.game).ok_or_else(|| "未知游戏类型".to_string())?;
    if !source.is_dir() {
        return Err("Steam 下载目录不存在，请重新下载。".to_string());
    }
    if find_game_exe(&source, meta).is_none() {
        return Err("下载内容不完整：找不到游戏主程序。".to_string());
    }
    if target.exists() {
        return Err(format!("目标目录已存在：{}", target.display()));
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建版本目录失败：{e}"))?;
    }
    if fs::rename(&source, &target).is_ok() {
        if let Err(e) = write_instance_meta(&target, pending) {
            clear_pending(req);
            return Err(e);
        }
        let name = pending.instance.clone();
        clear_pending(req);
        return Ok(BeginImport::Done(format!("版本已创建：{name}")));
    }
    let marker = data_dir(req).join("import.done");
    pending.step = "importing".to_string();
    pending.bytes_total = total;
    pending.import_marker = marker.to_string_lossy().into_owned();
    if let Err(e) = spawn_robocopy_move(&source, &target, &marker) {
        clear_pending(req);
        return Err(e);
    }
    save_pending(req, pending)?;
    Ok(BeginImport::Importing(pending.clone()))
}

fn begin_import_json(req: &Request, pending: &mut Pending, total: u64) -> Value {
    match begin_import(req, pending, total) {
        Ok(BeginImport::Done(message)) => json!({
            "message": message,
            "refresh": true,
            "error": "",
            "data": {"active": false, "done": true}
        }),
        Ok(BeginImport::Importing(p)) => {
            json!({"message":"","refresh":false,"error":"","data": pending_view(&p)})
        }
        Err(e) => {
            clear_pending(req);
            json!({
                "message": "",
                "refresh": true,
                "error": e,
                "data": {"active": false, "error": e}
            })
        }
    }
}

/// 实例目录统一按版本号命名（如 HollowKnight\1.4.3.2），兼容旧任务里自定义名称。
fn normalize_pending(req: &Request, pending: &mut Pending) {
    let Some(meta) = game_meta(&pending.game) else {
        return;
    };
    let steam = steam_root();
    let root = instance_root(req, meta, steam.as_deref());
    let folder = if pending.version_key.trim().is_empty() {
        pending.instance.trim().to_string()
    } else {
        pending.version_key.trim().to_string()
    };
    if folder.is_empty() {
        return;
    }
    let desired = root.join(&folder);
    let current = PathBuf::from(&pending.target_dir);
    if current != desired && !current.exists() {
        pending.instance = folder;
        pending.target_dir = desired.to_string_lossy().into_owned();
        pending.import_marker.clear();
    } else if current == desired {
        pending.instance = folder;
    }
}

/// 源下载目录是否完整可直接导入；返回总字节数。
fn pending_depot_ready(source: &Path, meta: &GameMeta, pending: &Pending) -> Option<u64> {
    if !source.is_dir() || find_game_exe(source, meta).is_none() {
        return None;
    }
    let total = total_size(source);
    if total == 0 {
        return None;
    }
    let ok = if pending.expected_size > 0 {
        total.saturating_mul(1000) >= pending.expected_size.saturating_mul(999)
    } else {
        total >= pending.approx_size.saturating_mul(80) / 100
    };
    ok.then_some(total)
}

fn pending_view(pending: &Pending) -> Value {
    let importing = pending.step == "importing";
    let bytes_done = if importing {
        let target = PathBuf::from(&pending.target_dir);
        if target.is_dir() {
            total_size(&target)
        } else {
            0
        }
    } else {
        0
    };
    let bytes_total = if importing {
        pending.bytes_total
    } else {
        pending.expected_size
    };
    let stage = if importing {
        "正在导入版本文件…"
    } else {
        "等待 Steam 下载…"
    };
    json!({
        "active": true,
        "game": pending.game,
        "step": pending.step,
        "instance": pending.instance,
        "version_key": pending.version_key,
        "version_label": pending.version_label,
        "command": pending.command,
        "depot_dir": pending.depot_dir,
        "target_dir": pending.target_dir,
        "expected_size": pending.expected_size,
        "approx_size": pending.approx_size,
        "size_label": pending.size_label,
        "total_bytes": pending.last_size,
        "bytes_done": bytes_done,
        "bytes_total": bytes_total,
        "stage": stage,
        "error": "",
    })
}

/// 已经下载好的 Steam content 目录是否可以直接导入（用于复用上次未导入的下载）。
fn existing_download_complete(
    depot: &Path,
    meta: &GameMeta,
    version: &VersionOption,
) -> bool {
    if !depot.is_dir() || find_game_exe(depot, meta).is_none() {
        return false;
    }
    let total = total_size(depot);
    if total == 0 {
        return false;
    }
    match version.manifest {
        Some(_) => total.saturating_mul(1000) >= version.approx_size.saturating_mul(999),
        None => total >= version.approx_size.saturating_mul(80) / 100,
    }
}

// ---------- 实例扫描 ----------

fn saved_str(saved: &Option<Value>, key: &str) -> String {
    saved
        .as_ref()
        .and_then(|v| v.get(key))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn saved_u64(saved: &Option<Value>, key: &str) -> u64 {
    saved
        .as_ref()
        .and_then(|v| v.get(key))
        .and_then(Value::as_u64)
        .unwrap_or(0)
}

fn scan_instances(root: &Path, meta: &GameMeta) -> Vec<Value> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(root) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name.starts_with('$') {
            continue;
        }
        let saved: Option<Value> = fs::read_to_string(path.join(".km-instance.json"))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok());
        let exe = find_game_exe(&path, meta);
        if saved.is_none() && exe.is_none() {
            continue;
        }
        let exe_name = exe
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        out.push(json!({
            "name": name,
            "game": meta.key,
            "version_key": saved_str(&saved, "version_key"),
            "version_label": saved_str(&saved, "version_label"),
            "manifest": saved_str(&saved, "manifest"),
            "created_at": saved_u64(&saved, "created_at"),
            "path": path.to_string_lossy(),
            "has_exe": exe.is_some(),
            "exe_name": exe_name,
        }));
    }
    out.sort_by(|a, b| {
        let ca = a.get("created_at").and_then(Value::as_u64).unwrap_or(0);
        let cb = b.get("created_at").and_then(Value::as_u64).unwrap_or(0);
        cb.cmp(&ca).then_with(|| {
            let na = a.get("name").and_then(Value::as_str).unwrap_or("");
            let nb = b.get("name").and_then(Value::as_str).unwrap_or("");
            na.cmp(nb)
        })
    });
    out
}

fn versions_json() -> Value {
    let mut map = serde_json::Map::new();
    for meta in games() {
        let list: Vec<Value> = meta
            .versions
            .iter()
            .map(|version| {
                json!({
                    "key": version.key,
                    "label": version.label,
                    "description": version.description,
                    "manifest": version.manifest.unwrap_or(""),
                    "has_manifest": version.manifest.is_some(),
                    "size_bytes": version.approx_size,
                    "size_label": version.size_label,
                    "command": depot_command(meta, version),
                })
            })
            .collect();
        map.insert(meta.key.to_string(), json!(list));
    }
    Value::Object(map)
}

fn build_state(req: &Request) -> Value {
    let steam = steam_root();
    let current = request_game(req);
    let mut roots = serde_json::Map::new();
    let mut defaults = serde_json::Map::new();
    let mut instances = serde_json::Map::new();
    for meta in games() {
        let default = default_root(req, meta, steam.as_deref());
        let root = instance_root(req, meta, steam.as_deref());
        roots.insert(meta.key.to_string(), json!(root.to_string_lossy()));
        defaults.insert(meta.key.to_string(), json!(default.to_string_lossy()));
        instances.insert(meta.key.to_string(), json!(scan_instances(&root, meta)));
    }
    let pending = load_pending(req).filter(|p| !p.step.is_empty()).map(|mut p| {
        normalize_pending(req, &mut p);
        p
    });
    json!({
        "game": current,
        "steam_root": steam.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
        "steam_found": steam.is_some(),
        "roots": roots,
        "default_roots": defaults,
        "instances": instances,
        "pending": pending.as_ref().map(pending_view),
        "versions": versions_json(),
    })
}

// ---------- 动作实现 ----------

fn action_prepare_download(req: &Request) -> Value {
    if load_pending(req).is_some() {
        return json!({"message":"","refresh":false,"error":"已有下载任务正在进行，请等待完成或先取消。","data":null});
    }
    let game = request_game(req);
    let Some(meta) = game_meta(game) else {
        return json!({"message":"","refresh":false,"error":"未知游戏类型。","data":null});
    };
    let version_key = req.payload_str("version");
    let Some(version) = find_version(meta, version_key) else {
        return json!({"message":"","refresh":false,"error":"请选择要下载的游戏版本。","data":null});
    };
    let name = match safe_instance_name(version.key) {
        Ok(n) => n,
        Err(e) => return json!({"message":"","refresh":false,"error":e,"data":null}),
    };
    let Some(steam) = steam_root() else {
        return json!({"message":"","refresh":false,"error":"未检测到 Steam 客户端安装目录，请先安装并登录 Steam。","data":null});
    };
    let root = instance_root(req, meta, Some(&steam));
    let target = root.join(&name);
    if target.exists() {
        return json!({"message":"","refresh":false,"error":format!("该版本已存在：{name}，如需重新下载请先删除它。"),"data":null});
    }
    let depot_dir = depot_dir_for(meta, &steam);
    let manifest = version.manifest.unwrap_or("").to_string();
    let command = depot_command(meta, version);
    let expected_size = if version.manifest.is_some() {
        version.approx_size
    } else {
        0
    };
    let mut pending = Pending {
        game: meta.key.to_string(),
        instance: name.clone(),
        version_key: version.key.to_string(),
        version_label: version.label.to_string(),
        appid: meta.appid.to_string(),
        depot: meta.depot.to_string(),
        manifest: manifest.clone(),
        expected_size,
        approx_size: version.approx_size,
        size_label: version.size_label.to_string(),
        depot_dir: depot_dir.to_string_lossy().into_owned(),
        target_dir: target.to_string_lossy().into_owned(),
        created_ms: now_ms(),
        step: "waiting".to_string(),
        command: command.clone(),
        last_size: 0,
        stable_at_ms: 0,
        ..Default::default()
    };
    if existing_download_complete(&depot_dir, meta, version) {
        let total = total_size(&depot_dir);
        return match begin_import(req, &mut pending, total) {
            Ok(BeginImport::Done(message)) => json!({
                "message": message,
                "refresh": true,
                "error": "",
                "open_url": "",
                "data": {"active": false, "done": true}
            }),
            Ok(BeginImport::Importing(p)) => {
                let mut data = pending_view(&p);
                data["existing"] = json!(true);
                data["clipboard_ok"] = json!(false);
                json!({"message":"","refresh":false,"error":"","open_url":"","data":data})
            }
            Err(e) => json!({"message":"","refresh":false,"error":e,"data":null}),
        };
    }
    let clipboard_ok = set_clipboard_text(&command);
    if let Err(e) = save_pending(req, &pending) {
        return json!({"message":"","refresh":false,"error":e,"data":null});
    }
    let mut data = pending_view(&pending);
    data["existing"] = json!(false);
    data["clipboard_ok"] = json!(clipboard_ok);
    json!({
        "message": "",
        "refresh": false,
        "error": "",
        "open_url": "steam://open/console",
        "data": data,
    })
}

fn action_poll_task(req: &Request) -> Value {
    let Some(mut pending) = load_pending(req) else {
        return json!({"message":"","refresh":false,"error":"","data":{"active":false}});
    };
    let before_instance = pending.instance.clone();
    let before_target = pending.target_dir.clone();
    normalize_pending(req, &mut pending);
    if pending.instance != before_instance || pending.target_dir != before_target {
        let _ = save_pending(req, &pending);
    }
    if pending.step == "importing" {
        let marker = PathBuf::from(&pending.import_marker);
        let marker_ready = !pending.import_marker.trim().is_empty() && marker.is_file();
        if marker_ready {
            let target = PathBuf::from(&pending.target_dir);
            let exe_ok = game_meta(&pending.game)
                .and_then(|meta| find_game_exe(&target, meta))
                .is_some();
            if !exe_ok {
                clear_pending(req);
                let error =
                    "导入版本失败：目标目录里找不到游戏主程序，请检查磁盘空间或目录权限后重试。"
                        .to_string();
                return json!({
                    "message": "",
                    "refresh": true,
                    "error": error,
                    "data": {"active": false, "error": error}
                });
            }
            // robocopy /MOVE 后清理可能残留的源目录。
            let source = PathBuf::from(&pending.depot_dir);
            if source.exists() {
                let _ = fs::remove_dir_all(&source);
            }
            if let Err(e) = write_instance_meta(&target, &pending) {
                clear_pending(req);
                return json!({
                    "message": "",
                    "refresh": true,
                    "error": e,
                    "data": {"active": false, "error": e}
                });
            }
            let message = format!("版本已创建：{}", pending.instance);
            clear_pending(req);
            return json!({
                "message": message,
                "refresh": true,
                "error": "",
                "data": {"active": false, "done": true}
            });
        }
        // 自愈：旧版任务或中断的导入，源目录完整且目标不存在时重新尝试导入。
        // 新建的跨盘复制一定会留下 .bat 脚本，脚本还在说明 robocopy 正在运行，不能重复启动。
        let bat_path = if pending.import_marker.trim().is_empty() {
            PathBuf::new()
        } else {
            marker.with_extension("bat")
        };
        let job_running = !bat_path.as_os_str().is_empty() && bat_path.is_file();
        let source = PathBuf::from(&pending.depot_dir);
        let target = PathBuf::from(&pending.target_dir);
        if !job_running && !target.exists() {
            if let Some(meta) = game_meta(&pending.game) {
                if let Some(total) = pending_depot_ready(&source, meta, &pending) {
                    pending.import_marker.clear();
                    pending.step = "waiting".to_string();
                    pending.bytes_total = total;
                    pending.last_size = total;
                    return begin_import_json(req, &mut pending, total);
                }
            }
        }
        return json!({"message":"","refresh":false,"error":"","data": pending_view(&pending)});
    }
    let depot = PathBuf::from(&pending.depot_dir);
    let Some(meta) = game_meta(&pending.game) else {
        clear_pending(req);
        return json!({"message":"","refresh":false,"error":"任务已失效，请重新下载。","data":{"active":false}});
    };
    if depot.is_dir() && find_game_exe(&depot, meta).is_some() {
        let total = total_size(&depot);
        let now = now_ms();
        let complete = if pending.expected_size > 0 {
            total > 0
                && total == pending.last_size
                && total.saturating_mul(1000) >= pending.expected_size.saturating_mul(999)
        } else {
            let min_size = pending.approx_size.saturating_mul(80) / 100;
            if total != pending.last_size {
                pending.last_size = total;
                pending.stable_at_ms = now;
                let _ = save_pending(req, &pending);
                let mut data = pending_view(&pending);
                data["total_bytes"] = json!(total);
                return json!({"message":"","refresh":false,"error":"","data": data});
            }
            total >= min_size && now.saturating_sub(pending.stable_at_ms) >= 4000
        };
        if complete {
            pending.last_size = total;
            return begin_import_json(req, &mut pending, total);
        }
        if pending.expected_size > 0 && total != pending.last_size {
            pending.last_size = total;
            let _ = save_pending(req, &pending);
        }
        let mut data = pending_view(&pending);
        data["total_bytes"] = json!(total);
        return json!({"message":"","refresh":false,"error":"","data": data});
    }
    let total = if depot.is_dir() { total_size(&depot) } else { 0 };
    if total != pending.last_size {
        let now = now_ms();
        if pending.expected_size == 0 {
            pending.stable_at_ms = now;
        }
        pending.last_size = total;
        let _ = save_pending(req, &pending);
    }
    let mut data = pending_view(&pending);
    data["total_bytes"] = json!(total);
    json!({"message":"","refresh":false,"error":"","data": data})
}

fn action_copy_command(req: &Request) -> Value {
    let Some(pending) = load_pending(req) else {
        return json!({"message":"","refresh":false,"error":"没有正在进行的下载任务。"});
    };
    if set_clipboard_text(&pending.command) {
        json!({"message":"已复制下载命令","refresh":false,"error":""})
    } else {
        json!({"message":"","refresh":false,"error":"复制到剪贴板失败，请手动输入命令。"})
    }
}

fn action_open_console() -> Value {
    json!({"message":"","refresh":false,"error":"","open_url":"steam://open/console"})
}

fn action_cancel_task(req: &Request) -> Value {
    let Some(pending) = load_pending(req) else {
        return json!({"message":"","refresh":false,"error":"没有正在进行的任务。"});
    };
    if pending.step == "importing" {
        return json!({"message":"","refresh":false,"error":"正在导入版本，暂时无法取消。"});
    }
    clear_pending(req);
    json!({"message":"已取消创建任务","refresh":true,"error":""})
}

fn action_launch(req: &Request) -> Value {
    let game = request_game(req);
    let Some(meta) = game_meta(game) else {
        return json!({"message":"","refresh":false,"error":"未知游戏类型。"});
    };
    let name = match safe_instance_name(req.payload_str("name")) {
        Ok(n) => n,
        Err(e) => return json!({"message":"","refresh":false,"error":e}),
    };
    let steam = steam_root();
    let root = instance_root(req, meta, steam.as_deref());
    let dir = root.join(&name);
    if !dir.is_dir() {
        return json!({"message":"","refresh":false,"error":format!("版本不存在：{name}")});
    }
    let Some(exe) = find_game_exe(&dir, meta) else {
        return json!({"message":"","refresh":false,"error":"版本目录里找不到游戏主程序。"});
    };
    if let Err(e) = ensure_steam_appid(&dir, meta) {
        return json!({"message":"","refresh":false,"error":e});
    }
    match std::process::Command::new(&exe).current_dir(&dir).spawn() {
        Ok(_) => json!({"message":format!("已启动版本：{name}"),"refresh":false,"error":""}),
        Err(e) => json!({"message":"","refresh":false,"error":format!("启动失败：{e}")}),
    }
}

fn action_open_instance(req: &Request) -> Value {
    let game = request_game(req);
    let Some(meta) = game_meta(game) else {
        return json!({"message":"","refresh":false,"error":"未知游戏类型。"});
    };
    let name = match safe_instance_name(req.payload_str("name")) {
        Ok(n) => n,
        Err(e) => return json!({"message":"","refresh":false,"error":e}),
    };
    let steam = steam_root();
    let root = instance_root(req, meta, steam.as_deref());
    let dir = root.join(&name);
    if !dir.is_dir() {
        return json!({"message":"","refresh":false,"error":format!("版本不存在：{name}")});
    }
    json!({
        "message": "",
        "refresh": false,
        "error": "",
        "open_url": dir.to_string_lossy()
    })
}

fn action_open_root(req: &Request) -> Value {
    let game = request_game(req);
    let Some(meta) = game_meta(game) else {
        return json!({"message":"","refresh":false,"error":"未知游戏类型。"});
    };
    let steam = steam_root();
    let root = instance_root(req, meta, steam.as_deref());
    if let Err(e) = fs::create_dir_all(&root) {
        return json!({"message":"","refresh":false,"error":format!("创建版本目录失败：{e}")});
    }
    json!({
        "message": "",
        "refresh": false,
        "error": "",
        "open_url": root.to_string_lossy()
    })
}

fn action_delete_instance(req: &Request) -> Value {
    let game = request_game(req);
    let Some(meta) = game_meta(game) else {
        return json!({"message":"","refresh":false,"error":"未知游戏类型。"});
    };
    let name = match safe_instance_name(req.payload_str("name")) {
        Ok(n) => n,
        Err(e) => return json!({"message":"","refresh":false,"error":e}),
    };
    if let Some(pending) = load_pending(req) {
        if pending.game == meta.key && pending.instance == name {
            return json!({"message":"","refresh":false,"error":"正在下载或导入该版本，请先取消任务。"});
        }
    }
    let steam = steam_root();
    let root = instance_root(req, meta, steam.as_deref());
    let dir = root.join(&name);
    if !dir.is_dir() {
        return json!({"message":"","refresh":false,"error":format!("版本不存在：{name}")});
    }
    let trash = root.join(format!(".deleting-{}-{}", std::process::id(), now_ms()));
    if let Err(e) = fs::rename(&dir, &trash) {
        return json!({"message":"","refresh":false,"error":format!("删除失败：{e}")});
    }
    if spawn_remove_dir(&trash).is_err() {
        let _ = fs::remove_dir_all(&trash);
    }
    json!({"message":format!("已删除版本：{name}"),"refresh":true,"error":""})
}

fn action_set_root(req: &Request) -> Value {
    let game = request_game(req);
    let Some(meta) = game_meta(game) else {
        return json!({"message":"","refresh":false,"error":"未知游戏类型。"});
    };
    let raw = req.payload_str("path").trim().trim_matches('"');
    if raw.is_empty() {
        return json!({"message":"","refresh":false,"error":"版本存放目录不能为空。"});
    }
    let path = real_path_case(Path::new(raw));
    if !path.is_absolute() {
        return json!({"message":"","refresh":false,"error":"请输入完整的绝对路径，例如 D:\\Games\\Versions。"});
    }
    if let Err(e) = fs::create_dir_all(&path) {
        return json!({"message":"","refresh":false,"error":format!("无法创建目录：{e}")});
    }
    let mut cfg = load_config(req);
    cfg.roots
        .insert(meta.key.to_string(), path.to_string_lossy().into_owned());
    match save_config(req, &cfg) {
        Ok(()) => json!({"message":"版本存放目录已更新","refresh":true,"error":""}),
        Err(e) => json!({"message":"","refresh":false,"error":e}),
    }
}

// ---------- C ABI 导出 ----------

fn into_c(json: String) -> *mut c_char {
    match CString::new(json) {
        Ok(s) => s.into_raw(),
        Err(_) => CString::new("{}").unwrap().into_raw(),
    }
}

unsafe fn read_json(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    CStr::from_ptr(ptr).to_string_lossy().into_owned()
}

/// 内嵌在 DLL 里的 WebView 界面资源：分发时只需一个 plugin.dll，用户看不到 HTML/JS/CSS 源码。
const UI_FILES: &[(&str, &[u8])] = &[
    ("index.html", include_bytes!("../ui/index.html")),
    ("style.css", include_bytes!("../ui/style.css")),
    ("app.js", include_bytes!("../ui/app.js")),
    (
        "icons/hollow-knight.png",
        include_bytes!("../ui/icons/hollow-knight.png"),
    ),
    ("icons/silksong.png", include_bytes!("../ui/icons/silksong.png")),
];

/// 宿主通过自定义协议向 DLL 请求界面资源。
/// `name` 为相对 UI 根目录的路径，返回静态数据指针并写入长度；找不到返回空指针。
#[no_mangle]
pub unsafe extern "C" fn km_plugin_ui(name: *const c_char, out_len: *mut usize) -> *const u8 {
    if !out_len.is_null() {
        *out_len = 0;
    }
    let raw = read_json(name);
    let rel = raw.trim().trim_start_matches('/');
    let rel = rel.strip_prefix("./").unwrap_or(rel);
    let rel = if rel.is_empty() { "index.html" } else { rel };
    if rel.contains("..") || rel.contains('\\') {
        return std::ptr::null();
    }
    for (path, bytes) in UI_FILES {
        if *path == rel {
            if !out_len.is_null() {
                *out_len = bytes.len();
            }
            return bytes.as_ptr();
        }
    }
    std::ptr::null()
}

#[no_mangle]
pub extern "C" fn km_plugin_info() -> *mut c_char {
    into_c(
        json!({
            "id": "game-instances",
            "name": "游戏多版本管理器",
            "version": "1.0.12",
            "game": "both",
            "description": "通过 Steam 下载空洞骑士 / 丝之歌的不同版本，每个版本独立保存、随时启动，不影响原版游戏。"
        })
        .to_string(),
    )
}

#[no_mangle]
pub extern "C" fn km_plugin_view(ctx_json: *const c_char) -> *mut c_char {
    let _ = unsafe { read_json(ctx_json) };
    into_c(json!({"title": "游戏多版本管理器", "sections": []}).to_string())
}

#[no_mangle]
pub extern "C" fn km_plugin_action(req_json: *const c_char) -> *mut c_char {
    let json = unsafe { read_json(req_json) };
    let req: Request = serde_json::from_str(&json).unwrap_or_default();
    let result = match req.action.as_str() {
        "state" => json!({"message":"","refresh":false,"error":"","data": build_state(&req)}),
        "prepare_download" => action_prepare_download(&req),
        "poll_task" => action_poll_task(&req),
        "copy_command" => action_copy_command(&req),
        "open_console" => action_open_console(),
        "cancel_task" => action_cancel_task(&req),
        "launch_instance" => action_launch(&req),
        "open_instance" => action_open_instance(&req),
        "open_root" => action_open_root(&req),
        "delete_instance" => action_delete_instance(&req),
        "set_root" => action_set_root(&req),
        "refresh" => json!({"message":"","refresh":true,"error":""}),
        other => json!({"message":"","refresh":false,"error":format!("未知动作：{other}")}),
    };
    into_c(result.to_string())
}

#[no_mangle]
pub unsafe extern "C" fn km_plugin_free(ptr: *mut c_char) {
    if !ptr.is_null() {
        drop(CString::from_raw(ptr));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_base(tag: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!(
            "km-instances-{tag}-{}-{}",
            now_ms(),
            std::process::id()
        ));
        fs::create_dir_all(&base).unwrap();
        base
    }

    #[test]
    fn embedded_ui_exposes_index_and_icons() {
        let mut len = 0usize;
        let name = CString::new("index.html").unwrap();
        let ptr = unsafe { km_plugin_ui(name.as_ptr(), &mut len) };
        assert!(!ptr.is_null());
        let html = unsafe { std::slice::from_raw_parts(ptr, len) };
        assert!(String::from_utf8_lossy(html).contains("游戏多版本管理器"));
        let icon = CString::new("/icons/hollow-knight.png").unwrap();
        let ptr = unsafe { km_plugin_ui(icon.as_ptr(), &mut len) };
        assert!(!ptr.is_null());
        assert_eq!(len, include_bytes!("../ui/icons/hollow-knight.png").len());
        let bad = CString::new("../Cargo.toml").unwrap();
        let ptr = unsafe { km_plugin_ui(bad.as_ptr(), &mut len) };
        assert!(ptr.is_null());
    }

    #[test]
    fn info_is_valid_json_for_both_games() {
        let ptr = km_plugin_info();
        let value: Value = serde_json::from_str(&unsafe { read_json(ptr) }).unwrap();
        assert_eq!(value["id"], "game-instances");
        assert_eq!(value["game"], "both");
        unsafe { km_plugin_free(ptr) };
    }

    #[test]
    fn version_lists_cover_both_games() {
        let meta_hk = game_meta("hk").unwrap();
        let meta_ss = game_meta("ss").unwrap();
        assert!(meta_hk.versions.len() >= 4);
        assert!(meta_ss.versions.len() >= 3);
        assert!(find_version(meta_hk, "1.5.78.11833").is_some());
        assert!(find_version(meta_ss, "1.0.30000").is_some());
        assert!(find_version(meta_hk, "missing").is_none());
        // 与 Steam 属性页版本顺序一致：默认公开版本、public-beta、旧版本
        let ss_keys: Vec<&str> = meta_ss.versions.iter().map(|v| v.key).collect();
        assert_eq!(ss_keys, vec!["public", "public-beta", "1.0.30000"]);
    }

    #[test]
    fn depot_commands_include_manifest_only_when_needed() {
        let hk = game_meta("hk").unwrap();
        let public = find_version(hk, "public").unwrap();
        assert_eq!(depot_command(hk, public), "download_depot 367520 367521");
        let old = find_version(hk, "1.5.78.11833").unwrap();
        assert_eq!(
            depot_command(hk, old),
            "download_depot 367520 367521 4539921744901848404"
        );
        let ss = game_meta("ss").unwrap();
        let ss_old = find_version(ss, "1.0.30000").unwrap();
        assert_eq!(
            depot_command(ss, ss_old),
            "download_depot 1030300 1030301 4421626056705534276"
        );
    }

    #[test]
    fn instance_names_are_validated() {
        assert!(safe_instance_name("1.5.78 原版").is_ok());
        assert!(safe_instance_name("Silksong_Test-1").is_ok());
        assert!(safe_instance_name("").is_err());
        assert!(safe_instance_name("../evil").is_err());
        assert!(safe_instance_name("a/b").is_err());
        assert!(safe_instance_name(".hidden").is_err());
        assert!(safe_instance_name("CON").is_err());
        assert!(safe_instance_name("bad:name").is_err());
    }

    #[test]
    fn rename_import_moves_depot_into_instance_and_writes_meta() {
        let base = temp_base("import");
        let source = base.join("depot_367521");
        fs::create_dir_all(source.join("hollow_knight_Data")).unwrap();
        fs::write(source.join("hollow_knight.exe"), b"exe").unwrap();
        fs::write(source.join("hollow_knight_Data").join("a.bin"), b"data").unwrap();
        let target = base.join("instances").join("1.5.78 原版");
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        let pending = Pending {
            game: "hk".to_string(),
            instance: "1.5.78 原版".to_string(),
            version_key: "1.5.78.11833".to_string(),
            version_label: "1.5.78.11833".to_string(),
            manifest: "4539921744901848404".to_string(),
            depot_dir: source.to_string_lossy().into_owned(),
            target_dir: target.to_string_lossy().into_owned(),
            created_ms: 123,
            ..Default::default()
        };
        fs::rename(&source, &target).unwrap();
        write_instance_meta(&target, &pending).unwrap();
        assert!(!source.exists());
        assert!(target.join("hollow_knight.exe").is_file());
        assert!(target.join("hollow_knight_Data").join("a.bin").is_file());
        let meta: Value =
            serde_json::from_str(&fs::read_to_string(target.join(".km-instance.json")).unwrap())
                .unwrap();
        assert_eq!(meta["name"], "1.5.78 原版");
        assert_eq!(meta["game"], "hk");
        assert_eq!(meta["version_key"], "1.5.78.11833");
        assert_eq!(meta["manifest"], "4539921744901848404");
        assert_eq!(
            fs::read_to_string(target.join("steam_appid.txt")).unwrap(),
            "367520"
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn real_path_case_restores_disk_casing() {
        let base = temp_base("case");
        let dir = base.join("Programs").join("Steam");
        fs::create_dir_all(&dir).unwrap();
        let lower = base.join("programs").join("steam");
        let resolved = real_path_case(&lower);
        assert_eq!(resolved.file_name().and_then(|n| n.to_str()), Some("Steam"));
        assert_eq!(
            resolved
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str()),
            Some("Programs")
        );
        // 尚未创建的尾部保持原有写法
        let missing = lower
            .join("KnightModderInstances")
            .join("HollowKnight");
        let resolved_missing = real_path_case(&missing);
        assert_eq!(
            resolved_missing.file_name().and_then(|n| n.to_str()),
            Some("HollowKnight")
        );
        assert_eq!(
            resolved_missing
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str()),
            Some("KnightModderInstances")
        );
        // 盘符大写
        let drive = real_path_case(Path::new(r"d:\nonexistent-km-test-dir"));
        assert!(drive.to_string_lossy().starts_with(r"D:\"));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn steam_appid_is_kept_in_sync_with_game() {
        let base = temp_base("appid");
        let hk = game_meta("hk").unwrap();
        let ss = game_meta("ss").unwrap();
        ensure_steam_appid(&base, hk).unwrap();
        assert_eq!(fs::read_to_string(base.join("steam_appid.txt")).unwrap(), "367520");
        // 旧的/错误的 appid 会被纠正
        fs::write(base.join("steam_appid.txt"), "480").unwrap();
        ensure_steam_appid(&base, hk).unwrap();
        assert_eq!(fs::read_to_string(base.join("steam_appid.txt")).unwrap(), "367520");
        ensure_steam_appid(&base, ss).unwrap();
        assert_eq!(fs::read_to_string(base.join("steam_appid.txt")).unwrap(), "1030300");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn existing_download_detection_respects_version_and_exe() {
        let base = temp_base("existing");
        let hk = game_meta("hk").unwrap();
        let version = find_version(hk, "1.5.78.11833").unwrap();
        let depot = base.join("depot");
        fs::create_dir_all(&depot).unwrap();
        fs::write(depot.join("data.bin"), b"data").unwrap();
        assert!(!existing_download_complete(&depot, hk, version));
        fs::write(depot.join("hollow_knight.exe"), b"exe").unwrap();
        // 文件太小，未达到版本体积要求
        assert!(!existing_download_complete(&depot, hk, version));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn scan_lists_instances_with_game_info() {
        let base = temp_base("scan");
        let root = base.join("instances");
        let hk = game_meta("hk").unwrap();
        let one = root.join("原版 1.5.78");
        fs::create_dir_all(&one).unwrap();
        fs::write(one.join("hollow_knight.exe"), b"exe").unwrap();
        fs::write(
            one.join(".km-instance.json"),
            r#"{"name":"原版 1.5.78","game":"hk","version_key":"1.5.78.11833","version_label":"1.5.78.11833","manifest":"111","created_at":999}"#,
        )
        .unwrap();
        // 不是实例的普通文件夹不列出
        fs::create_dir_all(root.join("notes")).unwrap();
        let list = scan_instances(&root, hk);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["name"], "原版 1.5.78");
        assert_eq!(list[0]["version_label"], "1.5.78.11833");
        assert_eq!(list[0]["has_exe"], true);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn state_reports_versions_for_both_games() {
        let req = Request::default();
        let state = build_state(&req);
        assert!(state["versions"]["hk"].as_array().unwrap().len() >= 4);
        assert!(state["versions"]["ss"].as_array().unwrap().len() >= 3);
        assert_eq!(state["game"], "hk");
    }
}
