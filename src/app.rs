//! 应用根视图：选择页 / 主界面外壳 / 侧边栏 / 顶部工具栏 / 弹窗。

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{
    div, img, linear_color_stop, linear_gradient, prelude::*, px, rgb,
    rgba, AnyElement, App, ClipboardItem, Context, Div, Entity, FocusHandle,
    Focusable, FontWeight, IntoElement, ObjectFit, Render, ScrollHandle, UniformListScrollHandle,
    Window, WindowHandle,
};

use crate::backend::{
    api, art, config, launch, mods, net, online_install, quark, quark_login, refs, steam,
    thunderstore, Msg,
};
use crate::log_view::{LogLineData, LogView};
use crate::pages::local_common;
use crate::backend::net::DownloadControl;
use crate::state::{
    AppState, DetailTarget, Dialog, DialogAction, DownloadTask, Game, LocalSort, LoginStatus,
    LogLevel, OnlineSort, Page, SilkOrdering, SilkTranslateField,
};
use crate::text_field::TextField;
use crate::theme::*;
use crate::widgets::*;

pub const APP_VERSION: &str = "2.1.3";

/// 暂时隐藏所有夸克登录入口；以后需要恢复时改成 `true` 即可，登录实现保持原样。
const QUARK_LOGIN_UI_ENABLED: bool = false;

const LOCAL_WATCH_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, PartialEq, Eq)]
struct LocalWatchSnapshot {
    hollow: Vec<(String, bool, String, mods::ModSource)>,
    silk: Vec<(String, String, String, bool)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LocalWatchChange {
    Hollow,
    Silk,
}

impl LocalWatchSnapshot {
    fn capture() -> Self {
        Self {
            hollow: mods::local_snapshot(&config::game_path()),
            silk: thunderstore::installed_snapshot(&config::silksong_game_path()),
        }
    }

    fn diff(before: &Self, after: &Self) -> Vec<LocalWatchChange> {
        let mut changes = Vec::with_capacity(2);
        if before.hollow != after.hollow {
            changes.push(LocalWatchChange::Hollow);
        }
        if before.silk != after.silk {
            changes.push(LocalWatchChange::Silk);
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
    cx.observe_keystrokes(move |event, window, cx| {
        if window.window_handle().window_id() != main_window_id {
            return;
        }
        let stroke = &event.keystroke;
        if !stroke.modifiers.control
            || stroke.modifiers.alt
            || stroke.modifiers.platform
            || !stroke.key.eq_ignore_ascii_case("a")
        {
            return;
        }
        if event
            .context_stack
            .iter()
            .any(|ctx| ctx.contains("TextField") || ctx.contains("LogView"))
        {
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
    Done(String, Result<thunderstore::InstalledRecord, String>),
}

/// 体积探测线程 → 界面线程的事件。
enum OnlineSizeEvent {
    Found(String, u64),
    WorkerDone,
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
    /// 老安装记录没有完整 README 时，按包键缓存补全的说明。
    pub silk_local_readmes: HashMap<String, String>,
    pub silk_local_readme_loading: Option<String>,
    pub silk_local_readme_seq: u64,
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
    /// 丝之歌三处滚动位置：在线列表 / 右侧详情 / 本地列表，选中后不跳位
    pub silk_scroll: ScrollHandle,
    pub silk_scroll_bounds: ScrollHandle,
    pub silk_detail_scroll: ScrollHandle,
    /// 右侧详情抽屉正文共用一条外置滚动条：几何取自外层 pane，不压正文卡片。
    pub detail_scroll: ScrollHandle,
    pub detail_scroll_bounds: ScrollHandle,
    pub detail_scrollbar_drag: Arc<Mutex<Option<ScrollbarDrag>>>,
    pub detail_scroll_target: Option<DetailTarget>,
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
    /// 自动检测候选缓存：启动时后台预热，点击时直接读，不再同步扫盘。
    pub detected_dirs: Arc<Mutex<Option<(std::time::Instant, steam::DetectedGames)>>>,
    pub detected_dirs_inflight: Arc<AtomicBool>,
    pub pending_detect_game: Option<Game>,
    /// 本地列表的焦点锚点：点列表行/切到本地页时把焦点从搜索框移走，
    /// 否则全局 Ctrl+A 会按设计让给 TextField，看起来像“全选失效”。
    pub local_list_focus: FocusHandle,
}

impl AppRoot {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let local_search = cx.new(|cx| TextField::new("搜索本地 Mod…", cx));
        cx.observe(&local_search, |this, field, cx| {
            this.state.local_query = field.read(cx).content();
            this.state.online.selected = 0;
            this.state.close_detail();
            cx.notify();
        })
        .detach();

        let online_search = cx.new(|cx| TextField::new("搜索在线 Mod…", cx));
        cx.observe(&online_search, |this, field, cx| {
            this.state.online.query = field.read(cx).content();
            this.state.online.selected = 0;
            this.state.close_detail();
            cx.notify();
        })
        .detach();

        let login_field = cx.new(|cx| TextField::new("粘贴夸克 Cookie（__pus=…; __puus=…）", cx));

        let silk_search = cx.new(|cx| TextField::new("搜索 Thunderstore Mod…", cx));
        cx.observe(&silk_search, |this, field, cx| {
            // 全量列表已在内存里，搜索即时生效，不再防抖请求服务器。
            this.state.silk.query = field.read(cx).content();
            this.state.close_detail();
            cx.notify();
        })
        .detach();

        let silk_local_search = cx.new(|cx| TextField::new("搜索已安装插件…", cx));
        cx.observe(&silk_local_search, |this, field, cx| {
            this.state.silk.local_query = field.read(cx).content();
            this.state.close_detail();
            cx.notify();
        })
        .detach();

        // 先把旧版散落在下载目录根部的元数据缓存搬进各自的 cache/，再加载缓存。
        config::migrate_cache_files();
        let mut state = AppState::load();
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
            silk_local_readmes: HashMap::new(),
            silk_local_readme_loading: None,
            silk_local_readme_seq: 0,
            silk_startup_check_done: false,
            silk_list_seq: 0,
            silk_detail_seq: 0,
            silk_pending_update: Vec::new(),
            launch_after_api: false,
            startup_update_checked: false,
            silk_scroll: ScrollHandle::default(),
            silk_scroll_bounds: ScrollHandle::default(),
            silk_detail_scroll: ScrollHandle::default(),
            detail_scroll: ScrollHandle::default(),
            detail_scroll_bounds: ScrollHandle::default(),
            detail_scrollbar_drag: Arc::new(Mutex::new(None)),
            detail_scroll_target: None,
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
            detected_dirs: Arc::new(Mutex::new(None)),
            detected_dirs_inflight: Arc::new(AtomicBool::new(false)),
            pending_detect_game: None,
            local_list_focus: cx.focus_handle(),
        }
    }

    /// 窗口建好后调用（不能在 `new()` 里做——那时实体还没建好，spawn 出来的回调
    /// 永远不会跑）。启动时并行：清残留浏览器配置、预热 Thunderstore 包索引、
    /// 拉在线目录、取 Steam 封面、校验夸克账号。
    pub fn boot(&mut self, cx: &mut Context<Self>) {
        // 清掉上次异常退出留下的登录用浏览器配置（正常关闭会自己删）
        cx.background_executor()
            .spawn(async {
                quark_login::clean_profiles();
            })
            .detach();

        // 有缓存目录时不会自动走 fetch_online，但排序仍要按上游提交时间，
        // 所以启动时也后台刷新一次活动表，不等用户手动点「刷新数据」。
        let cached_mods = self.state.online.mods.clone();
        let activity_task = cx
            .background_executor()
            .spawn(async move { net::refresh_upstream_activity(&cached_mods) });
        cx.spawn(async move |this, cx| {
            let _ = activity_task.await;
            let _ = this.update(cx, |this, cx| {
                this.state.online_activity = net::load_mod_activity();
                cx.notify();
            });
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
                if let Err(e) = result {
                    this.state.log_warning(format!("引用清单刷新失败，使用本地缓存：{e}"));
                }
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
                let next = LocalWatchSnapshot::capture();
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
                    for change in changes {
                        match change {
                            LocalWatchChange::Hollow => hollow = true,
                            LocalWatchChange::Silk => silk = true,
                        }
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

    /// 侧边栏封面图兼作切换按钮：空洞骑士 ↔ 丝之歌。
    /// 页签不重置，下次启动也直接停在切过去的那款游戏。
    pub fn switch_game(&mut self, cx: &mut Context<Self>) {
        let next = if self.state.is_silksong() {
            Game::Hollow
        } else {
            Game::Silksong
        };
        self.state.switch_game(next);
        let _ = config::set_last_game(next.config_key());

        if self.state.is_silksong() {
            // 首次进入丝之歌时补齐筛选、在线列表和详情；已有缓存就不联网。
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
            launch::launch(&path)
        };

        match result {
            Ok(msg) => self.state.log_success(msg),
            Err(e) => self.state.show_error("无法启动游戏", e),
        }
        cx.notify();
    }

    /// 缓存立即可用；启动时只取第一页做指纹检查，数据变了才后台全量刷新。
    pub fn ensure_silk_list(&mut self, cx: &mut Context<Self>) {
        if self.silk_startup_check_done {
            return;
        }
        self.silk_startup_check_done = true;
        // 缓存列表已经可见，先把它自带的图标加载出来，不要等点击或联网刷新。
        self.load_silk_images(32, cx);
        // 详情也不等点击：第一项先用本地缓存显示，再后台拉 README / 依赖。
        self.ensure_silk_detail(cx);

        // 没有缓存时仍要完整拉一次，但不显示前台拉取状态。
        if self.state.silk.mods.is_empty() {
            self.fetch_silk_silently(cx);
            return;
        }
        let cached = thunderstore::load_cache_meta();
        let task = cx
            .background_executor()
            .spawn(async { thunderstore::fetch_listing_meta() });
        cx.spawn(async move |this, cx| {
            match task.await {
                Ok(fresh) if !thunderstore::cache_meta_matches(&cached, &fresh) => {
                    let _ = this.update(cx, |this, cx| this.fetch_silk_silently(cx));
                }
                // 缓存没变就什么都不做，离线时保持静默，不打扰用户。
                _ => {}
            }
        })
        .detach();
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

    /// 空洞骑士页：只扫描空洞骑士，不混入丝之歌候选。
    pub fn auto_detect_hollow_dirs(&mut self, cx: &mut Context<Self>) {
        if let Some(found) = self.cached_detected_dirs() {
            self.show_detected_dir_picker(Game::Hollow, found.hollow, cx);
            return;
        }
        self.start_detection(Some(Game::Hollow), cx);
        self.show_detecting(Game::Hollow, cx);
    }

    /// 丝之歌页：只扫描丝之歌，不混入空洞骑士候选。
    pub fn auto_detect_silksong_dirs(&mut self, cx: &mut Context<Self>) {
        if let Some(found) = self.cached_detected_dirs() {
            self.show_detected_dir_picker(Game::Silksong, found.silksong, cx);
            return;
        }
        self.start_detection(Some(Game::Silksong), cx);
        self.show_detecting(Game::Silksong, cx);
    }

    fn cached_detected_dirs(&self) -> Option<steam::DetectedGames> {
        let guard = self.detected_dirs.lock().ok()?;
        guard.as_ref().and_then(|(at, games)| {
            (at.elapsed() < Duration::from_secs(600)).then(|| games.clone())
        })
    }

    fn show_detecting(&mut self, game: Game, cx: &mut Context<Self>) {
        let game_name = game.name();
        self.state.dialog = Some(Dialog {
            id: self.state.next_dialog_id(),
            title: format!("自动检测《{game_name}》目录"),
            body: format!("正在后台检测《{game_name}》目录，请稍候…"),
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
                if let Ok(mut cache) = this.detected_dirs.lock() {
                    *cache = Some((std::time::Instant::now(), found.clone()));
                }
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

        let mut body = format!(
            "检测到 {} 个《{game_name}》候选，请确认后选择一个：\n\n",
            installs.len()
        );
        let mut choices = Vec::with_capacity(installs.len());
        for (index, path) in installs.iter().enumerate() {
            let path = path.to_string_lossy().into_owned();
            body.push_str(&format!(
                "{}. {}\n   这个目录是不是你的《{game_name}》目录？\n\n",
                index + 1,
                path
            ));
            choices.push((
                format!("使用第 {} 个", index + 1),
                DialogAction::UseDetectedDir {
                    game,
                    path: path.clone(),
                },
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

    /// 后台拉取在线目录：启动时用 ETag 条件请求，缓存没变就不重下整份 XML。
    pub fn fetch_online(&mut self, cx: &mut Context<Self>) {
        self.fetch_online_inner(false, cx);
    }

    /// 用户显式“刷新数据”：忽略旧 ETag，强制重新拉取目录。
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

        let task = cx
            .background_executor()
            .spawn(async move {
                let result = if force {
                    net::fetch_modlinks_forced()
                } else {
                    net::fetch_modlinks_if_changed()
                };
                let mods = match &result {
                    Ok(net::ModlinksFetch::Updated { mods, .. }) => mods.clone(),
                    _ => net::load_cached_modlinks().unwrap_or_default(),
                };
                net::refresh_upstream_activity(&mods);
                result
            });

        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.state.online.loading = false;
                match result {
                    Ok(net::ModlinksFetch::Updated { xml, translations, host, mods }) => {
                        net::save_cached_modlinks(&xml, Some(&translations));
                        // 刚写下的「首次出现 / 版本变化」时间要立刻参与排序，
                        // 否则新增或刚更新的 Mod 要等下次启动才会排到前面。
                        this.state.online_activity = net::load_mod_activity();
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
        if !silent {
            self.state.silk.loading = true;
            self.state.silk.error.clear();
            cx.notify();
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
                if !silent {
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

    /// 老安装记录只有摘要时，按 namespace-name 拉完整 README，和在线详情保持同一份说明。
    pub fn ensure_silk_local_readme(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.state.silk.installed_selected.clone() else {
            return;
        };
        // 本地手动安装的包没有 Thunderstore 页面，不需要也不可能联网补全。
        if key.to_ascii_lowercase().starts_with("local-") {
            return;
        }
        if self.silk_local_readmes.contains_key(&key)
            || self.silk_local_readme_loading.as_deref() == Some(key.as_str())
        {
            return;
        }
        let (version_hint, has_readme) = match self
            .state
            .silk
            .installed
            .iter()
            .find(|record| record.key == key)
        {
            Some(record) => (record.version.clone(), !record.readme.trim().is_empty()),
            None => return,
        };
        if has_readme {
            return;
        }
        let (namespace, name) = match key.split_once('-') {
            Some((ns, n)) if !ns.is_empty() && !n.is_empty() => (ns.to_string(), n.to_string()),
            _ => return,
        };
        if let Some(cached) = thunderstore::cached_detail(&namespace, &name) {
            if !cached.readme.trim().is_empty() {
                self.silk_local_readmes.insert(key, cached.readme);
                cx.notify();
                return;
            }
        }
        let seq = self.silk_local_readme_seq.wrapping_add(1);
        self.silk_local_readme_seq = seq;
        self.silk_local_readme_loading = Some(key.clone());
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
                    if !detail.readme.trim().is_empty() {
                        this.silk_local_readmes.insert(key, detail.readme);
                    }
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
        if item.download_url.trim().is_empty() {
            self.state
                .show_error("无法安装", "该 Mod 的下载信息尚未加载完成，请稍后再试。");
            cx.notify();
            return;
        }
        let game_path = self.state.silksong_game_path.clone();
        let label = format!("{} · {}", item.namespace, item.name);
        let control = DownloadControl::default();
        let task = DownloadTask {
            label: label.clone(),
            stage: "准备下载…".to_string(),
            done: 0,
            total: item.size,
            paused: false,
            control: control.clone(),
        };
        self.state.silk.tasks.insert(key.clone(), task);
        self.state.silk.installing = Some(label);
        self.state.silk.stage = "准备下载…".to_string();
        self.state.silk.progress = None;
        cx.notify();

        let (tx, rx) = mpsc::channel::<SilkEvent>();
        let report_tx = tx.clone();
        let progress_tx = tx.clone();
        let task_key = key.clone();
        let worker = cx.background_executor().spawn(async move {
            let msg_key = task_key.clone();
            let mut report = move |msg: Msg| {
                let _ = report_tx.send(SilkEvent::Msg(msg_key.clone(), msg));
            };
            let progress_key = task_key.clone();
            let result = thunderstore::install_from_thunderstore(
                &item,
                &game_path,
                &mut report,
                &mut |done, total| {
                    let _ = progress_tx.send(SilkEvent::Progress(progress_key.clone(), done, total));
                },
                &control,
            );
            let _ = tx.send(SilkEvent::Done(task_key, result));
        });
        worker.detach();

        cx.spawn(async move |this, cx| loop {
            let events: Vec<SilkEvent> = rx.try_iter().collect();
            let finished = events.iter().any(|e| matches!(e, SilkEvent::Done(_, _)));
            let applied = this.update(cx, |this, cx| {
                for event in events {
                    match event {
                        SilkEvent::Msg(task_key, msg) => {
                            if let Some(task) = this.state.silk.tasks.get_mut(&task_key) {
                                if msg.level == crate::backend::MsgLevel::Info {
                                    task.stage = msg.text.clone();
                                }
                            }
                            this.state.push_msg(msg);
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
                                    this.state.silk.installed =
                                        thunderstore::load_installed(&this.state.silksong_game_path);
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
            if applied.is_err() || finished {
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
                self.state.silk.installed = thunderstore::load_installed(&self.state.silksong_game_path);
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
            done: 0,
            total: *self.state.online.sizes.get(&target.name).unwrap_or(&0),
            paused: false,
            control: control.clone(),
        };
        self.state.online.tasks.insert(target.name.clone(), task);
        self.state.online.installing = Some(label);
        self.state.online.stage = "准备中…".to_string();
        self.state.online.progress = None;
        cx.notify();

        let (tx, rx) = mpsc::channel::<InstallEvent>();
        let report_tx = tx.clone();
        let progress_tx = tx.clone();
        let task_key = target.name.clone();
        let worker = cx.background_executor().spawn(async move {
            let msg_key = task_key.clone();
            let mut report = move |msg: Msg| {
                let _ = report_tx.send(InstallEvent::Msg(msg_key.clone(), msg));
            };
            let progress_key = task_key.clone();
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
                                }
                            }
                            this.state.push_msg(msg);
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
                        }
                        InstallEvent::Done(task_key, result) => {
                            let label = this.state.online.tasks.remove(&task_key).map(|t| t.label);
                            if this.state.online.tasks.is_empty() {
                                this.state.online.installing = None;
                                this.state.online.progress = None;
                                this.state.online.stage.clear();
                            } else if this.state.online.installing == label {
                                this.state.online.installing = None;
                                this.state.online.progress = None;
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

        let has_local_api = api::is_enabled(&path) || api::has_cached_zip();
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
            crate::backend::translate::translate_markdown(&original)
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

    /// 丝之歌在线列表 Mod 名和简介一键翻译：当前筛选下的短文本一次性批量翻译，结果按包键缓存。
    pub fn toggle_silk_list_translate(&mut self, cx: &mut Context<Self>) {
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

        let texts: Vec<String> = pending.iter().map(|(_, _, text)| text.clone()).collect();
        let exec = cx.background_executor().clone();
        let task = exec.spawn(async move {
            crate::backend::translate::translate_texts(&texts)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let (log, error) = {
                    let silk = &mut this.state.silk;
                    for key in &keys {
                        silk.translating_descriptions.remove(key);
                    }
                    let mut log = None;
                    let mut error = None;
                    match result {
                        Ok(values) => {
                            for ((key, field, _), text) in pending.into_iter().zip(values) {
                                match field {
                                    SilkTranslateField::Name => {
                                        silk.translated_names.insert(key, text);
                                    }
                                    SilkTranslateField::Description => {
                                        silk.translated_descriptions.insert(key, text);
                                    }
                                }
                            }
                            log = Some("列表 Mod 名和简介已翻译成中文".to_string());
                        }
                        Err(e) => {
                            silk.listing_translated = false;
                            error = Some(format!("未能完成列表翻译：{e}\n请检查网络后重试。"));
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
            crate::backend::translate::translate_markdown(&body)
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
            if let Some(DetailTarget::SilkOnline(key)) = self.state.detail_target.clone() {
                self.maybe_auto_translate_silk_detail(&key, cx);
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

    pub fn open_mod_readme(&mut self, name: String, local: Option<PathBuf>, repo: String, cx: &mut Context<Self>) {
        let title = format!("README · {name}");
        if let Some(path) = local.filter(|path| path.is_file()) {
            self.open_document(title, path.to_string_lossy().to_string(), String::new(), cx);
        } else if !repo.trim().is_empty() {
            self.open_document(title, "README.md".to_string(), repo, cx);
        } else {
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
                loading: false,
                error: Some("没有找到本地 README，在线目录也没有提供仓库地址。".to_string()),
            });
            cx.notify();
            return;
        }
        if let Some(doc) = self.state.doc.as_mut() {
            doc.translatable = true;
        }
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
                self.state.refresh_mods();
            }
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
        }
        let page_width = (f32::from(window.viewport_size().width) - SIDEBAR_W).max(0.);
        let body = if self.state.is_silksong() {
            match self.state.page {
                Page::Home => self.silk_home_view(cx).into_any_element(),
                Page::Local => self.silk_local_view(page_width, cx).into_any_element(),
                Page::Online => self.silk_online_view(cx).into_any_element(),
            }
        } else {
            match self.state.page {
                Page::Home => self.home_view(cx).into_any_element(),
                Page::Local => self.local_view(page_width, cx).into_any_element(),
                Page::Online => self.online_view(cx).into_any_element(),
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
                format!("{} [{}] {}", line.time, level, line.text)
            })
            .collect::<Vec<_>>()
            .join("\n");

        let log_lines = self
            .state
            .log
            .iter()
            .map(|line| {
                let (label, color) = match line.level {
                    LogLevel::Success => ("成功", SUCCESS),
                    LogLevel::Warning => ("警告", WARNING),
                    LogLevel::Error => ("错误", DANGER),
                    LogLevel::Info => ("系统", TEXT_MUTED),
                };
                LogLineData {
                    display: format!("{} [{}] {}", line.time, label, line.text),
                    time_len: line.time.len(),
                    label_len: label.len(),
                    text_len: line.text.len(),
                    color,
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
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.))
                            .when_some(self.state.toast.clone(), |d, toast| {
                                d.child(
                                    div()
                                        .flex_shrink_0()
                                        .rounded(px(R_SM))
                                        .bg(rgb(SUCCESS_SOFT))
                                        .border_1()
                                        .border_color(rgb(SUCCESS))
                                        .px(px(10.))
                                        .py(px(4.))
                                        .text_size(px(FS_SM))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(SUCCESS))
                                        .child(toast),
                                )
                            })
                            .child(
                                btn_icon("一键复制", "copy", Btn::Ghost)
                                    .id("btn-copy-log")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(log_text.clone()));
                                        this.state.toast = Some("日志已一键复制".to_string());
                                        cx.notify();
                                        cx.spawn(async move |this, cx| {
                                            cx.background_executor().timer(Duration::from_secs(2)).await;
                                            this.update(cx, |this, cx| {
                                                this.state.toast = None;
                                                cx.notify();
                                            })
                                            .ok();
                                        })
                                        .detach();
                                    })),
                            ),
                    )
                    .child(
                        btn_icon("清空", "trash", Btn::Ghost)
                            .id("btn-clear-log")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.log.clear();
                                cx.notify();
                            })),
                    )
                    .child(
                        btn_icon(
                            if open { "收起" } else { "展开" },
                            if open { "chevron-down" } else { "chevron-up" },
                            Btn::Ghost,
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
        let mods_count = if is_silk {
            self.state.silk.installed.len()
        } else {
            self.state.local_mods.len()
        };
        let online_count = if is_silk {
            self.state.silk.mods.len()
        } else {
            self.state.online.mods.len()
        };

        let mut nav = col().gap(px(3.)).px(px(8.));
        for page in Page::all() {
            let active = self.state.page == page;
            let icon_name = match page {
                Page::Home => "home",
                Page::Local => "box",
                Page::Online => "cloud",
            };
            let mut item = nav_item(icon_name, page.title(), active)
                .id(("nav", page as usize))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if page == Page::Local {
                        // 丝之歌的「本地模组」来自 BepInEx 插件目录，不扫空洞骑士的 Mods。
                        if this.state.is_silksong() {
                            this.state.refresh();
                        } else {
                            this.state.refresh_mods();
                        }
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
                    this.state.page = page;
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
                                .relative()
                                .rounded(px(R_MD))
                                .border_1()
                                .border_color(rgb(BORDER))
                                .cursor_pointer()
                                .hover(|s| s.border_color(rgb(ACCENT)))
                                .on_click(cx.listener(|this, _, _, cx| this.switch_game(cx)))
                                .child(cover(
                                    if game == Game::Silksong {
                                        art::SILKSONG_APPID
                                    } else {
                                        art::HOLLOW_APPID
                                    },
                                    88.,
                                ))
                                .child(
                                    row()
                                        .absolute()
                                        .bottom(px(6.))
                                        .right(px(6.))
                                        .h(px(22.))
                                        .gap(px(4.))
                                        .px(px(7.))
                                        .rounded_full()
                                        .bg(rgba(0x05070CD9))
                                        .border_1()
                                        .border_color(rgba(0xFFFFFF33))
                                        .text_size(px(FS_XS))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(0xFFFFFF))
                                        .child(icon("grid", 11., 0xFFFFFF))
                                        .child(format!("切换为{}", target_game.short_cn())),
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
                                        .child(dot(if version_ok { SUCCESS } else { DANGER })),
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
                            // 两款游戏共用同一个按钮构造函数：文案、图标、尺寸、位置完全一致。
                            let launch_button = |label: &'static str,
                                                 vanilla: bool,
                                                 id: &'static str,
                                                 kind: Btn| {
                                btn_icon(label, "play", kind)
                                    .h(px(42.))
                                    .w_full()
                                    .rounded(px(R_LG))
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
                                    Btn::Primary,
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
                                    Btn::Subtle,
                                ))
                        })
                ),
            )
            .child(nav)
            .child(div().flex_1())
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
                        icon_button(if paused { "play" } else { "pause" }, 0xFFFFFF)
                            .size(px(26.))
                            .rounded_full()
                            .bg(rgba(0xFFFFFF1F))
                            .hover(|s| s.bg(rgba(0xFFFFFF38)))
                            .id("api-pause")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_api_pause(cx);
                            })),
                    )
                    .child(
                        icon_button("close", 0xFFFFFF)
                            .size(px(26.))
                            .rounded_full()
                            .bg(rgba(0xFFFFFF1F))
                            .hover(|s| s.bg(rgba(0xFFFFFF38)))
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
            Page::Home => "home",
            Page::Local => "box",
            Page::Online => "cloud",
        };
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
            .child(icon(icon_name, 17., ACCENT))
            .child(
                div()
                    .text_size(px(FS_LG))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(TEXT))
                    .child(page.title()),
            )
            .child(div().w(px(1.)).h(px(15.)).bg(rgb(BORDER)))
            .child(if page == Page::Local {
                // 两个游戏的本地模组页共用醒目贴士，替换原本模糊的标题小字。
                local_common::right_click_hint().into_any_element()
            } else {
                faint(if self.state.is_silksong() {
                    match page {
                        Page::Home => "游戏路径与 BepInEx",
                        Page::Local => unreachable!(),
                        Page::Online => "从 Thunderstore 挑选 BepInEx Mod",
                    }
                } else {
                    page.subtitle()
                })
                .into_any_element()
            })
            .child(div().flex_1())
            .child(
                btn_icon("使用教程", "book", Btn::Ghost)
                    .id("btn-guide")
                    .on_click(cx.listener(|this, _, _, cx| {
                        let key = if this.state.is_silksong() {
                            "usage_silksong"
                        } else {
                            "usage"
                        };
                        let doc = refs::load().doc(key);
                        this.open_document("使用教程".to_string(), doc.path, doc.repo, cx);
                    })),
            )
            .child(
                btn_icon("检查更新", "refresh", Btn::Ghost)
                    .id("btn-update")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.check_update(cx);
                        cx.notify();
                    })),
            )
            .child(
                btn_icon("关于", "shield", Btn::Ghost)
                    .id("btn-about")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.about(cx);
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
                    btn("退出登录", Btn::Danger)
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
                                    .child(btn_disabled("等待扫码…").flex_1().id("btn-login-qr"))
                                    .child(
                                        btn("取消", Btn::Ghost)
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
                                btn("取消", Btn::Ghost).id("btn-login-cancel").on_click(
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

    fn doc_overlay(&mut self, cx: &mut Context<Self>) -> Div {
        let Some(doc) = self.state.doc.as_ref() else {
            return div();
        };
        let title = doc.title.clone();
        let source = doc.source.clone();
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
            markdown_view(&body, &base_url, cx).into_any_element()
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
                                    btn_disabled("翻译中…")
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
                                btn("关闭", Btn::Subtle)
                                    .id("doc-close")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.state.doc = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        row()
                            .gap(px(6.))
                            .child(icon("cloud", 13., ACCENT))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .text_size(px(FS_XS))
                                    .text_color(rgb(TEXT_FAINT))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(if source.is_empty() {
                                        "远程文档".to_string()
                                    } else {
                                        source
                                    }),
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
                .min_w(px(252.))
                .max_h(px(385.))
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
                        .min_h(px(26.))
                        .px(px(10.))
                        .py(px(4.))
                        .rounded(px(R_SM))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(FS_SM))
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
                                .w(px(16.))
                                .h(px(16.))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(R_SM))
                                .text_size(px(13.))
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
                        .h(px(26.))
                        .px(px(10.))
                        .rounded(px(R_SM))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .text_size(px(FS_SM))
                        .text_color(rgb(TEXT_MUTED))
                        .hover(|s| s.bg(rgb(PANEL_HOVER)).text_color(rgb(TEXT)))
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
                .min_w(px(252.))
                .max_h(px(385.))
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
                            .w(px(14.))
                            .flex_shrink_0()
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
                        .min_h(px(26.))
                        .px(px(10.))
                        .py(px(4.))
                        .rounded(px(R_SM))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(FS_SM))
                        .text_color(rgb(if active { SUCCESS } else { TEXT_MUTED }))
                        .when(active, |d| d.bg(rgb(SUCCESS_SOFT)))
                        .when(!active, |d| d.hover(|s| s.bg(rgb(PANEL_HOVER))))
                        .child(
                            div()
                                .w(px(14.))
                                .flex_shrink_0()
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
                        .min_h(px(26.))
                        .px(px(10.))
                        .py(px(4.))
                        .rounded(px(R_SM))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(FS_SM))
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
                                .w(px(16.))
                                .h(px(16.))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(R_SM))
                                .text_size(px(13.))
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
                        .h(px(26.))
                        .px(px(10.))
                        .rounded(px(R_SM))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .text_size(px(FS_SM))
                        .text_color(rgb(TEXT_MUTED))
                        .hover(|s| s.bg(rgb(PANEL_HOVER)).text_color(rgb(TEXT)))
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
                    cx.notify();
                }))
                .child(menu)
                .into_any_element(),
        )
    }

    fn dialog_overlay(&mut self, cx: &mut Context<Self>) -> Div {
        let Some(dialog) = self.state.dialog.as_ref() else {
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
        let qr_url = match &dialog.action {
            DialogAction::ShowQr(url) if QUARK_LOGIN_UI_ENABLED => Some(url.clone()),
            _ => None,
        };

        let mut choice_list = col().gap(px(6.));
        for (index, (label, action)) in choices.into_iter().enumerate() {
            choice_list = choice_list.child(
                btn(label, Btn::Subtle)
                    .w_full()
                    .id(("dlg-choice", index))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(current) = this.state.dialog.as_mut() {
                            current.action = action.clone();
                        }
                        this.apply_dialog(cx);
                    })),
            );
        }

        let mut buttons = row().gap(px(8.)).justify_end();
        buttons = buttons.child(
            btn(
                if loading || has_confirm || has_choices {
                    "取消"
                } else {
                    "知道了"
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
                btn(label, if danger { Btn::Danger } else { Btn::Primary })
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
                            .child(div().flex_1()),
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
                    .child(buttons),
            )
    }
}

fn markdown_view(markdown: &str, base_url: &str, cx: &mut Context<AppRoot>) -> Div {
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
            lines = lines.child(inline_markdown_view(line, base_url, cx));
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
                            .child(inline_markdown_view(text, base_url, cx)),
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
                        .child(inline_markdown_view(&cell, base_url, cx)),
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
            quote_lines = quote_lines.child(inline_markdown_view(line, base_url, cx));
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
            if file.is_file() {
                content = content.child(
                    div()
                        .w_full()
                        .rounded(px(R_MD))
                        .overflow_hidden()
                        .bg(rgb(BG_SOFT))
                        .child(
                            img(art::doc_image_asset(base_url, &target))
                                .w_full()
                                .h(px(260.))
                                .object_fit(ObjectFit::Contain),
                        ),
                );
            } else {
                content = content.child(
                    div()
                        .w_full()
                        .text_size(px(FS_SM))
                        .text_color(rgb(TEXT_FAINT))
                        .child(format!("图片：{alt}（{target}）")),
                );
            }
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

fn inline_markdown_view(text: &str, base_url: &str, cx: &mut Context<AppRoot>) -> Div {
    let mut line = row().flex_wrap().items_start().w_full();
    let mut plain = String::new();
    let mut has_link = false;
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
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
                        let label = if raw_label.is_empty() { url.clone() } else { raw_label };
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
            if click_url.starts_with("http://") || click_url.starts_with("https://") {
                if let Err(e) = launch::open_url(&click_url) {
                    this.state.log_error(e);
                } else {
                    this.state.log_info(format!("已打开链接：{click_url}"));
                }
            } else if !click_base.trim().is_empty() {
                this.state.log_info(format!("在应用内打开文档：{click_url}"));
                this.open_document(
                    click_label.clone(),
                    click_url.clone(),
                    click_base.clone(),
                    cx,
                );
            } else {
                this.state.log_error(format!("无法打开链接：{click_url}"));
            }
            cx.notify();
        }))
}

fn fetch_document(repo_url: &str, path: &str) -> Result<(String, String, String), String> {
    let (text, source_url) = net::fetch_github_file(repo_url, path)?;
    let base_url = source_url
        .rsplit_once('/')
        .map(|(base, _)| format!("{base}/"))
        .unwrap_or_default();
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

fn silk_filter_label(name: &str) -> String {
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
        .pt(px(6.))
        .pb(px(2.))
        .gap(px(6.))
        .text_size(px(FS_SM))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(TEXT))
        .child(label.into())
        .child(div().flex_1())
        .child(
            div()
                .text_size(px(FS_XS))
                .text_color(rgb(TEXT_MUTED))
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

/// "1.5.78.11833" → "1.5.78"（侧边栏地方小，只留主版本）。
fn short_version(version: &str) -> String {
    version.split('.').take(3).collect::<Vec<_>>().join(".")
}

/// 网络图片的字节 → gpui 可渲染的格式（用 image crate 嗅探，不靠 URL 后缀）。
fn image_format_of(bytes: &[u8]) -> Option<gpui::ImageFormat> {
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
fn cover(appid: u32, height: f32) -> Div {
    let mut block = div()
        .h(px(height))
        .w_full()
        .flex_shrink_0()
        .rounded(px(R_MD))
        .overflow_hidden()
        .bg(linear_gradient(
            120.,
            linear_color_stop(rgb(ACCENT_SOFT), 0.),
            linear_color_stop(rgb(VIOLET_SOFT), 1.),
        ));
    if art::has_header(appid) {
        block = block.child(
            img(art::header_asset(appid))
                .size_full()
                .rounded(px(R_MD))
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
        if !DEBUG_PRINTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            let scale = window.scale_factor();
            if (scale - 1.0).abs() > 0.01 {
                apply_physical_size(window, 1280., 800., scale);
            }
        }

        let mut root = div()
            .relative()
            .size_full()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family(UI_FONT)
            .text_size(px(FS_BASE));

        // 首帧落在「在线模组」页时由 main.rs 建窗后触发自动加载，这里不再重复。

        // 不再有选游戏页：启动直接进入 config.json 里记住的游戏，封面负责切换。
        root = root.child(self.shell(window, cx));

        if let Some(menu) = self.dropdown_overlay(cx) {
            root = root.child(menu);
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
        assert!(dock.contains("btn_icon(\"一键复制\", \"copy\", Btn::Ghost)"));
        assert!(dock.contains("btn_icon(\"清空\", \"trash\", Btn::Ghost)"));
        assert!(dock.contains("if open { \"收起\" } else { \"展开\" }"));
        assert!(dock.contains("if open { \"chevron-down\" } else { \"chevron-up\" }"));
        for id in ["btn-copy-log", "btn-clear-log", "btn-log-toggle"] {
            assert!(dock.contains(id), "日志按钮 id 不能丢: {id}");
        }
    }

    #[test]
    fn fetch_online_refreshes_recent_activity() {
        let src = include_str!("app.rs");
        let src = src.split("#[cfg(test)]").next().unwrap_or(src);
        let start = src
            .find("pub fn fetch_online(")
            .expect("应有在线目录拉取");
        let end = start + src[start..]
            .find("pub fn prefetch_online_sizes(")
            .expect("应能定位到后续函数");
        let block = &src[start..end];
        assert!(block.contains("net::save_cached_modlinks(&xml, Some(&translations));"));
        assert!(block.contains("net::refresh_upstream_activity(&mods)"));
        assert!(block.contains("this.state.online_activity = net::load_mod_activity();"));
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
    fn boot_refreshes_upstream_activity_from_cache() {
        let src = include_str!("app.rs");
        let src = src.split("#[cfg(test)]").next().unwrap_or(src);
        let start = src.find("pub fn boot(").expect("应有启动流程");
        let end = start + src[start..]
            .find("pub fn switch_game(")
            .expect("应能定位到后续函数");
        let block = &src[start..end];
        assert!(block.contains("net::refresh_upstream_activity(&cached_mods)"));
        assert!(block.contains("this.state.online_activity = net::load_mod_activity()"));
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
    fn app_version_is_2_1_3() {
        assert_eq!(APP_VERSION, "2.1.3");
    }

    #[test]
    fn startup_update_payload_opens_dialog_only_for_newer_version() {
        use crate::backend::net::UpdateInfo;

        let current = "2.1.3";
        let fake = UpdateInfo {
            version: "2.1.4".into(),
            changelog: "修好了下载，界面也更好用了。".into(),
            link: "https://example.com/KnightModder.exe".into(),
            release_page: String::new(),
        };
        let (body, url) = AppRoot::startup_update_payload(&fake, current)
            .expect("发现新版本时应生成弹窗内容");
        assert!(body.contains("v2.1.4"));
        assert!(body.contains("v2.1.3"));
        assert!(body.contains("修好了下载"));
        assert!(url.as_ref().unwrap().contains("example.com"));

        let mut state = crate::state::AppState::load();
        state.dialog = None;
        state.show_update_available(body, url);
        let dialog = state.dialog.as_ref().expect("新版本应自动弹出更新窗口");
        assert_eq!(dialog.title, "发现新版本");
        assert!(dialog.body.contains("v2.1.4"));
        assert!(matches!(
            dialog.action,
            crate::state::DialogAction::ShowQr(_)
        ));

        for older in [current, "2.1.2"] {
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
    fn version_json_announces_2_1_3_with_readable_changelog() {
        let text = include_str!("../version.json");
        let value: serde_json::Value =
            serde_json::from_str(text).expect("version.json 必须是合法 JSON");
        assert_eq!(value.get("version").and_then(|v| v.as_str()), Some("2.1.3"));
        let changelog = value
            .get("changelog")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        assert!(changelog.lines().count() >= 6, "更新日志不能只写一两条");
        assert!(changelog.contains("一键安装") && changelog.contains("手动安装"));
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
        assert!(hollow_code.contains("btn(\"自动检测\""), "空洞骑士首页应有自动检测按钮");
        assert!(hollow_code.contains("auto_detect_hollow_dirs(cx)"));
        assert!(!hollow_code.contains("auto_detect_silksong_dirs(cx)"));

        let silk_page = include_str!("pages/silksong.rs");
        let silk_code = silk_page.split("#[cfg(test)]").next().unwrap_or(silk_page);
        assert!(silk_code.contains("btn(\"自动检测\""), "丝之歌首页应有自动检测按钮");
        assert!(silk_code.contains("auto_detect_silksong_dirs(cx)"));
        assert!(!silk_code.contains("auto_detect_hollow_dirs(cx)"));

        let src = include_str!("app.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        assert!(code.contains("pub fn auto_detect_hollow_dirs"));
        assert!(code.contains("pub fn auto_detect_silksong_dirs"));
        assert!(!code.contains("detect_all_games"));
        assert!(code.contains("这个目录是不是你的《{game_name}》目录？"));
        assert!(code.contains("DialogAction::UseDetectedDir"));
        assert!(code.contains("current.action = action.clone()"));
        assert!(code.contains("self.start_detection(None, cx)"), "启动时应后台预热检测");
        assert!(code.contains("cached_detected_dirs"), "点击时应优先读缓存");
        assert!(code.contains("detect_all_once"), "两款游戏应一次遍历同时收集");
    }

    #[test]
    fn empty_hollow_path_is_not_shown_as_version_mismatch() {
        let home = include_str!("pages/home.rs");
        let code = home.split("#[cfg(test)]").next().unwrap_or(home);
        assert!(code.contains("let has_path = !self.state.game_path.is_empty();"));
        assert!(code.contains("badge(\"未选择\", TEXT_MUTED, RAISED)"));
        assert!(code.contains("let status_color = if !has_path"));
        let has_path_at = code.find("let has_path").unwrap();
        let mismatch_at = code.find("badge(\"版本不符\"").unwrap();
        assert!(has_path_at < mismatch_at, "版本不符徽章必须在有路径分支内");

        let online = include_str!("pages/online.rs");
        let online_code = online.split("#[cfg(test)]").next().unwrap_or(online);
        assert!(online_code.contains("if self.state.game_path.is_empty()"));
        assert!(online_code.contains("\"先选择游戏目录\""));
        let path_at = online_code.find("if self.state.game_path.is_empty()").unwrap();
        let mismatch_at = online_code.find("\"版本不符，无法更新\"").unwrap();
        assert!(path_at < mismatch_at);
    }
}
