//! 插件中心：exe 只做通用 DLL 插件宿主（单卡片页 / 右上统一安装 / 软件内独立插件页面）。
//! 卡片分未安装和已安装两种：未装只能扫码下载，已装为打开插件 + 卸载。
//! 插件界面由 DLL 返回描述，宿主在 KnightModder 窗口内容区渲染成独立页面；插件本身没有窗口。

use gpui::{
    div, img, linear_color_stop, linear_gradient, prelude::*, px, Context, Div, FontWeight,
    IntoElement, ObjectFit, StatefulInteractiveElement, Window,
};

use std::time::Duration;

use serde_json::{json, Value};

use crate::app::{AppRoot, PluginInlineEdit};
use crate::backend::{launch, plugin_web, plugins};
use crate::text_field::TextField;
use crate::theme::*;
use crate::widgets::*;

/// 单卡片页用的合并条目：目录里的可下载插件 + 已安装的 DLL。
#[derive(Clone)]
struct PluginCardData {
    id: String,
    name: String,
    description: String,
    /// 云端清单里的版本号；已安装但云端清单没有该插件时为空。
    cloud_version: String,
    /// 已安装插件自身的版本号；未安装时为空。
    installed_version: String,
    has_update: bool,
    game: String,
    tags: Vec<String>,
    installed: bool,
    url: String,
    package: Option<plugins::PluginPackage>,
}

/// 仅用于临时预览构建（KM_PLUGIN_PREVIEW_UPDATE=1）：把已安装插件的云端版本号伪造为高一级，
/// 方便查看「有更新」时的版本标记与更新按钮样式；正式构建不会进入这个分支。
fn preview_newer_version(version: &str) -> String {
    let mut parts: Vec<u64> = version
        .trim()
        .trim_start_matches(['v', 'V'])
        .split(['.', '-', '_'])
        .map(|part| {
            part.chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse::<u64>()
                .unwrap_or(0)
        })
        .collect();
    if parts.is_empty() {
        return "1.0.1".to_string();
    }
    while parts.len() < 3 {
        parts.push(0);
    }
    if let Some(last) = parts.last_mut() {
        *last += 1;
    }
    parts
        .iter()
        .map(|part| part.to_string())
        .collect::<Vec<_>>()
        .join(".")
}

fn plugin_game_label(value: &str, current: &str) -> String {
    if value.eq_ignore_ascii_case("both")
        || value.eq_ignore_ascii_case("all")
        || value.trim() == "*"
    {
        "HK / SS".to_string()
    } else {
        current.to_uppercase()
    }
}

impl AppRoot {
    /// 插件中心：只有一个卡片网格，不再拆「插件商店 / 我的插件」两个页面。
    /// 打开的插件由 shell() 占满内容区渲染成独立页面，这里只负责卡片页本身。
    pub(crate) fn plugins_view(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let game = if self.state.is_silksong() { "ss" } else { "hk" };
        let catalog: Vec<plugins::CatalogEntry> = self
            .state
            .plugin_catalog
            .iter()
            .filter(|entry| entry.matches_game(game))
            .cloned()
            .collect();
        let installed = self.state.installed_plugins.clone();

        let preview_update = option_env!("KM_PLUGIN_PREVIEW_UPDATE").is_some();
        let mut cards: Vec<PluginCardData> = Vec::new();
        for entry in catalog {
            let package = installed
                .iter()
                .find(|plugin| plugin.info.id == entry.id)
                .cloned();
            let installed_flag = package.is_some();
            let installed_version = package
                .as_ref()
                .map(|plugin| plugin.info.version.clone())
                .unwrap_or_default();
            let mut cloud_version = entry.version.clone();
            if preview_update && installed_flag {
                if cloud_version.trim().is_empty()
                    || !crate::state::version_gt(&cloud_version, &installed_version)
                {
                    cloud_version = preview_newer_version(&installed_version);
                }
            }
            let has_update = installed_flag
                && !cloud_version.trim().is_empty()
                && !installed_version.trim().is_empty()
                && crate::state::version_gt(&cloud_version, &installed_version);
            cards.push(PluginCardData {
                id: entry.id.clone(),
                name: entry.name.clone(),
                description: entry.description.clone(),
                cloud_version,
                installed_version,
                has_update,
                game: plugin_game_label(&entry.game, game),
                tags: entry.tags.clone(),
                installed: installed_flag,
                url: entry.quark_url.clone(),
                package,
            });
        }
        for plugin in installed {
            if cards.iter().any(|card| card.id == plugin.info.id) {
                continue;
            }
            let installed_version = plugin.info.version.clone();
            let cloud_version = if preview_update {
                preview_newer_version(&installed_version)
            } else {
                String::new()
            };
            let has_update = !cloud_version.is_empty()
                && crate::state::version_gt(&cloud_version, &installed_version);
            cards.push(PluginCardData {
                id: plugin.info.id.clone(),
                name: plugin.info.name.clone(),
                description: plugin.info.description.clone(),
                cloud_version,
                installed_version,
                has_update,
                game: plugin_game_label(&plugin.info.game, game),
                tags: Vec::new(),
                installed: true,
                url: String::new(),
                package: Some(plugin),
            });
        }

        let mut grid = div().w_full().flex().flex_wrap().gap(px(14.));
        if cards.is_empty() {
            grid = grid.child(
                card()
                    .w_full()
                    .p(px(20.))
                    .gap(px(8.))
                    .items_center()
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT))
                            .child("暂无可选插件"),
                    )
                    .child(muted("点右上角「+ 安装插件」安装插件包。")),
            );
        } else {
            for (index, item) in cards.iter().enumerate() {
                let is_game_tag = |value: &str| {
                    let value = value.trim();
                    value.eq_ignore_ascii_case("hk")
                        || value.eq_ignore_ascii_case("ss")
                        || value.eq_ignore_ascii_case("hk / ss")
                        || value == item.game
                };
                let mut tags = row().gap(px(6.)).h(px(22.)).overflow_hidden();
                // 游戏标记已固定显示在下方状态行，标签行不再重复放 HK / SS。
                for value in item.tags.iter().filter(|value| !is_game_tag(value)) {
                    tags = tags.child(tag(value.clone()));
                }

                let description = if item.description.trim().is_empty() {
                    "DLL 插件 · 界面在 KnightModder 弹窗内显示".to_string()
                } else {
                    item.description.clone()
                };

                let mut actions = row().w_full().h(px(32.)).gap(px(8.));
                if item.installed {
                    if let Some(plugin) = item.package.clone() {
                        actions = actions.child(
                            btn("打开插件", Btn::Open)
                                .h(px(32.))
                                .flex_1()
                                .id(("plugin-open", index))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_plugin(plugin.clone(), window, cx);
                                })),
                        );
                    }
                    if item.has_update {
                        let name = item.name.clone();
                        let url = item.url.clone();
                        let new_version = item.cloud_version.clone();
                        actions = actions.child(
                            btn_icon("更新", "refresh", Btn::Warning)
                                .id(("plugin-update", index))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if url.trim().is_empty() {
                                        this.state.show_error(
                                            "下载链接缺失",
                                            format!(
                                                "插件「{}」还没有配置夸克下载链接。",
                                                name
                                            ),
                                        );
                                    } else {
                                        this.state.show_link(
                                            format!("{} · 更新到 v{}", name, new_version),
                                            "用手机夸克APP扫码转存新版插件包，使用PC端夸克下载，点右上角“安装插件”来更新。",
                                            url.clone(),
                                        );
                                    }
                                    cx.notify();
                                })),
                        );
                    }
                    let id = item.id.clone();
                    actions = actions.child(
                        btn("卸载", Btn::Ghost)
                            .id(("plugin-uninstall", index))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.uninstall_plugin(id.clone(), cx);
                            })),
                    );
                } else {
                    let name = item.name.clone();
                    let url = item.url.clone();
                    actions = actions.child(
                        btn("扫码下载", Btn::Subtle)
                            .flex_1()
                            .id(("plugin-qr", index))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if url.trim().is_empty() {
                                    this.state.show_error(
                                        "下载链接缺失",
                                        format!("插件「{}」还没有配置夸克下载链接。", name),
                                    );
                                } else {
                                    this.state.show_link(
                                        format!("{} · 扫码下载", name),
                                        "用手机夸克APP扫码转存本插件，使用PC端夸克下载，点右上角“安装插件”来安装。",
                                        url.clone(),
                                    );
                                }
                                cx.notify();
                            })),
                    );
                }

                // 卡片内各区块固定高度（标题单行、说明两行、标签/状态单行），
                // 保证不同描述长度的卡片高度一致，分隔线、版本行和按钮逐行对齐。
                let card_el = card()
                    .w(px(300.))
                    .p(px(16.))
                    .gap(px(9.))
                    .child(
                        div()
                            .w_full()
                            .h(px(22.))
                            .line_height(px(22.))
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(item.name.clone()),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(38.))
                            .line_height(px(19.))
                            .text_size(px(FS_SM))
                            .text_color(rgb(TEXT_MUTED))
                            .overflow_hidden()
                            .line_clamp(2)
                            .text_ellipsis()
                            .child(description),
                    )
                    .child(tags)
                    .child(divider())
                    .child(
                        row()
                            .w_full()
                            .h(px(22.))
                            .gap(px(6.))
                            .overflow_hidden()
                            .when(!item.cloud_version.trim().is_empty(), |d| {
                                let (fg, bg) = if item.has_update {
                                    (WARNING, WARNING_SOFT)
                                } else {
                                    (TEXT_MUTED, RAISED)
                                };
                                d.child(badge(format!("云端 v{}", item.cloud_version), fg, bg))
                            })
                            .when(!item.installed_version.trim().is_empty(), |d| {
                                d.child(badge(
                                    format!("已装 v{}", item.installed_version),
                                    TEXT_MUTED,
                                    RAISED,
                                ))
                            })
                            .child(badge(item.game.clone(), CYAN, CYAN_SOFT)),
                    )
                    .child(actions);
                grid = grid.child(card_el);
            }
        }

        col()
            .id("plugin-center-page")
            .size_full()
            .gap(px(14.))
            .p(px(18.))
            .child(
                row()
                    .gap(px(10.))
                    .items_center()
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT))
                            .child("插件中心"),
                    )
                    .child(div().flex_1())
                    .child(
                        btn("刷新", Btn::Ghost)
                            .id("plugin-refresh")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.refresh_plugins();
                                this.refresh_plugins_from_cloud(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        btn("+ 安装插件", Btn::Open)
                            .h(px(32.))
                            .id("plugin-install-package")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pick_plugin_package(cx);
                            })),
                    ),
            )
            .child(grid)
    }

    /// 后台刷新云端插件清单；失败时保留缓存，不打扰用户。
    pub(crate) fn refresh_plugins_from_cloud(&mut self, cx: &mut Context<Self>) {
        let task = cx
            .background_executor()
            .spawn(async move { plugins::fetch_and_cache() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(entries) => {
                        this.state.plugin_catalog = entries;
                        this.state.log_info("插件列表已刷新");
                    }
                    Err(e) => this
                        .state
                        .log_warning(format!("插件清单同步失败，使用本地缓存：{e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 打开插件：插件包走内嵌 WebView2 + 插件自己的 ui/ 目录；旧版单 DLL 仍走声明式界面。
    pub fn open_plugin(
        &mut self,
        plugin: plugins::PluginPackage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        crate::backend::applog::trace(format!(
            "打开插件：id={} name={} version={} dll={} ui={:?}",
            plugin.info.id,
            plugin.info.name,
            plugin.info.version,
            plugin.path.display(),
            plugin.ui_entry
        ));
        self.close_plugin(cx);
        let ctx = self.plugin_context();
        if plugin.is_web() {
            let entry = plugin.ui_entry.clone();
            let dll_path = plugin.path.clone();
            let parent_hwnd = raw_window_handle::HasWindowHandle::window_handle(&*window)
                .ok()
                .and_then(|handle| match handle.as_raw() {
                    raw_window_handle::RawWindowHandle::Win32(raw) => Some(raw.hwnd.get()),
                    _ => None,
                });
            let Some(parent_hwnd) = parent_hwnd else {
                self.state
                    .show_error("加载插件界面失败", "无法获取主窗口句柄".to_string());
                cx.notify();
                return;
            };
            self.plugin_web_instance = self.plugin_web_instance.wrapping_add(1);
            let instance = self.plugin_web_instance;
            self.state.plugin_view = Some(plugins::PluginView::default());
            self.state.active_plugin = Some(plugin);
            self.state.page = crate::state::Page::Plugins;
            cx.notify();
            // WebView2 的同步创建（wry 的 wait_with_pump）会抽干当前线程消息队列。不能在
            // gpui 的点击/更新回调里直接创建，否则抽出的 gpui 任务会重入并触发
            // `RefCell already borrowed` panic（窗口过程里无法 unwind，进程直接退出）。
            // 放到前景任务里执行：任务由消息循环轮询，此时 App 没有被借用。
            cx.spawn(async move |this, cx| {
                crate::backend::applog::trace(format!(
                    "创建插件 WebView：hwnd=0x{parent_hwnd:X} source={}",
                    entry
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| format!("embedded:{}", dll_path.display()))
                ));
                let result = match entry.as_deref() {
                    Some(entry) => {
                        plugin_web::PluginWebView::open(&plugin_web::ParentHwnd(parent_hwnd), entry)
                    }
                    None => plugin_web::PluginWebView::open_embedded(
                        &plugin_web::ParentHwnd(parent_hwnd),
                        &dll_path,
                    ),
                };
                let _ = this.update(cx, |this, cx| {
                    if this.plugin_web_instance != instance {
                        return;
                    }
                    match result {
                        Ok(web) => {
                            crate::backend::applog::trace("插件 WebView 创建成功");
                            this.plugin_webview = Some(web);
                            this.spawn_plugin_web_poll(instance, cx);
                        }
                        Err(e) => {
                            crate::backend::applog::info(format!("插件 WebView 创建失败：{e}"));
                            this.state.active_plugin = None;
                            this.state.plugin_view = None;
                            this.state.show_error("加载插件界面失败", e);
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        self.plugin_page_scroll = gpui::ScrollHandle::default();
        self.plugin_page_scroll_bounds = gpui::ScrollHandle::default();
        if let Ok(mut drag) = self.plugin_page_scrollbar_drag.lock() {
            *drag = None;
        }
        match plugins::view(&plugin, &ctx) {
            Ok(view) => {
                self.state.plugin_view = Some(view);
                self.state.active_plugin = Some(plugin);
                self.state.page = crate::state::Page::Plugins;
            }
            Err(e) => self.state.show_error("加载插件界面失败", e),
        }
        cx.notify();
    }

    /// 关闭插件页面，回到插件中心卡片页。
    pub fn close_plugin(&mut self, cx: &mut Context<Self>) {
        if let Some(active) = self.state.active_plugin.as_ref() {
            crate::backend::applog::trace(format!("关闭插件：id={}", active.info.id));
        }
        self.state.active_plugin = None;
        self.state.plugin_view = None;
        self.plugin_inline_edit = None;
        self.plugin_webview = None;
        self.plugin_web_instance = self.plugin_web_instance.wrapping_add(1);
        if let Ok(mut drag) = self.plugin_page_scrollbar_drag.lock() {
            *drag = None;
        }
        cx.notify();
    }

    /// 同步 WebView 子窗口的位置与可见性：内容区返回栏下方、侧栏右侧、日志坞上方。
    pub(crate) fn sync_plugin_webview(&mut self, window: &Window) {
        let Some(web) = self.plugin_webview.as_mut() else {
            return;
        };
        let is_web = self
            .state
            .active_plugin
            .as_ref()
            .map(|p| p.is_web())
            .unwrap_or(false);
        let overlay_open = self.state.dialog.is_some()
            || self.state.doc.is_some()
            || self.state.notice_open
            || self.state.profile_modal_open
            || self.state.note_editor.is_some()
            || self.state.ai_drawer_open
            || self.state.video_submit_open
            || (crate::app::QUARK_LOGIN_UI_ENABLED && self.state.login_open);
        if !is_web || self.state.plugin_view.is_none() || overlay_open {
            web.hide();
            return;
        }
        let scale = window.scale_factor();
        let viewport = window.viewport_size();
        let drawer_w = if self.state.detail_target.is_some() {
            DETAIL_DRAWER_W
        } else {
            0.0
        };
        let x = SIDEBAR_W;
        let y = HEADER_H + PLUGIN_WEB_BACK_H;
        let width = (f32::from(viewport.width) - SIDEBAR_W - drawer_w).max(120.0);
        let log_h = if self.state.log_open { 152.0 } else { 32.0 };
        let height = (f32::from(viewport.height) - y - log_h).max(120.0);
        let _ = web.set_logical_bounds(x, y, width, height, scale);
    }

    fn spawn_plugin_web_poll(&mut self, instance: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(25)).await;
            let alive = this
                .update(cx, |this, cx| {
                    if this.plugin_web_instance != instance || this.plugin_webview.is_none() {
                        return false;
                    }
                    let messages = this
                        .plugin_webview
                        .as_ref()
                        .map(|web| web.drain_messages())
                        .unwrap_or_default();
                    for message in messages {
                        this.handle_plugin_web_message(message, cx);
                    }
                    true
                })
                .unwrap_or(false);
            if !alive {
                break;
            }
        })
        .detach();
    }

    fn resolve_web_message(&self, id: u64, data: Value) {
        if let Some(web) = self.plugin_webview.as_ref() {
            if let Ok(json) = serde_json::to_string(&data) {
                let _ = web.evaluate_script(&format!(
                    "window.__kmResolve && window.__kmResolve({id}, {json});"
                ));
            }
        }
    }

    pub(crate) fn emit_plugin_web_event(&self, event: Value) {
        if let Some(web) = self.plugin_webview.as_ref() {
            if let Ok(json) = serde_json::to_string(&event) {
                let _ = web.evaluate_script(&format!(
                    "window.__kmEmit && window.__kmEmit({json});"
                ));
            }
        }
    }

    fn handle_plugin_web_message(&mut self, message: plugin_web::WebMessage, cx: &mut Context<Self>) {
        match message {
            plugin_web::WebMessage::Invoke {
                id,
                action,
                payload,
            } => {
                let response = self.invoke_web_plugin_action(&action, &payload, cx);
                self.resolve_web_message(id, response);
            }
            plugin_web::WebMessage::PickFile {
                id,
                prompt,
                multiple,
                directories,
            } => {
                let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
                    files: !directories,
                    directories,
                    multiple,
                    prompt: if prompt.trim().is_empty() {
                        None
                    } else {
                        Some(prompt.into())
                    },
                });
                let instance = self.plugin_web_instance;
                cx.spawn(async move |this, cx| {
                    let value: Value = match receiver.await {
                        Ok(Ok(Some(paths))) => {
                            let list: Vec<String> = paths
                                .into_iter()
                                .map(|p| p.to_string_lossy().into_owned())
                                .collect();
                            if multiple {
                                json!(list)
                            } else {
                                json!(list.into_iter().next())
                            }
                        }
                        _ => Value::Null,
                    };
                    let _ = this.update(cx, |this, _cx| {
                        if this.plugin_web_instance == instance {
                            this.resolve_web_message(id, value);
                        }
                    });
                })
                .detach();
            }
            plugin_web::WebMessage::GetOp { id, op_id } => {
                let state = self.plugin_op_state(&op_id);
                self.resolve_web_message(id, state);
            }
        }
    }

    fn plugin_op_state(&self, op_id: &str) -> Value {
        let plugin_id = self
            .state
            .active_plugin
            .as_ref()
            .map(|p| p.info.id.clone())
            .unwrap_or_default();
        let key = format!("{plugin_id}::{op_id}");
        match self.state.plugin_ops.get(&key) {
            Some(op) => {
                let pct = if op.total > 0 {
                    ((op.done as f64 / op.total as f64) * 100.0).round() as u32
                } else {
                    0
                }
                .min(100);
                json!({
                    "active": op.is_active(),
                    "stage": if op.stage.is_empty() { "安装中…" } else { op.stage.as_str() },
                    "done": op.done,
                    "total": op.total,
                    "pct": pct,
                })
            }
            None => json!({
                "active": false,
                "stage": "",
                "done": 0,
                "total": 0,
                "pct": 0,
            }),
        }
    }

    fn invoke_web_plugin_action(
        &mut self,
        action: &str,
        payload: &Value,
        cx: &mut Context<Self>,
    ) -> Value {
        let Some(plugin) = self.state.active_plugin.clone() else {
            return json!({ "error": "插件未打开" });
        };
        let ctx = self.plugin_context();
        let request = json!({
            "action": action,
            "payload": payload,
            "arg": payload.get("arg").and_then(Value::as_str).unwrap_or(""),
            "value": payload.get("value").and_then(Value::as_str).unwrap_or(""),
            "path": payload.get("path").and_then(Value::as_str).unwrap_or(""),
            "game_path": ctx.game_path,
            "silksong_path": ctx.silksong_path,
            "app_dir": ctx.app_dir,
            "plugin_dir": ctx.plugin_dir,
        })
        .to_string();
        match plugins::action(&plugin, &request) {
            Ok(result) => {
                let mut response = json!({
                    "message": result.message,
                    "refresh": result.refresh,
                    "error": result.error,
                    "open_url": result.open_url,
                    "install_mods": result.install_mods,
                    "op_id": result.op_id,
                    "data": result.data,
                });
                if !result.open_url.trim().is_empty() {
                    self.open_external(result.open_url.clone(), cx);
                }
                if result.error.is_empty() {
                    let mut task_keys = Vec::new();
                    for name in result.install_mods.clone() {
                        if self.install_online_named(&name, cx) {
                            task_keys.push(name);
                        } else {
                            response["error"] = json!(format!(
                                "在线目录里没有「{name}」，请刷新在线模组列表后重试。"
                            ));
                        }
                    }
                    if !task_keys.is_empty() {
                        let op_id = if result.op_id.trim().is_empty() {
                            "install_mods".to_string()
                        } else {
                            result.op_id.clone()
                        };
                        let op_key = format!("{}::{}", plugin.info.id, op_id);
                        self.state.plugin_ops.insert(
                            op_key,
                            crate::state::PluginOp {
                                plugin_id: plugin.info.id.clone(),
                                op_id: op_id.clone(),
                                task_keys,
                                done: 0,
                                total: 0,
                                stage: "准备中…".to_string(),
                            },
                        );
                        response["op_id"] = json!(op_id);
                    }
                    if result.refresh {
                        self.emit_plugin_web_event(json!({ "type": "refresh" }));
                    }
                }
                response
            }
            Err(e) => {
                self.state.log_error(format!("插件操作失败：{e}"));
                json!({ "error": e })
            }
        }
    }

    /// 组装传给 DLL 的上下文（游戏路径取当前页对应的游戏）。
    fn plugin_context(&self) -> plugins::PluginContext {
        let mut ctx = plugins::PluginContext::default();
        ctx.app_dir = plugins::plugins_root()
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        ctx.plugin_dir = plugins::plugins_root().to_string_lossy().into_owned();
        if self.state.is_silksong() {
            ctx.silksong_path = self.state.silksong_game_path.clone();
        } else {
            ctx.game_path = self.state.game_path.clone();
        }
        ctx
    }

    /// 当前弹窗插件是否有通用批量安装操作正在进行。
    fn active_plugin_op(&self) -> Option<&crate::state::PluginOp> {
        let plugin_id = self.state.active_plugin.as_ref()?.info.id.as_str();
        self.state
            .plugin_ops
            .values()
            .find(|op| op.plugin_id == plugin_id && op.is_active())
    }

    /// 批量安装结束后重新取一次插件视图，让插件自己刷新状态文案。
    pub fn refresh_active_plugin_view(&mut self, cx: &mut Context<Self>) {
        self.plugin_inline_edit = None;
        let Some(plugin) = self.state.active_plugin.clone() else {
            return;
        };
        if plugin.is_web() {
            self.emit_plugin_web_event(json!({ "type": "refresh" }));
            cx.notify();
            return;
        }
        let ctx = self.plugin_context();
        match plugins::view(&plugin, &ctx) {
            Ok(view) => {
                self.state.plugin_view = Some(view);
                cx.notify();
            }
            Err(e) => self.state.show_error("刷新插件界面失败", e),
        }
    }

    /// HERO 状态位：未安装时是可点击按钮，安装中按钮内部用填充色显示进度。
    fn plugin_status_button(
        &self,
        spec: &plugins::PluginButton,
        section_index: usize,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let action = spec.action.clone();
        let arg = spec.arg.clone();
        let picker = spec.file_picker;
        let prompt = spec.prompt.clone();
        if let Some(op) = self.active_plugin_op() {
            let (done, total) = (op.done, op.total);
            let pct = if total > 0 {
                ((done as f64 / total as f64) * 100.0).round() as u32
            } else {
                0
            }
            .min(100);
            let ratio = (pct.max(3) as f32) / 100.0;
            let stage = if op.stage.is_empty() {
                "安装中…".to_string()
            } else {
                op.stage.clone()
            };
            return div()
                .relative()
                .h(px(32.))
                .min_w(px(150.))
                .flex_shrink_0()
                .rounded(px(R_MD))
                .bg(rgb(INSTALL_BG))
                .border_1()
                .border_color(rgb(INSTALL_BG))
                .overflow_hidden()
                .child(
                    div()
                        .absolute()
                        .inset(px(0.))
                        .rounded_l(px(R_MD))
                        .when(pct >= 100, |d| d.rounded_r(px(R_MD)))
                        .w(gpui::relative(ratio))
                        .bg(linear_gradient(
                            90.,
                            linear_color_stop(rgb(ACCENT_DEEP), 0.),
                            linear_color_stop(rgb(VIOLET), 1.),
                        ))
                        .opacity(0.55),
                )
                .child(
                    row()
                        .absolute()
                        .inset(px(0.))
                        .px(px(14.))
                        .justify_center()
                        .child(
                            div()
                                .text_size(px(FS_BASE))
                                .text_color(rgb(0xFFFFFF))
                                .child(format!("{stage} {pct}%")),
                        ),
                )
                .into_any_element();
        }
        // 通用安装按钮样式，文案由插件提供。
        btn(spec.label.clone(), Btn::Install)
            .h(px(32.))
            .px(px(14.))
            .flex_shrink_0()
            .id(("plugin-status-action", section_index))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.trigger_plugin_action(action.clone(), arg.clone(), picker, prompt.clone(), cx);
            }))
            .into_any_element()
    }

    /// 内容区内的独立插件页面：可滚动 body + 返回插件中心，由 DLL 描述决定内容。
    /// shell() 在 active_plugin / plugin_view 同时存在时用它替代普通页面。
    pub(crate) fn plugin_page_view(&mut self, page_width: f32, cx: &mut Context<Self>) -> Div {
        let is_web = self
            .state
            .active_plugin
            .as_ref()
            .map(|p| p.is_web())
            .unwrap_or(false);
        let description_text = self
            .state
            .active_plugin
            .as_ref()
            .map(|p| p.info.description.trim().to_string())
            .unwrap_or_default();
        if is_web {
            // 插件内容由 WebView2 子窗口覆盖在下方区域；宿主顶部保留返回栏和插件简介。
            return div()
                .relative()
                .size_full()
                .min_w(px(0.))
                .min_h(px(0.))
                .flex()
                .flex_col()
                .bg(rgb(BG))
                .child(
                    col()
                        .w_full()
                        .h(px(PLUGIN_WEB_BACK_H))
                        .flex_shrink_0()
                        .gap(px(8.))
                        .px(px(18.))
                        .pt(px(14.))
                        .child(
                            row()
                                .w_full()
                                .flex_shrink_0()
                                .child(
                                    btn_icon("返回插件中心", "arrow-left", Btn::Subtle)
                                        .id("plugin-page-back")
                                        .on_click(cx.listener(|this, _, _, cx| this.close_plugin(cx))),
                                ),
                        )
                        .when(!description_text.is_empty(), |d| {
                            d.child(
                                div()
                                    .w_full()
                                    .h(px(40.))
                                    .line_height(px(20.))
                                    .text_size(px(FS_SM))
                                    .text_color(rgb(TEXT_MUTED))
                                    .overflow_hidden()
                                    .line_clamp(2)
                                    .text_ellipsis()
                                    .child(description_text),
                            )
                        }),
                )
                .child(div().flex_1().min_h(px(0.)));
        }
        let view = self.state.plugin_view.clone().unwrap_or_default();
        let plugin_scroll = self.plugin_page_scroll.clone();
        let plugin_scroll_bounds = self.plugin_page_scroll_bounds.clone();
        let plugin_scrollbar_drag = self.plugin_page_scrollbar_drag.clone();

        let mut body = col().w_full().gap(px(14.));
        for (section_index, section) in view.sections.iter().enumerate() {
            body = body.child(self.render_plugin_section(section, section_index, page_width, cx));
        }

        div()
            .relative()
            .size_full()
            .min_w(px(0.))
            .min_h(px(0.))
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .child(
                col()
                    .w_full()
                    .flex_shrink_0()
                    .gap(px(8.))
                    .px(px(18.))
                    .pt(px(14.))
                    .child(
                        row()
                            .w_full()
                            .flex_shrink_0()
                            .child(
                                btn_icon("返回插件中心", "arrow-left", Btn::Subtle)
                                    .id("plugin-page-back")
                                    .on_click(cx.listener(|this, _, _, cx| this.close_plugin(cx))),
                            ),
                    )
                    .when(!description_text.is_empty(), |d| {
                        d.child(
                            div()
                                .w_full()
                                .h(px(40.))
                                .line_height(px(20.))
                                .text_size(px(FS_SM))
                                .text_color(rgb(TEXT_MUTED))
                                .overflow_hidden()
                                .line_clamp(2)
                                .text_ellipsis()
                                .child(description_text),
                        )
                    }),
            )
            .child(
                div()
                    .id("plugin-page-scroll-pane")
                    .track_scroll(&plugin_scroll_bounds)
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_w(px(0.))
                    .min_h(px(0.))
                    .pr(px(SCROLL_GUTTER))
                    .child(
                        div()
                            .id("plugin-page-body")
                            .track_scroll(&plugin_scroll)
                            .w_full()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.))
                            .min_h(px(0.))
                            .gap(px(12.))
                            .overflow_y_scroll()
                            .p(px(18.))
                            .child(body),
                    )
                    .child(Scrollbar::new_with_bounds(
                        plugin_scroll,
                        plugin_scroll_bounds,
                        plugin_scrollbar_drag,
                    )),
            )
            .when_some(self.state.toast.clone(), |d, toast| {
                d.child(
                    div()
                        .absolute()
                        .bottom(px(24.))
                        .left(px(0.))
                        .right(px(0.))
                        .flex()
                        .justify_center()
                        .child(toast_pill(toast)),
                )
            })
    }

    /// 渲染 DLL 返回的单个 section：横幅 / 操作条 / 旧版通用组件 / 卡片列表。
    fn render_plugin_section(
        &mut self,
        section: &plugins::Section,
        section_index: usize,
        page_width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        match section {
            plugins::Section::Hero {
                title,
                subtitle,
                status,
                tone,
                status_action,
            } => {
                let (fg, bg) = tone_colors(tone);
                let trailing = if let Some(spec) = status_action {
                    self.plugin_status_button(spec, section_index, cx)
                } else {
                    badge(status.clone(), fg, bg).into_any_element()
                };
                div()
                    .relative()
                    .w_full()
                    .p(px(16.))
                    .gap(px(6.))
                    .overflow_hidden()
                    .rounded(px(R_LG))
                    .bg(linear_gradient(
                        120.,
                        linear_color_stop(rgb(ACCENT_SOFT), 0.),
                        linear_color_stop(rgb(VIOLET_SOFT), 1.),
                    ))
                    .border_1()
                    .border_color(rgb(ACCENT))
                    .child(
                        div()
                            .absolute()
                            .top(px(-40.))
                            .right(px(-30.))
                            .size(px(140.))
                            .rounded_full()
                            .bg(rgba(0xFFFFFF12)),
                    )
                    .child(
                        row()
                            .w_full()
                            .gap(px(11.))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .child(icon("grid", 22., ACCENT_HOVER)),
                            )
                            .child(
                                col().flex_1().min_w(px(0.)).gap(px(2.)).child(
                                    div()
                                        .text_size(px(15.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(TEXT))
                                        .child(title.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(rgb(TEXT_MUTED))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .child(subtitle.clone()),
                                ),
                            )
                            .child(trailing),
                    )
            }
            plugins::Section::ActionRow {
                title,
                subtitle,
                action,
                label,
                file_picker,
                arg,
                icon: icon_name,
                prompt,
                extra_button,
            } => {
                let action = action.clone();
                let arg = arg.clone();
                let picker = *file_picker;
                let prompt = prompt.clone();
                let row_icon = if icon_name.is_empty() {
                    "grid"
                } else {
                    icon_name.as_str()
                };
                let section_key = section_index as u64;
                let mut buttons = row().gap(px(8.));
                if let Some(spec) = extra_button {
                    let extra_action = spec.action.clone();
                    let extra_arg = spec.arg.clone();
                    let extra_picker = spec.file_picker;
                    let extra_prompt = spec.prompt.clone();
                    let extra = if spec.icon.is_empty() {
                        btn(spec.label.clone(), Btn::Subtle)
                    } else {
                        btn_icon(spec.label.clone(), spec.icon.as_str(), Btn::Subtle)
                    }
                    .h(px(32.))
                    .px(px(12.))
                    .flex_shrink_0()
                    .id(("plugin-action-extra", (section_key << 16) | 1))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.trigger_plugin_action(
                            extra_action.clone(),
                            extra_arg.clone(),
                            extra_picker,
                            extra_prompt.clone(),
                            cx,
                        );
                    }));
                    buttons = buttons.child(extra);
                }
                let primary = btn(label.clone(), Btn::Install)
                .w(px(140.))
                .flex_shrink_0()
                .id(("plugin-action-row", (section_key << 16) | 2))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.trigger_plugin_action(action.clone(), arg.clone(), picker, prompt.clone(), cx);
                }));
                buttons = buttons.child(primary);
                div()
                    .w_full()
                    .p(px(14.))
                    .rounded(px(R_LG))
                    .bg(rgb(BG))
                    .border_1()
                    .border_color(rgb(BORDER_STRONG))
                    .child(
                        row()
                            .w_full()
                            .gap(px(12.))
                            .child(
                                div()
                                    .size(px(40.))
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(10.))
                                    .bg(rgb(ACCENT_SOFT))
                                    .child(icon(row_icon, 22., ACCENT_HOVER)),
                            )
                            .child(
                                col().flex_1().min_w(px(0.)).gap(px(2.)).child(
                                    div()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(TEXT))
                                        .child(title.clone()),
                                )
                                .child(muted(subtitle.clone())),
                            )
                            .child(buttons),
                    )
            }
            plugins::Section::Badge { text, tone } => {
                let (fg, bg) = tone_colors(tone);
                div().child(badge(text.clone(), fg, bg))
            }
            plugins::Section::Text { text, tone } => {
                let (fg, _) = tone_colors(tone);
                div()
                    .text_size(px(12.))
                    .text_color(rgb(fg))
                    .child(text.clone())
            }
            plugins::Section::Button {
                label,
                action,
                file_picker,
                arg,
                icon,
                prompt,
            } => {
                let action = action.clone();
                let arg = arg.clone();
                let picker = *file_picker;
                let prompt = prompt.clone();
                let button = if icon.is_empty() {
                    btn(label.clone(), Btn::Primary)
                } else {
                    btn_icon(label.clone(), icon.as_str(), Btn::Primary)
                };
                div().child(
                    button
                        .h(px(32.))
                        .px(px(16.))
                        .id(("plugin-action", section_index))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.trigger_plugin_action(
                                action.clone(),
                                arg.clone(),
                                picker,
                                prompt.clone(),
                                cx,
                            );
                        })),
                )
            }
            plugins::Section::ButtonRow { buttons } => {
                let mut row_el = row().w_full().gap(px(10.));
                for (idx, spec) in buttons.iter().enumerate() {
                    let action = spec.action.clone();
                    let arg = spec.arg.clone();
                    let picker = spec.file_picker;
                    let prompt = spec.prompt.clone();
                    let kind = if idx == 0 { Btn::Install } else { Btn::Subtle };
                    let button = if spec.icon.is_empty() {
                        btn(spec.label.clone(), kind)
                    } else {
                        btn_icon(spec.label.clone(), spec.icon.as_str(), kind)
                    }
                    .flex_1()
                    .h(px(40.))
                    .id(("plugin-button-row", ((section_index as u64) << 16) | idx as u64))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.trigger_plugin_action(action.clone(), arg.clone(), picker, prompt.clone(), cx);
                    }));
                    row_el = row_el.child(button);
                }
                div().child(row_el)
            }
            plugins::Section::List {
                title,
                subtitle,
                items,
            } => {
                let mut list = col().w_full().gap(px(10.));
                if !title.is_empty() || !subtitle.is_empty() {
                    let mut head = row().w_full().gap(px(10.));
                    if !title.is_empty() {
                        head = head.child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(TEXT))
                                .child(title.clone()),
                        );
                    }
                    if !subtitle.is_empty() {
                        head = head.child(muted(subtitle.clone()));
                    }
                    list = list.child(head);
                }
                if items.is_empty() {
                    list = list.child(muted("暂无内容"));
                } else {
                    // 卡片固定 280px：够一行时才整行居中，让剩余空白左右均分；
                    // 皮肤数量不足一行时保持左对齐，不居中。
                    let card_width = 280.0_f32;
                    let gap = 12.0_f32;
                    let available = (page_width - SCROLL_GUTTER - 36.0 - 14.0).max(card_width);
                    let columns = (((available + gap) / (card_width + gap)).floor() as usize).max(1);
                    let mut grid = div().w_full().flex().flex_wrap().gap(px(gap));
                    if items.len() >= columns {
                        grid = grid.justify_center();
                    }
                    let inline_editing = self.plugin_inline_edit.as_ref().map(|e| {
                        (e.section_index, e.item_index, e.field.clone())
                    });
                    for (item_index, item) in items.iter().enumerate() {
                        let mut cover = div()
                            .relative()
                            .w_full()
                            .h(px(96.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .overflow_hidden()
                            .rounded(px(R_MD))
                            .bg(linear_gradient(
                                120.,
                                linear_color_stop(rgb(ACCENT_SOFT), 0.),
                                linear_color_stop(rgb(VIOLET_SOFT), 1.),
                            ));
                        if let Some(image) = self.plugin_cover_asset(&item.cover) {
                            cover = cover.child(
                                img(image)
                                    .w(px(72.))
                                    .h(px(72.))
                                    .object_fit(ObjectFit::Contain),
                            );
                        } else {
                            cover = cover.child(icon("grid", 30., ACCENT_HOVER));
                        }
                        if !item.meta.is_empty() {
                            cover = cover.child(
                                div()
                                    .absolute()
                                    .bottom(px(7.))
                                    .right(px(8.))
                                    .px(px(6.))
                                    .py(px(2.))
                                    .rounded(px(R_SM))
                                    .bg(rgba(0x000000B3))
                                    .text_size(px(10.))
                                    .text_color(rgb(0xFFFFFF))
                                    .child(item.meta.clone()),
                            );
                        }

                        let mut actions = row().w_full().gap(px(6.));
                        for (act_index, act) in item.actions.iter().enumerate() {
                            let action = act.action.clone();
                            let arg = act.arg.clone();
                            let action_key = ((section_index as u64) << 32)
                                | ((item_index as u64) << 16)
                                | (act_index as u64);
                            let kind = if act_index == 0 {
                                Btn::Subtle
                            } else {
                                Btn::Ghost
                            };
                            actions = actions.child(
                                btn(act.label.clone(), kind)
                                    .flex_1()
                                    .id(("plugin-item-action", action_key))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.trigger_plugin_action(
                                            action.clone(),
                                            arg.clone(),
                                            false,
                                            String::new(),
                                            cx,
                                        );
                                    })),
                            );
                        }

                        let editing_this = inline_editing
                            .as_ref()
                            .map(|(sec, idx, _)| *sec == section_index && *idx == item_index)
                            .unwrap_or(false);
                        let mut name_row = row().w_full().gap(px(4.));
                        if editing_this {
                            let field = inline_editing.as_ref().unwrap().2.clone();
                            let row_key = ((section_index as u64) << 32) | (item_index as u64);
                            let confirm = div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .size(px(24.))
                                .rounded(px(R_SM))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(PANEL_HOVER)))
                                .id(("plugin-inline-edit-confirm", row_key))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.commit_plugin_inline_edit(cx);
                                }))
                                .child(icon("check", 13., ACCENT_HOVER));
                            let cancel = div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .size(px(24.))
                                .rounded(px(R_SM))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(PANEL_HOVER)))
                                .id(("plugin-inline-edit-cancel", row_key))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.cancel_plugin_inline_edit(cx);
                                }))
                                .child(icon("close", 13., TEXT_MUTED));
                            name_row = name_row
                                .child(div().flex_1().min_w(px(0.)).child(field))
                                .child(confirm)
                                .child(cancel);
                        } else {
                            name_row = name_row.child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(TEXT))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(item.name.clone()),
                            );
                        }
                        if !editing_this {
                            for (act_index, act) in item.inline_actions.iter().enumerate() {
                                let action = act.action.clone();
                                let arg = act.arg.clone();
                                let is_edit = act.edit;
                                let old_name = item.name.clone();
                                let action_key = ((section_index as u64) << 32)
                                    | ((item_index as u64) << 16)
                                    | (act_index as u64);
                                let mut inline = div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .flex_shrink_0()
                                    .h(px(22.))
                                    .min_w(px(22.))
                                    .rounded(px(R_SM))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(rgb(PANEL_HOVER)))
                                    .id(("plugin-item-inline-action", action_key))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if is_edit {
                                            this.begin_plugin_inline_edit(
                                                section_index,
                                                item_index,
                                                action.clone(),
                                                arg.clone(),
                                                old_name.clone(),
                                                window,
                                                cx,
                                            );
                                        } else {
                                            this.trigger_plugin_action(
                                                action.clone(),
                                                arg.clone(),
                                                false,
                                                String::new(),
                                                cx,
                                            );
                                        }
                                    }));
                                if act.icon.is_empty() {
                                    inline = inline
                                        .px(px(6.))
                                        .text_size(px(11.))
                                        .text_color(rgb(TEXT_MUTED))
                                        .child(act.label.clone());
                                } else {
                                    inline = inline.child(icon(act.icon.as_str(), 13., TEXT_MUTED));
                                }
                                name_row = name_row.child(inline);
                            }
                        }

                        let skin_card = card()
                            .w(px(280.))
                            .flex_shrink_0()
                            .overflow_hidden()
                            .child(cover)
                            .child(
                                col().w_full().p(px(10.)).gap(px(7.))
                                    .child(name_row)
                                    .child(actions),
                            );
                        grid = grid.child(skin_card);
                    }
                    list = list.child(grid);
                }
                list
            }
        }
    }

    /// 点击插件提供的行内编辑动作：在当前名称位置就地显示输入框并把焦点放进去。
    pub fn begin_plugin_inline_edit(
        &mut self,
        section_index: usize,
        item_index: usize,
        action: String,
        arg: String,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let field = cx.new(|cx| {
            TextField::new("输入新名称", cx).with_dense(px(24.), 12., px(6.), FontWeight::MEDIUM)
        });
        field.update(cx, |field, cx| field.set_content(name, cx));
        let handle = field.read(cx).focus_handle().clone();
        self.plugin_inline_edit = Some(PluginInlineEdit {
            section_index,
            item_index,
            action,
            arg,
            field,
        });
        window.focus(&handle);
        cx.notify();
    }

    pub(crate) fn cancel_plugin_inline_edit(&mut self, cx: &mut Context<Self>) {
        if self.plugin_inline_edit.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn commit_plugin_inline_edit(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = self.plugin_inline_edit.take() else {
            return;
        };
        let value = edit.field.read(cx).content().trim().to_string();
        cx.notify();
        if value.is_empty() {
            return;
        }
        self.run_plugin_action(
            edit.action,
            edit.arg,
            std::path::PathBuf::new(),
            value,
            cx,
        );
    }

    /// 触发 DLL 动作：需要文件时先弹系统文件框，把路径写进 req 再调用 DLL 的 km_plugin_action。
    pub fn trigger_plugin_action(
        &mut self,
        action: String,
        arg: String,
        file_picker: bool,
        prompt: String,
        cx: &mut Context<Self>,
    ) {
        if file_picker {
            let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
                files: true,
                // Windows 上 directories=true 会映射成 FOS_PICKFOLDERS，压缩包会被过滤掉。
                directories: false,
                multiple: false,
                prompt: if prompt.trim().is_empty() {
                    None
                } else {
                    Some(prompt.into())
                },
            });
            cx.spawn(async move |this, cx| {
                let Ok(Ok(Some(paths))) = receiver.await else {
                    return;
                };
                let Some(path) = paths.into_iter().next() else {
                    return;
                };
                this.update(cx, |this, cx| {
                    this.run_plugin_action(action.clone(), arg.clone(), path, String::new(), cx);
                })
                .ok();
            })
            .detach();
        } else {
            let path = std::path::PathBuf::new();
            self.run_plugin_action(action, arg, path, String::new(), cx);
        }
    }

    /// 调用 DLL 动作并按结果刷新界面描述。
    fn run_plugin_action(
        &mut self,
        action: String,
        arg: String,
        path: std::path::PathBuf,
        value: String,
        cx: &mut Context<Self>,
    ) {
        let Some(plugin) = self.state.active_plugin.clone() else {
            return;
        };
        let ctx = self.plugin_context();
        let req = serde_json::json!({
            "action": action,
            "arg": arg,
            "value": value,
            "path": path.to_string_lossy(),
            "game_path": ctx.game_path,
            "silksong_path": ctx.silksong_path,
            "app_dir": ctx.app_dir,
            "plugin_dir": ctx.plugin_dir,
        })
        .to_string();

        let result = plugins::action(&plugin, &req);
        self.apply_plugin_action_result(&plugin, &ctx, result, cx);
    }

    fn apply_plugin_action_result(
        &mut self,
        plugin: &plugins::PluginPackage,
        ctx: &plugins::PluginContext,
        result: Result<plugins::ActionResult, String>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(result) => {
                if !result.open_url.trim().is_empty() {
                    self.open_external(result.open_url.clone(), cx);
                }
                if !result.error.is_empty() {
                    self.state.show_error("插件操作失败", result.error);
                } else {
                    // 插件不自己下载 Mod：只提交通用安装请求，宿主按 op_id 跟踪进度。
                    let mut task_keys = Vec::new();
                    for name in result.install_mods.clone() {
                        if self.install_online_named(&name, cx) {
                            task_keys.push(name);
                        } else {
                            self.state.show_error(
                                "在线目录里没有这个 Mod",
                                format!("「{name}」不在当前在线目录中，请刷新在线模组列表后重试。"),
                            );
                        }
                    }
                    if !task_keys.is_empty() {
                        let op_id = if result.op_id.trim().is_empty() {
                            "install_mods".to_string()
                        } else {
                            result.op_id.clone()
                        };
                        let op_key = format!("{}::{}", plugin.info.id, op_id);
                        self.state.plugin_ops.insert(
                            op_key,
                            crate::state::PluginOp {
                                plugin_id: plugin.info.id.clone(),
                                op_id,
                                task_keys,
                                done: 0,
                                total: 0,
                                stage: "准备中…".to_string(),
                            },
                        );
                    }
                    if !result.message.is_empty() {
                        self.show_toast(result.message, cx);
                        self.state.log_success("插件操作完成");
                    }
                    if result.refresh {
                        match plugins::view(plugin, ctx) {
                            Ok(view) => self.state.plugin_view = Some(view),
                            Err(e) => self.state.show_error("刷新插件界面失败", e),
                        }
                    }
                }
            }
            Err(e) => self.state.show_error("插件操作失败", e),
        }
        cx.notify();
    }

    pub fn uninstall_plugin(&mut self, id: String, cx: &mut Context<Self>) {
        let name = self
            .state
            .active_plugin
            .as_ref()
            .filter(|p| p.info.id == id)
            .map(|p| p.info.name.clone())
            .unwrap_or_else(|| id.clone());
        // 若正在显示该插件，先关闭插件页面再删 DLL，避免句柄占用。
        if self
            .state
            .active_plugin
            .as_ref()
            .map(|p| p.info.id == id)
            .unwrap_or(false)
        {
            self.close_plugin(cx);
        }
        match plugins::uninstall(&id) {
            Ok(()) => {
                self.state.refresh_plugins();
                self.state.log_success("插件已卸载");
                self.state.show_info(
                    "插件已卸载",
                    format!("「{}」已从 Plugins 移除，卡片已变回可下载状态。", name),
                );
            }
            Err(e) => self.state.show_error("卸载插件失败", e),
        }
        cx.notify();
    }

    /// 统一安装入口：选 .dll / 含 .dll 的 .zip，装完卡片立即变成已安装态。
    pub fn pick_plugin_package(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            // gpui 在 Windows 上把 directories=true 映射成 FOS_PICKFOLDERS：
            // 一旦设了就只能选文件夹、zip/dll 会被全部过滤掉。这里要选 zip/dll 文件，必须为 false。
            directories: false,
            multiple: false,
            prompt: Some("选择插件包（.zip 插件包或 .dll）".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(source) = paths.into_iter().next() else {
                return;
            };
            this.update(cx, |this, cx| {
                match plugins::install_from_path(&source) {
                    Ok(plugin) => {
                        this.state.refresh_plugins();
                        this.state.log_success(format!(
                            "插件已安装：{} v{}",
                            plugin.info.name, plugin.info.version
                        ));
                        this.state.show_info("安装成功", "插件已安装。");
                    }
                    Err(e) => this.state.show_error("安装插件失败", e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 保留：外部链接用系统默认程序打开（不参与插件功能）。
    pub fn open_external(&mut self, url: String, cx: &mut Context<Self>) {
        if let Err(e) = launch::open_url_direct(&url) {
            self.state.show_error("打开链接失败", e);
        }
        cx.notify();
    }

    /// AI 找 Mod 右侧 360px 抽屉（占位）：标题栏齿轮打开 AI 设置占位，关闭按钮在最右。
    pub(crate) fn ai_drawer_overlay(&mut self, cx: &mut Context<Self>) -> Div {
        let backdrop = div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .bg(rgba(0x05070C80))
            .on_any_mouse_down(cx.listener(|this, _, _, cx| {
                this.state.ai_drawer_open = false;
                cx.stop_propagation();
                cx.notify();
            }));
        let drawer = col()
            .absolute()
            .top(px(0.))
            .right(px(0.))
            .h_full()
            .w(px(360.))
            .bg(rgb(BG))
            .border_l_1()
            .border_color(rgb(BORDER_STRONG))
            .shadow(vec![gpui::BoxShadow {
                color: gpui::rgba(0x00000066).into(),
                offset: gpui::point(px(-6.), px(0.)),
                blur_radius: px(24.),
                spread_radius: px(0.),
            }])
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .child(
                row()
                    .h(px(48.))
                    .flex_shrink_0()
                    .gap(px(8.))
                    .px(px(12.))
                    .bg(rgb(PANEL))
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(icon("sparkle", 16., ACCENT))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT))
                            .child("AI 找 Mod"),
                    )
                    .child(
                        icon_button("sliders", TEXT_MUTED)
                            .id("ai-settings")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.show_info("AI 设置", "AI 设置功能建设中，敬请期待。");
                                cx.notify();
                            })),
                    )
                    .child(
                        icon_button("close", TEXT_MUTED)
                            .id("ai-close")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.ai_drawer_open = false;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                col()
                    .flex_1()
                    .min_h(px(0.))
                    .items_center()
                    .justify_center()
                    .gap(px(10.))
                    .p(px(16.))
                    .child(icon("sparkle", 26., ACCENT_HOVER))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT))
                            .child("建设中"),
                    )
                    .child(muted("AI 找 Mod 功能正在建设中，敬请期待。")),
            );

        div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .child(backdrop)
            .child(drawer)
    }
}

/// 把 DLL 返回的 tone 映射到主题色。
fn tone_colors(tone: &str) -> (u32, u32) {
    match tone {
        "success" => (SUCCESS, SUCCESS_SOFT),
        "warning" => (WARNING, WARNING_SOFT),
        "accent" => (ACCENT, ACCENT_SOFT),
        "cyan" => (CYAN, CYAN_SOFT),
        _ => (TEXT_MUTED, RAISED),
    }
}
