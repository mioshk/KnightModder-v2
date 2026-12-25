//! 本地 Mod 的扫描与启停 / 删除。
//!
//! 目录约定与 Modding API 一致：
//!   `Managed/Mods/<名字>/`（或散装 `<名字>.dll`）= 已启用
//!   `Managed/Mods/Disabled/<名字>/`               = 已停用
//! 停用就是移动目录/文件，不做任何压缩或重命名。

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use sha2::{Digest, Sha256};

/// 并发安装多个 Mod 时，安装元数据是 read-modify-write 的共享文件，必须串行写。
static RECORD_LOCK: Mutex<()> = Mutex::new(());

use serde_json::Value;

use crate::backend::config;
use crate::backend::fsutil;
use crate::backend::paths::{disabled_dir, metadata_file, mods_dir, notes_file};
use crate::backend::{Msg, Reporter};

/// 本地 Mod 的来源：只有软件从在线目录一键安装才会写元数据，其余都算手动安装。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModSource {
    OneClick,
    Manual,
}

#[derive(Clone, Debug)]
pub struct LocalMod {
    pub name: String,
    pub enabled: bool,
    /// 新规则下每个 Mod 都必须是一个子文件夹，这里恒为 true。
    pub is_dir: bool,
    pub version: String,
    pub source: ModSource,
}

/// 本地模组列表的只读指纹快照：只保留界面会展示的字段，供实时刷新比较使用。
pub fn local_snapshot(game_path: &str) -> Vec<(String, bool, String, ModSource)> {
    scan(game_path)
        .into_iter()
        .map(|mod_| (mod_.name, mod_.enabled, mod_.version, mod_.source))
        .collect()
}

/// 扫描 Mods 与 Mods/Disabled。
/// 只有 `<base>/<Mod名>/*.dll` 才算一个 Mod：根目录下的 dll 和更深层的 dll 都不生效。
pub fn scan(game_path: &str) -> Vec<LocalMod> {
    if game_path.trim().is_empty() {
        return Vec::new();
    }
    let root = Path::new(game_path);
    let mut mods = Vec::new();
    collect(&mods_dir(root), true, &mut mods);
    collect(&disabled_dir(root), false, &mut mods);

    let versions = read_metadata(root);
    for entry in &mut mods {
        entry.version = lookup_version(&versions, &entry.name);
        entry.source = lookup_source(root, &versions, &entry.name);
    }

    mods.sort_by(|a, b| {
        b.enabled
            .cmp(&a.enabled)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    mods
}

fn collect(dir: &Path, enabled: bool, out: &mut Vec<LocalMod>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name.eq_ignore_ascii_case("disabled") {
            continue;
        }
        let path = entry.path();
        if !path.is_dir() || !has_direct_dll(&path) {
            continue;
        }
        out.push(LocalMod {
            name,
            enabled,
            is_dir: true,
            version: String::new(),
            source: ModSource::Manual,
        });
    }
}

fn has_direct_dll(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let path = entry.path();
        path.is_file()
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| ext.eq_ignore_ascii_case("dll"))
                .unwrap_or(false)
    })
}

/// 扫描某个方案独立目录里实际存在的 Mod 名（含 Disabled），分享码导出时用它避免
/// 把已经手动删掉的旧记录带给别人。
pub fn profile_mod_names(dir: &Path) -> Vec<String> {
    let mut mods = Vec::new();
    collect(dir, true, &mut mods);
    collect(&dir.join("Disabled"), false, &mut mods);
    mods.into_iter().map(|m| m.name).collect()
}

fn read_metadata(root: &Path) -> serde_json::Map<String, Value> {
    std::fs::read_to_string(metadata_file(root))
        .ok()
        .map(|raw| raw.trim_start_matches('\u{feff}').to_string())
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn lookup_version(metadata: &serde_json::Map<String, Value>, name: &str) -> String {
    if let Some(found) = metadata
        .get(name)
        .and_then(|v| v.get("version"))
        .and_then(|v| v.as_str())
    {
        return found.to_string();
    }
    // 兜底：大小写/空格不同的同一个 Mod
    let key = normalize_key(name);
    metadata
        .iter()
        .find(|(k, _)| normalize_key(k) == key)
        .and_then(|(_, v)| v.get("version"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_default()
}

fn lookup_source(
    root: &Path,
    metadata: &serde_json::Map<String, Value>,
    name: &str,
) -> ModSource {
    let key = normalize_key(name);
    let Some((_, entry)) = metadata
        .iter()
        .find(|(existing, _)| normalize_key(existing) == key)
    else {
        return ModSource::Manual;
    };
    // 新安装会登记文件清单。文件被手动覆盖/删除后，虽然元数据还在，
    // 也不能再当作一键安装，否则用户拿不到更新按钮。老元数据没有清单，保持原行为。
    if let Some(files) = entry.get("files").and_then(Value::as_array) {
        if !files.is_empty() {
            if let Some(path) = mod_path(&root.to_string_lossy(), name) {
                if !manifest_matches(&path, files) {
                    return ModSource::Manual;
                }
            }
        }
    }
    ModSource::OneClick
}

fn manifest_matches(base: &Path, files: &[Value]) -> bool {
    for file in files {
        let Some(rel) = file.get("rel").and_then(Value::as_str) else {
            continue;
        };
        let Some(expected) = file.get("sha256").and_then(Value::as_str) else {
            continue;
        };
        let path = base.join(rel);
        let Ok(bytes) = std::fs::read(&path) else {
            return false;
        };
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        let actual = format!("{:x}", hasher.finalize());
        if !actual.eq_ignore_ascii_case(expected) {
            return false;
        }
    }
    true
}

fn installed_manifest(root: &Path, name: &str) -> Vec<Value> {
    let Some(base) = mod_path(&root.to_string_lossy(), name) else {
        return Vec::new();
    };
    let mut files = Vec::new();
    collect_manifest(&base, &base, &mut files);
    files.sort_by(|a, b| {
        a.get("rel")
            .and_then(Value::as_str)
            .cmp(&b.get("rel").and_then(Value::as_str))
    });
    files
}

fn collect_manifest(base: &Path, dir: &Path, out: &mut Vec<Value>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_manifest(base, &path, out);
        } else if path.is_file()
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("dll"))
        {
            // 只记 dll：游戏运行后改配置/日志不应把一键安装误判为手动覆盖。
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let mut hasher = Sha256::new();
            hasher.update(&bytes);
            let rel = path
                .strip_prefix(base)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            out.push(serde_json::json!({
                "rel": rel,
                "sha256": format!("{:x}", hasher.finalize()),
            }));
        }
    }
}

fn normalize_key(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// 单张笔记图片原始字节上限（8 MiB）。
pub const MAX_NOTE_IMAGE_BYTES: usize = 8 * 1024 * 1024;
/// 单个 Mod 最多附带图片数。
pub const MAX_NOTE_IMAGES: usize = 12;

/// 一条完整笔记：文本 + 图片 data URL。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModNote {
    pub text: String,
    /// `data:image/png;base64,...` 形式的图片，顺序即显示顺序。
    pub images: Vec<String>,
}

impl ModNote {
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.images.is_empty()
    }
}

/// 笔记里的一个排版块：文字或图片。顺序即用户看到的图文混排顺序。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotePiece {
    Text(String),
    Image(String),
}

const NOTE_IMAGE_MARKER_PREFIX: &str = "[[KMNOTEIMG:";
const NOTE_IMAGE_MARKER_SUFFIX: &str = "]]";

fn note_image_marker_index(line: &str) -> Option<usize> {
    let body = line
        .trim()
        .strip_prefix(NOTE_IMAGE_MARKER_PREFIX)?
        .strip_suffix(NOTE_IMAGE_MARKER_SUFFIX)?;
    body.parse().ok()
}

/// 把磁盘上的 `text + images` 还原成带位置的图文块。
///
/// 老笔记没有标记时，图片按原顺序追加在文字之后，保证旧数据不丢失。
pub fn split_note(note: &ModNote) -> Vec<NotePiece> {
    let mut pieces = Vec::new();
    let mut text = String::new();
    let mut used = vec![false; note.images.len()];

    for line in note.text.split_inclusive('\n') {
        let bare = line.strip_suffix('\n').unwrap_or(line);
        if let Some(index) = note_image_marker_index(bare) {
            if let Some(url) = note.images.get(index) {
                // 写入格式会在图片标记前补一个换行；还原时去掉这个分隔换行。
                if text.ends_with('\n') {
                    text.pop();
                }
                if !text.is_empty() {
                    pieces.push(NotePiece::Text(std::mem::take(&mut text)));
                }
                pieces.push(NotePiece::Image(url.clone()));
                used[index] = true;
                continue;
            }
        }
        text.push_str(line);
    }
    if !text.is_empty() {
        pieces.push(NotePiece::Text(text));
    }
    for (index, url) in note.images.iter().enumerate() {
        if !used[index] {
            pieces.push(NotePiece::Image(url.clone()));
        }
    }
    pieces
}

/// 把图文块写回向后兼容的 `text + images` 结构。
pub fn note_from_pieces(pieces: &[NotePiece]) -> ModNote {
    let mut text = String::new();
    let mut images = Vec::new();
    for piece in pieces {
        match piece {
            NotePiece::Text(part) => text.push_str(part),
            NotePiece::Image(url) => {
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(NOTE_IMAGE_MARKER_PREFIX);
                text.push_str(&images.len().to_string());
                text.push_str(NOTE_IMAGE_MARKER_SUFFIX);
                text.push('\n');
                images.push(url.clone());
            }
        }
    }
    ModNote { text, images }
}

fn note_from_value(value: &Value) -> ModNote {
    match value {
        // 兼容早期只有纯文本字符串格式的笔记。
        Value::String(text) => ModNote { text: text.clone(), images: Vec::new() },
        Value::Object(map) => ModNote {
            text: map
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            images: map
                .get("images")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .filter_map(load_note_image_entry)
                        .collect()
                })
                .unwrap_or_default(),
        },
        _ => ModNote::default(),
    }
}

fn note_to_value(note: &ModNote) -> Value {
    serde_json::json!({
        "text": note.text,
        "images": note.images,
    })
}

/// 把图片字节编成可直接写进 `.notes.json` 的 data URL。
pub fn image_data_url(mime: &str, bytes: &[u8]) -> String {
    format!("data:{mime};base64,{}", BASE64.encode(bytes))
}

/// 解析笔记图片 data URL，返回 `(mime, bytes)`。
pub fn parse_image_data_url(url: &str) -> Option<(String, Vec<u8>)> {
    let body = url.strip_prefix("data:")?;
    let (mime, payload) = body.split_once(";base64,")?;
    if !mime.starts_with("image/") || mime.contains(';') {
        return None;
    }
    let bytes = BASE64.decode(payload).ok()?;
    Some((mime.to_string(), bytes))
}

/// 文件路径对应的图片 MIME；不认识的扩展名不接收，避免写进无效 data URL。
pub fn image_mime_for_path(path: &Path) -> Option<&'static str> {
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        "bmp" => Some("image/bmp"),
        "tif" | "tiff" => Some("image/tiff"),
        _ => None,
    }
}

/// 按游戏读取笔记文件路径：优先用户在首页配置的覆盖路径，没配就用游戏目录下的默认。
/// game_key 明确取 "hk" / "silk"，避免两个游戏路径相同时误用对方的覆盖值。
pub(crate) fn notes_file_for_key(game_key: &str, game: &Path) -> PathBuf {
    let custom = config::notes_file_override(game_key);
    if custom.is_empty() {
        notes_file(game)
    } else {
        PathBuf::from(custom)
    }
}

/// 读写笔记时的自动分派：只有丝之歌目录才走 silk 覆盖，其余一律走 HK。
pub(crate) fn notes_file_for(game: &Path) -> PathBuf {
    let game_str = game.to_string_lossy();
    let key = if !config::silksong_game_path().is_empty()
        && game_str == config::silksong_game_path().as_str()
    {
        "silk"
    } else {
        "hk"
    };
    notes_file_for_key(key, game)
}

/// 把一张图片的 data URL 写到 KnightModder 自己的 note-images 目录，
/// 返回写进 `.notes.json` 的文件名。文件名取内容 SHA256 前 16 位，天然去重。
pub fn store_note_image(url: &str) -> Result<String, String> {
    let (mime, bytes) = parse_image_data_url(url)
        .ok_or_else(|| "笔记里有无法识别的图片。".to_string())?;
    let ext = mime
        .strip_prefix("image/")
        .unwrap_or("png")
        .replace("jpeg", "jpg");
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let digest = format!("{:x}", hasher.finalize());
    let file_name = format!("{}.{}", &digest[..16], ext);

    let dir = config::note_images_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("创建笔记图片目录失败：{e}"))?;
    let path = dir.join(&file_name);
    if !path.is_file() {
        std::fs::write(&path, &bytes)
            .map_err(|e| format!("写入笔记图片失败：{e}"))?;
    }
    Ok(file_name)
}

/// 读取笔记里的一条图片记录：新格式是 note-images 下的文件名，旧格式是 data URL。
/// 两种都统一还原成 data URL 交给 UI，保证界面不用关心存储形态。
fn load_note_image_entry(entry: &str) -> Option<String> {
    if entry.starts_with("data:") {
        return Some(entry.to_string());
    }
    let name = Path::new(entry).file_name()?.to_str()?;
    // 只接受我们自己的文件名形态，避免笔记被手改成 ../ 之类越权读取。
    if name.contains('/') || name.contains('\\') || name.is_empty() {
        return None;
    }
    let path = config::note_images_dir().join(name);
    let bytes = std::fs::read(&path).ok()?;
    let mime = image_mime_for_path(&path)?;
    Some(image_data_url(mime, &bytes))
}

/// 读取完整笔记（文本 + 图片）。文件单独存放，不参与 Mod 扫描与来源识别。
pub fn read_note_data(game_path: &str, name: &str) -> ModNote {
    if game_path.trim().is_empty() || name.trim().is_empty() {
        return ModNote::default();
    }
    let root = Path::new(game_path);
    let Ok(raw) = std::fs::read_to_string(notes_file_for(root)) else {
        return ModNote::default();
    };
    let Ok(value) = serde_json::from_str::<Value>(raw.trim_start_matches('\u{feff}')) else {
        return ModNote::default();
    };
    let Some(map) = value.as_object() else {
        return ModNote::default();
    };
    let key = normalize_key(name);
    map.iter()
        .find(|(existing, _)| existing.as_str() == name || normalize_key(existing) == key)
        .map(|(_, value)| note_from_value(value))
        .unwrap_or_default()
}

/// 只读取文本，供只需要文字的地方使用。
pub fn read_note(game_path: &str, name: &str) -> String {
    read_note_data(game_path, name).text
}

/// 轻量判断某个 Mod 是否做过笔记：不还原图片字节，供列表筛选快速调用。
pub fn has_note_data(game_path: &str, name: &str) -> bool {
    if game_path.trim().is_empty() || name.trim().is_empty() {
        return false;
    }
    let Ok(raw) = std::fs::read_to_string(notes_file_for(Path::new(game_path))) else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<Value>(raw.trim_start_matches('\u{feff}')) else {
        return false;
    };
    let Some(map) = value.as_object() else {
        return false;
    };
    let key = normalize_key(name);
    map.iter()
        .find(|(existing, _)| existing.as_str() == name || normalize_key(existing) == key)
        .and_then(|(_, value)| value.as_object())
        .map(|note| {
            let has_text = note
                .get("text")
                .and_then(Value::as_str)
                .is_some_and(|text| !text.trim().is_empty());
            let has_images = note
                .get("images")
                .and_then(Value::as_array)
                .is_some_and(|images| !images.is_empty());
            has_text || has_images
        })
        .unwrap_or(false)
}

/// 写入纯文本笔记（图片为空）。完整笔记请用 `write_note_data`。
pub fn write_note(game_path: &str, name: &str, note: &str) -> Result<(), String> {
    write_note_data(
        game_path,
        name,
        &ModNote {
            text: note.to_string(),
            images: Vec::new(),
        },
    )
}

/// 写入完整笔记。空笔记直接删除该条目，避免留下无意义空壳。
pub fn write_note_data(game_path: &str, name: &str, note: &ModNote) -> Result<(), String> {
    if game_path.trim().is_empty() {
        return Err("未选择游戏路径，无法保存笔记。".to_string());
    }
    if name.trim().is_empty() {
        return Err("Mod 名为空，无法保存笔记。".to_string());
    }
    if note.images.len() > MAX_NOTE_IMAGES {
        return Err(format!("一条笔记最多放 {MAX_NOTE_IMAGES} 张图片。"));
    }
    for image in &note.images {
        let Some((_, bytes)) = parse_image_data_url(image) else {
            return Err("笔记里有无法识别的图片。".to_string());
        };
        if bytes.len() > MAX_NOTE_IMAGE_BYTES {
            return Err("单张图片不能超过 8 MB。".to_string());
        }
    }

    let _guard = RECORD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = Path::new(game_path);
    let file = notes_file_for(root);
    let mut map = std::fs::read_to_string(&file)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(raw.trim_start_matches('\u{feff}')).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();

    let key = normalize_key(name);
    let aliases: Vec<String> = map
        .keys()
        .filter(|existing| normalize_key(existing) == key)
        .cloned()
        .collect();
    for alias in aliases {
        map.remove(&alias);
    }
    if !note.is_empty() {
        // 图片字节独立落盘到 KnightModder/note-images，JSON 里只留文件名。
        let mut stored = note.clone();
        for image in &mut stored.images {
            *image = store_note_image(image)?;
        }
        map.insert(key, note_to_value(&stored));
    }

    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建笔记目录失败：{e}"))?;
    }
    let text = serde_json::to_string_pretty(&Value::Object(map))
        .map_err(|e| format!("序列化笔记失败：{e}"))?;
    std::fs::write(&file, text).map_err(|e| format!("写入笔记失败：{e}"))
}

/// 启用 / 停用：把目录或 dll 在 Mods 与 Mods/Disabled 之间移动。
pub fn set_enabled(game_path: &str, name: &str, enabled: bool) -> Result<(), String> {
    let root = Path::new(game_path);
    let mods = mods_dir(root);
    let disabled = disabled_dir(root);

    let (from_dir, to_dir) = if enabled { (&disabled, &mods) } else { (&mods, &disabled) };
    let file_name = if mods.join(name).is_dir() || disabled.join(name).is_dir() {
        name.to_string()
    } else {
        format!("{name}.dll")
    };

    let from = from_dir.join(&file_name);
    let to = to_dir.join(&file_name);
    if !from.exists() {
        // 目标位置已经有它就是已经处于该状态
        if to.exists() {
            return Ok(());
        }
        return Err(format!("未找到 {name}（可能已被移动或删除）"));
    }

    if !to_dir.is_dir() {
        std::fs::create_dir_all(to_dir).map_err(|e| format!("创建目录失败：{e}"))?;
    }
    if to.exists() {
        fsutil::remove_path(&to)?;
    }
    fsutil::move_path(&from, &to).map_err(|e| format!("移动失败（文件被占用或没有权限）：{e}"))
}

/// 永久删除（Mods 与 Mods/Disabled 两处都删），并清掉元数据。
pub fn remove(game_path: &str, name: &str) -> Result<(), String> {
    let root = Path::new(game_path);
    let mut deleted = false;

    for base in [mods_dir(root), disabled_dir(root)] {
        for candidate in [base.join(name), base.join(format!("{name}.dll"))] {
            if candidate.exists() {
                fsutil::remove_path(&candidate)?;
                deleted = true;
            }
        }
    }

    if !deleted {
        return Err(format!("未找到 {name}"));
    }
    forget_metadata(root, name);
    Ok(())
}




fn forget_metadata(root: &Path, name: &str) {
    let file = metadata_file(root);
    let Ok(raw) = std::fs::read_to_string(&file) else {
        return;
    };
    let Ok(mut value) = serde_json::from_str::<Value>(raw.trim_start_matches('\u{feff}')) else {
        return;
    };
    if let Some(map) = value.as_object_mut() {
        map.remove(name);
        if let Ok(text) = serde_json::to_string_pretty(&value) {
            let _ = std::fs::write(&file, text);
        }
    }
}

/// 在线安装完成后写一条元数据（版本 + 包 sha256），本地列表和「已安装/待更新」都靠它。
pub fn record_install(
    game_path: &str,
    name: &str,
    version: &str,
    sha256: &str,
    repository: &str,
) {
    let _guard = RECORD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = Path::new(game_path);
    let file = metadata_file(root);
    let mut map = read_metadata(root);
    map.insert(
        name.to_string(),
        serde_json::json!({
            "package_sha256": sha256.to_uppercase(),
            "version": version,
            "install_time": crate::backend::now_hms(),
            "repository": repository,
            "files": installed_manifest(root, name),
        }),
    );
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string_pretty(&Value::Object(map)) {
        let _ = std::fs::write(&file, text);
    }
}

/// 手动安装同名 Mod 时清掉旧的一键安装记录，避免继续显示「一键安装」。
pub fn forget_install(game_path: &str, name: &str) {
    let _guard = RECORD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = Path::new(game_path);
    let file = metadata_file(root);
    let mut map = read_metadata(root);
    let key = normalize_key(name);
    map.retain(|existing, _| normalize_key(existing) != key);
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string_pretty(&Value::Object(map)) {
        let _ = std::fs::write(&file, text);
    }
}

/// 从本地文件安装 Mod：zip 解压到 `Mods/<文件名>/`，单个 dll 放进 `Mods/<文件名>/`。
/// 与 Python 版 install_mods 的行为一致（每个 Mod 一个目录，便于启停时整目录移动）。
pub fn install_files(
    game_path: &str,
    files: &[PathBuf],
    report: Reporter<'_>,
) -> Result<usize, String> {
    if files.is_empty() {
        return Ok(0);
    }
    let mods = mods_dir(Path::new(game_path));
    std::fs::create_dir_all(&mods).map_err(|e| format!("创建 Mods 目录失败：{e}"))?;

    let mut installed = 0usize;
    for file in files {
        let Some(stem) = file.file_stem().map(|s| s.to_string_lossy().to_string()) else {
            continue;
        };
        let ext = file
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let dest = mods.join(&stem);

        let result = match ext.as_str() {
            "zip" => {
                std::fs::create_dir_all(&dest)
                    .map_err(|e| format!("创建目录失败：{e}"))
                    .and_then(|_| fsutil::unzip_to(file, &dest))
            }
            "dll" => std::fs::create_dir_all(&dest)
                .map_err(|e| format!("创建目录失败：{e}"))
                .and_then(|_| {
                    let name = file.file_name().unwrap_or_default();
                    std::fs::copy(file, dest.join(name))
                        .map(|_| ())
                        .map_err(|e| format!("复制失败：{e}"))
                }),
            _ => std::fs::copy(file, mods.join(file.file_name().unwrap_or_default()))
                .map(|_| ())
                .map_err(|e| format!("复制失败：{e}")),
        };

        match result {
            Ok(()) => {
                installed += 1;
                // 本地导入覆盖了同名在线安装时，旧的「一键安装」元数据不再成立。
                forget_install(game_path, &stem);
                report(Msg::success(format!("已安装 {stem}")));
            }
            Err(e) => report(Msg::error(format!("{stem} 安装失败：{e}"))),
        }
    }
    Ok(installed)
}

/// Mod 的落地位置：目录（`Mods/<名>/`）或散装 dll，启用/停用两处都找。
pub fn mod_path(game_path: &str, name: &str) -> Option<PathBuf> {
    let root = Path::new(game_path);
    for base in [mods_dir(root), disabled_dir(root)] {
        let dir = base.join(name);
        if dir.is_dir() {
            return Some(dir);
        }
        let dll = base.join(format!("{name}.dll"));
        if dll.is_file() {
            return Some(dll);
        }
    }
    // 名字带空格/符号差异时再走一遍归一化匹配
    let key = normalize_key(name);
    for base in [mods_dir(root), disabled_dir(root)] {
        let Ok(entries) = std::fs::read_dir(&base) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            if normalize_key(&stem) == key {
                return Some(path);
            }
        }
    }
    None
}

/// 元数据里登记过的版本 / 包哈希 / 安装时间 / 仓库地址。
pub fn metadata_for(game_path: &str, name: &str) -> Option<(String, String, String, String)> {
    let map = read_metadata(Path::new(game_path));
    let entry = map.get(name)?;
    Some((
        entry.get("version").and_then(Value::as_str).unwrap_or("").to_string(),
        entry
            .get("package_sha256")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        entry
            .get("install_time")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        entry
            .get("repository")
            .or_else(|| entry.get("Repository"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    ))
}

/// Unity 的持久化目录：Mod 的 `*.GlobalSettings.json` 都写在这里，与 ModLog.txt 同级。
pub fn settings_dir() -> PathBuf {
    let profile = std::env::var("USERPROFILE").unwrap_or_default();
    Path::new(&profile)
        .join("AppData")
        .join("LocalLow")
        .join("Team Cherry")
        .join("Hollow Knight")
}

/// 设置文件名候选：Mod 显示名与文件名常不一致（ItemChanger → ItemChangerMod、
/// Randomizer 4 → RandomizerMod），按「原名 / 加 Mod / 去尾部版本号 / 去空格」逐一试。
fn config_stems(name: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let base = name.trim();
    if base.is_empty() {
        return out;
    }
    let mut push = |value: String| {
        if !value.is_empty() && !out.iter().any(|v| *v == value) {
            out.push(value);
        }
    };
    push(base.to_string());
    push(format!("{base}Mod"));
    if base.to_lowercase().ends_with("mod") && base.len() > 3 {
        push(base[..base.len() - 3].to_string());
    }
    let stripped: String = base
        .chars()
        .rev()
        .skip_while(|c| c.is_whitespace() || c.is_numeric() || matches!(c, '.' | '_' | '-'))
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    if !stripped.is_empty() && stripped != base {
        push(stripped.clone());
        push(format!("{stripped}Mod"));
    }
    let no_space = base.replace(' ', "");
    if no_space != base {
        push(no_space.clone());
        push(format!("{no_space}Mod"));
    }
    out
}

/// 找 Mod 的配置文件（`<名>.GlobalSettings.json` 优先，其次 Mod 目录里的 json）。
/// 与 Lumafly / Python 版同一套匹配顺序。
pub fn find_config_file(game_path: &str, name: &str) -> Option<PathBuf> {
    let stems = config_stems(name);

    // 1) 持久化目录里的 *.GlobalSettings.json
    let settings = settings_dir();
    if settings.is_dir() {
        let mut files: Vec<(String, PathBuf)> = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&settings) {
            for entry in entries.flatten() {
                let path = entry.path();
                let file_name = path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                if !file_name.to_lowercase().ends_with(".globalsettings.json") {
                    continue;
                }
                let stem = file_name.trim_end_matches(".GlobalSettings.json")
                    .trim_end_matches(".globalsettings.json")
                    .to_string();
                files.push((stem, path));
            }
        }
        for wanted in &stems {
            // 先精确，再忽略大小写，最后归一化
            if let Some((_, path)) = files.iter().find(|(stem, _)| stem == wanted) {
                return Some(path.clone());
            }
            if let Some((_, path)) = files
                .iter()
                .find(|(stem, _)| stem.to_lowercase() == wanted.to_lowercase())
            {
                return Some(path.clone());
            }
            if let Some((_, path)) = files
                .iter()
                .find(|(stem, _)| normalize_key(stem) == normalize_key(wanted))
            {
                return Some(path.clone());
            }
        }
    }

    // 2) 兜底：Mod 安装目录里的 json（只有一个 .json 时才认，避免打开无关资源）
    let dir = mod_path(game_path, name).filter(|p| p.is_dir());
    let Some(dir) = dir else {
        return None;
    };
    for candidate in [
        format!("{name}.GlobalSettings.json"),
        format!("{name}.json"),
        "GlobalSettings.json".to_string(),
        "Settings.json".to_string(),
        "settings.json".to_string(),
        "Config.json".to_string(),
        "config.json".to_string(),
    ] {
        let path = dir.join(&candidate);
        if path.is_file() {
            return Some(path);
        }
    }
    let mut found: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let file_name = path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            if file_name.starts_with('.') {
                continue;
            }
            if file_name.to_lowercase().ends_with(".json") {
                found.push(path);
            }
        }
    }
    if found.len() == 1 {
        return found.pop();
    }
    None
}

/// 从 Mod 文件夹里找 README 文档（优先 README.md，再 README.txt 等），
/// 供本地详情像在线详情一样展示完整说明。
pub fn read_local_readme(game_path: &str, name: &str) -> Option<String> {
    read_local_readme_with_path(game_path, name).map(|(text, _)| text)
}

/// 同 `read_local_readme`，额外返回 README 所在目录，供本地相对图片按目录解析。
pub(crate) fn read_local_readme_with_path(game_path: &str, name: &str) -> Option<(String, PathBuf)> {
    let path = mod_path(game_path, name)?;
    if path.is_dir() {
        readme_in_dir_with_path(&path)
    } else {
        None
    }
}

/// 在目录（最多两层子目录）里查找 README 文本文件并解码成字符串。
pub(crate) fn readme_in_dir(dir: &Path) -> Option<String> {
    readme_in_dir_with_path(dir).map(|(text, _)| text)
}

pub(crate) fn readme_in_dir_with_path(dir: &Path) -> Option<(String, PathBuf)> {
    let mut candidates: Vec<(usize, bool, PathBuf)> = Vec::new();
    collect_readme_candidates(dir, 0, &mut candidates);
    candidates.sort_by_key(|(depth, is_md, path)| (*depth, !*is_md, path.clone()));
    for (_, _, path) in candidates {
        if let Some(text) = read_text_file(&path) {
            if !text.trim().is_empty() {
                let parent = path
                    .parent()
                    .map(|p| p.to_path_buf())
                    .unwrap_or_else(|| dir.to_path_buf());
                return Some((text, parent));
            }
        }
    }
    None
}

fn collect_readme_candidates(dir: &Path, depth: usize, out: &mut Vec<(usize, bool, PathBuf)>) {
    if depth > 2 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if depth < 2 && !entry.file_name().to_string_lossy().starts_with('.') {
                collect_readme_candidates(&path, depth + 1, out);
            }
            continue;
        }
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower_full = file_name.to_ascii_lowercase();
        // 丝之歌停用 Mod 时会给包内文件加 .old 后缀，README 也要照常识别。
        let lower = lower_full.strip_suffix(".old").unwrap_or(&lower_full);
        if !lower.starts_with("readme") {
            continue;
        }
        let is_md = lower.ends_with(".md") || lower.ends_with(".markdown");
        let is_txt = lower.ends_with(".txt") || lower.ends_with(".rst");
        if !is_md && !is_txt {
            continue;
        }
        out.push((depth, is_md, path));
    }
}

fn read_text_file(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let text = decode_readme_text(&bytes);
    // 限制长度，避免异常大的 README 拖慢渲染。
    if text.chars().count() > 120_000 {
        Some(text.chars().take(120_000).collect())
    } else {
        Some(text)
    }
}

fn decode_readme_text(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    String::from_utf8_lossy(body).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "km-hk-mods-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn scan_only_accepts_dll_directly_inside_mod_folder() {
        let root = temp_root("layers");
        let mods = mods_dir(&root);
        let disabled = disabled_dir(&root);
        std::fs::create_dir_all(mods.join("Good")).unwrap();
        std::fs::write(mods.join("Good").join("main.dll"), b"dll").unwrap();
        std::fs::write(mods.join("RootLevel.dll"), b"dll").unwrap();
        std::fs::create_dir_all(mods.join("Deep").join("nested")).unwrap();
        std::fs::write(mods.join("Deep").join("nested").join("deep.dll"), b"dll").unwrap();
        std::fs::create_dir_all(mods.join("NoDll")).unwrap();
        std::fs::write(mods.join("NoDll").join("readme.txt"), b"txt").unwrap();
        std::fs::create_dir_all(disabled.join("Old")).unwrap();
        std::fs::write(disabled.join("Old").join("old.dll"), b"dll").unwrap();

        let list = scan(root.to_str().unwrap());
        let actual: Vec<(&str, bool)> = list
            .iter()
            .map(|mod_| (mod_.name.as_str(), mod_.enabled))
            .collect();
        assert_eq!(actual, vec![("Good", true), ("Old", false)]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scan_marks_one_click_only_for_recorded_mods() {
        let root = temp_root("source");
        let mods = mods_dir(&root);
        std::fs::create_dir_all(mods.join("Online")).unwrap();
        std::fs::write(mods.join("Online").join("online.dll"), b"dll").unwrap();
        std::fs::create_dir_all(mods.join("Manual")).unwrap();
        std::fs::write(mods.join("Manual").join("manual.dll"), b"dll").unwrap();
        std::fs::create_dir_all(metadata_file(&root).parent().unwrap()).unwrap();
        std::fs::write(
            metadata_file(&root),
            r#"{"Online":{"version":"2.0.0","package_sha256":"ABC"}}"#,
        )
        .unwrap();

        let list = scan(root.to_str().unwrap());
        let online = list.iter().find(|mod_| mod_.name == "Online").unwrap();
        assert_eq!(online.source, ModSource::OneClick);
        assert_eq!(online.version, "2.0.0");
        let manual = list.iter().find(|mod_| mod_.name == "Manual").unwrap();
        assert_eq!(manual.source, ModSource::Manual);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn overwritten_online_mod_becomes_manual_source() {
        let root = temp_root("overwrite-source");
        let dir = mods_dir(&root).join("Alpha");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("main.dll"), b"original").unwrap();
        record_install(root.to_str().unwrap(), "Alpha", "1.0", "ZIP", "repo");

        let source = |name: &str| {
            scan(root.to_str().unwrap())
                .into_iter()
                .find(|mod_| mod_.name == name)
                .map(|mod_| mod_.source)
        };
        assert_eq!(source("Alpha"), Some(ModSource::OneClick));

        std::fs::write(dir.join("main.dll"), b"manual overwrite").unwrap();
        assert_eq!(source("Alpha"), Some(ModSource::Manual));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_metadata_without_file_manifest_stays_one_click() {
        let root = temp_root("legacy-source");
        let dir = mods_dir(&root).join("Beta");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("main.dll"), b"dll").unwrap();
        std::fs::create_dir_all(metadata_file(&root).parent().unwrap()).unwrap();
        std::fs::write(
            metadata_file(&root),
            r#"{"Beta":{"version":"1.0","package_sha256":"ABC"}}"#,
        )
        .unwrap();
        let found = scan(root.to_str().unwrap())
            .into_iter()
            .find(|mod_| mod_.name == "Beta")
            .unwrap();
        assert_eq!(found.source, ModSource::OneClick);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn manual_install_clears_stale_online_metadata() {
        let root = temp_root("manual-clears");
        let dir = mods_dir(&root).join("Gamma");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Gamma.dll"), b"online").unwrap();
        record_install(root.to_str().unwrap(), "Gamma", "1.0", "ZIP", "repo");
        let source = root.join("Gamma.dll");
        std::fs::write(&source, b"manual").unwrap();

        install_files(root.to_str().unwrap(), &[source], &mut |_| {}).unwrap();
        let text = std::fs::read_to_string(metadata_file(&root)).unwrap_or_default();
        assert!(!text.contains("Gamma"), "手动安装后旧的一键安装记录应清除");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn manual_file_install_does_not_write_one_click_metadata() {
        let src = include_str!("mods.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let start = code.find("pub fn install_files(").unwrap();
        let end = start + code[start..]
            .find("/// Mod 的落地位置")
            .unwrap_or(code.len() - start);
        assert!(!code[start..end].contains("record_install"));
    }

    #[test]
    fn local_rows_show_both_install_sources() {
        let src = include_str!("../pages/local.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        assert!(code.contains("common::source_badge("));

        let common = include_str!("../pages/local_common.rs");
        let common = common.split("#[cfg(test)]").next().unwrap_or(common);
        assert!(common.contains("\"一键安装\""));
        assert!(common.contains("\"手动安装\""));
    }

    #[test]
    fn note_round_trips_with_multiline_text_and_normalized_lookup() {
        let root = temp_root("notes-roundtrip");
        write_note(
            root.to_str().unwrap(),
            "My Cool Mod",
            "第一行\n第二行：按 Shift 跳",
        )
        .unwrap();
        assert_eq!(
            read_note(root.to_str().unwrap(), "My Cool Mod"),
            "第一行\n第二行：按 Shift 跳"
        );
        assert_eq!(
            read_note(root.to_str().unwrap(), " MYCOOLMOD "),
            "第一行\n第二行：按 Shift 跳"
        );
        let raw = std::fs::read_to_string(notes_file(&root)).unwrap();
        assert!(raw.contains("第一行\\n第二行"));
        assert!(!metadata_file(&root).exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn empty_note_removes_entry_but_keeps_other_notes() {
        let root = temp_root("notes-empty");
        write_note(root.to_str().unwrap(), "Alpha", "alpha note").unwrap();
        write_note(root.to_str().unwrap(), "Beta", "").unwrap();
        assert_eq!(read_note(root.to_str().unwrap(), "Alpha"), "alpha note");
        assert!(read_note(root.to_str().unwrap(), "Beta").is_empty());
        let raw = std::fs::read_to_string(notes_file(&root)).unwrap();
        assert!(!raw.contains("Beta"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn note_file_is_independent_from_install_metadata() {
        let root = temp_root("notes-separate");
        record_install(
            root.to_str().unwrap(),
            "Alpha",
            "1.2.3",
            "abc",
            "https://example.com",
        );
        write_note(root.to_str().unwrap(), "Alpha", "手动记录").unwrap();

        let metadata = std::fs::read_to_string(metadata_file(&root)).unwrap();
        let notes = std::fs::read_to_string(notes_file(&root)).unwrap();
        assert!(metadata.contains("package_sha256"));
        assert!(!metadata.contains("手动记录"));
        assert!(notes.contains("手动记录"));
        assert_eq!(read_note(root.to_str().unwrap(), "Alpha"), "手动记录");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn note_images_round_trip_as_data_urls() {
        let root = temp_root("notes-images");
        let bytes = vec![0x89, b'P', b'N', b'G', 1, 2, 3];
        let url = image_data_url("image/png", &bytes);
        let note = ModNote {
            text: "先看图".to_string(),
            images: vec![url.clone()],
        };
        write_note_data(root.to_str().unwrap(), "Alpha", &note).unwrap();

        // `.notes.json` 里只存文件名，不存 base64；图片字节落到 KnightModder/note-images。
        let raw = std::fs::read_to_string(notes_file(&root)).unwrap();
        let value: Value = serde_json::from_str(&raw).unwrap();
        let stored_name = value["alpha"]["images"][0].as_str().unwrap().to_string();
        assert!(
            !stored_name.starts_with("data:"),
            "JSON 不应再内嵌 base64 图片"
        );
        assert!(stored_name.ends_with(".png"));
        let image_path = config::note_images_dir().join(&stored_name);
        assert_eq!(std::fs::read(&image_path).unwrap(), bytes);
        assert!(has_note_data(root.to_str().unwrap(), "Alpha"));

        let saved = read_note_data(root.to_str().unwrap(), "Alpha");
        assert_eq!(saved, note);
        let (mime, saved_bytes) = parse_image_data_url(&saved.images[0]).unwrap();
        assert_eq!(mime, "image/png");
        assert_eq!(saved_bytes, bytes);
        assert!(parse_image_data_url("https://example.com/a.png").is_none());
        let _ = std::fs::remove_file(image_path);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn old_string_notes_are_still_readable() {
        let root = temp_root("notes-legacy");
        std::fs::create_dir_all(notes_file(&root).parent().unwrap()).unwrap();
        std::fs::write(
            notes_file(&root),
            r#"{"Alpha":"旧版纯文本笔记"}"#,
        )
        .unwrap();
        let note = read_note_data(root.to_str().unwrap(), "Alpha");
        assert_eq!(note.text, "旧版纯文本笔记");
        assert!(note.images.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn note_pieces_round_trip_with_images_between_text() {
        let pieces = vec![
            NotePiece::Text("先看这里".to_string()),
            NotePiece::Image("data:image/png;base64,AAAA".to_string()),
            NotePiece::Text("再看这里".to_string()),
            NotePiece::Image("data:image/png;base64,BBBB".to_string()),
        ];
        let note = note_from_pieces(&pieces);
        assert_eq!(note.images.len(), 2);
        assert_eq!(split_note(&note), pieces);
    }

    #[test]
    fn legacy_note_images_fall_back_to_the_end() {
        let note = ModNote {
            text: "纯文本".to_string(),
            images: vec!["data:image/png;base64,AAAA".to_string()],
        };
        assert_eq!(
            split_note(&note),
            vec![
                NotePiece::Text("纯文本".to_string()),
                NotePiece::Image("data:image/png;base64,AAAA".to_string()),
            ]
        );
    }

    #[test]
    fn image_path_mime_only_accepts_supported_raster_formats() {
        assert_eq!(image_mime_for_path(Path::new("a.PNG")), Some("image/png"));
        assert_eq!(image_mime_for_path(Path::new("a.jpeg")), Some("image/jpeg"));
        assert_eq!(image_mime_for_path(Path::new("a.webp")), Some("image/webp"));
        assert_eq!(image_mime_for_path(Path::new("a.txt")), None);
    }

    #[test]
    fn readme_in_dir_prefers_markdown_and_reads_bom() {
        let dir = temp_root("readme-pref");
        std::fs::write(dir.join("README.txt"), "plain readme").unwrap();
        std::fs::write(dir.join("readme.md"), "\u{feff}# 标题\n正文").unwrap();
        assert_eq!(
            readme_in_dir(&dir).as_deref(),
            Some("# 标题\n正文"),
            "应优先读取 README.md 并去掉 UTF-8 BOM"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn readme_in_dir_finds_nested_readme_when_root_has_none() {
        let dir = temp_root("readme-nested");
        let docs = dir.join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        let utf16: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain("嵌套说明".encode_utf16().flat_map(|u| u.to_le_bytes()))
            .collect();
        std::fs::write(docs.join("ReadMe.txt"), utf16).unwrap();
        assert_eq!(readme_in_dir(&dir).as_deref(), Some("嵌套说明"));
        assert!(readme_in_dir(&dir.join("missing")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_local_readme_with_path_returns_readme_directory() {
        let root = temp_root("readme-path");
        let mod_dir = mods_dir(&root).join("Alpha");
        let docs = mod_dir.join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        std::fs::write(mod_dir.join("Alpha.dll"), b"dll").unwrap();
        std::fs::write(docs.join("README.md"), "# Alpha\n带图片的说明").unwrap();
        let (text, dir) = read_local_readme_with_path(root.to_str().unwrap(), "Alpha").unwrap();
        assert!(text.contains("带图片的说明"));
        assert_eq!(dir, docs);
        let _ = std::fs::remove_dir_all(&root);
    }
}
