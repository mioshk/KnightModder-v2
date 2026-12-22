//! Custom Knight 皮肤安装器 —— 插件包 DLL（cdylib）+ 自带 WebView2 界面。
//!
//! 全部逻辑都在 DLL 内：解压皮肤包、识别 PNG、同名备份、装进
//! `<游戏目录>/hollow_knight_Data/Managed/Mods/Custom Knight/Skins`、
//! 扫描列表、移除皮肤。插件包 = plugin.json + plugin.dll + ui/ 目录，
//! 界面由插件自己的 HTML/CSS/JS 在宿主内嵌的 WebView2 里渲染，通过
//! km.invoke 调 DLL 的 km_plugin_action 拿数据；DLL 只和宿主约定 4 个 C ABI 函数。
//!
//! 注意：这是 cdylib 库，不链接 gpui；编译产物为 customknight_skins.dll，
//! 打包进插件包时命名为 plugin.dll。

use serde::Deserialize;
use std::collections::HashSet;
use std::ffi::{CStr, CString};
use std::fs;
use std::os::raw::c_char;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static STAGE_SEQ: AtomicU64 = AtomicU64::new(0);

/// 皮肤目录教程：插件内按钮交给宿主用系统浏览器打开。
const SKIN_INDEX_URL: &str = "https://www.yuque.com/u56387201/gpl4og/qye9v17w3uyd3571";

/// 在线模组目录里的精确 Name：交给宿主走一键安装，插件不自己下载、不记手动安装。
const CUSTOM_KNIGHT_MOD_NAME: &str = "Custom Knight";
const SATCHEL_MOD_NAME: &str = "Satchel";

// ---------- 传给 DLL 的 JSON ----------

#[derive(Deserialize, Default)]
struct Context {
    #[serde(default)]
    game_path: String,
    #[serde(default)]
    app_dir: String,
    #[serde(default)]
    plugin_dir: String,
}

#[derive(Deserialize, Default)]
struct Request {
    #[serde(default)]
    action: String,
    #[serde(default)]
    arg: String,
    /// 宿主行内输入框提交的新值（例如重命名后的名称）。
    #[serde(default)]
    value: String,
    #[serde(default)]
    path: String,
    /// WebView 界面调用 actions 时携带的原始 payload（多选安装读取 paths）。
    #[serde(default)]
    payload: serde_json::Value,
    #[serde(default)]
    game_path: String,
    #[serde(default)]
    app_dir: String,
    #[serde(default)]
    plugin_dir: String,
}

// ---------- 皮肤逻辑（全部在 DLL 内） ----------

fn stamp() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn mods_root(game_path: &str) -> Result<PathBuf, String> {
    if game_path.trim().is_empty() {
        return Err("宿主没有传入游戏路径，请先在 KnightModder 里选择空洞骑士目录。".to_string());
    }
    Ok(Path::new(game_path)
        .join("hollow_knight_Data")
        .join("Managed")
        .join("Mods"))
}

fn skins_root(game_path: &str) -> Result<PathBuf, String> {
    Ok(mods_root(game_path)?.join("Custom Knight").join("Skins"))
}

/// 检查 Mods 根目录或指定子目录里有没有 `<prefix>*.dll`（忽略备份文件）。
fn mod_dir_has_dll(mods: &Path, folder: &str, prefix: &str) -> bool {
    let dir = if folder.is_empty() {
        mods.to_path_buf()
    } else {
        mods.join(folder)
    };
    fs::read_dir(dir)
        .ok()
        .map(|entries| {
            entries.flatten().any(|entry| {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                path.is_file()
                    && name.starts_with(prefix)
                    && name.ends_with(".dll")
                    && !name.contains(".bak")
            })
        })
        .unwrap_or(false)
}

/// 检测 Custom Knight Mod 本体：兼容带空格和不带空格两种历史目录名。
fn custom_knight_installed(game_path: &str) -> bool {
    let Ok(mods) = mods_root(game_path) else {
        return false;
    };
    mod_dir_has_dll(&mods, "Custom Knight", "customknight")
        || mod_dir_has_dll(&mods, "CustomKnight", "customknight")
        || mod_dir_has_dll(&mods, "", "customknight")
}

/// Satchel 是 Custom Knight 的依赖库，缺了也要能一键补上。
fn satchel_installed(game_path: &str) -> bool {
    let Ok(mods) = mods_root(game_path) else {
        return false;
    };
    mod_dir_has_dll(&mods, "Satchel", "satchel") || mod_dir_has_dll(&mods, "", "satchel")
}

fn mods_ready(game_path: &str) -> bool {
    custom_knight_installed(game_path) && satchel_installed(game_path)
}

fn safe_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains(".bak-")
}

fn count_png(dir: &Path) -> usize {
    fs::read_dir(dir)
        .ok()
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| {
                    let path = entry.path();
                    path.is_file()
                        && path
                            .extension()
                            .and_then(|e| e.to_str())
                            .map(|e| e.eq_ignore_ascii_case("png"))
                            .unwrap_or(false)
                })
                .count()
        })
        .unwrap_or(0)
}

/// 一个皮肤条目：名称、PNG 数量、是否有 Knight.png（封面统一从 Knight.png 裁切）。
struct SkinEntry {
    name: String,
    png_count: usize,
    has_knight: bool,
}

fn scan_skins(root: &Path) -> Vec<SkinEntry> {
    let mut skins = Vec::new();
    let Ok(entries) = fs::read_dir(root) else {
        return skins;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !safe_name(&name) {
            continue;
        }
        let png_count = count_png(&path);
        if png_count > 0 {
            // 封面统一从 Knight.png 图集裁切，不再使用 orbicon.png。
            let has_knight = path.join("Knight.png").is_file();
            skins.push(SkinEntry {
                name,
                png_count,
                has_knight,
            });
        }
    }
    skins.sort_by(|a, b| a.name.cmp(&b.name));
    skins
}

/// zip 条目名：Windows 下大量中文压缩包用 GBK 编码且不写 UTF-8 标志位，
/// 直接按 UTF-8/CP437 解码会变成乱码，这里优先 UTF-8，再尝试 GBK。
fn decode_zip_name(raw: &[u8], fallback: &str) -> String {
    if let Ok(text) = std::str::from_utf8(raw) {
        return text.to_string();
    }
    let (decoded, _, had_errors) = encoding_rs::GBK.decode(raw);
    if !had_errors {
        return decoded.into_owned();
    }
    fallback.to_string()
}

/// 把解码后的 zip 路径整理成安全的相对路径：拒绝 `..`，去掉绝对路径前缀与非法字符。
fn zip_relative_path(name: &str) -> Option<PathBuf> {
    let normalized = name.replace('\\', "/");
    let mut out = PathBuf::new();
    for part in normalized.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return None;
        }
        let mut clean = String::new();
        for ch in part.chars() {
            if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '|' | '?' | '*') {
                clean.push('_');
            } else {
                clean.push(ch);
            }
        }
        let clean = clean.trim_end_matches(['.', ' ']).to_string();
        if clean.is_empty() {
            continue;
        }
        out.push(clean);
    }
    if out.as_os_str().is_empty() {
        None
    } else {
        Some(out)
    }
}

fn unzip_to(zip_path: &Path, dest: &Path) -> Result<(), String> {
    let file = fs::File::open(zip_path).map_err(|e| format!("打开压缩包失败：{e}"))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| format!("解析压缩包失败：{e}"))?;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("读取压缩包条目失败：{e}"))?;
        let decoded = decode_zip_name(entry.name_raw(), entry.name());
        let Some(rel) = zip_relative_path(&decoded) else {
            continue;
        };
        let out = dest.join(rel);
        let is_dir = entry.is_dir() || decoded.ends_with('/') || decoded.ends_with('\\');
        if is_dir {
            fs::create_dir_all(&out).map_err(|e| format!("创建目录失败：{e}"))?;
            continue;
        }
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("创建目录失败：{e}"))?;
        }
        let mut writer = fs::File::create(&out).map_err(|e| format!("写入失败：{e}"))?;
        std::io::copy(&mut entry, &mut writer).map_err(|e| format!("解压失败：{e}"))?;
    }
    Ok(())
}

/// 按文件头识别压缩格式，识别不出时再看扩展名，兼容改过扩展名的压缩包。
fn archive_kind(source: &Path) -> &'static str {
    let mut magic = [0u8; 8];
    if let Ok(mut file) = fs::File::open(source) {
        use std::io::Read;
        if file.read_exact(&mut magic).is_ok() {
            if &magic[0..4] == b"PK\x03\x04" || &magic[0..4] == b"PK\x05\x06" || &magic[0..4] == b"PK\x07\x08" {
                return "zip";
            }
            if &magic[0..6] == b"7z\xBC\xAF\x27\x1C" {
                return "7z";
            }
            if &magic[0..4] == b"Rar!" {
                return "rar";
            }
        }
    }
    match source
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "zip" => "zip",
        "7z" => "7z",
        "rar" => "rar",
        _ => "unknown",
    }
}

/// 按扩展名/文件头把 zip / 7z / rar 解压到 dest。纯 Rust，无外部程序。
fn extract_archive(source: &Path, dest: &Path) -> Result<(), String> {
    match archive_kind(source) {
        "zip" => unzip_to(source, dest),
        "7z" => sevenz_rust2::decompress_file(source, dest)
            .map_err(|e| format!("解压 7z 失败：{e}")),
        "rar" => {
            let mut reader = rar_rs::ArchiveReader::open(source)
                .map_err(|e| format!("打开 rar 失败：{e}"))?;
            reader
                .extract_all(dest)
                .map(|_| ())
                .map_err(|e| format!("解压 rar 失败：{e}"))
        }
        _ => Err("不支持的压缩包格式，请选择 .zip / .7z / .rar。".to_string()),
    }
}

fn copy_recursive(from: &Path, to: &Path) -> std::io::Result<()> {
    if from.is_dir() {
        fs::create_dir_all(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if is_junk_entry_name(&name) {
                continue;
            }
            copy_recursive(&entry.path(), &to.join(entry.file_name()))?;
        }
    } else {
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(from, to)?;
    }
    Ok(())
}

/// 系统/压缩工具生成的垃圾目录与文件，不算皮肤内容。
fn is_junk_entry_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    name.starts_with('.')
        || lower == "__macosx"
        || lower == "thumbs.db"
        || lower == "desktop.ini"
        || lower == "$recycle.bin"
        || lower == "system volume information"
}

/// 典型的 Custom Knight 皮肤贴图文件名（小写）。用来区分真正的皮肤文件夹和预览/截图目录。
const KNOWN_SKIN_FILES: &[&str] = &[
    "knight.png",
    "hatchling.png",
    "sprint.png",
    "vs.png",
    "hud.png",
    "orbfull.png",
    "orbicon.png",
    "geo.png",
    "wraiths.png",
    "voidspells.png",
];

fn direct_skin_stats(dir: &Path) -> (usize, usize) {
    let mut pngs = 0usize;
    let mut known = 0usize;
    let Ok(entries) = fs::read_dir(dir) else {
        return (0, 0);
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if is_junk_entry_name(&file_name) {
            continue;
        }
        let lower = file_name.to_ascii_lowercase();
        if lower.ends_with(".png") {
            pngs += 1;
            if KNOWN_SKIN_FILES.contains(&lower.as_str()) {
                known += 1;
            }
        }
    }
    (pngs, known)
}

fn looks_like_preview_dir(name: &str) -> bool {
    let lower = name.to_lowercase();
    ["preview", "screenshot", "screen shot", "预览", "截图", "宣传", "效果图"]
        .iter()
        .any(|key| lower.contains(key))
}

struct SkinCandidate {
    name: String,
    path: PathBuf,
}

fn candidate_name(base: &Path, dir: &Path, archive_stem: &str) -> String {
    if dir == base {
        archive_stem.to_string()
    } else {
        dir.file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.trim().is_empty())
            .unwrap_or(archive_stem)
            .to_string()
    }
}

/// 在解压结果里找皮肤文件夹：
/// - 含有 Knight.png / HUD.png 等已知皮肤贴图的目录视为强候选，找到后不再往下钻
///   （避免把皮肤内部的 SaveHud、Swap 等子目录当成独立皮肤）；
/// - 强候选存在时忽略普通的 PNG 目录（比如预览截图目录）；
/// - 没有强候选时才退回“顶层直接含 PNG 的目录”作为弱候选（排除预览/截图目录）；
/// - 支持外面套任意层文件夹、根目录直接就是皮肤、以及一个压缩包里有多个皮肤。
fn scan_skin_candidates(
    base: &Path,
    dir: &Path,
    archive_stem: &str,
    strong: &mut Vec<SkinCandidate>,
    weak: &mut Vec<SkinCandidate>,
) {
    if !dir.is_dir() {
        return;
    }
    let dir_name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if dir != base && is_junk_entry_name(dir_name) {
        return;
    }
    let (pngs, known) = direct_skin_stats(dir);
    if known > 0 {
        strong.push(SkinCandidate {
            name: candidate_name(base, dir, archive_stem),
            path: dir.to_path_buf(),
        });
        return;
    }
    let mut children: Vec<PathBuf> = fs::read_dir(dir)
        .ok()
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.is_dir())
                .filter(|path| {
                    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    !is_junk_entry_name(name)
                })
                .collect()
        })
        .unwrap_or_default();
    children.sort();
    let mut child_strong = Vec::new();
    let mut child_weak = Vec::new();
    for child in children {
        scan_skin_candidates(base, &child, archive_stem, &mut child_strong, &mut child_weak);
    }
    if !child_strong.is_empty() {
        strong.extend(child_strong);
        return;
    }
    if pngs > 0 {
        let name = candidate_name(base, dir, archive_stem);
        if dir == base || !looks_like_preview_dir(&name) {
            weak.push(SkinCandidate {
                name,
                path: dir.to_path_buf(),
            });
        }
        return;
    }
    weak.extend(child_weak);
}

fn sanitize_skin_folder_name(raw: &str) -> String {
    let mut clean = String::new();
    for ch in raw.trim().chars() {
        if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
            clean.push('_');
        } else {
            clean.push(ch);
        }
    }
    let mut clean = clean.trim().trim_end_matches(['.', ' ']).trim().to_string();
    if clean == "." || clean == ".." {
        clean.clear();
    }
    if clean.contains(".bak-") {
        clean = clean.replace(".bak-", ".bak_");
    }
    if clean.chars().count() > 100 {
        clean = clean
            .chars()
            .take(100)
            .collect::<String>()
            .trim_end_matches(['.', ' '])
            .to_string();
    }
    let upper = clean.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
    let reserved = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.len() == 4
            && upper[3..].chars().all(|c| c.is_ascii_digit()));
    if reserved {
        clean = format!("Skin_{clean}");
    }
    if !safe_name(&clean) || clean.starts_with('.') {
        "Skin".to_string()
    } else {
        clean
    }
}

fn unique_skin_name(desired: &str, parent_hint: &str, used: &mut HashSet<String>) -> String {
    let key = desired.to_ascii_lowercase();
    let mut name = desired.to_string();
    if used.contains(&key) {
        let hint = sanitize_skin_folder_name(parent_hint);
        if parent_hint.trim().is_empty() || hint == "Skin" {
            let mut n = 2usize;
            loop {
                let alt = format!("{desired} ({n})");
                if !used.contains(&alt.to_ascii_lowercase()) {
                    name = alt;
                    break;
                }
                n += 1;
            }
        } else {
            let alt = format!("{desired} ({hint})");
            if used.contains(&alt.to_ascii_lowercase()) {
                let mut n = 2usize;
                loop {
                    let alt2 = format!("{alt} {n}");
                    if !used.contains(&alt2.to_ascii_lowercase()) {
                        name = alt2;
                        break;
                    }
                    n += 1;
                }
            } else {
                name = alt;
            }
        }
    }
    used.insert(name.to_ascii_lowercase());
    name
}

/// 只返回在线模组目录里的精确 Name，由宿主走一键安装；插件绝不自己下载或记为手动安装。
/// Custom Knight 的目录项已经声明依赖 Satchel，装它时会按依赖计划一并装好 Satchel。
fn missing_online_mods(game_path: &str) -> Vec<&'static str> {
    if !custom_knight_installed(game_path) {
        vec![CUSTOM_KNIGHT_MOD_NAME]
    } else if !satchel_installed(game_path) {
        vec![SATCHEL_MOD_NAME]
    } else {
        Vec::new()
    }
}

fn install_skin(game_path: &str, source: &str) -> Result<String, String> {
    let root = skins_root(game_path)?;
    let source = Path::new(source);
    if !source.exists() {
        return Err(format!("文件不存在：{}", source.display()));
    }
    if !source.is_file() {
        return Err("请选择皮肤压缩包文件（.zip / .7z / .rar）。".to_string());
    }
    fs::create_dir_all(&root).map_err(|e| format!("创建皮肤目录失败：{e}"))?;
    let mark = stamp();
    let seq = STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
    let stage = std::env::temp_dir().join(format!(
        "km-skin-{mark}-{}-{seq}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&stage);
    let result = (|| -> Result<String, String> {
        fs::create_dir_all(&stage).map_err(|e| format!("创建临时目录失败：{e}"))?;
        extract_archive(source, &stage)?;
        let archive_stem = source
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Skin");
        let mut strong = Vec::new();
        let mut weak = Vec::new();
        scan_skin_candidates(&stage, &stage, archive_stem, &mut strong, &mut weak);
        let mut candidates = if !strong.is_empty() { strong } else { weak };
        if candidates.is_empty() {
            return Err(
                "压缩包里找不到皮肤文件（缺少 Knight.png 等皮肤贴图，或皮肤文件夹里没有 PNG）。请确认压缩包内容后重试。"
                    .to_string(),
            );
        }
        candidates.sort_by(|a, b| a.path.cmp(&b.path));
        let mut used = HashSet::new();
        let mut names = Vec::new();
        for candidate in candidates {
            let parent_hint = match candidate.path.parent() {
                Some(parent) if parent != stage => parent
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_string(),
                _ => String::new(),
            };
            let desired = sanitize_skin_folder_name(&candidate.name);
            let name = unique_skin_name(&desired, &parent_hint, &mut used);
            let dest = root.join(&name);
            if dest.exists() {
                let backup = root.join(format!("{name}.bak-{mark}"));
                fs::rename(&dest, &backup)
                    .map_err(|e| format!("备份旧皮肤「{name}」失败：{e}"))?;
            }
            copy_recursive(&candidate.path, &dest)
                .map_err(|e| format!("安装皮肤「{name}」失败：{e}"))?;
            names.push(name);
        }
        Ok(format!("皮肤已安装：{}", names.join("、")))
    })();
    let _ = fs::remove_dir_all(&stage);
    result
}

/// 依次安装多个皮肤压缩包；单包失败不影响其余压缩包，返回（已安装皮肤名，失败说明）。
fn install_skins(game_path: &str, paths: &[String]) -> (Vec<String>, Vec<String>) {
    let mut installed = Vec::new();
    let mut failures = Vec::new();
    for raw in paths {
        let raw = raw.trim();
        if raw.is_empty() {
            continue;
        }
        match install_skin(game_path, raw) {
            Ok(message) => {
                let names = message.strip_prefix("皮肤已安装：").unwrap_or(&message);
                for name in names.split('、') {
                    let name = name.trim();
                    if !name.is_empty() {
                        installed.push(name.to_string());
                    }
                }
            }
            Err(error) => {
                let label = Path::new(raw)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(raw);
                failures.push(format!("{label}：{error}"));
            }
        }
    }
    (installed, failures)
}

fn open_skin_folder(game_path: &str, name: &str) -> Result<(), String> {
    if !safe_name(name) {
        return Err("皮肤名不合法".to_string());
    }
    let root = skins_root(game_path)?;
    let dir = root.join(name);
    if !dir.is_dir() {
        return Err(format!("找不到皮肤文件夹：{name}"));
    }
    std::process::Command::new("explorer")
        .arg(&dir)
        .spawn()
        .map_err(|e| format!("打开皮肤文件夹失败：{e}"))?;
    Ok(())
}

fn remove_skin(game_path: &str, name: &str) -> Result<String, String> {
    if !safe_name(name) {
        return Err("皮肤名不合法".to_string());
    }
    let root = skins_root(game_path)?;
    let dest = root.join(name);
    if !dest.is_dir() {
        return Err(format!("找不到皮肤：{name}"));
    }
    // 移除皮肤 = 直接删除整个皮肤文件夹，不再改名残留备份目录。
    fs::remove_dir_all(&dest).map_err(|e| format!("移除皮肤失败：{e}"))?;
    Ok(format!("已移除皮肤：{name}"))
}

/// 批量移除皮肤：单个失败不影响其余皮肤，返回（已移除，失败说明）。
fn remove_skins(game_path: &str, names: &[String]) -> (Vec<String>, Vec<String>) {
    let mut removed = Vec::new();
    let mut failures = Vec::new();
    for raw in names {
        let name = raw.trim();
        if name.is_empty() {
            continue;
        }
        match remove_skin(game_path, name) {
            Ok(_) => removed.push(name.to_string()),
            Err(error) => failures.push(format!("{name}：{error}")),
        }
    }
    (removed, failures)
}

fn rename_skin(game_path: &str, old: &str, new: &str) -> Result<String, String> {
    let new = new.trim();
    if !safe_name(old) || !safe_name(new) {
        return Err("皮肤名不合法".to_string());
    }
    if old == new {
        return Ok("名称未变化".to_string());
    }
    let root = skins_root(game_path)?;
    let src = root.join(old);
    let dest = root.join(new);
    if !src.is_dir() {
        return Err(format!("找不到皮肤：{old}"));
    }
    if dest.exists() {
        return Err(format!("已存在同名皮肤：{new}"));
    }
    fs::rename(&src, &dest).map_err(|e| format!("重命名失败：{e}"))?;
    Ok(format!("已重命名为：{new}"))
}

// ---------- JSON 构造 ----------

fn json_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

/// 界面顶部状态位：就绪状态、角标色调与副标题。
struct StateInfo {
    ready: bool,
    status: String,
    tone: String,
    subtitle: String,
}

fn state_info(game_path: &str) -> StateInfo {
    let root = skins_root(game_path);
    let ready = mods_ready(game_path);
    let (status, tone, subtitle) = if let Err(e) = &root {
        (
            "游戏路径未设置".to_string(),
            "warning".to_string(),
            e.clone(),
        )
    } else if !ready {
        (String::new(), "warning".to_string(), String::new())
    } else {
        let dir_text = root.as_ref().unwrap().to_string_lossy().into_owned();
        if root.as_ref().unwrap().exists() {
            ("✓ 已就绪".to_string(), "success".to_string(), dir_text)
        } else {
            (
                "✓ 已就绪".to_string(),
                "success".to_string(),
                format!("准备装到：{dir_text}"),
            )
        }
    };
    StateInfo {
        ready,
        status,
        tone,
        subtitle,
    }
}

fn build_view(ctx: &Context) -> String {
    let root = skins_root(&ctx.game_path);
    let info = state_info(&ctx.game_path);
    let ready = info.ready;
    let (status, tone, subtitle) = (info.status, info.tone, info.subtitle);
    // 缺皮肤 Mod 时，状态位置直接变成可点击安装按钮；「选择压缩包…」始终是固定主按钮。
    let (primary_label, primary_action, primary_file_picker) =
        ("选择压缩包…", "install_skin", "true");
    let status_action = if ready {
        "null".to_string()
    } else {
        r#"{"label":"未安装皮肤Mod，点击安装","action":"install_mod","arg":"","file_picker":false,"icon":"download"}"#.to_string()
    };

    // 扫描 Skins 目录：插件装的 + 用户手动放的皮肤都显示；封面统一从 Knight.png 裁切。
    let skins = root
        .as_ref()
        .map(|dir| scan_skins(dir))
        .unwrap_or_default();
    let mut items = String::from("[");
    for (index, skin) in skins.iter().enumerate() {
        if index > 0 {
            items.push(',');
        }
        let meta = format!("{} 张 PNG", skin.png_count);
        items.push_str(&format!(
            r#"{{"name":{},"meta":{},"cover":"","inline_actions":[{{"label":"重命名","icon":"edit","action":"rename_skin","arg":{},"edit":true}}],"actions":[{{"label":"打开皮肤文件夹","action":"open_skin_folder","arg":{}}},{{"label":"移除皮肤","action":"remove","arg":{}}}]}}"#,
            json_str(&skin.name),
            json_str(&meta),
            json_str(&skin.name),
            json_str(&skin.name),
            json_str(&skin.name)
        ));
    }
    items.push(']');

    format!(
        r#"{{"title":"空洞皮肤安装管理器","sections":[
            {{"type":"hero","title":"空洞皮肤安装管理器","subtitle":{},"status":{},"tone":{},"status_action":{}}},
            {{"type":"action_row","title":"添加新皮肤","subtitle":"选 .zip / .7z / .rar","action":{},"label":{},"file_picker":{},"arg":"",
                "icon":"upload","prompt":"选择皮肤压缩包（.zip / .7z / .rar）",
                "extra_button":{{"label":"浏览推荐的公开皮肤","action":"open_skin_index","arg":"","file_picker":false,"icon":"yuque"}}}},
            {{"type":"list","title":"我的皮肤","subtitle":"","items":{}}}
        ]}}"#,
        json_str(&subtitle),
        json_str(&status),
        json_str(&tone),
        status_action,
        json_str(primary_action),
        json_str(primary_label),
        primary_file_picker,
        items
    )
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((bytes.len() + 2) / 3 * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// WebView 页面的状态数据：皮肤列表 + 每项是否有封面（封面图片按需单独取，避免一次传太多）。
fn build_web_state(game_path: &str) -> String {
    let info = state_info(game_path);
    let skins = skins_root(game_path)
        .ok()
        .map(|dir| scan_skins(&dir))
        .unwrap_or_default();
    let mut items = String::from("[");
    for (index, skin) in skins.iter().enumerate() {
        if index > 0 {
            items.push(',');
        }
        let meta = format!("{} 张 PNG", skin.png_count);
        let has_cover = skin.has_knight;
        items.push_str(&format!(
            r#"{{"name":{},"meta":{},"has_cover":{}}}"#,
            json_str(&skin.name),
            json_str(&meta),
            if has_cover { "true" } else { "false" }
        ));
    }
    items.push(']');
    format!(
        r#"{{"ready":{},"status":{},"tone":{},"subtitle":{},"skins":{}}}"#,
        if info.ready { "true" } else { "false" },
        json_str(&info.status),
        json_str(&info.tone),
        json_str(&info.subtitle),
        items
    )
}

// ---------- 封面回退：从 Knight.png 图集裁切 ----------

/// 封面裁切区域（原图像素坐标，左上角为原点）。
/// 所有皮肤的封面都从各自 Knight.png 里裁这个矩形；想换区域只改这里的常量。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CropRect {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

/// 默认裁切框：Knight.png 图集（4096×4096）里正面的站立小骑士。
const DEFAULT_COVER_CROP: CropRect = CropRect {
    x: 2736,
    y: 1683,
    w: 80,
    h: 137,
};

/// 封面输出最长边（像素）。显示区 80×80，高分屏下 192 足够清晰。
const COVER_MAX_SIDE: u32 = 192;

enum CoverOutcome {
    /// 已有可用的 data URL。
    Ready(String),
    /// 没有封面可用（无 Knight.png，或裁切失败）。
    None,
}

fn covers_cache_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("KnightModder")
        .join("PluginCache")
        .join("customknight-skins")
        .join("covers")
}

fn fnv1a_update(hash: &mut u64, bytes: &[u8]) {
    for byte in bytes {
        *hash ^= *byte as u64;
        *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
}

/// 缓存文件名由 Knight.png 路径、大小、修改时间与裁切参数共同决定：
/// 换皮肤、改图集或改裁切坐标都会生成新的缓存，不会误用旧图。
fn cover_cache_path(
    cache_dir: &Path,
    source: &Path,
    meta: &fs::Metadata,
    crop: CropRect,
) -> PathBuf {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    fnv1a_update(&mut hash, b"km-skin-cover-v1");
    fnv1a_update(&mut hash, source.to_string_lossy().as_bytes());
    fnv1a_update(&mut hash, &meta.len().to_le_bytes());
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    fnv1a_update(&mut hash, &modified.to_le_bytes());
    for value in [crop.x, crop.y, crop.w, crop.h, COVER_MAX_SIDE] {
        fnv1a_update(&mut hash, &value.to_le_bytes());
    }
    cache_dir.join(format!("{hash:016x}.png"))
}

fn read_cover_cache(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    if bytes.len() < 8 || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    Some(format!("data:image/png;base64,{}", base64_encode(&bytes)))
}

/// 解析某个皮肤的封面：统一用 Knight.png 裁切图（不再读取 orbicon.png）。
/// 命中磁盘缓存立即返回，未命中则同步裁切并写盘缓存。
///
/// 注意：宿主每次调用插件动作都会临时加载 DLL、调用完就卸载，
/// 所以 DLL 里不能常驻后台线程（线程还在跑时 DLL 被卸载会导致进程崩溃），
/// 这里同步生成单张封面（约几十毫秒），由界面的懒加载控制并发数量。
fn resolve_cover_in(game_path: &str, name: &str, cache_dir: &Path) -> CoverOutcome {
    if !safe_name(name) {
        return CoverOutcome::None;
    }
    let Ok(root) = skins_root(game_path) else {
        return CoverOutcome::None;
    };
    let knight = root.join(name.trim()).join("Knight.png");
    let Ok(meta) = fs::metadata(&knight) else {
        return CoverOutcome::None;
    };
    if !meta.is_file() {
        return CoverOutcome::None;
    }
    let target = cover_cache_path(cache_dir, &knight, &meta, DEFAULT_COVER_CROP);
    if let Some(url) = read_cover_cache(&target) {
        return CoverOutcome::Ready(url);
    }
    if write_cover_png(&knight, &target, DEFAULT_COVER_CROP).is_err() {
        return CoverOutcome::None;
    }
    match read_cover_cache(&target) {
        Some(url) => CoverOutcome::Ready(url),
        None => CoverOutcome::None,
    }
}

fn resolve_cover(game_path: &str, name: &str) -> CoverOutcome {
    resolve_cover_in(game_path, name, &covers_cache_dir())
}

fn write_cover_png(source: &Path, target: &Path, crop: CropRect) -> Result<(), String> {
    let bytes = crop_cover_png(source, crop)?;
    let dir = target
        .parent()
        .ok_or_else(|| "封面缓存路径无效".to_string())?;
    fs::create_dir_all(dir).map_err(|e| format!("创建封面缓存目录失败：{e}"))?;
    // 先写临时文件再改名，界面不会读到只写了一半的 PNG。
    let tmp = target.with_extension(format!("tmp{}", std::process::id()));
    fs::write(&tmp, &bytes).map_err(|e| format!("写封面缓存失败：{e}"))?;
    fs::rename(&tmp, target).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("保存封面缓存失败：{e}")
    })
}

fn rgba_row_into(src: &[u8], channels: usize, dst: &mut [u8]) {
    let pixels = dst.len() / 4;
    for i in 0..pixels {
        let s = i * channels;
        let d = i * 4;
        if s + channels > src.len() || d + 4 > dst.len() {
            break;
        }
        match channels {
            4 => dst[d..d + 4].copy_from_slice(&src[s..s + 4]),
            3 => {
                dst[d] = src[s];
                dst[d + 1] = src[s + 1];
                dst[d + 2] = src[s + 2];
                dst[d + 3] = 255;
            }
            2 => {
                let v = src[s];
                dst[d] = v;
                dst[d + 1] = v;
                dst[d + 2] = v;
                dst[d + 3] = src[s + 1];
            }
            _ => {
                let v = src[s];
                dst[d] = v;
                dst[d + 1] = v;
                dst[d + 2] = v;
                dst[d + 3] = 255;
            }
        }
    }
}

/// 缩小到最长边不超过 COVER_MAX_SIDE（只缩不放），按区域平均并做预乘 alpha，避免透明边缘发黑。
fn scale_cover_fit(rgba: &[u8], width: u32, height: u32) -> (u32, u32, Vec<u8>) {
    let max_side = width.max(height);
    if max_side <= COVER_MAX_SIDE {
        return (width, height, rgba.to_vec());
    }
    let scale = COVER_MAX_SIDE as f64 / max_side as f64;
    let dw = ((width as f64 * scale).round() as u32).max(1);
    let dh = ((height as f64 * scale).round() as u32).max(1);
    let sw = width as usize;
    let sh = height as usize;
    let mut out = vec![0u8; (dw as usize) * (dh as usize) * 4];
    for dy in 0..dh as usize {
        let y0 = dy as f64 * sh as f64 / dh as f64;
        let y1 = (dy + 1) as f64 * sh as f64 / dh as f64;
        let sy_start = y0.floor() as usize;
        let sy_end = (y1.ceil() as usize).min(sh);
        for dx in 0..dw as usize {
            let x0 = dx as f64 * sw as f64 / dw as f64;
            let x1 = (dx + 1) as f64 * sw as f64 / dw as f64;
            let sx_start = x0.floor() as usize;
            let sx_end = (x1.ceil() as usize).min(sw);
            let mut acc = [0.0_f64; 4];
            let mut total = 0.0_f64;
            for sy in sy_start..sy_end {
                let wy = (y1.min((sy + 1) as f64) - y0.max(sy as f64)).max(0.0);
                if wy <= 0.0 {
                    continue;
                }
                let row = sy * sw;
                for sx in sx_start..sx_end {
                    let wx = (x1.min((sx + 1) as f64) - x0.max(sx as f64)).max(0.0);
                    let weight = wx * wy;
                    if weight <= 0.0 {
                        continue;
                    }
                    let p = (row + sx) * 4;
                    if p + 4 > rgba.len() {
                        continue;
                    }
                    let alpha = rgba[p + 3] as f64 / 255.0;
                    acc[0] += rgba[p] as f64 * alpha * weight;
                    acc[1] += rgba[p + 1] as f64 * alpha * weight;
                    acc[2] += rgba[p + 2] as f64 * alpha * weight;
                    acc[3] += alpha * weight;
                    total += weight;
                }
            }
            if total > 0.0 && acc[3] > 1e-6 {
                let o = (dy * dw as usize + dx) * 4;
                let alpha = acc[3] / total;
                out[o] = (acc[0] / acc[3]).round().clamp(0.0, 255.0) as u8;
                out[o + 1] = (acc[1] / acc[3]).round().clamp(0.0, 255.0) as u8;
                out[o + 2] = (acc[2] / acc[3]).round().clamp(0.0, 255.0) as u8;
                out[o + 3] = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    (dw, dh, out)
}

fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|e| format!("编码封面失败：{e}"))?;
        writer
            .write_image_data(rgba)
            .map_err(|e| format!("写封面失败：{e}"))?;
        writer
            .finish()
            .map_err(|e| format!("完成封面失败：{e}"))?;
    }
    Ok(out)
}

/// 读取 Knight.png，只保留裁切框所在行（裁切框靠上时无需解完整个图集），
/// 转成 RGBA 后按需缩小并编码为 PNG。
fn crop_cover_png(source: &Path, crop: CropRect) -> Result<Vec<u8>, String> {
    if crop.w == 0 || crop.h == 0 {
        return Err("裁切区域为空".to_string());
    }
    let file = fs::File::open(source).map_err(|e| format!("打开 Knight.png 失败：{e}"))?;
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(
        png::Transformations::EXPAND
            | png::Transformations::STRIP_16
            | png::Transformations::ALPHA,
    );
    let mut reader = decoder
        .read_info()
        .map_err(|e| format!("读取 Knight.png 失败：{e}"))?;
    let (full_w, full_h) = {
        let info = reader.info();
        (info.width, info.height)
    };
    if full_w == 0 || full_h == 0 {
        return Err("Knight.png 尺寸无效".to_string());
    }
    if crop.x >= full_w || crop.y >= full_h {
        return Err("裁切区域超出 Knight.png 范围".to_string());
    }
    let cw = crop.w.min(full_w - crop.x);
    let ch = crop.h.min(full_h - crop.y);
    if cw == 0 || ch == 0 {
        return Err("裁切区域为空".to_string());
    }

    let (color_type, bit_depth) = reader.output_color_type();
    if bit_depth != png::BitDepth::Eight {
        return Err("不支持的 PNG 位深".to_string());
    }
    let channels = match color_type {
        png::ColorType::Rgba => 4usize,
        png::ColorType::GrayscaleAlpha => 2usize,
        png::ColorType::Rgb => 3usize,
        png::ColorType::Grayscale => 1usize,
        _ => return Err("不支持的 PNG 颜色类型".to_string()),
    };

    let interlaced = reader.info().interlaced;
    let row_bytes = (cw as usize) * 4;
    let mut crop_rgba = vec![0u8; row_bytes * (ch as usize)];
    if interlaced {
        let size = reader
            .output_buffer_size()
            .ok_or_else(|| "Knight.png 过大".to_string())?;
        let mut full = vec![0u8; size];
        reader
            .next_frame(&mut full)
            .map_err(|e| format!("解码 Knight.png 失败：{e}"))?;
        let line = (full_w as usize) * channels;
        for y in 0..ch as usize {
            let src_start = (crop.y as usize + y) * line + (crop.x as usize) * channels;
            let src_end = src_start + (cw as usize) * channels;
            if src_end > full.len() {
                break;
            }
            let dst_start = y * row_bytes;
            rgba_row_into(
                &full[src_start..src_end],
                channels,
                &mut crop_rgba[dst_start..dst_start + row_bytes],
            );
        }
    } else {
        let mut y = 0u32;
        let crop_end = crop.y + ch;
        while let Some(row) = reader
            .next_row()
            .map_err(|e| format!("解码 Knight.png 失败：{e}"))?
        {
            if y >= crop.y {
                let data = row.data();
                let start = (crop.x as usize) * channels;
                let end = start + (cw as usize) * channels;
                if end <= data.len() {
                    let dst_start = ((y - crop.y) as usize) * row_bytes;
                    rgba_row_into(
                        &data[start..end],
                        channels,
                        &mut crop_rgba[dst_start..dst_start + row_bytes],
                    );
                }
            }
            y += 1;
            if y >= crop_end {
                break;
            }
        }
        if y == 0 {
            return Err("Knight.png 没有像素数据".to_string());
        }
    }

    let (out_w, out_h, scaled) = scale_cover_fit(&crop_rgba, cw, ch);
    encode_rgba_png(out_w, out_h, &scaled)
}

fn build_action_result(message: &str, refresh: bool, error: &str) -> String {
    format!(
        r#"{{"message":{},"refresh":{},"error":{},"install_mods":[]}}"#,
        json_str(message),
        if refresh { "true" } else { "false" },
        json_str(error)
    )
}

/// 请求宿主用「在线模组」的一键安装流程安装指定 Mod，插件自己不下载。
fn build_install_mods_result(names: &[&str]) -> String {
    let list = serde_json::to_string(names).unwrap_or_else(|_| "[]".to_string());
    format!(r#"{{"message":"","refresh":false,"error":"","install_mods":{list},"op_id":"install_mods"}}"#)
}

/// 只让宿主打开链接，不弹消息、不刷新列表。
fn build_open_url_result(url: &str) -> String {
    format!(
        r#"{{"message":"","refresh":false,"error":"","open_url":{}}}"#,
        json_str(url)
    )
}

// ---------- C ABI 导出 ----------

/// 分配一个 C 字符串给宿主；宿主用完必须调用 km_plugin_free 释放。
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
        r#"{"id":"customknight-skins","name":"空洞皮肤安装管理器","version":"2.3.5","game":"hk","description":"选皮肤压缩包，直接装进 Custom Knight 的 Skins 目录；界面在 KnightModder 内显示。"}"#
            .to_string(),
    )
}

#[no_mangle]
pub extern "C" fn km_plugin_view(ctx_json: *const c_char) -> *mut c_char {
    let json = unsafe { read_json(ctx_json) };
    let ctx: Context = serde_json::from_str(&json).unwrap_or_default();
    into_c(build_view(&ctx))
}

#[no_mangle]
pub extern "C" fn km_plugin_action(req_json: *const c_char) -> *mut c_char {
    let json = unsafe { read_json(req_json) };
    let req: Request = serde_json::from_str(&json).unwrap_or_default();
    let result = match req.action.as_str() {
        "install_mod" => {
            let names = missing_online_mods(&req.game_path);
            if names.is_empty() {
                build_action_result("", false, "")
            } else {
                build_install_mods_result(&names)
            }
        }
        "install_skin" => {
            if !mods_ready(&req.game_path) {
                build_action_result("", false, "请先安装 Mod")
            } else {
                match install_skin(&req.game_path, &req.path) {
                    Ok(message) => build_action_result(&message, true, ""),
                    Err(error) => build_action_result("", false, &error),
                }
            }
        }
        "install_skins" => {
            if !mods_ready(&req.game_path) {
                build_action_result("", false, "请先安装 Mod")
            } else {
                let mut paths: Vec<String> = req
                    .payload
                    .get("paths")
                    .and_then(|v| v.as_array())
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|v| v.as_str().map(str::trim))
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                if paths.is_empty() && !req.path.trim().is_empty() {
                    paths.push(req.path.trim().to_string());
                }
                let (installed, failures) = install_skins(&req.game_path, &paths);
                if installed.is_empty() && failures.is_empty() {
                    build_action_result("", false, "请选择皮肤压缩包文件（.zip / .7z / .rar）。")
                } else if failures.is_empty() {
                    let message = if installed.len() == 1 {
                        format!("皮肤已安装：{}", installed.join("、"))
                    } else {
                        format!("已安装 {} 个皮肤", installed.len())
                    };
                    build_action_result(&message, true, "")
                } else if installed.is_empty() {
                    let error = if failures.len() == 1 {
                        format!("安装失败：{}", failures.join("；"))
                    } else {
                        format!("安装失败：{} 个压缩包均无法安装", failures.len())
                    };
                    build_action_result("", false, &error)
                } else {
                    build_action_result(
                        &format!("已安装 {} 个皮肤", installed.len()),
                        true,
                        &format!("{} 个失败", failures.len()),
                    )
                }
            }
        }
        "open_skin_folder" => match open_skin_folder(&req.game_path, &req.arg) {
            Ok(()) => build_action_result("", false, ""),
            Err(error) => build_action_result("", false, &error),
        },
        // 改名后不立即重排列表：界面先就地改卡片名，等用户点「刷新」再重新扫描排序。
        "rename_skin" => match rename_skin(&req.game_path, &req.arg, &req.value) {
            Ok(message) => build_action_result(&message, false, ""),
            Err(error) => build_action_result("", false, &error),
        },
        "remove" => match remove_skin(&req.game_path, &req.arg) {
            Ok(message) => build_action_result(&message, true, ""),
            Err(error) => build_action_result("", false, &error),
        },
        "remove_skins" => {
            let names: Vec<String> = req
                .payload
                .get("names")
                .and_then(|v| v.as_array())
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|v| v.as_str().map(str::trim))
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let (removed, failures) = remove_skins(&req.game_path, &names);
            if removed.is_empty() && failures.is_empty() {
                build_action_result("", false, "请选择要移除的皮肤")
            } else if failures.is_empty() {
                let message = if removed.len() == 1 {
                    format!("已移除皮肤：{}", removed.join("、"))
                } else {
                    format!("已移除 {} 个皮肤", removed.len())
                };
                build_action_result(&message, true, "")
            } else if removed.is_empty() {
                let error = if failures.len() == 1 {
                    format!("移除失败：{}", failures.join("；"))
                } else {
                    format!("移除失败：{} 个皮肤均无法移除", failures.len())
                };
                build_action_result("", false, &error)
            } else {
                build_action_result(
                    &format!("已移除 {} 个皮肤", removed.len()),
                    true,
                    &format!("{} 个失败", failures.len()),
                )
            }
        }
        "refresh" => build_action_result("", true, ""),
        "open_skin_index" => build_open_url_result(SKIN_INDEX_URL),
        // 以下三个动作给 WebView 插件界面用：state 取整页数据，cover 按需取封面，其余复用上面的动作。
        "state" => format!(
            r#"{{"message":"","refresh":false,"error":"","data":{}}}"#,
            build_web_state(&req.game_path)
        ),
        "cover" => match resolve_cover(&req.game_path, &req.arg) {
            CoverOutcome::Ready(url) => format!(
                r#"{{"message":"","refresh":false,"error":"","data":{},"pending":false}}"#,
                json_str(&url)
            ),
            CoverOutcome::None => {
                r#"{"message":"","refresh":false,"error":"","data":"","pending":false}"#.to_string()
            }
        },
        other => build_action_result("", false, &format!("未知动作：{other}")),
    };
    into_c(result)
}

/// 释放由本 DLL 分配的字符串（跨模块必须用同一分配器）。
#[no_mangle]
pub unsafe extern "C" fn km_plugin_free(ptr: *mut c_char) {
    if !ptr.is_null() {
        drop(CString::from_raw(ptr));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_is_valid_json() {
        let ptr = km_plugin_info();
        let value: serde_json::Value =
            serde_json::from_str(&unsafe { read_json(ptr) }).unwrap();
        assert_eq!(value["id"], "customknight-skins");
        assert_eq!(value["game"], "hk");
        unsafe { km_plugin_free(ptr) };
    }

    #[test]
    fn view_without_game_path_is_warning() {
        let ctx = Context::default();
        let json = build_view(&ctx);
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["sections"][0]["tone"], "warning");
        unsafe {
            let ptr = into_c(json.clone());
            let value2: serde_json::Value =
                serde_json::from_str(&read_json(ptr)).unwrap();
            assert_eq!(value2["title"], "空洞皮肤安装管理器");
            km_plugin_free(ptr);
        }
    }

    #[test]
    fn view_has_hero_action_row_and_list_with_cover() {
        use std::time::{SystemTime, UNIX_EPOCH};
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("km-skin-view-{stamp}"));
        let game = base.join("game");
        let skin = game
            .join("hollow_knight_Data")
            .join("Managed")
            .join("Mods")
            .join("Custom Knight")
            .join("Skins")
            .join("Demo Skin");
        fs::create_dir_all(&skin).unwrap();
        fs::write(skin.join("Knight.png"), b"png").unwrap();
        fs::write(skin.join("orbicon.png"), b"icon").unwrap();
        let mods = game
            .join("hollow_knight_Data")
            .join("Managed")
            .join("Mods");
        fs::write(mods.join("CustomKnight.dll"), b"dll").unwrap();
        fs::write(mods.join("Satchel.dll"), b"dll").unwrap();

        let ctx = Context {
            game_path: game.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let value: serde_json::Value =
            serde_json::from_str(&build_view(&ctx)).unwrap();
        let sections = value["sections"].as_array().unwrap();
        assert_eq!(sections[0]["type"], "hero");
        assert_eq!(sections[0]["status"], "✓ 已就绪");
        assert!(sections[0]["status_action"].is_null());
        assert_eq!(sections[1]["type"], "action_row");
        assert_eq!(sections[1]["title"], "添加新皮肤");
        assert_eq!(sections[1]["subtitle"], "选 .zip / .7z / .rar");
        assert_eq!(sections[1]["label"], "选择压缩包…");
        assert_eq!(sections[1]["action"], "install_skin");
        assert_eq!(sections[1]["file_picker"], true);
        assert_eq!(sections[1]["extra_button"]["label"], "浏览推荐的公开皮肤");
        assert_eq!(sections[1]["extra_button"]["icon"], "yuque");
        assert_eq!(sections[1]["extra_button"]["action"], "open_skin_index");
        let items = sections[2]["items"].as_array().unwrap();
        assert_eq!(items[0]["name"], "Demo Skin");
        assert_eq!(items[0]["cover"], "");
        let inline = items[0]["inline_actions"].as_array().unwrap();
        assert_eq!(inline.len(), 1);
        assert_eq!(inline[0]["label"], "重命名");
        assert_eq!(inline[0]["icon"], "edit");
        assert_eq!(inline[0]["action"], "rename_skin");
        assert_eq!(inline[0]["arg"], "Demo Skin");
        assert_eq!(inline[0]["edit"], true);
        let actions = items[0]["actions"].as_array().unwrap();
        assert_eq!(actions.len(), 2);
        assert_eq!(actions[0]["label"], "打开皮肤文件夹");
        assert_eq!(actions[0]["action"], "open_skin_folder");
        assert_eq!(actions[1]["label"], "移除皮肤");
        assert_eq!(actions[1]["action"], "remove");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn view_without_mods_offers_one_click_install() {
        use std::time::{SystemTime, UNIX_EPOCH};
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("km-skin-no-mod-{stamp}"));
        let game = base.join("game");
        fs::create_dir_all(&game).unwrap();
        let ctx = Context {
            game_path: game.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let value: serde_json::Value =
            serde_json::from_str(&build_view(&ctx)).unwrap();
        let sections = value["sections"].as_array().unwrap();
        assert_eq!(value["sections"][0]["status"], "");
        assert_eq!(value["sections"][0]["subtitle"], "");
        assert_eq!(sections[0]["status_action"]["label"], "未安装皮肤Mod，点击安装");
        assert_eq!(sections[0]["status_action"]["action"], "install_mod");
        assert_eq!(sections[0]["status_action"]["icon"], "download");
        assert_eq!(sections[1]["type"], "action_row");
        assert_eq!(sections[1]["label"], "选择压缩包…");
        assert_eq!(sections[1]["action"], "install_skin");
        assert_eq!(sections[1]["file_picker"], true);
        assert_eq!(sections[1]["extra_button"]["action"], "open_skin_index");
        assert_eq!(sections[2]["type"], "list");
        assert_eq!(sections[2]["subtitle"], "");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn install_mod_action_requests_host_online_install() {
        use std::time::{SystemTime, UNIX_EPOCH};
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("km-skin-install-mod-{stamp}"));
        let game = base.join("game");
        fs::create_dir_all(&game).unwrap();
        let req_json = serde_json::json!({
            "action": "install_mod",
            "game_path": game.to_string_lossy()
        })
        .to_string();
        let req = CString::new(req_json).unwrap();
        let ptr = km_plugin_action(req.as_ptr());
        let value: serde_json::Value =
            serde_json::from_str(&unsafe { read_json(ptr) }).unwrap();
        assert_eq!(value["install_mods"][0], "Custom Knight");
        assert!(value["error"].as_str().unwrap().is_empty());
        unsafe { km_plugin_free(ptr) };

        let mods = game.join("hollow_knight_Data").join("Managed").join("Mods");
        fs::create_dir_all(&mods.join("Custom Knight")).unwrap();
        fs::write(mods.join("Custom Knight").join("CustomKnight.dll"), b"dll").unwrap();
        fs::create_dir_all(&mods.join("Satchel")).unwrap();
        fs::write(mods.join("Satchel").join("Satchel.dll"), b"dll").unwrap();
        let req2_json = serde_json::json!({
            "action": "install_mod",
            "game_path": game.to_string_lossy()
        })
        .to_string();
        let req2 = CString::new(req2_json).unwrap();
        let ptr2 = km_plugin_action(req2.as_ptr());
        let value2: serde_json::Value =
            serde_json::from_str(&unsafe { read_json(ptr2) }).unwrap();
        assert_eq!(value2["install_mods"].as_array().unwrap().len(), 0);
        unsafe { km_plugin_free(ptr2) };
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn rename_skin_renames_folder() {
        let base = std::env::temp_dir().join(format!("km-rename-{}-{}", stamp(), std::process::id()));
        let skins = base
            .join("hollow_knight_Data")
            .join("Managed")
            .join("Mods")
            .join("Custom Knight")
            .join("Skins");
        fs::create_dir_all(skins.join("Old Skin")).unwrap();
        let game_path = base.to_string_lossy().into_owned();
        let message = rename_skin(&game_path, "Old Skin", "New Skin").unwrap();
        assert!(skins.join("New Skin").is_dir());
        assert!(!skins.join("Old Skin").exists());
        assert!(message.contains("New Skin"));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn action_rename_uses_host_value_without_spawning_shell() {
        let base = std::env::temp_dir().join(format!("km-rename-action-{}-{}", stamp(), std::process::id()));
        let skins = base
            .join("hollow_knight_Data")
            .join("Managed")
            .join("Mods")
            .join("Custom Knight")
            .join("Skins");
        fs::create_dir_all(skins.join("Old Skin")).unwrap();
        let req_json = serde_json::json!({
            "action": "rename_skin",
            "arg": "Old Skin",
            "value": "New Skin",
            "game_path": base.to_string_lossy()
        })
        .to_string();
        let req = CString::new(req_json).unwrap();
        let ptr = km_plugin_action(req.as_ptr());
        let value: serde_json::Value =
            serde_json::from_str(&unsafe { read_json(ptr) }).unwrap();
        assert!(value["error"].as_str().unwrap().is_empty());
        assert_eq!(value["refresh"], false);
        assert!(skins.join("New Skin").is_dir());
        assert!(!skins.join("Old Skin").exists());
        unsafe { km_plugin_free(ptr) };
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn action_unknown_reports_error() {
        let req = CString::new(r#"{"action":"nope"}"#).unwrap();
        let ptr = km_plugin_action(req.as_ptr());
        let value: serde_json::Value =
            serde_json::from_str(&unsafe { read_json(ptr) }).unwrap();
        assert!(!value["error"].as_str().unwrap().is_empty());
        unsafe { km_plugin_free(ptr) };
    }

    #[test]
    fn action_open_skin_index_returns_url() {
        let req = CString::new(r#"{"action":"open_skin_index"}"#).unwrap();
        let ptr = km_plugin_action(req.as_ptr());
        let value: serde_json::Value =
            serde_json::from_str(&unsafe { read_json(ptr) }).unwrap();
        assert_eq!(value["open_url"].as_str().unwrap(), SKIN_INDEX_URL);
        assert!(value["error"].as_str().unwrap().is_empty());
        unsafe { km_plugin_free(ptr) };
    }

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn web_state_and_cover_actions_feed_ui() {
        let base = std::env::temp_dir().join(format!("km-skin-web-{}-{}", stamp(), std::process::id()));
        let game = base.join("game");
        let skin = game
            .join("hollow_knight_Data")
            .join("Managed")
            .join("Mods")
            .join("Custom Knight")
            .join("Skins")
            .join("Demo Skin");
        fs::create_dir_all(&skin).unwrap();
        fs::write(skin.join("Knight.png"), b"png").unwrap();
        fs::write(skin.join("orbicon.png"), b"icon").unwrap();
        let orb_only = game
            .join("hollow_knight_Data")
            .join("Managed")
            .join("Mods")
            .join("Custom Knight")
            .join("Skins")
            .join("Orb Only");
        fs::create_dir_all(&orb_only).unwrap();
        fs::write(orb_only.join("HUD.png"), b"png").unwrap();
        fs::write(orb_only.join("orbicon.png"), b"icon").unwrap();
        let mods = game
            .join("hollow_knight_Data")
            .join("Managed")
            .join("Mods");
        fs::write(mods.join("CustomKnight.dll"), b"dll").unwrap();
        fs::write(mods.join("Satchel.dll"), b"dll").unwrap();

        let req_json = serde_json::json!({
            "action": "state",
            "game_path": game.to_string_lossy()
        })
        .to_string();
        let req = CString::new(req_json).unwrap();
        let ptr = km_plugin_action(req.as_ptr());
        let value: serde_json::Value =
            serde_json::from_str(&unsafe { read_json(ptr) }).unwrap();
        assert_eq!(value["data"]["ready"], true);
        assert_eq!(value["data"]["status"], "✓ 已就绪");
        assert_eq!(value["data"]["tone"], "success");
        assert_eq!(value["data"]["skins"][0]["name"], "Demo Skin");
        assert_eq!(value["data"]["skins"][0]["meta"], "2 张 PNG");
        assert_eq!(value["data"]["skins"][0]["has_cover"], true);
        assert_eq!(value["data"]["skins"][1]["name"], "Orb Only");
        assert_eq!(value["data"]["skins"][1]["has_cover"], false);
        unsafe { km_plugin_free(ptr) };

        // 只有 orbicon.png、没有 Knight.png 的皮肤不再用 orbicon 当封面
        let cover_json = serde_json::json!({
            "action": "cover",
            "arg": "Orb Only",
            "game_path": game.to_string_lossy()
        })
        .to_string();
        let cover_req = CString::new(cover_json).unwrap();
        let ptr = km_plugin_action(cover_req.as_ptr());
        let value: serde_json::Value =
            serde_json::from_str(&unsafe { read_json(ptr) }).unwrap();
        assert_eq!(value["data"], "");
        assert_eq!(value["pending"], false);
        unsafe { km_plugin_free(ptr) };

        let bad_json = serde_json::json!({
            "action": "cover",
            "arg": "../evil",
            "game_path": game.to_string_lossy()
        })
        .to_string();
        let bad_req = CString::new(bad_json).unwrap();
        let ptr = km_plugin_action(bad_req.as_ptr());
        let value: serde_json::Value =
            serde_json::from_str(&unsafe { read_json(ptr) }).unwrap();
        assert_eq!(value["data"], "");
        unsafe { km_plugin_free(ptr) };
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn crop_cover_png_crops_region_and_scales_large_area() {
        let base = std::env::temp_dir().join(format!(
            "km-cover-crop-{}-{}",
            stamp(),
            std::process::id()
        ));
        fs::create_dir_all(&base).unwrap();
        let source = base.join("Knight.png");
        fs::write(&source, make_test_atlas(400, 300)).unwrap();

        let png_bytes = crop_cover_png(
            &source,
            CropRect {
                x: 250,
                y: 180,
                w: 100,
                h: 80,
            },
        )
        .unwrap();
        let (w, h, rgba) = decode_png_rgba(&png_bytes);
        assert_eq!((w, h), (100, 80));
        assert_eq!(&rgba[0..4], &[255, 255, 0, 128]);

        // 超出右下边界时按图片剩余范围裁剪
        let edge = crop_cover_png(
            &source,
            CropRect {
                x: 380,
                y: 280,
                w: 100,
                h: 100,
            },
        )
        .unwrap();
        let (ew, eh, _) = decode_png_rgba(&edge);
        assert_eq!((ew, eh), (20, 20));

        // 起点越界报错
        assert!(crop_cover_png(
            &source,
            CropRect {
                x: 400,
                y: 0,
                w: 10,
                h: 10,
            }
        )
        .is_err());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn crop_cover_png_scales_down_to_max_side() {
        let base = std::env::temp_dir().join(format!(
            "km-cover-scale-{}-{}",
            stamp(),
            std::process::id()
        ));
        fs::create_dir_all(&base).unwrap();
        let source = base.join("Big.png");
        fs::write(&source, make_test_atlas(800, 400)).unwrap();
        let bytes = crop_cover_png(
            &source,
            CropRect {
                x: 0,
                y: 0,
                w: 800,
                h: 400,
            },
        )
        .unwrap();
        let (w, h, rgba) = decode_png_rgba(&bytes);
        assert_eq!((w, h), (192, 96));
        assert_eq!(rgba.len(), 192 * 96 * 4);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn cover_action_falls_back_to_cropped_knight_atlas() {
        let base = std::env::temp_dir().join(format!(
            "km-cover-fallback-{}-{}",
            stamp(),
            std::process::id()
        ));
        let game = base.join("game");
        let skin = game
            .join("hollow_knight_Data")
            .join("Managed")
            .join("Mods")
            .join("Custom Knight")
            .join("Skins")
            .join("No Icon");
        fs::create_dir_all(&skin).unwrap();
        // 造一张刚好覆盖默认裁切框的图集，让回退裁切能裁到。
        let atlas_w = DEFAULT_COVER_CROP.x + DEFAULT_COVER_CROP.w + 8;
        let atlas_h = DEFAULT_COVER_CROP.y + DEFAULT_COVER_CROP.h + 8;
        fs::write(
            skin.join("Knight.png"),
            make_test_atlas(atlas_w, atlas_h),
        )
        .unwrap();
        // 即使有 orbicon.png 也不再用它，封面只显示 Knight.png 裁切图
        fs::write(skin.join("orbicon.png"), b"icon").unwrap();

        let state_json = serde_json::json!({
            "action": "state",
            "game_path": game.to_string_lossy()
        })
        .to_string();
        let state_req = CString::new(state_json).unwrap();
        let ptr = km_plugin_action(state_req.as_ptr());
        let value: serde_json::Value =
            serde_json::from_str(&unsafe { read_json(ptr) }).unwrap();
        assert_eq!(value["data"]["skins"][0]["has_cover"], true);
        unsafe { km_plugin_free(ptr) };

        let cache_dir = base.join("cover-cache");
        let game_path = game.to_string_lossy().into_owned();
        let first = resolve_cover_in(&game_path, "No Icon", &cache_dir);
        let CoverOutcome::Ready(url) = first else {
            panic!("同步裁切应直接返回封面");
        };
        assert!(url.starts_with("data:image/png;base64,iVBORw0KGgo"));
        let cached: Vec<_> = fs::read_dir(&cache_dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .collect();
        assert_eq!(cached.len(), 1);
        let (w, h, _) = decode_png_rgba(&fs::read(&cached[0]).unwrap());
        assert_eq!((w, h), (DEFAULT_COVER_CROP.w, DEFAULT_COVER_CROP.h));
        let _ = fs::remove_dir_all(&base);
    }

    fn make_test_atlas(width: u32, height: u32) -> Vec<u8> {
        let mut rgba = vec![0u8; (width * height * 4) as usize];
        for y in 0..height {
            for x in 0..width {
                let i = ((y * width + x) * 4) as usize;
                let color = if x < width / 2 && y < height / 2 {
                    [255, 0, 0, 255]
                } else if x >= width / 2 && y < height / 2 {
                    [0, 255, 0, 255]
                } else if x < width / 2 {
                    [0, 0, 255, 255]
                } else {
                    [255, 255, 0, 128]
                };
                rgba[i..i + 4].copy_from_slice(&color);
            }
        }
        encode_rgba_png(width, height, &rgba).unwrap()
    }

    fn decode_png_rgba(bytes: &[u8]) -> (u32, u32, Vec<u8>) {
        let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        decoder.set_transformations(
            png::Transformations::EXPAND
                | png::Transformations::STRIP_16
                | png::Transformations::ALPHA,
        );
        let mut reader = decoder.read_info().unwrap();
        let size = reader.output_buffer_size().unwrap();
        let mut buf = vec![0u8; size];
        let info = reader.next_frame(&mut buf).unwrap();
        (info.width, info.height, buf)
    }

    #[test]
    fn remove_skin_deletes_whole_folder_without_backup() {
        let base = std::env::temp_dir().join(format!("km-remove-{}-{}", stamp(), std::process::id()));
        let skins = skins_dir_for_test(&base);
        let skin = skins.join("To Remove");
        fs::create_dir_all(skin.join("SaveHud")).unwrap();
        fs::write(skin.join("Knight.png"), b"png").unwrap();
        fs::write(skin.join("SaveHud").join("normalHealth.png"), b"png").unwrap();
        let req_json = serde_json::json!({
            "action": "remove",
            "arg": "To Remove",
            "game_path": base.to_string_lossy()
        })
        .to_string();
        let req = CString::new(req_json).unwrap();
        let ptr = km_plugin_action(req.as_ptr());
        let value: serde_json::Value =
            serde_json::from_str(&unsafe { read_json(ptr) }).unwrap();
        assert!(value["error"].as_str().unwrap().is_empty());
        assert_eq!(value["refresh"], true);
        assert!(value["message"].as_str().unwrap().contains("To Remove"));
        unsafe { km_plugin_free(ptr) };
        assert!(!skin.exists());
        let leftovers: Vec<_> = fs::read_dir(&skins)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(leftovers.is_empty(), "unexpected leftovers: {leftovers:?}");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn remove_skins_action_removes_multiple_and_reports_failures() {
        let base = std::env::temp_dir().join(format!("km-remove-many-{}-{}", stamp(), std::process::id()));
        let skins = skins_dir_for_test(&base);
        for name in ["Alpha", "Beta", "Gamma"] {
            fs::create_dir_all(skins.join(name)).unwrap();
            fs::write(skins.join(name).join("Knight.png"), b"png").unwrap();
        }
        let req_json = serde_json::json!({
            "action": "remove_skins",
            "payload": { "names": ["Alpha", "Beta", "Missing", "Gamma"] },
            "game_path": base.to_string_lossy()
        })
        .to_string();
        let req = CString::new(req_json).unwrap();
        let ptr = km_plugin_action(req.as_ptr());
        let value: serde_json::Value =
            serde_json::from_str(&unsafe { read_json(ptr) }).unwrap();
        assert_eq!(value["message"], "已移除 3 个皮肤");
        assert_eq!(value["error"], "1 个失败");
        assert_eq!(value["refresh"], true);
        unsafe { km_plugin_free(ptr) };
        assert!(!skins.join("Alpha").exists());
        assert!(!skins.join("Beta").exists());
        assert!(!skins.join("Gamma").exists());
        let _ = fs::remove_dir_all(&base);
    }

    fn write_test_zip(path: &Path, entries: &[(&str, &[u8])]) {
        use std::io::Write;
        let file = fs::File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        for (name, data) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap();
    }

    fn skins_dir_for_test(base: &Path) -> PathBuf {
        base.join("hollow_knight_Data")
            .join("Managed")
            .join("Mods")
            .join("Custom Knight")
            .join("Skins")
    }

    #[test]
    fn decode_zip_name_handles_gbk_and_rejects_unsafe_paths() {
        assert_eq!(decode_zip_name(&[0xC6, 0xA4, 0xB7, 0xF4], "fb"), "皮肤");
        assert_eq!(decode_zip_name("皮肤".as_bytes(), "fb"), "皮肤");
        assert_eq!(zip_relative_path("../evil.png"), None);
        assert_eq!(
            zip_relative_path("a\\b/皮肤.png"),
            Some(PathBuf::from("a").join("b").join("皮肤.png"))
        );
    }

    #[test]
    fn install_zip_finds_skin_under_wrappers_and_ignores_decoys() {
        let base = std::env::temp_dir().join(format!("km-smart-wrap-{}-{}", stamp(), std::process::id()));
        let skins = skins_dir_for_test(&base);
        let archive = base.join("皮肤1.zip");
        fs::create_dir_all(&base).unwrap();
        write_test_zip(
            &archive,
            &[
                ("干扰用/干扰文件夹/新建 文本文档.txt", b"txt"),
                ("干扰用/03. 蝶展 by 测试/Knight.png", b"png"),
                ("干扰用/03. 蝶展 by 测试/HUD.png", b"png"),
                ("干扰用/03. 蝶展 by 测试/SaveHud/normalHealth.png", b"png"),
                ("干扰用/03. 蝶展 by 测试/skin-config.json", b"{}"),
            ],
        );
        let message = install_skin(&base.to_string_lossy(), &archive.to_string_lossy()).unwrap();
        assert!(message.contains("03. 蝶展 by 测试"));
        let installed = skins.join("03. 蝶展 by 测试");
        assert!(installed.join("Knight.png").is_file());
        assert!(installed.join("SaveHud").join("normalHealth.png").is_file());
        assert!(!skins.join("干扰用").exists());
        assert!(!skins.join("干扰文件夹").exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn install_zip_root_level_skin_uses_archive_stem() {
        let base = std::env::temp_dir().join(format!("km-smart-root-{}-{}", stamp(), std::process::id()));
        let skins = skins_dir_for_test(&base);
        let archive = base.join("我的皮肤.zip");
        fs::create_dir_all(&base).unwrap();
        write_test_zip(
            &archive,
            &[
                ("Knight.png", b"png"),
                ("HUD.png", b"png"),
                ("SaveHud/normalHealth.png", b"png"),
            ],
        );
        install_skin(&base.to_string_lossy(), &archive.to_string_lossy()).unwrap();
        assert!(skins.join("我的皮肤").join("Knight.png").is_file());
        assert!(skins.join("我的皮肤").join("SaveHud").join("normalHealth.png").is_file());
        assert!(!skins.join("SaveHud").exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn install_zip_ignores_preview_folder_when_real_skin_exists() {
        let base = std::env::temp_dir().join(format!("km-smart-preview-{}-{}", stamp(), std::process::id()));
        let skins = skins_dir_for_test(&base);
        let archive = base.join("skin.zip");
        fs::create_dir_all(&base).unwrap();
        write_test_zip(
            &archive,
            &[
                ("预览图/1.png", b"png"),
                ("预览图/2.png", b"png"),
                ("真实皮肤/Knight.png", b"png"),
                ("真实皮肤/HUD.png", b"png"),
            ],
        );
        install_skin(&base.to_string_lossy(), &archive.to_string_lossy()).unwrap();
        assert!(skins.join("真实皮肤").join("Knight.png").is_file());
        assert!(!skins.join("预览图").exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn install_zip_disambiguates_duplicate_skin_names() {
        let base = std::env::temp_dir().join(format!("km-smart-dup-{}-{}", stamp(), std::process::id()));
        let skins = skins_dir_for_test(&base);
        let archive = base.join("pack.zip");
        fs::create_dir_all(&base).unwrap();
        write_test_zip(
            &archive,
            &[
                ("a/皮肤/Knight.png", b"png"),
                ("b/皮肤/Knight.png", b"png"),
            ],
        );
        install_skin(&base.to_string_lossy(), &archive.to_string_lossy()).unwrap();
        assert!(skins.join("皮肤").join("Knight.png").is_file());
        assert!(skins.join("皮肤 (b)").join("Knight.png").is_file());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn install_zip_rejects_archive_without_skin_but_accepts_custom_png_skin() {
        let base = std::env::temp_dir().join(format!("km-smart-none-{}-{}", stamp(), std::process::id()));
        let skins = skins_dir_for_test(&base);
        fs::create_dir_all(&base).unwrap();
        let bad = base.join("bad.zip");
        write_test_zip(
            &bad,
            &[("readme.txt", b"hi"), ("preview/1.png", b"png"), ("preview/2.png", b"png")],
        );
        assert!(install_skin(&base.to_string_lossy(), &bad.to_string_lossy()).is_err());

        let custom = base.join("custom.zip");
        write_test_zip(&custom, &[("包装/自定义皮肤/custom1.png", b"png")]);
        install_skin(&base.to_string_lossy(), &custom.to_string_lossy()).unwrap();
        assert!(skins.join("自定义皮肤").join("custom1.png").is_file());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn install_skins_installs_multiple_archives_and_collects_failures() {
        let base = std::env::temp_dir().join(format!("km-smart-multi-{}-{}", stamp(), std::process::id()));
        let skins = skins_dir_for_test(&base);
        fs::create_dir_all(&base).unwrap();
        let first = base.join("皮肤甲.zip");
        let second = base.join("皮肤乙.zip");
        let bad = base.join("坏包.zip");
        write_test_zip(&first, &[("皮肤甲/Knight.png", b"png")]);
        write_test_zip(&second, &[("皮肤乙/Knight.png", b"png")]);
        write_test_zip(&bad, &[("readme.txt", b"hi")]);
        let (installed, failures) = install_skins(
            &base.to_string_lossy(),
            &[
                first.to_string_lossy().into_owned(),
                bad.to_string_lossy().into_owned(),
                second.to_string_lossy().into_owned(),
            ],
        );
        assert_eq!(installed, vec!["皮肤甲".to_string(), "皮肤乙".to_string()]);
        assert_eq!(failures.len(), 1);
        assert!(failures[0].contains("坏包.zip"));
        assert!(skins.join("皮肤甲").join("Knight.png").is_file());
        assert!(skins.join("皮肤乙").join("Knight.png").is_file());
        let _ = fs::remove_dir_all(&base);
    }
}
