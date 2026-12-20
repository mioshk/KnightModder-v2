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

/// 一个皮肤条目：名称、PNG 数量、封面（orbicon.png 绝对路径，可为空）。
struct SkinEntry {
    name: String,
    png_count: usize,
    cover: String,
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
            // 封面优先用皮肤自带的 orbicon.png（Custom Knight 的皮肤图标）。
            let cover = path
                .join("orbicon.png")
                .exists()
                .then(|| path.join("orbicon.png").to_string_lossy().into_owned())
                .unwrap_or_default();
            skins.push(SkinEntry {
                name,
                png_count,
                cover,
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

    // 扫描 Skins 目录：插件装的 + 用户手动放的皮肤都显示；封面取各自 orbicon.png。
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
            r#"{{"name":{},"meta":{},"cover":{},"inline_actions":[{{"label":"重命名","icon":"edit","action":"rename_skin","arg":{},"edit":true}}],"actions":[{{"label":"打开皮肤文件夹","action":"open_skin_folder","arg":{}}},{{"label":"移除皮肤","action":"remove","arg":{}}}]}}"#,
            json_str(&skin.name),
            json_str(&meta),
            json_str(&skin.cover),
            json_str(&skin.name),
            json_str(&skin.name),
            json_str(&skin.name)
        ));
    }
    items.push(']');

    format!(
        r#"{{"title":"空洞骑士皮肤一键安装","sections":[
            {{"type":"hero","title":"空洞骑士皮肤一键安装","subtitle":{},"status":{},"tone":{},"status_action":{}}},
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
        items.push_str(&format!(
            r#"{{"name":{},"meta":{},"has_cover":{}}}"#,
            json_str(&skin.name),
            json_str(&meta),
            if skin.cover.is_empty() { "false" } else { "true" }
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

/// 读取某个皮肤的 orbicon.png，返回可直接放进 <img src> 的 data URL；没有封面返回空串。
fn build_cover_data(game_path: &str, name: &str) -> String {
    if !safe_name(name) {
        return String::new();
    }
    let Ok(root) = skins_root(game_path) else {
        return String::new();
    };
    let bytes = match fs::read(root.join(name.trim()).join("orbicon.png")) {
        Ok(bytes) => bytes,
        Err(_) => return String::new(),
    };
    format!("data:image/png;base64,{}", base64_encode(&bytes))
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

#[no_mangle]
pub extern "C" fn km_plugin_info() -> *mut c_char {
    into_c(
        r#"{"id":"customknight-skins","name":"空洞骑士皮肤一键安装","version":"2.3.2","game":"hk","description":"选皮肤压缩包，直接装进 Custom Knight 的 Skins 目录；界面在 KnightModder 内显示。"}"#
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
                        format!("已安装 {} 个皮肤：{}", installed.len(), installed.join("、"))
                    };
                    build_action_result(&message, true, "")
                } else if installed.is_empty() {
                    build_action_result("", false, &format!("安装失败：{}", failures.join("；")))
                } else {
                    build_action_result(
                        &format!("已安装 {} 个皮肤：{}", installed.len(), installed.join("、")),
                        true,
                        &format!("{} 个失败：{}", failures.len(), failures.join("；")),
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
        "refresh" => build_action_result("", true, ""),
        "open_skin_index" => build_open_url_result(SKIN_INDEX_URL),
        // 以下三个动作给 WebView 插件界面用：state 取整页数据，cover 按需取封面，其余复用上面的动作。
        "state" => format!(
            r#"{{"message":"","refresh":false,"error":"","data":{}}}"#,
            build_web_state(&req.game_path)
        ),
        "cover" => format!(
            r#"{{"message":"","refresh":false,"error":"","data":{}}}"#,
            json_str(&build_cover_data(&req.game_path, &req.arg))
        ),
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
            assert_eq!(value2["title"], "空洞骑士皮肤一键安装");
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
        assert!(items[0]["cover"].as_str().unwrap().ends_with("orbicon.png"));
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
        unsafe { km_plugin_free(ptr) };

        let cover_json = serde_json::json!({
            "action": "cover",
            "arg": "Demo Skin",
            "game_path": game.to_string_lossy()
        })
        .to_string();
        let cover_req = CString::new(cover_json).unwrap();
        let ptr = km_plugin_action(cover_req.as_ptr());
        let value: serde_json::Value =
            serde_json::from_str(&unsafe { read_json(ptr) }).unwrap();
        assert_eq!(value["data"], "data:image/png;base64,aWNvbg==");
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
