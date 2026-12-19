//! 精彩视频页：云端视频卡片（无分页、无限滚动、搜索与分类筛选）以及投稿弹窗。
//!
//! 数据来自云端 `videos.json`（分类 + 视频列表 + 投稿入口），启动时由
//! `refresh_videos` 静默同步到本地缓存；缺少标题 / UP 主 / 时长 / 封面的条目
//! 由 `enrich_videos` 自动抓取补全后再生成视频卡片。

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use gpui::{
    div, img, linear_color_stop, linear_gradient, prelude::*, px, AnyElement, Context, Div,
    FontWeight, IntoElement, ObjectFit, ScrollWheelEvent,
};

use crate::app::{image_format_of, AppRoot};
use crate::backend::{launch, videos};
use crate::theme::*;
use crate::widgets::*;

/// 每次滚动加载追加的卡片数量（自适应列数 × 4 行左右）。
const VIDEO_PAGE_SIZE: usize = 16;
/// 卡片目标最小宽度：可用宽度越大列数越多，卡片保持舒适大小。
const VIDEO_CARD_TARGET_WIDTH: f32 = 230.;
const VIDEO_GRID_GAP: f32 = 10.;
/// 视频封面固定 16:9（宽 ÷ 高），高度按实际卡片宽度计算。
const VIDEO_COVER_ASPECT: f32 = 16.0 / 9.0;

impl AppRoot {
    /// 后台静默拉取云端视频列表；失败保留本地缓存，不打扰用户。
    pub(crate) fn refresh_videos(&mut self, cx: &mut Context<Self>) {
        self.state.video_loading = true;
        if let Ok(mut failed) = self.video_covers_failed.lock() {
            failed.clear();
        }
        let task = cx
            .background_executor()
            .spawn(async move { videos::fetch_and_cache() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.state.video_loading = false;
                match result {
                    Ok(board) => {
                        this.state.videos = board.videos;
                        this.state.video_categories = board.categories;
                        this.state.video_submit_url = board.submit_url;
                        this.state.video_issue_endpoint = board.issue_endpoint;
                        if !this.state.video_category.is_empty()
                            && !this.state.video_categories.contains(&this.state.video_category)
                        {
                            this.state.video_category.clear();
                        }
                        this.enrich_videos(cx);
                    }
                    Err(e) => this
                        .state
                        .log_warning(format!("精彩视频同步失败，使用本地缓存：{e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 补全视频条目缺失的元数据：先用本地元数据缓存，再联网抓取没有缓存的链接。
    pub(crate) fn enrich_videos(&mut self, cx: &mut Context<Self>) {
        let cache = videos::load_meta_cache();
        let mut changed = false;
        for video in &mut self.state.videos {
            if let Some(meta) = cache.get(&video.url) {
                let before = video.clone();
                video.apply_meta(meta);
                if *video != before {
                    changed = true;
                }
            }
        }
        let mut seen = HashSet::new();
        let missing: Vec<String> = self
            .state
            .videos
            .iter()
            .filter(|video| video.needs_meta() && !cache.contains_key(&video.url) && seen.insert(video.url.clone()))
            .map(|video| video.url.clone())
            .collect();
        if missing.is_empty() {
            if changed {
                cx.notify();
            }
            return;
        }
        let task = cx.background_executor().spawn(async move {
            let mut fetched = Vec::new();
            for url in missing {
                if let Ok(meta) = videos::fetch_meta(&url) {
                    fetched.push((url, meta));
                }
            }
            fetched
        });
        cx.spawn(async move |this, cx| {
            let fetched = task.await;
            if fetched.is_empty() {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                let mut cache = videos::load_meta_cache();
                for (url, meta) in &fetched {
                    cache.insert(url.clone(), meta.clone());
                }
                videos::save_meta_cache(&cache);
                let mut changed = false;
                for video in &mut this.state.videos {
                    if let Some((_, meta)) = fetched.iter().find(|(url, _)| url == &video.url) {
                        let before = video.clone();
                        video.apply_meta(meta);
                        if *video != before {
                            changed = true;
                        }
                    }
                }
                if changed {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 按需下载并解码视频封面；下载失败的地址记住后不再重复尝试。
    fn load_video_covers(&mut self, mut urls: Vec<String>, cx: &mut Context<Self>) {
        urls.retain(|url| !url.trim().is_empty());
        {
            let cache = self.video_covers.lock().unwrap_or_else(|e| e.into_inner());
            let failed = self.video_covers_failed.lock().unwrap_or_else(|e| e.into_inner());
            let mut inflight = self
                .video_covers_inflight
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            urls.retain(|url| {
                !cache.contains_key(url) && !failed.contains(url) && inflight.insert(url.clone())
            });
        }
        if urls.is_empty() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        for url in urls {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let result = videos::fetch_cover_bytes(&url).ok().and_then(|bytes| {
                    image_format_of(&bytes)
                        .map(|format| Arc::new(gpui::Image::from_bytes(format, bytes)))
                });
                let _ = tx.send((url, result));
            });
        }
        drop(tx);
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
                        this.video_covers_inflight
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .remove(&url);
                        match image {
                            Some(image) => {
                                this.video_covers
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .insert(url, image);
                                changed = true;
                            }
                            None => {
                                this.video_covers_failed
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .insert(url);
                            }
                        }
                    }
                    if changed {
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    /// 精彩视频页：标题行 + 搜索/游戏/分类筛选 + 自适应列数视频卡片网格。
    pub(crate) fn videos_view(&mut self, page_width: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let filtered: Vec<videos::Video> = self
            .state
            .filtered_videos()
            .into_iter()
            .cloned()
            .collect();
        let total = filtered.len();
        let limit = self.state.video_limit.max(VIDEO_PAGE_SIZE);
        let visible: Vec<videos::Video> = filtered.iter().take(limit).cloned().collect();
        let has_more = total > visible.len();
        let all_count = self.state.videos.len();
        let categories = self.state.video_categories.clone();
        let active_category = self.state.video_category.clone();
        let loading = self.state.video_loading;

        // 可用宽度 = 页面宽度 - 页面左右内边距(18×2) - 卡片内边距(10×2) - 卡片边框(2)。
        let content_width = (page_width - 18.0 * 2.0 - 10.0 * 2.0 - 2.0).max(0.0);
        let columns = if content_width > 0.0 {
            (((content_width + VIDEO_GRID_GAP) / (VIDEO_CARD_TARGET_WIDTH + VIDEO_GRID_GAP))
                .floor()
                .max(1.0)) as usize
        } else {
            2
        };
        let card_width = if content_width > 0.0 {
            (content_width - VIDEO_GRID_GAP * (columns as f32 - 1.0)) / columns as f32
        } else {
            260.0
        };
        let cover_height = ((card_width - 2.0).max(0.0) / VIDEO_COVER_ASPECT).max(0.0);

        let cover_urls: Vec<String> = visible
            .iter()
            .filter(|video| !video.cover.trim().is_empty())
            .map(|video| videos::normalize_cover_url(&video.cover))
            .collect();
        self.load_video_covers(cover_urls, cx);

        let status = if loading {
            "同步中…".to_string()
        } else if total > 0 {
            format!("共 {total} 个视频")
        } else {
            "云端分类".to_string()
        };

        let search = self.search_field_with_clear(
            self.video_search.clone(),
            "video-search-clear",
            cx,
        );

        let mut chip_row = row()
            .flex_1()
            .min_w(px(0.))
            .gap(px(6.))
            .flex_wrap()
            .items_center();
        chip_row = chip_row.child(
            chip("全部", active_category.is_empty())
                .id("video-cat-all")
                .on_click(cx.listener(|this, _, _, cx| {
                    if !this.state.video_category.is_empty() {
                        this.state.video_category.clear();
                        this.state.video_limit = VIDEO_PAGE_SIZE;
                        cx.notify();
                    }
                })),
        );
        for (index, category) in categories.into_iter().enumerate() {
            let active = active_category == category;
            let next = category.clone();
            chip_row = chip_row.child(
                chip(category, active)
                    .id(("video-cat", index))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.state.video_category != next {
                            this.state.video_category = next.clone();
                            this.state.video_limit = VIDEO_PAGE_SIZE;
                            cx.notify();
                        }
                    })),
            );
        }

        let mut grid = col().gap(px(10.)).w_full();
        for (row_index, group) in visible.chunks(columns).enumerate() {
            let mut line = row().gap(px(VIDEO_GRID_GAP)).w_full().items_start();
            for (offset, video) in group.iter().enumerate() {
                let card_index = row_index * columns + offset;
                line = line.child(self.video_card(video, card_index, cover_height, cx));
            }
            for _ in group.len()..columns {
                line = line.child(div().flex_1().min_w(px(0.)));
            }
            grid = grid.child(line);
        }
        if has_more {
            grid = grid.child(
                row()
                    .w_full()
                    .justify_center()
                    .py(px(8.))
                    .child(faint("继续向下滚动，自动加载更多…")),
            );
        }

        let body: AnyElement = if visible.is_empty() {
            let (tile_icon, heading, hint) = if all_count == 0 && loading {
                (
                    "refresh",
                    "正在同步云端视频…",
                    "首次同步需要联网获取视频列表与分类。",
                )
            } else if all_count == 0 {
                (
                    "play",
                    "还没有精彩视频",
                    "点击右上角「投稿」分享你的精彩操作、Mod 教程或速通视频。",
                )
            } else {
                (
                    "play",
                    "没有找到匹配的视频",
                    "换个关键词、其他分类，或切换到对应游戏的管理器试试。",
                )
            };
            col()
                .w_full()
                .h(px(360.))
                .items_center()
                .justify_center()
                .gap(px(10.))
                .child(
                    div()
                        .size(px(52.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(10.))
                        .bg(rgb(ACCENT_SOFT))
                        .border_1()
                        .border_color(rgb(BORDER_STRONG))
                        .child(icon(tile_icon, 24., ACCENT_HOVER)),
                )
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT))
                        .child(heading),
                )
                .child(muted(hint))
                .into_any_element()
        } else {
            grid.into_any_element()
        };

        let scroll_area = div()
            .id("video-scroll")
            .w_full()
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .track_scroll(&self.videos_scroll)
            .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, _, cx| {
                let delta = event.delta.pixel_delta(px(20.));
                // 只在向下滚动时触发；判断当前距底部不足 200px 就追加一批。
                if delta.y >= px(0.) {
                    return;
                }
                let offset = this.videos_scroll.offset().y;
                let max = this.videos_scroll.max_offset().height;
                if max - offset > px(200.) {
                    return;
                }
                let total = this.state.filtered_videos().len();
                if this.state.video_limit < total {
                    this.state.video_limit =
                        (this.state.video_limit + VIDEO_PAGE_SIZE).min(total);
                    cx.notify();
                }
            }))
            .child(body);

        col()
            .id("videos-page")
            .size_full()
            .gap(px(10.))
            .p(px(18.))
            .child(
                card()
                    .w_full()
                    .flex_shrink_0()
                    .gap(px(8.))
                    .p(px(10.))
                    .child(
                        row()
                            .w_full()
                            .gap(px(8.))
                            .items_center()
                            .child(div().flex_1().min_w(px(0.)).child(search))
                            .child(
                                btn_icon("投稿", "edit", Btn::Primary)
                                    .id("btn-video-submit")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_video_submit(cx);
                                    })),
                            ),
                    )
                    .child(
                        row()
                            .w_full()
                            .gap(px(8.))
                            .items_center()
                            .child(chip_row)
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(FS_SM))
                                    .text_color(rgb(TEXT_FAINT))
                                    .child(status),
                            )
                            .child(
                                icon_button("refresh", TEXT_MUTED)
                                    .flex_shrink_0()
                                    .id("btn-video-refresh")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if !this.state.video_loading {
                                            this.refresh_videos(cx);
                                            cx.notify();
                                        }
                                    })),
                            ),
                    ),
            )
            .child(
                card()
                    .w_full()
                    .flex_1()
                    .min_h(px(0.))
                    .p(px(10.))
                    .child(scroll_area),
            )
    }

    /// 单张视频卡片：封面（缓存图片或渐变占位）+ 标题（悬停显示完整标题）+ 分类 · UP主 · 时长。
    fn video_card(
        &self,
        video: &videos::Video,
        index: usize,
        cover_height: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let cover_url = videos::normalize_cover_url(&video.cover);
        let cached_image = if cover_url.is_empty() {
            None
        } else {
            self.video_covers
                .lock()
                .ok()
                .and_then(|cache| cache.get(&cover_url).cloned())
        };
        let mut cover_box = div()
            .relative()
            .w_full()
            .h(px(cover_height))
            .flex_shrink_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .bg(linear_gradient(
                120.,
                linear_color_stop(rgb(ACCENT_SOFT), 0.),
                linear_color_stop(rgb(VIOLET_SOFT), 1.),
            ));
        match cached_image {
            Some(image) => {
                cover_box = cover_box.child(
                    img(image)
                        .absolute()
                        .top(px(0.))
                        .left(px(0.))
                        .size_full()
                        .object_fit(ObjectFit::Cover),
                );
            }
            None => {
                cover_box = cover_box.child(icon("play", 22., ACCENT_HOVER));
            }
        }
        if video.duration > 0 {
            cover_box = cover_box.child(
                div()
                    .absolute()
                    .bottom(px(6.))
                    .right(px(6.))
                    .px(px(5.))
                    .py(px(1.))
                    .rounded(px(R_SM))
                    .bg(rgba(0x000000B3))
                    .text_size(px(FS_XS))
                    .text_color(rgb(0xFFFFFF))
                    .child(videos::format_duration(video.duration)),
            );
        }

        // 卡片不显示游戏大类：软件本身已经按空洞骑士 / 丝之歌分开，只在对应管理器里看到视频。
        let mut sub_parts: Vec<String> = Vec::new();
        if !video.category.is_empty() {
            sub_parts.push(video.category.clone());
        }
        if !video.author.is_empty() {
            sub_parts.push(video.author.clone());
        }
        let sub = sub_parts.join(" · ");
        let title_text = if video.title.trim().is_empty() {
            "视频信息获取中…".to_string()
        } else {
            video.title.clone()
        };
        let hover_title = video.title.trim().to_string();
        let leave_title = hover_title.clone();
        let click_url = video.url.clone();

        div()
            .id(("video-card", index))
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(R_LG))
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(BORDER))
            .cursor_pointer()
            .hover(|style| style.border_color(rgb(ACCENT)).bg(rgb(PANEL_HOVER)))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if !*hovered && this.video_title_hovered.as_deref() == Some(leave_title.as_str()) {
                    this.video_title_hovered = None;
                    this.video_title_hover_pos = None;
                    cx.notify();
                }
            }))
            .on_mouse_move(cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                if hover_title.is_empty() {
                    return;
                }
                this.video_title_hovered = Some(hover_title.clone());
                this.video_title_hover_pos = Some(event.position);
                cx.notify();
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Err(e) = launch::open_url_direct(&click_url) {
                    this.state.show_error("无法打开视频", e);
                    cx.notify();
                }
            }))
            .child(cover_box)
            .child(
                col()
                    .gap(px(3.))
                    .px(px(10.))
                    .py(px(8.))
                    .child(
                        div()
                            .w_full()
                            .text_size(px(FS_SM))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(TEXT))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(title_text),
                    )
                    .child(
                        div()
                            .w_full()
                            .text_size(px(FS_XS))
                            .text_color(rgb(TEXT_FAINT))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(if sub.is_empty() {
                                "点击打开视频".to_string()
                            } else {
                                sub
                            }),
                    ),
            )
    }

    /// 视频卡片标题悬停浮层：跟随光标显示完整标题，贴近视口边缘时自动翻转。
    pub(crate) fn video_title_tooltip(&self, window: &gpui::Window) -> Option<Div> {
        let title = self.video_title_hovered.clone()?;
        let pos = self.video_title_hover_pos?;
        if title.is_empty() {
            return None;
        }
        let viewport = window.viewport_size();
        let vw = f32::from(viewport.width);
        let vh = f32::from(viewport.height);
        let pad = 12.;
        let gap = 16.;
        let max_w = 360.;
        // 按 12px 字号估算浮层尺寸（中文约 12px/字，每行约 28 字），用于边缘翻转避让。
        let chars_per_line = 28usize;
        let mut longest = 0usize;
        let mut lines = 0usize;
        for line in title.lines() {
            let chars = line.chars().count();
            longest = longest.max(chars);
            lines += chars.div_ceil(chars_per_line).max(1);
        }
        let est_w = ((longest as f32 * 12.) + 26.).min(max_w);
        let est_h = (lines.max(1) as f32 * 19.2) + 20.;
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
                .py(px(8.))
                .rounded(px(R_LG))
                .bg(rgb(RAISED))
                .border_1()
                .border_color(rgb(BORDER_STRONG))
                .text_size(px(FS_SM))
                .line_height(px(19.2))
                .text_color(rgb(TEXT))
                .whitespace_normal()
                .child(title)
                .shadow(vec![gpui::BoxShadow {
                    color: gpui::rgba(0x73000000).into(),
                    offset: gpui::point(px(0.), px(8.)),
                    blur_radius: px(24.),
                    spread_radius: px(0.),
                }]),
        )
    }

    // ---------------- 投稿弹窗 ----------------

    fn open_video_submit(&mut self, cx: &mut Context<Self>) {
        self.video_title_hovered = None;
        self.video_title_hover_pos = None;
        self.state.video_submit_open = true;
        self.state.video_submit_loading = false;
        self.state.video_submit_busy = false;
        self.state.video_submit_meta = None;
        self.state.video_submit_error = None;
        self.state.video_submit_request_new = false;
        self.state.video_submit_game = if self.state.is_silksong() {
            videos::GAME_SILKSONG.to_string()
        } else {
            videos::GAME_HOLLOW.to_string()
        };
        self.state.video_submit_category = self
            .state
            .video_categories
            .first()
            .cloned()
            .unwrap_or_default();
        let _ = self.video_url_field.update(cx, |field, cx| field.clear(cx));
        let _ = self.video_title_field.update(cx, |field, cx| field.clear(cx));
        let _ = self
            .video_new_category_field
            .update(cx, |field, cx| field.clear(cx));
        let _ = self
            .video_contact_field
            .update(cx, |field, cx| field.clear(cx));
        cx.notify();
    }

    fn close_video_submit(&mut self, cx: &mut Context<Self>) {
        self.state.video_submit_open = false;
        self.state.video_submit_loading = false;
        self.state.video_submit_busy = false;
        self.state.video_submit_meta = None;
        self.state.video_submit_error = None;
        cx.notify();
    }

    /// 粘贴链接后点「获取信息」：自动抓取标题、UP 主、时长与封面并回填。
    fn fetch_submit_meta(&mut self, cx: &mut Context<Self>) {
        if self.state.video_submit_loading || self.state.video_submit_busy {
            return;
        }
        let url = self.video_url_field.read(cx).content().trim().to_string();
        if url.is_empty() {
            self.state.video_submit_error = Some("请先填写视频链接".to_string());
            cx.notify();
            return;
        }
        if let Err(e) = videos::resolve_video_ref(&url) {
            self.state.video_submit_error = Some(e);
            cx.notify();
            return;
        }
        self.state.video_submit_loading = true;
        self.state.video_submit_error = None;
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { videos::fetch_meta(&url) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if !this.state.video_submit_open {
                    return;
                }
                this.state.video_submit_loading = false;
                match result {
                    Ok(meta) => {
                        let title = meta.title.clone();
                        let cover = videos::normalize_cover_url(&meta.cover);
                        this.state.video_submit_meta = Some(meta);
                        this.state.video_submit_error = None;
                        if !title.is_empty() {
                            let _ = this.video_title_field.update(cx, |field, cx| {
                                field.set_content(title, cx);
                            });
                        }
                        if !cover.is_empty() {
                            this.load_video_covers(vec![cover], cx);
                        }
                    }
                    Err(e) => {
                        this.state.video_submit_error = Some(format!(
                            "自动获取失败：{e}。可以手动填写标题后直接提交。"
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 提交投稿：若还没抓过元数据会先抓一次，再通过免登录接口发送给作者。
    fn submit_video_form(&mut self, cx: &mut Context<Self>) {
        if self.state.video_submit_busy || self.state.video_submit_loading {
            return;
        }
        let url = self.video_url_field.read(cx).content().trim().to_string();
        let title_input = self.video_title_field.read(cx).content().trim().to_string();
        let request_new = self.state.video_submit_request_new;
        let new_category = if request_new {
            self.video_new_category_field
                .read(cx)
                .content()
                .trim()
                .to_string()
        } else {
            String::new()
        };
        let contact = self.video_contact_field.read(cx).content().trim().to_string();

        if request_new && new_category.is_empty() {
            self.state.video_submit_error = Some("请填写想申请的新分类名称".to_string());
            cx.notify();
            return;
        }
        if url.is_empty() && !(request_new && !new_category.is_empty()) {
            self.state.video_submit_error = Some("请填写视频链接".to_string());
            cx.notify();
            return;
        }
        let canonical_url = if url.is_empty() {
            String::new()
        } else {
            match videos::resolve_video_ref(&url) {
                Ok(video_ref) => video_ref.url,
                Err(e) => {
                    self.state.video_submit_error = Some(e);
                    cx.notify();
                    return;
                }
            }
        };
        let category = if request_new {
            String::new()
        } else {
            self.state.video_submit_category.clone()
        };
        if !request_new && category.is_empty() {
            self.state.video_submit_error =
                Some("请选择视频分类，或申请添加新分类".to_string());
            cx.notify();
            return;
        }
        let game = videos::normalize_game(&self.state.video_submit_game);
        if game.is_empty() {
            self.state.video_submit_error =
                Some("请选择所属游戏（空洞骑士 / 丝之歌 / 两者通用）".to_string());
            cx.notify();
            return;
        }
        let kind = if canonical_url.is_empty() {
            "category"
        } else if request_new {
            "video_category"
        } else {
            "video"
        };
        let issue_endpoint = self.state.video_issue_endpoint.clone();
        if issue_endpoint.trim().is_empty() {
            self.state.video_submit_error = Some(
                "作者尚未配置投稿服务地址，暂时无法在软件内投稿。".to_string(),
            );
            cx.notify();
            return;
        }
        let pre_meta = self.state.video_submit_meta.clone();

        self.state.video_submit_busy = true;
        self.state.video_submit_error = None;
        cx.notify();

        let kind = kind.to_string();
        let task = cx.background_executor().spawn(async move {
            let mut meta = pre_meta;
            let mut title = title_input;
            if !canonical_url.is_empty() && meta.is_none() {
                match videos::fetch_meta(&canonical_url) {
                    Ok(fetched) => {
                        if title.is_empty() {
                            title = fetched.title.clone();
                        }
                        meta = Some(fetched);
                    }
                    Err(e) => {
                        if title.is_empty() {
                            return Err(format!(
                                "自动获取视频信息失败：{e}。请检查链接，或手动填写标题后重试"
                            ));
                        }
                    }
                }
            }
            let meta = meta.unwrap_or_default();
            let platform = if meta.platform.is_empty() {
                videos::resolve_video_ref(&canonical_url)
                    .map(|video_ref| video_ref.platform)
                    .unwrap_or_default()
            } else {
                meta.platform.clone()
            };
            let payload = videos::SubmitPayload {
                kind,
                url: canonical_url.clone(),
                title: if title.is_empty() {
                    meta.title.clone()
                } else {
                    title
                },
                author: meta.author.clone(),
                duration: videos::format_duration(meta.duration),
                platform: videos::platform_label(&platform).to_string(),
                cover: meta.cover.clone(),
                game,
                category,
                new_category,
                contact,
                note: String::new(),
            };
            videos::submit_video_issue(&issue_endpoint, &payload)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if !this.state.video_submit_open {
                    return;
                }
                this.state.video_submit_busy = false;
                match result {
                    Ok(submitted) => {
                        this.state.video_submit_error = None;
                        this.state
                            .log_success("精彩视频投稿已提交到 GitHub Issues，等待作者审核。");
                        let _ = this.video_url_field.update(cx, |field, cx| field.clear(cx));
                        let _ = this.video_title_field.update(cx, |field, cx| field.clear(cx));
                        let _ = this
                            .video_new_category_field
                            .update(cx, |field, cx| field.clear(cx));
                        this.close_video_submit(cx);
                        let detail = if submitted.number > 0 {
                            format!(
                                "感谢分享！投稿已作为 GitHub Issue #{number} 提交，审核通过后会出现在精彩视频中。",
                                number = submitted.number
                            )
                        } else {
                            "感谢分享！投稿已作为 GitHub Issue 提交，审核通过后会出现在精彩视频中。"
                                .to_string()
                        };
                        let detail = if submitted.url.is_empty() {
                            detail
                        } else {
                            format!("{detail}\n{}", submitted.url)
                        };
                        this.state.show_info("投稿已提交", detail);
                    }
                    Err(e) => {
                        this.state.log_warning(format!("精彩视频投稿失败：{e}"));
                        this.state.video_submit_error = Some(e);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 投稿弹窗：链接自动获取信息 + 分类选择 / 申请新分类 + 无需登录直接提交。
    pub(crate) fn video_submit_overlay(&mut self, cx: &mut Context<Self>) -> Div {
        let categories = self.state.video_categories.clone();
        let selected_category = self.state.video_submit_category.clone();
        let selected_game = self.state.video_submit_game.clone();
        let request_new = self.state.video_submit_request_new;
        let meta = self.state.video_submit_meta.clone();
        let error = self.state.video_submit_error.clone();
        let loading = self.state.video_submit_loading;
        let busy = self.state.video_submit_busy;
        let submit_url = self.state.video_submit_url.clone();
        let meta_cover = meta
            .as_ref()
            .map(|m| videos::normalize_cover_url(&m.cover))
            .unwrap_or_default();
        if !meta_cover.is_empty() {
            self.load_video_covers(vec![meta_cover.clone()], cx);
        }
        let meta_cover_el: Option<Div> = if meta_cover.is_empty() {
            None
        } else {
            let image = self
                .video_covers
                .lock()
                .ok()
                .and_then(|cache| cache.get(&meta_cover).cloned());
            Some(match image {
                Some(image) => div()
                    .w(px(96.))
                    .h(px(60.))
                    .flex_shrink_0()
                    .rounded(px(R_SM))
                    .overflow_hidden()
                    .child(img(image).size_full().object_fit(ObjectFit::Cover)),
                None => div()
                    .w(px(96.))
                    .h(px(60.))
                    .flex_shrink_0()
                    .rounded(px(R_SM))
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgb(ACCENT_SOFT))
                    .child(icon("play", 18., ACCENT_HOVER)),
            })
        };

        let mut category_row = row().gap(px(6.)).flex_wrap().items_center();
        let mut game_row = row().gap(px(6.)).flex_wrap().items_center();
        for (index, (value, label)) in [
            (videos::GAME_HOLLOW, "空洞骑士"),
            (videos::GAME_SILKSONG, "丝之歌"),
            (videos::GAME_BOTH, "两者通用（同步展示）"),
        ]
        .into_iter()
        .enumerate()
        {
            let active = videos::normalize_game(&selected_game) == value;
            let next = value.to_string();
            game_row = game_row.child(
                chip(label, active)
                    .id(("video-submit-game", index))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.video_submit_game = next.clone();
                        this.state.video_submit_error = None;
                        cx.notify();
                    })),
            );
        }
        for (index, category) in categories.into_iter().enumerate() {
            let active = !request_new && selected_category == category;
            let value = category.clone();
            category_row = category_row.child(
                chip(category, active)
                    .id(("video-submit-cat", index))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.video_submit_category = value.clone();
                        this.state.video_submit_request_new = false;
                        this.state.video_submit_error = None;
                        cx.notify();
                    })),
            );
        }
        category_row = category_row.child(
            chip("＋ 申请新分类", request_new)
                .id("video-submit-new-cat-chip")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.video_submit_request_new = true;
                    this.state.video_submit_error = None;
                    cx.notify();
                })),
        );

        let meta_box = meta.as_ref().map(|m| {
            let summary_parts: Vec<String> = [
                (!m.platform.is_empty()).then(|| videos::platform_label(&m.platform).to_string()),
                (!m.author.is_empty()).then(|| format!("UP主 {}", m.author)),
                (m.duration > 0).then(|| videos::format_duration(m.duration)),
            ]
            .into_iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .collect();
            row()
                .w_full()
                .gap(px(10.))
                .p(px(10.))
                .rounded(px(R_MD))
                .bg(rgb(BG))
                .border_1()
                .border_color(rgb(BORDER))
                .when_some(meta_cover_el, |r, el| r.child(el))
                .child(
                    col()
                        .flex_1()
                        .min_w(px(0.))
                        .gap(px(4.))
                        .child(
                            div()
                                .w_full()
                                .text_size(px(FS_SM))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(TEXT))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(if m.title.is_empty() {
                                    "已获取视频信息".to_string()
                                } else {
                                    m.title.clone()
                                }),
                        )
                        .child(
                            div()
                                .w_full()
                                .text_size(px(FS_XS))
                                .text_color(rgb(TEXT_FAINT))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(if summary_parts.is_empty() {
                                    "已识别视频链接".to_string()
                                } else {
                                    summary_parts.join(" · ")
                                }),
                        ),
                )
        });

        let fetch_btn = {
            let mut button = btn_icon(
                if loading { "获取中…" } else { "获取信息" },
                if loading { "clock" } else { "refresh" },
                Btn::Subtle,
            )
            .id("btn-video-fetch-meta");
            if !loading && !busy {
                button = button
                    .on_click(cx.listener(|this, _, _, cx| this.fetch_submit_meta(cx)));
            }
            button
        };

        let mut footer = row().w_full().gap(px(8.)).items_center();
        if !submit_url.is_empty() {
            let external = submit_url.clone();
            footer = footer.child(
                btn_icon("网页表单投稿", "external", Btn::Subtle)
                    .id("btn-video-submit-web")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Err(e) = launch::open_url_direct(&external) {
                            this.state.show_error("无法打开网页表单", e);
                            cx.notify();
                        }
                    })),
            );
        }
        footer = footer.child(div().flex_1()).child(
            btn_icon("取消", "close", Btn::Subtle)
                .id("btn-video-submit-cancel")
                .on_click(cx.listener(|this, _, _, cx| this.close_video_submit(cx))),
        );
        let mut send_btn = btn_icon(
            if busy { "提交中…" } else { "提交投稿" },
            if busy { "clock" } else { "check" },
            Btn::Primary,
        )
        .id("btn-video-submit-send");
        if !busy && !loading {
            send_btn = send_btn
                .on_click(cx.listener(|this, _, _, cx| this.submit_video_form(cx)));
        }
        footer = footer.child(send_btn);

        let label = |text: &'static str| {
            div()
                .text_size(px(FS_SM))
                .text_color(rgb(TEXT_MUTED))
                .child(text)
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
                this.close_video_submit(cx);
            }))
            .child(
                col()
                    .id("video-submit-modal")
                    .w(px(540.))
                    .max_h(px(680.))
                    .gap(px(10.))
                    .p(px(20.))
                    .rounded(px(R_XL))
                    .bg(rgb(BG))
                    .border_1()
                    .border_color(rgb(BORDER_STRONG))
                    .overflow_y_scroll()
                    .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                    .child(
                        row()
                            .w_full()
                            .gap(px(8.))
                            .items_center()
                            .child(icon("edit", 16., ACCENT))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(FS_LG))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(TEXT))
                                    .child("投稿精彩视频"),
                            )
                            .child(
                                icon_button("close", TEXT_MUTED)
                                    .id("btn-video-submit-close")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_video_submit(cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .text_size(px(FS_SM))
                            .text_color(rgb(TEXT_MUTED))
                            .child("无需登录，填写后直接提交给作者审核。粘贴 B 站等主流平台链接后点「获取信息」，会自动识别标题、封面、时长与 UP 主；请选择所属游戏（空洞骑士 / 丝之歌 / 两者通用）。"),
                    )
                    .child(
                        col()
                            .w_full()
                            .gap(px(6.))
                            .child(label("视频链接"))
                            .child(
                                row()
                                    .w_full()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(0.))
                                            .child(self.video_url_field.clone()),
                                    )
                                    .child(fetch_btn),
                            )
                            .when_some(meta_box, |col, box_el| col.child(box_el)),
                    )
                    .child(
                        col()
                            .w_full()
                            .gap(px(6.))
                            .child(label("标题（自动获取后可修改）"))
                            .child(div().w_full().child(self.video_title_field.clone())),
                    )
                    .child(
                        col()
                            .w_full()
                            .gap(px(6.))
                            .child(label("所属游戏（区分空洞骑士 / 丝之歌，或两者通用同步展示）"))
                            .child(game_row),
                    )
                    .child(
                        col()
                            .w_full()
                            .gap(px(6.))
                            .child(label("选择分类（或申请添加新分类）"))
                            .child(category_row)
                            .when(request_new, |col| {
                                col.child(div().w_full().child(self.video_new_category_field.clone()))
                            }),
                    )
                    .child(
                        col()
                            .w_full()
                            .gap(px(6.))
                            .child(label("联系方式（选填）"))
                            .child(div().w_full().child(self.video_contact_field.clone())),
                    )
                    .when_some(error, |modal, err| {
                        modal.child(
                            div()
                                .w_full()
                                .text_size(px(FS_SM))
                                .text_color(rgb(DANGER))
                                .child(err),
                        )
                    })
                    .child(footer)
                    .child(
                        div()
                            .w_full()
                            .text_size(px(FS_XS))
                            .text_color(rgb(TEXT_FAINT))
                            .child("投稿会作为 GitHub Issue 提交给作者审核；仅申请新分类时可以只填分类名不填视频链接。"),
                    ),
            )
    }
}
