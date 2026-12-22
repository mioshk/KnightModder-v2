//! 通用 DLL 插件宿主：exe 只负责发现、安装、加载 DLL 插件，并在软件窗口内渲染插件返回的界面描述。
//!
//! 插件就是一个 `.dll` 文件，放进 `Plugins/` 即被识别（像空洞骑士 Mod 一样）。
//! DLL 导出统一 C ABI，宿主不认识任何具体插件，新功能只写新 DLL，永不重新编译 KnightModder：
//!   km_plugin_info()             -> JSON 元数据(id/name/version/game/description)
//!   km_plugin_view(ctx_json)     -> JSON 界面描述(title/sections)
//!   km_plugin_action(req_json)   -> JSON 结果(message/refresh/error)
//!   km_plugin_free(ptr)          -> 释放 DLL 分配的字符串（跨模块必须用同一分配器）
//!
//! 字符串所有权：DLL 用 CString::into_raw 分配返回值，宿主只读后调用 km_plugin_free 释放；
//! 宿主传给 DLL 的 JSON 用 CString 分配，DLL 只读不释放。

use std::ffi::{CStr, CString};
use std::fs;
use std::os::raw::c_char;
use std::path::{Path, PathBuf};

use libloading::{Library, Symbol};
use serde::{Deserialize, Serialize};

use crate::backend::{config, fsutil, net, refs};

#[allow(non_camel_case_types)]
type km_plugin_info = unsafe extern "C" fn() -> *mut c_char;
#[allow(non_camel_case_types)]
type km_plugin_view = unsafe extern "C" fn(*const c_char) -> *mut c_char;
#[allow(non_camel_case_types)]
type km_plugin_action = unsafe extern "C" fn(*const c_char) -> *mut c_char;
#[allow(non_camel_case_types)]
type km_plugin_free = unsafe extern "C" fn(*mut c_char);
#[allow(non_camel_case_types)]
type km_plugin_ui = unsafe extern "C" fn(*const c_char, *mut usize) -> *const u8;

fn game_matches(value: &str, game: &str) -> bool {
    let value = value.trim().to_ascii_lowercase();
    match value.as_str() {
        "hk" | "hollow" => game.eq_ignore_ascii_case("hk"),
        "ss" | "silksong" => game.eq_ignore_ascii_case("ss"),
        "both" | "all" | "*" => true,
        _ => false,
    }
}

/// DLL 导出的元数据。
#[derive(Clone, Debug, Deserialize)]
pub struct PluginInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    pub game: String,
    #[serde(default)]
    pub description: String,
}

impl PluginInfo {
    pub fn matches_game(&self, game: &str) -> bool {
        game_matches(&self.game, game)
    }
}

/// DLL 返回的界面描述中的一个区块。
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Section {
    /// 顶部横幅：标题 + 副标题 + 状态角标。
    Hero {
        title: String,
        #[serde(default)]
        subtitle: String,
        #[serde(default)]
        status: String,
        #[serde(default)]
        tone: String,
        /// 状态位置的可点击按钮，由插件提供文案与动作。
        #[serde(default)]
        status_action: Option<PluginButton>,
    },
    /// 左文右按钮的操作条：图标、文案、文件框提示都由插件提供。
    /// extra_button 会排在主按钮左侧，用于插件自定义的次要操作。
    ActionRow {
        title: String,
        #[serde(default)]
        subtitle: String,
        action: String,
        #[serde(default)]
        label: String,
        #[serde(default)]
        file_picker: bool,
        #[serde(default)]
        arg: String,
        #[serde(default)]
        icon: String,
        #[serde(default)]
        prompt: String,
        #[serde(default)]
        extra_button: Option<PluginButton>,
    },
    Badge {
        text: String,
        #[serde(default)]
        tone: String,
    },
    Text {
        text: String,
        #[serde(default)]
        tone: String,
    },
    Button {
        label: String,
        action: String,
        #[serde(default)]
        file_picker: bool,
        #[serde(default)]
        arg: String,
        #[serde(default)]
        icon: String,
        #[serde(default)]
        prompt: String,
    },
    /// 两个等宽按钮同一行，文案与图标都由插件提供。
    ButtonRow {
        #[serde(default)]
        buttons: Vec<PluginButton>,
    },
    /// 卡片网格：每项可带封面图片（本地路径，宿主渲染）与操作按钮。
    List {
        #[serde(default)]
        title: String,
        #[serde(default)]
        subtitle: String,
        #[serde(default)]
        items: Vec<ListItem>,
    },
}

#[derive(Clone, Debug, Deserialize)]
pub struct ListItem {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub meta: String,
    /// 封面图片的本地绝对路径（例如皮肤文件夹里的 orbicon.png），可为空。
    #[serde(default)]
    pub cover: String,
    /// 标题右侧的行内小图标操作（例如重命名），图标名与动作都由插件提供。
    #[serde(default)]
    pub inline_actions: Vec<ListItemAction>,
    #[serde(default)]
    pub actions: Vec<ListItemAction>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ListItemAction {
    #[serde(default)]
    pub label: String,
    pub action: String,
    #[serde(default)]
    pub arg: String,
    /// 可选图标名（如 edit）；行内操作优先用图标按钮，留空则退回文字按钮。
    #[serde(default)]
    pub icon: String,
    /// 行内编辑动作：点击后宿主在名称处就地显示输入框，提交时把输入内容放进 req.value。
    #[serde(default)]
    pub edit: bool,
}

/// 插件按钮：宿主只按通用 icon 名渲染，不认识具体插件。
#[derive(Clone, Debug, Deserialize)]
pub struct PluginButton {
    pub label: String,
    pub action: String,
    #[serde(default)]
    pub file_picker: bool,
    #[serde(default)]
    pub arg: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub prompt: String,
}

#[derive(Clone, Debug, Deserialize, Default)]
pub struct PluginView {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub sections: Vec<Section>,
}

#[derive(Clone, Debug, Deserialize, Default)]
pub struct ActionResult {
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub refresh: bool,
    #[serde(default)]
    pub error: String,
    /// 插件请求宿主打开外部链接。
    #[serde(default)]
    pub open_url: String,
    /// 插件请求宿主用「在线模组」的一键安装流程安装这些 Mod（按目录里的精确 Name）。
    #[serde(default)]
    pub install_mods: Vec<String>,
    /// 插件为这次批量安装提供的操作 id，宿主用它跟踪进度并回刷对应插件视图。
    #[serde(default)]
    pub op_id: String,
    /// 返回给 WebView 插件页面的任意 JSON 数据（纯数据传递，宿主不解释内容）。
    #[serde(default)]
    pub data: serde_json::Value,
}

/// 插件包清单（plugin.json）：插件包 = plugin.json + DLL + WebView UI 资源。
#[derive(Clone, Debug, Deserialize)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    pub game: String,
    #[serde(default)]
    pub description: String,
    /// 包内 DLL 相对路径，默认 plugin.dll。
    #[serde(default = "default_manifest_dll")]
    pub dll: String,
    /// 包内 WebView 入口页面相对路径，默认 ui/index.html；留空表示没有网页界面。
    #[serde(default = "default_manifest_ui")]
    pub ui: String,
}

fn default_manifest_dll() -> String {
    "plugin.dll".to_string()
}

fn default_manifest_ui() -> String {
    "ui/index.html".to_string()
}

impl PluginManifest {
    fn to_info(&self) -> PluginInfo {
        PluginInfo {
            id: self.id.trim().to_string(),
            name: self.name.trim().to_string(),
            version: self.version.trim().to_string(),
            game: self.game.trim().to_string(),
            description: self.description.trim().to_string(),
        }
    }
}

/// 一个已安装插件：兼容旧版单 DLL，也支持带 WebView UI 的插件包目录。
#[derive(Clone, Debug)]
pub struct PluginPackage {
    pub info: PluginInfo,
    /// 插件 DLL 文件：旧版 Plugins/<id>.dll，插件包 Plugins/<id>/plugin.dll
    pub path: PathBuf,
    /// 插件包的 WebView 入口 HTML；旧版单 DLL 插件为 None（走旧版声明式界面）。
    pub ui_entry: Option<PathBuf>,
    /// DLL 是否内嵌了 WebView 界面资源（导出 `km_plugin_ui`），单 DLL 插件据此走网页界面。
    pub embedded_ui: bool,
}

impl PluginPackage {
    pub fn is_web(&self) -> bool {
        self.ui_entry.is_some() || self.embedded_ui
    }

    /// 插件 UI 根目录：WebView 自定义协议只允许访问这个目录。
    pub fn ui_root(&self) -> Option<&Path> {
        self.ui_entry.as_deref().and_then(Path::parent)
    }
}

/// 传给 DLL 的上下文（view / action 都会带）。
#[derive(Clone, Debug, Default, Serialize)]
pub struct PluginContext {
    pub game_path: String,
    pub silksong_path: String,
    pub app_dir: String,
    pub plugin_dir: String,
}

/// 可安装插件目录条目，来自 refs 指向的云端 plugins.json，只负责展示二维码。
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEntry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    pub game: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub quark_url: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub size_label: String,
}

impl CatalogEntry {
    pub fn matches_game(&self, game: &str) -> bool {
        game_matches(&self.game, game)
    }
}

fn app_dir() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("无法定位 KnightModder 目录：{e}"))?;
    Ok(exe
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from(".")))
}

fn plugins_root_in(app_dir: &Path) -> PathBuf {
    app_dir.join("Plugins")
}

pub fn plugins_root() -> PathBuf {
    app_dir()
        .map(|dir| plugins_root_in(&dir))
        .unwrap_or_else(|_| PathBuf::from("Plugins"))
}

/// 云端插件清单的本地缓存；只在断网或刷新失败时兜底，不作为分发来源。
pub fn catalog_cache_path() -> PathBuf {
    config::hollow_cache_dir().join("plugins.cache.json")
}

fn sort_entries(mut entries: Vec<CatalogEntry>) -> Vec<CatalogEntry> {
    entries.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
    entries
}

fn parse_catalog(text: &str) -> Vec<CatalogEntry> {
    serde_json::from_str::<Vec<CatalogEntry>>(text)
        .map(sort_entries)
        .unwrap_or_default()
}

/// 读缓存的云端清单；缓存也没有时显示空列表，不再读 exe 目录下的本地文件。
pub fn load_catalog() -> Vec<CatalogEntry> {
    let Ok(text) = fs::read_to_string(catalog_cache_path()) else {
        return Vec::new();
    };
    parse_catalog(&text)
}

/// 从 refs 指定的仓库拉取云端清单并写入本地缓存。
pub fn fetch_and_cache() -> Result<Vec<CatalogEntry>, String> {
    let cfg = refs::load();
    let (text, _) = net::fetch_github_file(&cfg.plugins.repo, &cfg.plugins.path)?;
    let entries = serde_json::from_str::<Vec<CatalogEntry>>(&text)
        .map_err(|e| format!("plugins.json 格式错误：{e}"))?;
    let sorted = sort_entries(entries);

    let path = catalog_cache_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let part = path.with_extension("json.part");
    if fs::write(&part, &text).is_ok() {
        let _ = fs::rename(&part, &path);
    }
    Ok(sorted)
}

fn safe_id(id: &str) -> bool {
    let id = id.trim();
    !id.is_empty()
        && id.len() <= 80
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn validate_info(info: &PluginInfo) -> Result<(), String> {
    if !safe_id(&info.id) {
        return Err("插件 id 只能含字母、数字、下划线或连字符".to_string());
    }
    if info.name.trim().is_empty() {
        return Err("插件缺少 name".to_string());
    }
    if info.version.trim().is_empty() {
        return Err("插件缺少 version".to_string());
    }
    if info.game.trim().is_empty() {
        return Err("插件缺少 game".to_string());
    }
    Ok(())
}

/// 读入 DLL 返回的 C 字符串并通过 DLL 自己的 free 释放，返回 Rust String。
unsafe fn take_cstr(ptr: *mut c_char, free: &Symbol<km_plugin_free>) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let text = CStr::from_ptr(ptr).to_string_lossy().into_owned();
    free(ptr);
    text
}

fn with_library<T>(
    dll: &Path,
    f: impl FnOnce(&Library) -> Result<T, String>,
) -> Result<T, String> {
    let lib = unsafe { Library::new(dll) }
        .map_err(|e| format!("加载插件 DLL 失败（{}）：{e}", dll.display()))?;
    f(&lib)
}

/// 检测 DLL 是否导出 `km_plugin_ui`（内嵌 WebView 界面资源的单 DLL 插件）。
fn has_embedded_ui(dll: &Path) -> bool {
    let Ok(lib) = (unsafe { Library::new(dll) }) else {
        return false;
    };
    unsafe { lib.get::<km_plugin_ui>(b"km_plugin_ui\0").is_ok() }
}

/// 读取插件元数据（安装前也要用它拿 id）。
pub fn read_info(dll: &Path) -> Result<PluginInfo, String> {
    with_library(dll, |lib| {
        let info: Symbol<km_plugin_info> = unsafe { lib.get(b"km_plugin_info\0") }
            .map_err(|e| format!("插件缺少 km_plugin_info 导出：{e}"))?;
        let free: Symbol<km_plugin_free> = unsafe { lib.get(b"km_plugin_free\0") }
            .map_err(|e| format!("插件缺少 km_plugin_free 导出：{e}"))?;
        let ptr = unsafe { info() };
        let json = unsafe { take_cstr(ptr, &free) };
        let parsed: PluginInfo = serde_json::from_str(&json)
            .map_err(|e| format!("插件元数据格式错误：{e}（{json}）"))?;
        validate_info(&parsed)?;
        Ok(parsed)
    })
}

/// 调用 km_plugin_view，拿到要在软件窗口内渲染的界面描述。
pub fn view(plugin: &PluginPackage, ctx: &PluginContext) -> Result<PluginView, String> {
    with_library(&plugin.path, |lib| {
        let func: Symbol<km_plugin_view> = unsafe { lib.get(b"km_plugin_view\0") }
            .map_err(|e| format!("插件缺少 km_plugin_view 导出：{e}"))?;
        let free: Symbol<km_plugin_free> = unsafe { lib.get(b"km_plugin_free\0") }
            .map_err(|e| format!("插件缺少 km_plugin_free 导出：{e}"))?;
        let ctx_json = serde_json::to_string(ctx).map_err(|e| e.to_string())?;
        let c_ctx = CString::new(ctx_json).map_err(|e| e.to_string())?;
        let ptr = unsafe { func(c_ctx.as_ptr()) };
        let json = unsafe { take_cstr(ptr, &free) };
        serde_json::from_str(&json).map_err(|e| format!("插件界面描述格式错误：{e}（{json}）"))
    })
}

/// 调用 km_plugin_action，req_json 由 UI 层构造。
pub fn action(plugin: &PluginPackage, req_json: &str) -> Result<ActionResult, String> {
    with_library(&plugin.path, |lib| {
        let func: Symbol<km_plugin_action> = unsafe { lib.get(b"km_plugin_action\0") }
            .map_err(|e| format!("插件缺少 km_plugin_action 导出：{e}"))?;
        let free: Symbol<km_plugin_free> = unsafe { lib.get(b"km_plugin_free\0") }
            .map_err(|e| format!("插件缺少 km_plugin_free 导出：{e}"))?;
        let c_req = CString::new(req_json).map_err(|e| e.to_string())?;
        let ptr = unsafe { func(c_req.as_ptr()) };
        let json = unsafe { take_cstr(ptr, &free) };
        serde_json::from_str(&json).map_err(|e| format!("插件动作结果格式错误：{e}（{json}）"))
    })
}

fn safe_rel_path(rel: &str) -> bool {
    let rel = rel.trim();
    if rel.is_empty() {
        return false;
    }
    let path = Path::new(rel);
    path.components().all(|component| {
        matches!(
            component,
            std::path::Component::Normal(_) | std::path::Component::CurDir
        )
    })
}

fn read_manifest(package_dir: &Path) -> Result<PluginManifest, String> {
    let path = package_dir.join("plugin.json");
    let text = fs::read_to_string(&path)
        .map_err(|e| format!("读取插件清单 plugin.json 失败（{}）：{e}", path.display()))?;
    let text = text.trim_start_matches('\u{feff}');
    let manifest: PluginManifest =
        serde_json::from_str(text).map_err(|e| format!("插件清单 plugin.json 格式错误：{e}"))?;
    validate_info(&manifest.to_info())?;
    if !safe_rel_path(&manifest.dll) {
        return Err("插件清单里的 dll 路径不合法".to_string());
    }
    if !manifest.ui.trim().is_empty() && !safe_rel_path(&manifest.ui) {
        return Err("插件清单里的 ui 路径不合法".to_string());
    }
    Ok(manifest)
}

fn package_from_dir(dir: &Path) -> Option<PluginPackage> {
    let manifest = read_manifest(dir).ok()?;
    let info = manifest.to_info();
    let dll_path = dir.join(manifest.dll.trim());
    if !is_dll(&dll_path) {
        return None;
    }
    let ui_raw = manifest.ui.trim();
    let ui_entry = if ui_raw.is_empty() {
        None
    } else {
        let entry = dir.join(ui_raw);
        entry.is_file().then_some(entry)
    };
    let embedded_ui = ui_entry.is_none() && has_embedded_ui(&dll_path);
    Some(PluginPackage {
        info,
        path: dll_path,
        ui_entry,
        embedded_ui,
    })
}

fn load_installed_in_with<F>(app_dir: &Path, game: &str, reader: &F) -> Vec<PluginPackage>
where
    F: Fn(&Path) -> Result<PluginInfo, String>,
{
    let root = plugins_root_in(app_dir);
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut found: Vec<PluginPackage> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(".bak-") || name.starts_with(".stage-") {
            continue;
        }
        if path.is_dir() {
            if let Some(plugin) = package_from_dir(&path) {
                if plugin.info.matches_game(game) {
                    found.push(plugin);
                }
            }
            continue;
        }
        if !is_dll(&path) {
            continue;
        }
        if let Ok(info) = reader(&path) {
            if info.matches_game(game) {
                let embedded_ui = has_embedded_ui(&path);
                found.push(PluginPackage {
                    info,
                    path,
                    ui_entry: None,
                    embedded_ui,
                });
            }
        }
    }
    // 同一个 id 同时有旧版单 DLL 和插件包时，优先使用带界面资源的那个（磁盘 UI 优先于内嵌 UI）。
    fn ui_rank(plugin: &PluginPackage) -> u8 {
        if plugin.ui_entry.is_some() {
            2
        } else if plugin.embedded_ui {
            1
        } else {
            0
        }
    }
    let mut by_id: std::collections::HashMap<String, PluginPackage> =
        std::collections::HashMap::new();
    for plugin in found {
        match by_id.get(&plugin.info.id) {
            Some(existing) if ui_rank(existing) > ui_rank(&plugin) => {}
            _ => {
                by_id.insert(plugin.info.id.clone(), plugin);
            }
        }
    }
    let mut plugins: Vec<PluginPackage> = by_id.into_values().collect();
    plugins.sort_by(|a, b| {
        a.info
            .name
            .cmp(&b.info.name)
            .then_with(|| a.info.id.cmp(&b.info.id))
    });
    plugins
}

pub fn load_installed(game: &str) -> Vec<PluginPackage> {
    let Ok(app_dir) = app_dir() else {
        return Vec::new();
    };
    load_installed_in_with(&app_dir, game, &read_info)
}

fn staging_dir(root: &Path) -> PathBuf {
    use std::time::{SystemTime, UNIX_EPOCH};
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    root.join(format!(".stage-{stamp}-{}", std::process::id()))
}

fn is_same_path(a: &Path, b: &Path) -> bool {
    a == b
        || a.canonicalize()
            .ok()
            .zip(b.canonicalize().ok())
            .map(|(x, y)| x == y)
            .unwrap_or(false)
}

fn is_dll(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("dll"))
            .unwrap_or(false)
}

fn find_dll(dir: &Path) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?.flatten();
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if name.starts_with("__macosx") {
            continue;
        }
        if path.is_dir() {
            if let Some(found) = find_dll(&path) {
                return Some(found);
            }
        } else if is_dll(&path) {
            return Some(path);
        }
    }
    None
}

/// 在解压目录里寻找插件包根目录（含 plugin.json 的目录）。
fn find_manifest_dir(dir: &Path) -> Option<PathBuf> {
    if dir.join("plugin.json").is_file() {
        return Some(dir.to_path_buf());
    }
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if !path.is_dir() || name.starts_with("__macosx") || name.starts_with('.') {
            continue;
        }
        if let Some(found) = find_manifest_dir(&path) {
            return Some(found);
        }
    }
    None
}

/// 删除同 id 的旧插件文件/目录，直接替换为新版本，不在 Plugins 目录留下备份。
fn remove_existing(root: &Path, id: &str) -> Result<(), String> {
    let old_dir = root.join(id);
    if old_dir.exists() {
        fsutil::remove_path(&old_dir).map_err(|e| format!("移除旧插件目录失败：{e}"))?;
    }
    let old_dll = root.join(format!("{id}.dll"));
    if old_dll.exists() {
        fs::remove_file(&old_dll).map_err(|e| format!("移除旧插件失败：{e}"))?;
    }
    Ok(())
}

fn install_package_in(root: &Path, package_root: &Path) -> Result<PluginPackage, String> {
    let manifest = read_manifest(package_root)?;
    let info = manifest.to_info();
    validate_info(&info)?;
    let dll_src = package_root.join(manifest.dll.trim());
    if !is_dll(&dll_src) {
        return Err(format!("插件包缺少 DLL：{}", manifest.dll.trim()));
    }
    let ui_raw = manifest.ui.trim();
    if !ui_raw.is_empty() && !package_root.join(ui_raw).is_file() {
        return Err(format!("插件包缺少界面入口：{ui_raw}"));
    }
    let dest = root.join(&info.id);
    if !is_same_path(package_root, &dest) {
        remove_existing(root, &info.id)?;
        fsutil::copy_recursive(package_root, &dest)
            .map_err(|e| format!("安装插件包失败：{e}"))?;
    }
    let dll_path = dest.join(manifest.dll.trim());
    let ui_entry = if ui_raw.is_empty() {
        None
    } else {
        let entry = dest.join(ui_raw);
        entry.is_file().then_some(entry)
    };
    let embedded_ui = ui_entry.is_none() && has_embedded_ui(&dll_path);
    Ok(PluginPackage {
        info,
        path: dll_path,
        ui_entry,
        embedded_ui,
    })
}

fn install_legacy_in<F>(
    root: &Path,
    dll_source: &Path,
    reader: &F,
) -> Result<PluginPackage, String>
where
    F: Fn(&Path) -> Result<PluginInfo, String>,
{
    let info = reader(dll_source)?;
    validate_info(&info)?;
    let dest = root.join(format!("{}.dll", info.id));
    if !is_same_path(dll_source, &dest) {
        remove_existing(root, &info.id)?;
        fs::copy(dll_source, &dest).map_err(|e| format!("安装插件失败：{e}"))?;
    }
    let embedded_ui = has_embedded_ui(&dest);
    Ok(PluginPackage {
        info,
        path: dest,
        ui_entry: None,
        embedded_ui,
    })
}

/// 从 zip / 文件夹 / 单个 dll 安装插件；同名 id 直接替换。
/// zip/文件夹里有 plugin.json 按插件包安装，否则按旧版单 DLL 插件安装。
fn install_in_with<F>(
    app_dir: &Path,
    source: &Path,
    reader: &F,
) -> Result<PluginPackage, String>
where
    F: Fn(&Path) -> Result<PluginInfo, String>,
{
    if !source.exists() {
        return Err(format!("插件文件不存在：{}", source.display()));
    }
    let root = plugins_root_in(app_dir);
    fs::create_dir_all(&root).map_err(|e| format!("创建插件目录失败：{e}"))?;

    let mut stage: Option<PathBuf> = None;
    let result = (|| {
        if source.is_file() {
            if is_dll(source) {
                return install_legacy_in(&root, source, reader);
            }
            if fsutil::is_zip(source) {
                let dir = staging_dir(&root);
                if dir.exists() {
                    let _ = fs::remove_dir_all(&dir);
                }
                fsutil::unzip_to(source, &dir)?;
                stage = Some(dir.clone());
                if let Some(pkg_root) = find_manifest_dir(&dir) {
                    return install_package_in(&root, &pkg_root);
                }
                let found = find_dll(&dir)
                    .ok_or_else(|| "压缩包里找不到 plugin.json 或 .dll 插件文件".to_string())?;
                return install_legacy_in(&root, &found, reader);
            }
            return Err("插件包必须是 .zip 插件包或 .dll 文件".to_string());
        }
        if source.is_dir() {
            if let Some(pkg_root) = find_manifest_dir(source) {
                return install_package_in(&root, &pkg_root);
            }
            let dll = find_dll(source)
                .ok_or_else(|| "文件夹里找不到 plugin.json 或 .dll 插件文件".to_string())?;
            return install_legacy_in(&root, &dll, reader);
        }
        Err("插件源不是文件也不是文件夹".to_string())
    })();
    if let Some(dir) = stage {
        let _ = fs::remove_dir_all(&dir);
    }
    result
}

pub fn install_from_path(source: &Path) -> Result<PluginPackage, String> {
    let app_dir = app_dir()?;
    install_in_with(&app_dir, source, &read_info)
}

fn uninstall_in(app_dir: &Path, id: &str) -> Result<(), String> {
    if !safe_id(id) {
        return Err("插件 id 不合法".to_string());
    }
    let root = plugins_root_in(app_dir);
    let target = root.join(format!("{id}.dll"));
    if target.exists() {
        fs::remove_file(&target).map_err(|e| format!("卸载插件失败：{e}"))?;
    }
    let package_dir = root.join(id);
    if package_dir.is_dir() {
        fs::remove_dir_all(&package_dir).map_err(|e| format!("卸载插件失败：{e}"))?;
    }
    // 安装时留下的 .bak-<id>-<pid>.dll / .bak-<id>-<pid> 插件包备份也要一起删，
    // 否则扫描时会把它当成已安装插件，卸载后卡片又变回「已安装」。
    let backup_prefix = format!(".bak-{id}-");
    if let Ok(entries) = fs::read_dir(&root) {
        for entry in entries.flatten() {
            let path = entry.path();
            let is_backup = path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with(&backup_prefix))
                .unwrap_or(false);
            if is_backup {
                let _ = fsutil::remove_path(&path);
            }
        }
    }
    Ok(())
}

pub fn uninstall(id: &str) -> Result<(), String> {
    let app_dir = app_dir()?;
    uninstall_in(&app_dir, id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn demo_info(id: &str, game: &str) -> PluginInfo {
        PluginInfo {
            id: id.to_string(),
            name: format!("Demo {id}"),
            version: "1.0.0".to_string(),
            game: game.to_string(),
            description: "测试插件".to_string(),
        }
    }

    #[test]
    fn info_game_filters_hk_and_ss() {
        assert!(demo_info("a", "hk").matches_game("hk"));
        assert!(!demo_info("a", "hk").matches_game("ss"));
        assert!(demo_info("b", "both").matches_game("ss"));
    }

    #[test]
    fn safe_id_rejects_path_traversal() {
        assert!(safe_id("customknight-skins_1"));
        assert!(!safe_id("../evil"));
        assert!(!safe_id("a/b"));
    }

    #[test]
    fn view_sections_parse_tag_and_items() {
        let json = r#"{"title":"示例插件","sections":[
            {"type":"hero","title":"示例插件","subtitle":"通用界面","status":"已就绪","tone":"success"},
            {"type":"action_row","title":"添加项目","subtitle":"选文件","action":"install","label":"选择文件","file_picker":true,"icon":"upload","prompt":"选择文件"},
            {"type":"list","title":"我的项目","items":[{"name":"A","meta":"12","cover":"C:/items/a/icon.png","inline_actions":[{"label":"重命名","icon":"edit","action":"rename","arg":"A","edit":true}],"actions":[{"label":"移除","action":"remove","arg":"A"}]}]}
        ]}"#;
        let view: PluginView = serde_json::from_str(json).unwrap();
        assert_eq!(view.title, "示例插件");
        assert_eq!(view.sections.len(), 3);
        match &view.sections[0] {
            Section::Hero { status, .. } => assert_eq!(status, "已就绪"),
            other => panic!("expected hero, got {other:?}"),
        }
        match &view.sections[1] {
            Section::ActionRow { file_picker, .. } => assert!(*file_picker),
            other => panic!("expected action_row, got {other:?}"),
        }
        match &view.sections[2] {
            Section::List { items, .. } => {
        assert_eq!(items[0].name, "A");
        assert!(items[0].cover.ends_with("icon.png"));
        assert_eq!(items[0].inline_actions[0].label, "重命名");
        assert_eq!(items[0].inline_actions[0].icon, "edit");
        assert_eq!(items[0].inline_actions[0].action, "rename");
        assert_eq!(items[0].inline_actions[0].arg, "A");
        assert!(items[0].inline_actions[0].edit);
        assert_eq!(items[0].actions[0].arg, "A");
        assert!(items[0].actions[0].icon.is_empty());
            }
            other => panic!("expected list, got {other:?}"),
        }
    }

    #[test]
    fn action_result_defaults_are_lenient() {
        let result: ActionResult = serde_json::from_str(r#"{"message":"已完成"}"#).unwrap();
        assert_eq!(result.message, "已完成");
        assert!(!result.refresh);
        assert!(result.error.is_empty());
        assert!(result.install_mods.is_empty());
        assert!(result.op_id.is_empty());
        let result: ActionResult =
            serde_json::from_str(r#"{"install_mods":["Mod A","Mod B"],"op_id":"op-1"}"#).unwrap();
        assert_eq!(result.install_mods, vec!["Mod A", "Mod B"]);
        assert_eq!(result.op_id, "op-1");
    }

    #[test]
    fn dll_plugin_install_discover_and_uninstall() {
        use std::time::{SystemTime, UNIX_EPOCH};
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("km-plugin-dll-{stamp}"));
        let app_dir = base.join("app");
        let source = base.join("pkg");
        fs::create_dir_all(&source).unwrap();
        let fake_dll = source.join("customknight-skins.dll");
        fs::write(&fake_dll, b"fake dll content").unwrap();

        let reader = |_path: &Path| Ok(demo_info("customknight-skins", "hk"));
        let installed = install_in_with(&app_dir, &fake_dll, &reader).unwrap();
        assert_eq!(installed.info.id, "customknight-skins");
        assert!(installed.path.is_file());

        let found = load_installed_in_with(&app_dir, "hk", &reader);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].info.id, "customknight-skins");
        assert!(load_installed_in_with(&app_dir, "ss", &reader).is_empty());

        let backup = plugins_root_in(&app_dir).join(".bak-customknight-skins-123.dll");
        fs::copy(&installed.path, &backup).unwrap();
        assert_eq!(load_installed_in_with(&app_dir, "hk", &reader).len(), 1);

        uninstall_in(&app_dir, "customknight-skins").unwrap();
        assert!(!backup.exists());
        assert!(load_installed_in_with(&app_dir, "hk", &reader).is_empty());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn plugin_package_install_discover_prefers_package_and_uninstalls() {
        use std::time::{SystemTime, UNIX_EPOCH};
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("km-plugin-package-{stamp}"));
        let app_dir = base.join("app");
        let source = base.join("pkg");
        fs::create_dir_all(source.join("ui")).unwrap();
        fs::write(
            source.join("plugin.json"),
            r#"{"id":"demo-pkg","name":"Demo Pkg","version":"1.2.0","game":"hk","description":"带界面的测试插件","dll":"plugin.dll","ui":"ui/index.html"}"#,
        )
        .unwrap();
        fs::write(source.join("plugin.dll"), b"fake dll content").unwrap();
        fs::write(source.join("ui/index.html"), b"<!doctype html>").unwrap();

        let reader = |_path: &Path| Ok(demo_info("demo-pkg", "hk"));
        let installed = install_in_with(&app_dir, &source, &reader).unwrap();
        assert_eq!(installed.info.id, "demo-pkg");
        assert!(installed.is_web());
        assert_eq!(installed.path, plugins_root_in(&app_dir).join("demo-pkg").join("plugin.dll"));
        assert!(installed.ui_entry.as_ref().unwrap().is_file());

        // 同 id 的旧版单 DLL 与插件包并存时，优先使用带界面的插件包。
        fs::write(plugins_root_in(&app_dir).join("demo-pkg.dll"), b"legacy dll").unwrap();
        let found = load_installed_in_with(&app_dir, "hk", &reader);
        assert_eq!(found.len(), 1);
        assert!(found[0].is_web());
        assert!(found[0]
            .ui_entry
            .as_ref()
            .unwrap()
            .ends_with(Path::new("ui").join("index.html")));

        // 从文件夹再次安装 = 升级：旧目录被备份，新目录生效。
        fs::write(source.join("ui/index.html"), b"<!doctype html><title>v2</title>").unwrap();
        let upgraded = install_in_with(&app_dir, &source, &reader).unwrap();
        assert_eq!(
            fs::read_to_string(upgraded.ui_entry.as_ref().unwrap()).unwrap(),
            "<!doctype html><title>v2</title>"
        );

        uninstall_in(&app_dir, "demo-pkg").unwrap();
        assert!(load_installed_in_with(&app_dir, "hk", &reader).is_empty());
        assert!(!plugins_root_in(&app_dir).join("demo-pkg").exists());
        let leftovers: Vec<String> = fs::read_dir(plugins_root_in(&app_dir))
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .filter(|name| name.starts_with(".bak-demo-pkg-"))
                    .collect()
            })
            .unwrap_or_default();
        assert!(leftovers.is_empty(), "卸载后不应残留备份：{leftovers:?}");
        let _ = fs::remove_dir_all(&base);
    }
}
