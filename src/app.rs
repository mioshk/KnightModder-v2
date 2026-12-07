//! 应用根视图：选择页 / 主界面外壳 / 侧边栏 / 顶部工具栏 / 弹窗。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{
    div, img, linear_color_stop, linear_gradient, prelude::*, px, rgb, rgba, ClipboardItem,
    Context, Div, Entity, FontWeight, IntoElement, ObjectFit, Render, ScrollHandle,
    UniformListScrollHandle, Window,
};

use crate::backend::{
    api, art, config, launch, net, online_install, quark, quark_login, refs, steam, Msg,
};
use crate::log_view::{LogLineData, LogView};
use crate::state::{
    AppState, Dialog, DialogAction, Game, LocalSort, LoginStatus, LogLevel, Mode, OnlineSort, Page,
};
use crate::text_field::TextField;
use crate::theme::*;
use crate::widgets::*;

pub const APP_VERSION: &str = "2.0.0";

static DEBUG_PRINTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 后台下载线程 → 界面线程的事件。
enum InstallEvent {
    Msg(Msg),
    Progress(u64, u64),
    Done(Result<online_install::Installed, String>),
}

/// API 安装后台线程 → 界面线程的事件。
enum ApiEvent {
    Msg(Msg),
    Progress(u64, u64),
    Done(Result<(), String>),
}

pub struct AppRoot {
    pub state: AppState,
    pub local_search: Entity<TextField>,
    pub online_search: Entity<TextField>,
    /// 夸克登录弹窗里粘贴 Cookie 的输入框
    pub login_field: Entity<TextField>,
    /// 取消扫码登录：后台轮询每 2 秒看一次这个标记
    pub login_cancel: Arc<AtomicBool>,
    /// 底部日志坞的可选中文本视图
    pub log_view: Entity<LogView>,
    /// 底部日志坞的滚动条：新日志到达时自动滚到底部
    pub log_scroll: ScrollHandle,
    pub log_scroll_len: usize,
    /// 两个列表的滚动条：handle 读滚动状态，drag 记住拖拽起点。
    pub local_scroll: ScrollHandle,
    pub online_scroll: UniformListScrollHandle,
    pub local_scrollbar_drag: Arc<Mutex<Option<ScrollbarDrag>>>,
    pub online_scrollbar_drag: Arc<Mutex<Option<ScrollbarDrag>>>,
}

impl AppRoot {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let local_search = cx.new(|cx| TextField::new("搜索本地 Mod…", cx));
        cx.observe(&local_search, |this, field, cx| {
            this.state.local_query = field.read(cx).content();
            this.state.online.selected = 0;
            cx.notify();
        })
        .detach();

        let online_search = cx.new(|cx| TextField::new("搜索在线 Mod…", cx));
        cx.observe(&online_search, |this, field, cx| {
            this.state.online.query = field.read(cx).content();
            this.state.online.selected = 0;
            cx.notify();
        })
        .detach();

        let login_field = cx.new(|cx| TextField::new("粘贴夸克 Cookie（__pus=…; __puus=…）", cx));

        let mut state = AppState::load();
        state.refresh_mods();
        let log_scroll_len = state.log.len();
        let log_view = cx.new(|cx| LogView::new(cx));

        Self {
            state,
            local_search,
            online_search,
            login_field,
            login_cancel: Arc::new(AtomicBool::new(false)),
            log_view,
            log_scroll: ScrollHandle::default(),
            log_scroll_len,
            local_scroll: ScrollHandle::default(),
            online_scroll: UniformListScrollHandle::default(),
            local_scrollbar_drag: Arc::new(Mutex::new(None)),
            online_scrollbar_drag: Arc::new(Mutex::new(None)),
        }
    }

    /// 窗口建好后调用（不能在 `new()` 里做——那时实体还没建好，spawn 出来的回调
    /// 永远不会跑）。启动时三件事并行：拉在线目录、取 Steam 封面、校验夸克账号。
    pub fn boot(&mut self, cx: &mut Context<Self>) {
        // 清掉上次异常退出留下的登录用浏览器配置（正常关闭会自己删）
        cx.background_executor()
            .spawn(async { quark_login::clean_profiles() })
            .detach();

        // 先刷新云端引用清单，再拉在线目录；失败时用缓存/默认值继续。
        let refs_task = cx
            .background_executor()
            .spawn(async { refs::refresh() });
        cx.spawn(async move |this, cx| {
            let result = refs_task.await;
            let _ = this.update(cx, |this, cx| {
                if let Err(e) = result {
                    this.state.log_warning(format!("引用清单刷新失败，使用本地缓存：{e}"));
                }
                if this.state.online.mods.is_empty() && !this.state.online.loading {
                    this.fetch_online(cx);
                }
                cx.notify();
            });
        })
        .detach();

        self.verify_quark(cx);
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
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择《空洞骑士》游戏目录".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                if let Some(path) = paths.first() {
                    this.update(cx, |this, cx| {
                        this.state.set_game_path(&path.to_string_lossy());
                        cx.notify();
                    })
                    .ok();
                }
            }
        })
        .detach();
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

    /// 后台拉取在线目录。
    pub fn fetch_online(&mut self, cx: &mut Context<Self>) {
        if self.state.online.loading {
            return;
        }
        self.state.online.loading = true;
        self.state.online.error.clear();
        cx.notify();

        let task = cx
            .background_executor()
            .spawn(async move { net::fetch_modlinks_if_changed() });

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
                cx.notify();
            });
        })
        .detach();
    }

    /// 安装在线列表里第 `index` 个 Mod（行内「安装 / 更新」按钮与详情卡共用）。
    /// 会自动先装缺的在线依赖；`force` 由「本地是否已装」决定，已装即覆盖重装。
    pub fn install_online(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.state.online.installing.is_some() {
            self.state
                .log_warning("已有安装任务在进行，请等它结束");
            cx.notify();
            return;
        }
        self.state.online.selected = index;
        let Some(target) = self.state.selected_online().cloned() else {
            return;
        };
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
        self.state.online.installing = Some(label.clone());
        self.state.online.stage = "准备中…".to_string();
        self.state.online.progress = None;
        cx.notify();

        let (tx, rx) = mpsc::channel::<InstallEvent>();
        let progress_tx = tx.clone();
        let worker = cx.background_executor().spawn(async move {
            let mut report = |msg: Msg| {
                let _ = tx.send(InstallEvent::Msg(msg));
            };
            let result = online_install::install(
                &game,
                &all,
                &target,
                force,
                &mut report,
                &mut |done, total| {
                    let _ = progress_tx.send(InstallEvent::Progress(done, total));
                },
            );
            let _ = tx.send(InstallEvent::Done(result));
        });
        worker.detach();

        cx.spawn(async move |this, cx| loop {
            let events: Vec<InstallEvent> = rx.try_iter().collect();
            let finished = events
                .iter()
                .any(|e| matches!(e, InstallEvent::Done(_)));
            let applied = this.update(cx, |this, cx| {
                for event in events {
                    match event {
                        InstallEvent::Msg(msg) => this.state.push_msg(msg),
                        InstallEvent::Progress(done, total) => {
                            this.state.online.progress = Some((done, total));
                            this.state.online.stage = "下载中".to_string();
                        }
                        InstallEvent::Done(result) => {
                            this.state.online.installing = None;
                            this.state.online.progress = None;
                            this.state.online.stage.clear();
                            match result {
                                Ok(installed) => {
                                    this.state.refresh_mods();
                                    this.state.log_success(format!(
                                        "已安装 {} v{}",
                                        installed.name, installed.version
                                    ));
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

        self.state.api_installing = true;
        self.state.api_progress = None;
        self.state.api_stage = "准备中…".to_string();
        cx.notify();

        let (tx, rx) = mpsc::channel::<ApiEvent>();
        let progress_tx = tx.clone();
        let worker = cx.background_executor().spawn(async move {
            let mut report = |msg: Msg| {
                let _ = tx.send(ApiEvent::Msg(msg));
            };
            let result = api::install(&path, &mut report, &mut |done, total| {
                let _ = progress_tx.send(ApiEvent::Progress(done, total));
            });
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
                            if this.state.api_stage != "下载中" {
                                this.state.api_stage = "下载中".to_string();
                                this.state.log_info("正在下载 Modding API 安装包…");
                            }
                            this.state.api_progress = Some((done, total));
                        }
                        ApiEvent::Done(result) => {
                            this.state.api_installing = false;
                            this.state.api_progress = None;
                            this.state.api_stage.clear();
                            match result {
                                Ok(()) => {
                                    let game_path = this.state.game_path.clone();
                                    this.state.api_enabled = api::is_enabled(&game_path);
                                    this.state.refresh();
                                    this.state.log_success("Modding API 已安装");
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
            DialogAction::Logout => {
                self.logout_quark(cx);
                self.state.login_open = false;
            }
            DialogAction::ShowQr(_) => {}
            DialogAction::CheckUpdate => {}
        }
        cx.notify();
    }

    // ==================== 布局 ====================

    fn shell(&mut self, cx: &mut Context<Self>) -> Div {
        let body = match self.state.page {
            Page::Home => self.home_view(cx).into_any_element(),
            Page::Local => self.local_view(cx).into_any_element(),
            Page::Online => self.online_view(cx).into_any_element(),
        };

        div()
            .flex()
            .flex_col()
            .size_full()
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
                            .child(self.header(cx))
                            .child(div().flex_1().min_h(px(0.)).overflow_hidden().child(body)),
                    ),
            )
            .child(self.log_dock(cx))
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
            .when(open, |d| d.h(px(168.)))
            .when(!open, |d| d.h(px(32.)))
            .child(
                row()
                    .h(px(30.))
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(8.))
                    .px(px(12.))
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
                                btn("一键复制", Btn::Ghost)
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
                        btn("清空", Btn::Ghost)
                            .id("btn-clear-log")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.log.clear();
                                cx.notify();
                            })),
                    )
                    .child(
                        btn(if open { "收起" } else { "展开" }, Btn::Ghost)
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
        let mode = self.state.mode.unwrap_or(Mode::ModdingApi);
        let version_ok = self.state.version.ok;
        let api_on = self.state.api_enabled;
        let version_text = if version_ok {
            short_version(&self.state.version.version)
        } else if self.state.game_path.is_empty() {
            "未选择游戏".to_string()
        } else {
            "版本未通过校验".to_string()
        };
        let mods_count = self.state.local_mods.len();
        let online_count = self.state.online.mods.len();
        let api_ready = version_ok && self.state.busy.is_none();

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
                .on_click(cx.listener(move |this, _, _, cx| {
                    if page == Page::Local {
                        this.state.refresh_mods();
                    }
                    if page == Page::Online
                        && this.state.online.mods.is_empty()
                        && !this.state.online.loading
                    {
                        this.fetch_online(cx);
                    }
                    this.state.close_dropdowns();
                    this.state.page = page;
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
                        .child(cover(art::HOLLOW_APPID, 88.))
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
                                .child(faint(format!("{} · {}", mode.name(), version_text))),
                        )
                        .child(
                            col()
                                .gap(px(8.))
                                .child(
                                    btn_icon("启动游戏", "play", Btn::Primary)
                                        .h(px(42.))
                                        .w_full()
                                        .id("btn-launch")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let path = this.state.game_path.clone();
                                            if path.is_empty() {
                                                this.state.show_error(
                                                    "未选择游戏路径",
                                                    "请先选择《空洞骑士》游戏目录。",
                                                );
                                            } else {
                                                match launch::launch(&path) {
                                                    Ok(msg) => this.state.log_success(msg),
                                                    Err(e) => this
                                                        .state
                                                        .show_error("无法启动游戏", e),
                                                }
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    if self.state.api_installing {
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
                                            .unwrap_or(0);
                                        let stage = if self.state.api_stage.is_empty() {
                                            "安装中".to_string()
                                        } else {
                                            self.state.api_stage.clone()
                                        };
                                        col()
                                            .h(px(38.))
                                            .justify_center()
                                            .gap(px(6.))
                                            .child(progress_bar(pct))
                                            .child(
                                                div()
                                                    .text_size(px(FS_XS))
                                                    .text_color(rgb(TEXT_MUTED))
                                                    .child(format!("{stage} · {pct}%")),
                                            )
                                            .into_any_element()
                                    } else if api_ready {
                                        if api_on {
                                            btn_icon("还原原版游戏", "refresh", Btn::Subtle)
                                                .h(px(38.))
                                                .w_full()
                                                .id("btn-restore")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    let path = this.state.game_path.clone();
                                                    this.state.busy = Some("还原中");
                                                    let mut queued = Vec::new();
                                                    let result = api::restore(&path, &mut |m| queued.push(m));
                                                    this.state.busy = None;
                                                    for m in queued {
                                                        this.state.push_msg(m);
                                                    }
                                                    match result {
                                                        Ok(_) => {
                                                            this.state.api_enabled = api::is_enabled(&path);
                                                            this.state.refresh();
                                                            this.state.log_success("已还原原版游戏");
                                                        }
                                                        Err(e) => this
                                                            .state
                                                            .show_error("还原原版游戏失败", e),
                                                    }
                                                    cx.notify();
                                                }))
                                                .into_any_element()
                                        } else {
                                            btn_icon("安装 API", "download", Btn::Primary)
                                                .h(px(38.))
                                                .w_full()
                                                .id("btn-api-install")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.install_api(cx);
                                                }))
                                                .into_any_element()
                                        }
                                    } else {
                                        let (label, icon_name) = if !version_ok {
                                            ("请选择1.5.78版游戏", "shield")
                                        } else if api_on {
                                            ("还原原版游戏", "refresh")
                                        } else {
                                            ("安装 API", "download")
                                        };
                                        btn_disabled_icon(label, icon_name)
                                            .h(px(38.))
                                            .w_full()
                                            .into_any_element()
                                    },
                                ),
                        )
                ),
            )
            .child(nav)
            .child(div().flex_1())
            .child(
                div().p(px(10.)).child(
                    btn_icon("切换游戏 / 模式", "grid", Btn::Subtle)
                        .w_full()
                        .id("btn-switch-game")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.back_to_select();
                            cx.notify();
                        })),
                ),
            )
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
            .child(faint(page.subtitle()))
            .child(div().flex_1())
            .child(
                btn_icon("使用教程", "book", Btn::Ghost)
                    .id("btn-guide")
                    .on_click(cx.listener(|this, _, _, cx| {
                        let doc = refs::load().doc("usage");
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
            .child(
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
                            this.state.online_tag_open = false;
                        } else {
                            this.open_login(cx);
                        }
                        cx.notify();
                    })),
            )
    }

    fn select_view(&mut self, cx: &mut Context<Self>) -> Div {
        let has_path = !self.state.game_path.is_empty();
        let path_hint = if has_path {
            format!(
                "已记住的游戏路径：{}　（{}）",
                self.state.game_path,
                if self.state.version.ok { "1.5.78 校验通过" } else { "版本未通过" }
            )
        } else {
            "还没有设置游戏路径，进入后可在首页选择".to_string()
        };

        div()
            .relative()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .size_full()
            .gap(px(26.))
            // 背景：整屏斜向渐变（gpui 没有模糊，画圆一定会露出硬边，所以不用光斑）
            .bg(linear_gradient(
                150.,
                linear_color_stop(rgba(0x172B55FF), 0.),
                linear_color_stop(rgb(BG), 0.72),
            ))
            .child(
                col()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(FS_TITLE))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(TEXT))
                            .child("选择要管理的游戏"),
                    )
                    .child(muted("《空洞骑士》已完整支持 1.5.78 · 《丝之歌》在计划中")),
            )
            .child(
                row()
                    .gap(px(18.))
                    .items_start()
                    .child(self.game_card(cx, Game::Hollow, "完整支持 1.5.78", true))
                    .child(self.game_card(cx, Game::Silksong, "仅计划支持 BepInEx", false)),
            )
            .child(faint(path_hint))
    }

    fn game_card(
        &mut self,
        cx: &mut Context<Self>,
        game: Game,
        note: &'static str,
        hollow: bool,
    ) -> Div {
        let appid = if hollow {
            art::HOLLOW_APPID
        } else {
            art::SILKSONG_APPID
        };
        let mut modes = row().gap(px(8.));
        if hollow {
            modes = modes.child(
                btn_icon("用 Modding API 进入", "play", Btn::Primary)
                    .id("mode-api")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state.enter(Game::Hollow, Mode::ModdingApi);
                        cx.notify();
                    })),
            );
        } else {
            modes = modes.child(btn_icon("BepInEx（适配中）", "box", Btn::Subtle).id(
                "mode-bepinex-ss",
            ).on_click(cx.listener(|this, _, _, cx| {
                this.state
                    .log_warning("BepInEx 模式还在适配中，请先用 Modding API");
                cx.notify();
            })));
        }

        col()
            .w(px(344.))
            .rounded(px(R_XL))
            .overflow_hidden()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(BORDER))
            .hover(|s| s.border_color(rgb(BORDER_STRONG)))
            .child(cover(appid, 150.))
            .child(
                col()
                    .gap(px(9.))
                    .p(px(16.))
                    .child(
                        row()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(FS_XL))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(TEXT))
                                    .child(game.name()),
                            )
                            .child(div().flex_1())
                            .child(if hollow {
                                badge("完整支持", SUCCESS, SUCCESS_SOFT)
                            } else {
                                badge("计划中", TEXT_MUTED, RAISED)
                            }),
                    )
                    .child(faint(game.desc()))
                    .child(muted(note))
                    .child(div().pt(px(4.)).child(modes)),
            )
    }

    /// 登录弹窗：步骤说明 + Cookie 输入 + 验证状态。
    fn login_overlay(&mut self, cx: &mut Context<Self>) -> Div {
        if !self.state.login_open {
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
        } else if self.state.online_tag_open {
            let mut menu = dropdown_panel()
                .min_w(px(190.))
                .id("online-tag-menu")
                .overflow_y_scroll();
            let current = self.state.online_tag.clone();
            menu = menu.child(
                dropdown_item("全部", current.is_none())
                    .id("online-tag-all")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state.online_tag = None;
                        this.state.close_dropdowns();
                        this.state.online.selected = 0;
                        cx.notify();
                    })),
            );
            for (index, tag) in self.state.online_tags().into_iter().enumerate() {
                let value = tag.clone();
                let selected = current.as_deref() == Some(tag.as_str());
                menu = menu.child(
                    dropdown_item(tag, selected)
                        .id(("online-tag-option", index))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.online_tag = Some(value.clone());
                            this.state.close_dropdowns();
                            this.state.online.selected = 0;
                            cx.notify();
                        })),
                );
            }
            menu
        } else if self.state.online_sort_open {
            let mut menu = dropdown_panel()
                .id("online-sort-menu")
                .overflow_y_scroll();
            let current = self.state.online_sort;
            for (value, label) in [
                (OnlineSort::Name, "名称"),
                (OnlineSort::Recent, "最近更新"),
            ] {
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
        } else if self.state.account_open {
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
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation());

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
        let loading = matches!(&dialog.action, DialogAction::CheckUpdate);
        let qr_url = match &dialog.action {
            DialogAction::ShowQr(url) => Some(url.clone()),
            _ => None,
        };

        let mut buttons = row().gap(px(8.)).justify_end();
        buttons = buttons.child(
            btn(
                if loading || has_confirm { "取消" } else { "知道了" },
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

fn title_row(title: &str, danger: bool) -> Div {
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

impl Render for AppRoot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !DEBUG_PRINTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            let scale = window.scale_factor();
            if (scale - 1.0).abs() > 0.01 {
                apply_physical_size(window, 1180., 760., scale);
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

        root = if self.state.game.is_none() {
            root.child(self.select_view(cx))
        } else {
            root.child(self.shell(cx))
        };

        if let Some(menu) = self.dropdown_overlay(cx) {
            root = root.child(menu);
        }
        if self.state.dialog.is_some() {
            root = root.child(self.dialog_overlay(cx));
        }
        if self.state.doc.is_some() {
            root = root.child(self.doc_overlay(cx));
        }
        if self.state.login_open {
            root = root.child(self.login_overlay(cx));
        }
        root
    }
}

/// gpui 0.2 在 Windows 上按逻辑像素建窗、按物理像素渲染：150% 缩放下窗口会比
/// 内容小 1/3，右侧与底部被裁掉。`Window::resize` 走异步 SetWindowPos 不生效，
/// 而同线程直接 SetWindowPos 会被 gpui 的 WM_SIZE 处理改回去，所以延迟到首帧之后
/// 从另一条线程再设一次物理尺寸。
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
            let mut info = win32_dpi::MONITORINFO {
                cb_size: std::mem::size_of::<win32_dpi::MONITORINFO>() as u32,
                ..Default::default()
            };
            let monitor = win32_dpi::MonitorFromWindow(raw, win32_dpi::MONITOR_DEFAULTTONEAREST);
            let _ = win32_dpi::GetMonitorInfoW(monitor, &mut info);
            let work = info.rc_work;
            let x = work.left + ((work.right - work.left - target_w) / 2).max(0);
            let y = work.top + ((work.bottom - work.top - target_h) / 2).max(0);
            win32_dpi::SetWindowPos(
                raw,
                std::ptr::null_mut(),
                x,
                y,
                target_w,
                target_h,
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
