//! 应用根视图：选择页 / 主界面外壳 / 侧边栏 / 顶部工具栏 / 弹窗。

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use image::GenericImageView;

use gpui::{
    div, img, linear_color_stop, linear_gradient, prelude::*, px, AnyElement, App, BoxShadow,
    ClipboardEntry, ClipboardItem, Context, CursorStyle, Div, Entity, ExternalPaths, FocusHandle,
    Focusable, FontStyle, FontWeight, ImageFormat, IntoElement, MouseMoveEvent, ObjectFit, Point,
    Pixels, Render, ScrollHandle, Stateful, StrikethroughStyle, StyledText, TextRun,
    UniformListScrollHandle, UnderlineStyle, Window, WindowHandle,
};

use crate::backend::{
    api, art, clipboard_image, config, launch, mods, net, notices, online_install, plugin_web,
    profile_store, profiles, quark, quark_login, refs, share_code, steam, thunderstore,
    translate_cache, Msg,
};
use crate::backend::mods::ModNote;
use crate::log_view::{LogLineData, LogView};
use crate::backend::net::DownloadControl;
use crate::state::{
    AppState, DetailTarget, Dialog, DialogAction, DownloadTask, Game,
    LocalSort, LoginStatus, LogLevel, NoteEditorState, OnlineSort, Page, SilkOrdering,
    SilkTranslateField,
};
use crate::text_area::TextArea;
use crate::text_field::TextField;
use crate::theme::*;
use crate::widgets::*;

pub const APP_VERSION: &str = "2.10.1";
const CONTACT_TEXT: &str = "遇到问题欢迎点击下面的按钮联系我";
const CONTACT_URL: &str =
    "https://docs.qq.com/aio/DU2VHWGF0R2NtUWRI?opennew=1&client=qqclient_online&p=B77SDWn0hqsB6vHpfBIsx0";
const CONTACT_BUTTON: &str = "打开联系页面";

/// 暂时隐藏所有夸克登录入口；以后需要恢复时改成 `true` 即可，登录实现保持原样。
pub(crate) const QUARK_LOGIN_UI_ENABLED: bool = false;

const LOCAL_WATCH_INTERVAL: Duration = Duration::from_millis(250);

/// 方案目录切换期间暂停后台本地轮询：轮询线程扫描 `Mods` 时会短暂持有目录句柄，
/// 正巧撞上改名 / 建联接就会报「拒绝访问」。切换前先暂停并等当前扫描结束。
static LOCAL_WATCH_PAUSED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static LOCAL_WATCH_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 暂停本地轮询并等正在进行的扫描结束；离开作用域自动恢复。
struct WatchPauseGuard {
    _hold: std::sync::MutexGuard<'static, ()>,
}

impl WatchPauseGuard {
    fn new() -> Self {
        LOCAL_WATCH_PAUSED.store(true, std::sync::atomic::Ordering::SeqCst);
        let hold = LOCAL_WATCH_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Self { _hold: hold }
    }
}

impl Drop for WatchPauseGuard {
    fn drop(&mut self) {
        LOCAL_WATCH_PAUSED.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LocalWatchSnapshot {
    hollow: Vec<(String, bool, String, mods::ModSource)>,
    silk: Vec<(String, String, String, bool)>,
    /// `KMProfiles` 下现有的方案目录名（排序后）；外部删掉方案文件夹时靠差集发现。
    profile_dirs: Vec<String>,
    /// 丝之歌方案目录（`<游戏目录>/KMProfiles`）下的文件夹名。
    silk_profile_dirs: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum LocalWatchChange {
    Hollow,
    Silk,
    /// 两次轮询之间消失的方案目录名（可能是用户从资源管理器删了方案文件夹）。
    ProfileDirsRemoved(Vec<String>),
    /// 丝之歌方案目录被外部删除。
    SilkProfileDirsRemoved(Vec<String>),
}

const NOTE_EDITOR_PLACEHOLDER: &str = "记录用法、配置要点、需要手动记住的步骤…";

/// 方案卡配色照参考网页（HK 原值；丝之歌主题由 theme.rs 映射为莓果红棕令牌）。
const PROFILE_CARD_BG: u32 = 0x171A21;
const PROFILE_CARD_BORDER: u32 = 0x2A2F3A;
const PROFILE_CARD_BORDER_HOVER: u32 = 0x3A4150;
const PROFILE_CARD_TEXT: u32 = 0xE6E8EC;
const PROFILE_CARD_MUTED: u32 = 0x9AA3B2;
/// 方案说明字数上限：多行输入框下方实时显示「还能输入 xxx 字」。
const PROFILE_DESC_MAX_CHARS: usize = 233;
/// 方案卡固定尺寸与网格间距：三列布局，任何状态都保持同高，只替换卡内内容。
const PROFILE_CARD_WIDTH: f32 = 288.;
const PROFILE_CARD_HEIGHT: f32 = 148.;
const PROFILE_CARD_GAP: f32 = 12.;
const PROFILE_CARD_COLS: usize = 3;

impl LocalWatchSnapshot {
    fn capture() -> Self {
        let game_path = config::game_path();
        Self {
            hollow: mods::local_snapshot(&game_path),
            silk: thunderstore::installed_snapshot(&config::silksong_game_path()),
            profile_dirs: Self::capture_profile_dirs(&game_path),
            silk_profile_dirs: Self::capture_silk_profile_dirs(&config::silksong_game_path()),
        }
    }

    /// 列出游戏目录 `KMProfiles/` 下现有的方案文件夹名（只算目录，排序保证比较稳定）。
    fn capture_profile_dirs(game_path: &str) -> Vec<String> {
        if game_path.trim().is_empty() {
            return Vec::new();
        }
        Self::capture_dirs_in(&crate::backend::paths::profiles_root(std::path::Path::new(
            game_path,
        )))
    }

    /// 丝之歌方案目录在游戏根目录 `KMProfiles/` 下。
    fn capture_silk_profile_dirs(game_path: &str) -> Vec<String> {
        if game_path.trim().is_empty() {
            return Vec::new();
        }
        Self::capture_dirs_in(&crate::backend::paths::silk_profiles_root(
            std::path::Path::new(game_path),
        ))
    }

    fn capture_dirs_in(root: &std::path::Path) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(root) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .flatten()
            .filter(|entry| entry.file_type().map(|t| t.is_dir()).unwrap_or(false))
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .collect();
        names.sort();
        names
    }

    fn diff(before: &Self, after: &Self) -> Vec<LocalWatchChange> {
        let mut changes = Vec::with_capacity(4);
        if before.hollow != after.hollow {
            changes.push(LocalWatchChange::Hollow);
        }
        if before.silk != after.silk {
            changes.push(LocalWatchChange::Silk);
        }
        let removed: Vec<String> = before
            .profile_dirs
            .iter()
            .filter(|name| !after.profile_dirs.contains(name))
            .cloned()
            .collect();
        if !removed.is_empty() {
            changes.push(LocalWatchChange::ProfileDirsRemoved(removed));
        }
        let silk_removed: Vec<String> = before
            .silk_profile_dirs
            .iter()
            .filter(|name| !after.silk_profile_dirs.contains(name))
            .cloned()
            .collect();
        if !silk_removed.is_empty() {
            changes.push(LocalWatchChange::SilkProfileDirsRemoved(silk_removed));
        }
        changes
    }
}

/// Ctrl+A：用应用级按键监听统一处理两个游戏的本地列表。
///
/// 早先的 `key_context("SilkLocalList") + on_action` 依赖列表自身成为焦点节点，
/// 实际点击列表行并不会把焦点交给列表，所以按键不会走到那个 action。
/// 这里直接观察按键事件；文本输入框已有 `TextField` 上下文，跳过即可不抢它的全选。
pub fn bind_ctrl_a(cx: &mut App, window: &WindowHandle<AppRoot>) {
    let Ok(root) = window.entity(cx) else {
        return;
    };
    let main_window_id = window.window_id();

    // 笔记编辑器打开时，Ctrl+A / Delete / Backspace 必须只作用于编辑器内部。
    // 用 intercept（在 action 分发之前）抢先处理并 stop_propagation，
    // 否则焦点落在图片块或弹层背景上时，Ctrl+A 会穿透到底层把 Mod 列表全选。
    let editor_root = root.clone();
    cx.intercept_keystrokes(move |event, window, cx| {
        if window.window_handle().window_id() != main_window_id {
            return;
        }
        if editor_root.read(cx).state.note_editor.is_none() {
            return;
        }
        let stroke = &event.keystroke;
        let plain_ctrl = stroke.modifiers.control
            && !stroke.modifiers.alt
            && !stroke.modifiers.platform
            && !stroke.modifiers.shift;

        // 编辑器打开时 Ctrl+A 只全选文字输入框，绝不穿透到底层把 Mod 列表全选。
        if plain_ctrl && stroke.key.eq_ignore_ascii_case("a") {
            editor_root.update(cx, |this, cx| this.select_all_note_editor(cx));
            cx.stop_propagation();
        }
    })
    .detach();

    cx.observe_keystrokes(move |event, window, cx| {
        if window.window_handle().window_id() != main_window_id {
            return;
        }
        let stroke = &event.keystroke;
        // 插件列表项行内编辑：Enter 提交、Esc 取消，不把按键继续传给页面。
        if root.read(cx).plugin_inline_edit.is_some() {
            if stroke.key.eq_ignore_ascii_case("enter") {
                let _ = root.update(cx, |this, cx| this.commit_plugin_inline_edit(cx));
                cx.stop_propagation();
                return;
            }
            if stroke.key.eq_ignore_ascii_case("escape") {
                let _ = root.update(cx, |this, cx| this.cancel_plugin_inline_edit(cx));
                cx.stop_propagation();
                return;
            }
        }
        // 编辑器打开时，所有按键已由上面的拦截器处理，这里不再碰底下列表。
        if root.read(cx).state.note_editor.is_some() {
            if !stroke.key.eq_ignore_ascii_case("escape")
                && !(stroke.modifiers.control
                    && !stroke.modifiers.alt
                    && !stroke.modifiers.platform
                    && !stroke.modifiers.shift
                    && stroke.key.eq_ignore_ascii_case("v"))
            {
                return;
            }
        }
        let plain_ctrl = stroke.modifiers.control
            && !stroke.modifiers.alt
            && !stroke.modifiers.platform
            && !stroke.modifiers.shift;

        if stroke.key.eq_ignore_ascii_case("escape")
            && root.read(cx).note_image_viewer.is_some()
        {
            let _ = root.update(cx, |this, cx| this.close_note_image_viewer(cx));
            cx.stop_propagation();
            return;
        }

        // 详情笔记抽屉：Esc 先关原图查看器，再关抽屉（笔记编辑器打开时让编辑器自己处理）。
        if stroke.key.eq_ignore_ascii_case("escape")
            && root.read(cx).note_drawer_open
            && root.read(cx).state.note_editor.is_none()
        {
            let _ = root.update(cx, |this, cx| {
                this.note_drawer_open = false;
                cx.notify();
            });
            cx.stop_propagation();
            return;
        }

        // 分享码导入进度弹窗：安装中忽略 Esc，结束后可关闭。
        if stroke.key.eq_ignore_ascii_case("escape")
            && root.read(cx).share_import_progress.is_some()
        {
            let _ = root.update(cx, |this, cx| this.close_share_import_progress(cx));
            cx.stop_propagation();
            return;
        }

        // 方案弹窗：Esc 先退出分享码弹窗、再退出编辑卡，最后关弹窗。
        if stroke.key.eq_ignore_ascii_case("escape")
            && root.read(cx).state.profile_modal_open
        {
            let _ = root.update(cx, |this, cx| {
                if this.profile_share_mode.is_some() {
                    this.close_profile_share(cx);
                } else if this.profile_editor.is_some() {
                    this.cancel_profile_edit(cx);
                } else {
                    this.close_profile_modal(cx);
                }
            });
            cx.stop_propagation();
            return;
        }

        // 笔记编辑器打开时，Ctrl+V 优先接受剪贴板图片；处理成功就不再走文本粘贴。
        if plain_ctrl
            && stroke.key.eq_ignore_ascii_case("v")
            && root.read(cx).state.note_editor.is_some()
        {
            // 先走原生剪贴板：gpui 不认 CF_DIB，系统截图 / 微信截图会在这里命中。
            if let Some(url) = clipboard_image::screenshot_data_url() {
                let handled =
                    root.update(cx, |this, cx| this.paste_note_image_url(url, window, cx));
                if handled {
                    cx.stop_propagation();
                    return;
                }
            }
            let image = cx.read_from_clipboard().and_then(|item| {
                item.entries().iter().find_map(|entry| match entry {
                    ClipboardEntry::Image(image) => Some(image.clone()),
                    ClipboardEntry::String(_) => None,
                })
            });
            if let Some(image) = image {
                let handled =
                    root.update(cx, |this, cx| this.paste_note_image(&image, window, cx));
                if handled {
                    cx.stop_propagation();
                    return;
                }
            }
            // 有些截图工具只把图片文件路径放进剪贴板：读文件插入，但绝不把路径写进文本。
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                if let Some(url) = AppRoot::clipboard_image_url_from_text(&text) {
                    let handled =
                        root.update(cx, |this, cx| this.paste_note_image_url(url, window, cx));
                    if handled {
                        cx.stop_propagation();
                        return;
                    }
                }
            }
        }

        if !plain_ctrl || !stroke.key.eq_ignore_ascii_case("a") {
            return;
        }
        if event.context_stack.iter().any(|ctx| {
            ctx.contains("TextField") || ctx.contains("TextArea") || ctx.contains("LogView")
        }) {
            return;
        }
        let root = root.clone();
        root.update(cx, |root, cx| root.select_all_visible_local(cx));
    })
    .detach();
}

static DEBUG_PRINTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 后台下载线程 → 界面线程的事件。
enum InstallEvent {
    Msg(String, Msg),
    Progress(String, u64, u64),
    /// 安装计划：前置依赖在前、本体在后，进度胶囊按它显示序号。
    Plan(String, Vec<String>),
    Done(String, Result<online_install::Installed, String>),
}

/// API 安装后台线程 → 界面线程的事件。
enum ApiEvent {
    Msg(Msg),
    Progress(u64, u64),
    Done(Result<(), String>),
}

/// Thunderstore 下载 / 安装后台线程 → 界面线程的事件。
enum SilkEvent {
    Msg(String, Msg),
    Progress(String, u64, u64),
    /// 安装计划：依赖在前、目标包在后，进度胶囊按它显示序号。
    Plan(String, Vec<String>),
    Done(String, Result<thunderstore::InstalledRecord, String>),
}

/// 分享码导入时逐个安装 Mod 的后台线程 → 界面线程的事件。
enum ShareInstallEvent {
    Stage(String),
    Start { index: usize, display: String },
    Progress { index: usize, pct: u32 },
    Msg(Msg),
    Done {
        index: usize,
        label: String,
        detail: String,
        result: Result<(), String>,
    },
    Skipped {
        index: usize,
        label: String,
        detail: String,
    },
    Finished { installed: usize, skipped: Vec<String>, failed: Vec<String> },
}

/// 体积探测线程 → 界面线程的事件。
enum OnlineSizeEvent {
    Found(String, u64),
    WorkerDone,
}

/// 本地页「新增 / 编辑方案」的内联编辑器状态：只保存「在编辑哪个原方案」。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileEditor {
    /// 正在编辑的原方案名；空字符串表示新建。
    pub original: String,
    /// 这次编辑属于丝之歌（true）还是空洞骑士（false）。
    pub silk: bool,
}

impl ProfileEditor {
    pub fn is_new(&self) -> bool {
        self.original.is_empty()
    }
}

/// 方案分享码弹窗当前是导出还是导入。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileShareMode {
    Export,
    Import,
}

/// 分享码导入时单个 Mod 的安装状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShareImportStatus {
    Pending,
    Installing,
    Installed,
    Skipped,
    Failed,
}

/// 分享码导入进度列表里的一项。
#[derive(Clone, Debug)]
pub struct ShareImportItem {
    pub name: String,
    pub status: ShareImportStatus,
    /// 正在安装时的下载/安装进度 0~100。
    pub progress_pct: Option<u32>,
    /// 已安装版本号、跳过原因或失败原因。
    pub detail: Option<String>,
}

/// 分享码导入进度弹窗的数据：总 Mod 数、当前阶段和每个 Mod 的状态。
#[derive(Clone, Debug)]
pub struct ShareImportProgress {
    pub profile_name: String,
    pub is_silk: bool,
    pub phase: String,
    pub total: usize,
    pub items: Vec<ShareImportItem>,
    pub finished: bool,
}

impl ShareImportProgress {
    fn new(profile_name: String, is_silk: bool, mods: &[String]) -> Self {
        Self {
            profile_name,
            is_silk,
            phase: "正在准备安装…".to_string(),
            total: mods.len(),
            items: mods
                .iter()
                .map(|name| ShareImportItem {
                    name: name.clone(),
                    status: ShareImportStatus::Pending,
                    progress_pct: None,
                    detail: None,
                })
                .collect(),
            finished: false,
        }
    }

    fn count(&self, status: ShareImportStatus) -> usize {
        self.items.iter().filter(|item| item.status == status).count()
    }

    fn done_count(&self) -> usize {
        self.items
            .iter()
            .filter(|item| {
                matches!(
                    item.status,
                    ShareImportStatus::Installed
                        | ShareImportStatus::Skipped
                        | ShareImportStatus::Failed
                )
            })
            .count()
    }

    fn percent(&self) -> u32 {
        if self.finished || self.total == 0 {
            return 100;
        }
        let mut value = self.done_count() as f32;
        if let Some(current) = self
            .items
            .iter()
            .find(|item| item.status == ShareImportStatus::Installing)
        {
            if let Some(pct) = current.progress_pct {
                value += pct.min(100) as f32 / 100.0;
            }
        }
        // 未完成时最多显示 99%，避免最后一个 Mod 还在收尾就提前到 100%。
        (((value / self.total as f32) * 100.0).round() as u32).min(99)
    }
}

/// DLL 插件列表项的行内编辑状态：宿主只按插件给的 edit 动作在名称处就地输入，
/// 提交时把输入内容作为通用 `value` 字段传回 DLL。
pub struct PluginInlineEdit {
    pub section_index: usize,
    pub item_index: usize,
    pub action: String,
    pub arg: String,
    pub field: Entity<TextField>,
}

pub struct AppRoot {
    pub state: AppState,
    pub local_search: Entity<TextField>,
    pub online_search: Entity<TextField>,
    /// 夸克登录弹窗里粘贴 Cookie 的输入框
    pub login_field: Entity<TextField>,
    /// 丝之歌在线页搜索框
    pub silk_search: Entity<TextField>,
    /// 丝之歌本地模组页搜索框
    pub silk_local_search: Entity<TextField>,
    /// 本地页「新增 / 编辑方案」的名称输入框
    pub profile_name_field: Entity<TextField>,
    /// 本地页「新增 / 编辑方案」的说明输入框（多行大输入框）
    pub profile_desc_field: Entity<TextArea>,
    /// 方案分享码弹窗的输入框：导出时显示生成的分享码，导入时用来粘贴。
    pub profile_share_field: Entity<TextArea>,
    /// 方案分享码弹窗当前模式；None 表示没打开。
    pub profile_share_mode: Option<ProfileShareMode>,
    /// 最近一次导出的分享码（复制按钮按它写入剪贴板）。
    pub profile_share_code: String,
    /// 方案分享码弹窗里的就地错误提示。
    pub profile_share_error: Option<String>,
    /// 分享码导入的 Mod 安装任务是否还在后台进行。
    pub share_import_active: bool,
    /// 分享码导入进度弹窗；None 表示当前没有在导入或已关闭。
    pub share_import_progress: Option<ShareImportProgress>,
    /// 进度弹窗是否已最小化为右下角悬浮进度条。
    pub share_import_minimized: bool,
    /// 正在新增 / 编辑方案；None 表示没有在编辑
    pub profile_editor: Option<ProfileEditor>,
    /// 方案弹窗里当前选中的卡片（单选）；只存在于本次弹窗，关闭即清空。
    pub profile_selected: std::collections::BTreeSet<String>,
    /// 鼠标悬停中的方案名；悬停时在光标旁浮出完整说明，不改变卡片高度。
    pub profile_hovered: Option<String>,
    /// 当前悬停在顶栏哪个按钮上：悬停时按钮图标和文字一起转白。
    pub header_hover: Option<&'static str>,
    /// 鼠标悬停方案时的窗口坐标（浮层说明跟随鼠标定位）。
    pub profile_hover_pos: Option<Point<Pixels>>,
    /// 方案弹窗编辑卡里的就地错误提示（重名 / 超长），比再弹一层对话框顺手
    pub profile_edit_error: Option<String>,
    /// 方案弹窗卡片区的滚动位置
    pub profile_scroll: ScrollHandle,
    pub profile_scrollbar_drag: Arc<Mutex<Option<ScrollbarDrag>>>,
    /// 笔记编辑器：纯文字输入框（只放文字），图片集中放在输入框下方。
    pub note_text_field: Option<Entity<TextArea>>,
    /// 笔记编辑器集中展示的图片 data URL，按插入顺序排列。
    pub note_image_urls: Vec<String>,
    /// 已经把哪个 Mod 的笔记原文装进编辑器，避免每次重绘都覆盖用户输入。
    pub note_loaded_key: Option<String>,
    /// data URL → 可直接用于 img() 的图片资源，避免每次重绘重新解码。
    pub note_image_assets: HashMap<String, Arc<gpui::Image>>,
    /// data URL → 图片原始宽高，用于按原始比例显示，不必每次重绘重新解码。
    pub note_image_sizes: HashMap<String, (u32, u32)>,
    /// DLL 插件返回的本地图片（皮肤 orbicon.png）路径 → 可渲染图片，避免每次重绘重新解码。
    pub plugin_covers: HashMap<String, Arc<gpui::Image>>,
    /// 插件页面内容区的滚动位置与自绘滚动条状态。
    pub plugin_page_scroll: ScrollHandle,
    pub plugin_page_scroll_bounds: ScrollHandle,
    pub plugin_page_scrollbar_drag: Arc<Mutex<Option<ScrollbarDrag>>>,
    /// 插件列表项当前正在行内编辑（重命名等）；None 表示没有打开的输入框。
    pub plugin_inline_edit: Option<PluginInlineEdit>,
    /// 当前插件包的 WebView2 子窗口（仅带 ui 的插件包使用）。
    pub plugin_webview: Option<plugin_web::PluginWebView>,
    /// WebView 实例序号：关闭/重开插件后旧的轮询任务据此自动退出。
    pub plugin_web_instance: u64,
    /// 点击笔记图片后打开的原图查看器：(data URL, 原始宽高)。
    pub note_image_viewer: Option<(String, (u32, u32))>,
    /// 笔记编辑弹窗图片单行横向滚动的位置。
    pub note_image_scroll: ScrollHandle,
    /// 详情右侧笔记抽屉是否打开（右上角「笔记」按钮 / 遮罩 / Esc 控制）。
    pub note_drawer_open: bool,
    /// 笔记抽屉正文的滚动位置。
    pub note_drawer_scroll: ScrollHandle,
    /// 当前原图查看器展示的是开发者赞赏码：只显示图片本体，不显示尺寸小字/按钮。
    pub note_viewer_is_reward: bool,
    /// 本地模组列表左键按下位置：指针移动超过阈值才进入拖拽，避免手抖把刚打开的详情关闭。
    pub local_drag_origin: Option<(f32, f32)>,
    /// 老安装记录没有完整 README 时，按包键缓存补全的说明。
    pub silk_local_readmes: HashMap<String, String>,
    pub silk_local_readme_loading: Option<String>,
    pub silk_local_readme_seq: u64,
    /// 已读过安装目录 README 的包键，避免每帧重复扫盘。
    pub silk_local_readme_checked: HashSet<String>,
    /// 已尝试联网补全 README 的包键：失败后不在渲染时反复重试。
    pub silk_local_readme_fetch_attempted: HashSet<String>,
    /// 空洞骑士本地详情从 Mod 文件夹里读到的 README 原文（按 Mod 名缓存）。
    pub hollow_local_readmes: HashMap<String, String>,
    /// 本地 README 所在目录，用于解析相对图片路径。
    pub hollow_local_readme_dirs: HashMap<String, PathBuf>,
    /// 已尝试从 Mod 文件夹读取过 README 的 Mod 名，避免每帧重复扫盘。
    pub hollow_local_readme_checked: HashSet<String>,
    /// 本地详情（空洞骑士 + 丝之歌）一键翻译：按 "hk:<名>" / "ss:<键>" 缓存译文。
    pub local_detail_translations: HashMap<String, String>,
    pub local_detail_showing_translated: Option<String>,
    pub local_detail_translating: Option<String>,
    /// 自动翻译失败的缓存键：避免详情渲染时反复触发同一个失败请求。
    pub local_detail_translate_failed: HashSet<String>,
    /// 本地详情翻译请求序号：正文更新后旧译文/旧请求结果不再生效。
    pub local_detail_translate_seq: u64,
    /// 空洞骑士在线详情打开时自动加载 README：按 Mod 名缓存正文/图片基址或错误，避免重复联网。
    pub hollow_online_readmes: HashMap<String, Result<(String, String), String>>,
    pub hollow_online_readme_loading: HashSet<String>,
    /// 空洞骑士详情一键翻译：译文按 Mod 名缓存，显示/进行中状态也按名字区分。
    pub hollow_detail_translations: HashMap<String, String>,
    pub hollow_detail_showing_translated: Option<String>,
    pub hollow_detail_translating: Option<String>,
    /// 每次会话只做一次启动检查；筛选/搜索都走本地计算。
    pub silk_startup_check_done: bool,
    /// 列表请求序号：显式刷新时旧响应直接丢弃，避免覆盖新结果。
    pub silk_list_seq: u64,
    /// 详情请求序号：自动预取与手动点击交错时，旧响应不能覆盖新选中的包。
    pub silk_detail_seq: u64,
    /// 从本地模组页点“更新”时记下包键，详情加载完成后直接执行安装。
    pub silk_pending_update: Vec<String>,
    /// 「开始Mod版游戏」触发的 API 安装：装完后自动启动游戏。
    pub launch_after_api: bool,
    /// 启动时只静默检查一次软件更新：有更新才打开更新窗口。
    pub startup_update_checked: bool,
    /// 本窗口渲染时使用的主题。
    theme_silk: bool,
    /// 丝之歌三处滚动位置：在线列表 / 右侧详情 / 本地列表，选中后不跳位
    pub silk_scroll: ScrollHandle,
    pub silk_scroll_bounds: ScrollHandle,
    pub silk_detail_scroll: ScrollHandle,
    /// 右侧详情抽屉正文共用一条外置滚动条：几何取自外层 pane，不压正文卡片。
    pub detail_scroll: ScrollHandle,
    pub detail_scroll_bounds: ScrollHandle,
    pub detail_scrollbar_drag: Arc<Mutex<Option<ScrollbarDrag>>>,
    pub detail_scroll_target: Option<DetailTarget>,
    /// 详情右侧悬浮操作栏当前悬停的按钮 key；None 表示全部收起。
    pub detail_rail_hover: Option<&'static str>,
    /// 详情左下角翻译热区是否悬停；true 时整个「译」按钮与总是翻译开关滑出。
    pub detail_translate_hover: bool,
    /// 翻译按钮拖动后的停靠位置 (left, bottom)，None 表示默认贴左边缘居中。
    pub detail_translate_pos: Option<(f32, f32)>,
    /// 正在拖动翻译按钮时的起点记录：(鼠标 x, 鼠标 y, 起始 left, 起始 bottom)。
    pub detail_translate_drag: Option<(f32, f32, f32, f32)>,
    /// 本次按下是否已移动超过阈值（用于区分拖动与点击）。
    pub detail_translate_moved: bool,
    /// 翻译按钮被拖动过后保持完整按钮展开。
    pub detail_translate_pinned: bool,
    /// 当前窗口高度，用于计算翻译按钮默认居中位置与拖动边界。
    pub detail_viewport_h: f32,
    pub silk_local_scroll: ScrollHandle,
    pub silk_local_scroll_bounds: ScrollHandle,
    pub silk_scrollbar_drag: Arc<Mutex<Option<ScrollbarDrag>>>,
    pub silk_local_scrollbar_drag: Arc<Mutex<Option<ScrollbarDrag>>>,
    /// 筛选菜单内容的滚动条：三组选项共用一条，可拖动。
    pub silk_filter_scroll: ScrollHandle,
    pub silk_filter_scrollbar_drag: Arc<Mutex<Option<ScrollbarDrag>>>,
    /// 空洞骑士标签筛选菜单的滚动条：与丝之歌筛选同款。
    pub online_filter_scroll: ScrollHandle,
    pub online_filter_scrollbar_drag: Arc<Mutex<Option<ScrollbarDrag>>>,
    /// Thunderstore 图标缓存：URL → gpui 图片字节
    pub silk_images: Arc<Mutex<HashMap<String, Arc<gpui::Image>>>>,
    /// 正在下载中的图标：避免列表刷新/点击详情时同一张图重复入队。
    pub silk_images_inflight: Arc<Mutex<std::collections::HashSet<String>>>,
    /// 取消扫码登录：后台轮询每 2 秒看一次这个标记
    pub login_cancel: Arc<AtomicBool>,
    /// 底部日志坞的可选中文本视图
    pub log_view: Entity<LogView>,
    /// 底部日志坞的滚动条：新日志到达时自动滚到底部
    pub log_scroll: ScrollHandle,
    pub log_scroll_len: usize,
    /// 两个列表的滚动条：handle 读滚动状态，drag 记住拖拽起点。
    pub local_scroll: ScrollHandle,
    /// 列表卡片外的滚动条轨道几何句柄。
    pub local_scroll_bounds: ScrollHandle,
    pub online_scroll: UniformListScrollHandle,
    /// 虚拟列表内部 handle 的边界不含右侧留白；滚动条用它单独取卡片几何。
    pub online_scroll_bounds: ScrollHandle,
    pub local_scrollbar_drag: Arc<Mutex<Option<ScrollbarDrag>>>,
    pub online_scrollbar_drag: Arc<Mutex<Option<ScrollbarDrag>>>,
    /// 空洞骑士列表体积预取：序号用于丢弃旧批次，cancel 用于中止旧线程。
    pub online_size_seq: u64,
    pub online_size_cancel: Arc<AtomicBool>,
    /// 自动检测：启动时后台预热文件系统缓存；用户点击时始终重新扫描，不读旧结果。
    pub detected_dirs_inflight: Arc<AtomicBool>,
    pub pending_detect_game: Option<Game>,
    /// 本地列表的焦点锚点：点列表行/切到本地页时把焦点从搜索框移走，
    /// 否则全局 Ctrl+A 会按设计让给 TextField，看起来像“全选失效”。
    pub local_list_focus: FocusHandle,
}

impl AppRoot {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let local_search = cx.new(|cx| {
            TextField::new("搜索本地 Mod…", cx).with_right_padding(px(30.))
        });
        cx.observe(&local_search, |this, field, cx| {
            let query = field.read(cx).content();
            if this.state.local_query == query {
                return;
            }
            this.state.local_query = query;
            this.state.online.selected = 0;
            this.state.close_detail();
            cx.notify();
        })
        .detach();

        let online_search = cx.new(|cx| {
            TextField::new("搜索在线 Mod…", cx).with_right_padding(px(30.))
        });
        cx.observe(&online_search, |this, field, cx| {
            let query = field.read(cx).content();
            if this.state.online.query == query {
                return;
            }
            this.state.online.query = query;
            this.state.online.selected = 0;
            this.state.close_detail();
            cx.notify();
        })
        .detach();

        let login_field = cx.new(|cx| TextField::new("粘贴夸克 Cookie（__pus=…; __puus=…）", cx));

        let silk_search = cx.new(|cx| {
            TextField::new("搜索 Thunderstore Mod…", cx).with_right_padding(px(30.))
        });
        cx.observe(&silk_search, |this, field, cx| {
            // 全量列表已在内存里，搜索即时生效，不再防抖请求服务器。
            let query = field.read(cx).content();
            if this.state.silk.query == query {
                return;
            }
            this.state.silk.query = query;
            this.state.close_detail();
            cx.notify();
        })
        .detach();

        let profile_name_field = cx.new(|cx| TextField::new("请输入名称", cx));
        let profile_desc_field = cx.new(|cx| TextArea::new("请输入说明（可选）", cx));
        // 说明输入框内容变化时重绘编辑弹窗，实时更新「还能输入 xxx 字」。
        cx.observe(&profile_desc_field, |_, _, cx| cx.notify()).detach();
        let profile_share_field =
            cx.new(|cx| TextArea::new("粘贴方案分享码（以 KM1- 开头）", cx));
        let silk_local_search = cx.new(|cx| {
            TextField::new("搜索已安装插件…", cx).with_right_padding(px(30.))
        });
        cx.observe(&silk_local_search, |this, field, cx| {
            let query = field.read(cx).content();
            if this.state.silk.local_query == query {
                return;
            }
            this.state.silk.local_query = query;
            this.state.close_detail();
            cx.notify();
        })
        .detach();

        // 先把旧版散落在下载目录根部的元数据缓存搬进各自的 cache/，再加载缓存。
        config::migrate_cache_files();
        let mut state = AppState::load();
        // 全局色板在 main.rs 里已按 config 设好；这里只记录本窗口应使用的主题，
        // 让圆形揭示窗口能覆盖成另一个主题而不改全局标志。
        let theme_silk = state.is_silksong();
        state.refresh_mods();
        let log_scroll_len = state.log.len();
        let log_view = cx.new(|cx| LogView::new(cx));

        Self {
            state,
            local_search,
            online_search,
            login_field,
            silk_search,
            silk_local_search,
            profile_name_field,
            profile_desc_field,
            profile_share_field,
            profile_share_mode: None,
            profile_share_code: String::new(),
            profile_share_error: None,
            share_import_active: false,
            share_import_progress: None,
            share_import_minimized: false,
            profile_editor: None,
            profile_selected: std::collections::BTreeSet::new(),
            profile_hovered: None,
            header_hover: None,
            profile_hover_pos: None,
            profile_edit_error: None,
            profile_scroll: ScrollHandle::default(),
            profile_scrollbar_drag: Arc::new(Mutex::new(None)),
            note_text_field: None,
            note_image_urls: Vec::new(),
            note_loaded_key: None,
            note_image_assets: HashMap::new(),
            note_image_sizes: HashMap::new(),
            plugin_covers: HashMap::new(),
            plugin_page_scroll: ScrollHandle::default(),
            plugin_page_scroll_bounds: ScrollHandle::default(),
            plugin_page_scrollbar_drag: Arc::new(Mutex::new(None)),
            plugin_inline_edit: None,
            plugin_webview: None,
            plugin_web_instance: 0,
            note_image_viewer: None,
            note_image_scroll: ScrollHandle::default(),
            note_drawer_open: false,
            note_drawer_scroll: ScrollHandle::default(),
            note_viewer_is_reward: false,
            local_drag_origin: None,
            silk_local_readmes: HashMap::new(),
            silk_local_readme_loading: None,
            silk_local_readme_seq: 0,
            silk_local_readme_checked: HashSet::new(),
            silk_local_readme_fetch_attempted: HashSet::new(),
            hollow_local_readmes: HashMap::new(),
            hollow_local_readme_dirs: HashMap::new(),
            hollow_local_readme_checked: HashSet::new(),
            local_detail_translations: HashMap::new(),
            local_detail_showing_translated: None,
            local_detail_translating: None,
            local_detail_translate_failed: HashSet::new(),
            local_detail_translate_seq: 0,
            hollow_online_readmes: HashMap::new(),
            hollow_online_readme_loading: HashSet::new(),
            hollow_detail_translations: HashMap::new(),
            hollow_detail_showing_translated: None,
            hollow_detail_translating: None,
            silk_startup_check_done: false,
            silk_list_seq: 0,
            silk_detail_seq: 0,
            silk_pending_update: Vec::new(),
            launch_after_api: false,
            startup_update_checked: false,
            theme_silk,
            silk_scroll: ScrollHandle::default(),
            silk_scroll_bounds: ScrollHandle::default(),
            silk_detail_scroll: ScrollHandle::default(),
            detail_scroll: ScrollHandle::default(),
            detail_scroll_bounds: ScrollHandle::default(),
            detail_scrollbar_drag: Arc::new(Mutex::new(None)),
            detail_scroll_target: None,
            detail_rail_hover: None,
            detail_translate_hover: false,
            detail_translate_pos: None,
            detail_translate_drag: None,
            detail_translate_moved: false,
            detail_translate_pinned: false,
            detail_viewport_h: 900.0,
            silk_local_scroll: ScrollHandle::default(),
            silk_local_scroll_bounds: ScrollHandle::default(),
            silk_scrollbar_drag: Arc::new(Mutex::new(None)),
            silk_local_scrollbar_drag: Arc::new(Mutex::new(None)),
            silk_filter_scroll: ScrollHandle::default(),
            silk_filter_scrollbar_drag: Arc::new(Mutex::new(None)),
            online_filter_scroll: ScrollHandle::default(),
            online_filter_scrollbar_drag: Arc::new(Mutex::new(None)),
            silk_images: Arc::new(Mutex::new(HashMap::new())),
            silk_images_inflight: Arc::new(Mutex::new(std::collections::HashSet::new())),
            login_cancel: Arc::new(AtomicBool::new(false)),
            log_view,
            log_scroll: ScrollHandle::default(),
            log_scroll_len,
            local_scroll: ScrollHandle::default(),
            local_scroll_bounds: ScrollHandle::default(),
            online_scroll: UniformListScrollHandle::default(),
            online_scroll_bounds: ScrollHandle::default(),
            local_scrollbar_drag: Arc::new(Mutex::new(None)),
            online_scrollbar_drag: Arc::new(Mutex::new(None)),
            online_size_seq: 0,
            online_size_cancel: Arc::new(AtomicBool::new(false)),
            detected_dirs_inflight: Arc::new(AtomicBool::new(false)),
            pending_detect_game: None,
            local_list_focus: cx.focus_handle(),
        }
    }

    /// 窗口建好后调用（不能在 `new()` 里做——那时实体还没建好，spawn 出来的回调
    /// 永远不会跑）。启动时并行：清残留浏览器配置、预热 Thunderstore 包索引、
    /// 拉在线目录、取 Steam 封面、校验夸克账号。
    pub fn boot(&mut self, cx: &mut Context<Self>) {
        crate::backend::applog::trace(format!(
            "boot: page={} game_path={:?} silksong_path={:?}",
            self.state.page.title(),
            self.state.game_path,
            self.state.silksong_game_path
        ));
        // 不再有普通模式：进入管理器就启用方案。没有方案记录时自动创建并应用
        // 「默认方案」接管现有 Mods，之后按已应用方案校正联接指向（首次会做一次性迁移）。
        if !self.state.game_path.trim().is_empty() {
            let _watch = WatchPauseGuard::new();
            if let Err(e) = self.state.ensure_hollow_profile_layout() {
                self.state.log_error(format!("初始化方案目录失败：{e}"));
            }
            self.state.refresh_mods();
        }

        // 丝之歌同样：进入即启用方案，没有方案记录就自动补「默认方案」并接管 BepInEx。
        if !self.state.silksong_game_path.trim().is_empty() {
            let _watch = WatchPauseGuard::new();
            if let Err(e) = self.state.ensure_silk_profile_layout() {
                self.state.log_error(format!("初始化丝之歌方案目录失败：{e}"));
            }
            self.state.refresh_silk_installed();
        }

        // 清掉上次异常退出留下的登录用浏览器配置（正常关闭会自己删）
        cx.background_executor()
            .spawn(async {
                quark_login::clean_profiles();
            })
            .detach();

        // 和 r2modman 一样在后台预热整站包索引；安装时就不用逐个依赖联网查详情。
        cx.background_executor()
            .spawn(async {
                thunderstore::refresh_package_index_if_stale();
            })
            .detach();

        // 先刷新云端引用清单，再拉在线目录；失败时用缓存/默认值继续。
        let refs_task = cx
            .background_executor()
            .spawn(async move { refs::refresh() });
        cx.spawn(async move |this, cx| {
            let result = refs_task.await;
            let _ = this.update(cx, |this, cx| {
                match &result {
                    Ok(refs) => crate::backend::applog::info(format!(
                        "refs.json 云端刷新成功：share={:?}",
                        refs.share_text()
                    )),
                    Err(e) => this
                        .state
                        .log_warning(format!("引用清单刷新失败，使用本地缓存：{e}")),
                }
                // 插件中心清单同样云端优先；失败时保留上次缓存。
                this.refresh_plugins_from_cloud(cx);
                // 启动时始终静默核对一次在线目录；旧 ETag 的 304 会把缓存锁在旧版本，
                // 所以这里也走强制拉取，不用条件请求。
                this.refresh_online(cx);
                cx.notify();
            });
        })
        .detach();

        if QUARK_LOGIN_UI_ENABLED {
            self.verify_quark(cx);
        }
        // 分区/分类必须在进入丝之歌页之前就备好，否则下拉里只剩“全部分区”。
        self.ensure_silk_filters(cx);
        if self.state.is_silksong() {
            self.ensure_silk_list(cx);
            if self.state.page == Page::Local {
                if self.state.silk.installed_selected.is_none() {
                    self.state.silk.installed_selected =
                        self.state.silk.installed.first().map(|r| r.key.clone());
                }
                self.ensure_silk_local_readme(cx);
            }
        }
        // 有缓存列表就先补体积；刷新到新目录时 fetch_online 会再触发一次。
        if !self.state.online.mods.is_empty() {
            self.prefetch_online_sizes(cx);
        }
        // 软件内与外部资源管理器的改动都走同一套快照轮询，本地页无需手动刷新。
        self.start_local_watcher(cx);
        // 目录检测在后台预热，用户点「自动检测」时直接读缓存。
        self.start_detection(None, cx);
        // 启动时只静默检查一次软件更新：有更新直接打开更新窗口，无更新不打扰。
        if !self.startup_update_checked {
            self.startup_update_checked = true;
            self.check_update_silent(cx);
        }
        // 通知中心：后台静默拉取公告，失败保留本地缓存、不打扰用户。
        self.refresh_notices(cx);
    }

    /// 后台静默拉取通知中心公告；拉取失败保持现状（缓存或空列表）。
    fn refresh_notices(&mut self, cx: &mut Context<Self>) {
        let task = cx
            .background_executor()
            .spawn(async move { notices::fetch_and_cache() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(list) = result {
                    this.state.notices = list;
                    // 弹窗正开着时，新拉到的公告也视为已查看，避免红点又亮起。
                    if this.state.notice_open {
                        this.state.mark_notices_read();
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 四个搜索框共用的清空按钮：X 始终显示（空框时更淡），点击后走 TextField::clear，
    /// 由原有 observer 同步状态并收起详情。
    pub(crate) fn search_field_with_clear(
        &self,
        field: Entity<TextField>,
        id: &'static str,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let has_text = !field.read(cx).content().is_empty();
        let icon_color = if has_text { TEXT } else { TEXT_MUTED };
        let clear = field.clone();
        // 圆形按钮画在输入框内部右侧；TextField 已用 with_right_padding 预留 30px。
        let clear_button = div()
            .absolute()
            .right(px(6.))
            .top(px(6.))
            .size(px(18.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(rgb(if has_text { RAISED } else { PANEL }))
            .border_1()
            .border_color(rgb(if has_text { BORDER_STRONG } else { BORDER }))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(ACCENT_SOFT)).border_color(rgb(ACCENT)))
            .id(id)
            .on_click(cx.listener(move |_, _, _, cx| {
                let _ = clear.update(cx, |field, cx| field.clear(cx));
            }))
            .child(icon("close", 10., icon_color));

        div().relative().w_full().child(field).child(clear_button)
    }

    /// 后台只读轮询两款游戏的本地模组目录：外部资源管理器增删 Mod 后自动刷新。
    /// 只比较界面真正展示的数据，改 README、配置等无关写入不会触发重绘。
    fn start_local_watcher(&self, cx: &mut Context<Self>) {
        let (tx, rx) = mpsc::channel::<LocalWatchChange>();
        // 后台 executor 要求 future 是 Send，不能捕获 UI Context；这里只做文件 IO，
        // 用独立线程更合适，界面更新仍通过 mpsc 交给下面的 cx.spawn。
        let mut last = LocalWatchSnapshot::capture();
        std::thread::Builder::new()
            .name("km-local-watch".into())
            .spawn(move || loop {
                std::thread::sleep(LOCAL_WATCH_INTERVAL);
                if LOCAL_WATCH_PAUSED.load(std::sync::atomic::Ordering::SeqCst) {
                    continue;
                }
                // 和 WatchPauseGuard 互斥：扫描期间方案目录切换会等它扫完。
                let next = {
                    let _hold = LOCAL_WATCH_LOCK
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if LOCAL_WATCH_PAUSED.load(std::sync::atomic::Ordering::SeqCst) {
                        continue;
                    }
                    LocalWatchSnapshot::capture()
                };
                for change in LocalWatchSnapshot::diff(&last, &next) {
                    let _ = tx.send(change);
                }
                last = next;
            })
            .ok();

        cx.spawn(async move |this, cx| loop {
            let changes: Vec<LocalWatchChange> = rx.try_iter().collect();
            if !changes.is_empty() {
                let _ = this.update(cx, |this, cx| {
                    let mut hollow = false;
                    let mut silk = false;
                    let mut removed_profile_dirs: Vec<String> = Vec::new();
                    let mut removed_silk_profile_dirs: Vec<String> = Vec::new();
                    for change in changes {
                        match change {
                            LocalWatchChange::Hollow => hollow = true,
                            LocalWatchChange::Silk => silk = true,
                            LocalWatchChange::ProfileDirsRemoved(dirs) => {
                                removed_profile_dirs.extend(dirs);
                            }
                            LocalWatchChange::SilkProfileDirsRemoved(dirs) => {
                                removed_silk_profile_dirs.extend(dirs);
                            }
                        }
                    }
                    if this.reconcile_removed_profile_dirs(&removed_profile_dirs) {
                        hollow = true;
                    }
                    if this.reconcile_removed_silk_profile_dirs(&removed_silk_profile_dirs) {
                        silk = true;
                    }
                    if hollow {
                        this.state.refresh_mods();
                    }
                    if silk {
                        this.state.refresh_silk_installed();
                    }
                    cx.notify();
                });
            }
            cx.background_executor().timer(LOCAL_WATCH_INTERVAL).await;
        })
        .detach();
    }

    /// 真正把主窗口切到目标游戏。只在旧内容淡出到透明后调用，
    /// 淡出期间界面仍是旧游戏，切换本身不会被看见。
    fn apply_game_switch(&mut self, next: Game, cx: &mut Context<Self>) {
        self.state.switch_game(next);
        // 插件页面绑定切换前的游戏上下文，切游戏时回到普通页面。
        self.state.active_plugin = None;
        self.state.plugin_view = None;
        self.plugin_inline_edit = None;
        self.plugin_webview = None;
        self.plugin_web_instance = self.plugin_web_instance.wrapping_add(1);
        let _ = config::set_last_game(next.config_key());
        self.theme_silk = self.state.is_silksong();
        cx.notify();
    }

    /// 丝之歌首次进入时的筛选/列表/详情准备。
    /// 必须在淡入结束后做：这段准备会占用主线程，放进淡出与淡入之间会让切到丝之歌
    /// 比切回空洞骑士明显更慢；移到淡入后，两个方向的切换动画速度就完全一致。
    fn prepare_silk_after_switch(&mut self, cx: &mut Context<Self>) {
        if !self.state.is_silksong() {
            return;
        }
        self.ensure_silk_filters(cx);
        self.ensure_silk_list(cx);
        if self.state.page == Page::Local {
            if self.state.silk.installed_selected.is_none() {
                self.state.silk.installed_selected =
                    self.state.silk.installed.first().map(|r| r.key.clone());
            }
            self.ensure_silk_local_readme(cx);
        } else if self.state.page == Page::Online {
            self.state.refresh_silk_installed();
            self.ensure_silk_detail(cx);
        }
    }

    /// 侧边栏封面图兼作切换按钮：空洞骑士 ↔ 丝之歌。直接切换，无过渡动画。
    /// 页签不重置，下次启动也停在切过去的那款。
    pub fn switch_game(
        &mut self,
        _origin: Point<Pixels>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = if self.state.is_silksong() {
            Game::Hollow
        } else {
            Game::Silksong
        };
        let target_silk = next == Game::Silksong;

        self.apply_game_switch(next, cx);
        set_silk_theme(target_silk);
        self.prepare_silk_after_switch(cx);
        cx.notify();
    }

    /// 侧边栏两个启动按钮共用的入口：两个游戏、两种模式都走这里。
    /// `vanilla = true` 启动原版，否则启动 Mod 版；界面上的按钮结构完全一致。
    pub fn launch_game(&mut self, vanilla: bool, cx: &mut Context<Self>) {
        let path = self.state.current_game_path().to_string();
        if path.is_empty() {
            let name = if self.state.is_silksong() { "丝之歌" } else { "空洞骑士" };
            self.state.show_error(
                "未选择游戏路径",
                format!("请先选择《{name}》游戏目录。"),
            );
            cx.notify();
            return;
        }

        let result = if self.state.is_silksong() {
            launch::launch_silksong(&path, vanilla)
        } else if vanilla {
            // 空洞骑士的 Modding API 是 dll 替换式：先还原内置原版 dll，再启动。
            let mut queued = Vec::new();
            let restored = api::restore(&path, &mut |m| queued.push(m));
            for m in queued {
                self.state.push_msg(m);
            }
            match restored {
                Ok(_) => {
                    self.state.set_api_enabled(api::is_enabled(&path));
                    self.state.refresh();
                    launch::launch(&path).map(|msg| format!("已还原原版。{msg}"))
                }
                Err(e) => Err(e),
            }
        } else if !api::is_enabled(&path) {
            // 没装 API 时点「开始Mod版游戏」：直接在按钮上装 API，装完自动启动。
            if self.state.api_installing {
                cx.notify();
                return;
            }
            self.launch_after_api = true;
            self.install_api(cx);
            cx.notify();
            return;
        } else {
            // 点「开始Mod版游戏」直接用当前已应用的方案。
            launch::launch(&path)
        };

        match result {
            Ok(msg) => {
                self.state.log_success(msg);
            }
            Err(e) => {
                self.state.show_error("无法启动游戏", e);
            }
        }
        cx.notify();
    }

    /// 缓存立即可用；启动时仍后台全量核对一次，避免旧缓存把待更新压成“最新”。
    pub fn ensure_silk_list(&mut self, cx: &mut Context<Self>) {
        if self.silk_startup_check_done {
            return;
        }
        self.silk_startup_check_done = true;
        // 缓存列表已经可见，先把它自带的图标加载出来，不要等点击或联网刷新。
        self.load_silk_images(32, cx);
        // 详情也不等点击：第一项先用本地缓存显示，再后台拉 README / 依赖。
        self.ensure_silk_detail(cx);

        // 轻量指纹只看第一页的总数和最新更新时间，老 Mod 的新版本不会改变它；
        // 因此只要有缓存也必须全量拉一次，和空洞骑士启动核对保持一致。
        // 后台失败时 fetch_silk_silently 会静默保留缓存，不打扰用户。
        self.fetch_silk_silently(cx);
    }

    /// 加载 Thunderstore 分类与分区；缓存命中时先显示，网络结果再覆盖。
    pub fn ensure_silk_filters(&mut self, cx: &mut Context<Self>) {
        if !self.state.silk.filters.categories.is_empty()
            && !self.state.silk.filters.sections.is_empty()
        {
            return;
        }
        let cached = thunderstore::load_filters_cache();
        if !cached.categories.is_empty() || !cached.sections.is_empty() {
            self.state.silk.filters = cached;
            cx.notify();
        }
        let filters_task = cx
            .background_executor()
            .spawn(async move { thunderstore::fetch_filters() });
        cx.spawn(async move |this, cx| {
            if let Ok(filters) = filters_task.await {
                let _ = this.update(cx, |this, cx| {
                    this.state.silk.filters = filters;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// 校验已保存的 Cookie 并取回昵称；失败只写日志，不弹窗（不打扰启动）。
    pub fn verify_quark(&mut self, cx: &mut Context<Self>) {
        let cookie = config::quark_cookie();
        if cookie.trim().is_empty() {
            self.state.settings.quark_logged_in = false;
            self.state.quark_account = None;
            return;
        }
        let task = cx
            .background_executor()
            .spawn(async move { quark::Quark::new(&cookie).account() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(nick) => {
                        this.state.settings.quark_logged_in = true;
                        this.state.quark_account = Some(nick);
                    }
                    Err(e) => {
                        this.state.settings.quark_logged_in = false;
                        this.state.quark_account = None;
                        this.state.log_warning(format!("夸克登录态无效：{e}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ==================== 夸克登录 ====================

    pub fn open_login(&mut self, cx: &mut Context<Self>) {
        if !QUARK_LOGIN_UI_ENABLED {
            return;
        }
        self.state.login_open = true;
        // 扫码流程还在跑时不要重置成 Idle，否则弹窗会假装「什么都没发生」
        if !self.state.qr_running {
            self.state.login_status = if self.state.settings.quark_logged_in {
                LoginStatus::Ok(
                    self.state
                        .quark_account
                        .clone()
                        .unwrap_or_else(|| "已登录".to_string()),
                )
            } else {
                LoginStatus::Idle
            };
        }
        let field = self.login_field.clone();
        let _ = cx.update_entity(&field, |field, cx| field.clear(cx));
        cx.notify();
    }

    pub fn close_login(&mut self, cx: &mut Context<Self>) {
        self.state.login_open = false;
        // 关弹窗就等于放弃这次扫码：让后台轮询自己退出并关掉浏览器
        self.login_cancel.store(true, Ordering::SeqCst);
        if !self.state.qr_running {
            self.state.login_status = LoginStatus::Idle;
        }
        cx.notify();
    }

    /// 扫码登录：开一个独立配置的浏览器窗口显示夸克登录页，
    /// 后台每 2 秒经 DevTools 协议读一次 Cookie，出现 `__pus` 就算登录完成。
    pub fn start_qr_login(&mut self, cx: &mut Context<Self>) {
        if self.state.qr_running {
            return;
        }
        self.state.qr_running = true;
        self.state.login_status = LoginStatus::Waiting;
        self.state
            .log_info("正在打开浏览器窗口，请用手机夸克 App 扫码登录…");
        self.login_cancel.store(false, Ordering::SeqCst);
        cx.notify();

        let cancel = self.login_cancel.clone();
        let exec = cx.background_executor().clone();
        let task = cx.background_executor().spawn(async move {
            let qr = quark_login::QrLogin::start()?;
            let mut captured: Result<String, String> =
                Err("等了 4 分钟还没扫码，登录窗口已关闭，可以重试".to_string());
            for _ in 0..120 {
                if cancel.load(Ordering::SeqCst) {
                    captured = Err("已取消扫码登录".to_string());
                    break;
                }
                // 页面还在加载 / 正在跳转时读不到 Cookie，下一轮再试，不算失败
                if let Ok(Some(cookie)) = qr.cookie() {
                    captured = Ok(cookie);
                    break;
                }
                exec.timer(Duration::from_secs(2)).await;
            }
            qr.close();
            captured
        });

        cx.spawn(async move |this, cx| {
            let captured = task.await;
            let cookie = match captured {
                Ok(cookie) => cookie,
                Err(e) => {
                    let _ = this.update(cx, |this, cx| {
                        this.state.qr_running = false;
                        this.state.login_status = LoginStatus::Err(e.clone());
                        this.state.log_warning(format!("扫码登录未完成：{e}"));
                        cx.notify();
                    });
                    return;
                }
            };
            let _ = this.update(cx, |this, cx| {
                this.state.login_status = LoginStatus::Checking;
                this.state.log_info("已拿到登录态，正在向夸克校验…");
                cx.notify();
            });
            let verify = cx
                .background_executor()
                .spawn(async move { quark::login(&cookie) });
            let result = verify.await;
            let _ = this.update(cx, |this, cx| {
                this.state.qr_running = false;
                match result {
                    Ok(nick) => {
                        this.state.settings.quark_logged_in = true;
                        this.state.quark_account = Some(nick.clone());
                        this.state.login_status = LoginStatus::Ok(nick.clone());
                        this.state.login_open = false;
                        this.state.log_success(format!("夸克登录成功：{nick}"));
                    }
                    Err(e) => {
                        this.state.login_status = LoginStatus::Err(e.clone());
                        this.state
                            .log_error(format!("扫码拿到 Cookie 但校验失败：{e}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 取消扫码：后台轮询会在下一轮检查时退出并关掉浏览器。
    pub fn cancel_qr(&mut self, cx: &mut Context<Self>) {
        self.login_cancel.store(true, Ordering::SeqCst);
        self.state.log_info("已取消扫码登录");
        cx.notify();
    }

    /// 拿输入框里的 Cookie 去夸克验证；成功即落盘并刷新登录态。
    pub fn submit_login(&mut self, cx: &mut Context<Self>) {
        let raw = self.login_field.read(cx).content();
        if raw.trim().is_empty() {
            self.state.login_status = LoginStatus::Err("请先粘贴 Cookie".to_string());
            cx.notify();
            return;
        }
        self.state.login_status = LoginStatus::Checking;
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { quark::login(&raw) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(nick) => {
                    this.state.settings.quark_logged_in = true;
                    this.state.quark_account = Some(nick.clone());
                    this.state.login_status = LoginStatus::Ok(nick.clone());
                    this.state.login_open = false;
                    this.state.log_success(format!("夸克登录成功：{nick}"));
                    cx.notify();
                }
                Err(e) => {
                    this.state.login_status = LoginStatus::Err(e.clone());
                    this.state.log_error(format!("夸克登录失败：{e}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn logout_quark(&mut self, cx: &mut Context<Self>) {
        match config::set_quark_cookie("") {
            Ok(()) => {
                self.state.settings.quark_logged_in = false;
                self.state.quark_account = None;
                self.state.login_status = LoginStatus::Idle;
                self.state.log_warning("已退出夸克账号，本机保存的 Cookie 已清空");
            }
            Err(e) => self.state.log_error(e),
        }
        cx.notify();
    }

    // ==================== 通用动作 ====================

    /// 选游戏目录。gpui 自带原生选择器，不用额外依赖。
    pub fn pick_game_dir(&mut self, cx: &mut Context<Self>) {
        let prompt = if self.state.is_silksong() {
            "选择《丝之歌》游戏目录"
        } else {
            "选择《空洞骑士》游戏目录"
        };
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(prompt.into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                if let Some(path) = paths.first() {
                    this.update(cx, |this, cx| {
                        this.state.set_current_game_path(&path.to_string_lossy());
                        cx.notify();
                    })
                    .ok();
                }
            }
        })
        .detach();
    }

    /// 空洞骑士页：用户点击时始终重新扫描，绝不读 10 分钟缓存里的旧路径。
    pub fn auto_detect_hollow_dirs(&mut self, cx: &mut Context<Self>) {
        self.start_detection(Some(Game::Hollow), cx);
        self.show_detecting(Game::Hollow, cx);
    }

    /// 丝之歌页：用户点击时始终重新扫描，绝不读 10 分钟缓存里的旧路径。
    pub fn auto_detect_silksong_dirs(&mut self, cx: &mut Context<Self>) {
        self.start_detection(Some(Game::Silksong), cx);
        self.show_detecting(Game::Silksong, cx);
    }

    fn show_detecting(&mut self, game: Game, cx: &mut Context<Self>) {
        let game_name = game.name();
        self.state.dialog = Some(Dialog {
            id: self.state.next_dialog_id(),
            title: format!("自动检测《{game_name}》目录"),
            body: format!("正在重新扫描《{game_name}》目录，请稍候…"),
            danger: false,
            confirm_label: None,
            action: DialogAction::Dismiss,
            choices: Vec::new(),
        });
        self.state
            .log_info(format!("正在后台检测《{game_name}》目录…"));
        cx.notify();
    }

    /// 后台一次遍历两款游戏；已有任务在跑时只登记待显示的页面。
    fn start_detection(&mut self, pending: Option<Game>, cx: &mut Context<Self>) {
        if pending.is_some() {
            self.pending_detect_game = pending;
        }
        if self.detected_dirs_inflight.swap(true, Ordering::SeqCst) {
            return;
        }

        let (tx, rx) = mpsc::channel::<steam::DetectedGames>();
        std::thread::Builder::new()
            .name("km-dir-detect".into())
            .spawn(move || {
                let found = steam::detect_all_once();
                let _ = tx.send(found);
            })
            .ok();
        let task = cx.background_executor().spawn(async move { rx.recv() });

        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.detected_dirs_inflight.store(false, Ordering::SeqCst);
                let Ok(found) = result else {
                    this.state.log_error("自动检测失败，请重试或手动浏览。");
                    cx.notify();
                    return;
                };
                if let Some(game) = this.pending_detect_game.take() {
                    let installs = match game {
                        Game::Hollow => found.hollow,
                        Game::Silksong => found.silksong,
                    };
                    this.show_detected_dir_picker(game, installs, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn show_detected_dir_picker(
        &mut self,
        game: Game,
        installs: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let game_name = game.name();
        if installs.is_empty() {
            self.state.show_info(
                "自动检测游戏目录",
                format!("没有在常见位置检测到《{game_name}》根目录。请点「浏览」手动选择。"),
            );
            cx.notify();
            return;
        }

        let body = format!("检测出以下《{game_name}》目录，点击路径即可选用：");
        let mut choices = Vec::with_capacity(installs.len());
        for path in &installs {
            let path = path.to_string_lossy().into_owned();
            choices.push((
                path.clone(),
                DialogAction::UseDetectedDir { game, path },
            ));
        }

        self.state.dialog = Some(Dialog {
            id: self.state.next_dialog_id(),
            title: format!("自动检测《{game_name}》目录"),
            body,
            danger: false,
            confirm_label: None,
            action: DialogAction::Dismiss,
            choices,
        });
        self.state.log_info(format!(
            "自动检测到 {} 个《{}》游戏目录候选",
            installs.len(),
            game_name
        ));
        cx.notify();
    }

    /// 选 Mod 文件（zip / dll，可多选）并安装。
    pub fn pick_mod_files(&mut self, cx: &mut Context<Self>) {
        if self.state.game_path.is_empty() {
            self.state.show_error("未选择游戏路径", "请先在首页选择《空洞骑士》游戏目录。");
            return;
        }
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("选择 Mod 文件（.zip / .dll）".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let files: Vec<PathBuf> = paths;
            this.update(cx, |this, cx| {
                this.install_files(files);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 丝之歌：选择本地 .zip / .dll 安装到 BepInEx，并写入本地模组列表。
    pub fn pick_silk_mod_files(&mut self, cx: &mut Context<Self>) {
        if self.state.silksong_game_path.trim().is_empty() {
            self.state
                .show_error("未选择游戏路径", "请先在首页选择《丝之歌》游戏目录。");
            cx.notify();
            return;
        }
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("选择 Mod 文件（.zip / .dll）".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            this.update(cx, |this, cx| {
                let game_path = this.state.silksong_game_path.clone();
                let mut queued = Vec::new();
                let result = thunderstore::install_local_files(&game_path, &paths, &mut |msg| {
                    queued.push(msg);
                });
                for msg in queued {
                    this.state.push_msg(msg);
                }
                match result {
                    Ok(records) => {
                        let count = records.len();
                        let first_key = records.first().map(|r| r.key.clone());
                        this.state.refresh();
                        if let Some(key) = first_key {
                            this.state.silk.installed_selected = Some(key);
                        }
                        this.state.log_success(format!("共安装 {count} 个本地 Mod"));
                        this.state.close_detail();
                        this.state.page = Page::Local;
                    }
                    Err(e) => this.state.show_error("安装 Mod 失败", e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn install_files(&mut self, files: Vec<PathBuf>) {
        if files.is_empty() {
            return;
        }
        let path = self.state.game_path.clone();
        let mut queued = Vec::new();
        let result = crate::backend::mods::install_files(&path, &files, &mut |msg| queued.push(msg));
        for msg in queued {
            self.state.push_msg(msg);
        }
        match result {
            Ok(count) => {
                self.state.log_success(format!("共安装 {count} 个 Mod"));
                self.state.refresh_mods();
                self.state.close_dropdowns();
                self.state.close_detail();
                self.state.page = Page::Local;
            }
            Err(e) => self.state.show_error("安装 Mod 失败", e),
        }
    }

    /// 自动检测游戏安装位置。
    pub fn detect_game(&mut self) {
        let found = steam::detect_games();
        match found.len() {
            0 => self.state.show_error(
                "没有找到《空洞骑士》",
                "没有在 Steam / GOG 的常见位置找到游戏。请点「浏览」手动选择游戏根目录（里面要有 hollow_knight.exe）。",
            ),
            1 => {
                self.state.set_game_path(&found[0].to_string_lossy());
            }
            _ => {
                let list = found
                    .iter()
                    .map(|p| format!("· {}", p.display()))
                    .collect::<Vec<_>>()
                    .join("\n");
                self.state.set_game_path(&found[0].to_string_lossy());
                self.state.log_warning(format!("检测到 {} 个安装，已选用第一个", found.len()));
                self.state.show_info(
                    "检测到多个安装",
                    format!("已自动选用第一个。其它位置：\n{list}"),
                );
            }
        }
    }

    pub fn open_in_shell(&mut self, path: Option<PathBuf>, what: &str) {
        let Some(path) = path else {
            self.state.show_error(format!("无法打开{what}"), "路径不存在，请先选择游戏路径。");
            return;
        };
        if let Err(e) = launch::open_path(&path) {
            self.state.log_error(e);
        }
    }

    /// 打开设置页里的文件路径：文件不存在时先补一份空的默认内容，
    /// 避免“打开”直接报路径不存在；目录已存在则原样交给系统默认程序。
    pub(crate) fn open_setting_file(&mut self, path: PathBuf, default_content: &str, what: &str) {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        if !path.exists() {
            let _ = std::fs::write(&path, default_content);
        }
        self.open_in_shell(Some(path), what);
    }

    /// 打开开发者赞赏码：图片随程序内嵌，点顶部「赞赏支持」直接展示，
    /// 不读用户文件夹、不写 config，复用笔记看图 overlay。
    pub(crate) fn show_reward_image(&mut self, cx: &mut Context<Self>) {
        let url = art::reward_qrcode_data_url();
        let dimensions = Self::note_image_dimensions(&url).unwrap_or((960, 540));
        self.note_viewer_is_reward = true;
        self.note_image_viewer = Some((url, dimensions));
        cx.notify();
    }

    /// 后台拉取在线目录：启动时用 ETag 条件请求，缓存没变就不重下整份 XML。
    pub fn fetch_online(&mut self, cx: &mut Context<Self>) {
        self.fetch_online_inner(false, cx);
    }

    /// 用户显式"刷新数据"：忽略旧 ETag，强制重新拉取目录。
    pub fn refresh_online(&mut self, cx: &mut Context<Self>) {
        self.fetch_online_inner(true, cx);
    }

    fn fetch_online_inner(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.state.online.loading {
            return;
        }
        self.state.online.loading = true;
        self.state.online.error.clear();
        cx.notify();

        // 磁盘缓存缺失时也要用当前列表刷新排序时间，不能因为读不到 XML 就跳过。
        let task = cx
            .background_executor()
            .spawn(async move {
                if force {
                    net::fetch_modlinks_forced()
                } else {
                    net::fetch_modlinks_if_changed()
                }
            });

        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.state.online.loading = false;
                match result {
                    Ok(net::ModlinksFetch::Updated { xml, translations, host, mods }) => {
                        net::save_cached_modlinks(&xml, Some(&translations));
                        this.state.log_success(format!(
                            "已从 {host} 获取 {} 个 Mod",
                            mods.len()
                        ));
                        this.state.online.mods = mods;
                        this.state.online.source = host;
                        this.state.online.selected = 0;
                    }
                    Ok(net::ModlinksFetch::Unchanged { host }) => {
                        if this.state.online.mods.is_empty() {
                            this.state.online.mods = net::load_cached_modlinks().unwrap_or_default();
                        }
                        this.state.online.source = host;
                    }
                    Err(e) => {
                        this.state.online.error = e.clone();
                        this.state
                            .log_error(format!("Mod 目录拉取失败：{e}"));
                    }
                }
                // 在线目录到手后再跑一次旧目录迁移，启动时就能恢复「已安装」状态。
                this.state.refresh_mods();
                if !this.state.online.mods.is_empty() {
                    this.prefetch_online_sizes(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 后台给空洞骑士在线列表补体积：先当前筛选顺序，再补齐其余 Mod。
    /// 结果逐批写回界面并落盘，下次启动列表一开始就带大小。
    pub fn prefetch_online_sizes(&mut self, cx: &mut Context<Self>) {
        fn pending_item(
            mod_item: &net::OnlineMod,
            sizes: &HashMap<String, u64>,
            queued: &mut HashSet<String>,
        ) -> Option<(String, String)> {
            let link = mod_item.link.trim();
            if link.is_empty()
                || sizes.contains_key(&mod_item.name)
                || !queued.insert(mod_item.name.clone())
            {
                return None;
            }
            Some((mod_item.name.clone(), link.to_string()))
        }

        let mut queued = HashSet::new();
        let mut pending = Vec::new();
        for mod_item in self.state.online_filtered() {
            if let Some(item) = pending_item(mod_item, &self.state.online.sizes, &mut queued) {
                pending.push(item);
            }
        }
        for mod_item in &self.state.online.mods {
            if let Some(item) = pending_item(mod_item, &self.state.online.sizes, &mut queued) {
                pending.push(item);
            }
        }
        if pending.is_empty() {
            self.state.online.sizes_loading = false;
            cx.notify();
            return;
        }

        self.online_size_cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.online_size_cancel = cancel.clone();
        let seq = self.online_size_seq.wrapping_add(1);
        self.online_size_seq = seq;
        self.state.online.sizes_loading = true;

        const SIZE_WORKERS: usize = 4;
        let workers = SIZE_WORKERS.min(pending.len());
        let queue = Arc::new(Mutex::new(VecDeque::from(pending)));
        let (tx, rx) = mpsc::channel::<OnlineSizeEvent>();
        for _ in 0..workers {
            let queue = queue.clone();
            let tx = tx.clone();
            let cancel = cancel.clone();
            cx.background_executor().spawn(async move {
                loop {
                    let item = if cancel.load(Ordering::Relaxed) {
                        None
                    } else {
                        queue.lock().unwrap().pop_front()
                    };
                    let Some((name, link)) = item else {
                        let _ = tx.send(OnlineSizeEvent::WorkerDone);
                        break;
                    };
                    if let Some(size) = net::fetch_remote_size(&link) {
                        if cancel.load(Ordering::Relaxed) {
                            let _ = tx.send(OnlineSizeEvent::WorkerDone);
                            break;
                        }
                        let _ = tx.send(OnlineSizeEvent::Found(name, size));
                    }
                }
            })
            .detach();
        }
        drop(tx);

        cx.spawn(async move |this, cx| {
            let mut finished = 0usize;
            let mut found = Vec::new();
            while finished < workers {
                let events: Vec<OnlineSizeEvent> = rx.try_iter().collect();
                for event in events {
                    match event {
                        OnlineSizeEvent::Found(name, size) => found.push((name, size)),
                        OnlineSizeEvent::WorkerDone => finished += 1,
                    }
                }
                if !found.is_empty() {
                    let _ = this.update(cx, |this, cx| {
                        if this.online_size_seq == seq {
                            for (name, size) in found.drain(..) {
                                this.state.online.sizes.insert(name, size);
                            }
                            cx.notify();
                        } else {
                            found.clear();
                        }
                    });
                }
                if finished < workers {
                    cx.background_executor()
                        .timer(Duration::from_millis(200))
                        .await;
                }
            }
            let _ = this.update(cx, |this, cx| {
                if this.online_size_seq == seq {
                    this.state.online.sizes_loading = false;
                    net::save_cached_mod_sizes(&this.state.online.sizes);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    // ==================== 丝之歌 BepInEx / Thunderstore ====================

    /// 显式“刷新数据”：显示拉取状态。
    /// 本地筛选不参与这次请求，刷新后仍保留完整的 471+ 条数据供即时筛选。
    pub fn fetch_silk(&mut self, cx: &mut Context<Self>) {
        self.fetch_silk_inner(false, cx);
    }

    /// 启动/缓存变化后的后台刷新：不显示“拉取中”，不打断当前浏览。
    pub fn fetch_silk_silently(&mut self, cx: &mut Context<Self>) {
        self.fetch_silk_inner(true, cx);
    }

    fn fetch_silk_inner(&mut self, silent: bool, cx: &mut Context<Self>) {
        let seq = self.silk_list_seq.wrapping_add(1);
        self.silk_list_seq = seq;
        let previous_selection = self.state.silk.selected.clone();
        // 显式刷新显示加载态；后台静默刷新平时不打扰用户，但缓存为空时（如缓存升版作废后
        // 的首次启动）也要显示“拉取中”，避免先闪一下“列表是空的”再被新数据替换。
        let show_loading = !silent || self.state.silk.mods.is_empty();
        if show_loading {
            self.state.silk.loading = true;
            cx.notify();
        }
        if !silent {
            self.state.silk.error.clear();
        }

        let filter = thunderstore::ThunderListFilter::default();
        let task = cx
            .background_executor()
            .spawn(async move { thunderstore::fetch_all_filtered(&filter) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                // 条件变化后，旧请求的结果不能再覆盖新列表。
                if this.silk_list_seq != seq {
                    return;
                }
                // 无论显式还是静默，只要进入过加载态就要复位，避免按钮/占位卡在“拉取中”。
                if show_loading {
                    this.state.silk.loading = false;
                }
                match result {
                    Ok(data) => {
                        if !silent {
                            this.state.silk.error.clear();
                        }
                        this.state.silk.total = data.total;
                        let selected = previous_selection
                            .as_deref()
                            .and_then(|key| {
                                data.mods.iter().find(|m| m.key() == key).map(|m| m.key())
                            })
                            .or_else(|| data.mods.first().map(|m| m.key()));
                        // 只有选中项没变且详情还在时才保留；否则必须自动补拉，
                        // 不能让第一行显示成已选中却一直空着。
                        let keep_detail = selected == previous_selection
                            && this.state.silk.detail.is_some();
                        this.state.silk.mods = data.mods;
                        this.state.silk.hydrate_list_translations();
                        this.state.silk.selected = selected;
                        if !keep_detail {
                            this.state.silk.detail = None;
                            this.state.silk.detail_loading = false;
                        }
                        this.ensure_silk_detail(cx);
                        this.load_silk_images(32, cx);
                    }
                    Err(e) => {
                        // 后台刷新失败时静默保留缓存；显式刷新才报错。
                        if !silent {
                            this.state.silk.error = e.clone();
                            this.state.log_error(format!("Thunderstore 列表拉取失败：{e}"));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn set_silk_ordering(&mut self, ordering: SilkOrdering, cx: &mut Context<Self>) {
        self.state.silk.ordering = ordering;
        self.state.close_dropdowns();
        cx.notify();
    }

    /// 空洞骑士标签筛选左侧复选框：包含 / 取消包含，不影响其他包含项。
    pub fn toggle_online_tag_include(&mut self, tag: String, cx: &mut Context<Self>) {
        if let Some(pos) = self.state.online_included_tags.iter().position(|v| v == &tag) {
            self.state.online_included_tags.remove(pos);
        } else {
            self.state.online_excluded_tags.retain(|v| v != &tag);
            self.state.online_included_tags.push(tag);
        }
        self.state.online.selected = 0;
        cx.notify();
    }

    /// 右侧禁止符号：排除 / 取消排除，排除优先于包含。
    pub fn toggle_online_tag_exclude(&mut self, tag: String, cx: &mut Context<Self>) {
        if let Some(pos) = self.state.online_excluded_tags.iter().position(|v| v == &tag) {
            self.state.online_excluded_tags.remove(pos);
        } else {
            self.state.online_included_tags.retain(|v| v != &tag);
            self.state.online_excluded_tags.push(tag);
        }
        self.state.online.selected = 0;
        cx.notify();
    }

    pub fn clear_online_filters(&mut self, cx: &mut Context<Self>) {
        self.state.online_included_tags.clear();
        self.state.online_excluded_tags.clear();
        self.state.online.selected = 0;
        cx.notify();
    }

    pub fn set_silk_section(&mut self, section: String, cx: &mut Context<Self>) {
        self.state.silk.section = section;
        cx.notify();
    }

    /// 左侧方框：包含 / 取消包含。和 Thunderstore 一样，不影响排除状态以外的包含集合。
    pub fn toggle_silk_category_include(&mut self, id: u32, cx: &mut Context<Self>) {
        if let Some(pos) = self.state.silk.included_categories.iter().position(|v| *v == id) {
            self.state.silk.included_categories.remove(pos);
        } else {
            self.state.silk.excluded_categories.retain(|v| *v != id);
            self.state.silk.included_categories.push(id);
        }
        cx.notify();
    }

    /// 右侧禁止符号：排除 / 取消排除。
    pub fn toggle_silk_category_exclude(&mut self, id: u32, cx: &mut Context<Self>) {
        if let Some(pos) = self.state.silk.excluded_categories.iter().position(|v| *v == id) {
            self.state.silk.excluded_categories.remove(pos);
        } else {
            self.state.silk.included_categories.retain(|v| *v != id);
            self.state.silk.excluded_categories.push(id);
        }
        cx.notify();
    }

    pub fn toggle_silk_deprecated(&mut self, cx: &mut Context<Self>) {
        self.state.silk.deprecated = !self.state.silk.deprecated;
        cx.notify();
    }

    pub fn toggle_silk_nsfw(&mut self, cx: &mut Context<Self>) {
        self.state.silk.nsfw = !self.state.silk.nsfw;
        cx.notify();
    }

    pub fn clear_silk_filters(&mut self, cx: &mut Context<Self>) {
        self.state.silk.ordering = SilkOrdering::LastUpdated;
        self.state.silk.included_categories.clear();
        self.state.silk.excluded_categories.clear();
        self.state.silk.section.clear();
        self.state.silk.deprecated = false;
        self.state.silk.nsfw = false;
        cx.notify();
    }

    /// 选中一个包：拉详情、依赖与 README。自动预取也复用这条链路。
    pub fn select_silk(&mut self, key: String, cx: &mut Context<Self>) {
        let selected_key = key.clone();
        if self.state.silk.selected.as_deref() == Some(key.as_str())
            && (self.state.silk.detail.is_some() || self.state.silk.detail_loading)
        {
            return;
        }
        let found = self
            .state
            .silk
            .mods
            .iter()
            .find(|m| m.key() == key.as_str())
            .map(|m| (m.namespace.clone(), m.name.clone(), m.version.clone()));
        let (namespace, name, version_hint) = found.unwrap_or_else(|| {
            let (ns, n) = key.split_once('-').unwrap_or(("", ""));
            (ns.to_string(), n.to_string(), String::new())
        });
        if namespace.is_empty() || name.is_empty() {
            return;
        }
        // 先用本地详情缓存或列表项把卡片填起来，网络刷新在后台进行。
        let cached = thunderstore::cached_detail(&namespace, &name).or_else(|| {
            self.state
                .silk
                .mods
                .iter()
                .find(|m| m.key() == key.as_str())
                .cloned()
        });
        let version_hint = if version_hint.is_empty() {
            cached.as_ref().map(|m| m.version.clone()).unwrap_or_default()
        } else {
            version_hint
        };
        let seq = self.silk_detail_seq.wrapping_add(1);
        self.silk_detail_seq = seq;
        self.state.silk.selected = Some(selected_key.clone());
        self.state.silk.detail = cached;
        self.silk_detail_scroll = ScrollHandle::default();
        self.state.silk.detail_loading = true;
        self.state.silk.error.clear();
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            thunderstore::fetch_detail_with_hint(&namespace, &name, &version_hint)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let pending = this.update(cx, |this, cx| {
                // 自动预取和手动点击可能交错，旧响应不能覆盖新选中的包。
                if this.silk_detail_seq != seq
                    || this.state.silk.selected.as_deref() != Some(selected_key.as_str())
                {
                    return None;
                }
                this.state.silk.detail_loading = false;
                match result {
                    Ok(detail) => {
                        this.state.silk.detail = Some(detail);
                        this.load_silk_images(32, cx);
                        this.maybe_auto_translate_silk_detail(&selected_key, cx);
                    }
                    Err(e) => {
                        this.state.silk.error = e.clone();
                        this.state.log_error(format!("Thunderstore 详情拉取失败：{e}"));
                        this.silk_pending_update.retain(|key| key != &selected_key);
                    }
                }
                cx.notify();
                let should_install =
                    this.silk_pending_update.iter().any(|key| key == &selected_key);
                this.silk_pending_update.retain(|key| key != &selected_key);
                should_install.then(|| selected_key.clone())
            });
            if let Ok(Some(key)) = pending {
                let _ = this.update(cx, |this, cx| this.install_silk(key, cx));
            }
        })
        .detach();
    }

    /// Ctrl+A：全选当前游戏本地列表里“当前筛选/搜索条件下可见”的项。
    /// 输入框的焦点判断已经在全局按键监听里按 `TextField` / `LogView` 上下文做完。
    pub fn select_all_visible_local(&mut self, cx: &mut Context<Self>) {
        if self.state.page != Page::Local {
            return;
        }
        match self.state.game {
            Some(Game::Silksong) => {
                if self.state.silk.select_all_local() {
                    self.ensure_silk_local_readme(cx);
                    cx.notify();
                }
            }
            Some(Game::Hollow) => {
                if self.state.select_all_local() {
                    cx.notify();
                }
            }
            None => {}
        }
    }

    /// 把焦点从搜索框移到本地列表，让随后的 Ctrl+A 落到列表全选。
    pub fn focus_local_list(&self, window: &mut Window) {
        window.focus(&self.local_list_focus);
    }

    fn reset_local_translation_for(&mut self, cache_key: &str) {
        self.local_detail_translations.remove(cache_key);
        if self.local_detail_showing_translated.as_deref() == Some(cache_key) {
            self.local_detail_showing_translated = None;
        }
        if self.local_detail_translating.as_deref() == Some(cache_key) {
            self.local_detail_translating = None;
        }
        self.local_detail_translate_failed.remove(cache_key);
        self.local_detail_translate_seq = self.local_detail_translate_seq.wrapping_add(1);
    }

    /// 老安装记录只有摘要时，先找安装目录里的 README，再按 namespace-name 拉完整 README，
    /// 和在线详情保持同一份说明。
    pub fn ensure_silk_local_readme(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.state.silk.installed_selected.clone() else {
            return;
        };
        self.ensure_silk_local_readme_for(&key, cx);
    }

    /// 按包键补全丝之歌本地详情 README：安装目录文件优先，其次 Thunderstore 在线详情。
    pub fn ensure_silk_local_readme_for(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.silk_local_readme_loading.as_deref() == Some(key) {
            return;
        }
        let Some(record) = self
            .state
            .silk
            .installed
            .iter()
            .find(|record| record.key == key)
            .cloned()
        else {
            return;
        };
        // 安装目录里随包附带的 README 优先：它是完整原文，旧安装记录的 record.readme
        // 可能只保存过摘要，停用后的文件也会带 .old 后缀，都在这里统一读出来覆盖。
        if !self.silk_local_readme_checked.contains(key) {
            self.silk_local_readme_checked.insert(key.to_string());
            if let Some(text) =
                thunderstore::read_installed_readme(&self.state.silksong_game_path, &record)
            {
                if !text.trim().is_empty() {
                    self.silk_local_readmes.insert(key.to_string(), text);
                    self.reset_local_translation_for(&format!("ss:{key}"));
                    self.maybe_auto_translate_silk_local(key, cx);
                    cx.notify();
                    return;
                }
            }
        }
        if let Some(text) = self.silk_local_readmes.get(key) {
            if !text.trim().is_empty() {
                self.maybe_auto_translate_silk_local(key, cx);
                return;
            }
        }
        // 本地手动安装的包没有 Thunderstore 页面，不需要也不可能联网补全。
        if key.to_ascii_lowercase().starts_with("local-") {
            return;
        }
        let (namespace, name) = match key.split_once('-') {
            Some((ns, n)) if !ns.is_empty() && !n.is_empty() => (ns.to_string(), n.to_string()),
            _ => return,
        };
        let record_readme_len = record.readme.trim().chars().count();
        if let Some(cached) = thunderstore::cached_detail(&namespace, &name) {
            let cached_len = cached.readme.trim().chars().count();
            if cached_len > 0 && cached_len > record_readme_len {
                self.silk_local_readmes
                    .insert(key.to_string(), cached.readme);
                self.reset_local_translation_for(&format!("ss:{key}"));
                self.maybe_auto_translate_silk_local(key, cx);
                cx.notify();
                return;
            }
        }
        // 每个包只联网补全一次，避免 README 为空或请求失败时在详情渲染里反复请求。
        if !self.silk_local_readme_fetch_attempted.insert(key.to_string()) {
            return;
        }
        let seq = self.silk_local_readme_seq.wrapping_add(1);
        self.silk_local_readme_seq = seq;
        self.silk_local_readme_loading = Some(key.to_string());
        let version_hint = record.version.clone();
        let key_owned = key.to_string();
        let task = cx.background_executor().spawn(async move {
            thunderstore::fetch_detail_with_hint(&namespace, &name, &version_hint)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.silk_local_readme_loading = None;
                if this.silk_local_readme_seq != seq {
                    return;
                }
                if let Ok(detail) = result {
                    let fetched_len = detail.readme.trim().chars().count();
                    let current_len = this
                        .silk_local_readmes
                        .get(&key_owned)
                        .map(|text| text.trim().chars().count())
                        .unwrap_or_else(|| {
                            this.state
                                .silk
                                .installed
                                .iter()
                                .find(|record| record.key == key_owned)
                                .map(|record| record.readme.trim().chars().count())
                                .unwrap_or(0)
                        });
                    // 只有拉到比现有内容更完整的 README 才替换，避免把全文缩回摘要。
                    if fetched_len > current_len {
                        this.silk_local_readmes
                            .insert(key_owned.clone(), detail.readme);
                        this.reset_local_translation_for(&format!("ss:{key_owned}"));
                    }
                    this.maybe_auto_translate_silk_local(&key_owned, cx);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// 列表就绪后自动补详情：不需要先手动点击第一项。
    pub fn ensure_silk_detail(&mut self, cx: &mut Context<Self>) {
        if !self.state.silk.should_auto_load_detail() {
            return;
        }
        if let Some(key) = self.state.silk.auto_detail_key() {
            self.select_silk(key, cx);
        }
    }

    /// 图标缓存：渲染时只读缓存，下载在后台做。
    /// 启动/列表刷新时只预取前一批封面；滚动到下面的行再按需加载。
    pub fn load_silk_images(&mut self, limit: usize, cx: &mut Context<Self>) {
        let mut urls = self.state.silk.icon_urls(limit);
        if let Some(detail) = &self.state.silk.detail {
            if !detail.icon_url.is_empty() {
                urls.insert(0, detail.icon_url.clone());
            }
        }
        self.load_silk_icon_urls(urls, cx);
    }

    /// 列表行/详情进入界面时按需取一张封面；已缓存或正在加载就跳过。
    pub fn request_silk_image(&mut self, url: &str, cx: &mut Context<Self>) {
        if url.trim().is_empty() {
            return;
        }
        self.load_silk_icon_urls(vec![url.to_string()], cx);
    }

    fn load_silk_icon_urls(&mut self, mut urls: Vec<String>, cx: &mut Context<Self>) {
        {
            let cache = self.silk_images.lock().unwrap_or_else(|e| e.into_inner());
            let mut inflight = self.silk_images_inflight.lock().unwrap_or_else(|e| e.into_inner());
            urls.retain(|url| !cache.contains_key(url) && inflight.insert(url.clone()));
        }
        if urls.is_empty() {
            return;
        }

        // 最多 8 个线程并行取图标：先读磁盘缓存，未命中才联网，并立刻写回缓存。
        // 单张按需加载只起 1 个线程，避免渲染时触发线程风暴。
        // 用 VecDeque::pop_front 保证界面上方（当前排序靠前）的封面先加载。
        let workers = 8.min(urls.len());
        let queue = Arc::new(Mutex::new(std::collections::VecDeque::from(urls)));
        let (tx, rx) = mpsc::channel();
        let mut handles = Vec::with_capacity(workers);
        for _ in 0..workers {
            let queue = queue.clone();
            let tx = tx.clone();
            handles.push(std::thread::spawn(move || loop {
                let url = {
                    let mut pending = queue.lock().unwrap_or_else(|e| e.into_inner());
                    pending.pop_front()
                };
                let Some(url) = url else { break };
                let bytes = thunderstore::cached_icon_bytes(&url)
                    .filter(|bytes| image_format_of(bytes).is_some())
                    .or_else(|| {
                        // 单张图标 20 秒还没拿到就放弃，不能让一张坏图拖住整批封面。
                        let bytes = net::fetch_bytes_timeout(&url, Duration::from_secs(20)).ok()?;
                        thunderstore::cache_icon_bytes(&url, &bytes);
                        Some(bytes)
                    });
                let result = bytes.and_then(|bytes| {
                    image_format_of(&bytes)
                        .map(|format| Arc::new(gpui::Image::from_bytes(format, bytes)))
                });
                let _ = tx.send((url, result));
            }));
        }
        drop(tx);

        // 后台线程解码，UI 只按批写缓存并通知一次，避免每张图都触发全页重绘。
        let rx = Arc::new(Mutex::new(rx));
        cx.spawn(async move |this, cx| {
            loop {
                let rx_for_wait = rx.clone();
                let pending = cx.background_executor().spawn(async move {
                    let guard = rx_for_wait.lock().unwrap_or_else(|e| e.into_inner());
                    guard.recv().ok()
                });
                let Some(first) = pending.await else { break };
                let mut batch = vec![first];
                batch.extend(rx.lock().unwrap_or_else(|e| e.into_inner()).try_iter());
                let _ = this.update(cx, |this, cx| {
                    let mut changed = false;
                    for (url, image) in batch {
                        this.silk_images_inflight
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .remove(&url);
                        if let Some(image) = image {
                            this.silk_images
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .insert(url, image);
                            changed = true;
                        }
                    }
                    if changed {
                        cx.notify();
                    }
                });
            }
            for handle in handles {
                let _ = handle.join();
            }
        })
        .detach();
    }

    /// 更新丝之歌 Mod：列表项没有下载链接，先确保在线详情就绪，再复用安装流程。
    pub fn update_silk(&mut self, key: String, cx: &mut Context<Self>) {
        if self.state.silksong_game_path.trim().is_empty() {
            self.state
                .show_error("未选择游戏路径", "请先在首页选择《丝之歌》游戏目录。");
            cx.notify();
            return;
        }

        let ready = self
            .state
            .silk
            .detail
            .as_ref()
            .filter(|m| m.key() == key)
            .map(|m| !m.download_url.trim().is_empty())
            .unwrap_or(false);
        if ready {
            self.silk_pending_update.retain(|pending| pending != &key);
            self.install_silk(key, cx);
            return;
        }

        // 详情存在但下载链接还没补全时，强制重新拉取，避免 select_silk 的早退挡住更新。
        if self
            .state
            .silk
            .detail
            .as_ref()
            .map(|m| m.key() == key)
            .unwrap_or(false)
        {
            self.state.silk.detail = None;
        }
        if !self.silk_pending_update.iter().any(|pending| pending == &key) {
            self.silk_pending_update.push(key.clone());
        }
        self.select_silk(key, cx);
    }

    /// 下载并解压安装 Thunderstore 包到 BepInEx 目录。
    /// 每个包用自己的 key 建任务，多个包可以同时下载。
    pub fn install_silk(&mut self, key: String, cx: &mut Context<Self>) {
        if self.state.silk.tasks.contains_key(&key) {
            self.state.log_warning("这个 Mod 已经在下载队列里了");
            cx.notify();
            return;
        }
        if self.state.silksong_game_path.trim().is_empty() {
            self.state
                .show_error("未选择游戏路径", "请先在首页选择《丝之歌》游戏目录。");
            cx.notify();
            return;
        }
        let item = self
            .state
            .silk
            .detail
            .clone()
            .filter(|m| m.key() == key)
            .or_else(|| self.state.silk.mods.iter().find(|m| m.key() == key).cloned());
        let Some(item) = item else { return };
        // 列表项可能还没有 download_url；安装后端会按包索引/详情缓存补齐，这里不拦截。
        let game_path = self.state.silksong_game_path.clone();
        let label = format!("{} · {}", item.namespace, item.name);
        let control = DownloadControl::default();
        let task = DownloadTask {
            label: label.clone(),
            stage: "准备下载…".to_string(),
            current: item.name.clone(),
            plan: Vec::new(),
            plan_index: 0,
            done: 0,
            total: item.size,
            paused: false,
            control: control.clone(),
        };
        self.state.silk.tasks.insert(key.clone(), task);
        if !self.state.silk.task_order.contains(&key) {
            self.state.silk.task_order.push(key.clone());
        }
        self.state.silk.installing = Some(label);
        self.state.silk.stage = "准备下载…".to_string();
        self.state.silk.progress = None;
        cx.notify();

        let (tx, rx) = mpsc::channel::<SilkEvent>();
        let report_tx = tx.clone();
        let progress_tx = tx.clone();
        let plan_tx = tx.clone();
        let task_key = key.clone();
        let worker = cx.background_executor().spawn(async move {
            let msg_key = task_key.clone();
            let mut report = move |msg: Msg| {
                let _ = report_tx.send(SilkEvent::Msg(msg_key.clone(), msg));
            };
            let progress_key = task_key.clone();
            let plan_key = task_key.clone();
            let result = thunderstore::install_from_thunderstore(
                &item,
                &game_path,
                &mut report,
                &mut |done, total| {
                    let _ = progress_tx.send(SilkEvent::Progress(progress_key.clone(), done, total));
                },
                &control,
                &mut |names| {
                    let _ = plan_tx.send(SilkEvent::Plan(plan_key.clone(), names));
                },
            );
            let _ = tx.send(SilkEvent::Done(task_key, result));
        });
        worker.detach();

        let watch_key = key.clone();
        let mut closed = false;
        cx.spawn(async move |this, cx| loop {
            // 手动排空：try_iter() 会吞掉 Disconnected，后台 panic 时循环永远不退出。
            let mut events = Vec::new();
            loop {
                match rx.try_recv() {
                    Ok(event) => events.push(event),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        closed = true;
                        break;
                    }
                }
            }
            let finished = events.iter().any(|e| matches!(e, SilkEvent::Done(_, _)));
            if closed && !finished {
                // 后台安装线程异常退出时不会发 Done，补一条失败事件清掉任务，避免按钮永久卡住。
                events.push(SilkEvent::Done(
                    watch_key.clone(),
                    Err("安装线程异常退出，请重试".to_string()),
                ));
            }
            if events.is_empty() {
                // 没有事件就不 notify：原来每 150ms 无条件重绘，多任务并发时叠加剧烈。
                if closed {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(150)).await;
                continue;
            }
            let applied = this.update(cx, |this, cx| {
                for event in events {
                    match event {
                        SilkEvent::Msg(task_key, msg) => {
                            if let Some(task) = this.state.silk.tasks.get_mut(&task_key) {
                                if msg.level == crate::backend::MsgLevel::Info {
                                    task.stage = msg.text.clone();
                                    if let Some(name) =
                                        crate::state::download_package_start(&msg.text)
                                    {
                                        // 某个包开始下载：包名与计划序号一起推进。
                                        task.note_package_start(&name);
                                    } else if let Some(name) =
                                        crate::state::download_item_name(&msg.text)
                                    {
                                        task.current = name;
                                    }
                                }
                            }
                            this.state.push_msg(msg);
                        }
                        SilkEvent::Plan(task_key, names) => {
                            if let Some(task) = this.state.silk.tasks.get_mut(&task_key) {
                                task.plan = names;
                            }
                        }
                        SilkEvent::Progress(task_key, done, total) => {
                            if let Some(task) = this.state.silk.tasks.get_mut(&task_key) {
                                task.done = done;
                                if total > 0 {
                                    task.total = total;
                                }
                                task.stage = "下载中".to_string();
                            }
                            if this.state.silk.installing.as_deref()
                                == this.state.silk.tasks.get(&task_key).map(|t| t.label.as_str())
                            {
                                this.state.silk.progress = Some((done, total));
                                this.state.silk.stage = "下载中".to_string();
                            }
                        }
                        SilkEvent::Done(task_key, result) => {
                            let label = this.state.silk.tasks.remove(&task_key).map(|t| t.label);
                            this.state.silk.task_order.retain(|k| k != &task_key);
                            if this.state.silk.tasks.is_empty() {
                                this.state.silk.installing = None;
                                this.state.silk.progress = None;
                                this.state.silk.stage.clear();
                            } else if this.state.silk.installing == label {
                                this.state.silk.installing = None;
                                this.state.silk.progress = None;
                            }
                            match result {
                                Ok(record) => {
                                    this.state.set_silk_installed(
                                        thunderstore::load_installed(&this.state.silksong_game_path),
                                    );
                                    this.state.log_success(format!(
                                        "已安装 Thunderstore 包：{} v{}",
                                        record.name, record.version
                                    ));
                                }
                                Err(e) if net::is_cancelled(&e) => {
                                    this.state.log_info(format!("已取消下载：{task_key}"));
                                }
                                Err(e) => this.state.show_error("安装失败", e),
                            }
                        }
                    }
                }
                cx.notify();
            });
            if applied.is_err() || finished || closed {
                break;
            }
            cx.background_executor().timer(Duration::from_millis(150)).await;
        })
        .detach();
    }

    /// 切换单个 Thunderstore 任务的暂停/继续。
    pub fn toggle_silk_pause(&mut self, key: String, cx: &mut Context<Self>) {
        if let Some(task) = self.state.silk.tasks.get_mut(&key) {
            let paused = !task.paused;
            task.paused = paused;
            task.control.set_paused(paused);
            if paused {
                task.stage = "已暂停".to_string();
            }
        }
        cx.notify();
    }

    /// 取消单个 Thunderstore 任务；后台读到取消标记后会清理 `.part` 并退出。
    pub fn cancel_silk(&mut self, key: String, cx: &mut Context<Self>) {
        if let Some(task) = self.state.silk.tasks.get_mut(&key) {
            task.control.cancel();
            task.paused = false;
            task.stage = "正在取消…".to_string();
        }
        cx.notify();
    }

    pub fn uninstall_silk(&mut self, key: String, cx: &mut Context<Self>) {
        match thunderstore::uninstall(&self.state.silksong_game_path, &key) {
            Ok(()) => {
                self.state
                    .set_silk_installed(thunderstore::load_installed(&self.state.silksong_game_path));
                self.state.log_success("已卸载 Thunderstore 包");
            }
            Err(e) => self.state.show_error("卸载失败", e),
        }
        cx.notify();
    }

    /// 打开 BepInEx 里的模组目录；目录还不存在就先建好，空列表时也能用。
    pub(crate) fn open_silk_folder(&mut self, folder: String, cx: &mut Context<Self>) {
        if folder.trim().is_empty() {
            self.state.show_error("未选择游戏路径", "请先在首页选择《丝之歌》游戏目录。");
            cx.notify();
            return;
        }
        let path = PathBuf::from(&folder);
        if !path.exists() {
            if let Err(e) = std::fs::create_dir_all(&path) {
                self.state.show_error("创建插件目录失败", e.to_string());
                cx.notify();
                return;
            }
        }
        if let Err(e) = launch::open_path(&path) {
            self.state.show_error("打开文件夹失败", e);
        }
        cx.notify();
    }

    /// 安装在线列表里第 `index` 个 Mod（行内「安装 / 更新」按钮与详情卡共用）。
    /// 每个 Mod 独立建任务，可以同时装多个；依赖仍按安装计划串行装完。
    pub fn install_online(&mut self, index: usize, cx: &mut Context<Self>) {
        self.state.online.selected = index;
        let Some(target) = self.state.selected_online().cloned() else {
            return;
        };
        self.start_online_install(target, cx);
    }

    /// 应用一个空洞骑士 Mod 方案：让游戏实际读取的 `Mods` 指向该方案的独立目录。
    /// 各方案目录互不可见，切换只改联接指向，不搬运、不复制 Mod 文件；
    /// 失败（多是游戏运行中占用目录）只报错，不动磁盘。
    pub fn apply_hollow_profile(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.state.is_silksong() {
            self.apply_silk_profile(name, cx);
            return;
        }
        let _watch = WatchPauseGuard::new();
        let Some(profile) = self
            .state
            .hollow_profiles
            .iter()
            .find(|p| p.name == name)
            .cloned()
        else {
            return;
        };
        if self.state.game_path.trim().is_empty() {
            self.state.show_error("未选择游戏路径", "请先在首页选择《空洞骑士》游戏目录。");
            cx.notify();
            return;
        }
        match crate::backend::profile_store::switch_to(&self.state.game_path, &profile.name) {
            Ok(()) => {
                self.state.hollow_current_profile = profile.name.clone();
                self.state.hollow_applied_profile = profile.name.clone();
                if let Err(e) = self.state.save_profiles() {
                    self.state.log_error(format!("记录已应用模组预设方案失败：{e}"));
                }
                self.state.refresh_mods();
                self.state.close_detail();
                self.state.local_selected.clear();
                self.state.local_anchor = None;
                self.state.selected_local = None;
                self.state
                    .log_success(format!("已切换到模组预设方案「{}」", profile.name));
            }
            Err(e) => {
                self.state.log_error(format!("切换模组预设方案失败：{e}"));
            }
        }
        cx.notify();
    }

    /// 应用一个丝之歌 Mod 方案：让游戏根目录的 BepInEx 联接指向该方案的完整 BepInEx。
    pub fn apply_silk_profile(&mut self, name: &str, cx: &mut Context<Self>) {
        let _watch = WatchPauseGuard::new();
        let Some(profile) = self
            .state
            .silk_profiles
            .iter()
            .find(|p| p.name == name)
            .cloned()
        else {
            return;
        };
        if self.state.silksong_game_path.trim().is_empty() {
            self.state.show_error("未选择游戏路径", "请先在首页选择《空洞骑士：丝之歌》游戏目录。");
            cx.notify();
            return;
        }
        match crate::backend::profile_store::switch_silk_to(
            &self.state.silksong_game_path,
            &profile.name,
        ) {
            Ok(()) => {
                self.state.silk_current_profile = profile.name.clone();
                self.state.silk_applied_profile = profile.name.clone();
                if let Err(e) = self.state.save_profiles() {
                    self.state.log_error(format!("记录已应用模组预设方案失败：{e}"));
                }
                self.state.refresh_silk_installed();
                self.state.close_detail();
                self.state.silk.local_selected.clear();
                self.state.silk.local_anchor = None;
                self.state.silk.installed_selected = None;
                self.state
                    .log_success(format!("已切换到模组预设方案「{}」", profile.name));
            }
            Err(e) => {
                self.state.log_error(format!("切换模组预设方案失败：{e}"));
            }
        }
        cx.notify();
    }

    /// 点方案卡切换选中：单选，点另一张就换过去，再点同一张取消。
    /// 只改界面选中集合，不碰磁盘；编辑 / 删除 / 应用都在底部固定操作栏里触发。
    pub fn toggle_profile_selection(&mut self, name: &str, cx: &mut Context<Self>) {
        let exists = if self.state.is_silksong() {
            self.state.silk_profiles.iter().any(|p| p.name == name)
        } else {
            self.state.hollow_profiles.iter().any(|p| p.name == name)
        };
        if !exists {
            return;
        }
        let was_only = self.profile_selected.len() == 1 && self.profile_selected.contains(name);
        self.profile_selected.clear();
        if !was_only {
            self.profile_selected.insert(name.to_string());
        }
        cx.notify();
    }

    /// 一键复制方案：把方案自己的独立目录（连同里面的 Mod 文件）整份复制成新方案，
    /// 名字自动加「(副本)」后缀；不自动应用，只选中新卡片方便继续微调。
    pub fn duplicate_profile(&mut self, name: &str, cx: &mut Context<Self>) {
        let is_silk = self.state.is_silksong();
        let source = if is_silk {
            self.state
                .silk_profiles
                .iter()
                .find(|p| p.name == name)
                .cloned()
        } else {
            self.state
                .hollow_profiles
                .iter()
                .find(|p| p.name == name)
                .cloned()
        };
        let Some(profile) = source else {
            self.show_toast("没有找到要复制的方案", cx);
            return;
        };
        let game_path = if is_silk {
            self.state.silksong_game_path.trim().to_string()
        } else {
            self.state.game_path.trim().to_string()
        };
        if game_path.is_empty() {
            let game = if is_silk { "丝之歌" } else { "空洞骑士" };
            self.state.show_error(
                "未选择游戏路径",
                format!("请先选择《{game}》游戏目录，再复制方案。"),
            );
            cx.notify();
            return;
        }
        let _watch = WatchPauseGuard::new();
        let existing = if is_silk {
            &self.state.silk_profiles
        } else {
            &self.state.hollow_profiles
        };
        let copy_name = profiles::unique_copy_name(existing, &profile.name);
        let snapshot = if is_silk {
            (
                self.state.silk_profiles.clone(),
                self.state.silk_current_profile.clone(),
                self.state.silk_applied_profile.clone(),
            )
        } else {
            (
                self.state.hollow_profiles.clone(),
                self.state.hollow_current_profile.clone(),
                self.state.hollow_applied_profile.clone(),
            )
        };
        let dir_result = if is_silk {
            profile_store::duplicate_silk_profile_dir(&game_path, &profile.name, &copy_name)
        } else {
            profile_store::duplicate_profile_dir(&game_path, &profile.name, &copy_name)
        };
        if let Err(e) = dir_result {
            self.state.show_error("复制方案失败", e);
            cx.notify();
            return;
        }
        let new_profile = profiles::Profile {
            name: copy_name.clone(),
            description: profile.description.clone(),
            mods: profile.mods.clone(),
        };
        if is_silk {
            self.state.silk_profiles.push(new_profile);
        } else {
            self.state.hollow_profiles.push(new_profile);
        }
        if let Err(e) = self.state.save_profiles() {
            self.restore_import_snapshot(is_silk, snapshot);
            self.remove_imported_profile_dir(is_silk, &game_path, &copy_name);
            self.state.show_error("保存模组预设方案失败", e);
            cx.notify();
            return;
        }
        self.profile_selected.clear();
        self.profile_selected.insert(copy_name.clone());
        self.profile_hovered = None;
        self.profile_hover_pos = None;
        self.state.log_success(format!(
            "已复制模组预设方案「{}」为「{}」",
            profile.name, copy_name
        ));
        self.show_toast(format!("已复制方案「{copy_name}」"), cx);
        cx.notify();
    }

    /// 打开「新增方案」编辑器：新建出来的方案不带任何 Mod。
    pub fn begin_profile_new(&mut self, cx: &mut Context<Self>) {
        self.profile_editor = Some(ProfileEditor {
            original: String::new(),
            silk: self.state.is_silksong(),
        });
        self.profile_edit_error = None;
        self.state.profile_modal_open = true;
        let _ = self.profile_name_field.update(cx, |field, cx| field.clear(cx));
        let _ = self.profile_desc_field.update(cx, |field, cx| field.clear(cx));
        cx.notify();
    }

    /// 打开「编辑方案」编辑器：点哪个方案的铅笔图标就编辑哪个，预填名字和描述。
    pub fn begin_profile_edit(&mut self, name: &str, cx: &mut Context<Self>) {
        let is_silk = self.state.is_silksong();
        let found = if is_silk {
            self.state
                .silk_profiles
                .iter()
                .find(|p| p.name == name)
                .cloned()
        } else {
            self.state
                .hollow_profiles
                .iter()
                .find(|p| p.name == name)
                .cloned()
        };
        let Some(profile) = found else {
            return;
        };
        self.profile_editor = Some(ProfileEditor {
            original: profile.name.clone(),
            silk: is_silk,
        });
        self.profile_edit_error = None;
        self.state.profile_modal_open = true;
        let _ = self
            .profile_name_field
            .update(cx, |field, cx| field.set_content(profile.name, cx));
        let _ = self
            .profile_desc_field
            .update(cx, |field, cx| field.set_content(&profile.description, cx));
        cx.notify();
    }

    pub fn cancel_profile_edit(&mut self, cx: &mut Context<Self>) {
        self.profile_editor = None;
        self.profile_edit_error = None;
        let _ = self.profile_name_field.update(cx, |field, cx| field.clear(cx));
        let _ = self.profile_desc_field.update(cx, |field, cx| field.clear(cx));
        cx.notify();
    }

    /// 保存「新增方案 / 编辑方案」：名称必填、描述可选，重名拒绝。
    pub fn commit_profile_edit(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.profile_editor.clone() else {
            return;
        };
        if editor.silk {
            self.commit_silk_profile_edit(editor, cx);
            return;
        }
        let _watch = WatchPauseGuard::new();
        let name = self.profile_name_field.read(cx).content().trim().to_string();
        let description = self
            .profile_desc_field
            .read(cx)
            .content()
            .trim()
            .to_string();
        if name.is_empty() {
            self.profile_edit_error = Some("模组预设方案名不能为空，例如「纯净通关档」".to_string());
            cx.notify();
            return;
        }
        if name.chars().count() > 24 {
            self.profile_edit_error = Some("模组预设方案名请控制在 24 个字符以内".to_string());
            cx.notify();
            return;
        }
        if description.chars().count() > PROFILE_DESC_MAX_CHARS {
            self.profile_edit_error = Some(format!(
                "模组预设方案说明请控制在 {PROFILE_DESC_MAX_CHARS} 个字符以内"
            ));
            cx.notify();
            return;
        }
        let duplicated = self
            .state
            .hollow_profiles
            .iter()
            .any(|p| p.name == name && p.name != editor.original);
        if duplicated {
            self.profile_edit_error = Some(format!("已经有叫「{name}」的模组预设方案了，换一个名字吧"));
            cx.notify();
            return;
        }
        self.profile_edit_error = None;

        // 写盘失败时整体回滚，避免界面上出现重启后就消失的方案。
        let snapshot = (
            self.state.hollow_profiles.clone(),
            self.state.hollow_current_profile.clone(),
            self.state.hollow_applied_profile.clone(),
        );
        let action;
        if editor.is_new() {
            action = "已新增";
            let first_profile = self.state.hollow_profiles.is_empty();
            // 正常进入时已有「默认方案」；兜底处理极端情况下列表为空时接管现有 Mods。
            let dir_result = if first_profile {
                crate::backend::profile_store::enter_profile_mode(&self.state.game_path, &name)
            } else {
                crate::backend::profile_store::create_profile_dir(&self.state.game_path, &name)
            };
            if let Err(e) = dir_result {
                self.profile_edit_error = Some(format!("创建方案目录失败：{e}"));
                cx.notify();
                return;
            }
            self.state.hollow_profiles.push(profiles::Profile {
                name: name.clone(),
                description,
                mods: Vec::new(),
            });
            if first_profile {
                // 极端兜底：列表为空时这套方案直接成为正在使用的方案。
                self.state.hollow_applied_profile = name.clone();
                self.state.hollow_current_profile = name.clone();
                self.state.refresh_mods();
            }
        } else {
            action = "已更新";
            let old_name = editor.original.clone();
            if old_name != name {
                if let Err(e) = crate::backend::profile_store::rename_profile_dir(
                    &self.state.game_path,
                    &old_name,
                    &name,
                ) {
                    self.profile_edit_error = Some(format!("重命名方案目录失败：{e}"));
                    cx.notify();
                    return;
                }
            }
            if let Some(profile) = self
                .state
                .hollow_profiles
                .iter_mut()
                .find(|p| p.name == old_name)
            {
                profile.name = name.clone();
                profile.description = description;
            }
            // 已应用方案只在重命名自身时跟随，不因编辑其它方案而改变；
            // current 始终跟着已应用方案，保证后续新装 Mod 的归属记录对得上磁盘。
            if self.state.hollow_applied_profile == old_name {
                self.state.hollow_applied_profile = name.clone();
            }
            self.state.hollow_current_profile = self.state.hollow_applied_profile.clone();
            if self.profile_selected.remove(&old_name) {
                self.profile_selected.insert(name.clone());
            }
        }

        match self.state.save_profiles() {
            Ok(()) => {
                self.profile_editor = None;
                let _ = self.profile_name_field.update(cx, |field, cx| field.clear(cx));
                let _ = self.profile_desc_field.update(cx, |field, cx| field.clear(cx));
                self.state.close_detail();
                self.state.local_selected.clear();
                self.state.local_anchor = None;
                self.state.selected_local = None;
                self.state.log_success(format!("{action}模组预设方案「{name}」"));
            }
            Err(e) => {
                self.state.hollow_profiles = snapshot.0;
                self.state.hollow_current_profile = snapshot.1;
                self.state.hollow_applied_profile = snapshot.2;
                self.state.show_error("保存模组预设方案失败", e);
            }
        }
        cx.notify();
    }

    /// 丝之歌版方案保存：第一个方案接管现有整套 `BepInEx`，之后只建空目录。
    fn commit_silk_profile_edit(&mut self, editor: ProfileEditor, cx: &mut Context<Self>) {
        let _watch = WatchPauseGuard::new();
        let name = self.profile_name_field.read(cx).content().trim().to_string();
        let description = self
            .profile_desc_field
            .read(cx)
            .content()
            .trim()
            .to_string();
        if name.is_empty() {
            self.profile_edit_error = Some("模组预设方案名不能为空，例如「纯净通关档」".to_string());
            cx.notify();
            return;
        }
        if name.chars().count() > 24 {
            self.profile_edit_error = Some("模组预设方案名请控制在 24 个字符以内".to_string());
            cx.notify();
            return;
        }
        if description.chars().count() > PROFILE_DESC_MAX_CHARS {
            self.profile_edit_error = Some(format!(
                "模组预设方案说明请控制在 {PROFILE_DESC_MAX_CHARS} 个字符以内"
            ));
            cx.notify();
            return;
        }
        let duplicated = self
            .state
            .silk_profiles
            .iter()
            .any(|p| p.name == name && p.name != editor.original);
        if duplicated {
            self.profile_edit_error = Some(format!("已经有叫「{name}」的模组预设方案了，换一个名字吧"));
            cx.notify();
            return;
        }
        self.profile_edit_error = None;

        let snapshot = (
            self.state.silk_profiles.clone(),
            self.state.silk_current_profile.clone(),
            self.state.silk_applied_profile.clone(),
        );
        let action;
        if editor.is_new() {
            action = "已新增";
            let first_profile = self.state.silk_profiles.is_empty();
            let dir_result = if first_profile {
                crate::backend::profile_store::enter_silk_profile_mode(
                    &self.state.silksong_game_path,
                    &name,
                )
            } else {
                crate::backend::profile_store::create_silk_profile_dir(
                    &self.state.silksong_game_path,
                    &name,
                )
            };
            if let Err(e) = dir_result {
                self.profile_edit_error = Some(format!("创建方案目录失败：{e}"));
                cx.notify();
                return;
            }
            self.state.silk_profiles.push(profiles::Profile {
                name: name.clone(),
                description,
                mods: Vec::new(),
            });
            if first_profile {
                self.state.silk_applied_profile = name.clone();
                self.state.silk_current_profile = name.clone();
                self.state.refresh_silk_installed();
            }
        } else {
            action = "已更新";
            let old_name = editor.original.clone();
            if old_name != name {
                if let Err(e) = crate::backend::profile_store::rename_silk_profile_dir(
                    &self.state.silksong_game_path,
                    &old_name,
                    &name,
                ) {
                    self.profile_edit_error = Some(format!("重命名方案目录失败：{e}"));
                    cx.notify();
                    return;
                }
            }
            if let Some(profile) = self
                .state
                .silk_profiles
                .iter_mut()
                .find(|p| p.name == old_name)
            {
                profile.name = name.clone();
                profile.description = description;
            }
            if self.state.silk_applied_profile == old_name {
                self.state.silk_applied_profile = name.clone();
            }
            self.state.silk_current_profile = self.state.silk_applied_profile.clone();
            if self.profile_selected.remove(&old_name) {
                self.profile_selected.insert(name.clone());
            }
        }

        match self.state.save_profiles() {
            Ok(()) => {
                self.profile_editor = None;
                let _ = self.profile_name_field.update(cx, |field, cx| field.clear(cx));
                let _ = self.profile_desc_field.update(cx, |field, cx| field.clear(cx));
                self.state.close_detail();
                self.state.silk.local_selected.clear();
                self.state.silk.local_anchor = None;
                self.state.silk.installed_selected = None;
                self.state.log_success(format!("{action}模组预设方案「{name}」"));
            }
            Err(e) => {
                self.state.silk_profiles = snapshot.0;
                self.state.silk_current_profile = snapshot.1;
                self.state.silk_applied_profile = snapshot.2;
                self.state.show_error("保存模组预设方案失败", e);
            }
        }
        cx.notify();
    }

    /// Mod 被删除后，把它从所有方案的归属列表里清掉，避免应用时一直报「未安装」。
    fn forget_profile_mods(&mut self, names: &[String]) {
        let keys: std::collections::HashSet<String> = names
            .iter()
            .map(|n| crate::state::name_key(n))
            .collect();
        let mut changed = false;
        for profile in &mut self.state.hollow_profiles {
            let before = profile.mods.len();
            profile
                .mods
                .retain(|n| !keys.contains(&crate::state::name_key(n)));
            changed |= profile.mods.len() != before;
        }
        if changed {
            if let Err(e) = self.state.save_profiles() {
                self.state.log_error(format!("同步模组预设方案删除记录失败：{e}"));
            }
        }
    }

    /// 用户从资源管理器把 `KMProfiles/<方案目录>` 整个删掉后，同步移除对应的方案记录。
    /// 只处理目录确实已不存在的方案（自删 / 改名 / 换游戏路径都会被过滤掉）；
    /// 删掉的是正在使用的方案时切到剩下的方案；全被删光就自动补回「默认方案」，不再回到普通模式。
    /// 返回是否真的移除了方案记录（调用方负责随后刷新 Mod 列表）。
    fn reconcile_removed_profile_dirs(&mut self, removed_dirs: &[String]) -> bool {
        if removed_dirs.is_empty() || self.state.game_path.trim().is_empty() {
            return false;
        }
        let game = self.state.game_path.clone();
        let root = std::path::Path::new(&game);
        let gone: Vec<String> = self
            .state
            .hollow_profiles
            .iter()
            .filter(|p| {
                let dir_name = crate::backend::paths::profile_dir_name(&p.name);
                removed_dirs.iter().any(|dir| dir == &dir_name)
            })
            .filter(|p| !crate::backend::paths::profile_dir(root, &p.name).exists())
            .map(|p| p.name.clone())
            .collect();
        if gone.is_empty() {
            return false;
        }

        let _watch = WatchPauseGuard::new();
        self.state
            .hollow_profiles
            .retain(|p| !gone.iter().any(|name| name == &p.name));
        let applied_alive = self
            .state
            .hollow_profiles
            .iter()
            .any(|p| p.name == self.state.hollow_applied_profile);
        if !applied_alive {
            // 全被外部删光时自动补回「默认方案」，管理器始终保持方案模式。
            if self.state.hollow_profiles.is_empty() {
                self.state
                    .hollow_profiles
                    .push(profiles::Profile::new(profiles::DEFAULT_PROFILE_NAME, ""));
            }
            let target = self.state.hollow_profiles[0].name.clone();
            match crate::backend::profile_store::ensure_layout(&game, &target) {
                Ok(()) => {
                    self.state.hollow_applied_profile = target;
                }
                Err(e) => {
                    self.state.log_error(format!(
                        "方案目录已被删除，重建方案目录失败：{e}"
                    ));
                    self.state.hollow_applied_profile.clear();
                }
            }
        }
        self.state.hollow_current_profile = self.state.hollow_applied_profile.clone();
        self.profile_selected
            .retain(|name| !gone.iter().any(|g| g == name));
        if self
            .profile_hovered
            .as_ref()
            .is_some_and(|n| gone.iter().any(|g| g == n))
        {
            self.profile_hovered = None;
        }
        if let Err(e) = self.state.save_profiles() {
            self.state.log_error(format!("同步模组预设方案删除记录失败：{e}"));
        }
        self.state.log_warning(format!(
            "方案目录已被外部删除，已移除模组预设方案「{}」",
            gone.join("、")
        ));
        self.state.close_detail();
        self.state.local_selected.clear();
        self.state.local_anchor = None;
        self.state.selected_local = None;
        true
    }

    /// 丝之歌版外部删除方案目录同步：把 `KMProfiles/<方案目录>` 消失的方案从记录里移除，
    /// 删到正在使用的方案时切到剩下的方案；全被删光就自动补回「默认方案」，不再回到普通模式。
    fn reconcile_removed_silk_profile_dirs(&mut self, removed_dirs: &[String]) -> bool {
        if removed_dirs.is_empty() || self.state.silksong_game_path.trim().is_empty() {
            return false;
        }
        let game = self.state.silksong_game_path.clone();
        let root = std::path::Path::new(&game);
        let gone: Vec<String> = self
            .state
            .silk_profiles
            .iter()
            .filter(|p| {
                let dir_name = crate::backend::paths::profile_dir_name(&p.name);
                removed_dirs.iter().any(|dir| dir == &dir_name)
            })
            .filter(|p| !crate::backend::paths::silk_profile_dir(root, &p.name).exists())
            .map(|p| p.name.clone())
            .collect();
        if gone.is_empty() {
            return false;
        }

        let _watch = WatchPauseGuard::new();
        self.state
            .silk_profiles
            .retain(|p| !gone.iter().any(|name| name == &p.name));
        let applied_alive = self
            .state
            .silk_profiles
            .iter()
            .any(|p| p.name == self.state.silk_applied_profile);
        if !applied_alive {
            if self.state.silk_profiles.is_empty() {
                self.state
                    .silk_profiles
                    .push(profiles::Profile::new(profiles::DEFAULT_PROFILE_NAME, ""));
            }
            let target = self.state.silk_profiles[0].name.clone();
            match crate::backend::profile_store::ensure_silk_layout(&game, &target) {
                Ok(()) => {
                    self.state.silk_applied_profile = target;
                }
                Err(e) => {
                    self.state.log_error(format!(
                        "方案目录已被删除，重建方案目录失败：{e}"
                    ));
                    self.state.silk_applied_profile.clear();
                }
            }
        }
        self.state.silk_current_profile = self.state.silk_applied_profile.clone();
        self.profile_selected
            .retain(|name| !gone.iter().any(|g| g == name));
        if self
            .profile_hovered
            .as_ref()
            .is_some_and(|n| gone.iter().any(|g| g == n))
        {
            self.profile_hovered = None;
        }
        if let Err(e) = self.state.save_profiles() {
            self.state.log_error(format!("同步模组预设方案删除记录失败：{e}"));
        }
        self.state.log_warning(format!(
            "方案目录已被外部删除，已移除模组预设方案「{}」",
            gone.join("、")
        ));
        self.state.refresh_silk_installed();
        self.state.close_detail();
        self.state.silk.local_selected.clear();
        self.state.silk.local_anchor = None;
        self.state.silk.installed_selected = None;
        true
    }

    /// 删除一组方案（操作栏「删除」触发，单个也是走这里）。
    /// 每套方案连同自己的独立目录一起删掉，目录里的 Mod 也随之删除。
    /// 至少保留一个方案：删掉最后一个会被拒绝，不再回到普通模式。
    /// 正在使用的方案也在删除列表里时：先把联接切到剩下的第一个，再删目录。
    pub fn delete_hollow_profiles(&mut self, names: &[String], cx: &mut Context<Self>) {
        if self.state.is_silksong() {
            self.delete_silk_profiles(names, cx);
            return;
        }
        let _watch = WatchPauseGuard::new();
        let targets: Vec<String> = self
            .state
            .hollow_profiles
            .iter()
            .filter(|p| names.iter().any(|n| n == &p.name))
            .map(|p| p.name.clone())
            .collect();
        if targets.is_empty() {
            return;
        }
        if targets.len() >= self.state.hollow_profiles.len() {
            self.state.show_error(
                "不能删除最后一个方案",
                "至少需要保留一个模组预设方案，可以先新建一个方案再删除它。",
            );
            cx.notify();
            return;
        }
        let remain_first = self
            .state
            .hollow_profiles
            .iter()
            .find(|p| !targets.iter().any(|n| n == &p.name))
            .map(|p| p.name.clone());
        if targets
            .iter()
            .any(|n| n == &self.state.hollow_applied_profile)
        {
            let Some(target) = remain_first else {
                return;
            };
            if let Err(e) =
                crate::backend::profile_store::switch_to(&self.state.game_path, &target)
            {
                self.state.show_error(
                    "切换方案失败，暂时无法删除",
                    format!("{e}\n请先关闭游戏再试。"),
                );
                cx.notify();
                return;
            }
            self.state.hollow_applied_profile = target;
        }
        for name in &targets {
            if let Err(e) =
                crate::backend::profile_store::remove_profile_dir(&self.state.game_path, name)
            {
                self.state.log_error(format!("删除方案目录失败：{e}"));
            }
        }
        self.state
            .hollow_profiles
            .retain(|p| !targets.iter().any(|n| n == &p.name));
        // current 始终等于已应用方案。
        self.state.hollow_current_profile = self.state.hollow_applied_profile.clone();
        self.profile_selected
            .retain(|n| !targets.iter().any(|t| t == n));
        if self
            .profile_hovered
            .as_ref()
            .is_some_and(|n| targets.iter().any(|t| t == n))
        {
            self.profile_hovered = None;
        }
        if let Err(e) = self.state.save_profiles() {
            self.state.log_error(format!("删除模组预设方案失败：{e}"));
        }
        let joined = targets.join("、");
        self.state
            .log_warning(format!("已删除模组预设方案「{joined}」及其方案目录里的 Mod"));
        self.state.refresh_mods();
        self.state.close_detail();
        self.state.local_selected.clear();
        self.state.local_anchor = None;
        self.state.selected_local = None;
        cx.notify();
    }

    /// 丝之歌版删除方案：每套连同整套独立 BepInEx 目录一起删除；至少保留一个方案，
    /// 删到正在使用的方案时先切到剩余方案，删光会被拒绝，不再回到普通 `BepInEx`。
    pub fn delete_silk_profiles(&mut self, names: &[String], cx: &mut Context<Self>) {
        let _watch = WatchPauseGuard::new();
        let targets: Vec<String> = self
            .state
            .silk_profiles
            .iter()
            .filter(|p| names.iter().any(|n| n == &p.name))
            .map(|p| p.name.clone())
            .collect();
        if targets.is_empty() {
            return;
        }
        if targets.len() >= self.state.silk_profiles.len() {
            self.state.show_error(
                "不能删除最后一个方案",
                "至少需要保留一个模组预设方案，可以先新建一个方案再删除它。",
            );
            cx.notify();
            return;
        }
        let remain_first = self
            .state
            .silk_profiles
            .iter()
            .find(|p| !targets.iter().any(|n| n == &p.name))
            .map(|p| p.name.clone());
        if targets
            .iter()
            .any(|n| n == &self.state.silk_applied_profile)
        {
            let Some(target) = remain_first else {
                return;
            };
            if let Err(e) = crate::backend::profile_store::switch_silk_to(
                &self.state.silksong_game_path,
                &target,
            ) {
                self.state.show_error(
                    "切换方案失败，暂时无法删除",
                    format!("{e}\n请先关闭游戏再试。"),
                );
                cx.notify();
                return;
            }
            self.state.silk_applied_profile = target;
        }
        for name in &targets {
            if let Err(e) = crate::backend::profile_store::remove_silk_profile_dir(
                &self.state.silksong_game_path,
                name,
            ) {
                self.state.log_error(format!("删除方案目录失败：{e}"));
            }
        }
        self.state
            .silk_profiles
            .retain(|p| !targets.iter().any(|n| n == &p.name));
        self.state.silk_current_profile = self.state.silk_applied_profile.clone();
        self.profile_selected
            .retain(|n| !targets.iter().any(|t| t == n));
        if self
            .profile_hovered
            .as_ref()
            .is_some_and(|n| targets.iter().any(|t| t == n))
        {
            self.profile_hovered = None;
        }
        if let Err(e) = self.state.save_profiles() {
            self.state.log_error(format!("删除模组预设方案失败：{e}"));
        }
        let joined = targets.join("、");
        self.state
            .log_warning(format!("已删除模组预设方案「{joined}」及其方案目录里的 Mod"));
        self.state.refresh_silk_installed();
        self.state.close_detail();
        self.state.silk.local_selected.clear();
        self.state.silk.local_anchor = None;
        self.state.silk.installed_selected = None;
        cx.notify();
    }

    /// 操作栏「删除」：先弹确认框，确认后走 `delete_hollow_profiles`。
    fn confirm_delete_profiles(&mut self, names: Vec<String>, cx: &mut Context<Self>) {
        if names.is_empty() {
            return;
        }
        let is_silk = self.state.is_silksong();
        let (total, targets) = if is_silk {
            let total = self.state.silk_profiles.len();
            let targets = self
                .state
                .silk_profiles
                .iter()
                .filter(|p| names.iter().any(|n| n == &p.name))
                .count();
            (total, targets)
        } else {
            let total = self.state.hollow_profiles.len();
            let targets = self
                .state
                .hollow_profiles
                .iter()
                .filter(|p| names.iter().any(|n| n == &p.name))
                .count();
            (total, targets)
        };
        if targets == 0 {
            return;
        }
        if targets >= total {
            self.state.show_error(
                "不能删除最后一个方案",
                "至少需要保留一个模组预设方案，可以先新建一个方案再删除它。",
            );
            cx.notify();
            return;
        }
        let applied_deleted = if is_silk {
            names
                .iter()
                .any(|n| n == &self.state.silk_applied_profile)
        } else {
            names
                .iter()
                .any(|n| n == &self.state.hollow_applied_profile)
        };
        let body = if names.len() == 1 {
            let mut text = format!(
                "确定删除模组预设方案「{}」吗？\n\n它自己目录里的 Mod 也会一起删除，其他方案不受影响。",
                names[0]
            );
            if applied_deleted {
                text.push_str("\n\n这是正在使用的方案，会先自动切换到别的方案。");
            }
            text
        } else {
            let mut text = format!(
                "确定删除这 {} 个模组预设方案吗？\n\n{}\n\n它们各自目录里的 Mod 也会一起删除。",
                names.len(),
                names.join("、")
            );
            if applied_deleted {
                text.push_str("\n\n正在使用的方案也在其中，会先自动切换到别的方案。");
            }
            text
        };
        self.state.dialog = Some(Dialog {
            id: self.state.next_dialog_id(),
            title: if names.len() == 1 {
                "删除模组预设方案".to_string()
            } else {
                format!("删除 {} 个模组预设方案", names.len())
            },
            body,
            danger: true,
            confirm_label: Some("删除".to_string()),
            action: DialogAction::DeleteProfiles(names),
            choices: Vec::new(),
        });
        cx.notify();
    }

    /// 本地模组页统一的「更新」入口：列表行（含「有更新」筛选档位）都走这里。
    /// 更新是本地页的原地操作：按名字找到在线包直接安装，不依赖在线列表下标，
    /// 并把当前页面锁在本地页，绝不让更新流程把用户甩到「在线模组」。
    pub fn update_local_mod(&mut self, name: &str, cx: &mut Context<Self>) {
        let page = self.state.page;
        if !self.install_online_named(name, cx) {
            self.state.show_error(
                "在线目录里没有这个 Mod",
                format!(
                    "「{name}」不在当前在线目录中，\
                     可能已下架。可以到「在线模组」搜索，\
                     或手动下载后从「手动安装Mod」导入。"
                ),
            );
        }
        if self.state.page != page {
            self.state.page = page;
        }
        cx.notify();
    }

    /// 丝之歌本地模组页统一的「更新」入口，语义与空洞骑士完全一致：
    /// 任何筛选档位点更新都只更新当前本地页，不切到在线页。
    pub fn update_local_silk_mod(&mut self, key: String, cx: &mut Context<Self>) {
        let page = self.state.page;
        self.update_silk(key, cx);
        if self.state.page != page {
            self.state.page = page;
        }
        cx.notify();
    }

    /// 本地模组页的「更新」：按名字找到在线包并直接安装，不切页面，
    /// 也不依赖在线列表当前的搜索/筛选下标。
    pub fn install_online_named(&mut self, name: &str, cx: &mut Context<Self>) -> bool {
        let key = crate::state::name_key(name);
        let Some(target) = self
            .state
            .online
            .mods
            .iter()
            .find(|m| crate::state::name_key(&m.name) == key)
            .cloned()
        else {
            return false;
        };
        self.start_online_install(target, cx);
        true
    }

    fn start_online_install(&mut self, target: net::OnlineMod, cx: &mut Context<Self>) {
        if self.state.online.tasks.contains_key(&target.name) {
            self.state.log_warning("这个 Mod 已经在下载队列里了");
            cx.notify();
            return;
        }
        if self.state.game_path.is_empty() {
            self.state
                .show_error("未选择游戏路径", "请先在首页选择《空洞骑士》游戏目录。");
            cx.notify();
            return;
        }
        if !self.state.version.ok {
            self.state.show_error(
                "游戏版本不符",
                "本工具只支持 1.5.78（Steam 库右键游戏 → 属性 → 游戏版本及测试版 → 选择 1.5.78.11833）。",
            );
            cx.notify();
            return;
        }

        let game = self.state.game_path.clone();
        let all = self.state.online.mods.clone();
        let force = self.state.has_installed(&target.name);
        let label = target.display_label();
        let control = DownloadControl::default();
        let task = DownloadTask {
            label: label.clone(),
            stage: "准备中…".to_string(),
            // 进度条默认显示英文原名，不显示中文译名。
            current: target.name.clone(),
            plan: Vec::new(),
            plan_index: 0,
            done: 0,
            total: *self.state.online.sizes.get(&target.name).unwrap_or(&0),
            paused: false,
            control: control.clone(),
        };
        self.state.online.tasks.insert(target.name.clone(), task);
        if !self.state.online.task_order.contains(&target.name) {
            self.state.online.task_order.push(target.name.clone());
        }
        self.state.online.installing = Some(label);
        self.state.online.stage = "准备中…".to_string();
        self.state.online.progress = None;
        cx.notify();

        let (tx, rx) = mpsc::channel::<InstallEvent>();
        let report_tx = tx.clone();
        let progress_tx = tx.clone();
        let plan_tx = tx.clone();
        let task_key = target.name.clone();
        let worker = cx.background_executor().spawn(async move {
            let msg_key = task_key.clone();
            let mut report = move |msg: Msg| {
                let _ = report_tx.send(InstallEvent::Msg(msg_key.clone(), msg));
            };
            let progress_key = task_key.clone();
            let plan_key = task_key.clone();
            let result = online_install::install(
                &game,
                &all,
                &target,
                force,
                &mut report,
                &mut |done, total| {
                    let _ = progress_tx.send(InstallEvent::Progress(progress_key.clone(), done, total));
                },
                &control,
                &mut |names| {
                    let _ = plan_tx.send(InstallEvent::Plan(plan_key.clone(), names));
                },
            );
            let _ = tx.send(InstallEvent::Done(task_key, result));
        });
        worker.detach();

        cx.spawn(async move |this, cx| loop {
            let events: Vec<InstallEvent> = rx.try_iter().collect();
            let finished = events.iter().any(|e| matches!(e, InstallEvent::Done(_, _)));
            let applied = this.update(cx, |this, cx| {
                for event in events {
                    match event {
                        InstallEvent::Msg(task_key, msg) => {
                            if let Some(task) = this.state.online.tasks.get_mut(&task_key) {
                                if msg.level == crate::backend::MsgLevel::Info {
                                    task.stage = msg.text.clone();
                                    if let Some(name) =
                                        crate::state::download_package_start(&msg.text)
                                    {
                                        // 某个包开始下载：包名与计划序号一起推进。
                                        task.note_package_start(&name);
                                    } else if let Some(name) =
                                        crate::state::download_item_name(&msg.text)
                                    {
                                        task.current = name;
                                    }
                                }
                            }
                            if msg.level == crate::backend::MsgLevel::Info {
                                for op in this.state.plugin_ops.values_mut() {
                                    if op.task_keys.iter().any(|key| key == &task_key) {
                                        op.stage = msg.text.clone();
                                    }
                                }
                            }
                            this.state.push_msg(msg);
                        }
                        InstallEvent::Plan(task_key, names) => {
                            if let Some(task) = this.state.online.tasks.get_mut(&task_key) {
                                task.plan = names;
                            }
                        }
                        InstallEvent::Progress(task_key, done, total) => {
                            if let Some(task) = this.state.online.tasks.get_mut(&task_key) {
                                task.done = done;
                                if total > 0 {
                                    task.total = total;
                                    this.state.online.sizes.insert(task_key.clone(), total);
                                }
                                task.stage = "下载中".to_string();
                            }
                            if this.state.online.installing.as_deref()
                                == this.state.online.tasks.get(&task_key).map(|t| t.label.as_str())
                            {
                                this.state.online.progress = Some((done, total));
                                this.state.online.stage = "下载中".to_string();
                            }
                            let mut plugin_progress = Vec::new();
                            for (op_key, op) in &this.state.plugin_ops {
                                if op.task_keys.iter().any(|key| key == &task_key) {
                                    let mut op_done = 0;
                                    let mut op_total = 0;
                                    for key in &op.task_keys {
                                        if let Some(task) = this.state.online.tasks.get(key) {
                                            op_done += task.done;
                                            op_total += task.total;
                                        }
                                    }
                                    plugin_progress.push((op_key.clone(), op_done, op_total));
                                }
                            }
                            for (op_key, op_done, op_total) in plugin_progress {
                                if let Some(op) = this.state.plugin_ops.get_mut(&op_key) {
                                    op.done = op_done;
                                    op.total = op_total;
                                    op.stage = "下载中".to_string();
                                }
                            }
                        }
                        InstallEvent::Done(task_key, result) => {
                            let label = this.state.online.tasks.remove(&task_key).map(|t| t.label);
                            this.state
                                .online
                                .task_order
                                .retain(|k| k != &task_key);
                            if this.state.online.tasks.is_empty() {
                                this.state.online.installing = None;
                                this.state.online.progress = None;
                                this.state.online.stage.clear();
                            } else if this.state.online.installing == label {
                                this.state.online.installing = None;
                                this.state.online.progress = None;
                            }
                            let mut finished_op: Option<(String, crate::state::PluginOp)> = None;
                            for (op_key, op) in this.state.plugin_ops.iter_mut() {
                                if let Some(pos) = op.task_keys.iter().position(|key| key == &task_key) {
                                    op.task_keys.remove(pos);
                                    if op.task_keys.is_empty() {
                                        finished_op = Some((op_key.clone(), op.clone()));
                                    }
                                    break;
                                }
                            }
                            if let Some((op_key, op)) = finished_op {
                                this.state.plugin_ops.remove(&op_key);
                                let active_plugin = this.state.active_plugin.clone();
                                let is_active = active_plugin
                                    .as_ref()
                                    .map(|p| p.info.id == op.plugin_id)
                                    .unwrap_or(false);
                                let is_web =
                                    is_active && active_plugin.as_ref().map(|p| p.is_web()).unwrap_or(false);
                                if is_web {
                                    let (ok, message) = match &result {
                                        Ok(_) => (true, String::new()),
                                        Err(e) if net::is_cancelled(e) => {
                                            (false, "插件安装已取消".to_string())
                                        }
                                        Err(e) => (false, format!("插件安装失败：{e}")),
                                    };
                                    this.emit_plugin_web_event(serde_json::json!({
                                        "type": "op_done",
                                        "ok": ok,
                                        "op_id": op.op_id,
                                        "message": message,
                                    }));
                                } else {
                                    match &result {
                                        Ok(_) if is_active => this.refresh_active_plugin_view(cx),
                                        Err(e) if net::is_cancelled(e) => {
                                            this.show_toast("插件安装已取消", cx);
                                        }
                                        Err(e) => {
                                            this.show_toast(format!("插件安装失败：{e}"), cx);
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            match result {
                                Ok(installed) => {
                                    this.state.refresh_mods();
                                    this.state.log_success(format!(
                                        "已安装 {} v{}",
                                        installed.name, installed.version
                                    ));
                                }
                                Err(e) if net::is_cancelled(&e) => {
                                    this.state.log_info(format!("已取消下载：{task_key}"));
                                }
                                Err(e) => {
                                    this.state.online.error = String::new();
                                    this.state.show_error("安装失败", e);
                                }
                            }
                        }
                    }
                }
                cx.notify();
            });
            if applied.is_err() || finished {
                break;
            }
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
        })
        .detach();
    }

    /// 切换单个空洞骑士在线 Mod 任务的暂停/继续。
    pub fn toggle_online_pause(&mut self, key: String, cx: &mut Context<Self>) {
        if let Some(task) = self.state.online.tasks.get_mut(&key) {
            let paused = !task.paused;
            task.paused = paused;
            task.control.set_paused(paused);
            if paused {
                task.stage = "已暂停".to_string();
            }
        }
        cx.notify();
    }

    /// 取消单个空洞骑士在线 Mod 任务。
    pub fn cancel_online(&mut self, key: String, cx: &mut Context<Self>) {
        if let Some(task) = self.state.online.tasks.get_mut(&key) {
            task.control.cancel();
            task.paused = false;
            task.stage = "正在取消…".to_string();
        }
        cx.notify();
    }

    /// 后台安装 API：下载阶段会把按钮位置换成进度条，不阻塞界面。
    pub fn install_api(&mut self, cx: &mut Context<Self>) {
        if self.state.api_installing {
            return;
        }
        let path = self.state.game_path.clone();
        if path.is_empty() {
            self.state.show_error(
                "未选择游戏路径",
                "请先在「游戏根目录」里选择《空洞骑士》目录。",
            );
            cx.notify();
            return;
        }
        if !self.state.version.ok {
            cx.notify();
            return;
        }

        let has_local_api =
            api::is_enabled(&path) || api::has_cached_zip() || api::has_modded_backup(&path);
        let needs_download = !has_local_api;
        let control = DownloadControl::default();
        self.state.api_control = Some(control.clone());
        self.state.api_installing = true;
        self.state.api_downloading = needs_download;
        self.state.api_progress = None;
        // 本地已有包时不再显示“安装中”：点击后直接进入按钮状态切换动画。
        self.state.api_stage = if needs_download {
            "下载中".to_string()
        } else {
            String::new()
        };
        cx.notify();

        let (tx, rx) = mpsc::channel::<ApiEvent>();
        let progress_tx = tx.clone();
        let worker = cx.background_executor().spawn(async move {
            let mut report = |msg: Msg| {
                let _ = tx.send(ApiEvent::Msg(msg));
            };
            let result = api::install(&path, &mut report, &mut |done, total| {
                if needs_download {
                    let _ = progress_tx.send(ApiEvent::Progress(done, total));
                }
            }, &control);
            let _ = tx.send(ApiEvent::Done(result));
        });
        worker.detach();

        cx.spawn(async move |this, cx| loop {
            let events: Vec<ApiEvent> = rx.try_iter().collect();
            let finished = events.iter().any(|e| matches!(e, ApiEvent::Done(_)));
            let applied = this.update(cx, |this, cx| {
                for event in events {
                    match event {
                        ApiEvent::Msg(msg) => this.state.push_msg(msg),
                        ApiEvent::Progress(done, total) => {
                            if needs_download {
                                if this.state.api_stage != "下载中" && !this.state.api_stage.contains("已暂停") {
                                    this.state.api_stage = "下载中".to_string();
                                    this.state.log_info("正在下载 Modding API 安装包…");
                                }
                                if !this.state.api_control.as_ref().map_or(false, |c| c.is_paused()) {
                                    this.state.api_progress = Some((done, total));
                                }
                            } else {
                                // 本地已有安装包时不允许任何进度事件把状态改成“下载中”。
                                this.state.api_progress = None;
                            }
                        }
                        ApiEvent::Done(result) => {
                            this.state.api_installing = false;
                            this.state.api_downloading = false;
                            this.state.api_progress = None;
                            this.state.api_stage.clear();
                            this.state.api_control = None;
                            let auto_launch = this.launch_after_api;
                            this.launch_after_api = false;
                            match result {
                                Ok(()) => {
                                    let game_path = this.state.game_path.clone();
                                    let api_enabled = api::is_enabled(&game_path);
                                    this.state.set_api_enabled(api_enabled);
                                    this.state.refresh();
                                    this.state.log_success("Modding API 已安装");
                                    if auto_launch {
                                        this.launch_game(false, cx);
                                    }
                                }
                                Err(e) if net::is_cancelled(&e) => {
                                    this.state.log_info("已取消下载 Modding API");
                                }
                                Err(e) => this.state.show_error("安装 Modding API 失败", e),
                            }
                        }
                    }
                }
                cx.notify();
            });
            if applied.is_err() || finished {
                break;
            }
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
        })
        .detach();
    }

    /// 暂停 / 继续当前 API 包下载。
    pub fn toggle_api_pause(&mut self, cx: &mut Context<Self>) {
        if let Some(control) = &self.state.api_control {
            let paused = !control.is_paused();
            control.set_paused(paused);
            self.state.api_stage = if paused { "已暂停".to_string() } else { "下载中".to_string() };
        }
        cx.notify();
    }

    /// 取消当前 API 包下载；后台读循环清理 `.part` 后退出。
    pub fn cancel_api(&mut self, cx: &mut Context<Self>) {
        if let Some(control) = &self.state.api_control {
            control.cancel();
            self.state.api_stage = "正在取消…".to_string();
        }
        cx.notify();
    }

    pub fn check_update(&mut self, cx: &mut Context<Self>) {
        // 先把弹窗摆出来，再开始联网；结果回来后只替换同一个弹窗。
        let token = self.state.begin_update_check();
        cx.notify();

        let task = cx
            .background_executor()
            .spawn(async move { net::check_update() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                // 用户已经点了「取消」，或期间打开了别的弹窗：结果就丢弃。
                if !this.state.is_update_dialog(token) {
                    return;
                }
                match result {
                    Ok(info) => {
                        let current = APP_VERSION;
                        if !crate::state::version_gt(&info.version, current) {
                            this.state.log_success(format!("已是最新版本（v{current}）"));
                            this.state.finish_update_check_info(
                                token,
                                "检查更新",
                                format!("当前已是最新版本 v{current}。"),
                            );
                        } else {
                            this.state.log_info(format!(
                                "KnightModder v2 新版本 v{}（当前构建 v{current}）",
                                info.version
                            ));
                            let body = format!(
                                "KnightModder v2 新版本：v{}\n当前构建：v{current}\n\n{}",
                                info.version, info.changelog
                            );
                            let has_download = !info.link.trim().is_empty();
                            let link = if has_download {
                                info.link.clone()
                            } else {
                                info.release_page.clone()
                            };
                            if !link.trim().is_empty() {
                                // 直链走文件代理；只有发布页时走网页镜像。二维码里不留 GitHub 原链。
                                let proxied = if has_download {
                                    crate::backend::net::proxy_candidates(&link)
                                        .into_iter()
                                        .next()
                                        .unwrap_or_else(|| link.clone())
                                } else {
                                    crate::backend::launch::browser_url(&link)
                                };
                                this.state.finish_update_check_link(
                                    token, "检查更新", body, proxied,
                                );
                            } else {
                                this.state.finish_update_check_info(token, "检查更新", body);
                            }
                        }
                    }
                    Err(e) => {
                        this.state.finish_update_check_error(
                            token,
                            format!("{e}\n\n当前版本 v{APP_VERSION}。"),
                        );
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 启动静默检查的弹窗内容：没有新版本时返回 None，完全不打扰用户。
    fn startup_update_payload(
        info: &net::UpdateInfo,
        current: &str,
    ) -> Option<(String, Option<String>)> {
        if !crate::state::version_gt(&info.version, current) {
            return None;
        }
        let body = format!(
            "KnightModder v2 新版本：v{}\n当前构建：v{current}\n\n{}",
            info.version, info.changelog
        );
        let has_download = !info.link.trim().is_empty();
        let link = if has_download {
            info.link.clone()
        } else {
            info.release_page.clone()
        };
        let proxied = if link.trim().is_empty() {
            None
        } else if has_download {
            Some(
                crate::backend::net::proxy_candidates(&link)
                    .into_iter()
                    .next()
                    .unwrap_or_else(|| link.clone()),
            )
        } else {
            Some(crate::backend::launch::browser_url(&link))
        };
        Some((body, proxied))
    }

    /// 启动时静默检查更新：只有确实发现新版本才打开更新窗口，无更新/失败都不弹窗。
    fn check_update_silent(&mut self, cx: &mut Context<Self>) {
        let task = cx
            .background_executor()
            .spawn(async move { net::check_update() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let Ok(info) = result else {
                    return;
                };
                let Some((body, proxied)) = Self::startup_update_payload(&info, APP_VERSION) else {
                    return;
                };
                this.state.log_info(format!(
                    "KnightModder v2 新版本 v{}（当前构建 v{APP_VERSION}）",
                    info.version
                ));
                this.state.show_update_available(body, proxied);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_document(&mut self, title: String, path: String, repo: String, cx: &mut Context<Self>) {
        self.state.doc = Some(crate::state::DocState {
            title,
            body: String::new(),
            original_body: String::new(),
            translated: None,
            translatable: false,
            showing_translated: false,
            translating: false,
            source: String::new(),
            base_url: String::new(),
            loading: true,
            error: None,
        });
        cx.notify();

        let local_path = PathBuf::from(&path);
        let is_local = local_path.is_absolute();
        let task = cx.background_executor().spawn(async move {
            if is_local {
                return std::fs::read_to_string(&local_path)
                    .map(|body| (body, format!("本地：{}", local_path.display()), String::new()))
                    .map_err(|e| format!("读取文档失败：{e}"));
            }
            fetch_document(&repo, &path)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(doc) = this.state.doc.as_mut() {
                    doc.loading = false;
                    match result {
                        Ok((body, source, base_url)) => {
                            doc.body = body.clone();
                            doc.original_body = body;
                            doc.source = source;
                            doc.base_url = base_url;
                            doc.error = None;
                        }
                        Err(error) => {
                            doc.error = Some(error);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// README 一键翻译：译文/原文切换，结果只在当前弹窗内缓存。
    pub fn toggle_translate(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self.state.doc.as_ref() else {
            return;
        };
        if !doc.translatable {
            return;
        }
        if doc.loading || doc.translating {
            return;
        }
        if doc.showing_translated {
            if let Some(doc) = self.state.doc.as_mut() {
                doc.showing_translated = false;
                doc.body = doc.original_body.clone();
            }
            cx.notify();
            return;
        }
        if let Some(translated) = doc.translated.clone() {
            if let Some(doc) = self.state.doc.as_mut() {
                doc.showing_translated = true;
                doc.body = translated;
            }
            cx.notify();
            return;
        }
        let original = doc.original_body.clone();
        if original.trim().is_empty() {
            return;
        }
        if let Some(doc) = self.state.doc.as_mut() {
            doc.translating = true;
        }
        cx.notify();

        let exec = cx.background_executor().clone();
        let task = exec.spawn(async move {
            crate::backend::translate::translate_markdown_cached(&original)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let mut log = None;
                let mut error = None;
                if let Some(doc) = this.state.doc.as_mut() {
                    doc.translating = false;
                    match result {
                        Ok(text) => {
                            doc.translated = Some(text.clone());
                            doc.body = text;
                            doc.showing_translated = true;
                            log = Some("README 已翻译成中文".to_string());
                        }
                        Err(e) => {
                            error = Some(format!("未能完成翻译：{e}\n请检查网络后重试。"));
                        }
                    }
                }
                if let Some(text) = log {
                    this.state.log_info(text);
                }
                if let Some(message) = error {
                    this.state.show_error("翻译失败", message);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 丝之歌在线列表 Mod 名和简介一键翻译：按小批次并发翻译，每批完成立即回填并刷新界面，
    /// 译文同时写入本地缓存，下次打开直接命中。
    pub fn toggle_silk_list_translate(&mut self, cx: &mut Context<Self>) {
        const WORKERS: usize = 4;
        const BATCH_GROUPS: usize = 12;
        const BATCH_CHARS: usize = 2400;

        #[derive(Default)]
        struct ListTranslateBatch {
            keys: Vec<String>,
            fields: Vec<(String, SilkTranslateField, String)>,
            texts: Vec<String>,
        }

        if self.state.silk.listing_translated {
            self.state.silk.listing_translated = false;
            cx.notify();
            return;
        }
        if !self.state.silk.translating_descriptions.is_empty() {
            return;
        }
        let pending = self.state.silk.pending_list_translations();
        let mut seen = HashSet::new();
        let keys: Vec<String> = pending
            .iter()
            .filter_map(|(key, _, _)| seen.insert(key.clone()).then(|| key.clone()))
            .collect();
        for key in &keys {
            self.state.silk.translating_descriptions.insert(key.clone());
        }
        self.state.silk.listing_translated = true;
        cx.notify();
        if pending.is_empty() {
            return;
        }

        // 同一个包的名称+简介归为一组，避免拆到不同批次导致状态错位。
        let mut groups: Vec<(String, Vec<(SilkTranslateField, String)>)> = Vec::new();
        for (key, field, text) in pending {
            if let Some((last_key, fields)) = groups.last_mut() {
                if last_key == &key {
                    fields.push((field, text));
                    continue;
                }
            }
            groups.push((key, vec![(field, text)]));
        }

        let mut batches: Vec<ListTranslateBatch> = Vec::new();
        let mut current = ListTranslateBatch::default();
        let mut current_chars = 0usize;
        let mut current_groups = 0usize;
        for (key, fields) in groups {
            let group_chars: usize = fields
                .iter()
                .map(|(_, text)| text.chars().count())
                .sum::<usize>()
                + fields.len() * 24;
            if current_groups > 0
                && (current_groups >= BATCH_GROUPS || current_chars + group_chars > BATCH_CHARS)
            {
                batches.push(std::mem::take(&mut current));
                current_chars = 0;
                current_groups = 0;
            }
            current.keys.push(key.clone());
            for (field, text) in fields {
                current.fields.push((key.clone(), field, text.clone()));
                current.texts.push(text);
            }
            current_chars += group_chars;
            current_groups += 1;
        }
        if !current.texts.is_empty() {
            batches.push(current);
        }
        if batches.is_empty() {
            return;
        }

        let total_batches = batches.len();
        let queue = Arc::new(Mutex::new(
            batches.into_iter().collect::<VecDeque<ListTranslateBatch>>(),
        ));
        let remaining = Arc::new(AtomicUsize::new(total_batches));
        let failed = Arc::new(AtomicUsize::new(0));
        let translated = Arc::new(AtomicUsize::new(0));
        let first_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let workers = total_batches.min(WORKERS);
        for _ in 0..workers {
            let queue = Arc::clone(&queue);
            let remaining = Arc::clone(&remaining);
            let failed = Arc::clone(&failed);
            let translated = Arc::clone(&translated);
            let first_error = Arc::clone(&first_error);
            let exec = cx.background_executor().clone();
            cx.spawn(async move |this, cx| loop {
                let batch = match queue.lock().ok().and_then(|mut q| q.pop_front()) {
                    Some(batch) => batch,
                    None => break,
                };
                let texts = batch.texts.clone();
                let task = exec.spawn(async move {
                    crate::backend::translate::translate_texts(&texts)
                });
                let result = task.await;
                let updated = this.update(cx, |this, cx| {
                    let mut cache_updates: Vec<(
                        String,
                        crate::backend::translate_cache::ListField,
                        String,
                        String,
                    )> = Vec::new();
                    {
                        let silk = &mut this.state.silk;
                        for key in &batch.keys {
                            silk.translating_descriptions.remove(key);
                        }
                        match result {
                            Ok(values) => {
                                for ((key, field, source), text) in
                                    batch.fields.iter().zip(values.into_iter())
                                {
                                    match field {
                                        SilkTranslateField::Name => {
                                            silk.translated_names.insert(key.clone(), text.clone());
                                            cache_updates.push((
                                                key.clone(),
                                                translate_cache::ListField::Name,
                                                source.clone(),
                                                text,
                                            ));
                                        }
                                        SilkTranslateField::Description => {
                                            silk.translated_descriptions
                                                .insert(key.clone(), text.clone());
                                            cache_updates.push((
                                                key.clone(),
                                                translate_cache::ListField::Description,
                                                source.clone(),
                                                text,
                                            ));
                                        }
                                    }
                                    translated.fetch_add(1, Ordering::SeqCst);
                                }
                            }
                            Err(e) => {
                                failed.fetch_add(1, Ordering::SeqCst);
                                if let Ok(mut slot) = first_error.lock() {
                                    if slot.is_none() {
                                        *slot = Some(e);
                                    }
                                }
                            }
                        }
                    }
                    if !cache_updates.is_empty() {
                        translate_cache::merge_list_translations(&cache_updates);
                    }
                    let left = remaining.fetch_sub(1, Ordering::SeqCst).saturating_sub(1);
                    if left == 0 {
                        translate_cache::flush_list_cache();
                        let failed_count = failed.load(Ordering::SeqCst);
                        let done = translated.load(Ordering::SeqCst);
                        if failed_count == 0 {
                            this.state.log_info(format!(
                                "列表 Mod 名和简介已翻译成中文（{done} 条）"
                            ));
                        } else if done == 0 {
                            this.state.silk.listing_translated = false;
                            let message = first_error
                                .lock()
                                .ok()
                                .and_then(|slot| slot.clone())
                                .unwrap_or_default();
                            this.state.show_error(
                                "翻译失败",
                                format!("未能完成列表翻译：{message}\n请检查网络后重试。"),
                            );
                        } else {
                            let message = first_error
                                .lock()
                                .ok()
                                .and_then(|slot| slot.clone())
                                .unwrap_or_default();
                            this.state.log_warning(format!("部分列表条目翻译失败：{message}"));
                        }
                    }
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            })
            .detach();
        }
    }

    /// 丝之歌详情说明一键翻译：README（或简短描述）译中/原文切换，按包键缓存。
    pub fn toggle_silk_detail_translate(&mut self, cx: &mut Context<Self>) {
        if self.state.silk.detail_translating {
            return;
        }
        let Some(item) = self.state.silk.detail.clone() else {
            return;
        };
        let key = item.key();
        let body = if item.readme.trim().is_empty() {
            item.description.clone()
        } else {
            item.readme.clone()
        };
        if body.trim().is_empty() {
            return;
        }
        let cached = self
            .state
            .silk
            .detail_translation
            .as_ref()
            .filter(|(cached_key, _)| cached_key == &key)
            .map(|(_, text)| text.clone());
        if self.state.silk.detail_showing_translated && cached.is_some() {
            self.state.silk.detail_showing_translated = false;
            cx.notify();
            return;
        }
        if let Some(_text) = cached {
            self.state.silk.detail_showing_translated = true;
            cx.notify();
            return;
        }

        self.state.silk.detail_translating = true;
        cx.notify();
        let exec = cx.background_executor().clone();
        let task = exec.spawn(async move {
            crate::backend::translate::translate_markdown_cached(&body)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let (log, error) = {
                    let silk = &mut this.state.silk;
                    silk.detail_translating = false;
                    let still_same =
                        silk.detail.as_ref().map(|item| item.key()) == Some(key.clone());
                    let mut log = None;
                    let mut error = None;
                    if still_same {
                        match result {
                            Ok(text) => {
                                silk.detail_translation = Some((key.clone(), text));
                                silk.detail_showing_translated = true;
                                log = Some("详情说明已翻译成中文".to_string());
                            }
                            Err(e) => {
                                error = Some(format!("未能完成翻译：{e}\n请检查网络后重试。"));
                            }
                        }
                    }
                    (log, error)
                };
                if let Some(message) = log {
                    this.state.log_info(message);
                }
                if let Some(message) = error {
                    this.state.show_error("翻译失败", message);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 丝之歌在线详情“总是打开一键翻译”开关：写回 config，下次启动仍生效。
    pub fn toggle_silk_detail_auto_translate(&mut self, cx: &mut Context<Self>) {
        let enabled = !self.state.settings.silk_detail_auto_translate;
        if let Err(e) = config::set_silk_detail_auto_translate(enabled) {
            self.state.log_error(format!("保存自动翻译设置失败：{e}"));
            cx.notify();
            return;
        }
        self.state.settings.silk_detail_auto_translate = enabled;
        if enabled {
            self.local_detail_translate_failed.clear();
            match self.state.detail_target.clone() {
                Some(DetailTarget::SilkOnline(key)) => {
                    self.maybe_auto_translate_silk_detail(&key, cx);
                }
                Some(DetailTarget::SilkLocal(key)) => {
                    self.maybe_auto_translate_silk_local(&key, cx);
                }
                _ => {}
            }
        }
        cx.notify();
    }

    /// 打开丝之歌在线详情时按开关自动翻译；已有译文或正在翻译时不重复触发。
    pub fn maybe_auto_translate_silk_detail(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.state.settings.silk_detail_auto_translate
            || self.state.silk.detail_translating
            || !matches!(
                self.state.detail_target.as_ref(),
                Some(DetailTarget::SilkOnline(k)) if k == key
            )
        {
            return;
        }
        let Some(item) = self.state.silk.detail.as_ref() else {
            return;
        };
        if item.key() != key {
            return;
        }
        let body = if item.readme.trim().is_empty() {
            item.description.clone()
        } else {
            item.readme.clone()
        };
        if body.trim().is_empty() {
            return;
        }
        let already_showing = self.state.silk.detail_showing_translated
            && self
                .state
                .silk
                .detail_translation
                .as_ref()
                .map_or(false, |(cached_key, _)| cached_key == key);
        if already_showing {
            return;
        }
        self.toggle_silk_detail_translate(cx);
    }

    pub fn about(&mut self, cx: &mut Context<Self>) {
        let doc = refs::load().doc("about");
        self.open_document("关于 KnightModder".to_string(), doc.path, doc.repo, cx);
    }

    /// 空洞骑士在线详情打开时自动取仓库 README；同一 Mod 只取一次，结果按名字缓存。
    /// 正文走 GitHub 代理/镜像竞速，图片改为后台补缓存，避免等图片下载完才显示文字。
    pub fn ensure_hollow_online_readme(&mut self, name: String, repo: String, cx: &mut Context<Self>) {
        if repo.trim().is_empty()
            || self.hollow_online_readmes.contains_key(&name)
            || self.hollow_online_readme_loading.contains(&name)
        {
            return;
        }
        self.hollow_online_readme_loading.insert(name.clone());
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let (text, source_url) = net::fetch_github_file(&repo, "README.md")?;
            let base_url = net::github_raw_base(&source_url).unwrap_or_else(|| {
                source_url
                    .rsplit_once('/')
                    .map(|(base, _)| format!("{base}/"))
                    .unwrap_or_default()
            });
            Ok::<(String, String), String>((text, base_url))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            // 每张图单独下载、下载完立即通知刷新；像浏览器一样逐张出现，不再等最后一张。
            if let Ok((body, base_url)) = result.clone() {
                for target in art::doc_image_targets_for_download(&body) {
                    let base = base_url.clone();
                    let view = this.clone();
                    cx.spawn(async move |cx| {
                        let download = cx
                            .background_executor()
                            .spawn(async move { art::ensure_doc_image(&base, &target) });
                        let _ = download.await;
                        let _ = view.update(cx, |_, cx| cx.notify());
                    })
                    .detach();
                }
            }
            let should_auto_translate = matches!(&result, Ok((body, _)) if !body.trim().is_empty());
            let _ = this.update(cx, |this, cx| {
                this.hollow_online_readme_loading.remove(&name);
                this.hollow_online_readmes.insert(name.clone(), result);
                if should_auto_translate {
                    let online_len = match this.hollow_online_readmes.get(&name) {
                        Some(Ok((body, _))) => body.trim().chars().count(),
                        _ => 0,
                    };
                    let local_len = this
                        .hollow_local_readmes
                        .get(&name)
                        .map(|body| body.trim().chars().count())
                        .unwrap_or(0);
                    // 在线全文替换本地精简版后，旧的本地译文作废并重新翻译。
                    if online_len > local_len {
                        this.reset_local_translation_for(&format!("hk:{name}"));
                    }
                    this.maybe_auto_translate_hollow_detail(&name, cx);
                    this.maybe_auto_translate_hollow_local(&name, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 空洞骑士详情一键翻译：译文/原文切换，译文按 Mod 名缓存。
    pub fn toggle_hollow_detail_translate(&mut self, name: String, body: String, cx: &mut Context<Self>) {
        if self.hollow_detail_translating.as_deref() == Some(name.as_str()) {
            return;
        }
        if self.hollow_detail_showing_translated.as_deref() == Some(name.as_str())
            && self.hollow_detail_translations.contains_key(&name)
        {
            self.hollow_detail_showing_translated = None;
            cx.notify();
            return;
        }
        if self.hollow_detail_translations.contains_key(&name) {
            self.hollow_detail_showing_translated = Some(name);
            cx.notify();
            return;
        }
        if body.trim().is_empty() {
            return;
        }
        self.hollow_detail_translating = Some(name.clone());
        cx.notify();
        let exec = cx.background_executor().clone();
        let task = exec.spawn(async move { crate::backend::translate::translate_markdown_cached(&body) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.hollow_detail_translating = None;
                let still_same = matches!(
                    this.state.detail_target.as_ref(),
                    Some(DetailTarget::HollowOnline(k)) if k == &name
                );
                let mut error = None;
                if still_same {
                    match result {
                        Ok(text) => {
                            this.hollow_detail_translations.insert(name.clone(), text);
                            this.hollow_detail_showing_translated = Some(name.clone());
                        }
                        Err(e) => error = Some(format!("未能完成翻译：{e}\n请检查网络后重试。")),
                    }
                }
                if let Some(message) = error {
                    this.state.show_error("翻译失败", message);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 空洞骑士在线详情“总是打开一键翻译”开关：写回配置，下次启动仍生效。
    pub fn toggle_hollow_detail_auto_translate(&mut self, cx: &mut Context<Self>) {
        let enabled = !self.state.settings.hollow_detail_auto_translate;
        if let Err(e) = config::set_hollow_detail_auto_translate(enabled) {
            self.state.log_error(format!("保存自动翻译设置失败：{e}"));
            cx.notify();
            return;
        }
        self.state.settings.hollow_detail_auto_translate = enabled;
        if enabled {
            self.local_detail_translate_failed.clear();
            match self.state.detail_target.clone() {
                Some(DetailTarget::HollowOnline(key)) => {
                    self.maybe_auto_translate_hollow_detail(&key, cx);
                }
                Some(DetailTarget::HollowLocal(key)) => {
                    self.maybe_auto_translate_hollow_local(&key, cx);
                }
                _ => {}
            }
        }
        cx.notify();
    }

    /// 打开空洞骑士详情或 README 加载完成时按开关自动翻译；已有译文/正在翻译时不重复触发。
    pub fn maybe_auto_translate_hollow_detail(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.state.settings.hollow_detail_auto_translate
            || self.hollow_detail_translating.is_some()
            || !matches!(
                self.state.detail_target.as_ref(),
                Some(DetailTarget::HollowOnline(k)) if k == key
            )
        {
            return;
        }
        let body = match self.hollow_online_readmes.get(key) {
            Some(Ok((body, _))) if !body.trim().is_empty() => body.clone(),
            _ => return,
        };
        let already_showing = self.hollow_detail_showing_translated.as_deref() == Some(key)
            && self.hollow_detail_translations.contains_key(key);
        if already_showing {
            return;
        }
        self.toggle_hollow_detail_translate(key.to_string(), body, cx);
    }

    /// 空洞骑士本地详情：先从 Mod 文件夹找 README，再按在线目录仓库拉 GitHub README；
    /// 本地安装包里的 README 可能只是精简版，在线全文更完整时优先展示在线全文。
    pub fn ensure_hollow_local_readme(&mut self, name: &str, cx: &mut Context<Self>) {
        let mut loaded_from_disk = false;
        if !self.hollow_local_readme_checked.contains(name) {
            self.hollow_local_readme_checked.insert(name.to_string());
            if let Some((text, readme_dir)) =
                mods::read_local_readme_with_path(&self.state.game_path, name)
            {
                if !text.trim().is_empty() {
                    self.hollow_local_readmes.insert(name.to_string(), text.clone());
                    self.hollow_local_readme_dirs
                        .insert(name.to_string(), readme_dir.clone());
                    self.prepare_hollow_local_readme_images(name, &text, &readme_dir, cx);
                    loaded_from_disk = true;
                }
            }
        }
        if loaded_from_disk {
            self.maybe_auto_translate_hollow_local(name, cx);
            cx.notify();
        }
        let mut repo = self.state.online_repository_for(name);
        if repo.trim().is_empty() {
            repo = mods::metadata_for(&self.state.game_path, name)
                .map(|(_, _, _, repo)| repo)
                .unwrap_or_default();
        }
        if !repo.trim().is_empty() {
            self.ensure_hollow_online_readme(name.to_string(), repo, cx);
        }
    }

    /// 本地 README 的图片准备：
    /// - 相对路径图片直接从 Mod 文件夹复制到图片缓存，配合同一缓存键渲染；
    /// - http(s) 图片交给后台下载，完成后通知界面刷新。
    fn prepare_hollow_local_readme_images(
        &mut self,
        name: &str,
        markdown: &str,
        readme_dir: &Path,
        cx: &mut Context<Self>,
    ) {
        let targets = art::doc_image_targets_for_download(markdown);
        if targets.is_empty() {
            return;
        }
        let mod_dir = mods::mod_path(&self.state.game_path, name)
            .filter(|path| path.is_dir())
            .unwrap_or_else(|| readme_dir.to_path_buf());
        let mut remote_targets: Vec<String> = Vec::new();
        for target in targets {
            let trimmed = target.trim();
            let cleaned = trimmed
                .trim_start_matches('<')
                .trim_end_matches('>')
                .trim();
            if cleaned.starts_with("http://") || cleaned.starts_with("https://") {
                if !art::doc_image_file("", &target).is_file() {
                    remote_targets.push(target);
                }
                continue;
            }
            let rel = cleaned.trim_start_matches("./").replace('\\', "/");
            let rel_decoded = rel.replace("%20", " ");
            let mut candidates = vec![readme_dir.join(&rel_decoded), mod_dir.join(&rel_decoded)];
            if rel_decoded.starts_with('/') {
                candidates.insert(0, PathBuf::from(rel_decoded.trim_start_matches('/')));
            }
            if let Some(source) = candidates.iter().find(|path| path.is_file()) {
                if let Ok(bytes) = std::fs::read(source) {
                    if !bytes.is_empty() {
                        let dest = art::doc_image_file("", &target);
                        if let Some(parent) = dest.parent() {
                            let _ = std::fs::create_dir_all(parent);
                        }
                        let _ = std::fs::write(&dest, bytes);
                    }
                }
            }
        }
        if remote_targets.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            for target in remote_targets {
                let download = cx
                    .background_executor()
                    .spawn(async move { art::ensure_doc_image("local", &target) });
                let _ = download.await;
                let _ = this.update(cx, |_, cx| cx.notify());
            }
        })
        .detach();
    }

    fn hollow_local_readme_body(&self, name: &str) -> String {
        let local = self
            .hollow_local_readmes
            .get(name)
            .filter(|text| !text.trim().is_empty());
        if let Some(Ok((online, _))) = self.hollow_online_readmes.get(name) {
            if !online.trim().is_empty()
                && local.map_or(true, |text| online.chars().count() > text.chars().count())
            {
                return online.clone();
            }
        }
        local.cloned().unwrap_or_default()
    }

    /// 本地详情一键翻译（两款游戏共用）：译文/原文切换，译文按缓存键保存。
    pub fn toggle_local_detail_translate(
        &mut self,
        cache_key: String,
        body: String,
        target: DetailTarget,
        cx: &mut Context<Self>,
    ) {
        if self.local_detail_translating.as_deref() == Some(cache_key.as_str()) {
            return;
        }
        self.local_detail_translate_failed.remove(&cache_key);
        if self.local_detail_showing_translated.as_deref() == Some(cache_key.as_str())
            && self.local_detail_translations.contains_key(&cache_key)
        {
            self.local_detail_showing_translated = None;
            cx.notify();
            return;
        }
        if self.local_detail_translations.contains_key(&cache_key) {
            self.local_detail_showing_translated = Some(cache_key);
            cx.notify();
            return;
        }
        if body.trim().is_empty() {
            return;
        }
        self.local_detail_translating = Some(cache_key.clone());
        let seq = self.local_detail_translate_seq.wrapping_add(1);
        self.local_detail_translate_seq = seq;
        cx.notify();
        let exec = cx.background_executor().clone();
        let task = exec.spawn(async move { crate::backend::translate::translate_markdown_cached(&body) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.local_detail_translate_seq != seq {
                    return;
                }
                this.local_detail_translating = None;
                let still_same = this.state.detail_target.as_ref() == Some(&target);
                let mut error = None;
                if still_same {
                    match result {
                        Ok(text) => {
                            this.local_detail_translations
                                .insert(cache_key.clone(), text);
                            this.local_detail_showing_translated = Some(cache_key.clone());
                        }
                        Err(e) => {
                            this.local_detail_translate_failed.insert(cache_key.clone());
                            error = Some(format!("未能完成翻译：{e}\n请检查网络后重试。"))
                        }
                    }
                }
                if let Some(message) = error {
                    this.state.show_error("翻译失败", message);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 打开空洞骑士本地详情或 README 加载完成时按开关自动翻译。
    pub fn maybe_auto_translate_hollow_local(&mut self, name: &str, cx: &mut Context<Self>) {
        if !self.state.settings.hollow_detail_auto_translate
            || self.local_detail_translating.is_some()
            || !matches!(
                self.state.detail_target.as_ref(),
                Some(DetailTarget::HollowLocal(k)) if k == name
            )
        {
            return;
        }
        let body = self.hollow_local_readme_body(name);
        if body.trim().is_empty() {
            return;
        }
        let cache_key = format!("hk:{name}");
        if self.local_detail_translate_failed.contains(&cache_key) {
            return;
        }
        let already_showing = self.local_detail_showing_translated.as_deref()
            == Some(cache_key.as_str())
            && self.local_detail_translations.contains_key(&cache_key);
        if already_showing {
            return;
        }
        self.toggle_local_detail_translate(
            cache_key,
            body,
            DetailTarget::HollowLocal(name.to_string()),
            cx,
        );
    }

    fn silk_local_readme_body(&self, key: &str) -> String {
        if let Some(text) = self.silk_local_readmes.get(key) {
            if !text.trim().is_empty() {
                return text.clone();
            }
        }
        let Some(record) = self.state.silk.installed.iter().find(|r| r.key == key) else {
            return String::new();
        };
        if !record.readme.trim().is_empty() {
            return record.readme.clone();
        }
        if !record.description.trim().is_empty() {
            return record.description.clone();
        }
        let key_lower = key.to_ascii_lowercase();
        self.state
            .silk
            .mods
            .iter()
            .find(|info| info.key().to_ascii_lowercase() == key_lower)
            .map(|info| info.description.clone())
            .unwrap_or_default()
    }

    /// 打开丝之歌本地详情或 README 加载完成时按开关自动翻译。
    pub fn maybe_auto_translate_silk_local(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.state.settings.silk_detail_auto_translate
            || self.local_detail_translating.is_some()
            || !matches!(
                self.state.detail_target.as_ref(),
                Some(DetailTarget::SilkLocal(k)) if k == key
            )
        {
            return;
        }
        let body = self.silk_local_readme_body(key);
        if body.trim().is_empty() {
            return;
        }
        let cache_key = format!("ss:{key}");
        if self.local_detail_translate_failed.contains(&cache_key) {
            return;
        }
        let already_showing = self.local_detail_showing_translated.as_deref()
            == Some(cache_key.as_str())
            && self.local_detail_translations.contains_key(&cache_key);
        if already_showing {
            return;
        }
        self.toggle_local_detail_translate(
            cache_key,
            body,
            DetailTarget::SilkLocal(key.to_string()),
            cx,
        );
    }

    /// 执行弹窗上确认按钮对应的动作。
    pub fn apply_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.state.dialog.take() else {
            return;
        };
        match dialog.action {
            DialogAction::Dismiss => {}
            DialogAction::DeleteMod(name) => {
                let path = self.state.game_path.clone();
                match crate::backend::mods::remove(&path, &name) {
                    Ok(()) => {
                        self.state.log_warning(format!("已删除 {name}"));
                        self.forget_profile_mods(std::slice::from_ref(&name));
                        self.state.refresh_mods();
                    }
                    Err(e) => self.state.show_error("删除失败", e),
                }
            }
            DialogAction::DeleteMods(names) => {
                let path = self.state.game_path.clone();
                let mut ok = 0;
                let mut errors = Vec::new();
                for name in &names {
                    match crate::backend::mods::remove(&path, name) {
                        Ok(()) => ok += 1,
                        Err(e) => errors.push(format!("{name}：{e}")),
                    }
                }
                self.state.log_warning(format!("已删除 {ok} 个 Mod"));
                for error in errors {
                    self.state.log_error(error);
                }
                self.forget_profile_mods(&names);
                self.state.refresh_mods();
            }
            DialogAction::DeleteProfiles(names) => self.delete_hollow_profiles(&names, cx),
            DialogAction::UninstallSilkMods(keys) => {
                let path = self.state.silksong_game_path.clone();
                let mut ok = 0;
                let mut errors = Vec::new();
                for key in &keys {
                    if !self.state.silk.installed.iter().any(|r| &r.key == key) {
                        continue;
                    }
                    match thunderstore::uninstall(&path, key) {
                        Ok(()) => ok += 1,
                        Err(e) => errors.push(format!("{key}：{e}")),
                    }
                }
                self.state.refresh();
                self.state.silk.local_selected.clear();
                self.state.silk.local_anchor = None;
                self.state.silk.installed_selected = None;
                self.state.log_warning(format!("已卸载 {ok} 个插件"));
                for error in errors {
                    self.state.log_error(error);
                }
            }
            DialogAction::Logout => {
                self.logout_quark(cx);
                self.state.login_open = false;
            }
            DialogAction::ShowQr(_) => {}
            DialogAction::CheckUpdate => {}
            DialogAction::UseDetectedDir { game, path } => match game {
                Game::Hollow => self.state.set_game_path(&path),
                Game::Silksong => self.state.set_silksong_game_path(&path),
            },
            DialogAction::OpenUrl(url) => {
                if let Err(e) = launch::open_url_direct(&url) {
                    self.state.log_error(format!("打开链接失败：{e}"));
                    self.show_toast(format!("打开链接失败：{e}"), cx);
                }
            }
            DialogAction::DeleteNote { game_path, name } => {
                match crate::backend::mods::write_note_data(
                    &game_path,
                    &name,
                    &crate::backend::mods::ModNote::default(),
                ) {
                    Ok(()) => {
                        self.state.log_warning(format!("已删除笔记：{name}"));
                        self.show_toast("笔记已删除", cx);
                    }
                    Err(e) => self.state.show_error("删除笔记失败", e),
                }
            }
        }
        cx.notify();
    }

    // ==================== 布局 ====================

    fn shell(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        // 抽屉参与布局、横向挤压列表；但页面宽度只按侧栏后的完整内容区算，
        // 这样打开抽屉不会切换 compact / padding，纵向位置保持不变。
        let drawer_open = self.state.detail_target.is_some();
        if !drawer_open {
            self.detail_scroll_target = None;
            self.detail_scroll = ScrollHandle::default();
            self.detail_scroll_bounds = ScrollHandle::default();
            self.note_drawer_open = false;
        }
        let page_width = (f32::from(window.viewport_size().width) - SIDEBAR_W).max(0.);
        self.detail_viewport_h = f32::from(window.viewport_size().height);
        // 打开的插件占用整个内容区成为独立页面，而不是覆盖在插件中心上的弹窗。
        let plugin_page_open =
            self.state.active_plugin.is_some() && self.state.plugin_view.is_some();
        let body = if plugin_page_open {
            self.plugin_page_view(page_width, cx).into_any_element()
        } else if self.state.is_silksong() {
            match self.state.page {
                Page::Home => self.silk_home_view(cx).into_any_element(),
                Page::Local => self.silk_local_view(page_width, cx).into_any_element(),
                Page::Online => self.silk_online_view(cx).into_any_element(),
                Page::Plugins => self.plugins_view(cx).into_any_element(),
            }
        } else {
            match self.state.page {
                Page::Home => self.home_view(cx).into_any_element(),
                Page::Local => self.local_view(page_width, cx).into_any_element(),
                Page::Online => self.online_view(cx).into_any_element(),
                Page::Plugins => self.plugins_view(cx).into_any_element(),
            }
        };

        // 日志坞放在「侧栏 + 中间页」这个整体的下方，左边缘贴到软件最左侧；
        // 右侧详情抽屉作为一列参与布局，只改变左半边的水平宽度。
        div()
            .flex()
            .flex_row()
            .size_full()
            .min_h(px(0.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.))
                    .min_h(px(0.))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_1()
                            .min_h(px(0.))
                            .child(self.sidebar(cx))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .min_h(px(0.))
                                    .child(self.header(cx))
                                    .child(
                                        div()
                                            .relative()
                                            .flex_1()
                                            .min_h(px(0.))
                                            .overflow_hidden()
                                            .child(body),
                                    ),
                            ),
                    )
                    .child(self.log_dock(cx)),
            )
            .when(drawer_open, |d| d.child(self.detail_drawer(cx)))
    }

    /// 所有页面共用的底部日志坞：可折叠、可清空。
    fn log_dock(&mut self, cx: &mut Context<Self>) -> Div {
        let open = self.state.log_open;
        let total = self.state.log.len();
        let warnings = self
            .state
            .log
            .iter()
            .filter(|line| matches!(line.level, LogLevel::Warning | LogLevel::Error))
            .count();
        let summary = if total == 0 {
            "本次会话：暂无日志".to_string()
        } else {
            format!("本次会话：{total} 条 · {warnings} 条警告")
        };
        // 新日志到达时滚到底部；用户手动往上翻看历史时不会被打断
        if total != self.log_scroll_len {
            self.log_scroll_len = total;
            if open {
                self.log_scroll.scroll_to_bottom();
            }
        }
        let scroll_handle = self.log_scroll.clone();
        let log_text = self
            .state
            .log
            .iter()
            .map(|line| {
                let level = match line.level {
                    LogLevel::Success => "成功",
                    LogLevel::Warning => "警告",
                    LogLevel::Error => "错误",
                    LogLevel::Info => "系统",
                };
                format!("{} {} {}", line.time, level, line.text)
            })
            .collect::<Vec<_>>()
            .join("\n");

        let log_lines = self
            .state
            .log
            .iter()
            .map(|line| {
                let (label, color, tag_bg) = match line.level {
                    LogLevel::Success => ("成功", SUCCESS, SUCCESS_SOFT),
                    LogLevel::Warning => ("警告", WARNING, WARNING_SOFT),
                    LogLevel::Error => ("错误", DANGER, DANGER_SOFT),
                    LogLevel::Info => ("系统", TEXT_MUTED, RAISED),
                };
                LogLineData {
                    display: format!("{} {} {}", line.time, label, line.text),
                    time_len: line.time.len(),
                    label_len: label.len(),
                    text_len: line.text.len(),
                    color,
                    tag_bg,
                }
            })
            .collect::<Vec<_>>();
        self.log_view.update(cx, |view, _| view.set_lines(log_lines));

        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .bg(rgb(BG_SOFT))
            .border_t_1()
            .border_color(rgb(BORDER))
            .rounded_b(px(R_LG))
            .overflow_hidden()
            .when(open, |d| d.h(px(152.)))
            .when(!open, |d| d.h(px(32.)))
            .child(
                row()
                    .h(px(30.))
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(8.))
                    .px(px(12.))
                    .overflow_hidden()
                    .child(icon("file", 13., ACCENT))
                    .child(
                        div()
                            .text_size(px(FS_SM))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(TEXT))
                            .child("日志"),
                    )
                    .child(faint(summary))
                    .child(div().flex_1())
                    .child(
                        btn_log("一键复制", "copy")
                            .id("btn-copy-log")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(log_text.clone()));
                                this.show_toast("日志已一键复制", cx);
                            })),
                    )
                    .child(
                        btn_log("清空", "trash")
                            .id("btn-clear-log")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.log.clear();
                                cx.notify();
                            })),
                    )
                    .child(
                        btn_log(
                            if open { "收起" } else { "展开" },
                            if open { "chevron-down" } else { "chevron-up" },
                        )
                            .id("btn-log-toggle")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.log_open = !this.state.log_open;
                                cx.notify();
                            })),
                    ),
            )
            .when(open, |d| {
                d.child(
                    div()
                        .id("log-dock-scroll")
                        .flex_1()
                        .min_h(px(0.))
                        .overflow_y_scroll()
                        .track_scroll(&scroll_handle)
                        .child(self.log_view.clone()),
                )
            })
    }

    fn sidebar(&mut self, cx: &mut Context<Self>) -> Div {
        let game = self.state.game.unwrap_or(Game::Hollow);
        let target_game = if game == Game::Silksong {
            Game::Hollow
        } else {
            Game::Silksong
        };
        let is_silk = self.state.is_silksong();
        let version_ok = if is_silk {
            !self.state.silksong_game_path.is_empty()
        } else {
            self.state.version.ok
        };
        let version_text = if is_silk {
            if version_ok { "BepInEx" } else { "未选择游戏" }.to_string()
        } else if version_ok {
            short_version(&self.state.version.version)
        } else if self.state.game_path.is_empty() {
            "未选择游戏".to_string()
        } else {
            "版本未通过校验".to_string()
        };
        // 侧边栏对两款游戏使用完全相同的结构；这里只替换必须变化的文字。
        let subtitle = if is_silk {
            version_text.clone()
        } else {
            format!("Modding API · {version_text}")
        };
        // 与本地页「全部 / 已启用 …」用同一口径：只数当前方案名下的 Mod，
        // 否则切到空方案后侧边栏还显示总数，和右侧列表对不上。
        let mods_count = if is_silk {
            self.state.silk.installed.len()
        } else {
            self.state.profile_local_mods().len()
        };
        let online_count = if is_silk {
            self.state.silk.mods.len()
        } else {
            self.state.online.mods.len()
        };
        // 插件中心：只数当前游戏可用的在线插件（与插件中心卡片同一筛选口径）。
        let plugins_online_count = self
            .state
            .plugin_catalog
            .iter()
            .filter(|entry| entry.matches_game(if is_silk { "ss" } else { "hk" }))
            .count();

        // 方案是「当前上下文」（新装 Mod 归到哪个方案），和当前游戏同级：
        // 常驻在侧边栏底部，任何页面都能看到并一键打开管理弹窗；两款游戏共用。
        let profile_entry = Some(self.profile_entry(cx));

        let mut nav = col().gap(px(3.)).px(px(8.));
        for page in Page::all() {
            let active = self.state.page == page;
            let icon_name = match page {
                Page::Home => "sliders",
                Page::Local => "box",
                Page::Online => "cloud",
                Page::Plugins => "grid",
            };
            let mut item = nav_item(icon_name, page.title(), active)
                .id(("nav", page as usize))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.state.notice_open = false;
                    if page == Page::Local {
                        // 丝之歌的「本地模组」来自 BepInEx 插件目录，不扫空洞骑士的 Mods。
                        if this.state.is_silksong() {
                            this.state.refresh();
                        } else {
                            this.state.refresh_mods();
                        }
                    }
                    if page == Page::Plugins {
                        this.state.refresh_plugins();
                    }
                    if page == Page::Online && this.state.is_silksong() {
                        // 用户在文件夹里增删 Mod 后，回到在线页也要及时更新“已安装”标记。
                        this.state.refresh_silk_installed();
                        this.ensure_silk_list(cx);
                        this.ensure_silk_detail(cx);
                    } else if page == Page::Online
                        && this.state.online.mods.is_empty()
                        && !this.state.online.loading
                    {
                        this.fetch_online(cx);
                    }
                    this.state.close_dropdowns();
                    this.state.close_detail();
                    if this.state.active_plugin.is_some() || this.state.plugin_view.is_some() {
                        this.close_plugin(cx);
                    }
                    this.state.page = page;
                    crate::backend::applog::trace(format!("切换页面：{}", page.title()));
                    if page == Page::Local {
                        this.focus_local_list(window);
                    }
                    if page == Page::Local && this.state.is_silksong() {
                        if this.state.silk.installed_selected.is_none() {
                            this.state.silk.installed_selected =
                                this.state.silk.installed.first().map(|r| r.key.clone());
                        }
                        this.ensure_silk_local_readme(cx);
                    }
                    cx.notify();
                }));
            let count = if page == Page::Local {
                mods_count
            } else if page == Page::Online {
                online_count
            } else if page == Page::Plugins {
                plugins_online_count
            } else {
                0
            };
            if count > 0 {
                item = item
                    .child(div().flex_1())
                    .child(badge(count.to_string(), TEXT_MUTED, RAISED));
            }
            nav = nav.child(item);
        }

        col()
            .w(px(SIDEBAR_W))
            .h_full()
            .flex_shrink_0()
            .bg(rgb(SIDEBAR))
            .border_r_1()
            .border_color(rgb(BORDER))
            // 当前游戏：封面 + 状态 + 切换
            .child(
                div().p(px(10.)).child(
                    col()
                        .gap(px(8.))
                        .p(px(8.))
                        .rounded(px(R_LG))
                        .bg(rgb(PANEL))
                        .border_1()
                        .border_color(rgb(BORDER))
                        // 封面本身就是游戏切换按钮：常驻提示胶囊 + 悬停描边。
                        .child(
                            div()
                                .id("btn-game-switch")
                                .group("game-switch-card")
                                .relative()
                                .w_full()
                                .cursor_pointer()
                                .on_click(cx.listener(
                                    |this, event: &gpui::ClickEvent, window, cx| {
                                        this.switch_game(event.position(), window, cx)
                                    },
                                ))
                                // 封面 + 下方通长条，作为整体由外层大圆角矩形包裹。
                                .child(cover(
                                    if game == Game::Silksong {
                                        art::SILKSONG_APPID
                                    } else {
                                        art::HOLLOW_APPID
                                    },
                                    88.,
                                    true,
                                ))
                                .child(
                                    row()
                                        .w_full()
                                        .h(px(26.))
                                        .gap(px(5.))
                                        .items_center()
                                        .justify_center()
                                        .rounded_b(px(R_LG))
                                        .bg(rgb(ACCENT))
                                        .child(icon("swap", 12., 0xFFFFFF))
                                        .child(
                                            div()
                                                .text_size(px(FS_XS))
                                                .font_weight(FontWeight::NORMAL)
                                                .text_color(rgb(0xFFFFFF))
                                                .child(format!("切换为{}", target_game.short_cn())),
                                        ),
                                )
                                // 描边单独做一层绝对定位覆盖：不占布局空间，圆角与内容完全贴合，
                                // 避免 border 挤占 1px 后左侧出现缝/偏移。
                                .child(
                                    div()
                                        .absolute()
                                        .top(px(0.))
                                        .left(px(0.))
                                        .right(px(0.))
                                        .bottom(px(0.))
                                        .rounded(px(R_LG))
                                        .border_1()
                                        .border_color(rgb(BORDER))
                                        .group_hover("game-switch-card", |s| {
                                            s.border_color(rgb(ACCENT))
                                        }),
                                ),
                        )
                        .child(
                            col()
                                .gap(px(1.))
                                .child(
                                    row()
                                        .gap(px(6.))
                                        .child(
                                            div()
                                                .text_size(px(FS_BASE))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(TEXT))
                                                .child(game.name()),
                                        )
                                        .child(div().flex_1())
                                        .child(if version_ok { ok_dot() } else { dot(DANGER) }),
                                )
                                .child(faint(subtitle.clone())),
                        )
                        .child({
                            // 空洞骑士没装 API 时，点 Mod 按钮就在原位装并显示进度条。
                            // 先算进度条，避免和下面的按钮闭包争用 cx。
                            let api_progress = if !is_silk && self.state.api_installing {
                                Some(self.api_progress_view(cx))
                            } else {
                                None
                            };
                            // 两款游戏共用同一个按钮构造函数：鲜艳渐变大按钮，文案/图标/尺寸完全一致。
                            let launch_button = |label: &'static str,
                                                 vanilla: bool,
                                                 id: &'static str| {
                                btn_vivid(label, "play", vanilla)
                                    .id(id)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.launch_game(vanilla, cx);
                                    }))
                            };
                            let mod_control = if let Some(progress) = api_progress {
                                progress
                            } else {
                                launch_button(
                                    "开始Mod版游戏",
                                    false,
                                    "btn-launch",
                                )
                                .into_any_element()
                            };
                            col()
                                .gap(px(8.))
                                .child(mod_control)
                                .child(launch_button(
                                    "开始原版游戏",
                                    true,
                                    "btn-launch-vanilla",
                                ))
                        })
                ),
            )
            .child(nav)
            .child(div().flex_1())
            .when_some(profile_entry, |bar, entry| bar.child(entry))
    }

    /// 左下角方案入口的展示数据：(方案名, Mod 数, 是否已应用)。
    ///
    /// 不再有常规加载模式：有方案时始终展示「已应用」的那一套方案；
    /// 进入管理器前的极短空窗期也按默认方案名展示。
    fn profile_entry_summary(state: &AppState) -> (String, usize, bool) {
        if let Some(profile) = state.applied_hollow_profile() {
            // 已应用方案就是当前联接指向，数它自己的独立目录。
            let count = state.profile_mod_count(&profile.name);
            return (profile.name.clone(), count, true);
        }
        let profile = state
            .current_hollow_profile()
            .or_else(|| state.hollow_profiles.first());
        let name = profile
            .map(|p| p.name.clone())
            .unwrap_or_else(|| profiles::DEFAULT_PROFILE_NAME.to_string());
        let count = state.profile_mod_count(&name);
        (name, count, false)
    }

    /// 左下角方案入口的丝之歌展示数据：(方案名, 插件数, 是否已应用)。
    fn silk_profile_entry_summary(state: &AppState) -> (String, usize, bool) {
        if let Some(profile) = state.applied_silk_profile() {
            let count = state.silk_profile_mod_count(&profile.name);
            return (profile.name.clone(), count, true);
        }
        let profile = state
            .current_silk_profile()
            .or_else(|| state.silk_profiles.first());
        let name = profile
            .map(|p| p.name.clone())
            .unwrap_or_else(|| profiles::DEFAULT_PROFILE_NAME.to_string());
        let count = state.silk_profile_mod_count(&name);
        (name, count, false)
    }

    /// 侧边栏底部的「模组预设方案」入口：整块可点，标题在按钮内，
    /// 下方一行小字显示已应用的方案名，右侧圆点表示是否已应用。
    fn profile_entry(&mut self, cx: &mut Context<Self>) -> Div {
        let (name, _mods, is_applied) = if self.state.is_silksong() {
            Self::silk_profile_entry_summary(&self.state)
        } else {
            Self::profile_entry_summary(&self.state)
        };
        let open = self.state.profile_modal_open;

        col()
            .p(px(10.))
            .border_t_1()
            .border_color(rgb(BORDER))
            .gap(px(8.))
            .child(
                div()
                    .id("btn-profile-entry")
                    .group("profile-entry")
                    .w_full()
                    .h(px(58.))
                    .px(px(12.))
                    .gap(px(10.))
                    .flex()
                    .items_center()
                    .rounded(px(10.))
                    .cursor_pointer()
                    .when(open, |d| {
                        d.bg(rgb(ACCENT_SOFT))
                            .border_1()
                            .border_color(rgb(BORDER_STRONG))
                    })
                    .when(!open, |d| {
                        d.bg(linear_gradient(
                            180.,
                            linear_color_stop(rgb(PANEL_HOVER), 0.),
                            linear_color_stop(rgb(PANEL), 1.),
                        ))
                        .border_1()
                        .border_color(rgb(BORDER))
                        .hover(|s| {
                            s.bg(rgb(PANEL_HOVER))
                                .border_color(rgb(ACCENT))
                                .shadow(vec![BoxShadow {
                                    color: gpui::rgba(0x00000047).into(),
                                    offset: gpui::point(px(0.), px(4.)),
                                    blur_radius: px(14.),
                                    spread_radius: px(0.),
                                }])
                        })
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state.close_dropdowns();
                        this.profile_selected.clear();
                        this.profile_hovered = None;
                        this.profile_hover_pos = None;
                        this.state.profile_modal_open = true;
                        this.profile_edit_error = None;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .size(px(40.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(10.))
                            .bg(linear_gradient(
                                140.,
                                linear_color_stop(rgb(ACCENT_SOFT), 0.),
                                linear_color_stop(rgb(VIOLET_SOFT), 1.),
                            ))
                            .border_1()
                            .border_color(rgb(BORDER_STRONG))
                            .group_hover("profile-entry", |s| s.border_color(rgb(ACCENT)))
                            .child(icon("layers", 22., ACCENT_HOVER)),
                    )
                    .child(
                        col()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(3.))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(TEXT))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child("模组预设方案"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(rgb(if is_applied { TEXT_FAINT } else { WARNING }))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(name),
                            ),
                    )
                    .child(if is_applied { ok_dot() } else { dot(WARNING) })
                    .child(
                        icon("chevron", 14., TEXT_FAINT)
                            .group_hover("profile-entry", |s| s.text_color(rgb(ACCENT_HOVER))),
                    ),
            )
    }

    /// API 安装进度条，直接占「开始Mod版游戏」按钮的位置。
    /// 装完或取消后状态复位，按钮自动恢复，不需要额外的设置入口。
    fn api_progress_view(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let pct = self
            .state
            .api_progress
            .map(|(done, total)| {
                if total > 0 {
                    (done as f64 / total as f64 * 100.0).round() as u32
                } else {
                    0
                }
            })
            .unwrap_or(0)
            .min(100);
        let ratio = (pct.max(3) as f32) / 100.0;
        let paused = self
            .state
            .api_control
            .as_ref()
            .map_or(false, |control| control.is_paused());

        div()
            .relative()
            .h(px(42.))
            .w_full()
            .rounded(px(R_LG))
            .bg(rgb(ACCENT_SOFT))
            .border_1()
            .border_color(rgb(ACCENT))
            .overflow_hidden()
            // 进度从左到右填满整个按钮。
            .child(
                div()
                    .absolute()
                    .inset(px(0.))
                    // 左端跟着按钮圆角裁切，右端进度边缘保持直角；满了才补右圆角。
                    .rounded_l(px(R_LG))
                    .when(pct >= 100, |d| d.rounded_r(px(R_LG)))
                    .w(gpui::relative(ratio))
                    .bg(linear_gradient(
                        90.,
                        linear_color_stop(rgb(ACCENT_DEEP), 0.),
                        linear_color_stop(rgb(VIOLET), 1.),
                    ))
                    .opacity(0.42),
            )
            .child(
                row()
                    .absolute()
                    .inset(px(0.))
                    .px(px(8.))
                    .gap(px(4.))
                    .child(icon("download", 13., 0xFFFFFF))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(FS_SM))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(0xFFFFFF))
                            .child("下载API..."),
                    )
                    .child(
                        div()
                            .text_size(px(FS_XS))
                            .text_color(rgba(0xFFFFFFB3))
                            .child(format!("{pct}%")),
                    )
                    .child(
                        api_round_button(if paused { "play" } else { "pause" })
                            .id("api-pause")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_api_pause(cx);
                            })),
                    )
                    .child(
                        api_round_button("close")
                            .id("api-cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_api(cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    fn header(&mut self, cx: &mut Context<Self>) -> Div {
        let page = self.state.page;
        let icon_name = match page {
            Page::Home => "sliders",
            Page::Local => "box",
            Page::Online => "cloud",
            Page::Plugins => "grid",
        };
        // 插件页面打开时，顶栏只显示当前插件名称；简介显示在插件详情页内，避免被顶栏宽度截断。
        let plugin_page = if self.state.active_plugin.is_some() && self.state.plugin_view.is_some() {
            self.state.active_plugin.clone()
        } else {
            None
        };
        let header_title = plugin_page
            .as_ref()
            .map(|p| p.info.name.clone())
            .unwrap_or_else(|| page.title().to_string());
        let header_subtitle = if self.state.is_silksong() {
            match page {
                Page::Home => "游戏路径与 BepInEx",
                Page::Local => "管理已安装到 BepInEx 的 Mod",
                Page::Online => "从 Thunderstore 挑选 BepInEx Mod",
                Page::Plugins => "更多插件与工具即将上线",
            }
            .to_string()
        } else {
            page.subtitle().to_string()
        };
        let has_unread_notice = self.state.has_unread_notice();
        let logged = self.state.settings.quark_logged_in;
        let account = self
            .state
            .quark_account
            .clone()
            .unwrap_or_else(|| "夸克账号".to_string());
        let account_label = if logged {
            format!("{account}  ▾")
        } else {
            "登录夸克".to_string()
        };

        row()
            .h(px(HEADER_H))
            .flex_shrink_0()
            .px(px(18.))
            .gap(px(10.))
            .bg(rgb(BG_SOFT))
            .border_b_1()
            .border_color(rgb(BORDER))
            // 左区可收缩裁剪：抽屉展开变窄时优先裁掉副标题/贴士，
            // 不把右侧操作按钮挤出可视范围（否则「赞赏支持」会被详情抽屉盖住）。
            .child(
                row()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(10.))
                    .overflow_hidden()
                    .child(icon(icon_name, 17., ACCENT))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(FS_LG))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT))
                            .child(header_title),
                    )
                    // 在线模组页不再显示标题旁的小字；本地页的右键贴士已移到选中后的底栏；
                    // 插件页的简介在详情页正文顶部单独显示，不挤在顶栏标题右侧。
                    .when(page != Page::Online && plugin_page.is_none(), |d| {
                        if page == Page::Local {
                            d
                        } else {
                            d.child(div().w(px(1.)).h(px(15.)).flex_shrink_0().bg(rgb(BORDER)))
                                .child(faint(header_subtitle))
                        }
                    }),
            )
            // 右区固定不收缩：窄宽度下顶栏按钮「更新/通知/赞赏/分享/账号」仍完整可见。
            .child(
                row()
                    .flex_shrink_0()
                    .gap(px(0.))
                    .child(
                        btn_header_link("更新", "refresh", self.header_hover == Some("update"))
                            .id("btn-update")
                            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                let next = if *hovered {
                                    Some("update")
                                } else if this.header_hover == Some("update") {
                                    None
                                } else {
                                    this.header_hover
                                };
                                if this.header_hover != next {
                                    this.header_hover = next;
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.check_update(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .relative()
                            .child(
                                btn_header_link("通知", "bell", self.header_hover == Some("notice"))
                                    .id("btn-notice")
                                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                        let next = if *hovered {
                                    Some("notice")
                                } else if this.header_hover == Some("notice") {
                                    None
                                } else {
                                    this.header_hover
                                };
                                        if this.header_hover != next {
                                            this.header_hover = next;
                                            cx.notify();
                                        }
                                    }))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let opening = !this.state.notice_open;
                                        this.state.close_dropdowns();
                                        this.state.notice_open = opening;
                                        if opening {
                                            this.state.mark_notices_read();
                                            this.refresh_notices(cx);
                                        }
                                        cx.notify();
                                    })),
                            )
                            .when(has_unread_notice, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .top(px(5.))
                                        .right(px(7.))
                                        .size(px(7.))
                                        .rounded_full()
                                        .bg(rgb(DANGER))
                                        .border_1()
                                        .border_color(rgb(BG_SOFT)),
                                )
                            }),
                    )
                    .child(
                        btn_header_link("赞赏", "coin", self.header_hover == Some("reward"))
                            .id("btn-reward")
                            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                let next = if *hovered {
                                    Some("reward")
                                } else if this.header_hover == Some("reward") {
                                    None
                                } else {
                                    this.header_hover
                                };
                                if this.header_hover != next {
                                    this.header_hover = next;
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_reward_image(cx);
                                cx.notify();
                            })),
                    )
                    // 「联系我」在分享之前，文案与 QQ 文档链接直接内置在软件里。
                    .child(
                        btn_header_link("联系我", "link", self.header_hover == Some("contact"))
                            .id("btn-contact")
                            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                let next = if *hovered {
                                    Some("contact")
                                } else if this.header_hover == Some("contact") {
                                    None
                                } else {
                                    this.header_hover
                                };
                                if this.header_hover != next {
                                    this.header_hover = next;
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let id = this.state.next_dialog_id();
                                this.state.dialog = Some(Dialog {
                                    id,
                                    title: "联系我".to_string(),
                                    body: CONTACT_TEXT.to_string(),
                                    danger: false,
                                    confirm_label: Some(CONTACT_BUTTON.to_string()),
                                    action: DialogAction::OpenUrl(CONTACT_URL.to_string()),
                                    choices: Vec::new(),
                                });
                                cx.notify();
                            })),
                    )
                    // 分享固定放在顶栏最后（账号入口默认隐藏时它就是最右一个按钮）。
                    .child(
                        btn_header_link("分享", "share", self.header_hover == Some("share"))
                            .id("btn-share")
                            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                let next = if *hovered {
                                    Some("share")
                                } else if this.header_hover == Some("share") {
                                    None
                                } else {
                                    this.header_hover
                                };
                                if this.header_hover != next {
                                    this.header_hover = next;
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let text = refs::load().share_text();
                                crate::backend::applog::trace(format!("分享按钮：复制文案 {text}"));
                                cx.write_to_clipboard(ClipboardItem::new_string(text));
                                let id = this.state.next_dialog_id();
                                this.state.dialog = Some(Dialog {
                                    id,
                                    title: "分享文案已复制".to_string(),
                                    body: "已复制到剪贴板，快分享给好友吧！让更多小伙伴一起愉快地折腾 Mod～".to_string(),
                                    danger: false,
                                    confirm_label: None,
                                    action: DialogAction::Dismiss,
                                    choices: Vec::new(),
                                });
                                cx.notify();
                            })),
                    )
            .child(div().w(px(1.)).h(px(15.)).bg(rgb(BORDER)))
            .child(if QUARK_LOGIN_UI_ENABLED {
                row()
                    .id("hdr-account")
                    .gap(px(6.))
                    .h(px(28.))
                    .px(px(10.))
                    .rounded_full()
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(if logged { rgb(BORDER) } else { rgb(BORDER_STRONG) })
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(PANEL_HOVER)))
                    .child(icon("user", 13., if logged { SUCCESS } else { TEXT_FAINT }))
                    .child(
                        div()
                            .text_size(px(FS_XS))
                            .text_color(rgb(if logged { TEXT } else { TEXT_MUTED }))
                            .child(account_label),
                    )
                    .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                        if logged {
                            let pos = event.position();
                            this.state.dropdown_origin = Some(gpui::point(
                                pos.x - px(96.),
                                pos.y + px(20.),
                            ));
                            this.state.account_open = !this.state.account_open;
                            this.state.local_sort_open = false;
                            this.state.online_sort_open = false;
                            this.state.online_filter_open = false;
                        } else {
                            this.open_login(cx);
                        }
                        cx.notify();
                    }))
            } else {
                div().id("hdr-account-hidden")
            })
                )
    }

    /// 登录弹窗：步骤说明 + Cookie 输入 + 验证状态。
    fn login_overlay(&mut self, cx: &mut Context<Self>) -> Div {
        if !QUARK_LOGIN_UI_ENABLED || !self.state.login_open {
            return div();
        }
        let status = self.state.login_status.clone();
        let status_row = match &status {
            LoginStatus::Idle => row()
                .gap(px(6.))
                .child(icon("alert", 13., TEXT_FAINT))
                .child(faint("Cookie 只保存在本机 config.json，不会上传到任何服务器。"))
                .into_any_element(),
            LoginStatus::Checking => row()
                .gap(px(6.))
                .child(icon("clock", 13., WARNING))
                .child(
                    div()
                        .text_size(px(FS_XS))
                        .text_color(rgb(WARNING))
                        .child("正在向夸克验证 Cookie…"),
                )
                .into_any_element(),
            LoginStatus::Waiting => row()
                .gap(px(6.))
                .child(icon("external", 13., CYAN))
                .child(
                    div()
                        .text_size(px(FS_XS))
                        .text_color(rgb(CYAN))
                        .child("已打开登录窗口，请用手机夸克 App 扫码；成功后会自动继续"),
                )
                .into_any_element(),
            LoginStatus::Ok(nick) => row()
                .gap(px(6.))
                .child(icon("check", 13., SUCCESS))
                .child(
                    div()
                        .text_size(px(FS_XS))
                        .text_color(rgb(SUCCESS))
                        .child(format!("已验证：{nick}")),
                )
                .child(div().flex_1())
                .child(
                    btn_icon("退出登录", "power", Btn::Danger)
                        .id("btn-login-logout")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.logout_quark(cx);
                            this.state.login_open = false;
                        })),
                )
                .into_any_element(),
            LoginStatus::Err(msg) => row()
                .gap(px(6.))
                .child(icon("alert", 13., DANGER))
                .child(
                    div()
                        .text_size(px(FS_XS))
                        .text_color(rgb(DANGER))
                        .child(msg.clone()),
                )
                .into_any_element(),
        };

        div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x05070CC8))
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .child(
                col()
                    .w(px(540.))
                    .gap(px(14.))
                    .p(px(22.))
                    .rounded(px(R_XL))
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(BORDER_STRONG))
                    .child(
                        row()
                            .gap(px(11.))
                            .child(
                                div()
                                    .size(px(36.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(R_MD))
                                    .bg(rgb(ACCENT_SOFT))
                                    .child(icon("key", 18., ACCENT_HOVER)),
                            )
                            .child(
                                col()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .gap(px(1.))
                                    .child(
                                        div()
                                            .text_size(px(FS_XL))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(TEXT))
                                            .child("登录夸克网盘"),
                                    )
                            ),
                    )
                    .child(divider())
                    // ---------------- 扫码登录 ----------------
                    .child(
                        col()
                            .gap(px(10.))
                            .p(px(14.))
                            .rounded(px(R_LG))
                            .bg(linear_gradient(
                                110.,
                                linear_color_stop(rgb(ACCENT_SOFT), 0.),
                                linear_color_stop(rgb(VIOLET_SOFT), 1.),
                            ))
                            .border_1()
                            .border_color(rgb(0x2A3D63))
                            .child(
                                row()
                                    .gap(px(10.))
                                    .child(
                                        div()
                                            .size(px(32.))
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .rounded(px(R_MD))
                                            .bg(rgb(RAISED))
                                            .child(icon("key", 16., ACCENT_HOVER)),
                                    )
                                    .child(
                                        col()
                                            .flex_1()
                                            .min_w(px(0.))
                                            .gap(px(2.))
                                            .child(
                                                div()
                                                    .text_size(px(FS_BASE))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(rgb(TEXT))
                                                    .child("扫码登录（推荐）"),
                                            )
                                    ),
                            )
                            .child(if self.state.qr_running {
                                row()
                                    .gap(px(8.))
                                    .child(btn_disabled_icon("等待扫码…", "clock").flex_1().id("btn-login-qr"))
                                    .child(
                                        btn_icon("取消", "close", Btn::Ghost)
                                            .id("btn-login-qr-cancel")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.cancel_qr(cx);
                                            })),
                                    )
                                    .into_any_element()
                            } else {
                                btn_icon("打开浏览器扫码登录", "external", Btn::Primary)
                                    .w_full()
                                    .id("btn-login-qr")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.start_qr_login(cx);
                                    }))
                                    .into_any_element()
                            }),
                    )
                    // ---------------- 手动粘贴（兜底） ----------------
                    .child(
                        row()
                            .gap(px(8.))
                            .child(divider().flex_1())
                            .child(faint("也可以手动粘贴 Cookie"))
                            .child(divider().flex_1()),
                    )
                    .child(self.login_step(
                        "1",
                        "在浏览器里登录夸克后按 F12 打开 Console，输入下面这行回车，复制输出：",
                    ))
                    .child(
                        row()
                            .gap(px(8.))
                            .px(px(10.))
                            .h(px(30.))
                            .rounded(px(R_MD))
                            .bg(rgb(BG_SOFT))
                            .border_1()
                            .border_color(rgb(BORDER))
                            .font_family(MONO_FONT)
                            .child(icon("code", 13., CYAN))
                            .child(
                                div()
                                    .text_size(px(FS_SM))
                                    .text_color(rgb(CYAN))
                                    .child("copy(document.cookie)"),
                            ),
                    )
                    .child(self.login_step("2", "把复制到的整段内容粘到下面，点「验证并保存」"))
                    .child(self.login_field.clone())
                    .child(status_row)
                    .child(
                        row()
                            .gap(px(8.))
                            .child(
                                btn_icon("打开夸克登录页", "external", Btn::Subtle)
                                    .id("btn-login-open")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Err(e) = launch::open_url(quark::LOGIN_URL) {
                                            this.state.log_error(e);
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(div().flex_1())
                            .child(
                                btn_icon("取消", "close", Btn::Ghost).id("btn-login-cancel").on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.close_login(cx);
                                    }),
                                ),
                            )
                            .child(
                                btn_icon("验证并保存", "check", Btn::Primary)
                                    .id("btn-login-submit")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.submit_login(cx);
                                    })),
                            ),
                    ),
            )
    }

    fn login_step(&self, index: &'static str, text: &'static str) -> Div {
        row()
            .items_start()
            .gap(px(8.))
            .child(
                div()
                    .size(px(18.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(rgb(RAISED))
                    .text_size(px(FS_XS))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(ACCENT_HOVER))
                    .child(index),
            )
            .child(
                div()
                    .text_size(px(FS_SM))
                    .text_color(rgb(TEXT_MUTED))
                    .child(text),
            )
    }

    /// DLL 插件返回的本地图片路径 → 可渲染图片；同一路径只解码一次。
    pub(crate) fn plugin_cover_asset(&mut self, path: &str) -> Option<Arc<gpui::Image>> {
        if path.is_empty() {
            return None;
        }
        if let Some(image) = self.plugin_covers.get(path) {
            return Some(image.clone());
        }
        let bytes = std::fs::read(path).ok()?;
        let image = Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes));
        self.plugin_covers.insert(path.to_string(), image.clone());
        Some(image)
    }

    /// data URL → 可渲染图片；同一张图片只解码一次，并记下原始宽高。
    pub(crate) fn note_image_asset(&mut self, url: &str) -> Option<Arc<gpui::Image>> {
        if let Some(image) = self.note_image_assets.get(url) {
            return Some(image.clone());
        }
        let (mime, bytes) = mods::parse_image_data_url(url)?;
        let format = ImageFormat::from_mime_type(&mime)?;
        let size = note_image_size_from_bytes(&bytes);
        let image = Arc::new(gpui::Image::from_bytes(format, bytes));
        self.note_image_assets.insert(url.to_string(), image.clone());
        self.note_image_sizes.insert(url.to_string(), size);
        Some(image)
    }

    /// 按图片原始宽高算显示尺寸，只受最大宽高限制，不再拉伸成固定比例。
    pub(crate) fn note_image_display_size(
        &self,
        url: &str,
        max_width: f32,
        max_height: f32,
    ) -> (f32, f32) {
        let (width, height) = self
            .note_image_sizes
            .get(url)
            .copied()
            .unwrap_or((max_width as u32, max_height as u32));
        fit_image_size(width, height, max_width, max_height)
    }

    fn note_image_dimensions(url: &str) -> Option<(u32, u32)> {
        let (_, bytes) = mods::parse_image_data_url(url)?;
        image::load_from_memory(&bytes).ok().map(|image| image.dimensions())
    }

    pub(crate) fn open_note_image_viewer(&mut self, url: String, cx: &mut Context<Self>) {
        let dimensions = Self::note_image_dimensions(&url).unwrap_or((960, 540));
        self.note_viewer_is_reward = false;
        self.note_image_viewer = Some((url, dimensions));
        cx.notify();
    }

    fn close_note_image_viewer(&mut self, cx: &mut Context<Self>) {
        if self.note_image_viewer.take().is_some() {
            cx.notify();
        }
    }

    fn new_note_text_field(
        &self,
        text: &str,
        placeholder: &str,
        cx: &mut Context<Self>,
    ) -> Entity<TextArea> {
        let placeholder = placeholder.to_string();
        let field = cx.new(move |cx| TextArea::new(placeholder, cx));
        field.update(cx, |field, cx| {
            field.set_bare(cx);
            field.set_content(text, cx);
        });
        field
    }

    fn note_image_count(&self) -> usize {
        self.note_image_urls.len()
    }

    /// 分排装载：所有文字拼成一个纯文字输入框，图片集中放到下方列表。
    fn load_note_blocks(&mut self, note: &ModNote, window: &mut Window, cx: &mut Context<Self>) {
        let mut text = String::new();
        let mut images = Vec::new();
        for piece in mods::split_note(note) {
            match piece {
                mods::NotePiece::Text(part) => text.push_str(&part),
                mods::NotePiece::Image(url) => images.push(url),
            }
        }
        for url in &images {
            self.note_image_asset(url);
        }
        let field = self.new_note_text_field(&text, NOTE_EDITOR_PLACEHOLDER, cx);
        let handle = field.read(cx).focus_handle().clone();
        window.focus(&handle);
        self.note_text_field = Some(field);
        self.note_image_urls = images;
    }

    /// 分排保存：纯文字输入框内容 + 集中图片列表。
    fn note_pieces_from_blocks(&self, cx: &App) -> Vec<mods::NotePiece> {
        let mut pieces = Vec::new();
        if let Some(field) = &self.note_text_field {
            let text = field.read(cx).content();
            if !text.trim().is_empty() {
                pieces.push(mods::NotePiece::Text(text));
            }
        }
        for url in &self.note_image_urls {
            pieces.push(mods::NotePiece::Image(url.clone()));
        }
        pieces
    }

    /// 剪贴板里只有图片路径时，读出图片本身；路径文本不进入输入框。
    fn clipboard_image_url_from_text(text: &str) -> Option<String> {
        let trimmed = text.trim().trim_matches(|c| c == '"' || c == '\'');
        let trimmed = trimmed.strip_prefix("file:///").unwrap_or(trimmed);
        if trimmed.is_empty() || trimmed.contains('\n') || trimmed.contains('\r') {
            return None;
        }
        let path = PathBuf::from(trimmed);
        if !path.is_file() {
            return None;
        }
        let mime = mods::image_mime_for_path(&path)?;
        let bytes = std::fs::read(&path).ok()?;
        if bytes.len() > mods::MAX_NOTE_IMAGE_BYTES {
            return None;
        }
        Some(mods::image_data_url(mime, &bytes))
    }

    /// 添加一张 data URL 图片到当前笔记；分排模式下图片统一追加到图片列表。
    fn add_note_image_url(
        &mut self,
        url: String,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.state.note_editor.is_none() {
            return false;
        }
        if self.note_image_count() >= mods::MAX_NOTE_IMAGES {
            self.state.show_error(
                "图片太多",
                format!("一条笔记最多放 {} 张图片。", mods::MAX_NOTE_IMAGES),
            );
            cx.notify();
            return false;
        }
        let Some((mime, bytes)) = mods::parse_image_data_url(&url) else {
            self.state.show_error("图片无法识别", "只支持 PNG / JPG / WebP / GIF / BMP / TIFF。");
            cx.notify();
            return false;
        };
        if bytes.len() > mods::MAX_NOTE_IMAGE_BYTES {
            self.state.show_error("图片太大", "单张图片不能超过 8 MB。");
            cx.notify();
            return false;
        }
        let Some(format) = ImageFormat::from_mime_type(&mime) else {
            self.state.show_error("图片格式不支持", "只支持 PNG / JPG / WebP / GIF / BMP / TIFF。");
            cx.notify();
            return false;
        };
        let size = note_image_size_from_bytes(&bytes);
        self.note_image_assets
            .insert(url.clone(), Arc::new(gpui::Image::from_bytes(format, bytes)));
        self.note_image_sizes.insert(url.clone(), size);
        self.note_image_urls.push(url);
        cx.notify();
        true
    }

    fn add_note_image_files(
        &mut self,
        paths: &[PathBuf],
        cx: &mut Context<Self>,
    ) {
        let mut errors = Vec::new();
        for path in paths {
            let Some(mime) = mods::image_mime_for_path(path) else {
                errors.push(format!("{}：不支持的图片格式", path.display()));
                continue;
            };
            let bytes = match std::fs::read(path) {
                Ok(bytes) => bytes,
                Err(e) => {
                    errors.push(format!("{}：读取失败（{e}）", path.display()));
                    continue;
                }
            };
            if bytes.len() > mods::MAX_NOTE_IMAGE_BYTES {
                errors.push(format!("{}：超过 8 MB", path.display()));
                continue;
            }
            if self.note_image_count() >= mods::MAX_NOTE_IMAGES {
                errors.push("一条笔记最多放 12 张图片".to_string());
                break;
            }
            self.add_note_image_url(mods::image_data_url(mime, &bytes), cx);
        }
        if !errors.is_empty() {
            self.state.show_error("部分图片没有添加", errors.join("\n"));
        }
        cx.notify();
    }

    /// 全局 Ctrl+V 捕获到的剪贴板图片。返回 true 表示已消费这次粘贴。
    fn paste_note_image(
        &mut self,
        image: &gpui::Image,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.state.note_editor.is_none() {
            return false;
        }
        if self.note_image_count() >= mods::MAX_NOTE_IMAGES {
            self.state.show_error(
                "图片太多",
                format!("一条笔记最多放 {} 张图片。", mods::MAX_NOTE_IMAGES),
            );
            cx.notify();
            return true;
        }
        if image.bytes.len() > mods::MAX_NOTE_IMAGE_BYTES {
            self.state.show_error("图片太大", "单张图片不能超过 8 MB。");
            cx.notify();
            return true;
        }
        let url = mods::image_data_url(image.format.mime_type(), &image.bytes);
        self.add_note_image_url(url, cx)
    }

    /// 原生剪贴板读到的图片 data URL，走同一套大小 / 数量校验。
    fn paste_note_image_url(
        &mut self,
        url: String,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.add_note_image_url(url, cx)
    }

    /// 点 X 删除一张图片；文字输入框完全不受影响。
    fn remove_note_image(&mut self, image_index: usize, cx: &mut Context<Self>) {
        if image_index >= self.note_image_urls.len() {
            return;
        }
        let url = self.note_image_urls.remove(image_index);
        self.note_image_assets.remove(&url);
        self.note_image_sizes.remove(&url);
        cx.notify();
    }

    /// 编辑器级全选：分排后只全选文字输入框，图片不参与选中。
    fn select_all_note_editor(&mut self, cx: &mut Context<Self>) {
        if let Some(field) = &self.note_text_field {
            field.update(cx, |field, cx| field.select_all_text(cx));
        }
    }

    fn pick_note_images(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("选择笔记图片".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                let _ = this.update(cx, |this, cx| this.add_note_image_files(&paths, cx));
            }
        })
        .detach();
    }

    /// 本地 Mod 笔记编辑弹层。HK 与丝之歌共用，按游戏路径 + Mod 名区分装载内容。
    /// 本地 Mod 笔记编辑弹层（HK / 丝之歌共用）：上方纯文字输入框，下方集中放图片。
    fn note_editor_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let Some(editor) = self.state.note_editor.clone() else {
            return div();
        };
        let editor_key = format!("{}\u{1f}{}", editor.game_path, editor.name);
        let fresh = self.note_loaded_key.as_deref() != Some(editor_key.as_str());
        if fresh {
            let initial = ModNote {
                text: editor.initial.clone(),
                images: editor.images.clone(),
            };
            self.load_note_blocks(&initial, window, cx);
            self.note_loaded_key = Some(editor_key);
        }
        // 编辑器打开期间始终保证文字输入框握着焦点：Windows 上普通按键和中文输入
        // 都只发给焦点元素的输入处理器，焦点一丢就会变成「打不进字」。
        if let Some(field) = &self.note_text_field {
            let handle = field.read(cx).focus_handle().clone();
            if !handle.is_focused(window) {
                window.focus(&handle);
            }
        }
        let short_name = truncate_display_width(&editor.name, 26);
        let title = format!("编辑笔记 · {}", short_name);
        let this = cx.entity();

        // 上方：纯文字输入框
        let mut editor_body = div()
            .id("note-editor-scroll")
            .h(px(180.))
            .min_h(px(0.))
            .w_full()
            .overflow_y_scroll()
            .rounded(px(R_MD))
            .bg(rgb(BG))
            .border_1()
            .border_color(rgb(BORDER))
            .p(px(2.))
            .cursor(CursorStyle::IBeam);
        if let Some(field) = &self.note_text_field {
            editor_body = editor_body.child(field.clone());
        }

        // 下方：图片单行横向排列，每张右上角红色圆形 X 删除。
        let mut image_grid = div()
            .w_full()
            .h(px(106.))
            .flex()
            .flex_row()
            .flex_nowrap()
            .items_center()
            .gap(px(8.))
            .px(px(2.))
            .pb(px(8.))
            .id("note-image-grid")
            .track_scroll(&self.note_image_scroll)
            .overflow_x_scroll();
        for (index, url) in self.note_image_urls.clone().into_iter().enumerate() {
            let Some(image) = self.note_image_asset(&url) else {
                continue;
            };
            let open_url = url.clone();
            image_grid = image_grid.child(
                div()
                    .relative()
                    .flex_shrink_0()
                    .w(px(130.))
                    .h(px(90.))
                    .rounded(px(5.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .bg(rgb(BG))
                    .cursor(CursorStyle::PointingHand)
                    .id(("note-open-image", index))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_note_image_viewer(open_url.clone(), cx);
                    }))
                    .child(
                        img(image)
                            .w_full()
                            .h_full()
                            .object_fit(ObjectFit::Contain),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(4.))
                            .right(px(4.))
                            .size(px(20.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(rgb(DANGER))
                            .border_1()
                            .border_color(rgba(0xFFFFFF38))
                            .cursor(CursorStyle::PointingHand)
                            .child(icon("close", 11., 0xFFFFFF))
                            .id(("note-remove-image", index))
                            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.remove_note_image(index, cx);
                            })),
                    ),
            );
        }

        div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x000000AA))
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .can_drop(|value, _, _| value.is::<ExternalPaths>())
            .on_drop(move |paths: &ExternalPaths, _window, cx| {
                let paths = paths.paths().to_vec();
                let _ = this.update(cx, |this, cx| this.add_note_image_files(&paths, cx));
            })
            .child(
                col()
                    .w(px(680.))
                    .h(px(440.))
                    .gap(px(12.))
                    .p(px(20.))
                    .rounded(px(R_XL))
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(BORDER_STRONG))
                    .child(
                        row()
                            .gap(px(9.))
                            .child(note_title_row(&title))
                            .child(div().flex_1())
                            .child(
                                btn_icon("上传图片", "image", Btn::Subtle)
                                    .id("note-upload")
                                    .on_click(cx.listener(|this, _, _window, cx| {
                                        this.pick_note_images(cx);
                                    })),
                            )
                            .child(
                                btn_icon("取消", "close", Btn::Subtle)
                                    .id("note-cancel")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_note_editor(cx);
                                    })),
                            )
                            .child(
                                btn_icon("保存", "save", Btn::Primary)
                                    .id("note-save")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.save_note_editor(cx);
                                    })),
                            ),
                    )
                    .child(divider())
                    .child(editor_body)
                    .child(image_grid),
            )
    }

    /// 笔记图片原图查看器：比编辑弹层更靠后绘制，点空白或 Esc 关闭。
    fn note_image_viewer_overlay(&mut self, cx: &mut Context<Self>) -> Stateful<Div> {
        let Some((url, (width, height))) = self.note_image_viewer.clone() else {
            return div().id("note-image-viewer-none");
        };
        let Some(image) = self.note_image_asset(&url) else {
            return div().id("note-image-viewer-none");
        };
        let reward = self.note_viewer_is_reward;
        // 赞赏码只显示图片本体；笔记原图仍按原来的大图上限展示。
        let (max_width, max_height) = if reward { (380.0, 380.0) } else { (1100.0, 720.0) };
        let scale = (max_width / width.max(1) as f32)
            .min(max_height / height.max(1) as f32)
            .min(1.0);
        let display_width = (width as f32 * scale).max(1.0);
        let display_height = (height as f32 * scale).max(1.0);

        let mut content = col()
            .id("note-image-viewer-content")
            // 图片本体与提示栏内的点击不关闭看图，也不穿透到下层笔记抽屉或 Mod 列表。
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation())
            .gap(px(10.))
            .child(
                img(image)
                    .w(px(display_width))
                    .h(px(display_height))
                    .object_fit(ObjectFit::Contain)
                    .rounded(px(R_SM)),
            );
        if !reward {
            content = content.child(
                row()
                    .gap(px(10.))
                    .items_center()
                    .child(
                        div()
                            .text_size(px(FS_XS))
                            .text_color(rgb(TEXT_FAINT))
                            .child(format!(
                                "原始尺寸 {} × {} · 点击空白处或 Esc 关闭",
                                width, height
                            )),
                    )
                    .child(
                        btn_icon("关闭", "close", Btn::Subtle)
                            .id("note-image-viewer-close")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_note_image_viewer(cx);
                                cx.stop_propagation();
                            })),
                    ),
            );
        }

        // 在 click（mouse up）阶段关闭，避免 mouse down 就移除遮罩导致 mouse up 命中下层 Mod 行，
        // 引起选中项漂移或误关笔记抽屉；关闭看图时保持 note_drawer_open 不变。
        div()
            .id("note-image-viewer-backdrop")
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x000000E6))
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| {
                this.close_note_image_viewer(cx);
                cx.stop_propagation();
            }))
            .child(content)
    }

    /// 显示一条 3 秒后自动消失的轻量提示。
    pub(crate) fn show_toast(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.state.toast = Some(message.into());
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(3))
                .await;
            this.update(cx, |this, cx| {
                this.state.toast = None;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn save_note_editor(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.state.note_editor.clone() else {
            return;
        };
        let pieces = self.note_pieces_from_blocks(&*cx);
        let note = mods::note_from_pieces(&pieces);
        match mods::write_note_data(&editor.game_path, &editor.name, &note) {
            Ok(()) => {
                self.state.log_success(format!("已保存笔记：{}", editor.name));
                self.show_toast("笔记已保存", cx);
                self.state.note_editor = None;
                self.note_loaded_key = None;
                self.note_text_field = None;
                self.note_image_urls.clear();
            }
            Err(e) => self.state.show_error("保存笔记失败", e),
        }
        cx.notify();
    }

    fn cancel_note_editor(&mut self, cx: &mut Context<Self>) {
        self.state.note_editor = None;
        self.note_loaded_key = None;
        self.note_text_field = None;
        self.note_image_urls.clear();
        cx.notify();
    }

    fn doc_overlay(&mut self, cx: &mut Context<Self>) -> Div {
        let Some(doc) = self.state.doc.as_ref() else {
            return div();
        };
        let title = doc.title.clone();
        let loading = doc.loading;
        let error = doc.error.clone();
        let body = doc.body.clone();
        let base_url = doc.base_url.clone();
        let showing_translated = doc.showing_translated;
        let translating = doc.translating;
        let translatable = doc.translatable;

        let content = if loading {
            col()
                .gap(px(8.))
                .p(px(8.))
                .child(muted("正在加载远程文档…"))
                .into_any_element()
        } else if let Some(error) = error {
            col()
                .gap(px(8.))
                .p(px(8.))
                .child(
                    div()
                        .text_size(px(FS_SM))
                        .text_color(rgb(DANGER))
                        .child(error),
                )
                .into_any_element()
        } else {
            markdown_view(&body, &base_url, 764.0, cx).into_any_element()
        };

        div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x000000AA))
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .child(
                col()
                    .w(px(820.))
                    .h(px(640.))
                    .gap(px(12.))
                    .p(px(20.))
                    .rounded(px(R_XL))
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(BORDER_STRONG))
                    .child(
                        row()
                            .gap(px(9.))
                            .child(title_row(&title, false))
                            .child(div().flex_1())
                            .child(if translatable {
                                if translating {
                                    btn_disabled_icon("翻译中…", "sparkle")
                                        .id("doc-translate")
                                        .into_any_element()
                                } else {
                                    btn_icon(
                                        if showing_translated { "显示原文" } else { "一键翻译" },
                                        "sparkle",
                                        Btn::Subtle,
                                    )
                                    .id("doc-translate")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_translate(cx);
                                    }))
                                    .into_any_element()
                                }
                            } else {
                                div().into_any_element()
                            })
                            .child(
                                btn_icon("关闭", "close", Btn::Subtle)
                                    .id("doc-close")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.state.doc = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(divider())
                    .child(
                        div()
                            .id("doc-scroll")
                            .flex_1()
                            .min_h(px(0.))
                            .w_full()
                            .overflow_y_scroll()
                            .child(content),
                    ),
            )
    }

    /// 下拉菜单作为最后绘制的浮层，避免被详情卡 / 虚拟列表盖住。
    fn dropdown_overlay(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let origin = self.state.dropdown_origin.clone()?;
        let mut menu = if self.state.local_sort_open {
            let mut menu = dropdown_panel()
                .id("local-sort-menu")
                .overflow_y_scroll();
            let current = self.state.local_sort;
            for (value, label) in [
                (LocalSort::Name, "名称"),
                (LocalSort::InstalledAt, "安装时间"),
            ] {
                menu = menu.child(
                    dropdown_item(label, current == value)
                        .id(("local-sort-option", value as usize))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.local_sort = value;
                            this.state.close_dropdowns();
                            this.state.local_anchor = None;
                            cx.notify();
                        })),
                );
            }
            menu
        } else if self.state.silk_local_sort_open {
            let mut menu = dropdown_panel()
                .id("silk-local-sort-menu")
                .overflow_y_scroll();
            let current = self.state.silk.local_sort;
            for (value, label) in [
                (LocalSort::Name, "名称"),
                (LocalSort::InstalledAt, "安装时间"),
            ] {
                menu = menu.child(
                    dropdown_item(label, current == value)
                        .id(("silk-local-sort-option", value as usize))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.silk.local_sort = value;
                            this.state.close_dropdowns();
                            this.state.silk.local_anchor = None;
                            cx.notify();
                        })),
                );
            }
            menu
        } else if self.state.online_filter_open {
            // 空洞骑士标签筛选：和丝之歌分类筛选同一套三态结构。
            let tags = self.state.online_tags();
            let included = self.state.online_included_tags.clone();
            let excluded = self.state.online_excluded_tags.clone();
            let mut menu = dropdown_panel()
                .id("online-filter-menu")
                .min_w(px(308.))
                .max_h(px(460.))
                .overflow_hidden();
            let mut content = div()
                .id("online-filter-content")
                .min_h(px(0.))
                .flex_1()
                .overflow_y_scroll()
                .track_scroll(&self.online_filter_scroll)
                .px(px(4.))
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .child(silk_filter_group("标签"));
            for (index, tag) in tags.iter().enumerate() {
                let include_value = tag.clone();
                let exclude_value = tag.clone();
                let checked = included.contains(tag);
                let excluded_now = excluded.contains(tag);
                let group_name = format!("online-filter-tag-{index}");
                content = content.child(
                    div()
                        .w_full()
                        .min_h(px(36.))
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(R_MD))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .text_size(px(FS_BASE))
                        .text_color(rgb(if excluded_now {
                            DANGER
                        } else if checked {
                            TEXT
                        } else {
                            TEXT_MUTED
                        }))
                        .when(checked, |d| d.bg(rgb(SUCCESS_SOFT)))
                        .when(!checked, |d| d.hover(|s| s.bg(rgb(PANEL_HOVER))))
                        .group(group_name.clone())
                        .id(("online-filter-tag", index))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_online_tag_include(include_value.clone(), cx);
                        }))
                        .child(filter_checkbox(checked))
                        .child(div().min_w(px(0.)).flex_1().child(tag.clone()))
                        .child(
                            div()
                                .w(px(24.))
                                .h(px(24.))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(R_MD))
                                .text_size(px(17.))
                                .text_color(rgb(DANGER))
                                .when(excluded_now, |d| d.bg(rgb(DANGER_SOFT)))
                                .opacity(if excluded_now { 1.0 } else { 0.0 })
                                .when(!excluded_now, |d| {
                                    d.group_hover(group_name.clone(), |s| s.opacity(0.55))
                                })
                                .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                                .id(("online-filter-ban", index))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_online_tag_exclude(exclude_value.clone(), cx);
                                    cx.stop_propagation();
                                }))
                                .child("⊘"),
                        ),
                );
            }
            let filter_scroll = self.online_filter_scroll.clone();
            let filter_scrollbar_drag = self.online_filter_scrollbar_drag.clone();
            menu = menu
                .child(
                    div()
                        .id("online-filter-body")
                        .min_h(px(0.))
                        .flex_1()
                        .flex()
                        .flex_row()
                        .gap(px(2.))
                        .child(content)
                        .child(Scrollbar::new(filter_scroll, filter_scrollbar_drag)),
                )
                .child(divider())
                .child(
                    div()
                        .w_full()
                        .h(px(34.))
                        .px(px(12.))
                        .gap(px(6.))
                        .rounded(px(R_MD))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .text_size(px(12.5))
                        .text_color(rgb(TEXT_MUTED))
                        .hover(|s| s.bg(rgb(PANEL_HOVER)).text_color(rgb(TEXT)))
                        .child(icon("trash", 14., TEXT_FAINT))
                        .id("online-filter-clear")
                        .on_click(cx.listener(|this, _, _, cx| this.clear_online_filters(cx)))
                        .child("清除全部筛选"),
                );
            menu
        } else if self.state.online_sort_open {
            let mut menu = dropdown_panel()
                .id("online-sort-menu")
                .overflow_y_scroll();
            let current = self.state.online_sort;
            for (value, label) in OnlineSort::ALL {
                menu = menu.child(
                    dropdown_item(label, current == value)
                        .id(("online-sort-option", value as usize))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.online_sort = value;
                            this.state.close_dropdowns();
                            this.state.online.selected = 0;
                            cx.notify();
                        })),
                );
            }
            menu
        } else if self.state.silk_sort_open {
            let mut menu = dropdown_panel()
                .id("silk-sort-menu")
                .min_w(px(168.))
                .overflow_y_scroll();
            let current = self.state.silk.ordering;
            for (index, (value, label)) in SilkOrdering::ALL.iter().enumerate() {
                let value = *value;
                menu = menu.child(
                    dropdown_item(*label, current == value)
                        .id(("silk-sort-option", index))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_silk_ordering(value, cx);
                        })),
                );
            }
            menu
        } else if self.state.silk_filter_open {
            let sections = self.state.silk.filters.sections.clone();
            // Thunderstore 的分类是按显示名排的；Deprecated 前缀只是标记，不参与排序。
            let mut categories = self.state.silk.filters.categories.clone();
            categories.sort_by(|a, b| {
                let key = |name: &str| {
                    name
                        .strip_prefix("(Deprecated category) ")
                        .unwrap_or(name)
                        .to_ascii_lowercase()
                };
                key(&a.name).cmp(&key(&b.name)).then_with(|| a.name.cmp(&b.name))
            });
            let included = self.state.silk.included_categories.clone();
            let excluded = self.state.silk.excluded_categories.clone();
            let section = self.state.silk.section.clone();
            let deprecated = self.state.silk.deprecated;
            let nsfw = self.state.silk.nsfw;
            let mut menu = dropdown_panel()
                .id("silk-filter-menu")
                .min_w(px(308.))
                .max_h(px(460.))
                .overflow_hidden();
            // 三组内容共享同一个滚动容器，鼠标停在任何一组上都能滚动整张菜单。
            let mut content = div()
                .id("silk-filter-content")
                .min_h(px(0.))
                .flex_1()
                .overflow_y_scroll()
                .track_scroll(&self.silk_filter_scroll)
                .px(px(4.))
                // 滚到菜单边界后不要把滚轮继续传给背后的 Mod 列表。
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation());

            // Sections：Thunderstore 原样是 All / Mods / Modpacks，选中项和文字用绿色。
            content = content.child(silk_filter_group(silk_filter_label("Sections")));
            let all_active = section.is_empty();
            content = content.child(
                div()
                    .w_full()
                    .min_h(px(26.))
                    .px(px(10.))
                    .py(px(4.))
                    .rounded(px(R_SM))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(FS_SM))
                    .text_color(rgb(if all_active { SUCCESS } else { TEXT_MUTED }))
                    .when(all_active, |d| d.bg(rgb(SUCCESS_SOFT)))
                    .when(!all_active, |d| d.hover(|s| s.bg(rgb(PANEL_HOVER))))
                    .child(
                        div()
                            .w(px(16.))
                            .flex_shrink_0()
                            .text_size(px(14.))
                            .text_color(rgb(if all_active { SUCCESS } else { TEXT_FAINT }))
                            .child("●"),
                    )
                    .child(silk_filter_label("All"))
                    .id("silk-filter-section-none")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_silk_section(String::new(), cx);
                    })),
            );
            for (index, section_item) in sections.iter().enumerate() {
                let uuid = section_item.uuid.clone();
                let active = section == uuid;
                content = content.child(
                    div()
                        .w_full()
                        .min_h(px(36.))
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(R_MD))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .text_size(px(FS_BASE))
                        .text_color(rgb(if active { SUCCESS } else { TEXT_MUTED }))
                        .when(active, |d| d.bg(rgb(SUCCESS_SOFT)))
                        .when(!active, |d| d.hover(|s| s.bg(rgb(PANEL_HOVER))))
                        .child(
                            div()
                                .w(px(16.))
                                .flex_shrink_0()
                                .text_size(px(14.))
                                .text_color(rgb(if active { SUCCESS } else { TEXT_FAINT }))
                                .child("●"),
                        )
                        .child(silk_filter_label(&section_item.name))
                        .id(("silk-filter-section", index))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_silk_section(uuid.clone(), cx);
                        })),
                );
            }

            content = content
                .child(divider())
                .child(silk_filter_group(silk_filter_label("Categories")));
            for (index, category) in categories.iter().enumerate() {
                let id = category.id;
                let mark = silk_category_mark(&included, &excluded, id);
                // 左侧复选框只认「包含」；排除是右侧的独立状态，不能勾选这里。
                let checked = mark == SilkCategoryMark::Included;
                let excluded_now = mark == SilkCategoryMark::Excluded;
                let group_name = format!("silk-filter-cat-{id}");
                content = content.child(
                    div()
                        .w_full()
                        .min_h(px(36.))
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(R_MD))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .text_size(px(FS_BASE))
                        .text_color(rgb(match mark {
                            SilkCategoryMark::Excluded => DANGER,
                            SilkCategoryMark::Included => TEXT,
                            SilkCategoryMark::None => TEXT_MUTED,
                        }))
                        .when(checked, |d| d.bg(rgb(SUCCESS_SOFT)))
                        .when(!checked, |d| d.hover(|s| s.bg(rgb(PANEL_HOVER))))
                        .group(group_name.clone())
                        .id(("silk-filter-category", index))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_silk_category_include(id, cx);
                        }))
                        .child(filter_checkbox(checked))
                        .child(
                            div()
                                .min_w(px(0.))
                                .flex_1()
                                .child(silk_filter_label(&category.name)),
                        )
                        .child(
                            div()
                                .w(px(24.))
                                .h(px(24.))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(R_MD))
                                .text_size(px(17.))
                                .text_color(rgb(DANGER))
                                .when(excluded_now, |d| d.bg(rgb(DANGER_SOFT)))
                                .opacity(if excluded_now { 1.0 } else { 0.0 })
                                .when(!excluded_now, |d| {
                                    d.group_hover(group_name.clone(), |s| s.opacity(0.55))
                                })
                                .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                                .id(("silk-filter-ban", index))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_silk_category_exclude(id, cx);
                                    cx.stop_propagation();
                                }))
                                .child("⊘"),
                        ),
                );
            }
            content = content
                .child(divider())
                .child(silk_filter_group(silk_filter_label("Other filters")))
                .child(
                    filter_item(
                        silk_filter_label("Deprecated"),
                        if deprecated {
                            FilterMark::CheckOn
                        } else {
                            FilterMark::None
                        },
                    )
                    .id("silk-filter-deprecated")
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_silk_deprecated(cx))),
                )
                .child(
                    filter_item(
                        silk_filter_label("NSFW"),
                        if nsfw {
                            FilterMark::CheckOn
                        } else {
                            FilterMark::None
                        },
                    )
                    .id("silk-filter-nsfw")
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_silk_nsfw(cx))),
                );
            let filter_scroll = self.silk_filter_scroll.clone();
            let filter_scrollbar_drag = self.silk_filter_scrollbar_drag.clone();
            menu = menu
                .child(
                    div()
                        .id("silk-filter-body")
                        .min_h(px(0.))
                        .flex_1()
                        .flex()
                        .flex_row()
                        .gap(px(2.))
                        .child(content)
                        .child(Scrollbar::new(filter_scroll, filter_scrollbar_drag)),
                )
                .child(divider())
                .child(
                    div()
                        .w_full()
                        .h(px(34.))
                        .px(px(12.))
                        .gap(px(6.))
                        .rounded(px(R_MD))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .text_size(px(12.5))
                        .text_color(rgb(TEXT_MUTED))
                        .hover(|s| s.bg(rgb(PANEL_HOVER)).text_color(rgb(TEXT)))
                        .child(icon("trash", 14., TEXT_FAINT))
                        .id("silk-filter-clear")
                        .on_click(cx.listener(|this, _, _, cx| this.clear_silk_filters(cx)))
                        .child("清除全部筛选"),
                );
            menu
        } else if QUARK_LOGIN_UI_ENABLED && self.state.account_open {
            let mut menu = dropdown_panel()
                .min_w(px(200.))
                .id("account-menu")
                .overflow_y_scroll();
            let account = self
                .state
                .quark_account
                .clone()
                .unwrap_or_else(|| "夸克账号".to_string());
            menu = menu
                .child(
                    div()
                        .w_full()
                        .px(px(10.))
                        .py(px(7.))
                        .text_size(px(FS_XS))
                        .text_color(rgb(TEXT_FAINT))
                        .child(format!("当前账号：{account}")),
                )
                .child(divider())
                .child(
                    dropdown_item("退出登录", false)
                        .id("account-logout")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.close_dropdowns();
                            this.state.dialog = Some(Dialog {
                                id: this.state.next_dialog_id(),
                                title: "退出夸克账号".to_string(),
                                body: "退出后会清空本机保存的 Cookie，在线安装需要重新登录。".to_string(),
                                danger: true,
                                confirm_label: Some("退出登录".to_string()),
                                action: DialogAction::Logout,
                                choices: Vec::new(),
                            });
                            cx.notify();
                        })),
                );
            menu
        } else {
            return None;
        };

        menu = menu
            .left(origin.x)
            .top(origin.y)
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation());

        Some(
            div()
                .absolute()
                .top(px(0.))
                .left(px(0.))
                .size_full()
                .on_any_mouse_down(cx.listener(|this, _, _, cx| {
                    this.state.close_dropdowns();
                    // 关键：遮罩吃掉这一次按下，事件不能再漏给底下的元素，
                    // 否则「再点一下收起」会立刻被当成又一次打开。
                    cx.stop_propagation();
                    cx.notify();
                }))
                .child(menu)
                .into_any_element(),
        )
    }

    /// 通知中心弹窗：顶栏按钮下方右对齐的 380px 浮层，点外部关闭。
    fn notice_overlay(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.state.notice_open {
            return None;
        }
        let notices = self.state.notices.clone();
        let read = self.state.notices_read.clone();
        let expanded = self.state.notice_expanded.clone();
        let meta = if notices.is_empty() {
            "暂无公告".to_string()
        } else {
            format!("共 {} 条 · 点击标题展开", notices.len())
        };

        let mut body_list = col()
            .id("notice-scroll")
            .max_h(px(360.))
            .overflow_y_scroll()
            .p(px(8.))
            .gap(px(6.));
        if notices.is_empty() {
            body_list = body_list.child(
                div()
                    .py(px(18.))
                    .flex()
                    .justify_center()
                    .text_size(px(FS_SM))
                    .text_color(rgb(TEXT_MUTED))
                    .child("暂无通知"),
            );
        }
        for (index, notice) in notices.into_iter().enumerate() {
            let unread = !read.contains(&notice.id);
            let is_expanded = expanded.contains(&notice.id);
            let toggle_id = notice.id.clone();
            let mut head = row().gap(px(7.));
            if unread {
                head = head.child(
                    div()
                        .size(px(6.))
                        .rounded_full()
                        .bg(rgb(DANGER))
                        .flex_shrink_0(),
                );
            }
            if notice.pinned {
                head = head.child(
                    div()
                        .flex_shrink_0()
                        .px(px(5.))
                        .py(px(1.))
                        .rounded_full()
                        .bg(rgb(WARNING_SOFT))
                        .border_1()
                        .border_color(rgb(0x5A4620))
                        .text_size(px(10.))
                        .text_color(rgb(WARNING))
                        .child("置顶"),
                );
            }
            head = head
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(TEXT))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(notice.title.clone()),
                )
                .when(!notice.date.is_empty(), |r| {
                    r.child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.))
                            .text_color(rgb(TEXT_FAINT))
                            .child(notice.date.clone()),
                    )
                })
                .child(icon(
                    if is_expanded { "chevron-up" } else { "chevron-down" },
                    12.,
                    TEXT_FAINT,
                ));
            let mut row_card = col()
                .gap(px(6.))
                .p(px(10.))
                .rounded(px(6.))
                .when(unread, |d| {
                    d.bg(rgb(ACCENT_SOFT)).border_1().border_color(rgb(ACCENT))
                })
                .when(!unread, |d| {
                    d.bg(rgb(PANEL)).border_1().border_color(rgb(BORDER))
                })
                .child(
                    div()
                        .id(("notice-head", index))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.state.notice_expanded.contains(&toggle_id) {
                                this.state.notice_expanded.remove(&toggle_id);
                            } else {
                                this.state.notice_expanded.insert(toggle_id.clone());
                            }
                            cx.notify();
                        }))
                        .child(head),
                );
            if is_expanded && !notice.body.trim().is_empty() {
                row_card = row_card.child(notice_markdown_view(&notice.body));
            }
            body_list = body_list.child(row_card);
        }

        let popover = col()
            .w(px(380.))
            .rounded(px(10.))
            .bg(rgb(RAISED))
            .border_1()
            .border_color(rgb(BORDER_STRONG))
            .overflow_hidden()
            .shadow(vec![BoxShadow {
                color: gpui::rgba(0x00000066).into(),
                offset: gpui::point(px(0.), px(12.)),
                blur_radius: px(30.),
                spread_radius: px(0.),
            }])
            .child(
                row()
                    .flex_shrink_0()
                    .gap(px(8.))
                    .px(px(12.))
                    .py(px(10.))
                    .bg(rgb(PANEL))
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(icon("bell", 14., ACCENT))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT))
                            .child("通知中心"),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.))
                            .text_color(rgb(TEXT_FAINT))
                            .child(meta),
                    ),
            )
            .child(body_list);

        Some(
            div()
                .absolute()
                .top(px(0.))
                .left(px(0.))
                .size_full()
                .on_any_mouse_down(cx.listener(|this, _, _, cx| {
                    this.state.notice_open = false;
                    cx.stop_propagation();
                    cx.notify();
                }))
                .child(
                    div()
                        .absolute()
                        .top(px(HEADER_H + 6.))
                        .right(px(18.))
                        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                        .child(popover),
                )
                .into_any_element(),
        )
    }

    /// 方案管理弹窗：卡片网格三列单选高亮，编辑 / 删除 / 应用按钮直接显示在选中的卡片上。
    fn profile_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let is_silk = self.state.is_silksong();
        let profiles = if is_silk {
            self.state.silk_profiles.clone()
        } else {
            self.state.hollow_profiles.clone()
        };
        let applied = if is_silk {
            self.state.silk_applied_profile.trim().to_string()
        } else {
            self.state.hollow_applied_profile.trim().to_string()
        };
        let scroll = self.profile_scroll.clone();
        let drag = self.profile_scrollbar_drag.clone();
        // 选中集合只保留还存在的方案（单选，最多一张）。
        let selected: Vec<String> = self
            .profile_selected
            .iter()
            .filter(|name| profiles.iter().any(|p| &p.name == *name))
            .cloned()
            .collect();
        // 悬停说明浮层只针对当前还在列表里且未选中的方案（选中卡显示按钮，不弹说明）。
        let hovered_name: Option<String> = self
            .profile_hovered
            .clone()
            .filter(|name| profiles.iter().any(|p| &p.name == name) && !selected.contains(name));
        let hovered_desc: Option<String> = hovered_name
            .as_ref()
            .and_then(|name| profiles.iter().find(|p| &p.name == name))
            .map(|p| p.description.trim().to_string())
            .filter(|desc| !desc.is_empty());
        let hovered_pos = self.profile_hover_pos;

        // 底部独立操作栏只在选中方案后出现；同时只选中一张卡片，未选中时整条栏隐藏。
        let can_delete = profiles.len() > 1;
        let action_bar = selected
            .first()
            .cloned()
            .map(|name| self.profile_action_bar(&name, can_delete, &applied, cx));

        // 三列网格按行排列：卡片固定 288×148，任何状态都不改变行高与卡片位置。
        let mut cards = Vec::with_capacity(profiles.len());
        for (index, profile) in profiles.into_iter().enumerate() {
            let is_selected = selected.contains(&profile.name);
            cards.push(
                self.profile_card(profile, index, is_selected, &applied, cx)
                    .into_any_element(),
            );
        }
        let card_count = cards.len();
        let slot_count = card_count + 1; // 末尾一张「新建方案」虚位卡
        let row_count = slot_count.div_ceil(PROFILE_CARD_COLS);

        let new_card = self.profile_new_card(cx).into_any_element();
        let mut cards_iter = cards.into_iter();
        let mut new_card = Some(new_card);
        let mut grid = div()
            .relative()
            .flex()
            .flex_col()
            .gap(px(PROFILE_CARD_GAP))
            .w_full();
        for row_ix in 0..row_count {
            let mut row_div = div()
                .relative()
                .w_full()
                .flex()
                .gap(px(PROFILE_CARD_GAP))
                .items_start();
            for col in 0..PROFILE_CARD_COLS {
                let index = row_ix * PROFILE_CARD_COLS + col;
                if index >= slot_count {
                    break;
                }
                let element = if index == card_count {
                    new_card
                        .take()
                        .unwrap_or_else(|| div().into_any_element())
                } else {
                    cards_iter
                        .next()
                        .unwrap_or_else(|| div().into_any_element())
                };
                row_div = row_div.child(
                    div()
                        .w(px(PROFILE_CARD_WIDTH))
                        .h(px(PROFILE_CARD_HEIGHT))
                        .flex_shrink_0()
                        .child(element),
                );
            }
            grid = grid.child(row_div);
        }

        // 自定义滚动条浮在右缘 10px 上（不占布局），内容必须自己留出 16px 的槽。
        grid = grid.pr(px(SCROLL_GUTTER));

        // 悬停说明浮层：跟随鼠标右下偏移 16px，贴近视口边缘时自动翻转，空说明不显示。
        let tooltip = hovered_desc.and_then(|desc| {
            let pos = hovered_pos?;
            let viewport = window.viewport_size();
            let vw = f32::from(viewport.width);
            let vh = f32::from(viewport.height);
            let pad = 12.;
            let gap = 16.;
            let max_w = 320.;
            // 按 12px 字号估算浮层尺寸（中文约 12px/字），用于边缘翻转避让。
            let mut longest = 0usize;
            let mut lines = 0usize;
            for line in desc.lines() {
                let chars = line.chars().count();
                longest = longest.max(chars);
                lines += chars.div_ceil(24).max(1);
            }
            let est_w = ((longest as f32 * 12.) + 26.).min(max_w);
            let est_h = (lines.max(1) as f32 * 19.2) + 22.;
            let mx = f32::from(pos.x);
            let my = f32::from(pos.y);
            let mut x = mx + gap;
            if x + est_w + pad > vw {
                x = mx - gap - est_w;
            }
            x = x.max(pad).min((vw - est_w - pad).max(pad));
            let mut y = my + gap;
            if y + est_h + pad > vh {
                y = my - gap - est_h;
            }
            y = y.max(pad).min((vh - est_h - pad).max(pad));
            Some(
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .max_w(px(max_w))
                    .px(px(12.))
                    .py(px(10.))
                    .rounded(px(R_LG))
                    .bg(rgb(RAISED))
                    .border_1()
                    .border_color(rgb(BORDER_STRONG))
                    .text_size(px(FS_SM))
                    .line_height(px(19.2))
                    .text_color(rgb(TEXT))
                    .whitespace_normal()
                    .child(desc)
                    .shadow(vec![BoxShadow {
                        color: gpui::rgba(0x73000000).into(),
                        offset: gpui::point(px(0.), px(8.)),
                        blur_radius: px(24.),
                        spread_radius: px(0.),
                    }]),
            )
        });

        let mut overlay = div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x000000AA))
            .on_any_mouse_down(cx.listener(|this, _, _, cx| {
                this.close_profile_modal(cx);
            }))
            .child(
                col()
                    .w(px(960.))
                    .h(px(640.))
                    .gap(px(12.))
                    .p(px(18.))
                    .rounded(px(R_XL))
                    // 面板用页面底色，卡片用 card() 的 PANEL，和设置页「背景 + 卡片」的关系一致。
                    .bg(rgb(BG))
                    .border_1()
                    .border_color(rgb(BORDER_STRONG))
                    .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                    .child(
                        row()
                            .gap(px(9.))
                            .child(icon("layers", 18., ACCENT))
                            .child(
                                div()
                                    .text_size(px(FS_LG))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(TEXT))
                                    .child("模组预设方案"),
                            )
                            .child(
                                div()
                                    .text_size(px(FS_XS))
                                    .text_color(rgb(TEXT_FAINT))
                                    .child("点卡片选中 · 再点一次取消"),
                            )
                            .child(div().flex_1())
                            .child(
                                btn_icon("导入分享码", "download", Btn::Subtle)
                                    .id("btn-profile-import-share")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.open_profile_share_import(window, cx);
                                    })),
                            )
                            .child(
                                icon_button("close", TEXT_MUTED)
                                    .id("btn-profile-close")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_profile_modal(cx);
                                    })),
                            ),
                    )
                    .child(divider())
                    .child(
                        row()
                            .flex_1()
                            .min_h(px(0.))
                            .gap(px(2.))
                            .child(
                                div()
                                    .id("profile-scroll")
                                    .flex_1()
                                    .min_w(px(0.))
                                    .h_full()
                                    .overflow_y_scroll()
                                    .track_scroll(&scroll)
                                    .child(grid),
                            )
                            .child(Scrollbar::new(scroll, drag)),
                    )
                    .when_some(action_bar, |panel, bar| panel.child(bar)),
            );
        if let Some(tip) = tooltip {
            overlay = overlay.child(tip);
        }
        overlay
    }

    /// 一张方案卡上的 Mod 总数：直接数该方案自己的独立目录。
    fn profile_mod_total(&self, profile_name: &str) -> usize {
        if self.state.is_silksong() {
            self.state.silk_profile_mod_count(profile_name)
        } else {
            self.state.profile_mod_count(profile_name)
        }
    }

    /// 统计行：照参考网页 `.mods` 样式（12px 灰字 + 加粗亮色数字）。
    fn profile_stat_row(mods_total: usize) -> Div {
        let number = |value: String| {
            div()
                .text_size(px(12.))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(PROFILE_CARD_TEXT))
                .child(value)
        };
        let label = |text: &'static str| {
            div()
                .text_size(px(12.))
                .text_color(rgb(PROFILE_CARD_MUTED))
                .child(text)
        };
        let emoji = |text: &'static str| div().text_size(px(13.)).child(text);
        row()
            .mt(px(4.))
            .h(px(18.))
            .flex_shrink_0()
            .gap(px(5.))
            .child(emoji("📦"))
            .child(number(mods_total.to_string()))
            .child(label("个 mod"))
    }

    /// 一张方案卡：紧凑三列布局（288×148），照参考网页 `.base` 样式
    /// （#171a21 底、#2a2f3a 细边、16px 圆角、16px 内边距；丝之歌主题映射为
    /// #211216 / #341b21 等莓果红棕令牌），标题放大到 18px。
    /// 使用中 = 右上角渐变「使用中」斜带（按主题切换配色）；选中 = 基础 1px 描边转为主色，
    /// 具体操作（编辑 / 复制 / 导出分享码 / 删除 / 应用）统一放在弹窗底部的独立操作栏。
    fn profile_card(
        &mut self,
        profile: profiles::Profile,
        index: usize,
        selected: bool,
        applied: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_applied = !applied.is_empty() && profile.name == applied;
        let name = profile.name.clone();
        let desc = profile.description.trim().to_string();
        let mods_total = self.profile_mod_total(&profile.name);
        let select_name = name.clone();
        let hover_name = name.clone();
        let leave_name = name.clone();
        // 卡片高度固定：选中只改变描边高亮，不改变卡片与网格尺寸。
        let card_height = PROFILE_CARD_HEIGHT;

        div()
            .id(("profile-card", index))
            .relative()
            .flex()
            .flex_col()
            .w(px(PROFILE_CARD_WIDTH))
            // 固定 148 高：任何状态都不撑高本行，说明全文在悬停浮层里显示。
            .h(px(card_height))
            .p(px(16.))
            .rounded(px(16.))
            .overflow_hidden()
            .cursor_pointer()
            .bg(rgb(PROFILE_CARD_BG))
            .border_1()
            // 选中 = 基础 1px 描边转为主色，不再加粗。
            .border_color(rgb(if selected { ACCENT } else { PROFILE_CARD_BORDER }))
            .when(!selected, |d| {
                d.hover(|s| s.border_color(rgb(PROFILE_CARD_BORDER_HOVER)))
            })
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if !*hovered && this.profile_hovered.as_deref() == Some(leave_name.as_str()) {
                    this.profile_hovered = None;
                    this.profile_hover_pos = None;
                    cx.notify();
                }
            }))
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                this.profile_hovered = Some(hover_name.clone());
                this.profile_hover_pos = Some(event.position);
                cx.notify();
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.toggle_profile_selection(&select_name, cx);
            }))
            .child(
                row()
                    .h(px(28.))
                    .flex_shrink_0()
                    .when(is_applied, |d| d.pr(px(76.)))
                    .child(
                        div()
                            .id(("profile-name", index))
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(18.))
                            .line_height(px(28.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(PROFILE_CARD_TEXT))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(name),
                    ),
            )
            // 说明始终展示（选中 / 未选中都有），固定两行，超出用省略号；完整说明在悬停浮层里显示。
            .child(
                div()
                    .id(("profile-desc", index))
                    .mt(px(4.))
                    .w_full()
                    .flex_shrink_0()
                    // 说明行距放宽到 22px，两行文字更松快。
                    .line_height(px(22.))
                    .overflow_hidden()
                    .text_size(px(13.))
                    .text_color(rgb(if desc.is_empty() { TEXT_FAINT } else { PROFILE_CARD_MUTED }))
                    .h(px(44.))
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(if desc.is_empty() {
                        "未填写说明".to_string()
                    } else {
                        desc
                    }),
            )
            // 弹性占位：把底部统计行压到卡片最下方。
            .child(div().flex_1().min_h(px(0.)))
            .child(Self::profile_stat_row(mods_total))
            .when(is_applied, |d| {
                d.child(
                    img(if current_theme_is_silk() {
                        "art/profile-ribbon-ss.png"
                    } else {
                        "art/profile-ribbon.png"
                    })
                    .absolute()
                    .top(px(0.))
                    .right(px(0.))
                    .w(px(180.))
                    .h(px(80.)),
                )
            })
    }

    /// 模组预设方案的编辑弹窗：点选中卡片上的「编辑」按钮后弹出，输入名称与说明。
    /// 新建也复用这个弹窗（editor.is_new() 时标题改为「新建」）。
    fn profile_edit_modal(&mut self, cx: &mut Context<Self>) -> Div {
        let is_new = self
            .profile_editor
            .as_ref()
            .map(|e| e.is_new())
            .unwrap_or(false);
        let heading = if is_new { "新建模组预设方案" } else { "编辑模组预设方案" };
        let error = self.profile_edit_error.clone();
        let name_field = self.profile_name_field.clone();
        let desc_field = self.profile_desc_field.clone();
        let desc_chars = desc_field.read(cx).content().chars().count();
        let remaining = PROFILE_DESC_MAX_CHARS.saturating_sub(desc_chars);
        let over_limit = desc_chars > PROFILE_DESC_MAX_CHARS;

        div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x000000AA))
            // 点遮罩取消编辑，回到卡片网格。
            .on_any_mouse_down(cx.listener(|this, _, _, cx| {
                this.cancel_profile_edit(cx);
            }))
            .child(
                col()
                    .w(px(440.))
                    .gap(px(14.))
                    .p(px(20.))
                    .rounded(px(R_XL))
                    .bg(rgb(BG))
                    .border_1()
                    .border_color(rgb(BORDER_STRONG))
                    // 点弹窗内部不冒泡到遮罩，避免误关。
                    .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                    .child(
                        row()
                            .gap(px(9.))
                            .child(icon("layers", 18., ACCENT))
                            .child(
                                div()
                                    .text_size(px(FS_LG))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(TEXT))
                                    .child(heading),
                            )
                            .child(div().flex_1())
                            .child(
                                icon_button("close", TEXT_MUTED)
                                    .id("btn-profile-edit-close")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_profile_edit(cx);
                                    })),
                            ),
                    )
                    .child(divider())
                    .child(
                        col()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(FS_SM))
                                    .text_color(rgb(TEXT_MUTED))
                                    .child("名称"),
                            )
                            .child(div().flex().items_center().child(name_field)),
                    )
                    .child(
                        col()
                            .w_full()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(FS_SM))
                                    .text_color(rgb(TEXT_MUTED))
                                    .child(format!(
                                        "说明（可选，{PROFILE_DESC_MAX_CHARS} 字以内）"
                                    )),
                            )
                            // 多行大输入框：折行显示全部说明，不再只给单行输入。
                            .child(div().w_full().h(px(200.)).child(desc_field))
                            .child(
                                row().w_full().justify_end().child(
                                    div()
                                        .text_size(px(FS_XS))
                                        .text_color(rgb(if over_limit {
                                            DANGER
                                        } else {
                                            TEXT_FAINT
                                        }))
                                        .child(format!("还能输入 {remaining} 字")),
                                ),
                            ),
                    )
                    .when_some(error, |modal, err| {
                        modal.child(
                            div()
                                .text_size(px(FS_SM))
                                .text_color(rgb(DANGER))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(err),
                        )
                    })
                    .child(
                        row()
                            .gap(px(8.))
                            .justify_end()
                            .child(
                                btn_icon("取消", "close", Btn::Subtle)
                                    .id("btn-profile-cancel")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_profile_edit(cx);
                                    })),
                            )
                            .child(
                                btn_icon("保存", "save", Btn::Primary)
                                    .id("btn-profile-commit")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.commit_profile_edit(cx);
                                    })),
                            ),
                    ),
            )
    }

    /// 网格里的「新建方案」虚位卡，点它等同于新建方案。
    fn profile_new_card(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        card()
            .id("profile-new-card")
            .relative()
            .w(px(PROFILE_CARD_WIDTH))
            .h(px(PROFILE_CARD_HEIGHT))
            .rounded(px(16.))
            .items_center()
            .justify_center()
            .gap(px(6.))
            .cursor_pointer()
            .hover(|s| s.border_color(rgb(BORDER_STRONG)))
            .child(
                div()
                    .size(px(34.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(R_MD))
                    .bg(rgb(ACCENT_SOFT))
                    .border_1()
                    .border_color(rgb(BORDER_STRONG))
                    .child(icon("plus", 18., ACCENT)),
            )
            .child(
                div()
                    .text_size(px(FS_LG))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(TEXT))
                    .child("新建模组预设方案"),
            )
            .child(
                div()
                    .text_size(px(FS_SM))
                    .text_color(rgb(TEXT_MUTED))
                    .child("新建后新装的 Mod 会归到它"),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.begin_profile_new(cx);
                let handle = this.profile_name_field.read(cx).focus_handle().clone();
                window.focus(&handle);
            }))
    }

    /// 弹窗底部的独立操作栏：只有选中方案时才渲染。
    /// 从左到右：当前方案名 + 编辑 / 复制 / 导出分享码，右侧删除 / 应用。
    fn profile_action_bar(
        &mut self,
        name: &str,
        can_delete: bool,
        applied: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let already_applied = !applied.is_empty() && applied == name;
        let edit_name = name.to_string();
        let copy_name = name.to_string();
        let export_name = name.to_string();
        let delete_names = vec![name.to_string()];
        let apply_name = name.to_string();

        let edit_btn = btn_icon("编辑", "edit", Btn::Subtle)
            .id("btn-profile-edit")
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.begin_profile_edit(&edit_name, cx);
                let handle = this.profile_name_field.read(cx).focus_handle().clone();
                window.focus(&handle);
            }));
        let copy_btn = btn_icon("复制", "copy", Btn::Subtle)
            .id("btn-profile-copy")
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.duplicate_profile(&copy_name, cx);
            }));
        let export_btn = btn_icon("导出分享码", "share", Btn::Subtle)
            .id("btn-profile-export-share")
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.open_profile_share_export(&export_name, cx);
            }));
        // 只剩一个方案时禁用删除：至少保留一套方案，不再回到普通模式。
        let delete_btn: AnyElement = if can_delete {
            btn_profile_action("删除", "trash", Btn::Danger)
                .id("btn-profile-delete")
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.confirm_delete_profiles(delete_names.clone(), cx);
                }))
                .into_any_element()
        } else {
            btn_profile_disabled("删除", "trash")
                .id("btn-profile-delete")
                .cursor(CursorStyle::Arrow)
                .into_any_element()
        };
        let apply_btn: AnyElement = if already_applied {
            btn_profile_apply_disabled("已应用", "check")
                .id("btn-profile-apply")
                .into_any_element()
        } else {
            btn_profile_apply("应用", "play")
                .id("btn-profile-apply")
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.apply_hollow_profile(&apply_name, cx);
                }))
                .into_any_element()
        };

        row()
            .id("profile-action-bar")
            .w_full()
            .h(px(56.))
            .flex_shrink_0()
            .items_center()
            .gap(px(10.))
            .px(px(14.))
            .rounded(px(12.))
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .text_size(px(FS_SM))
                    .text_color(rgb(TEXT_MUTED))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(format!("已选方案：{name}")),
            )
            .child(edit_btn)
            .child(copy_btn)
            .child(export_btn)
            .child(delete_btn)
            .child(apply_btn)
    }

    fn close_profile_modal(&mut self, cx: &mut Context<Self>) {
        self.state.profile_modal_open = false;
        self.profile_editor = None;
        self.profile_edit_error = None;
        self.profile_share_mode = None;
        self.profile_share_error = None;
        self.profile_share_code.clear();
        let _ = self.profile_share_field.update(cx, |field, cx| field.clear(cx));
        self.profile_selected.clear();
        self.profile_hovered = None;
        self.profile_hover_pos = None;
        cx.notify();
    }

    // ==================== 方案分享码 ====================

    /// 关闭分享码弹窗，回到方案卡片网格。
    pub fn close_profile_share(&mut self, cx: &mut Context<Self>) {
        self.profile_share_mode = None;
        self.profile_share_error = None;
        self.profile_share_code.clear();
        let _ = self.profile_share_field.update(cx, |field, cx| field.clear(cx));
        cx.notify();
    }

    /// 打开「导入分享码」弹窗：清空输入框并聚焦，等待粘贴。
    pub fn open_profile_share_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.profile_editor = None;
        self.profile_edit_error = None;
        self.profile_share_mode = Some(ProfileShareMode::Import);
        self.profile_share_code.clear();
        self.profile_share_error = None;
        let _ = self.profile_share_field.update(cx, |field, cx| field.clear(cx));
        let handle = self.profile_share_field.read(cx).focus_handle().clone();
        window.focus(&handle);
        cx.notify();
    }

    /// 把某个方案导出成分享码：自动复制到剪贴板，并在弹窗里展示整串文本。
    pub fn open_profile_share_export(&mut self, name: &str, cx: &mut Context<Self>) {
        let is_silk = self.state.is_silksong();
        let found = if is_silk {
            self.state
                .silk_profiles
                .iter()
                .find(|p| p.name == name)
                .cloned()
        } else {
            self.state
                .hollow_profiles
                .iter()
                .find(|p| p.name == name)
                .cloned()
        };
        let Some(profile) = found else {
            self.show_toast("没有找到要导出的方案", cx);
            return;
        };
        let mods = if is_silk {
            self.silk_profile_share_mods(&profile)
        } else {
            self.hollow_profile_share_mods(&profile)
        };
        let game = if is_silk { "ss" } else { "hk" };
        let code = match share_code::encode_share_code(game, &profile.name, &profile.description, &mods) {
            Ok(code) => code,
            Err(e) => {
                self.state.log_error(format!("生成方案分享码失败：{e}"));
                self.show_toast(format!("生成分享码失败：{e}"), cx);
                return;
            }
        };
        self.profile_editor = None;
        self.profile_edit_error = None;
        self.profile_share_mode = Some(ProfileShareMode::Export);
        self.profile_share_code = code.clone();
        self.profile_share_error = None;
        let _ = self
            .profile_share_field
            .update(cx, |field, cx| field.set_content(&code, cx));
        cx.write_to_clipboard(ClipboardItem::new_string(code));
        self.state.log_success(format!(
            "已生成模组预设方案「{}」的分享码（{} 个 Mod），已复制到剪贴板",
            profile.name,
            mods.len()
        ));
        self.show_toast("分享码已复制到剪贴板", cx);
        cx.notify();
    }

    /// 导出弹窗里的「复制分享码」：复制存储的完整文本，不受输入框里误改影响。
    pub fn copy_profile_share_code(&mut self, cx: &mut Context<Self>) {
        if self.profile_share_code.is_empty() {
            self.show_toast("还没有生成分享码", cx);
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(self.profile_share_code.clone()));
        self.show_toast("分享码已复制到剪贴板", cx);
    }

    /// 空洞骑士方案导出的 Mod 列表：当前应用的方案读扫描结果，其他方案扫描它自己的独立目录。
    fn hollow_profile_share_mods(&self, profile: &profiles::Profile) -> Vec<String> {
        let mut names = Vec::new();
        if self.state.hollow_applied_profile == profile.name {
            names.extend(self.state.local_mods.iter().map(|m| m.name.clone()));
        } else if !self.state.game_path.trim().is_empty() {
            let dir = crate::backend::paths::profile_dir(Path::new(&self.state.game_path), &profile.name);
            if dir.exists() {
                names.extend(mods::profile_mod_names(&dir));
            } else {
                names.extend(profile.mods.iter().cloned());
            }
        } else {
            names.extend(profile.mods.iter().cloned());
        }
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        names.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()));
        for name in names {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                continue;
            }
            if seen.insert(crate::state::name_key(trimmed)) {
                out.push(trimmed.to_string());
            }
        }
        out
    }

    /// 丝之歌方案导出的 Mod 列表：读取该方案自己的 BepInEx 安装记录，跳过框架包和手动包，
    /// 只保留能重新从 Thunderstore 安装的在线包（`命名空间/包名`）。
    fn silk_profile_share_mods(&self, profile: &profiles::Profile) -> Vec<String> {
        if self.state.silksong_game_path.trim().is_empty() {
            return Vec::new();
        }
        let dir = crate::backend::paths::silk_profile_dir(
            Path::new(&self.state.silksong_game_path),
            &profile.name,
        );
        if !dir.exists() {
            return Vec::new();
        }
        let dir_text = dir.to_string_lossy().into_owned();
        let mut seen = HashSet::new();
        let mut mods = Vec::new();
        for record in thunderstore::load_installed(&dir_text) {
            if record.framework || thunderstore::is_framework_key(&record.key) {
                continue;
            }
            if record.key.to_ascii_lowercase().starts_with("local-") {
                continue;
            }
            if matches!(record.namespace.trim(), "手动安装" | "本地安装") {
                continue;
            }
            let namespace = record.namespace.trim();
            let name = record.name.trim();
            if namespace.is_empty() || name.is_empty() {
                continue;
            }
            let item = format!("{namespace}/{name}");
            if seen.insert(item.to_lowercase()) {
                mods.push(item);
            }
        }
        mods.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()));
        mods
    }

    fn restore_import_snapshot(
        &mut self,
        is_silk: bool,
        snapshot: (Vec<profiles::Profile>, String, String),
    ) {
        if is_silk {
            self.state.silk_profiles = snapshot.0;
            self.state.silk_current_profile = snapshot.1;
            self.state.silk_applied_profile = snapshot.2;
        } else {
            self.state.hollow_profiles = snapshot.0;
            self.state.hollow_current_profile = snapshot.1;
            self.state.hollow_applied_profile = snapshot.2;
        }
    }

    fn remove_imported_profile_dir(&mut self, is_silk: bool, game_path: &str, name: &str) {
        let _ = if is_silk {
            profile_store::remove_silk_profile_dir(game_path, name)
        } else {
            profile_store::remove_profile_dir(game_path, name)
        };
    }

    /// 粘贴并导入方案分享码：新建方案、应用它，再在后台按列表逐个安装 Mod。
    pub fn commit_profile_share_import(&mut self, cx: &mut Context<Self>) {
        if self.profile_share_mode != Some(ProfileShareMode::Import) {
            return;
        }
        let raw = self.profile_share_field.read(cx).content();
        let shared = match share_code::decode_share_code(&raw) {
            Ok(shared) => shared,
            Err(e) => {
                self.profile_share_error = Some(e);
                cx.notify();
                return;
            }
        };
        let is_silk = self.state.is_silksong();
        let code_is_silk = shared.game == "ss";
        if is_silk != code_is_silk {
            self.profile_share_error = Some(format!(
                "这是《{}》的方案分享码，请先切换到《{}》再导入",
                share_code::game_label(&shared.game),
                share_code::game_label(if is_silk { "ss" } else { "hk" }),
            ));
            cx.notify();
            return;
        }
        if self.share_import_active {
            self.profile_share_error =
                Some("上一份分享码还在安装 Mod，请等安装完成后再导入".to_string());
            cx.notify();
            return;
        }
        if is_silk {
            if self.state.silksong_game_path.trim().is_empty() {
                self.profile_share_error =
                    Some("请先在首页选择《丝之歌》游戏目录，再导入方案分享码".to_string());
                cx.notify();
                return;
            }
        } else if self.state.game_path.trim().is_empty() {
            self.profile_share_error =
                Some("请先在首页选择《空洞骑士》游戏目录，再导入方案分享码".to_string());
            cx.notify();
            return;
        } else if !self.state.version.ok {
            self.profile_share_error = Some(
                "当前《空洞骑士》游戏目录未通过 1.5.78 版本校验，无法导入并安装 Mod".to_string(),
            );
            cx.notify();
            return;
        }
        let game_path = if is_silk {
            self.state.silksong_game_path.clone()
        } else {
            self.state.game_path.clone()
        };
        let (name, first_profile) = {
            let existing = if is_silk {
                &self.state.silk_profiles
            } else {
                &self.state.hollow_profiles
            };
            (
                profiles::unique_profile_name(existing, &shared.name),
                existing.is_empty(),
            )
        };
        let snapshot = if is_silk {
            (
                self.state.silk_profiles.clone(),
                self.state.silk_current_profile.clone(),
                self.state.silk_applied_profile.clone(),
            )
        } else {
            (
                self.state.hollow_profiles.clone(),
                self.state.hollow_current_profile.clone(),
                self.state.hollow_applied_profile.clone(),
            )
        };
        let _watch = WatchPauseGuard::new();
        let dir_result = if is_silk {
            if first_profile {
                profile_store::enter_silk_profile_mode(&game_path, &name)
            } else {
                profile_store::create_silk_profile_dir(&game_path, &name)
            }
        } else if first_profile {
            profile_store::enter_profile_mode(&game_path, &name)
        } else {
            profile_store::create_profile_dir(&game_path, &name)
        };
        if let Err(e) = dir_result {
            self.profile_share_error = Some(format!("创建方案目录失败：{e}"));
            cx.notify();
            return;
        }
        let new_profile = profiles::Profile {
            name: name.clone(),
            description: shared.description.clone(),
            mods: shared.mods.clone(),
        };
        if is_silk {
            self.state.silk_profiles.push(new_profile);
            self.state.silk_current_profile = name.clone();
            self.state.silk_applied_profile = name.clone();
        } else {
            self.state.hollow_profiles.push(new_profile);
            self.state.hollow_current_profile = name.clone();
            self.state.hollow_applied_profile = name.clone();
        }
        if let Err(e) = self.state.save_profiles() {
            self.restore_import_snapshot(is_silk, snapshot);
            if !first_profile {
                self.remove_imported_profile_dir(is_silk, &game_path, &name);
            }
            self.profile_share_error = Some(format!("保存方案失败：{e}"));
            cx.notify();
            return;
        }
        let switch_result = if is_silk {
            profile_store::switch_silk_to(&game_path, &name)
        } else {
            profile_store::switch_to(&game_path, &name)
        };
        if let Err(e) = switch_result {
            self.restore_import_snapshot(is_silk, snapshot);
            let _ = self.state.save_profiles();
            if !first_profile {
                self.remove_imported_profile_dir(is_silk, &game_path, &name);
            }
            self.profile_share_error = Some(format!("切换方案目录失败：{e}"));
            cx.notify();
            return;
        }
        drop(_watch);

        self.close_profile_modal(cx);
        let total = shared.mods.len();
        self.state
            .log_success(format!("已导入模组预设方案「{name}」（{} 个 Mod）", total));
        if is_silk {
            self.state.refresh_silk_installed();
        } else {
            self.state.refresh_mods();
        }
        if total == 0 {
            self.show_toast(format!("已导入方案「{name}」"), cx);
            cx.notify();
            return;
        }
        self.share_import_progress = Some(ShareImportProgress::new(
            name.clone(),
            is_silk,
            &shared.mods,
        ));
        self.share_import_minimized = false;
        self.show_toast(format!("已导入方案「{name}」，正在安装 {total} 个 Mod…"), cx);
        if is_silk {
            self.start_silk_share_install(shared.mods, cx);
        } else {
            self.start_hollow_share_install(shared.mods, cx);
        }
        cx.notify();
    }

    /// 后台按分享码里的 Mod 名逐个走空洞骑士在线安装流程。
    fn start_hollow_share_install(&mut self, mods: Vec<String>, cx: &mut Context<Self>) {
        if mods.is_empty() || self.share_import_active {
            return;
        }
        self.share_import_active = true;
        let game_path = self.state.game_path.clone();
        let catalog = self.state.online.mods.clone();
        let (tx, rx) = mpsc::channel::<ShareInstallEvent>();
        let worker_tx = tx.clone();
        cx.background_executor()
            .spawn(async move {
                let mut all = catalog;
                if all.is_empty() {
                    all = net::load_cached_modlinks().unwrap_or_default();
                }
                if all.is_empty() {
                    let _ = worker_tx
                        .send(ShareInstallEvent::Stage("正在获取在线 Mod 目录…".to_string()));
                    if let Ok(net::ModlinksFetch::Updated {
                        xml,
                        translations,
                        mods,
                        ..
                    }) = net::fetch_modlinks_forced()
                    {
                        net::save_cached_modlinks(&xml, Some(&translations));
                        all = mods;
                    }
                }
                let mut installed = 0usize;
                let mut skipped = Vec::new();
                let mut failed = Vec::new();
                for (index, name) in mods.iter().enumerate() {
                    let key = crate::state::name_key(name);
                    let target = all
                        .iter()
                        .find(|m| crate::state::name_key(&m.name) == key)
                        .cloned();
                    let Some(target) = target else {
                        skipped.push(name.clone());
                        let _ = worker_tx.send(ShareInstallEvent::Skipped {
                            index,
                            label: name.clone(),
                            detail: "不在在线 Mod 目录".to_string(),
                        });
                        continue;
                    };
                    // 用目录里的英文原名（与本地列表、分享码里的名字保持一致），
                    // 不要用 display_name()，否则已导入项会突然变成中文名。
                    let display = target.name.clone();
                    let _ = worker_tx.send(ShareInstallEvent::Start {
                        index,
                        display: display.clone(),
                    });
                    let label = display;
                    let report_tx = worker_tx.clone();
                    let mut report = move |msg: Msg| {
                        if msg.level == crate::backend::MsgLevel::Warning {
                            let _ = report_tx.send(ShareInstallEvent::Msg(msg));
                        }
                    };
                    let progress_tx = worker_tx.clone();
                    let mut last_pct = u32::MAX;
                    let mut progress = move |done: u64, total: u64| {
                        let pct = if total == 0 {
                            0
                        } else {
                            ((done.min(total) as f64 / total as f64) * 100.0).round() as u32
                        };
                        if pct != last_pct {
                            last_pct = pct;
                            let _ = progress_tx.send(ShareInstallEvent::Progress {
                                index,
                                pct: pct.min(100),
                            });
                        }
                    };
                    let control = DownloadControl::default();
                    let result = online_install::install(
                        &game_path,
                        &all,
                        &target,
                        false,
                        &mut report,
                        &mut progress,
                        &control,
                        &mut |_| {},
                    );
                    match result {
                        Ok(done) => {
                            installed += 1;
                            let _ = worker_tx.send(ShareInstallEvent::Done {
                                index,
                                label: format!("{} v{}", done.name, done.version),
                                detail: format!("v{}", done.version),
                                result: Ok(()),
                            });
                        }
                        Err(e) => {
                            failed.push(name.clone());
                            let _ = worker_tx.send(ShareInstallEvent::Done {
                                index,
                                label: label.clone(),
                                detail: e.clone(),
                                result: Err(e),
                            });
                        }
                    }
                }
                let _ = worker_tx.send(ShareInstallEvent::Finished {
                    installed,
                    skipped,
                    failed,
                });
            })
            .detach();
        self.spawn_share_install_receiver(rx, false, cx);
    }

    /// 后台按分享码里的 `命名空间/包名` 逐个走丝之歌 Thunderstore 安装流程。
    fn start_silk_share_install(&mut self, mods: Vec<String>, cx: &mut Context<Self>) {
        if mods.is_empty() || self.share_import_active {
            return;
        }
        self.share_import_active = true;
        let game_path = self.state.silksong_game_path.clone();
        let (tx, rx) = mpsc::channel::<ShareInstallEvent>();
        let worker_tx = tx.clone();
        cx.background_executor()
            .spawn(async move {
                let mut known: HashSet<String> = thunderstore::load_installed(&game_path)
                    .into_iter()
                    .map(|record| record.key.to_ascii_lowercase())
                    .collect();
                let mut installed = 0usize;
                let mut skipped = Vec::new();
                let mut failed = Vec::new();
                for (index, item) in mods.iter().enumerate() {
                    let Some((namespace, name)) = item.split_once('/') else {
                        skipped.push(item.clone());
                        let _ = worker_tx.send(ShareInstallEvent::Skipped {
                            index,
                            label: item.clone(),
                            detail: "格式无效".to_string(),
                        });
                        continue;
                    };
                    let key = format!("{namespace}-{name}").to_ascii_lowercase();
                    if known.contains(&key) {
                        installed += 1;
                        let _ = worker_tx.send(ShareInstallEvent::Skipped {
                            index,
                            label: item.clone(),
                            detail: "已安装，跳过".to_string(),
                        });
                        continue;
                    }
                    let _ = worker_tx.send(ShareInstallEvent::Start {
                        index,
                        display: item.clone(),
                    });
                    let target = thunderstore::ThunderMod {
                        namespace: namespace.to_string(),
                        name: name.to_string(),
                        ..Default::default()
                    };
                    let report_tx = worker_tx.clone();
                    let mut report = move |msg: Msg| {
                        if msg.level == crate::backend::MsgLevel::Warning {
                            let _ = report_tx.send(ShareInstallEvent::Msg(msg));
                        }
                    };
                    let progress_tx = worker_tx.clone();
                    let mut last_pct = u32::MAX;
                    let mut progress = move |done: u64, total: u64| {
                        let pct = if total == 0 {
                            0
                        } else {
                            ((done.min(total) as f64 / total as f64) * 100.0).round() as u32
                        };
                        if pct != last_pct {
                            last_pct = pct;
                            let _ = progress_tx.send(ShareInstallEvent::Progress {
                                index,
                                pct: pct.min(100),
                            });
                        }
                    };
                    let control = DownloadControl::default();
                    let result = thunderstore::install_from_thunderstore(
                        &target,
                        &game_path,
                        &mut report,
                        &mut progress,
                        &control,
                        &mut |_| {},
                    );
                    match result {
                        Ok(record) => {
                            installed += 1;
                            known.insert(key);
                            let _ = worker_tx.send(ShareInstallEvent::Done {
                                index,
                                label: format!("{} v{}", record.name, record.version),
                                detail: format!("v{}", record.version),
                                result: Ok(()),
                            });
                        }
                        Err(e) => {
                            failed.push(item.clone());
                            let _ = worker_tx.send(ShareInstallEvent::Done {
                                index,
                                label: item.clone(),
                                detail: e.clone(),
                                result: Err(e),
                            });
                        }
                    }
                }
                let _ = worker_tx.send(ShareInstallEvent::Finished {
                    installed,
                    skipped,
                    failed,
                });
            })
            .detach();
        self.spawn_share_install_receiver(rx, true, cx);
    }

    /// 接收导入安装的进度事件：写日志、逐个刷新本地列表，结束后弹 toast 汇总。
    fn spawn_share_install_receiver(
        &mut self,
        rx: mpsc::Receiver<ShareInstallEvent>,
        is_silk: bool,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let mut done_ok = 0usize;
            let mut done_failed: Vec<String> = Vec::new();
            let mut closed = false;
            loop {
                let mut events = Vec::new();
                loop {
                    match rx.try_recv() {
                        Ok(event) => events.push(event),
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            closed = true;
                            break;
                        }
                    }
                }
                let finished = events
                    .iter()
                    .any(|event| matches!(event, ShareInstallEvent::Finished { .. }));
                if closed && !finished {
                    events.push(ShareInstallEvent::Finished {
                        installed: done_ok,
                        skipped: Vec::new(),
                        failed: if done_failed.is_empty() {
                            vec!["后台安装任务异常退出".to_string()]
                        } else {
                            done_failed.clone()
                        },
                    });
                }
                if events.is_empty() {
                    if closed {
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(150))
                        .await;
                    continue;
                }
                let applied = this.update(cx, |this, cx| {
                    for event in events {
                        match event {
                            ShareInstallEvent::Stage(text) => {
                                if let Some(progress) = this.share_import_progress.as_mut() {
                                    if !progress.finished {
                                        progress.phase = text.clone();
                                    }
                                }
                                this.state.log_info(text);
                            }
                            ShareInstallEvent::Start { index, display } => {
                                let total = this
                                    .share_import_progress
                                    .as_ref()
                                    .map(|progress| progress.total)
                                    .unwrap_or(0);
                                if let Some(progress) = this.share_import_progress.as_mut() {
                                    if let Some(item) = progress.items.get_mut(index) {
                                        item.name = display.clone();
                                        item.status = ShareImportStatus::Installing;
                                        item.progress_pct = Some(0);
                                        item.detail = None;
                                    }
                                    if !progress.finished {
                                        progress.phase = format!(
                                            "正在安装 {}/{}：{}",
                                            index + 1,
                                            total,
                                            display
                                        );
                                    }
                                }
                                this.state.log_info(format!(
                                    "导入安装 {}/{}：{}",
                                    index + 1,
                                    total,
                                    display
                                ));
                            }
                            ShareInstallEvent::Progress { index, pct } => {
                                if let Some(progress) = this.share_import_progress.as_mut() {
                                    if let Some(item) = progress.items.get_mut(index) {
                                        if item.status == ShareImportStatus::Installing {
                                            item.progress_pct = Some(pct.min(100));
                                        }
                                    }
                                }
                            }
                            ShareInstallEvent::Msg(msg) => this.state.push_msg(msg),
                            ShareInstallEvent::Done {
                                index,
                                label,
                                detail,
                                result,
                            } => match result {
                                Ok(()) => {
                                    done_ok += 1;
                                    if let Some(progress) = this.share_import_progress.as_mut() {
                                        if let Some(item) = progress.items.get_mut(index) {
                                            item.status = ShareImportStatus::Installed;
                                            item.progress_pct = Some(100);
                                            item.detail = Some(detail);
                                        }
                                    }
                                    this.state.log_success(format!("已安装 {label}"));
                                }
                                Err(e) => {
                                    done_failed.push(label.clone());
                                    if let Some(progress) = this.share_import_progress.as_mut() {
                                        if let Some(item) = progress.items.get_mut(index) {
                                            item.status = ShareImportStatus::Failed;
                                            item.progress_pct = None;
                                            item.detail = Some(detail);
                                        }
                                    }
                                    this.state.log_error(format!("安装 {label} 失败：{e}"));
                                }
                            },
                            ShareInstallEvent::Skipped {
                                index,
                                label,
                                detail,
                            } => {
                                if let Some(progress) = this.share_import_progress.as_mut() {
                                    if let Some(item) = progress.items.get_mut(index) {
                                        item.status = ShareImportStatus::Skipped;
                                        item.progress_pct = None;
                                        item.detail = Some(detail.clone());
                                    }
                                }
                                this.state.log_info(format!("跳过 {label}：{detail}"));
                            }
                            ShareInstallEvent::Finished {
                                installed,
                                skipped,
                                failed,
                            } => {
                                this.share_import_active = false;
                                if is_silk {
                                    this.state.refresh_silk_installed();
                                } else {
                                    this.state.refresh_mods();
                                }
                                let total = installed + skipped.len() + failed.len();
                                let summary = if total == 0 {
                                    "方案导入完成：没有需要安装的 Mod".to_string()
                                } else {
                                    let mut text = format!("方案导入完成：成功 {installed} 个");
                                    if !skipped.is_empty() {
                                        text.push_str(&format!(
                                            "，跳过 {} 个（{}）",
                                            skipped.len(),
                                            skipped.join("、")
                                        ));
                                    }
                                    if !failed.is_empty() {
                                        text.push_str(&format!(
                                            "，失败 {} 个（{}）",
                                            failed.len(),
                                            failed.join("、")
                                        ));
                                    }
                                    text
                                };
                                if let Some(progress) = this.share_import_progress.as_mut() {
                                    progress.finished = true;
                                    progress.phase = if failed.is_empty() {
                                        "全部处理完成".to_string()
                                    } else {
                                        format!("安装完成，{} 个失败", failed.len())
                                    };
                                    for item in progress.items.iter_mut() {
                                        match item.status {
                                            ShareImportStatus::Pending => {
                                                item.status = ShareImportStatus::Skipped;
                                                item.detail = Some("未处理".to_string());
                                            }
                                            ShareImportStatus::Installing => {
                                                item.status = ShareImportStatus::Failed;
                                                item.progress_pct = None;
                                                item.detail = Some("安装中断".to_string());
                                            }
                                            _ => {}
                                        }
                                    }
                                }
                                if failed.is_empty() {
                                    this.state.log_success(summary.clone());
                                } else {
                                    this.state.log_error(summary.clone());
                                }
                                this.show_toast(summary, cx);
                            }
                        }
                    }
                    cx.notify();
                });
                if applied.is_err() || finished || closed {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
            }
        })
        .detach();
    }

    /// 关闭导入进度弹窗：安装进行中不允许关闭，结束后才可关闭。
    pub fn close_share_import_progress(&mut self, cx: &mut Context<Self>) {
        if self.share_import_active {
            return;
        }
        self.share_import_progress = None;
        self.share_import_minimized = false;
        cx.notify();
    }

    /// 最小化导入进度弹窗：隐藏遮罩，在右下角显示悬浮进度条，后续可正常操作软件。
    pub fn minimize_share_import_progress(&mut self, cx: &mut Context<Self>) {
        if self.share_import_progress.is_some() {
            self.share_import_minimized = true;
            cx.notify();
        }
    }

    /// 从右下角悬浮进度条恢复完整进度弹窗。
    pub fn restore_share_import_progress(&mut self, cx: &mut Context<Self>) {
        if self.share_import_progress.is_some() {
            self.share_import_minimized = false;
            cx.notify();
        }
    }

    /// 最小化后的右下角悬浮进度条：显示总体进度和当前正在安装的 Mod，点击恢复完整弹窗。
    fn share_import_mini_progress(&mut self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let Some(progress) = self.share_import_progress.clone() else {
            return div().id("share-import-mini-empty");
        };
        let pct = progress.percent();
        let done = progress.done_count();
        let finished = progress.finished;
        let title = if finished {
            "方案导入完成".to_string()
        } else {
            format!("正在导入方案 {done}/{}", progress.total)
        };
        let detail = if finished {
            format!(
                "成功 {} · 跳过 {} · 失败 {}",
                progress.count(ShareImportStatus::Installed),
                progress.count(ShareImportStatus::Skipped),
                progress.count(ShareImportStatus::Failed)
            )
        } else {
            progress.phase.clone()
        };
        let bottom = if self.state.log_open { 152. + 16. } else { 32. + 16. };
        row()
            .id("share-import-mini")
            .absolute()
            .bottom(px(bottom))
            .right(px(20.))
            .w(px(300.))
            .gap(px(10.))
            .items_center()
            .p(px(12.))
            .rounded(px(R_LG))
            .bg(rgb(BG))
            .border_1()
            .border_color(if finished { rgb(SUCCESS) } else { rgb(BORDER_STRONG) })
            .shadow(vec![BoxShadow {
                color: gpui::rgba(0x00000073).into(),
                offset: gpui::point(px(0.), px(8.)),
                blur_radius: px(24.),
                spread_radius: px(0.),
            }])
            .cursor_pointer()
            .hover(|s| s.border_color(rgb(ACCENT)))
            .on_click(cx.listener(|this, _, _, cx| {
                this.restore_share_import_progress(cx);
            }))
            .child(icon(
                if finished { "check" } else { "download" },
                16.,
                if finished { SUCCESS } else { ACCENT },
            ))
            .child(
                col()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(4.))
                    .child(
                        row()
                            .w_full()
                            .gap(px(8.))
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .text_size(px(FS_SM))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(TEXT))
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(title),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(FS_XS))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(ACCENT))
                                    .child(format!("{pct}%")),
                            ),
                    )
                    .child(progress_bar(pct))
                    .child(
                        div()
                            .text_size(px(FS_XS))
                            .text_color(rgb(TEXT_MUTED))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(detail),
                    ),
            )
            .child(icon("chevron-up", 14., TEXT_MUTED))
    }

    /// 分享码导入进度弹窗：显示总 Mod 数、总体进度条，以及每个 Mod 的等待 / 安装中 / 已安装 / 跳过 / 失败状态。
    fn share_import_progress_modal(&mut self, cx: &mut Context<Self>) -> Div {
        let Some(progress) = self.share_import_progress.clone() else {
            return div();
        };
        let pct = progress.percent();
        let done = progress.done_count();
        let installed = progress.count(ShareImportStatus::Installed);
        let skipped = progress.count(ShareImportStatus::Skipped);
        let failed = progress.count(ShareImportStatus::Failed);
        let title = if progress.finished {
            "方案导入完成"
        } else {
            "正在导入方案"
        };
        let game = if progress.is_silk { "丝之歌" } else { "空洞骑士" };
        let subtitle = format!(
            "《{}》方案「{}」 · 共 {} 个 Mod",
            game, progress.profile_name, progress.total
        );
        let phase = if progress.phase.is_empty() {
            "正在准备安装…".to_string()
        } else {
            progress.phase.clone()
        };

        let mut list = col().w_full().gap(px(6.));
        for item in &progress.items {
            let (icon_name, icon_color, row_bg, status_text, status_color) = match item.status {
                ShareImportStatus::Pending => (
                    "clock",
                    TEXT_FAINT,
                    BG_SOFT,
                    "等待安装".to_string(),
                    TEXT_MUTED,
                ),
                ShareImportStatus::Installing => (
                    "refresh",
                    ACCENT,
                    ACCENT_SOFT,
                    match item.progress_pct {
                        Some(p) => format!("安装中 {p}%"),
                        None => "安装中".to_string(),
                    },
                    ACCENT_HOVER,
                ),
                ShareImportStatus::Installed => (
                    "check",
                    SUCCESS,
                    SUCCESS_SOFT,
                    item.detail.clone().unwrap_or_else(|| "已安装".to_string()),
                    SUCCESS,
                ),
                ShareImportStatus::Skipped => (
                    "alert",
                    WARNING,
                    RAISED,
                    item.detail.clone().unwrap_or_else(|| "已跳过".to_string()),
                    WARNING,
                ),
                ShareImportStatus::Failed => (
                    "alert",
                    DANGER,
                    DANGER_SOFT,
                    "安装失败".to_string(),
                    DANGER,
                ),
            };
            let name_color = match item.status {
                ShareImportStatus::Pending | ShareImportStatus::Skipped => TEXT_MUTED,
                _ => TEXT,
            };
            let mut text_col = col().flex_1().min_w(px(0.)).gap(px(2.)).child(
                div()
                    .text_size(px(FS_SM))
                    .font_weight(if item.status == ShareImportStatus::Installing {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(rgb(name_color))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(item.name.clone()),
            );
            if item.status == ShareImportStatus::Failed {
                if let Some(detail) = item.detail.clone() {
                    text_col = text_col.child(
                        div()
                            .text_size(px(FS_XS))
                            .line_height(px(16.))
                            .text_color(rgb(DANGER))
                            .whitespace_normal()
                            .child(detail),
                    );
                }
            }
            list = list.child(
                row()
                    .w_full()
                    .items_center()
                    .gap(px(9.))
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(R_SM))
                    .bg(rgb(row_bg))
                    .child(icon(icon_name, 13., icon_color))
                    .child(text_col)
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(FS_XS))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(status_color))
                            .whitespace_nowrap()
                            .child(status_text),
                    ),
            );
        }
        let list_el = div()
            .id("share-import-list")
            .w_full()
            .max_h(px(260.))
            .overflow_y_scroll()
            .child(list);

        let chip = |text: String, color: u32| {
            div()
                .px(px(8.))
                .py(px(2.))
                .rounded(px(999.))
                .bg(rgb(RAISED))
                .text_size(px(FS_XS))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(color))
                .child(text)
        };
        let stats = if progress.finished {
            row()
                .w_full()
                .gap(px(8.))
                .items_center()
                .child(chip(format!("成功 {installed}"), SUCCESS))
                .child(chip(format!("跳过 {skipped}"), WARNING))
                .child(chip(format!("失败 {failed}"), DANGER))
        } else {
            row()
                .w_full()
                .gap(px(8.))
                .items_center()
                .child(
                    div()
                        .text_size(px(FS_XS))
                        .text_color(rgb(TEXT_MUTED))
                        .child(format!("已完成 {done}/{}", progress.total)),
                )
        };

        div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x000000AA))
            .on_any_mouse_down(cx.listener(|this, _, _, cx| {
                this.close_share_import_progress(cx);
            }))
            .child(
                col()
                    .w(px(560.))
                    .gap(px(12.))
                    .p(px(20.))
                    .rounded(px(R_XL))
                    .bg(rgb(BG))
                    .border_1()
                    .border_color(rgb(BORDER_STRONG))
                    .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                    .child(
                        row()
                            .gap(px(9.))
                            .items_center()
                            .child(icon(
                                if progress.finished { "check" } else { "download" },
                                18.,
                                ACCENT,
                            ))
                            .child(
                                div()
                                    .text_size(px(FS_LG))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(TEXT))
                                    .child(title),
                            )
                            .child(div().flex_1())
                            .when(progress.finished, |bar| {
                                bar.child(
                                    icon_button("close", TEXT_MUTED)
                                        .id("btn-share-import-close")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.close_share_import_progress(cx);
                                        })),
                                )
                            }),
                    )
                    .child(divider())
                    .child(
                        div()
                            .text_size(px(FS_SM))
                            .line_height(px(20.))
                            .text_color(rgb(TEXT_MUTED))
                            .whitespace_normal()
                            .child(subtitle),
                    )
                    .child(
                        col()
                            .w_full()
                            .gap(px(6.))
                            .child(progress_label(phase, pct))
                            .child(progress_bar(pct)),
                    )
                    .child(stats)
                    .child(list_el)
                    .child(if progress.finished {
                        row().w_full().justify_end().child(
                            btn_icon("完成", "check", Btn::Primary)
                                .id("btn-share-import-done")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.close_share_import_progress(cx);
                                })),
                        )
                    } else {
                        row()
                            .w_full()
                            .gap(px(8.))
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .text_size(px(FS_XS))
                                    .line_height(px(17.))
                                    .text_color(rgb(TEXT_MUTED))
                                    .whitespace_normal()
                                    .child("最小化后可以继续操作软件，安装会在后台继续"),
                            )
                            .child(
                                btn_icon("最小化", "chevron-down", Btn::Subtle)
                                    .id("btn-share-import-minimize")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.minimize_share_import_progress(cx);
                                    })),
                            )
                    }),
            )
    }

    /// 方案分享码弹窗：导出时展示并复制分享码，导入时粘贴输入并触发导入安装。
    fn profile_share_modal(&mut self, cx: &mut Context<Self>) -> Div {
        let Some(mode) = self.profile_share_mode else {
            return div();
        };
        let is_export = mode == ProfileShareMode::Export;
        let heading = if is_export {
            "导出方案分享码"
        } else {
            "导入方案分享码"
        };
        let hint = if is_export {
            let name = self
                .profile_selected
                .iter()
                .next()
                .cloned()
                .unwrap_or_else(|| "当前方案".to_string());
            format!(
                "方案「{name}」的分享码已复制到剪贴板。发给好友后，对方在「导入分享码」里粘贴，就能获得同款方案（共 {} 个字符）。",
                self.profile_share_code.chars().count()
            )
        } else {
            "粘贴好友发来的方案分享码（KM1- 开头）。导入后会新建并应用同名方案，再自动从在线目录安装里面的 Mod。"
                .to_string()
        };
        let error = self.profile_share_error.clone();
        let field = self.profile_share_field.clone();

        div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x000000AA))
            .on_any_mouse_down(cx.listener(|this, _, _, cx| {
                this.close_profile_share(cx);
            }))
            .child(
                col()
                    .w(px(520.))
                    .gap(px(14.))
                    .p(px(20.))
                    .rounded(px(R_XL))
                    .bg(rgb(BG))
                    .border_1()
                    .border_color(rgb(BORDER_STRONG))
                    .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                    .child(
                        row()
                            .gap(px(9.))
                            .child(icon("share", 18., ACCENT))
                            .child(
                                div()
                                    .text_size(px(FS_LG))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(TEXT))
                                    .child(heading),
                            )
                            .child(div().flex_1())
                            .child(
                                icon_button("close", TEXT_MUTED)
                                    .id("btn-profile-share-close")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_profile_share(cx);
                                    })),
                            ),
                    )
                    .child(divider())
                    .child(
                        div()
                            .text_size(px(FS_SM))
                            .line_height(px(20.))
                            .text_color(rgb(TEXT_MUTED))
                            .whitespace_normal()
                            .child(hint),
                    )
                    .child(div().w_full().h(px(180.)).child(field))
                    .when_some(error, |modal, err| {
                        modal.child(
                            div()
                                .text_size(px(FS_SM))
                                .line_height(px(19.))
                                .text_color(rgb(DANGER))
                                .whitespace_normal()
                                .child(err),
                        )
                    })
                    .child(
                        row()
                            .gap(px(8.))
                            .justify_end()
                            .when(is_export, |bar| {
                                bar.child(
                                    btn_icon("关闭", "close", Btn::Subtle)
                                        .id("btn-profile-share-cancel")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.close_profile_share(cx);
                                        })),
                                )
                                .child(
                                    btn_icon("复制分享码", "copy", Btn::Primary)
                                        .id("btn-profile-share-copy")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.copy_profile_share_code(cx);
                                        })),
                                )
                            })
                            .when(!is_export, |bar| {
                                bar.child(
                                    btn_icon("取消", "close", Btn::Subtle)
                                        .id("btn-profile-share-cancel")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.close_profile_share(cx);
                                        })),
                                )
                                .child(
                                    btn_icon("导入", "download", Btn::Primary)
                                        .id("btn-profile-share-import")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.commit_profile_share_import(cx);
                                        })),
                                )
                            }),
                    ),
            )
    }

    fn dialog_overlay(&mut self, cx: &mut Context<Self>) -> Div {        let Some(dialog) = self.state.dialog.as_ref() else {
            return div();
        };
        let title = dialog.title.clone();
        let body = dialog.body.clone();
        let danger = dialog.danger;
        let confirm_label = dialog.confirm_label.clone();
        let has_confirm = confirm_label.is_some();
        let choices = dialog.choices.clone();
        let has_choices = !choices.is_empty();
        let loading = matches!(&dialog.action, DialogAction::CheckUpdate);
        // 「联系我」弹窗的「打开联系页面」用常规颜色，不用强调色。
        let plain_confirm = matches!(&dialog.action, DialogAction::OpenUrl(_));
        // 「发现新版本」通知框不设底部取消按钮，改为标题行右上角红色圆形 X。
        let close_in_title = title == "发现新版本";
        // 更新弹窗的下载二维码与夸克登录无关：QUARK_LOGIN_UI_ENABLED 只隐藏登录入口，
        // 不能连带把「检查更新 / 发现新版本」的下载二维码一起藏掉。
        let qr_url = match &dialog.action {
            DialogAction::ShowQr(url) => Some(url.clone()),
            _ => None,
        };

        let mut choice_list = col().gap(px(6.));
        for (index, (label, action)) in choices.into_iter().enumerate() {
            choice_list = choice_list.child(
                div()
                    .w_full()
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(R_MD))
                    .bg(rgb(RAISED))
                    .border_1()
                    .border_color(rgb(BORDER_STRONG))
                    .text_size(px(FS_SM))
                    .text_color(rgb(TEXT))
                    .cursor_pointer()
                    .hover(|s| {
                        s.bg(rgb(ACCENT_SOFT))
                            .border_color(rgb(ACCENT))
                            .text_color(rgb(ACCENT_HOVER))
                    })
                    .id(("dlg-choice", index))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(current) = this.state.dialog.as_mut() {
                            current.action = action.clone();
                        }
                        this.apply_dialog(cx);
                    }))
                    .child(label),
            );
        }

        let mut buttons = row().gap(px(8.)).justify_end();
        buttons = buttons.child(
            btn_icon(
                if loading || has_confirm || has_choices {
                    "取消"
                } else {
                    "知道了"
                },
                if loading || has_confirm || has_choices {
                    "close"
                } else {
                    "check"
                },
                Btn::Subtle,
            )
                .id("dlg-cancel")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.dialog = None;
                    cx.notify();
                })),
        );
        if let Some(label) = confirm_label {
            buttons = buttons.child(
                btn_icon(
                    label,
                    if danger { "alert" } else { "check" },
                    if danger {
                        Btn::Danger
                    } else if plain_confirm {
                        Btn::Subtle
                    } else {
                        Btn::Primary
                    },
                )
                    .id("dlg-ok")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.apply_dialog(cx);
                    })),
            );
        }

        div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000099))
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .child(
                col()
                    .w(px(460.))
                    .gap(px(14.))
                    .p(px(20.))
                    .rounded(px(R_LG))
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(BORDER_STRONG))
                    .child(
                        row()
                            .gap(px(8.))
                            .child(title_row(&title, danger))
                            .child(div().flex_1())
                            .when(close_in_title, |d| {
                                d.child(
                                    dialog_close_btn()
                                        .id("dlg-close")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.state.dialog = None;
                                            cx.notify();
                                        })),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(FS_SM))
                            .text_color(rgb(TEXT_MUTED))
                            .child(body),
                    )
                    .when(has_choices, |d| d.child(choice_list))
                    .when_some(qr_url, |d, url| {
                        d.child(
                            col()
                                .gap(px(6.))
                                .items_center()
                                .child(qrcode(&url, 200.))
                                .child(
                                    div()
                                        .text_size(px(FS_XS))
                                        .text_color(rgb(TEXT_FAINT))
                                        .child("用夸克 App 扫码打开下载页"),
                                ),
                        )
                    })
                    .when(!close_in_title, |d| d.child(buttons)),
            )
    }
}

/// 图片未就绪时渲染完全空白的零高度元素：像浏览器一样等文件到手再出现，
/// 不留骨架块、黑框或文字占位。
fn doc_image_blank() -> Div {
    div().h(px(0.))
}

/// 按容器宽度和图片原始比例算出高度。
/// 不能只写 `w_full()`：gpui 遇到相对宽度时会把高度回落到原图像素高度，长方形图片上下就会空一大截。
fn doc_image_height(content_width: f32, width: u32, height: u32) -> f32 {
    if width == 0 || height == 0 {
        return 0.0;
    }
    content_width * height as f32 / width as f32
}

/// 图片元素必须有稳定 ID，gpui 才会给多帧 GIF 请求动画帧。
fn doc_image_id(key: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in key.bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// 缓存文件存在时按原图比例算高度；缺图或尺寸未知时保持零高度，不撑出可见占位。
fn doc_image_display_height(file: &std::path::Path, width: f32) -> f32 {
    image::image_dimensions(file)
        .map(|(w, h)| doc_image_height(width, w, h))
        .unwrap_or(0.0)
}

/// HTML `<img width="49%">` / `width="400"` 转成实际像素宽度。
fn doc_html_image_width(image_width: f32, spec: Option<&str>) -> f32 {
    let Some(spec) = spec else {
        return image_width;
    };
    let spec = spec.trim();
    if let Some(percent) = spec.strip_suffix('%') {
        let value = percent.trim().parse::<f32>().unwrap_or(100.0).clamp(1.0, 100.0);
        return (image_width * value / 100.0).max(1.0);
    }
    let pixels = spec
        .trim_end_matches("px")
        .trim()
        .parse::<f32>()
        .unwrap_or(image_width);
    pixels.clamp(1.0, image_width)
}

/// README 里直接写 HTML `<img>` 时走同一套缓存，不把标签显示成文字。
fn doc_html_image_element(meta: art::HtmlImage, base_url: &str, image_width: f32) -> AnyElement {
    let width = doc_html_image_width(image_width, meta.width.as_deref());
    let file = art::doc_image_file(base_url, &meta.src);
    let height = doc_image_display_height(&file, width);
    if !file.is_file() {
        // 关键：文件没下载好时不要创建 img()，否则 gpui 会把加载失败永久缓存。
        return doc_image_blank().into_any_element();
    }
    let id = doc_image_id(&format!("{}\0{}", meta.src, meta.alt));
    img(art::doc_image_asset(base_url, &meta.src))
        .id(("doc-html-img", id))
        .w(px(width))
        .h(px(height))
        .object_fit(ObjectFit::Contain)
        .with_loading(move || doc_image_blank().into_any_element())
        .with_fallback(move || doc_image_blank().into_any_element())
        .into_any_element()
}

/// README 渲染（含图片）：文档弹窗与空洞骑士在线详情共用，图片来自本地缓存。
struct NoticeSeg {
    text: String,
    bold: bool,
    italic: bool,
    strike: bool,
    code: bool,
    link: bool,
}

fn push_notice_seg(
    segs: &mut Vec<NoticeSeg>,
    plain: &mut String,
    bold: bool,
    italic: bool,
    strike: bool,
    code: bool,
    link: bool,
) {
    if plain.is_empty() {
        return;
    }
    segs.push(NoticeSeg {
        text: std::mem::take(plain),
        bold,
        italic,
        strike,
        code,
        link,
    });
}

/// 公告正文的行内 Markdown：**加粗**、*倾斜*、~~删除线~~、`代码`、[链接](url)。
/// 只处理文字样式，不渲染图片。
fn notice_styled_text(text: &str, base_weight: FontWeight, base_color: u32) -> StyledText {
    let chars: Vec<char> = text.chars().collect();
    let mut segs: Vec<NoticeSeg> = Vec::new();
    let mut plain = String::new();
    let mut bold = false;
    let mut italic = false;
    let mut strike = false;
    let mut code = false;
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '`' {
            push_notice_seg(&mut segs, &mut plain, bold, italic, strike, code, false);
            code = !code;
            i += 1;
            continue;
        }
        if !code && chars[i] == '*' && i + 1 < chars.len() && chars[i + 1] == '*' {
            push_notice_seg(&mut segs, &mut plain, bold, italic, strike, code, false);
            bold = !bold;
            i += 2;
            continue;
        }
        if !code && chars[i] == '~' && i + 1 < chars.len() && chars[i + 1] == '~' {
            push_notice_seg(&mut segs, &mut plain, bold, italic, strike, code, false);
            strike = !strike;
            i += 2;
            continue;
        }
        if !code && (chars[i] == '*' || chars[i] == '_') {
            push_notice_seg(&mut segs, &mut plain, bold, italic, strike, code, false);
            italic = !italic;
            i += 1;
            continue;
        }
        if !code && chars[i] == '[' {
            let mut close = i + 1;
            while close < chars.len() && chars[close] != ']' {
                close += 1;
            }
            if close < chars.len() && close + 1 < chars.len() && chars[close + 1] == '(' {
                let mut end = close + 2;
                while end < chars.len() && chars[end] != ')' {
                    end += 1;
                }
                if end < chars.len() {
                    push_notice_seg(&mut segs, &mut plain, bold, italic, strike, code, false);
                    let label: String = chars[i + 1..close].iter().collect();
                    let label = if label.is_empty() {
                        "链接".to_string()
                    } else {
                        label
                    };
                    segs.push(NoticeSeg {
                        text: label,
                        bold,
                        italic,
                        strike,
                        code: false,
                        link: true,
                    });
                    i = end + 1;
                    continue;
                }
            }
        }
        plain.push(chars[i]);
        i += 1;
    }
    push_notice_seg(&mut segs, &mut plain, bold, italic, strike, code, false);

    let display: String = segs.iter().map(|seg| seg.text.as_str()).collect();
    let mut runs = Vec::new();
    for seg in &segs {
        if seg.text.is_empty() {
            continue;
        }
        let mut font = gpui::font(if seg.code { MONO_FONT } else { UI_FONT });
        font.weight = if seg.bold { FontWeight::BOLD } else { base_weight };
        font.style = if seg.italic { FontStyle::Italic } else { FontStyle::Normal };
        let color = if seg.code {
            CYAN
        } else if seg.link {
            ACCENT_HOVER
        } else {
            base_color
        };
        runs.push(TextRun {
            len: seg.text.len(),
            font,
            color: rgb(color).into(),
            background_color: if seg.code { Some(rgb(RAISED).into()) } else { None },
            underline: if seg.link {
                Some(UnderlineStyle {
                    thickness: px(1.),
                    color: Some(rgb(color).into()),
                    wavy: false,
                })
            } else {
                None
            },
            strikethrough: if seg.strike {
                Some(StrikethroughStyle {
                    thickness: px(1.),
                    color: Some(rgb(color).into()),
                })
            } else {
                None
            },
        });
    }
    StyledText::new(display).with_runs(runs)
}

/// 通知中心公告正文：支持 Markdown 文本格式（标题 / 加粗 / 倾斜 / 删除线 / 列表 / 引用 / 代码），
/// 不支持图片，正文按 12px / 1.65 行高显示。
fn notice_markdown_view(body: &str) -> Div {
    let normalized = body.replace("\r\n", "\n");
    let mut content = col().w_full().gap(px(4.));
    let mut in_code = false;
    let mut code_lines: Vec<String> = Vec::new();

    let render_code = |lines: Vec<String>| -> Div {
        div()
            .w_full()
            .p(px(8.))
            .rounded(px(R_MD))
            .bg(rgb(BG_SOFT))
            .border_1()
            .border_color(rgb(BORDER))
            .font_family(MONO_FONT)
            .text_size(px(11.5))
            .line_height(px(18.))
            .text_color(rgb(CYAN))
            .whitespace_normal()
            .child(lines.join("\n"))
    };

    for raw in normalized.lines() {
        let trimmed = raw.trim();
        if trimmed.starts_with("```") {
            if in_code {
                content = content.child(render_code(std::mem::take(&mut code_lines)));
                in_code = false;
            } else {
                in_code = true;
            }
            continue;
        }
        if in_code {
            code_lines.push(raw.to_string());
            continue;
        }
        if trimmed.is_empty() {
            content = content.child(div().h(px(2.)));
            continue;
        }
        if trimmed == "---" || trimmed == "***" {
            content = content.child(divider());
            continue;
        }
        let heading_len = trimmed.chars().take_while(|c| *c == '#').count();
        if heading_len > 0
            && heading_len <= 4
            && trimmed.chars().nth(heading_len) == Some(' ')
        {
            let text = trimmed[heading_len + 1..].trim();
            let size = if heading_len <= 1 { 14. } else { 13. };
            content = content.child(
                div()
                    .w_full()
                    .pt(px(2.))
                    .text_size(px(size))
                    .line_height(px(20.))
                    .text_color(rgb(TEXT))
                    .whitespace_normal()
                    .child(notice_styled_text(text, FontWeight::SEMIBOLD, TEXT)),
            );
            continue;
        }
        if let Some(quote) = trimmed.strip_prefix('>') {
            content = content.child(
                div()
                    .w_full()
                    .pl(px(8.))
                    .py(px(2.))
                    .border_l_2()
                    .border_color(rgb(ACCENT))
                    .text_size(px(12.))
                    .line_height(px(19.8))
                    .text_color(rgb(TEXT_MUTED))
                    .whitespace_normal()
                    .child(notice_styled_text(
                        quote.trim_start(),
                        FontWeight::NORMAL,
                        TEXT_MUTED,
                    )),
            );
            continue;
        }
        let list_item: Option<(String, &str)> = if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("+ "))
        {
            Some(("•".to_string(), rest.trim()))
        } else if let Some((number, rest)) = trimmed.split_once(". ") {
            if !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()) {
                Some((format!("{number}."), rest.trim()))
            } else {
                None
            }
        } else {
            None
        };
        if let Some((marker, text)) = list_item {
            content = content.child(
                row()
                    .items_start()
                    .w_full()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(12.))
                            .line_height(px(19.8))
                            .text_color(rgb(ACCENT))
                            .child(marker),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(12.))
                            .line_height(px(19.8))
                            .text_color(rgb(TEXT_MUTED))
                            .whitespace_normal()
                            .child(notice_styled_text(text, FontWeight::NORMAL, TEXT_MUTED)),
                    ),
            );
            continue;
        }
        content = content.child(
            div()
                .w_full()
                .text_size(px(12.))
                .line_height(px(19.8))
                .text_color(rgb(TEXT_MUTED))
                .whitespace_normal()
                .child(notice_styled_text(trimmed, FontWeight::NORMAL, TEXT_MUTED)),
        );
    }
    if in_code {
        content = content.child(render_code(code_lines));
    }
    content
}

pub(crate) fn markdown_view(
    markdown: &str,
    base_url: &str,
    image_width: f32,
    cx: &mut Context<AppRoot>,
) -> Div {
    let mut content = col().gap(px(9.)).p(px(8.)).w_full();
    let mut paragraph = Vec::new();
    let mut in_code = false;
    let mut code_lines = Vec::new();
    let mut list_lines = Vec::new();
    let mut table_lines = Vec::new();
    let mut quote_lines = Vec::new();

    let flush_paragraph = |content: Div, paragraph: &mut Vec<String>, cx: &mut Context<AppRoot>| {
        if paragraph.is_empty() {
            return content;
        }
        let text = paragraph.join("\n");
        paragraph.clear();
        let mut lines = col().gap(px(2.)).w_full();
        for line in text.split('\n') {
            lines = lines.child(inline_markdown_view(line, base_url, image_width, cx));
        }
        content.child(
            div()
                .w_full()
                .text_size(px(FS_BASE))
                .line_height(px(21.))
                .text_color(rgb(TEXT_MUTED))
                .child(lines),
        )
    };
    let flush_list = |content: Div, lines: &mut Vec<String>, cx: &mut Context<AppRoot>| {
        if lines.is_empty() {
            return content;
        }
        let items = std::mem::take(lines);
        let mut list = col().gap(px(4.)).pl(px(12.));
        for line in items {
            let (marker, text) = list_marker(&line);
            list = list.child(
                row()
                    .items_start()
                    .gap(px(8.))
                    .child(div().w(px(22.)).text_color(rgb(ACCENT)).child(marker))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(FS_BASE))
                            .line_height(px(20.))
                            .text_color(rgb(TEXT_MUTED))
                            .child(inline_markdown_view(text, base_url, image_width, cx)),
                    ),
            );
        }
        content.child(list)
    };
    let flush_table = |content: Div, lines: &mut Vec<String>, cx: &mut Context<AppRoot>| {
        if lines.is_empty() {
            return content;
        }
        let rows = std::mem::take(lines)
            .into_iter()
            .filter(|line| !line.trim().chars().all(|c| c == '|' || c == '-' || c == ':' || c.is_whitespace()))
            .map(|line| {
                line.trim().trim_matches('|').split('|')
                    .map(|cell| cell.trim().to_string()).collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let mut table = col().w_full().rounded(px(R_MD)).border_1().border_color(rgb(BORDER));
        for (row_index, cells) in rows.into_iter().enumerate() {
            let mut row_element = row().w_full().items_start();
            for cell in cells {
                row_element = row_element.child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .p(px(7.))
                        .border_r_1()
                        .border_color(rgb(BORDER))
                        .text_size(px(FS_SM))
                        .font_weight(if row_index == 0 { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                        .text_color(rgb(if row_index == 0 { TEXT } else { TEXT_MUTED }))
                        .child(inline_markdown_view(&cell, base_url, image_width, cx)),
                );
            }
            table = table.child(row_element);
            if row_index == 0 {
                table = table.child(div().h(px(1.)).w_full().bg(rgb(BORDER)));
            }
        }
        content.child(table)
    };
    let flush_quote = |mut content: Div, lines: &mut Vec<String>, cx: &mut Context<AppRoot>| {
        if lines.is_empty() {
            return content;
        }
        let quote = std::mem::take(lines).join("\n");
        let mut quote_lines = col().gap(px(2.)).w_full();
        for line in quote.split('\n') {
            quote_lines = quote_lines.child(inline_markdown_view(line, base_url, image_width, cx));
        }
        content = content.child(
            div()
                .w_full()
                .pl(px(10.))
                .py(px(6.))
                .border_l_2()
                .border_color(rgb(ACCENT))
                .text_size(px(FS_BASE))
                .line_height(px(20.))
                .text_color(rgb(TEXT_MUTED))
                .child(quote_lines),
        );
        content
    };

    for raw_line in markdown.lines() {
        let line = raw_line.trim_end();
        if line.trim_start().starts_with("```") {
            content = flush_paragraph(content, &mut paragraph, cx);
            content = flush_list(content, &mut list_lines, cx);
            content = flush_table(content, &mut table_lines, cx);
            content = flush_quote(content, &mut quote_lines, cx);
            if in_code {
                let code = std::mem::take(&mut code_lines).join("\n");
                content = content.child(
                    div()
                        .w_full()
                        .p(px(11.))
                        .rounded(px(R_MD))
                        .bg(rgb(BG_SOFT))
                        .border_1()
                        .border_color(rgb(BORDER))
                        .font_family(MONO_FONT)
                        .text_size(px(FS_SM))
                        .text_color(rgb(CYAN))
                        .whitespace_normal()
                        .child(code),
                );
                in_code = false;
            } else {
                in_code = true;
            }
            continue;
        }
        if in_code {
            code_lines.push(line.to_string());
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            content = flush_paragraph(content, &mut paragraph, cx);
            content = flush_list(content, &mut list_lines, cx);
            content = flush_table(content, &mut table_lines, cx);
            content = flush_quote(content, &mut quote_lines, cx);
        } else if trimmed.starts_with('|') {
            content = flush_paragraph(content, &mut paragraph, cx);
            content = flush_list(content, &mut list_lines, cx);
            content = flush_quote(content, &mut quote_lines, cx);
            table_lines.push(trimmed.to_string());
        } else if let Some((alt, target)) = image_line(trimmed) {
            content = flush_paragraph(content, &mut paragraph, cx);
            content = flush_list(content, &mut list_lines, cx);
            content = flush_table(content, &mut table_lines, cx);
            content = flush_quote(content, &mut quote_lines, cx);
            let file = art::doc_image_file(base_url, &target);
            let height = doc_image_display_height(&file, image_width);
            // 缓存就绪前保持空白：提前创建 img() 会把「文件不存在」的错误永久留在 gpui 图片缓存里。
            let element: AnyElement = if file.is_file() {
                let id = doc_image_id(&format!("{}\0{}", target, alt));
                img(art::doc_image_asset(base_url, &target))
                    .id(("doc-img", id))
                    .w_full()
                    .h(px(height))
                    .object_fit(ObjectFit::Contain)
                    .with_loading(move || doc_image_blank().into_any_element())
                    .with_fallback(move || doc_image_blank().into_any_element())
                    .into_any_element()
            } else {
                doc_image_blank().into_any_element()
            };
            content = content.child(element);
        } else if let Some(quote) = trimmed.strip_prefix("> ").or_else(|| trimmed.strip_prefix('>')) {
            content = flush_paragraph(content, &mut paragraph, cx);
            content = flush_list(content, &mut list_lines, cx);
            content = flush_table(content, &mut table_lines, cx);
            quote_lines.push(quote.trim().to_string());
        } else if trimmed.starts_with("- ") || trimmed.starts_with("* ") || trimmed.starts_with("+ ") || ordered_item(trimmed).is_some() {
            content = flush_paragraph(content, &mut paragraph, cx);
            content = flush_table(content, &mut table_lines, cx);
            content = flush_quote(content, &mut quote_lines, cx);
            list_lines.push(trimmed.to_string());
        } else if let Some((level, heading)) = heading_line(trimmed) {
            content = flush_paragraph(content, &mut paragraph, cx);
            content = flush_list(content, &mut list_lines, cx);
            content = flush_table(content, &mut table_lines, cx);
            content = flush_quote(content, &mut quote_lines, cx);
            content = content.child(
                div()
                    .pt(px(if level == 1 { 8. } else { 4. }))
                    .text_size(px(match level { 1 => FS_XL, 2 => FS_LG, _ => FS_BASE }))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(TEXT))
                    .child(inline_markdown_view(
                        heading.trim_matches('#').trim(),
                        base_url,
                        image_width,
                        cx,
                    )),
            );
        } else if trimmed == "---" || trimmed == "***" {
            content = flush_paragraph(content, &mut paragraph, cx);
            content = flush_list(content, &mut list_lines, cx);
            content = flush_table(content, &mut table_lines, cx);
            content = flush_quote(content, &mut quote_lines, cx);
            content = content.child(div().h(px(1.)).w_full().bg(rgb(BORDER)));
        } else {
            content = flush_list(content, &mut list_lines, cx);
            content = flush_table(content, &mut table_lines, cx);
            content = flush_quote(content, &mut quote_lines, cx);
            paragraph.push(trimmed.to_string());
        }
    }

    if in_code {
        code_lines.push("```".to_string());
    }
    content = flush_paragraph(content, &mut paragraph, cx);
    content = flush_list(content, &mut list_lines, cx);
    content = flush_table(content, &mut table_lines, cx);
    flush_quote(content, &mut quote_lines, cx)
}

fn image_line(line: &str) -> Option<(String, String)> {
    let rest = line.strip_prefix("![")?;
    let (alt, rest) = rest.split_once("](")?;
    let target = rest.strip_suffix(')')?.trim();
    if target.is_empty() {
        return None;
    }
    Some((alt.to_string(), target.to_string()))
}

fn ordered_item(line: &str) -> Option<(&str, &str)> {
    let (number, text) = line.split_once(". ")?;
    if !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()) {
        Some((number, text))
    } else {
        None
    }
}

fn list_marker(line: &str) -> (String, &str) {
    if let Some(text) = line
        .strip_prefix("- ")
        .or_else(|| line.strip_prefix("* "))
        .or_else(|| line.strip_prefix("+ "))
    {
        return ("•".to_string(), text);
    }
    if let Some((number, text)) = ordered_item(line) {
        return (format!("{number}."), text);
    }
    ("•".to_string(), line)
}

fn heading_line(line: &str) -> Option<(usize, &str)> {
    let level = line.chars().take_while(|ch| *ch == '#').count();
    if (1..=6).contains(&level) && line.as_bytes().get(level) == Some(&b' ') {
        Some((level, &line[level + 1..]))
    } else {
        None
    }
}

fn inline_markdown_view(
    text: &str,
    base_url: &str,
    image_width: f32,
    cx: &mut Context<AppRoot>,
) -> Div {
    let mut line = row().flex_wrap().items_start().w_full();
    let mut plain = String::new();
    let mut has_link = false;
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        // README 作者有时直接写 HTML `<img>`；不能在界面上把标签原文显示出来。
        if chars[i] == '<' {
            let mut end = i + 1;
            while end < chars.len() && chars[end] != '>' {
                end += 1;
            }
            if end < chars.len() {
                let tag: String = chars[i..=end].iter().collect();
                if let Some(meta) = art::parse_html_image(&tag) {
                    if !plain.is_empty() {
                        line = line.child(div().child(std::mem::take(&mut plain)));
                    }
                    has_link = true;
                    line = line.child(doc_html_image_element(meta, base_url, image_width));
                    i = end + 1;
                    continue;
                }
            }
        }
        // `[显示文字](地址)` 渲染成可点击链接；相对 .md 仍在应用内打开。
        if chars[i] == '[' && i + 1 < chars.len() {
            let mut close = i + 1;
            while close < chars.len() && chars[close] != ']' {
                close += 1;
            }
            if close < chars.len()
                && close + 1 < chars.len()
                && chars[close + 1] == '('
            {
                let mut end = close + 2;
                while end < chars.len() && chars[end] != ')' {
                    end += 1;
                }
                if end < chars.len() {
                    let raw_label: String = chars[i + 1..close].iter().collect();
                    let url: String = chars[close + 2..end].iter().collect();
                    if !url.is_empty() {
                        if !plain.is_empty() {
                            line = line.child(div().child(std::mem::take(&mut plain)));
                        }
                        has_link = true;
                        let label = if raw_label.is_empty() {
                            "链接".to_string()
                        } else {
                            raw_label
                        };
                        line = line.child(doc_link_element(label, url, base_url, cx));
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        // 去掉行内格式标记，保留文字本身。
        if !matches!(chars[i], '`' | '*' | '_') {
            plain.push(chars[i]);
        }
        i += 1;
    }
    // 纯文本行给确定宽度，让 gpui 按容器宽度软换行；含链接的行仍按分段 flex 布局。
    if !has_link {
        return div().w_full().whitespace_normal().child(plain);
    }
    if !plain.is_empty() {
        line = line.child(div().child(plain));
    }
    line
}

fn doc_link_element(
    label: String,
    url: String,
    base_url: &str,
    cx: &mut Context<AppRoot>,
) -> impl IntoElement {
    let click_label = label.clone();
    let click_url = url.clone();
    let click_base = base_url.to_string();

    let mut id_hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in format!("{click_label}\0{click_url}").bytes() {
        id_hash ^= byte as u64;
        id_hash = id_hash.wrapping_mul(0x0100_0000_01b3);
    }

    div()
        .text_color(rgb(ACCENT_HOVER))
        .underline()
        .cursor_pointer()
        .hover(|s| s.text_color(rgb(ACCENT)))
        .child(label)
        .id(("doc-link", id_hash))
        .on_click(cx.listener(move |this, _, _, cx| {
            if click_url.starts_with('#') {
                // README 里的 `[文字](#anchor)` 是页内标题跳转，不是相对文档路径。
                // 交给 GitHub 网页版定位，并打开原始 github.com 地址：镜像站可能打不开。
                if let Some(repo) = net::github_web_url(&click_base) {
                    let target = format!("{repo}{click_url}");
                    if let Err(e) = launch::open_url_direct(&target) {
                        this.state.log_error(e);
                    } else {
                        this.state.log_info(format!("已在浏览器打开文档锚点：{target}"));
                    }
                } else {
                    this.state.log_info(format!("当前文档没有在线仓库，无法跳转锚点：{click_url}"));
                }
            } else if click_url.starts_with("http://") || click_url.starts_with("https://") {
                // README 里的外链同样保留作者写的原始地址，不替换成第三方镜像。
                if let Err(e) = launch::open_url_direct(&click_url) {
                    this.state.log_error(e);
                } else {
                    this.state.log_info(format!("已打开链接：{click_url}"));
                }
            } else if !click_base.trim().is_empty() {
                let path = click_url.split('#').next().unwrap_or(click_url.as_str());
                if path.is_empty() {
                    this.state.log_error(format!("无法打开链接：{click_url}"));
                } else {
                    this.state.log_info(format!("在应用内打开文档：{path}"));
                    this.open_document(
                        click_label.clone(),
                        path.to_string(),
                        click_base.clone(),
                        cx,
                    );
                }
            } else {
                this.state.log_error(format!("无法打开链接：{click_url}"));
            }
            cx.notify();
        }))
}

fn fetch_document(repo_url: &str, path: &str) -> Result<(String, String, String), String> {
    let path = path.split('#').next().unwrap_or(path);
    let (text, source_url) = net::fetch_github_file(repo_url, path)?;
    let base_url = net::github_raw_base(&source_url).unwrap_or_else(|| {
        source_url
            .rsplit_once('/')
            .map(|(base, _)| format!("{base}/"))
            .unwrap_or_default()
    });
    // 图片和正文一起缓存好再显示，避免弹窗刚打开时只有一串 ![alt](path)。
    art::ensure_doc_images(&text, &base_url);
    Ok((text, source_url, base_url))
}

/// Thunderstore 返回的分区/分类名做展示汉化；排序仍用原始英文名，顺序不变。
/// Thunderstore 筛选界面的全部展示文案映射表：英文原文 → 中文。
/// 新增分类时只在这里加一行；排序仍用英文原名，不受中文字序影响。
const SILK_FILTER_LABELS: &[(&str, &str)] = &[
    ("Sections", "分区"),
    ("Categories", "分类"),
    ("Other filters", "其他筛选"),
    ("All", "全部"),
    ("Deprecated", "已弃用"),
    ("NSFW", "成人内容"),
    ("Mods", "模组"),
    ("Modpacks", "整合包"),
    ("Libraries", "库"),
    ("Utility", "实用工具"),
    ("Cosmetic", "外观"),
    ("Accessibility", "无障碍"),
    ("Custom Tools", "自定义工具"),
    ("Custom Crests", "自定义纹章"),
    ("Boss", "首领"),
    ("Expansion", "扩展内容"),
    ("AI Generated", "人工智能生成"),
    ("Tools", "工具"),
    ("Audio", "音频"),
    ("Misc", "杂项"),
];

const SILK_DEPRECATED_PREFIX: (&str, &str) = ("(Deprecated category) ", "（已弃用分类）");

pub(crate) fn silk_filter_label(name: &str) -> String {
    if let Some(rest) = name.strip_prefix(SILK_DEPRECATED_PREFIX.0) {
        return format!("{}{}", SILK_DEPRECATED_PREFIX.1, silk_filter_label(rest));
    }
    SILK_FILTER_LABELS
        .iter()
        .find(|(english, _)| *english == name)
        .map(|(_, chinese)| (*chinese).to_string())
        .unwrap_or_else(|| name.to_string())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SilkCategoryMark {
    None,
    Included,
    Excluded,
}

/// 分类三态：排除优先于包含。就算状态脏了同时出现在两个集合里，
/// 左侧复选框也不能因此显示成已勾选。
fn silk_category_mark(included: &[u32], excluded: &[u32], id: u32) -> SilkCategoryMark {
    if excluded.contains(&id) {
        SilkCategoryMark::Excluded
    } else if included.contains(&id) {
        SilkCategoryMark::Included
    } else {
        SilkCategoryMark::None
    }
}

/// Thunderstore 风格筛选面板的分组标题：文字 + 右侧折叠箭头。
fn silk_filter_group(label: impl Into<gpui::SharedString>) -> Div {
    row()
        .w_full()
        .px(px(10.))
        .pt(px(10.))
        .pb(px(4.))
        .gap(px(6.))
        .text_size(px(FS_XS))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(TEXT_FAINT))
        .child(label.into())
        .child(div().flex_1())
        .child(
            div()
                .text_size(px(FS_XS))
                .font_weight(FontWeight::NORMAL)
                .text_color(rgb(TEXT_FAINT))
                .child("▾"),
        )
}

pub(crate) fn title_row(title: &str, danger: bool) -> Div {
    row()
        .gap(px(9.))
        .child(
            div()
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(R_MD))
                .bg(if danger { rgb(DANGER_SOFT) } else { rgb(ACCENT_SOFT) })
                .child(icon(
                    if danger { "alert" } else { "sparkle" },
                    15.,
                    if danger { DANGER } else { ACCENT_HOVER },
                )),
        )
        .child(
            div()
                .text_size(px(FS_LG))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(TEXT))
                .child(title.to_string()),
        )
}

/// 从图片字节读取原始宽高；读取失败时给 1×1，避免调用方用固定尺寸兜底。
fn note_image_size_from_bytes(bytes: &[u8]) -> (u32, u32) {
    image::load_from_memory(bytes)
        .map(|image| image.dimensions())
        .unwrap_or((1, 1))
}

/// 等比缩放图片到最大宽高内；不拉伸，不放大超过原始尺寸。
fn fit_image_size(width: u32, height: u32, max_width: f32, max_height: f32) -> (f32, f32) {
    let width = width.max(1) as f32;
    let height = height.max(1) as f32;
    let scale = (max_width / width)
        .min(max_height / height)
        .min(1.0);
    ((width * scale).max(1.0), (height * scale).max(1.0))
}

/// 按显示宽度截断，中文/全角按 2 格算；超长时显式补省略号。
fn truncate_display_width(text: &str, max_width: usize) -> String {
    let char_width = |c: char| if c.is_ascii() { 1 } else { 2 };
    if text.chars().map(char_width).sum::<usize>() <= max_width {
        return text.to_string();
    }
    let budget = max_width.saturating_sub(2);
    let mut out = String::new();
    let mut used = 0usize;
    for c in text.chars() {
        let w = char_width(c);
        if used + w > budget {
            break;
        }
        out.push(c);
        used += w;
    }
    out.push('…');
    out
}

/// 笔记编辑弹窗标题：Mod 名可能很长，固定宽度并省略，避免挤掉右侧按钮。
fn note_title_row(title: &str) -> Div {
    row()
        .w(px(340.))
        .min_w(px(0.))
        .gap(px(9.))
        .child(
            div()
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(R_MD))
                .bg(rgb(ACCENT_SOFT))
                .child(icon("sparkle", 15., ACCENT_HOVER)),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(FS_LG))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(TEXT))
                .child(title.to_string()),
        )
}

/// "1.5.78.11833" → "1.5.78"（侧边栏地方小，只留主版本）。
fn short_version(version: &str) -> String {
    version.split('.').take(3).collect::<Vec<_>>().join(".")
}

/// 网络图片的字节 → gpui 可渲染的格式（用 image crate 嗅探，不靠 URL 后缀）。
pub(crate) fn image_format_of(bytes: &[u8]) -> Option<gpui::ImageFormat> {
    use image::ImageFormat as F;
    match image::guess_format(bytes).ok()? {
        F::Png => Some(gpui::ImageFormat::Png),
        F::Jpeg => Some(gpui::ImageFormat::Jpeg),
        F::WebP => Some(gpui::ImageFormat::Webp),
        F::Gif => Some(gpui::ImageFormat::Gif),
        F::Bmp => Some(gpui::ImageFormat::Bmp),
        F::Tiff => Some(gpui::ImageFormat::Tiff),
        _ => None,
    }
}

/// 游戏封面：随程序打包的图片，缺图时退化成渐变占位。
/// top_rounded 时给顶部两角圆角，和下方通长条的底圆角拼成完整圆角矩形。
fn cover(appid: u32, height: f32, top_rounded: bool) -> Div {
    let mut block = div()
        .h(px(height))
        .w_full()
        .flex_shrink_0()
        .overflow_hidden()
        .when(top_rounded, |b| b.rounded_t(px(R_LG)))
        .bg(linear_gradient(
            120.,
            linear_color_stop(rgb(ACCENT_SOFT), 0.),
            linear_color_stop(rgb(VIOLET_SOFT), 1.),
        ));
    if art::has_header(appid) {
        block = block.child(
            img(art::header_asset(appid))
                .w_full()
                // 多画 1px 让图片覆盖到底边，避免 size_full() 向下取整露出 1px 背景缝。
                .h(px(height + 1.))
                .when(top_rounded, |i| i.rounded_t(px(R_LG)))
                .object_fit(ObjectFit::Fill),
        );
    } else {
        block = block
            .flex()
            .items_center()
            .justify_center()
            .child(icon("image", 24., BORDER_STRONG));
    }
    block
}

impl Focusable for AppRoot {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.local_list_focus.clone()
    }
}

impl Render for AppRoot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 单窗口渲染：这一帧的配色由当前游戏决定（切换的淡入淡出只改 opacity，不改主题来源）。
        set_render_theme(self.theme_silk);
        if !DEBUG_PRINTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            let scale = window.scale_factor();
            if (scale - 1.0).abs() > 0.01 {
                apply_physical_size(window, 1280., 800., scale);
            }
        }
        // 插件包的 WebView 是原生子窗口，每帧按当前窗口尺寸/日志坞状态同步位置。
        self.sync_plugin_webview(window);

        let mut root = div()
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family(UI_FONT)
            .text_size(px(FS_BASE));

        // 不再有选游戏页：启动直接进入 config.json 里记住的游戏，封面负责切换。
        root = root.child(self.shell(window, cx));

        if let Some(menu) = self.dropdown_overlay(cx) {
            root = root.child(menu);
        }
        if let Some(popover) = self.notice_overlay(cx) {
            root = root.child(popover);
        }
        if self.state.note_editor.is_some() {
            root = root.child(self.note_editor_overlay(window, cx));
        }
        if self.note_image_viewer.is_some() {
            root = root.child(self.note_image_viewer_overlay(cx));
        }
        if self.state.profile_modal_open {
            root = root.child(self.profile_overlay(window, cx));
            // 编辑弹窗浮在卡片网格之上；取消 / 保存后自动消失。
            if self.profile_editor.is_some() {
                root = root.child(self.profile_edit_modal(cx));
            }
            if self.profile_share_mode.is_some() {
                root = root.child(self.profile_share_modal(cx));
            }
        }
        if self.state.dialog.is_some() {
            root = root.child(self.dialog_overlay(cx));
        }
        if self.state.doc.is_some() {
            root = root.child(self.doc_overlay(cx));
        }
        if QUARK_LOGIN_UI_ENABLED && self.state.login_open {
            root = root.child(self.login_overlay(cx));
        }
        if self.share_import_progress.is_some() {
            root = if self.share_import_minimized {
                root.child(self.share_import_mini_progress(cx))
            } else {
                root.child(self.share_import_progress_modal(cx))
            };
        }
        // toast 永远画在最后一层（所有弹窗/遮罩之上），避免被方案弹窗等盖住。
        if let Some(toast) = self.state.toast.clone() {
            let bottom = if self.state.log_open { 152. + 24. } else { 32. + 24. };
            root = root.child(
                div()
                    .absolute()
                    .bottom(px(bottom))
                    .left(px(0.))
                    .right(px(0.))
                    .flex()
                    .justify_center()
                    .child(toast_pill(toast)),
            );
        }
        root
    }
}

/// 老版本 gpui 在 Windows 高 DPI 下按逻辑像素建窗、按物理像素渲染，客户区会比
/// 1280x800 小 1/3。现在 gpui 多数情况下已经建对尺寸，所以先读实际客户区：
/// 已经等于目标物理尺寸就什么都不做，避免把「含边框的外框」按客户区尺寸重设，
/// 导致启动后 350ms 窗口高度突然收缩一截。确实偏小才延迟从另一线程修正，
/// 而且要把标题栏/边框的尺寸补回 SetWindowPos 的外框参数里。
#[cfg(target_os = "windows")]
fn apply_physical_size(window: &mut Window, width: f32, height: f32, scale: f32) {
    use raw_window_handle::RawWindowHandle;

    let Ok(handle) = raw_window_handle::HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return;
    };
    let hwnd = win32.hwnd.get() as usize;
    let target_w = (width * scale).round() as i32;
    let target_h = (height * scale).round() as i32;

    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(350));
        unsafe {
            let raw = hwnd as *mut core::ffi::c_void;
            let mut client = win32_dpi::RECT::default();
            let mut outer = win32_dpi::RECT::default();
            if win32_dpi::GetClientRect(raw, &mut client) == 0
                || win32_dpi::GetWindowRect(raw, &mut outer) == 0
            {
                return;
            }
            let client_w = client.right - client.left;
            let client_h = client.bottom - client.top;
            if client_w == target_w && client_h == target_h {
                return;
            }
            let frame_w = (outer.right - outer.left - client_w).max(0);
            let frame_h = (outer.bottom - outer.top - client_h).max(0);
            let outer_w = target_w + frame_w;
            let outer_h = target_h + frame_h;

            let mut info = win32_dpi::MONITORINFO {
                cb_size: std::mem::size_of::<win32_dpi::MONITORINFO>() as u32,
                ..Default::default()
            };
            let monitor = win32_dpi::MonitorFromWindow(raw, win32_dpi::MONITOR_DEFAULTTONEAREST);
            let _ = win32_dpi::GetMonitorInfoW(monitor, &mut info);
            let work = info.rc_work;
            let x = work.left + ((work.right - work.left - outer_w) / 2).max(0);
            let y = work.top + ((work.bottom - work.top - outer_h) / 2).max(0);
            win32_dpi::SetWindowPos(
                raw,
                std::ptr::null_mut(),
                x,
                y,
                outer_w,
                outer_h,
                win32_dpi::SWP_NOZORDER | win32_dpi::SWP_NOACTIVATE,
            );
        }
    });
}

/// 仅保留启动高 DPI 尺寸修正所需的 Win32 声明；圆形揭示已移除。
#[cfg(target_os = "windows")]
mod win32_dpi {
    pub const SWP_NOZORDER: u32 = 0x0004;
    pub const SWP_NOACTIVATE: u32 = 0x0010;
    pub const MONITOR_DEFAULTTONEAREST: u32 = 2;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct RECT {
        pub left: i32,
        pub top: i32,
        pub right: i32,
        pub bottom: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct MONITORINFO {
        pub cb_size: u32,
        pub rc_monitor: RECT,
        pub rc_work: RECT,
        pub dw_flags: u32,
    }

    #[link(name = "user32")]
    extern "system" {
        pub fn MonitorFromWindow(hwnd: *mut core::ffi::c_void, flags: u32) -> *mut core::ffi::c_void;
        pub fn GetMonitorInfoW(monitor: *mut core::ffi::c_void, info: *mut MONITORINFO) -> i32;
        pub fn GetClientRect(hwnd: *mut core::ffi::c_void, rect: *mut RECT) -> i32;
        pub fn GetWindowRect(hwnd: *mut core::ffi::c_void, rect: *mut RECT) -> i32;
        pub fn SetWindowPos(
            hwnd: *mut core::ffi::c_void,
            after: *mut core::ffi::c_void,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            flags: u32,
        ) -> i32;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::mods::LocalMod;
    use crate::backend::thunderstore::InstalledRecord;
    use crate::state::Filter;
    use gpui::{Keystroke, TestAppContext};
    use std::collections::HashSet;

    #[test]
    fn sidebar_launch_controls_are_shared_for_both_games() {
        let src = include_str!("app.rs");
        let src = src.split("#[cfg(test)]").next().unwrap_or(src);
        assert_eq!(src.matches("\"开始Mod版游戏\"").count(), 1);
        assert_eq!(src.matches("\"开始原版游戏\"").count(), 1);
        // 一处给按钮点击，一处给 API 装完后的自动启动。
        assert_eq!(src.matches("this.launch_game(").count(), 2);
        assert!(!src.contains("btn_icon(\"启动游戏\""));
    }

    #[test]
    fn game_switch_switches_directly_without_animation() {
        let src = include_str!("app.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let main = include_str!("main.rs");
        assert!(
            main.contains("theme::set_silk_theme("),
            "启动时要按上次游戏设置首帧配色"
        );
        assert!(
            code.contains("set_render_theme(self.theme_silk)"),
            "每份 AppRoot 必须按自己的主题渲染"
        );
        // 单窗口直接切换：不再有第二窗口 / Windows region 裁剪。
        let code_no_comments = code
            .lines()
            .map(|line| line.split("//").next().unwrap_or(""))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !code_no_comments.contains("ThemeRevealWindow")
                && !code_no_comments.contains("SetWindowRgn")
                && !code_no_comments.contains("CreateEllipticRgn")
                && !code_no_comments.contains("open_window(options"),
            "游戏切换不得再开独立圆窗口或用 region 裁剪"
        );
        // 切换动画已移除：不再有淡入淡出、SwitchPhase、opacity 过渡。
        assert!(
            !code_no_comments.contains("GAME_SWITCH_FADE_OUT")
                && !code_no_comments.contains("GAME_SWITCH_FADE_IN")
                && !code_no_comments.contains("GAME_SWITCH_MIN_OPACITY")
                && !code_no_comments.contains("SwitchPhase")
                && !code_no_comments.contains("game-switch-fade")
                && !code_no_comments.contains("cover-switch-fade"),
            "游戏切换不应再有淡入淡出动画"
        );
        assert!(
            !code_no_comments.contains(".with_animation("),
            "切换相关动画必须全部移除"
        );
        assert!(
            code.contains("self.apply_game_switch(next, cx)"),
            "切换时直接切游戏与配色"
        );
        assert!(
            code.contains("set_silk_theme(target_silk)"),
            "切换时直接翻转主窗口色板"
        );
        assert!(
            code.contains("self.prepare_silk_after_switch(cx)"),
            "切换后准备好丝之歌列表"
        );
        let apply_start = code
            .find("fn apply_game_switch(")
            .expect("应有游戏切换入口");
        let apply_end = code[apply_start..]
            .find("\n    }")
            .map(|offset| apply_start + offset)
            .expect("应能定位切换入口结尾");
        let apply_block = &code[apply_start..apply_end];
        assert!(
            !apply_block.contains("ensure_silk_list"),
            "切换入口内不得做丝之歌列表准备，交给 prepare_silk_after_switch"
        );
        // 根因回归：侧边栏切换按钮点击仍走 switch_game，但不再需要点击坐标开圆窗口。
        assert!(
            code.contains("this.switch_game(event.position(), window, cx)"),
            "封面仍兼作切换按钮入口"
        );
        // 切换提示：封面下方通长条、内容居中，封面+条由外层大圆角矩形整体包裹。
        let card_start = code.find("id(\"btn-game-switch\")").expect("应有切换卡片");
        let after = &code[card_start..];
        let card_end = after.find("target_game.short_cn())").expect("切换条文字");
        let card = &after[..card_end];
        assert!(card.contains(".group(\"game-switch-card\")") && card.contains(".relative()"),
            "切换卡片须设为 hover group，供描边层响应悬停");
        assert!(code.contains("group_hover(\"game-switch-card\"")
            && code.contains(".border_color(rgb(BORDER))"),
            "描边须用绝对定位层 + group_hover，避免挤占 1px 造成缝隙");
        assert!(!code.contains("pointer_events_none()"), "描边层不得挡住点击");
        assert!(card.contains(".w_full()"),
            "封面 + 切换条须铺满宽度");
        assert!(code.contains("rounded_t(px(R_LG))") && code.contains("rounded_b(px(R_LG))"),
            "封面顶角与切换条底角须各自成圆角，拼成完整圆角矩形");
        assert!(code.contains(".h(px(height + 1.))"),
            "封面图片须多画 1px，避免与切换条之间露出背景缝");
        assert!(card.contains(".w_full()") && card.contains(".justify_center()"),
            "切换条须通长且内容居中");
        assert!(card.contains(".bg(rgb(ACCENT))"), "切换条须用主题色背景");
        assert!(!card.contains(".absolute()"), "切换条不得再覆盖在封面上");
        assert!(card.contains(".font_weight(FontWeight::NORMAL)"), "切换文字不加粗");
        assert!(code.contains("format!(\"切换为{}\", target_game.short_cn())"),
            "切换提示须显示「切换为 + 目标游戏」");
        let swap_at = code.find("icon(\"swap\"").expect("应有 swap 切换图标");
        let text_at = code.find("format!(\"切换为{}\"").expect("应有切换文字");
        assert!(swap_at < text_at, "切换图标必须放在文字前面");
        assert!(!code.contains("linear_color_stop(rgba(0x000000EC), 0.)"),
            "不得再有底部渐变蒙版");
        // 不应残留旧的 game-switch 淡入 key 或纯色蒙版。
        assert!(
            !code_no_comments.contains("game-switch-silk")
                && !code_no_comments.contains("game-switch-hk")
                && !code_no_comments.contains("theme_reveal_overlay"),
            "不得回退到旧的 game-switch 淡入或纯色蒙版实现"
        );

        let theme = include_str!("theme.rs");
        assert!(
            theme.contains("0x4C8DFF => 0xF2544E"),
            "输入框光标等历史硬编码冷蓝色也要转红"
        );
    }

    #[test]
    fn settings_nav_is_last_with_sliders_icon() {
        let state = include_str!("state.rs");
        let state_code = state.split("#[cfg(test)]").next().unwrap_or(state);
        let all = state_code
            .find("pub fn all()")
            .expect("应有侧边栏页签顺序");
        let local_at = state_code[all..].find("Page::Local").unwrap();
        let online_at = state_code[all..].find("Page::Online").unwrap();
        let home_at = state_code[all..].find("Page::Home").unwrap();
        assert!(
            local_at < online_at && online_at < home_at,
            "设置必须排在在线模组下面"
        );
        assert!(state_code.contains("Page::Home => \"设置\""));

        let src = include_str!("app.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        assert_eq!(
            code.matches("Page::Home => \"sliders\"").count(),
            2,
            "侧边栏和顶栏都要换成设置图标"
        );
        assert!(!code.contains("Page::Home => \"home\""));
        assert!(!code.contains("备注"), "备注功能应统一叫笔记");
        assert!(!code.contains("点图看大图"), "笔记编辑页不再显示删除提示");
        assert!(!code.contains("点右上角"), "笔记编辑页不再显示删除提示");
    }

    #[test]
    fn log_dock_actions_have_icons() {
        let src = include_str!("app.rs");
        let src = src.split("#[cfg(test)]").next().unwrap_or(src);
        let dock = src
            .split("fn log_dock(")
            .nth(1)
            .expect("应有日志坞")
            .split("\n    fn ")
            .next()
            .unwrap_or("");
        assert!(dock.contains("btn_log(\"一键复制\", \"copy\")"));
        assert!(dock.contains("btn_log(\"清空\", \"trash\")"));
        assert!(dock.contains("if open { \"收起\" } else { \"展开\" }"));
        assert!(dock.contains("if open { \"chevron-down\" } else { \"chevron-up\" }"));
        for id in ["btn-copy-log", "btn-clear-log", "btn-log-toggle"] {
            assert!(dock.contains(id), "日志按钮 id 不能丢: {id}");
        }
    }

    #[test]
    fn online_catalog_checks_on_every_boot_and_manual_refresh_forces_fetch() {
        let src = include_str!("app.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);

        let boot_start = code.find("pub fn boot(").expect("应有启动流程");
        let boot_end = boot_start + code[boot_start..]
            .find("pub fn switch_game(")
            .expect("应能定位到后续函数");
        let boot = &code[boot_start..boot_end];
        assert!(
            boot.contains("this.refresh_online(cx);"),
            "启动时应强制核对在线目录，不能被旧 ETag 的 304 锁住"
        );
        assert!(
            !boot.contains("this.state.online.mods.is_empty()"),
            "有缓存时也必须重新核对，否则永远看不到新增的第 711 个 Mod"
        );

        let fetch_start = code
            .find("pub fn fetch_online(")
            .expect("应有在线目录拉取");
        let fetch_end = fetch_start + code[fetch_start..]
            .find("pub fn prefetch_online_sizes(")
            .expect("应能定位到后续函数");
        let fetch = &code[fetch_start..fetch_end];
        assert!(fetch.contains("net::fetch_modlinks_if_changed()"));
        assert!(fetch.contains("net::fetch_modlinks_forced()"));

        let page = include_str!("pages/online.rs");
        let page = page.split("#[cfg(test)]").next().unwrap_or(page);
        assert!(
            page.contains("this.refresh_online(cx);"),
            "刷新数据按钮必须走强制拉取，不能被旧 ETag 的 304 挡住"
        );
    }

    #[test]
    fn silk_startup_always_refreshes_catalog_even_with_cache() {
        let src = include_str!("app.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let start = code
            .find("pub fn ensure_silk_list(")
            .expect("应有丝之歌启动目录准备");
        let end = start + code[start..]
            .find("pub fn ensure_silk_filters(")
            .expect("应能定位到后续函数");
        let block = &code[start..end];
        assert!(
            block.contains("self.fetch_silk_silently(cx);"),
            "有缓存时启动时也要后台全量核对，否则旧缓存会吞掉待更新状态"
        );
        assert!(
            !block.contains("thunderstore::cache_meta_matches")
                && !block.contains("thunderstore::fetch_listing_meta"),
            "第一页轻量指纹不能决定丝之歌是否刷新；老 Mod 的版本变化不会改变它"
        );
        assert!(
            !block.contains("self.state.silk.mods.is_empty()"),
            "有缓存时同样要核对，不能只在空列表时拉取"
        );
    }

    #[test]
    fn boot_checks_update_once_without_loading_dialog() {
        let src = include_str!("app.rs");
        let src = src.split("#[cfg(test)]").next().unwrap_or(src);
        let start = src.find("pub fn boot(").expect("应有启动流程");
        let end = start + src[start..]
            .find("pub fn switch_game(")
            .expect("应能定位到后续函数");
        let boot = &src[start..end];
        assert!(boot.contains("if !self.startup_update_checked"));
        assert_eq!(boot.matches("check_update_silent(cx)").count(), 1);
        assert!(
            !boot.contains("begin_update_check"),
            "启动检查不能先摆出“正在检查更新”加载窗"
        );

        let start = src
            .find("fn check_update_silent(")
            .expect("应有启动静默检查");
        let end = start + src[start..]
            .find("pub fn open_document(")
            .expect("应能定位到后续函数");
        let silent = &src[start..end];
        assert!(silent.contains("Self::startup_update_payload(&info, APP_VERSION)"));
        assert!(silent.contains("show_update_available(body, proxied)"));
        assert!(!silent.contains("begin_update_check"));
        assert!(!silent.contains("finish_update_check_info"));
        assert!(!silent.contains("finish_update_check_error"));

        let helper = src
            .find("fn startup_update_payload(")
            .expect("应有启动更新弹窗内容生成函数");
        assert!(src[helper..].contains("version_gt(&info.version, current)"));
    }

    #[test]
    fn update_dialog_qr_is_not_gated_by_login_ui_switch() {
        let src = include_str!("app.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let start = code
            .find("fn dialog_overlay(")
            .expect("应有弹窗渲染函数");
        let end = start + code[start..].find("    }\n}").unwrap_or(code.len() - start);
        let overlay = &code[start..end];

        // 下载二维码必须总是渲染，不能被“隐藏夸克登录入口”的开关连带关掉。
        assert!(
            overlay.contains("DialogAction::ShowQr(url) => Some(url.clone())"),
            "ShowQr 弹窗必须无条件生成二维码 URL"
        );
        assert!(
            !overlay.contains("DialogAction::ShowQr(url) if QUARK_LOGIN_UI_ENABLED"),
            "下载二维码不能再被 QUARK_LOGIN_UI_ENABLED 过滤"
        );
        assert!(overlay.contains("qrcode(&url, 200.)"));
    }

    #[test]
    fn silk_startup_prefetches_bounded_icons_and_batches_ui_updates() {
        let src = include_str!("app.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        assert!(code.contains("self.load_silk_images(32, cx);"));
        assert!(!code.contains("debug_startup"));
        assert!(!code.contains("DEBUG-STARTUP"));

        let start = code
            .find("pub fn load_silk_images(")
            .expect("应有丝之歌封面预取");
        let end = start + code[start..]
            .find("pub fn update_silk(")
            .expect("应能定位到后续函数");
        let block = &code[start..end];
        assert!(block.contains("self.state.silk.icon_urls(limit)"));
        assert!(block.contains("inflight.insert(url.clone())"));
        assert!(block.contains("let workers = 8.min(urls.len());"));
        assert!(block.contains("std::thread::spawn"));
        assert!(block.contains("Arc::new(gpui::Image::from_bytes"));
        assert_eq!(block.matches("cx.notify()").count(), 1);
        assert!(!block.contains("cx.image_from_bytes"));
    }

    #[test]
    fn app_version_is_2_10_1() {
        assert_eq!(APP_VERSION, "2.10.1");
    }

    #[test]
    fn both_games_share_the_same_install_progress_ui() {
        let online = include_str!("pages/online.rs");
        let silk = include_str!("pages/silksong.rs");
        let online = online.split("#[cfg(test)]").next().unwrap_or(online);
        let silk = silk.split("#[cfg(test)]").next().unwrap_or(silk);
        // 两个在线页的行内与详情进度都必须走同一套共用组件，保证文字完整、表现一致。
        assert!(
            online.contains("status_download_pill(") && !online.contains("task_progress(&task)"),
            "空洞骑士行内与详情进度都走带序号和名称的状态胶囊"
        );
        assert!(
            silk.contains("status_download_pill(") && !silk.contains("task_progress(&task)"),
            "丝之歌行内与详情进度都走带序号和名称的状态胶囊"
        );
        assert!(!online.contains("w(px(168.))") && !silk.contains("w(px(168.))"),
            "不得再回退到挤掉文字的 168px 固定进度区");
        // 命中下载缓存时也要推满进度，否则更新时看不到进度条。
        let inst = include_str!("backend/online_install.rs");
        let inst = inst.split("#[cfg(test)]").next().unwrap_or(inst);
        let hit = inst.find("命中本地下载缓存").expect("应有缓存命中分支");
        let after = &inst[hit..hit + 400];
        assert!(after.contains("progress(len, len)"),
            "命中缓存须报满进度，让更新/重装也显示进度条");
    }

    #[test]
    fn local_update_button_stays_on_local_page() {
        let src = include_str!("pages/local.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        assert!(
            !code.contains("btn-local-update") && !code.contains("更新到 v"),
            "本地详情底部操作栏不再放更新按钮（更新只在模组列表页进行）"
        );
        assert!(
            code.contains("this.update_local_mod("),
            "本地列表行内更新仍走原地入口"
        );
        assert!(
            !code.contains("Page::Online") && !code.contains("this.state.page ="),
            "本地更新不能再切到在线模组页"
        );

        let app = include_str!("app.rs");
        let code = app.split("#[cfg(test)]").next().unwrap_or(app);
        let named_start = code
            .find("pub fn install_online_named(")
            .expect("应有按名字安装入口");
        let named_end = code[named_start..]
            .find("fn start_online_install(")
            .map(|offset| named_start + offset)
            .unwrap_or(code.len());
        let named = &code[named_start..named_end];
        assert!(
            !named.contains("state.page"),
            "按名字安装不能改动当前页面"
        );
    }

    #[test]
    fn hollow_profiles_are_owned_creatable_editable_and_applyable() {
        let app = include_str!("app.rs");
        let code = app.split("#[cfg(test)]").next().unwrap_or(app);
        for needle in [
            "pub fn apply_hollow_profile(",
            "pub fn toggle_profile_selection(",
            "pub fn begin_profile_new(",
            "pub fn begin_profile_edit(",
            "pub fn commit_profile_edit(",
            "pub fn duplicate_profile(",
            "pub fn delete_hollow_profiles(",
            "DialogAction::DeleteProfiles(names)",
            "fn confirm_delete_profiles(",
            "self.state.save_profiles()",
        ] {
            assert!(code.contains(needle), "方案功能缺少入口: {needle}");
        }
        // 进入管理器即启用默认方案，不再走普通模式。
        let profiles_src = include_str!("backend/profiles.rs");
        let profiles_code = profiles_src.split("#[cfg(test)]").next().unwrap_or(profiles_src);
        assert!(
            profiles_code.contains("DEFAULT_PROFILE_NAME"),
            "应定义进入时自动创建并启用的默认方案名"
        );
        assert!(
            code.contains("profile_store::enter_profile_mode(")
                && code.contains("self.state.ensure_hollow_profile_layout()")
                && !code.contains("profile_store::restore_plain_mods("),
            "方案模式接管 Mods 目录，启动时自动补默认方案，不再恢复普通 Mods"
        );
        assert!(
            !code.contains("fn save_hollow_profile(") && !code.contains("profile_naming_open"),
            "「保存当前」快照逻辑应彻底移除"
        );

        let start = code
            .find("pub fn apply_hollow_profile(")
            .expect("应有应用方案入口");
        let end = code[start..]
            .find("pub fn toggle_profile_selection(")
            .map(|offset| start + offset)
            .unwrap_or(code.len());
        let apply = &code[start..end];
        assert!(
            apply.contains("profile_store::switch_to(") && apply.contains("refresh_mods()"),
            "应用方案应把 Mods 目录联接切到该方案并刷新列表"
        );
        assert!(
            apply.contains("self.state.hollow_applied_profile = profile.name.clone()"),
            "应用方案必须记录「已应用」方案，供状态栏显示"
        );
        assert!(
            !apply.contains("Page::Online") && !apply.contains("this.state.page ="),
            "应用方案是本地操作，不得切页"
        );

        let launch = code
            .find("pub fn launch_game(")
            .expect("应有启动游戏入口");
        let launch_end = code[launch..]
            .find("/// 缓存立即可用")
            .map(|offset| launch + offset)
            .unwrap_or(code.len());
        assert!(
            !code[launch..launch_end].contains("apply_hollow_profile(")
                && !code[launch..launch_end].contains("switch_to("),
            "启动时不得偷偷切换方案，直接用已应用的那套方案"
        );

        // 入口：侧边栏底部常驻的单按钮，按钮内用大字标题 + 已应用方案名。
        for needle in [
            "fn profile_entry(",
            "id(\"btn-profile-entry\")",
            "fn profile_overlay(",
            "if self.state.profile_modal_open",
            "font_weight(FontWeight::SEMIBOLD)",
            "Self::profile_entry_summary(&self.state)",
        ] {
            assert!(code.contains(needle), "侧边栏方案入口缺少: {needle}");
        }
        assert!(
            code.contains(".when_some(profile_entry, |bar, entry| bar.child(entry))"),
            "方案入口必须挂在侧边栏底部"
        );
        // 左下角那一块要带「模组预设方案」标题，让用户一眼知道它是什么。
        let entry_start = code
            .find("fn profile_entry(")
            .expect("应有左下角方案入口");
        let entry_end = code[entry_start..]
            .find("/// API 安装进度条")
            .map(|offset| entry_start + offset)
            .unwrap_or(code.len());
        let entry_view = &code[entry_start..entry_end];
        assert!(
            entry_view.contains(".child(\"模组预设方案\")")
                && entry_view.contains(".text_size(px(14.))")
                && entry_view.contains(".child(name)"),
            "左下角按钮内应有大字「模组预设方案」标题 + 已应用方案名"
        );
        assert!(
            !entry_view.contains("个 Mod ·"),
            "左下角不应再显示「X 个 Mod · 已应用」那行小字"
        );
        // 左下角展示已应用方案，而不是弹窗里当前选中的方案。
        let summary_start = code
            .find("fn profile_entry_summary(")
            .expect("应有左下角展示数据的汇总函数");
        let summary_end = code[summary_start..]
            .find("/// 侧边栏底部的「模组预设方案」入口")
            .map(|offset| summary_start + offset)
            .unwrap_or(code.len());
        let summary = &code[summary_start..summary_end];
        assert!(
            summary.contains("state.applied_hollow_profile()")
                && summary.contains("profile_mod_count(")
                && !summary.contains("hollow_current_profile.trim()"),
            "左下角必须展示已应用方案的名字与它目录里的 Mod 数"
        );
        // 侧边栏「本地模组」徽章必须和本地页一样只数当前方案名下的 Mod，
        // 否则切到空方案后会出现「左边 3、右边 0」。
        assert!(
            code.contains("self.state.profile_local_mods().len()"),
            "侧边栏本地模组计数必须按当前方案统计"
        );

        // 弹窗：卡片网格 + 底部状态；编辑统一走独立弹窗。
        for needle in [
            "fn profile_card(",
            "fn profile_new_card(",
            "fn profile_edit_modal(",
            "id(\"profile-new-card\")",
            "id(\"btn-profile-close\")",
            "id(\"btn-profile-edit-close\")",
            "id(\"btn-profile-commit\")",
            "id(\"btn-profile-cancel\")",
            "track_scroll(&scroll)",
            "Scrollbar::new(scroll, drag)",
            "this.toggle_profile_selection(&select_name, cx)",
            "this.apply_hollow_profile(&apply_name, cx)",
            "DialogAction::DeleteProfiles(",
            "id(\"btn-profile-edit\")",
            "id(\"btn-profile-copy\")",
            "id(\"btn-profile-delete\")",
            "id(\"btn-profile-apply\")",
        ] {
            assert!(code.contains(needle), "方案弹窗缺少接线: {needle}");
        }
        // 顶部蓝色「新建方案」按钮已移除，新建入口只保留网格末尾的虚位卡。
        assert!(
            !code.contains("id(\"btn-profile-new\")"),
            "顶部蓝色新建按钮应移除，改由网格里的「新建方案」卡片承担"
        );
        // 卡片网格恒定渲染；新建/编辑都走独立弹窗，不再有原地草稿卡。
        assert!(
            code.contains("let new_card = self.profile_new_card(cx).into_any_element()")
                && !code.contains("self.profile_draft_card(cx)")
                && !code.contains("if editing_new {"),
            "卡片网格应恒定，新建草稿改走独立编辑弹窗"
        );
        assert!(
            code.contains("root = root.child(self.profile_edit_modal(cx))")
                && code.contains("if self.profile_editor.is_some() {"),
            "编辑弹窗必须浮在卡片网格之上"
        );
        // 已应用按钮应为灰色不可点样式，并带图标。
        assert!(
            code.contains("btn_profile_apply_disabled(\"已应用\", \"check\")")
                && !code.contains("btn(\"已应用\", Btn::Success)"),
            "「已应用」按钮应为灰色带图标按钮而不是绿色"
        );
        // 新方案按创建顺序追加到末尾，不插队。
        assert!(
            code.contains(".hollow_profiles.push(profiles::Profile {")
                && !code.contains(".hollow_profiles.insert(0, profiles::Profile {"),
            "新建方案应追加到末尾以保持创建顺序"
        );
        assert!(
            code.contains("fn close_profile_modal(") && code.contains("this.close_profile_modal(cx)"),
            "方案弹窗必须能关：按钮与 Esc 共用同一个入口"
        );
        assert!(
            code.contains("if this.profile_editor.is_some() {"),
            "Esc 应先退出编辑弹窗，再关弹窗"
        );

        // 卡片只展示名称 / 说明 / 统计与选中高亮，不再内嵌操作按钮。
        let card_start = code.find("fn profile_card(").expect("应有方案卡");
        let card_end = code.find("fn profile_edit_modal(").unwrap_or(code.len());
        let card = &code[card_start..card_end];
        assert!(
            card.contains("(\"profile-name\", index)") && card.contains("(\"profile-desc\", index)"),
            "方案卡应展示名称 / 说明"
        );
        assert!(
            !card.contains("btn-profile-edit")
                && !card.contains("btn-profile-copy")
                && !card.contains("btn-profile-delete")
                && !card.contains("btn-profile-apply")
                && !card.contains("btn-profile-export-share")
                && !card.contains("btn_profile_action("),
            "卡片内不应再放操作按钮，按钮统一移到底部操作栏"
        );
        // 底部独立操作栏：选中方案后才出现，未选中隐藏。
        let bar_start = code.find("fn profile_action_bar(").expect("应有底部操作栏");
        let bar_end = code.find("fn close_profile_modal(").unwrap_or(code.len());
        let bar = &code[bar_start..bar_end];
        assert!(
            bar.contains("btn_icon(\"编辑\", \"edit\", Btn::Subtle)")
                && bar.contains("btn_icon(\"复制\", \"copy\", Btn::Subtle)")
                && bar.contains("btn_icon(\"导出分享码\", \"share\", Btn::Subtle)")
                && code.contains("btn_icon(\"导入分享码\", \"download\", Btn::Subtle)")
                && bar.contains("btn_profile_action(\"删除\", \"trash\", Btn::Danger)")
                && bar.contains("btn_profile_apply(\"应用\", \"play\")")
                && bar.contains("btn_profile_apply_disabled(\"已应用\", \"check\")")
                && !bar.contains("btn(\"应用\"")
                && !bar.contains("btn(\"编辑\"")
                && !bar.contains("btn(\"删除\""),
            "编辑 / 复制 / 导出分享码 / 导入分享码统一样式，应用为更大更醒目的主按钮"
        );
        assert!(
            bar.contains("row()")
                && bar.contains(".child(edit_btn)")
                && bar.contains(".child(copy_btn)")
                && bar.contains(".child(export_btn)")
                && bar.contains(".child(delete_btn)")
                && bar.contains(".child(apply_btn)"),
            "操作栏里编辑 / 复制 / 导出分享码 / 删除 / 应用统一排在同一行"
        );
        assert!(
            code.contains("when_some(action_bar") && code.contains("let action_bar = selected"),
            "底部操作栏只在选中方案时出现，未选中不渲染"
        );
        assert!(
            !card.contains("let editing_this")
                && !card.contains(".child(name_field)")
                && !card.contains(".child(desc_field)")
                && !card.contains("id(\"btn-profile-commit\")")
                && !card.contains("id(\"btn-profile-cancel\")"),
            "方案卡内不应再有原地编辑的输入框与保存/取消"
        );
        assert!(
            card.contains("toggle_profile_selection") && card.contains("on_click("),
            "点卡片应切换选中状态"
        );
        // 卡片紧凑三列：任何状态都固定 288×148；16px 圆角 / 内边距，标题 18px。
        assert!(
            card.contains(".w(px(PROFILE_CARD_WIDTH))")
                && card.contains(".h(px(card_height))")
                && card.contains(".rounded(px(16.))")
                && card.contains(".p(px(16.))"),
            "方案卡应为三列尺寸，保留 16px 圆角"
        );
        assert!(
            code.contains("const PROFILE_CARD_WIDTH: f32 = 288.;")
                && code.contains("const PROFILE_CARD_HEIGHT: f32 = 148.;")
                && !code.contains("PROFILE_SELECTED_CARD_HEIGHT"),
            "三列网格尺寸常量应齐全，选中卡不得再单独加高"
        );
        assert!(
            card.contains(".text_size(px(18.))")
                && card.contains(".line_height(px(22.))")
                && card.contains(".h(px(44.))")
                && !card.contains(".h(px(54.))"),
            "标题应放大到 18px，说明行距加宽到 22px、2 行"
        );
        // 操作栏按钮都作用于选中的这张卡：顺序 编辑 → 复制 → 导出分享码 → 删除 → 应用。
        for needle in [
            "id(\"btn-profile-edit\")",
            "id(\"btn-profile-copy\")",
            "id(\"btn-profile-export-share\")",
            "id(\"btn-profile-delete\")",
            "id(\"btn-profile-apply\")",
            "this.begin_profile_edit(&edit_name, cx)",
            "this.duplicate_profile(&copy_name, cx)",
            "this.open_profile_share_export(&export_name, cx)",
            "this.apply_hollow_profile(&apply_name, cx)",
            "this.confirm_delete_profiles(delete_names.clone(), cx)",
            "btn_profile_apply_disabled(\"已应用\", \"check\")",
        ] {
            assert!(bar.contains(needle), "底部操作栏按钮缺少: {needle}");
        }
        let bar_edit_at = bar.find("id(\"btn-profile-edit\")").unwrap_or(usize::MAX);
        let bar_copy_at = bar.find("id(\"btn-profile-copy\")").unwrap_or(usize::MAX);
        let bar_export_at = bar.find("id(\"btn-profile-export-share\")").unwrap_or(usize::MAX);
        let bar_delete_at = bar.find("id(\"btn-profile-delete\")").unwrap_or(0);
        let bar_apply_at = bar.find("id(\"btn-profile-apply\")").unwrap_or(usize::MAX);
        assert!(
            bar_edit_at < bar_copy_at
                && bar_copy_at < bar_export_at
                && bar_export_at < bar_delete_at
                && bar_delete_at < bar_apply_at,
            "底部操作栏按钮顺序应为：编辑 → 复制 → 导出分享码 → 删除 → 应用"
        );
        let overlay_start = code
            .find("fn profile_overlay(")
            .expect("应有方案弹窗");
        let overlay_end = code
            .find("fn profile_mod_total(")
            .map(|offset| offset)
            .unwrap_or(code.len());
        let overlay = &code[overlay_start..overlay_end];
        assert!(
            overlay.contains("when_some(action_bar") && overlay.contains("profile_action_bar("),
            "方案弹窗底部应在选中方案后渲染独立操作栏"
        );
        assert!(
            !overlay.contains("row_heights")
                && !overlay.contains("PROFILE_SELECTED_CARD_HEIGHT")
                && !overlay.contains("row_tops")
                && !overlay.contains("hovered_card"),
            "选中卡不得撑高所在行，悬停也不得替换或拉长卡片"
        );
        assert!(
            overlay.contains("profile_hover_pos")
                && overlay.contains("let tooltip = hovered_desc")
                && overlay.contains("let max_w = 320.;"),
            "悬停说明应浮在光标旁，而不是撑开卡片"
        );
        // 点卡片只单选：再点同一张取消，点另一张换过去；只动界面状态，不碰磁盘。
        let toggle_start = code
            .find("pub fn toggle_profile_selection(")
            .expect("应有选中切换入口");
        let toggle_end = code[toggle_start..]
            .find("pub fn begin_profile_new(")
            .map(|offset| toggle_start + offset)
            .unwrap_or(code.len());
        let toggle = &code[toggle_start..toggle_end];
        assert!(
            !toggle.contains("apply_hollow_profile(") && !toggle.contains("switch_to("),
            "选中方案只做界面标记，不能顺手切换 Mods 目录"
        );
        assert!(
            toggle.contains("self.profile_selected.clear()")
                && toggle.contains("self.profile_selected.insert(name.to_string())")
                && toggle.contains("let was_only"),
            "点卡片应单选 / 再点取消选中"
        );
        // 多选功能彻底移除：不再有「多选」按钮和切换入口。
        assert!(
            !code.contains("profile_multi_select")
                && !code.contains("toggle_profile_multi_select")
                && !overlay.contains("btn-profile-multi"),
            "卡片选择只保留单选，不再提供多选模式"
        );
        // 编辑弹窗里必须有名称 / 说明两个输入框与保存/取消。
        let modal_start = code.find("fn profile_edit_modal(").expect("应有编辑弹窗");
        let modal_end = code[modal_start..]
            .find("/// 网格里的「新建方案」虚位卡")
            .map(|offset| modal_start + offset)
            .unwrap_or(code.len());
        let modal = &code[modal_start..modal_end];
        for needle in [
            ".child(name_field)",
            ".child(desc_field)",
            "id(\"btn-profile-commit\")",
            "id(\"btn-profile-cancel\")",
            "this.commit_profile_edit(cx)",
            "this.cancel_profile_edit(cx)",
            ".h(px(200.)).child(desc_field)",
            "还能输入 {remaining} 字",
            "PROFILE_DESC_MAX_CHARS",
            "说明（可选，{PROFILE_DESC_MAX_CHARS} 字以内）",
        ] {
            assert!(modal.contains(needle), "编辑弹窗缺少: {needle}");
        }
        assert!(
            code.contains("profile_desc_field: Entity<TextArea>")
                && code.contains("const PROFILE_DESC_MAX_CHARS: usize = 233;"),
            "方案说明应为多行 TextArea 大输入框，上限 233 字"
        );
        assert!(
            code.contains("description.chars().count() > PROFILE_DESC_MAX_CHARS")
                && !code.contains("description.chars().count() > 100"),
            "保存校验应按 233 字上限"
        );
        // 删除支持批量：删到正在用的方案时先切换，最后一个方案不允许删除。
        let delete_start = code
            .find("pub fn delete_hollow_profiles(")
            .expect("应有删除方案入口");
        let delete_end = code[delete_start..]
            .find("pub fn update_local_mod(")
            .map(|offset| delete_start + offset)
            .unwrap_or(code.len());
        let delete = &code[delete_start..delete_end];
        assert!(
            delete.contains("profile_store::switch_to(")
                && delete.contains("profile_store::remove_profile_dir(")
                && delete.contains("不能删除最后一个方案")
                && !delete.contains("restore_plain_mods("),
            "删除正在使用的方案前应先切换；最后一个方案不允许删除"
        );
        // 单选后选中的卡高亮，同一时间最多一张；选中描边为 1px 主色。
        assert!(
            !card.contains("border_2()")
                && card.contains(".border_color(rgb(if selected { ACCENT } else { PROFILE_CARD_BORDER }))")
                && !card.contains("let selected = is_current;"),
            "选中状态来自单选集合，同一时间高亮一张卡（1px 描边）"
        );
        // 外观照参考网页：基础卡 #171a21 底 / #2a2f3a 细边 / 16px 圆角；
        // 使用中 = 右上角渐变「使用中」斜带（内嵌 PNG，按主题切换）；选中 = 1px 主色描边。
        for needle in [
            "const PROFILE_CARD_BG: u32 = 0x171A21;",
            "const PROFILE_CARD_BORDER: u32 = 0x2A2F3A;",
            "const PROFILE_CARD_TEXT: u32 = 0xE6E8EC;",
            "const PROFILE_CARD_MUTED: u32 = 0x9AA3B2;",
        ] {
            assert!(code.contains(needle), "方案卡配色应与网页一致: {needle}");
        }
        assert!(
            !code.contains("fn profile_badge(")
                && !card.contains("profile_badge(")
                && !card.contains("SUCCESS_SOFT"),
            "不再用胶囊标签表示状态：使用中靠斜带、选中靠描边"
        );
        for needle in [
            "PROFILE_CARD_BG",
            "PROFILE_CARD_BORDER",
            "PROFILE_CARD_TEXT",
            "PROFILE_CARD_MUTED",
        ] {
            assert!(
                card.contains(needle),
                "卡片底色 / 边框 / 标题 / 说明文字必须使用网页同款配色: {needle}"
            );
        }
        assert!(
            card.contains(".when(is_applied, |d| {")
                && card.contains("art/profile-ribbon.png")
                && card.contains("art/profile-ribbon-ss.png")
                && !card.contains("profile-ribbon.svg"),
            "使用中方案应显示按主题切换的渐变「使用中」斜带"
        );
        assert!(
            !card.contains("border_2()")
                && card.contains(".border_1()")
                && card.contains(".border_color(rgb(if selected { ACCENT } else { PROFILE_CARD_BORDER }))"),
            "选中方案改为 1px 主色描边"
        );
        let assets_src = include_str!("assets.rs");
        assert!(
            assets_src.contains("\"profile-ribbon.png\"")
                && assets_src.contains("\"profile-ribbon-ss.png\""),
            "两套主题的斜带图片资源必须注册进 AssetSource"
        );
        assert!(
            !assets_src.contains("\"profile-ribbon\""),
            "旧的单色斜带 SVG 图标必须移除"
        );
        // 编辑任意方案后必须选中刚编辑的那张卡：提交时把 current 无条件设为编辑结果，
        // 不能只在新名字恰好等于旧 current 时才更新，否则会停留在原当前方案。
        let commit_start = code
            .find("pub fn commit_profile_edit(")
            .expect("应有编辑保存入口");
        let commit_end = code[commit_start..]
            .find("/// Mod 被删除后")
            .map(|offset| commit_start + offset)
            .unwrap_or(code.len());
        let commit = &code[commit_start..commit_end];
        let edit_at = commit
            .find("action = \"已更新\";")
            .expect("应有编辑现有方案分支");
        let edit_end = commit[edit_at..]
            .find("match self.state.save_profiles()")
            .map(|offset| edit_at + offset)
            .unwrap_or(commit.len());
        let edit_branch = &commit[edit_at..edit_end];
        assert!(
            edit_branch.contains(
                "self.state.hollow_current_profile = self.state.hollow_applied_profile.clone();"
            ) && !edit_branch.contains("if self.state.hollow_current_profile == old_name {"),
            "编辑后 current 跟着已应用方案走，不能编辑哪套就切到哪套"
        );
        assert!(
            edit_branch.contains("if self.state.hollow_applied_profile == old_name {"),
            "已应用方案只在重命名自身时跟随，不应因编辑其它方案而改变"
        );
        assert!(
            card.contains("div()") && code.contains(".bg(rgb(BG))"),
            "方案卡底色用网页配色，弹窗面板用页面底色 BG 以拉开层次"
        );
        let stat_row = code
            .split("fn profile_stat_row")
            .nth(1)
            .and_then(|rest| rest.split("fn profile_card").next())
            .unwrap_or("");
        assert!(
            stat_row.contains("emoji(\"📦\")")
                && !stat_row.contains("emoji(\"⚡\")")
                && !stat_row.contains("个启用"),
            "统计行只保留 📦 与「个 mod」，不再显示启用数"
        );

        // 本地页不该再出现任何方案条残留。
        let local = include_str!("pages/local.rs");
        let local = local.split("#[cfg(test)]").next().unwrap_or(local);
        for banned in [
            "hollow_profile_row",
            "profile-select",
            "profile_menu_open",
            "当前应用的方案：",
            "profile_select_bounds",
        ] {
            assert!(!local.contains(banned), "本地页方案条已移到弹窗，不该残留: {banned}");
        }
        assert!(!code.contains("profile_menu_open"), "旧下拉开关必须彻底移除");
        assert!(
            !code.contains("profile_select_bounds"),
            "旧下拉的 bounds 测量必须彻底移除"
        );
    }

    #[test]
    fn silk_profiles_are_wired_like_hollow_profiles() {
        let app = include_str!("app.rs");
        let code = app.split("#[cfg(test)]").next().unwrap_or(app);
        for needle in [
            "pub fn apply_silk_profile(",
            "fn commit_silk_profile_edit(",
            "pub fn delete_silk_profiles(",
            "fn reconcile_removed_silk_profile_dirs(",
            "fn silk_profile_entry_summary(",
            "profile_store::enter_silk_profile_mode(",
            "profile_store::ensure_silk_layout(",
            "profile_store::switch_silk_to(",
            "profile_store::remove_silk_profile_dir(",
            "不能删除最后一个方案",
            "Self::capture_silk_profile_dirs(",
            "LocalWatchChange::SilkProfileDirsRemoved(",
        ] {
            assert!(code.contains(needle), "丝之歌方案功能缺少: {needle}");
        }
        assert!(
            !code.contains("profile_store::restore_silk_plain_mods("),
            "丝之歌也不再有恢复普通 BepInEx 的路径"
        );
        assert!(
            code.contains("let profile_entry = Some(self.profile_entry(cx));")
                && !code.contains("(!is_silk).then(|| self.profile_entry(cx))"),
            "两款游戏的侧边栏都应常驻方案入口"
        );
        assert!(
            code.contains("self.state.silk_profiles.clone()")
                && code.contains("self.state.silk_applied_profile.trim().to_string()")
                && code.contains("self.state.silk_profile_mod_count("),
            "方案弹窗与卡片统计必须按当前游戏读取丝之歌方案"
        );
        assert!(
            code.contains("this.reconcile_removed_silk_profile_dirs(&removed_silk_profile_dirs)"),
            "本地轮询应同步外部删除的丝之歌方案目录"
        );
        let boot_start = code.find("pub fn boot(").expect("应有启动入口");
        let boot_end = code[boot_start..]
            .find("fn search_field_with_clear(")
            .map(|offset| boot_start + offset)
            .unwrap_or(code.len());
        let boot = &code[boot_start..boot_end];
        assert!(
            boot.contains("self.state.ensure_silk_profile_layout()")
                && boot.contains("self.state.ensure_hollow_profile_layout()"),
            "启动时应自动补默认方案并按已应用方案校正两款游戏的联接"
        );
    }

    #[test]
    fn silk_profile_state_helpers_track_applied_and_count() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "km-silk-profile-state-{}-{nanos}",
            std::process::id()
        ));
        let a = root.join("KMProfiles/A/BepInEx/plugins/Alpha");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::write(a.join("Alpha.dll"), b"dll").unwrap();
        let b = root.join("KMProfiles/B/BepInEx/plugins/Beta");
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(b.join("Beta.dll"), b"dll").unwrap();
        std::fs::write(root.join("KMProfiles/B/BepInEx/plugins/Loose.dll"), b"dll").unwrap();

        let mut state = AppState::load();
        state.silksong_game_path = root.to_string_lossy().into_owned();
        state.silk_profiles = vec![
            profiles::Profile::new("A", ""),
            profiles::Profile::new("B", ""),
        ];
        state.silk_current_profile = "B".into();
        state.silk_applied_profile = "B".into();
        assert_eq!(
            state.applied_silk_profile().map(|p| p.name.as_str()),
            Some("B")
        );
        assert_eq!(state.silk_profile_mod_count("A"), 1);
        assert_eq!(state.silk_profile_mod_count("B"), 2);

        state.silk_applied_profile.clear();
        state.silk_current_profile = "A".into();
        assert!(state.applied_silk_profile().is_none());
        assert_eq!(
            state.current_silk_profile().map(|p| p.name.as_str()),
            Some("A")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn bottom_left_entry_shows_applied_profile_and_counts_its_dir() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "km-profile-entry-{}-{nanos}",
            std::process::id()
        ));
        // A 目录 1 个 Mod，B 目录 2 个 Mod。
        for (profile, mods) in [("A", &["Alpha"][..]), ("B", &["Alpha", "Beta"][..])] {
            let dir = root
                .join("hollow_knight_Data/Managed/KMProfiles")
                .join(profile);
            for name in mods {
                let mod_dir = dir.join(name);
                std::fs::create_dir_all(&mod_dir).unwrap();
                std::fs::write(mod_dir.join(format!("{name}.dll")), b"dll").unwrap();
            }
        }

        let mut state = AppState::load();
        state.game_path = root.to_string_lossy().into_owned();
        state.hollow_profiles = vec![
            profiles::Profile {
                name: "A".into(),
                description: String::new(),
                mods: Vec::new(),
            },
            profiles::Profile {
                name: "B".into(),
                description: String::new(),
                mods: Vec::new(),
            },
        ];
        state.hollow_current_profile = "B".into();
        state.hollow_applied_profile = "B".into();

        // 显示已应用方案 B，并数它自己目录里的 2 个 Mod。
        assert_eq!(
            AppRoot::profile_entry_summary(&state),
            ("B".to_string(), 2, true)
        );

        // 尚未应用过任何方案时退回当前方案，并显示「未应用」。
        state.hollow_applied_profile.clear();
        state.hollow_current_profile = "A".into();
        assert_eq!(
            AppRoot::profile_entry_summary(&state),
            ("A".to_string(), 1, false)
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn local_filtered_update_stays_on_local_page_for_both_games() {
        let hk = include_str!("pages/local.rs");
        let hk = hk.split("#[cfg(test)]").next().unwrap_or(hk);
        assert!(
            hk.contains("this.update_local_mod(&name_for_update, cx)"),
            "空洞骑士本地列表（含「有更新」筛选）必须走原地更新入口"
        );
        assert!(
            !hk.contains("this.install_online_named("),
            "列表行不能再绕过原地入口自行安装"
        );

        let silk = include_str!("pages/silksong.rs");
        let silk = silk.split("#[cfg(test)]").next().unwrap_or(silk);
        assert!(
            silk.matches("this.update_local_silk_mod(").count() >= 1,
            "丝之歌本地详情更新必须走原地更新入口"
        );
        let silk_local = &silk[..silk
            .find("pub(crate) fn silk_online_view(")
            .expect("应能定位丝之歌在线页起点")];
        assert!(
            !silk_local.contains("this.update_silk("),
            "丝之歌本地更新不能再绕过原地入口"
        );

        let app = include_str!("app.rs");
        let code = app.split("#[cfg(test)]").next().unwrap_or(app);
        for entry in ["pub fn update_local_mod(", "pub fn update_local_silk_mod("] {
            let start = code.find(entry).expect("应有本地原地更新入口");
            let end = start + code[start..]
                .find("\n    /// ")
                .unwrap_or_else(|| code[start..].len());
            let block = &code[start..end];
            assert!(
                block.contains("let page = self.state.page;")
                    && block.contains("if self.state.page != page {")
                    && block.contains("self.state.page = page;"),
                "本地更新入口必须把页面锁回进来时的本地页"
            );
            assert!(
                !block.contains("Page::Online"),
                "本地更新入口不得切到在线模组页"
            );
        }
    }

    #[test]
    fn local_rows_drop_outdated_badge_for_both_games() {
        let hk = include_str!("pages/local.rs");
        let hk = hk.split("#[cfg(test)]").next().unwrap_or(hk);
        let row_start = hk
            .find("for (index, ((name, cn, is_enabled")
            .expect("应有空洞骑士本地行循环");
        let row_end = hk[row_start..]
            .find("row_elements.push(")
            .map(|offset| row_start + offset)
            .unwrap_or(hk.len());
        assert!(
            !hk[row_start..row_end].contains("待更新"),
            "空洞骑士本地行不得再有「待更新」文字徽章，有更新只由「更新」按钮表达"
        );

        let silk = include_str!("pages/silksong.rs");
        let silk = silk.split("#[cfg(test)]").next().unwrap_or(silk);
        let silk_local = &silk[..silk
            .find("pub(crate) fn silk_online_view(")
            .expect("应能定位丝之歌在线页起点")];
        assert!(
            !silk_local.contains("待更新"),
            "丝之歌本地行同样不得出现「待更新」文字徽章"
        );
    }

    #[test]
    fn download_pill_counts_dependency_packages_and_shows_dependency_name() {
        let app = include_str!("app.rs");
        let app_code = app.split("#[cfg(test)]").next().unwrap_or(app);
        // 安装后端把「依赖 + 本体」的顺序交给界面。
        assert!(
            app_code.contains("enum InstallEvent") && app_code.contains("enum SilkEvent")
                && app_code.matches("Plan(String, Vec<String>)").count() == 2,
            "安装事件必须带安装计划（依赖在前、本体在后）"
        );
        let online_install = include_str!("backend/online_install.rs");
        let online_install = online_install
            .split("#[cfg(test)]")
            .next()
            .unwrap_or(online_install);
        assert!(
            online_install.contains("on_plan(tasks.iter().map(|t| t.name.clone()).collect())"),
            "空洞骑士安装要把计划里的英文原名交给界面"
        );
        assert!(
            !online_install.contains("display_name()")
                && app_code.contains("current: target.name.clone()"),
            "空洞骑士下载进度条默认显示英文原名，不用中文译名"
        );
        let thunderstore = include_str!("backend/thunderstore.rs");
        let thunderstore = thunderstore.split("#[cfg(test)]").next().unwrap_or(thunderstore);
        assert!(
            thunderstore.contains("on_plan(order.iter().map(|m| m.name.clone()).collect())"),
            "丝之歌安装要把计划里的包名交给界面"
        );

        // 列表与详情里的进度胶囊按计划算序号，并显示当前正在下的包名（可能是依赖）。
        let online = include_str!("pages/online.rs");
        let local = include_str!("pages/local.rs");
        let silk = include_str!("pages/silksong.rs");
        for (file, code, needle) in [
            (
                "pages/online.rs",
                online,
                "task.pill_position(self.state.online_task_position(&name))",
            ),
            ("pages/online.rs", online, "task.current_name()"),
            (
                "pages/local.rs",
                local,
                "task.pill_position(self.state.online_task_position(&name))",
            ),
            (
                "pages/silksong.rs",
                silk,
                "task.pill_position(self.state.silk_task_position(&key))",
            ),
            ("pages/silksong.rs", silk, "task.current_name()"),
        ] {
            let code = code.split("#[cfg(test)]").next().unwrap_or(code);
            assert!(code.contains(needle), "{file} 须按安装计划显示进度序号与当前包名");
        }
    }

    #[test]
    fn local_rows_show_progress_while_update_is_downloading() {
        let hk = include_str!("pages/local.rs");
        let hk = hk.split("#[cfg(test)]").next().unwrap_or(hk);
        assert!(hk.contains("state.online_task_for"), "本地行须按归一化名字查下载任务");
        let hk_dl = hk
            .find("let downloading = if row_downloading")
            .expect("空洞骑士本地行应有行尾下载进度块");
        let hk_block = &hk[hk_dl..hk_dl + 1600];
        assert!(
            hk_block.contains("status_download_pill(")
                && hk_block.contains("mod-row-pause")
                && hk_block.contains("mod-row-cancel"),
            "本地行下载中须在行尾显示带序号的蓝色进度胶囊与暂停 / 取消按钮（与在线模组一致）"
        );
        assert!(!hk.contains("task_progress(&task)"), "本地详情不再单独摆进度条");

        let silk = include_str!("pages/silksong.rs");
        let silk = silk.split("#[cfg(test)]").next().unwrap_or(silk);
        assert!(
            silk.contains("let row_task = self.state.silk.tasks.get(&key)"),
            "丝之歌本地行应按 key 查下载任务"
        );
        let silk_dl = silk
            .find("let downloading = if row_downloading")
            .expect("丝之歌本地行应有行尾下载进度块");
        let block = &silk[silk_dl..silk_dl + 1600];
        assert!(
            block.contains("status_download_pill(")
                && block.contains("silk-local-row-pause")
                && block.contains("silk-local-row-cancel"),
            "丝之歌本地行须在行尾显示下载进度胶囊与暂停 / 取消按钮"
        );
        assert!(!silk.contains("task_progress(&task)"), "丝之歌本地详情不再单独摆进度条");
    }

    #[test]
    fn toast_auto_dismisses_and_header_survives_drawer() {
        let src = include_str!("app.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        // toast 必须有统一入口，设置后 3 秒自动清空；笔记保存走该入口而非直接常驻赋值。
        let toast_start = code.find("fn show_toast(").expect("应有统一 toast 入口");
        let toast_end = toast_start + code[toast_start..]
            .find("fn save_note_editor(")
            .expect("应能定位后续函数");
        let toast_fn = &code[toast_start..toast_end];
        assert!(toast_fn.contains("Duration::from_secs(3)"), "toast 应在 3 秒后消失");
        assert!(toast_fn.contains("this.state.toast = None"), "到时须清空 toast");
        let save_start = code.find("fn save_note_editor(").unwrap();
        let save_end = save_start + code[save_start..].find("/// ").unwrap_or(2000);
        let save_fn = &code[save_start..save_end];
        assert!(save_fn.contains("self.show_toast(\"笔记已保存\", cx)"),
            "笔记保存提示须走自动消失入口，不能常驻");
        assert!(!save_fn.contains("self.state.toast = Some"),
            "笔记保存不得再直接常驻赋值 toast");

        // header 分左右两区：左侧可裁剪、右侧操作区固定不收缩，保证抽屉展开时「赞赏支持」不被盖。
        let header_start = code.find("fn header(").expect("应有共用标题栏");
        let header_end = header_start + code[header_start..]
            .find("/// 登录弹窗")
            .expect("应能定位标题栏结尾");
        let header = &code[header_start..header_end];
        assert!(header.contains(".flex_shrink_0()") && header.contains(".min_w(px(0.))")
            && header.contains(".overflow_hidden()"),
            "header 左区须可收缩裁剪，避免撑破到抽屉区域");
        assert!(header.contains("page != Page::Online"),
            "在线模组页须隐藏标题旁的小字");
        assert!(header.contains("btn_header_link(\"赞赏\", \"coin\"")
            && header.contains("btn_header_link(\"分享\", \"share\""),
            "顶栏按钮须去掉底色和描边，只保留图标与文字");
        assert!(header.contains("btn_header_link(\"分享\", \"share\"")
            && header.contains("refs::load().share_text()")
            && header.contains("cx.write_to_clipboard(ClipboardItem::new_string(text))"),
            "分享按钮须用分享箭头图标并复制云端 refs.json 里的分享文案");
        let share_click = &header[header.find("\"btn-share\"").unwrap()..];
        let share_click = &share_click[..share_click.find("})),").unwrap_or(share_click.len())];
        assert!(share_click.contains("this.state.dialog = Some(Dialog")
            && share_click.contains("分享文案已复制")
            && share_click.contains("快分享给好友"),
            "点分享后须弹出已复制提示弹窗");
        assert!(!share_click.contains("show_toast("),
            "分享提示走弹窗，不要在日志坞显示绿色 toast 文字");
        let reward_at = header.find("\"btn-reward\"").expect("应有赞赏按钮");
        let contact_at = header.find("\"btn-contact\"").expect("应有联系我按钮");
        let share_at = header.find("\"btn-share\"").expect("应有分享按钮");
        let notice_at = header.find("\"btn-notice\"").expect("应有通知按钮");
        let update_at = header.find("\"btn-update\"").expect("应有更新按钮");
        assert!(
            notice_at < reward_at && reward_at < contact_at && contact_at < share_at,
            "联系我按钮应排在赞赏之后、分享之前，分享固定顶栏最后"
        );
        assert!(
            header.contains("body: CONTACT_TEXT.to_string()")
                && header.contains("confirm_label: Some(CONTACT_BUTTON.to_string())")
                && header.contains("DialogAction::OpenUrl(CONTACT_URL.to_string())"),
            "联系我弹窗文案与 QQ 文档链接须直接内置在软件里"
        );
        assert!(
            code.contains("const CONTACT_URL: &str =")
                && code.contains("https://docs.qq.com/aio/DU2VHWGF0R2NtUWRI?opennew=1")
                && !code.contains("launch::open_url(&url)"),
            "联系我按钮打开 QQ 文档原始链接，不走代理/镜像"
        );
        for label in ["更新", "通知", "赞赏", "联系我", "分享"] {
            assert!(
                header.contains(&format!("btn_header_link(\"{label}\"")),
                "顶栏存在按钮：{label}"
            );
        }
        assert!(!header.contains("\"btn-guide\""), "顶栏不再有教程按钮");
        assert!(!header.contains("btn_header_link(\"教程\""), "顶栏教程按钮已移除");
        assert!(update_at > 0);
        // 之前丝之歌分支的 Page::Local 写了 unreachable!()，从空洞骑士本地页切到丝之歌会直接闪退。
        assert!(!header.contains("unreachable!"),
            "header 覆盖所有页面，丝之歌本地模组页也不能 panic");
    }

    #[test]
    fn window_titlebar_shows_app_version() {
        let main = include_str!("main.rs");
        let code = main.split("#[cfg(test)]").next().unwrap_or(main);
        assert!(
            code.contains("format!(\"KnightModder v{}\", app::APP_VERSION)"),
            "系统标题栏须显示 KnightModder 与当前软件版本，且直接复用 APP_VERSION"
        );
    }

    #[test]
    fn silk_install_accepts_listing_item_without_download_url() {
        let src = include_str!("app.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let start = code
            .find("pub fn install_silk(")
            .expect("应有丝之歌安装入口");
        let end = code
            .find("pub fn toggle_silk_pause(")
            .expect("应能定位安装入口末尾");
        let block = &code[start..end];
        assert!(
            !block.contains("下载信息尚未加载完成"),
            "列表项缺少 download_url 时不能再拦截安装"
        );
        assert!(
            block.contains("let Some(item) = item else { return };")
                && block.contains("install_from_thunderstore("),
            "安装应直接交给后端解析包索引/详情缓存"
        );
    }

    #[test]
    fn silk_install_loop_exits_on_worker_disconnect_without_empty_notifies() {
        let src = include_str!("app.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let start = code
            .find("let watch_key = key.clone();")
            .expect("应有丝之歌安装事件循环的看门狗 key");
        let end = code
            .find("pub fn toggle_silk_pause(")
            .expect("应能定位安装入口末尾");
        let block = &code[start..end];
        assert!(
            block.contains("mpsc::TryRecvError::Disconnected")
                && block.contains("events.push(SilkEvent::Done("),
            "后台线程 panic / 通道断开时必须补 Done 并退出，不能让任务永久卡住"
        );
        assert!(
            !block.contains("rx.try_iter()"),
            "try_iter() 会吞掉 Disconnected，禁止再用"
        );
        assert!(
            block.contains("if events.is_empty()"),
            "没有事件时不得 notify，避免多任务并发时每 150ms 叠加整页重绘"
        );
    }

    #[test]
    fn hollow_online_readme_is_cached_through_proxy_without_waiting_for_images() {
        let src = include_str!("app.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        assert!(
            code.contains(
                "pub hollow_online_readmes: HashMap<String, Result<(String, String), String>>"
            ) && code.contains("pub hollow_online_readme_loading: HashSet<String>"),
            "应为空洞骑士在线详情准备按 Mod 名缓存的 README 状态"
        );
        let start = code
            .find("pub fn ensure_hollow_online_readme(")
            .expect("应有空洞骑士在线详情 README 加载入口");
        let end = code
            .find("pub fn toggle_hollow_detail_translate(")
            .expect("应能定位加载入口末尾");
        let block = &code[start..end];
        for needle in [
            "self.hollow_online_readmes.contains_key(&name)",
            "self.hollow_online_readme_loading.contains(&name)",
            "net::fetch_github_file(&repo, \"README.md\")",
            "net::github_raw_base(&source_url)",
            "art::doc_image_targets_for_download(&body)",
            "art::ensure_doc_image(&base, &target)",
            "this.hollow_online_readmes.insert(name.clone(), result)",
            "this.maybe_auto_translate_hollow_detail(&name, cx)",
        ] {
            assert!(block.contains(needle), "README 加载/缓存逻辑缺失: {needle}");
        }
        assert!(
            !block.contains("fetch_document(") && !block.contains("art::ensure_doc_images("),
            "详情页不能再等所有图片下载完才显示正文，应逐张下载逐张刷新"
        );
        let net = include_str!("backend/net.rs");
        let fetch_start = net
            .find("pub fn fetch_github_file(")
            .expect("应有 GitHub 文档拉取函数");
        let fetch = &net[fetch_start..];
        assert!(
            fetch.contains("ghproxy.net")
                && fetch.contains("raw.gitmirror.com")
                && fetch.contains("jsdelivr"),
            "详情 README 必须继续走代理/镜像多源竞速"
        );
    }

    #[test]
    fn readme_images_keep_original_aspect_ratio() {
        let src = include_str!("app.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let start = code
            .find("let file = art::doc_image_file(base_url, &target);")
            .expect("Markdown 渲染应有文档图片分支");
        let end = start + code[start..]
            .find("} else if let Some(quote)")
            .expect("应能定位图片分支末尾");
        let image = &code[start..end];
        assert!(
            image.contains("img(art::doc_image_asset(base_url, &target))")
                && image.contains(".w_full()")
                && image.contains(".h(px(height))")
                && image.contains(".id((\"doc-img\", id))")
                && image.contains("file.is_file()"),
            "图片应按容器宽度和原始比例显示，且必须有 ID 才能播放 GIF"
        );
        assert!(
            image.contains("doc_image_display_height(&file, image_width)")
                && image.contains(".with_loading(")
                && image.contains(".with_fallback("),
            "图片应按真实尺寸渲染，并在解码期间保持空白占位"
        );
        assert!(
            !image.contains("format!(\"图片：") && !image.contains(".h(px(260.))"),
            "不能再有文字占位或固定高度容器"
        );
    }

    #[test]
    fn images_are_not_created_before_cache_exists() {
        let src = include_str!("app.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let html_start = code
            .find("fn doc_html_image_element(")
            .expect("应有 HTML 图片渲染入口");
        let html_end = code
            .find("/// README 渲染（含图片）")
            .expect("应能定位 HTML 图片渲染末尾");
        let html = &code[html_start..html_end];
        assert!(
            html.contains("if !file.is_file()")
                && html.contains("return doc_image_blank().into_any_element()"),
            "文件未下载时不能创建 img()，否则 gpui 会永久缓存加载失败"
        );
        let md_start = code
            .find("let file = art::doc_image_file(base_url, &target);")
            .expect("应有 Markdown 图片分支");
        let md_end = md_start + code[md_start..]
            .find("} else if let Some(quote)")
            .expect("应能定位 Markdown 图片分支末尾");
        let markdown = &code[md_start..md_end];
        assert!(
            markdown.contains("if file.is_file()")
                && markdown.contains("doc_image_blank().into_any_element()"),
            "Markdown 图片同样要等缓存就绪后再创建 img()"
        );
    }

    #[test]
    fn missing_readme_images_have_no_visible_placeholder() {
        let src = include_str!("app.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let start = code
            .find("fn doc_image_blank()")
            .expect("应有空白图片占位入口");
        let end = code
            .find("/// 按容器宽度和图片原始比例算出高度。")
            .expect("应能定位空白图片占位末尾");
        let blank = &code[start..end];
        assert!(
            blank.contains("div().h(px(0.))")
                && !blank.contains(".bg(")
                && !blank.contains(".border")
                && !blank.contains("rounded"),
            "README 图片未加载时不能出现骨架块、描边或黑框"
        );
        assert!(
            !code.contains("doc_image_skeleton")
                && !code.contains("DOC_IMAGE_PLACEHOLDER_H"),
            "不应再保留固定高度骨架占位"
        );
    }

    #[test]
    fn doc_image_height_matches_aspect_ratio() {
        assert!((doc_image_height(300.0, 1920, 1080) - 168.75).abs() < 0.01);
        assert!((doc_image_height(300.0, 600, 600) - 300.0).abs() < 0.01);
        assert_eq!(doc_image_height(300.0, 0, 100), 0.0);
    }

    #[test]
    fn search_observers_ignore_noop_notifications() {
        let src = include_str!("app.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        for needle in [
            "ifthis.state.local_query==query{return;}",
            "ifthis.state.online.query==query{return;}",
            "ifthis.state.silk.query==query{return;}",
            "ifthis.state.silk.local_query==query{return;}",
        ] {
            assert!(
                compact.contains(needle),
                "搜索框无变化通知不能再关闭详情: {needle}"
            );
        }
    }

    #[test]
    fn all_search_fields_have_clear_button() {
        let app = include_str!("app.rs");
        let app_code = app.split("#[cfg(test)]").next().unwrap_or(app);
        assert!(
            app_code.contains("pub(crate) fn search_field_with_clear(")
                && app_code.contains("field.clear(cx)"),
            "搜索框清空按钮应走 TextField::clear"
        );
        assert!(
            app_code.contains(".child(clear_button)")
                && !app_code.contains(".when(has_text, |d| d.child(clear_button))"),
            "X 按钮必须始终显示，不能再依赖 has_text 条件渲染"
        );
        assert_eq!(
            app_code.matches("TextField::new(\"搜索").count(),
            4,
            "四个搜索框都要接入 X 清空按钮"
        );
        assert_eq!(
            app_code.matches(".with_right_padding(px(30.))").count(),
            4,
            "四个搜索框都要为框内圆形按钮预留空间"
        );
        let clear_start = app_code
            .find("let clear_button = div()")
            .expect("应有清除按钮定义");
        let clear_end = clear_start
            + app_code[clear_start..]
                .find(".child(icon(\"close\"")
                .expect("应能定位清除按钮末尾");
        let clear = &app_code[clear_start..clear_end];
        for needle in [
            ".right(px(6.))",
            ".top(px(6.))",
            ".rounded_full()",
            ".border_1()",
            ".bg(rgb(",
        ] {
            assert!(clear.contains(needle), "清除按钮缺少圆形按钮样式: {needle}");
        }
        assert!(
            app_code.contains("div().relative().w_full().child(field).child(clear_button)")
                && !app_code.contains(".child(div().pr(px(28.)).child(field))"),
            "X 按钮必须画在输入框内部，不能再靠外层 padding 挤到框外"
        );
        let local = include_str!("pages/local.rs");
        let online = include_str!("pages/online.rs");
        let silk = include_str!("pages/silksong.rs");
        let uses = local.matches("search_field_with_clear(").count()
            + online.matches("search_field_with_clear(").count()
            + silk.matches("search_field_with_clear(").count();
        assert_eq!(uses, 4, "四个搜索框都要接入 X 清空按钮");
    }

    #[test]
    fn doc_html_image_width_respects_percent_and_pixels() {
        assert!((doc_html_image_width(304.0, Some("49%")) - 148.96).abs() < 0.01);
        assert_eq!(doc_html_image_width(304.0, Some("400")), 304.0);
        assert_eq!(doc_html_image_width(304.0, Some("120px")), 120.0);
        assert_eq!(doc_html_image_width(304.0, None), 304.0);
    }

    #[test]
    fn html_img_tags_are_rendered_instead_of_shown_as_text() {
        let src = include_str!("app.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        assert!(
            code.contains("art::parse_html_image(&tag)")
                && code.contains("doc_html_image_element(meta, base_url, image_width)"),
            "行内解析应把 HTML img 渲染成图片"
        );
        assert!(
            !code.contains("child(format!(\"图片："),
            "README 不能再把图片显示成文字占位"
        );
    }

    #[test]
    fn hollow_detail_translate_and_auto_toggle_are_wired() {
        let src = include_str!("app.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        for needle in [
            "pub hollow_detail_translations: HashMap<String, String>",
            "pub hollow_detail_showing_translated: Option<String>",
            "pub hollow_detail_translating: Option<String>",
            "pub(crate) fn markdown_view(",
        ] {
            assert!(code.contains(needle), "详情翻译/图片渲染状态缺失: {needle}");
        }
        let start = code
            .find("pub fn toggle_hollow_detail_translate(")
            .expect("应有空洞详情一键翻译");
        let end = code
            .find("pub fn apply_dialog(")
            .expect("应能定位翻译方法末尾");
        let block = &code[start..end];
        for needle in [
            "crate::backend::translate::translate_markdown_cached(&body)",
            "this.hollow_detail_translations.insert(name.clone(), text)",
            "this.hollow_detail_showing_translated = Some(name.clone())",
            "config::set_hollow_detail_auto_translate(enabled)",
            "pub fn maybe_auto_translate_hollow_detail(",
        ] {
            assert!(block.contains(needle), "一键翻译逻辑缺失: {needle}");
        }
        let config = include_str!("backend/config.rs");
        assert!(config.contains("pub fn hollow_detail_auto_translate()"));
        assert!(config.contains("pub fn set_hollow_detail_auto_translate(enabled: bool)"));
    }

    #[test]
    fn startup_update_payload_opens_dialog_only_for_newer_version() {
        use crate::backend::net::UpdateInfo;

        let current = APP_VERSION;
        let fake = UpdateInfo {
            version: "2.10.2".into(),
            changelog: "修好了下载，界面也更好用了。".into(),
            link: "https://example.com/KnightModder.exe".into(),
            release_page: String::new(),
        };
        let (body, url) = AppRoot::startup_update_payload(&fake, current)
            .expect("发现新版本时应生成弹窗内容");
        assert!(body.contains("v2.10.2"));
        assert!(body.contains("v2.10.1"));
        assert!(body.contains("修好了下载"));
        assert!(url.as_ref().unwrap().contains("example.com"));

        let mut state = crate::state::AppState::load();
        state.dialog = None;
        state.show_update_available(body, url);
        let dialog = state.dialog.as_ref().expect("新版本应自动弹出更新窗口");
        assert_eq!(dialog.title, "发现新版本");
        assert!(dialog.body.contains("v2.10.1"));
        assert!(matches!(
            dialog.action,
            crate::state::DialogAction::ShowQr(_)
        ));

        for older in [current, "2.1.5"] {
            let stale = UpdateInfo {
                version: older.into(),
                changelog: "旧版本不应该弹窗。".into(),
                link: String::new(),
                release_page: String::new(),
            };
            assert!(AppRoot::startup_update_payload(&stale, current).is_none());
        }
    }

    #[test]
    fn version_json_is_well_formed() {
        let text = include_str!("../version.json");
        let value: serde_json::Value =
            serde_json::from_str(text).expect("version.json 必须是合法 JSON");
        // version.json 是外部发布状态（更新日志 / 下载链接），由发布流程单独维护，
        // 不与软件构建版本 APP_VERSION 强制绑定：软件升版本不应改动它。
        let version = value
            .get("version")
            .and_then(|v| v.as_str())
            .expect("version.json 必须有 version 字段");
        assert_eq!(version.split('.').count(), 3, "version 必须是三段式版本号");
        assert!(value.get("changelog").is_some(), "version.json 缺少 changelog");
        assert!(value.get("download_url").is_some(), "version.json 缺少 download_url");
    }

    #[test]
    fn startup_resize_keeps_correct_client_size() {
        let src = include_str!("app.rs");
        let src = src.split("#[cfg(test)]").next().unwrap_or(src);
        let start = src
            .find("fn apply_physical_size(")
            .expect("应有高 DPI 修正");
        let end = start + src[start..]
            .find("mod win32_dpi {")
            .expect("应能定位到 win32 声明");
        let block = &src[start..end];
        assert!(
            block.contains("GetClientRect") && block.contains("GetWindowRect"),
            "必须读取实际客户区/外框尺寸"
        );
        assert!(
            block.contains("if client_w == target_w && client_h == target_h"),
            "客户区已达标时不能再调整窗口，否则启动后会收缩"
        );
        assert!(
            block.contains("outer_w") && block.contains("outer_h"),
            "修正时必须把标题栏与边框尺寸补进外框参数"
        );
    }

    #[test]
    fn silk_filter_labels_are_a_unique_mapping_table() {
        let mut seen = HashSet::new();
        for (english, chinese) in SILK_FILTER_LABELS {
            assert!(seen.insert(*english), "映射表重复 key: {english}");
            assert!(!english.is_empty() && !chinese.is_empty());
        }
    }

    #[test]
    fn silk_filter_label_handles_deprecated_prefix() {
        assert_eq!(silk_filter_label("Sections"), "分区");
        assert_eq!(silk_filter_label("AI Generated"), "人工智能生成");
        assert_eq!(
            silk_filter_label("(Deprecated category) Audio"),
            "（已弃用分类）音频"
        );
        assert_eq!(silk_filter_label("Unknown"), "Unknown");
    }

    #[test]
    fn silk_category_exclude_never_checks_left_box() {
        assert_eq!(silk_category_mark(&[], &[], 7), SilkCategoryMark::None);
        assert_eq!(silk_category_mark(&[7], &[], 7), SilkCategoryMark::Included);
        assert_eq!(silk_category_mark(&[], &[7], 7), SilkCategoryMark::Excluded);
        // 排除状态优先，左侧复选框绝不能被算作选中。
        assert_eq!(silk_category_mark(&[7], &[7], 7), SilkCategoryMark::Excluded);
    }

    #[gpui::test]
    fn ctrl_a_dispatch_selects_visible_local_mods_and_skips_text_fields(
        cx: &mut TestAppContext,
    ) {
        // TestWindow 没有真实平台窗口；跳过仅用于真实高 DPI 屏幕的一次性物理尺寸修正。
        DEBUG_PRINTED.store(true, std::sync::atomic::Ordering::Relaxed);
        let window = cx.add_window(|_, cx| AppRoot::new(cx));
        cx.update(|cx| bind_ctrl_a(cx, &window));

        window
            .update(cx, |root, _, _| {
                root.state.hollow_profiles = vec![profiles::Profile::new("默认方案", "")];
                root.state.hollow_current_profile = "默认方案".into();
                root.state.hollow_profiles[0].mods = vec!["Alpha".into(), "Beta".into()];
                root.state.local_mods = vec![
                    LocalMod {
                        name: "Alpha".into(),
                        enabled: true,
                        is_dir: true,
                        version: "1.0.0".into(),
                        source: crate::backend::mods::ModSource::Manual,
                    },
                    LocalMod {
                        name: "Beta".into(),
                        enabled: false,
                        is_dir: true,
                        version: "2.0.0".into(),
                        source: crate::backend::mods::ModSource::OneClick,
                    },
                ];
                root.state.silk.installed = vec![
                    InstalledRecord {
                        key: "team-Alpha".into(),
                        name: "Alpha".into(),
                        namespace: "team".into(),
                        version: "1.0.0".into(),
                        folder: "Alpha".into(),
                        installed_at: "2026-12-08".into(),
                        framework: false,
                        files: vec![],
                        description: String::new(),
                        readme: String::new(),
                        enabled: true,
                    },
                    InstalledRecord {
                        key: "team-Beta".into(),
                        name: "Beta".into(),
                        namespace: "team".into(),
                        version: "2.0.0".into(),
                        folder: "Beta".into(),
                        installed_at: "2026-12-08".into(),
                        framework: false,
                        files: vec![],
                        description: String::new(),
                        readme: String::new(),
                        enabled: false,
                    },
                ];
            })
            .unwrap();

        for game in [Game::Hollow, Game::Silksong] {
            window
                .update(cx, |root, _, _| {
                    root.state.game = Some(game);
                    root.state.page = Page::Local;
                    root.state.local_query.clear();
                    root.state.local_filter = Filter::All;
                    root.state.silk.local_query.clear();
                    root.state.silk.local_kind = 0;
                    root.state.local_selected.clear();
                    root.state.silk.local_selected.clear();
                })
                .unwrap();

            cx.dispatch_keystroke(window.into(), Keystroke::parse("ctrl-a").unwrap());

            if game == Game::Hollow {
                window
                    .update(cx, |root, _, _| {
                        assert_eq!(root.state.local_selected, vec!["Alpha", "Beta"]);
                        assert!(root.state.silk.local_selected.is_empty());
                    })
                    .unwrap();
            } else {
                window
                    .update(cx, |root, _, _| {
                        assert_eq!(
                            root.state.silk.local_selected,
                            vec!["team-Alpha", "team-Beta"]
                        );
                        assert!(root.state.local_selected.is_empty());
                    })
                    .unwrap();
            }
        }

        // 文本输入框聚焦时，Ctrl+A 应留给输入框自己，不改列表多选。
        window
            .update(cx, |root, window, cx| {
                root.state.game = Some(Game::Hollow);
                root.state.page = Page::Local;
                root.state.local_selected.clear();
                let handle = root.local_search.read(cx).focus_handle().clone();
                window.focus(&handle);
            })
            .unwrap();
        cx.dispatch_keystroke(window.into(), Keystroke::parse("ctrl-a").unwrap());
        window
            .update(cx, |root, _, _| {
                assert!(root.state.local_selected.is_empty());
            })
            .unwrap();

        // 点击列表行/切到本地页会把焦点移回列表，此后 Ctrl+A 必须恢复全选。
        window
            .update(cx, |root, window, _| root.focus_local_list(window))
            .unwrap();
        cx.dispatch_keystroke(window.into(), Keystroke::parse("ctrl-a").unwrap());
        window
            .update(cx, |root, _, _| {
                assert_eq!(root.state.local_selected, vec!["Alpha", "Beta"]);
            })
            .unwrap();
    }

    #[test]
    fn local_watch_diff_reports_only_changed_game() {
        let base = LocalWatchSnapshot {
            hollow: vec![(
                "Alpha".into(),
                true,
                "1.0".into(),
                mods::ModSource::Manual,
            )],
            silk: vec![("team-Alpha".into(), "Alpha".into(), "1.0".into(), true)],
            profile_dirs: Vec::new(),
            silk_profile_dirs: Vec::new(),
        };
        assert!(LocalWatchSnapshot::diff(&base, &base).is_empty());

        let mut hollow = base.clone();
        hollow.hollow[0].1 = false;
        assert_eq!(
            LocalWatchSnapshot::diff(&base, &hollow),
            vec![LocalWatchChange::Hollow]
        );

        let mut silk = base.clone();
        silk.silk.clear();
        assert_eq!(
            LocalWatchSnapshot::diff(&base, &silk),
            vec![LocalWatchChange::Silk]
        );

        let mut both = base.clone();
        both.hollow.clear();
        both.silk[0].3 = false;
        assert_eq!(
            LocalWatchSnapshot::diff(&base, &both),
            vec![LocalWatchChange::Hollow, LocalWatchChange::Silk]
        );

        // 新增方案目录不算变化；已有方案目录消失要报告出来。
        let mut with_profiles = base.clone();
        with_profiles.profile_dirs = vec!["A".into(), "B".into()];
        assert!(LocalWatchSnapshot::diff(&base, &with_profiles).is_empty());
        let mut removed = with_profiles.clone();
        removed.profile_dirs = vec!["B".into()];
        assert_eq!(
            LocalWatchSnapshot::diff(&with_profiles, &removed),
            vec![LocalWatchChange::ProfileDirsRemoved(vec!["A".into()])]
        );
    }

    #[test]
    fn local_watch_detects_externally_deleted_profile_folder() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "km-watch-profiles-{}-{nanos}",
            std::process::id()
        ));
        let managed = root.join("hollow_knight_Data/Managed");
        let profiles_root = managed.join("KMProfiles");
        std::fs::create_dir_all(profiles_root.join("方案A")).unwrap();
        std::fs::create_dir_all(profiles_root.join("方案B")).unwrap();
        std::fs::write(profiles_root.join("note.txt"), b"x").unwrap();
        let game = root.to_string_lossy().to_string();

        let before = LocalWatchSnapshot {
            hollow: Vec::new(),
            silk: Vec::new(),
            profile_dirs: LocalWatchSnapshot::capture_profile_dirs(&game),
            silk_profile_dirs: Vec::new(),
        };
        assert_eq!(before.profile_dirs, vec!["方案A", "方案B"]);

        std::fs::remove_dir_all(profiles_root.join("方案A")).unwrap();
        let after = LocalWatchSnapshot {
            hollow: Vec::new(),
            silk: Vec::new(),
            profile_dirs: LocalWatchSnapshot::capture_profile_dirs(&game),
            silk_profile_dirs: Vec::new(),
        };
        assert_eq!(
            LocalWatchSnapshot::diff(&before, &after),
            vec![LocalWatchChange::ProfileDirsRemoved(vec!["方案A".into()])]
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn local_watcher_reconciles_externally_deleted_profile_dirs() {
        let src = include_str!("app.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        assert!(
            code.contains("Self::capture_profile_dirs(&game_path)")
                && code.contains("LocalWatchChange::ProfileDirsRemoved("),
            "本地轮询必须同时快照 KMProfiles 下的方案目录"
        );
        let start = code
            .find("fn start_local_watcher(")
            .expect("应有本地轮询");
        let end = code[start..]
            .find("/// 真正把主窗口切到目标游戏")
            .map(|offset| start + offset)
            .unwrap_or(code.len());
        let watcher = &code[start..end];
        assert!(
            watcher.contains("this.reconcile_removed_profile_dirs(&removed_profile_dirs)"),
            "轮询发现方案目录消失后应调用方案记录同步"
        );
        let reconcile_start = code
            .find("fn reconcile_removed_profile_dirs(")
            .expect("应有外部删除方案目录时的同步入口");
        let reconcile_end = code[reconcile_start..]
            .find("pub fn delete_hollow_profiles(")
            .map(|offset| reconcile_start + offset)
            .unwrap_or(code.len());
        let reconcile = &code[reconcile_start..reconcile_end];
        for needle in [
            "crate::backend::paths::profile_dir(root, &p.name).exists()",
            ".hollow_profiles",
            ".retain(|p| !gone.iter().any(|name| name == &p.name))",
            "profile_store::ensure_layout(",
            "profiles::DEFAULT_PROFILE_NAME",
            "self.state.hollow_current_profile = self.state.hollow_applied_profile.clone()",
            "self.state.save_profiles()",
        ] {
            assert!(reconcile.contains(needle), "方案目录外部删除同步缺少: {needle}");
        }
        assert!(
            !reconcile.contains("restore_plain_mods("),
            "方案目录外部删除后不应回到普通模式，应补回默认方案"
        );
    }

    #[test]
    fn local_watcher_is_wired_into_boot() {
        let src = include_str!("app.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        assert!(code.contains("self.start_local_watcher(cx)"));
        assert!(code.contains("this.state.refresh_mods()"));
        assert!(code.contains("this.state.refresh_silk_installed()"));
    }

    #[test]
    fn auto_detect_buttons_are_game_specific() {
        let hollow_page = include_str!("pages/home.rs");
        let hollow_code = hollow_page.split("#[cfg(test)]").next().unwrap_or(hollow_page);
        assert!(hollow_code.contains("btn_icon(\"自动检测\", \"refresh\", Btn::Subtle)"), "空洞骑士首页应有自动检测按钮");
        assert!(hollow_code.contains("auto_detect_hollow_dirs(cx)"));
        assert!(!hollow_code.contains("auto_detect_silksong_dirs(cx)"));

        let silk_page = include_str!("pages/silksong.rs");
        let silk_code = silk_page.split("#[cfg(test)]").next().unwrap_or(silk_page);
        assert!(silk_code.contains("btn_icon(\"自动检测\", \"refresh\", Btn::Subtle)"), "丝之歌首页应有自动检测按钮");
        assert!(silk_code.contains("auto_detect_silksong_dirs(cx)"));
        assert!(!silk_code.contains("auto_detect_hollow_dirs(cx)"));

        let src = include_str!("app.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        assert!(code.contains("pub fn auto_detect_hollow_dirs"));
        assert!(code.contains("pub fn auto_detect_silksong_dirs"));
        assert!(!code.contains("detect_all_games"));
        assert!(code.contains("检测出以下《{game_name}》目录，点击路径即可选用："));
        assert!(!code.contains("选择第"));
        assert!(code.contains("path.clone(),\n                DialogAction::UseDetectedDir { game, path }"));
        assert!(code.contains("DialogAction::UseDetectedDir"));
        assert!(code.contains("current.action = action.clone()"));
        assert!(code.contains("self.start_detection(None, cx)"), "启动时应后台预热检测");
        let hollow_click = code
            .find("pub fn auto_detect_hollow_dirs")
            .expect("应有空洞骑士自动检测入口");
        let hollow_scan = code[hollow_click..]
            .find("self.start_detection(Some(Game::Hollow), cx)")
            .expect("点击空洞骑士自动检测必须重新扫描");
        let hollow_tip = code[hollow_click..]
            .find("self.show_detecting(Game::Hollow, cx)")
            .expect("点击空洞骑士自动检测必须显示扫描提示");
        assert!(hollow_scan < hollow_tip, "空洞骑士应先启动扫描再显示提示");

        let silk_click = code
            .find("pub fn auto_detect_silksong_dirs")
            .expect("应有丝之歌自动检测入口");
        let silk_scan = code[silk_click..]
            .find("self.start_detection(Some(Game::Silksong), cx)")
            .expect("点击丝之歌自动检测必须重新扫描");
        let silk_tip = code[silk_click..]
            .find("self.show_detecting(Game::Silksong, cx)")
            .expect("点击丝之歌自动检测必须显示扫描提示");
        assert!(silk_scan < silk_tip, "丝之歌应先启动扫描再显示提示");

        assert!(
            !code.contains("cached_detected_dirs"),
            "点击自动检测不得读取旧缓存"
        );
        assert!(
            code.contains("正在重新扫描《{game_name}》目录，请稍候…"),
            "扫描提示应明确说明正在重新扫描"
        );
        assert!(code.contains("detect_all_once"), "两款游戏应一次遍历同时收集");
    }

    #[test]
    fn empty_hollow_path_is_not_shown_as_version_mismatch() {
        let home = include_str!("pages/home.rs");
        let code = home.split("#[cfg(test)]").next().unwrap_or(home);
        assert!(code.contains("let has_path = !self.state.game_path.is_empty();"));
        assert!(code.contains("let version_line = if !has_path"));
        assert!(code.contains("\"请选择游戏根目录\""));
        assert!(!code.contains("badge(\"未选择\""), "HERO 不再用徽标表达未选择");
        assert!(!code.contains("badge(\"版本不符\""), "HERO 不再用徽标表达版本不符");
        assert!(code.contains("let status_color = if !has_path"));
        let has_path_at = code.find("let has_path").unwrap();
        let empty_hint_at = code.find("请选择游戏根目录").unwrap();
        assert!(has_path_at < empty_hint_at, "未选择路径必须先于空路径提示");

        let online = include_str!("pages/online.rs");
        let online_code = online.split("#[cfg(test)]").next().unwrap_or(online);
        assert!(
            !online_code.contains("版本不符，无法更新"),
            "在线详情不再放安装/更新按钮，也不再需要版本不符提示"
        );
    }

    #[test]
    fn readme_anchor_links_open_github_instead_of_fetching_a_document() {
        let src = include_str!("app.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let start = code
            .find("fn doc_link_element(")
            .expect("应有 README 链接渲染入口");
        let end = code
            .find("fn fetch_document(")
            .expect("应能定位链接渲染末尾");
        let block = &code[start..end];
        assert!(
            block.contains("if click_url.starts_with('#')")
                && block.contains("net::github_web_url(&click_base)")
                && block.contains("let target = format!(\"{repo}{click_url}\")")
                && block.contains("launch::open_url_direct(&target)"),
            "页内锚点应转换为原始 GitHub 网页地址并在浏览器打开"
        );
        assert!(
            block.contains("launch::open_url_direct(&click_url)"),
            "README 普通外链也必须打开原始地址，不能替换成镜像"
        );
        assert!(
            block.contains("click_url.split('#').next()"),
            "相对文档链接带锚点时必须去掉片段再请求"
        );
        let fetch_start = code
            .find("fn fetch_document(")
            .expect("应有文档拉取入口");
        let fetch = &code[fetch_start..];
        assert!(
            fetch.contains("path.split('#').next()"),
            "文档拉取入口也要防住带 # 的路径"
        );
        let net = include_str!("backend/net.rs");
        assert!(
            net.contains("pub(crate) fn github_web_url(")
                && net.contains("\"raw.githubusercontent.com/\""),
            "raw 基准地址必须能还原为 GitHub 网页地址"
        );
    }

    #[test]
    fn document_overlay_never_shows_source_url() {
        let src = include_str!("app.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let start = code
            .find("fn doc_overlay(")
            .expect("应有文档弹窗渲染入口");
        let end = code
            .find("/// 下拉菜单作为最后绘制的浮层")
            .expect("应能定位文档弹窗末尾");
        let block = &code[start..end];
        assert!(
            !block.contains("doc.source.clone()")
                && !block.contains("child(if source.is_empty()")
                && !block.contains("icon(\"cloud\""),
            "教程/关于文档弹窗不能再显示来源网址"
        );
        assert!(
            code.contains("\"链接\".to_string()")
                && !code.contains("{ url.clone() } else { raw_label }"),
            "Markdown 空链接文字不能再回退成原始 URL"
        );
    }

    #[test]
    fn legacy_mod_readme_modal_has_no_entry_point() {
        let app = include_str!("app.rs");
        let app_code = app.split("#[cfg(test)]").next().unwrap_or(app);
        assert!(
            !app_code.contains("pub fn open_mod_readme("),
            "旧的居中 README 弹窗入口应已删除"
        );
        let local = include_str!("pages/local.rs");
        let local_code = local.split("#[cfg(test)]").next().unwrap_or(local);
        assert!(
            !local_code.contains("open_mod_readme")
                && !local_code.contains("btn-local-readme"),
            "本地详情底栏不应再有 README 弹窗按钮"
        );
        let common = include_str!("pages/local_common.rs");
        let common_code = common.split("#[cfg(test)]").next().unwrap_or(common);
        assert!(
            !common_code.contains("fn readme_button("),
            "README 弹窗按钮组件应一并删除"
        );
    }

    #[test]
    fn local_mod_notes_live_in_the_detail_note_drawer() {
        let local = include_str!("pages/local.rs");
        let local_code = local.split("#[cfg(test)]").next().unwrap_or(local);
        let detail_at = local_code.find("pub(crate) fn hollow_local_detail").unwrap();
        let note_at = local_code.find("self.note_entry_button(has_note, cx)").unwrap();
        assert!(note_at > detail_at, "笔记入口必须放在空洞骑士本地详情里");
        assert!(local_code.contains("mods::has_note_data("));
        assert!(
            !local_code.contains("btn-local-note"),
            "详情底栏不再保留笔记按钮，统一走右上角笔记抽屉"
        );
        assert!(!local_code.contains("note_detail_card("));
        assert!(!local_code.contains("编辑笔记") && !local_code.contains("添加笔记"));
        let detail_end = local_code.find("fn apply_local_selection").unwrap_or(local_code.len());
        let detail = &local_code[detail_at..detail_end];
        assert!(!detail.contains("\"我的笔记\""), "笔记不再堆在详情正文最下方");
        assert!(!detail.contains("安装位置："), "笔记下方不要再显示安装位置小字");
        assert!(!detail.contains("点「编辑笔记」"));

        let silk = include_str!("pages/silksong.rs");
        let silk_code = silk.split("#[cfg(test)]").next().unwrap_or(silk);
        let silk_detail_at = silk_code.find("pub(crate) fn silk_local_detail").unwrap();
        let silk_note_at = silk_code.find("self.note_entry_button(has_note, cx)").unwrap();
        assert!(silk_note_at > silk_detail_at, "笔记入口必须放在丝之歌本地详情里");
        assert!(silk_code.contains("mods::has_note_data("));
        assert!(
            !silk_code.contains("btn-silk-note"),
            "丝之歌详情底栏也不再保留笔记按钮"
        );
        assert!(!silk_code.contains("note_detail_card("));
        assert!(!silk_code.contains("\"我的笔记\""));

        let online = include_str!("pages/online.rs");
        let online_code = online.split("#[cfg(test)]").next().unwrap_or(online);
        assert!(
            !online_code.contains("self.note_entry_button(has_note, cx)"),
            "在线详情不要笔记入口，笔记只属于本地模组"
        );

        let silk_online_at = silk_code.find("pub(crate) fn silk_online_detail").unwrap();
        let silk_online = &silk_code[silk_online_at..];
        assert!(
            !silk_online.contains("self.note_entry_button(has_note, cx)"),
            "丝之歌在线详情不要笔记入口，笔记只属于本地模组"
        );

        let detail = include_str!("pages/detail.rs");
        let detail_code = detail.split("#[cfg(test)]").next().unwrap_or(detail);
        assert!(detail_code.contains("pub(crate) fn note_entry_button("));
        assert!(detail_code.contains("detail-note-trigger"));
        assert!(detail_code.contains("\"笔记\""));
        assert!(detail_code.contains("\"note-drawer-edit\""));
        assert!(detail_code.contains("\"note-drawer-delete\""));
        assert!(detail_code.contains("id(\"note-drawer-close\")"));
        assert!(detail_code.contains("\"note-drawer-add\""));
        assert!(detail_code.contains("id(\"note-drawer-backdrop\")"));
        assert!(detail_code.contains("id(\"note-drawer-panel\")"));
        assert!(detail_code.contains("this.state.note_editor = Some(crate::state::NoteEditorState {"));
        assert!(detail_code.contains("mods::split_note(&note)"));
        assert!(detail_code.contains("note_image_asset(&url)"));
        assert!(detail_code.contains("open_note_image_viewer"));
        assert!(detail_code.contains("DialogAction::DeleteNote {"));
        assert!(detail_code.contains("DetailTarget::HollowLocal(_) | DetailTarget::SilkLocal(_)"));
        assert!(
            !detail_code.contains("ST_VIOLET"),
            "有笔记的笔记按钮不再使用紫色，改为与底栏图标同色"
        );
        assert!(detail_code.contains("icon(\n                \"book\",\n                15.,\n                if has_note { RAIL_ICON }"));
        assert!(detail_code.contains("\"还没有笔记\""));

        let app = include_str!("app.rs");
        let app_code = app.split("#[cfg(test)]").next().unwrap_or(app);
        assert!(!app_code.contains("fn note_detail_card("), "旧详情笔记卡片应已移除");
        assert!(!app_code.contains("fn note_heading("));
        assert!(app_code.contains("pub note_drawer_open: bool"));
        assert!(app_code.contains("DialogAction::DeleteNote { game_path, name }"));
        assert!(app_code.contains("write_note_data(\n                    &game_path,\n                    &name,"));
        // 笔记编辑器打开期间必须一直握着文字输入框的焦点，否则按键无处可去。
        assert!(
            app_code.contains("!handle.is_focused(window)") && app_code.contains("window.focus(&handle);"),
            "笔记编辑器打开时要把焦点交回文字输入框，避免打不进字"
        );
    }

    #[test]
    fn note_preview_and_image_viewer_do_not_leak_clicks_or_close_drawer() {
        let detail = include_str!("pages/detail.rs");
        let detail_code = detail.split("#[cfg(test)]").next().unwrap_or(detail);
        assert!(
            detail_code.contains("id(\"note-drawer-backdrop\")")
                && detail_code.contains("id(\"note-drawer-panel\")"),
            "笔记抽屉必须有独立遮罩与面板"
        );
        assert!(
            detail_code.contains(".on_any_mouse_down(|_, _, cx| cx.stop_propagation())")
                && detail_code.contains(".on_click(|_, _, cx| cx.stop_propagation())"),
            "笔记抽屉面板内的点击必须拦截，不能误关抽屉或穿透到列表"
        );
        assert!(
            detail_code.contains("this.note_drawer_open = false;")
                && detail_code.contains("cx.stop_propagation();"),
            "只有点面板外遮罩才关闭笔记抽屉"
        );

        let app = include_str!("app.rs");
        let app_code = app.split("#[cfg(test)]").next().unwrap_or(app);
        let viewer_at = app_code.find("fn note_image_viewer_overlay(").unwrap();
        let viewer = &app_code[viewer_at..];
        assert!(
            viewer.contains("id(\"note-image-viewer-backdrop\")")
                && viewer.contains("id(\"note-image-viewer-content\")"),
            "原图查看器必须有独立遮罩与内容层"
        );
        assert!(
            !viewer.contains("on_any_mouse_down(move |_, _, cx|"),
            "不能在 mouse down 阶段关闭看图，否则 mouse up 会命中下层 Mod 行导致选中项漂移"
        );
        assert!(
            viewer.contains("on_click(cx.listener(|this, _, _, cx|")
                && viewer.contains("this.close_note_image_viewer(cx);")
                && viewer.contains("cx.stop_propagation();"),
            "看图只能在 click 阶段关闭并阻断事件传播"
        );
        assert!(
            viewer.contains("on_click(|_, _, cx| cx.stop_propagation())"),
            "点击图片与提示栏本身不关闭看图"
        );
        assert!(
            !viewer.contains("note_drawer_open = false"),
            "关闭看图必须保持笔记抽屉仍打开"
        );
    }

    #[test]
    fn note_pills_use_theme_accent_instead_of_violet() {
        let widgets = include_str!("widgets.rs");
        let widgets_code = widgets.split("#[cfg(test)]").next().unwrap_or(widgets);
        let pill_at = widgets_code.find("pub fn status_note_pill(").unwrap();
        let pill = &widgets_code[pill_at..pill_at + 900];
        assert!(
            pill.contains("Tone::Note.colors()") && !pill.contains("ST_VIOLET"),
            "列表「笔记」胶囊改为与详情页笔记按钮同色，不再紫色"
        );
        assert!(
            widgets_code.contains("Tone::Note => RAIL_ICON")
                && widgets_code.contains("Tone::Note => rgb(RAIL_ICON)"),
            "Tone::Note 的前景与圆点必须跟随主题强调色"
        );

        let local = include_str!("pages/local.rs");
        let local_code = local.split("#[cfg(test)]").next().unwrap_or(local);
        assert!(local_code.contains("(Filter::Noted, \"笔记\", noted, Some(Tone::Note))"));

        let silk = include_str!("pages/silksong.rs");
        let silk_code = silk.split("#[cfg(test)]").next().unwrap_or(silk);
        assert!(silk_code.contains("(3, \"笔记\", noted, Some(Tone::Note))"));
    }

    #[test]
    fn dependency_badges_distinguish_installed_mods() {
        let online = include_str!("pages/online.rs");
        let online_code = online.split("#[cfg(test)]").next().unwrap_or(online);
        assert!(
            online_code.contains("if self.state.has_installed(&label)"),
            "HK 在线依赖需要查询本地安装状态"
        );
        assert!(!online_code.contains("✓ 已装"), "已装状态不再用文字提示");
        assert!(online_code.contains("installed_dot()"));
        assert!(online_code.contains("badge(label, ACCENT, ACCENT_SOFT)"));

        let silk = include_str!("pages/silksong.rs");
        let silk_code = silk.split("#[cfg(test)]").next().unwrap_or(silk);
        assert!(
            silk_code.contains("thunderstore::parse_dependency(dep)"),
            "丝之歌依赖需要解析 namespace-name-version"
        );
        assert!(silk_code.contains("silk_installed_version(&format!(\"{namespace}-{name}\"))"));
        assert!(!silk_code.contains("✓ 已装"), "已装状态不再用文字提示");
        assert!(silk_code.contains("installed_dot()"));
        assert!(silk_code.contains("badge(label, ACCENT, ACCENT_SOFT)"));

        let widgets = include_str!("widgets.rs");
        let widgets_code = widgets.split("#[cfg(test)]").next().unwrap_or(widgets);
        assert!(widgets_code.contains("pub fn installed_dot("));
        assert!(widgets_code.contains("icon(\"check\", 10., INSTALLED_FG)"));
    }

    #[test]
    fn note_editor_title_is_width_limited() {
        let app = include_str!("app.rs");
        let app_code = app.split("#[cfg(test)]").next().unwrap_or(app);
        assert!(app_code.contains("fn note_title_row("));
        assert!(app_code.contains(".w(px(340.))"));
        assert!(app_code.contains(".text_ellipsis()"));

        let overlay_at = app_code.find("fn note_editor_overlay(").unwrap();
        let overlay_end = app_code[overlay_at..]
            .find("\n    fn ")
            .map(|offset| overlay_at + offset)
            .unwrap_or(app_code.len());
        let overlay = &app_code[overlay_at..overlay_end];
        assert!(overlay.contains("truncate_display_width(&editor.name, 26)"));
        assert!(overlay.contains("note_title_row(&title)"));
        assert!(!overlay.contains("title_row(&title, false)"));
    }

    #[test]
    fn note_title_truncation_adds_ellipsis() {
        let long = "jakobhellermann-BepInExConfigurationManager";
        let short = truncate_display_width(long, 26);
        assert!(short.ends_with('…'), "超长 Mod 名必须带省略号");
        assert_ne!(short, long);
        let width = |text: &str| {
            text.chars()
                .map(|c| if c.is_ascii() { 1 } else { 2 })
                .sum::<usize>()
        };
        assert!(width(&short) <= 26);
        assert_eq!(truncate_display_width("BepInEx", 26), "BepInEx");
        assert_eq!(truncate_display_width("模组名", 26), "模组名");
    }

    #[test]
    fn note_images_keep_original_aspect_ratio() {
        let (w, h) = fit_image_size(400, 100, 220., 200.);
        assert!((w - 220.0).abs() < 0.01 && (h - 55.0).abs() < 0.01);
        let (w, h) = fit_image_size(100, 400, 220., 200.);
        assert!((w - 50.0).abs() < 0.01 && (h - 200.0).abs() < 0.01);
        let (w, h) = fit_image_size(80, 60, 220., 200.);
        assert!((w - 80.0).abs() < 0.01 && (h - 60.0).abs() < 0.01);

        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(image::RgbaImage::new(400, 100))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        assert_eq!(note_image_size_from_bytes(&png), (400, 100));

        let app = include_str!("app.rs");
        let app_code = app.split("#[cfg(test)]").next().unwrap_or(app);
        assert!(app_code.contains("fn fit_image_size("));
        assert!(app_code.contains("fn note_image_size_from_bytes("));
        assert!(app_code.contains("pub(crate) fn note_image_display_size("));
        assert!(app_code.contains(".w(px(130.))") && app_code.contains(".h(px(90.))"));

        let add_at = app_code.find("fn add_note_image_url(").unwrap();
        let add_end = app_code[add_at..]
            .find("\n    fn add_note_image_files(")
            .map(|offset| add_at + offset)
            .unwrap_or(app_code.len());
        let add_block = &app_code[add_at..add_end];
        assert!(
            add_block.contains("note_image_size_from_bytes(&bytes)"),
            "粘贴/上传图片必须记录原始宽高"
        );
        assert!(add_block.contains("note_image_sizes.insert"), "尺寸必须写进缓存");

        let detail = include_str!("pages/detail.rs");
        let detail_code = detail.split("#[cfg(test)]").next().unwrap_or(detail);
        assert!(detail_code.contains("note_image_display_size(&url, 260., 180.)"));
        assert!(detail_code.contains("open_note_image_viewer"));
    }

    #[test]
    fn note_editor_separates_text_and_images_and_scopes_ctrl_a() {
        let app = include_str!("app.rs");
        let app_code = app.split("#[cfg(test)]").next().unwrap_or(app);

        // 分排：一个纯文字输入框 + 下方集中图片列表，图片右上角 X 删除。
        let overlay_at = app_code.find("fn note_editor_overlay(").unwrap();
        let overlay_end = app_code[overlay_at..]
            .find("\n    fn note_image_viewer_overlay(")
            .map(|offset| overlay_at + offset)
            .unwrap_or(app_code.len());
        let overlay = &app_code[overlay_at..overlay_end];
        assert!(overlay.contains("note_text_field"), "必须是单一纯文字输入框");
        assert!(overlay.contains("note_image_urls"), "图片集中放在输入框下方");
        assert!(overlay.contains("note-remove-image"), "图片右上角 X 删除按钮必须存在");
        assert!(
            overlay.contains(".flex_nowrap()") && overlay.contains(".overflow_x_scroll()"),
            "图片集中区单行横向滚动"
        );
        assert!(!overlay.contains("toggle_note_image_selection"), "图片不再支持选中态");

        let text_area = include_str!("text_area.rs");
        let text_code = text_area.split("#[cfg(test)]").next().unwrap_or(text_area);
        assert!(text_code.contains("pub fn select_all_text("));
        assert!(!text_code.contains("fn set_inline("), "不再需要图文混排的内联宽度");

        // Ctrl+A 只全选编辑器文字，不穿透到底层 Mod 列表。
        let ctrl_at = app_code.find("pub fn bind_ctrl_a(").unwrap();
        let bind_end = app_code[ctrl_at..]
            .find("static DEBUG_PRINTED")
            .map(|offset| ctrl_at + offset)
            .unwrap_or(app_code.len());
        let bind = &app_code[ctrl_at..bind_end];
        assert!(bind.contains("cx.intercept_keystrokes("));
        assert!(bind.contains("this.select_all_note_editor(cx)"));
        assert!(bind.contains("cx.stop_propagation()"));
        assert!(
            bind.contains("if root.read(cx).state.note_editor.is_some()"),
            "编辑器打开时不能再触碰底层列表全选"
        );
        assert!(app_code.contains("fn select_all_note_editor("));
        assert!(app_code.contains("note_text_field: Option<Entity<TextArea>>"));
        assert!(app_code.contains("note_image_urls: Vec<String>"));

        // 笔记统一走详情右上角入口 + 右侧抽屉，两页不再保留底栏笔记按钮与设置目录按钮。
        let local = include_str!("pages/local.rs");
        let local_code = local.split("#[cfg(test)]").next().unwrap_or(local);
        let silk = include_str!("pages/silksong.rs");
        let silk_code = silk.split("#[cfg(test)]").next().unwrap_or(silk);
        let detail = include_str!("pages/detail.rs");
        let detail_code = detail.split("#[cfg(test)]").next().unwrap_or(detail);
        assert!(detail_code.contains("this.state.note_editor = Some(crate::state::NoteEditorState {"));
        assert!(local_code.contains("self.note_entry_button(has_note, cx)"));
        assert!(silk_code.contains("self.note_entry_button(has_note, cx)"));
        assert!(!local_code.contains("btn-local-settings-dir"));
        assert!(!silk_code.contains("silk-local-settings-dir"));
        let common = include_str!("pages/local_common.rs");
        assert!(!common.contains("fn settings_dir_button("));
    }

    #[test]
    fn clipboard_image_path_is_loaded_without_pasting_path_text() {
        let dir = std::env::temp_dir().join(format!(
            "km-note-clipboard-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shot.png");
        std::fs::write(&path, b"not-a-real-png").unwrap();

        let quoted = format!("\"{}\"", path.display());
        let url = AppRoot::clipboard_image_url_from_text(&quoted).unwrap();
        assert!(url.starts_with("data:image/png;base64,"));
        assert!(AppRoot::clipboard_image_url_from_text("C:\\tmp\\note.txt").is_none());
        assert!(AppRoot::clipboard_image_url_from_text("普通笔记文本").is_none());

        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_dir(dir);
    }

    #[test]
    fn note_editor_is_multiline_and_writes_separate_file() {
        let app = include_str!("app.rs");
        let app_code = app.split("#[cfg(test)]").next().unwrap_or(app);
        assert!(app_code.contains("Entity<TextArea>"));
        assert!(app_code.contains("note_text_field: Option<Entity<TextArea>>"));
        assert!(app_code.contains("note_image_urls: Vec<String>"));
        assert!(app_code.contains("fn note_editor_overlay("));
        assert!(app_code.contains("fn load_note_blocks("));
        assert!(app_code.contains("NOTE_EDITOR_PLACEHOLDER"));
        assert!(app_code.contains("mods::split_note(note)"));
        assert!(app_code.contains("mods::note_from_pieces(&pieces)"));
        assert!(app_code.contains("mods::write_note_data("));
        assert!(app_code.contains("btn_icon(\"上传图片\", \"image\", Btn::Subtle)"));
        assert!(app_code.contains("on_drop(move |paths: &ExternalPaths"));
        assert!(app_code.contains("ClipboardEntry::Image"));
        assert!(app_code.contains("clipboard_image::screenshot_data_url()"));
        assert!(app_code.contains("AppRoot::clipboard_image_url_from_text(&text)"));
        assert!(app_code.contains("fn clipboard_image_url_from_text("));
        assert!(app_code.contains("paste_note_image_url"));
        assert!(app_code.contains("note_image_assets"));
        assert!(app_code.contains("fn note_image_viewer_overlay("));
        assert!(app_code.contains("open_note_image_viewer"));
        assert!(app_code.contains("CursorStyle::PointingHand"));
        assert_eq!(
            app_code.matches(".cursor(CursorStyle::IBeam)").count() >= 1,
            true,
            "笔记文本区必须显式使用 I 形光标"
        );
        assert!(app_code.contains("eq_ignore_ascii_case(\"escape\")"));
        assert!(!app_code.contains("支持多行；回车换行"));
        let note_overlay_at = app_code
            .find("root = root.child(self.note_editor_overlay(window, cx))")
            .unwrap();
        let dialog_at = app_code
            .find("root = root.child(self.dialog_overlay(cx))")
            .unwrap();
        assert!(
            note_overlay_at < dialog_at,
            "保存失败弹窗必须能盖在笔记编辑弹层上方"
        );
        assert!(app_code.contains("if self.state.note_editor.is_some()"));

        let main = include_str!("main.rs");
        let main_code = main.split("#[cfg(test)]").next().unwrap_or(main);
        assert!(main_code.contains("text_area::bind_keys(cx)"));

        let area = include_str!("text_area.rs");
        let area_code = area.split("#[cfg(test)]").next().unwrap_or(area);
        assert!(area_code.contains("KeyBinding::new(\"enter\", Enter, Some(\"TextArea\"))"));
        assert!(area_code.contains("fn is_image_path_text("));
        assert!(area_code.contains("fn set_bare("));
        assert!(area_code.contains("fn set_caret("));
        assert!(area_code.contains("fn move_caret_to_start("));
        assert!(!area_code.contains("replace(['\\n', '\\r'], \" \")"));

        let mods = include_str!("backend/mods.rs");
        let mods_code = mods.split("#[cfg(test)]").next().unwrap_or(mods);
        assert!(mods_code.contains("pub fn read_note_data("));
        assert!(mods_code.contains("pub fn write_note_data("));
        assert!(mods_code.contains("pub fn image_data_url("));
        assert!(mods_code.contains("pub fn parse_image_data_url("));
        assert!(mods_code.contains("pub enum NotePiece"));
        assert!(mods_code.contains("pub fn split_note("));
        assert!(mods_code.contains("pub fn note_from_pieces("));
        assert!(mods_code.contains("pub struct ModNote"));
        assert!(mods_code.contains("notes_file_for_key("));

        let paths = include_str!("backend/paths.rs");
        let paths_code = paths.split("#[cfg(test)]").next().unwrap_or(paths);
        assert!(paths_code.contains("fn notes_file("));
        assert!(paths_code.contains(".notes.json"));
    }

    #[test]
    fn home_paths_are_open_only_and_heroes_are_calm() {
        let app = include_str!("app.rs");
        let app_code = app.split("#[cfg(test)]").next().unwrap_or(app);
        // 笔记/图片/下载缓存目录不再允许用户更改：这些更改/恢复默认回调已移除。
        assert!(!app_code.contains("pub(crate) fn pick_notes_file("));
        assert!(!app_code.contains("pub(crate) fn reset_notes_file("));
        assert!(!app_code.contains("pub(crate) fn pick_note_images_dir("));
        assert!(!app_code.contains("pub(crate) fn reset_note_images_dir("));
        // 赞赏码是开发者内置图：不再有"选择/清除用户图片"的回调，顶部按钮直接展示内置资源。
        assert!(!app_code.contains("pub(crate) fn pick_reward_image("));
        assert!(!app_code.contains("pub(crate) fn clear_reward_image("));
        assert!(app_code.contains("art::reward_qrcode_data_url()"));
        // 赞赏码查看器：只显示图片本体，不显示感谢文案/尺寸小字/关闭按钮。
        assert!(app_code.contains("note_viewer_is_reward"));
        assert!(!app_code.contains("感谢各位的支持"), "赞赏码不应有感谢文案");
        assert!(app_code.contains("(380.0, 380.0)"), "赞赏码必须用小图上限");

        let config = include_str!("backend/config.rs");
        let config_code = config.split("#[cfg(test)]").next().unwrap_or(config);
        assert!(config_code.contains("note_images_dir_override"));
        assert!(config_code.contains("notes_file_{game_key}_override"));
        // 赞赏码不再写 config：没有用户自填路径字段。
        assert!(!config_code.contains("reward_image_path"));

        let mods = include_str!("backend/mods.rs");
        let mods_code = mods.split("#[cfg(test)]").next().unwrap_or(mods);
        assert!(mods_code.contains("pub(crate) fn notes_file_for_key("));
        assert!(mods_code.contains("pub(crate) fn notes_file_for("));

        let home = include_str!("pages/home.rs");
        let silk = include_str!("pages/silksong.rs");
        let widgets = include_str!("widgets.rs");
        assert!(!widgets.contains("pub fn hero_metric("), "HERO 不再用统计块");
        assert!(widgets.contains("pub fn path_setting_row("));
        let art = include_str!("backend/art.rs");
        assert!(art.contains("pub fn hero_icon_asset("));
        assert!(art.contains("pub fn reward_qrcode_data_url("));
        let assets = include_str!("assets.rs");
        assert!(assets.contains("hollow_hero.png"));
        assert!(assets.contains("silksong_hero.png"));
        assert!(assets.contains("reward_qrcode.png"));

        for (page, code, scroll_id) in [
            ("home", home, "home-scroll"),
            ("silksong", silk, "silk-home-scroll"),
        ] {
            let normalized = code.replace("\r\n", "\n");
            let hero_at = normalized.find("let hero =").unwrap();
            let hero_end = normalized
                .find(&format!(".id(\"{scroll_id}\")"))
                .unwrap_or(normalized.len());
            let hero = &normalized[hero_at..hero_end];
            assert!(hero.contains("art::hero_icon_asset("), "{page} HERO 必须用游戏图标");
            assert!(hero.contains("img("), "{page} HERO 图标必须走图片资源");
            assert!(hero.contains("ObjectFit::Contain"), "{page} HERO 图标不能变形");
            assert!(!hero.contains("0xE8EBF2"), "{page} HERO 图标不能套白底卡片");
            assert!(hero.contains("rgb(BORDER_STRONG)"), "{page} HERO 图标应用深色描边底板");
            assert!(!hero.contains("btn_icon(\"启动游戏\""), "{page} HERO 不再放启动游戏按钮");
            assert!(!hero.contains("hero-launch"), "{page} HERO 不再有启动游戏按钮 id");
            assert!(hero.contains("btn_icon(\"打开目录\""), "{page} HERO 需要打开目录快捷操作");
            assert!(!hero.contains("OVERVIEW /"), "{page} HERO 不该再显示眉标");
            assert!(!hero.contains("badge("), "{page} HERO 不该再显示徽标");
            assert!(!hero.contains("hero_metric("), "{page} HERO 不该再显示统计块");
            assert!(!hero.contains("linear_gradient"), "{page} HERO 不能再用大面积渐变");
            let bar_color = if page == "home" { "rgb(ACCENT)" } else { "rgb(VIOLET)" };
            assert!(
                hero.contains(".border_l_4()") && hero.contains(&format!(".border_color({bar_color})")),
                "{page} HERO 左侧色条应画在卡片左边框上（4px，HK ACCENT / 丝之歌 VIOLET）"
            );
            assert!(
                !hero.contains(".w(px(4.))"),
                "{page} HERO 色条不能再做绝对定位内缩色块，否则会被卡片边框裁短"
            );
            assert!(code.contains("path_setting_row("), "{page} 必须复用统一路径行");
            assert!(!code.contains("paths::notes_file("), "{page} 必须显示覆盖后的实际路径");
            // 笔记/图片/缓存路径只留“打开”，不再有更改与恢复默认（按按钮 id 精确断言）。
            assert!(!code.contains("-change\"") && !code.contains("-reset\""),
                "{page} 不应再有更改/恢复默认按钮");
        }

        // 首页设置里不再让观众选/看/清除赞赏码图片，也不再显示本地路径配置行。
        for id in ["btn-reward-pick", "btn-reward-view", "btn-reward-clear", "reward_image"] {
            assert!(!home.contains(id), "首页不应再有赞赏码设置项 {id}");
        }
        assert!(!home.contains("赞赏码图片"), "首页不应再有赞赏码路径行");

        assert!(home.contains("Modding API支持，必须使用1.5.78版本"), "首页 HERO 小字不对");
        assert!(silk.contains("Thunderstore支持，拥有市面上绝大多数Mod"), "丝之歌 HERO 小字不对");
        assert!(app_code.contains("btn_header_link(\"赞赏\", \"coin\""), "赞赏应使用金币图标且标签为两个字");

        for id in ["home-hero-launch", "silk-hero-launch"] {
            assert!(!home.contains(id) && !silk.contains(id), "HERO 不应再有启动游戏按钮 {id}");
        }
        for id in ["home-hero-open-dir"] {
            assert!(home.contains(id), "首页 HERO 缺少 {id}");
        }
        for id in ["silk-hero-open-dir"] {
            assert!(silk.contains(id), "丝之歌 HERO 缺少 {id}");
        }
        for id in ["btn-hk-game-dir-open", "silk-btn-game-dir-open"] {
            assert!(!home.contains(id) && !silk.contains(id), "游戏根目录行不应重复放打开按钮 {id}");
        }

        // 只保留“打开”按钮；更改/恢复默认按钮必须彻底消失。除游戏根目录（HERO 已有打开目录）外每个路径都有打开按钮。
        for id in [
            "btn-hk-profiles-open", "btn-hk-profiles-file-open",
            "btn-hk-favorites-open", "btn-hk-note-file-open", "btn-note-images-open",
            "btn-dl-open",
        ] {
            assert!(home.contains(id), "首页缺少 {id}");
        }
        assert_eq!(
            home.matches("btn_icon(\"打开\", \"file\"").count(),
            3,
            "首页方案数据/收藏夹/笔记的打开按钮必须用文件图标"
        );
        for id in [
            "btn-hk-note-file-change", "btn-hk-note-file-reset",
            "btn-note-images-change", "btn-note-images-reset", "btn-dl-change",
        ] {
            assert!(!home.contains(id), "首页不应再有 {id}");
        }
        for id in [
            "silk-btn-profiles-open",
            "silk-btn-profiles-file-open", "silk-btn-favorites-open", "silk-btn-note-file-open",
            "silk-btn-note-images-open", "silk-btn-dl-open",
        ] {
            assert!(silk.contains(id), "丝之歌首页缺少 {id}");
        }
        assert!(
            !silk.contains("silk-btn-plugins-open") && !silk.contains("插件目录："),
            "丝之歌设置页不应再显示插件目录和打开按钮"
        );
        assert!(
            silk.contains("请选择游戏根目录"),
            "丝之歌未选择路径时游戏根目录旁应提示请选择游戏根目录"
        );
        assert_eq!(
            silk.matches("btn_icon(\"打开\", \"file\"").count(),
            3,
            "丝之歌方案数据/收藏夹/笔记的打开按钮必须用文件图标"
        );
        for id in [
            "silk-btn-note-file-change", "silk-btn-note-file-reset",
            "silk-btn-note-images-change", "silk-btn-note-images-reset", "silk-btn-dl-change",
        ] {
            assert!(!silk.contains(id), "丝之歌首页不应再有 {id}");
        }
    }
}
