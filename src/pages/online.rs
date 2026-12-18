use gpui::{
    div, prelude::*, px, uniform_list, AnyElement, Context, FontWeight, IntoElement,
};

use crate::app::AppRoot;
use crate::pages::detail::DetailSections;
use crate::pages::local_common as common;
use crate::state::{format_size, DetailTarget, OnlineInstallFilter};
use crate::theme::*;
use crate::widgets::*;

impl AppRoot {
    pub(crate) fn online_view(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let loading = self.state.online.loading;
        let loaded = !self.state.online.mods.is_empty();
        let total = self.state.online.mods.len();
        let source = self.state.online.source.clone();
        let error = self.state.online.error.clone();
        let query = self.state.online.query.clone();

        let rows_data: Vec<(String, String, String, String)> = self
            .state
            .online_filtered()
            .into_iter()
            .map(|m| {
                (
                    m.display_label(),
                    m.name.clone(),
                    m.name_cn.clone(),
                    m.tags.clone(),
                )
            })
            .collect();

        // 707 个 Mod 全量建元素会拖慢滚动，这里用 gpui 的虚拟列表：
        // 只构建视口内的行，行高固定 54。
        let items: std::sync::Arc<Vec<(String, String, String, String)>> =
            std::sync::Arc::new(rows_data.clone());
        let row_source = items.clone();
        let online_scroll = self.online_scroll.clone();
        let base_scroll = online_scroll.0.borrow().base_handle.clone();
        let scroll_bounds = self.online_scroll_bounds.clone();
        let list = if items.is_empty() {
            card()
                .id("online-list")
                .p(px(6.))
                .flex_1()
                .min_h(px(0.))
                .child(
                    col()
                        .gap(px(6.))
                        .p(px(28.))
                        .items_center()
                        .child(muted(if loading {
                            "正在拉取在线目录…"
                        } else if !loaded {
                            "还没有获取 Mod 列表"
                        } else if !query.trim().is_empty() {
                            "没有匹配的 Mod"
                        } else {
                            "目录是空的"
                        })),
                )
                .into_any_element()
        } else {
            card()
                .id("online-list")
                .p(px(6.))
                .flex_1()
                .min_h(px(0.))
                .child(
                    uniform_list(
                        "online-rows",
                        items.len(),
                        cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                            let mut rows = Vec::with_capacity(range.len());
                            for index in range {
                                let Some((_display, name, name_cn, tags)) =
                                    row_source.get(index)
                                else {
                                    continue;
                                };
                                let cn = if name_cn.is_empty() || name_cn == name {
                                    ""
                                } else {
                                    name_cn.as_str()
                                };
                                let selected = this
                                    .state
                                    .is_detail_target(&DetailTarget::HollowOnline(name.clone()));
                                // 每个 Mod 只认自己的任务：一个在下载时不能挡住另一行安装。
                                let task = this.state.online.tasks.get(name).cloned();
                                let installed = this.state.installed_version(name);
                                let update_to = this.state.online_update_for(name);
                                // 收藏星标：下载态放进进度与暂停按钮之间，平时仍在安装按钮左边。
                                let star_key = crate::state::AppState::hk_favorite_key(&name);
                                let is_fav = this.state.is_favorite(&star_key);
                                let star_name = name.clone();
                                let make_star = move |cx: &mut Context<Self>| -> AnyElement {
                                    let clicked_key = star_name.clone();
                                    btn_row_star(is_fav)
                                        .id(("online-star", index))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let key = crate::state::AppState::hk_favorite_key(&clicked_key);
                                            let label = if this.state.is_favorite(&key) { "已取消收藏" } else { "已收藏" };
                                            match this.state.toggle_favorite(key) {
                                                Ok(_) => this.state.log_info(label),
                                                Err(e) => this.state.log_error(format!("收藏失败：{e}")),
                                            }
                                            cx.notify();
                                        }))
                                        .flex_shrink_0()
                                        .into_any_element()
                                };
                                let has_task = task.is_some();
                                // 非下载态才在行尾放收藏星标；下载态星标收进操作区，
                                // 不占额外间距，给进度和安装按钮留出宽度。
                                let outer_star: AnyElement = make_star(cx);
                                // 行内动作：装 / 更新 / 自己的进度和暂停取消按钮。
                                // 按钮与「选中区」是兄弟节点（父子都挂 click 时
                                // gpui 的嵌套行为不可靠，实测常只有一层能收到事件）。
                                let action_id = ("online-row-action", index);
                                let action: AnyElement = if let Some(task) = task {
                                    let pause_key = name.clone();
                                    let cancel_key = name.clone();
                                    row()
                                        .gap(px(6.))
                                        // 抽屉打开后列表变窄：整组操作区可收缩，
                                        // 进度条让出宽度，保证最右「安装中」按钮始终完整可见。
                                        .flex_initial()
                                        .min_w(px(0.))
                                        .items_center()
                                        .child(
                                            div()
                                                .w(px(140.))
                                                .min_w(px(0.))
                                                .flex_shrink()
                                                .child(task_progress(&task)),
                                        )
                                        .child(
                                            btn_row_icon(
                                                if task.paused { "继续" } else { "暂停" },
                                                if task.paused { "play" } else { "pause" },
                                                Btn::Control,
                                            )
                                            .flex_shrink_0()
                                            .id(("online-pause", index))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.toggle_online_pause(pause_key.clone(), cx);
                                            })),
                                        )
                                        .child(
                                            btn_row_icon("取消", "close", Btn::Control)
                                                .flex_shrink_0()
                                                .id(("online-cancel", index))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.cancel_online(cancel_key.clone(), cx);
                                                })),
                                        )
                                        .child(make_star(cx))
                                        .child(
                                            btn_row_disabled("安装中", "download", true)
                                                .flex_shrink_0()
                                                .id(action_id),
                                        )
                                        .into_any_element()
                                } else if update_to.is_some() {
                                    btn_row_icon("更新", "refresh", Btn::Warning)
                                        .id(action_id)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.install_online(index, cx);
                                            cx.notify();
                                        }))
                                        .into_any_element()
                                } else if installed.is_some() {
                                    btn_row_icon("已安装", "check", Btn::Success)
                                        .id(action_id)
                                        .into_any_element()
                                } else {
                                    btn_row_icon("安装", "download", Btn::Install)
                                        .id(action_id)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.install_online(index, cx);
                                            cx.notify();
                                        }))
                                        .into_any_element()
                                };
                                let pick_name = name.clone();
                                rows.push(
                                    row()
                                        .id(("online-row", index))
                                        .w_full()
                                        .h(px(54.))
                                        .px(px(10.))
                                        .gap(px(10.))
                                        .rounded(px(R_MD))
                                        .when(selected, |d| {
                                            d.bg(rgb(ACCENT_SOFT))
                                                .border_1()
                                                .border_color(rgb(ACCENT))
                                        })
                                        .when(!selected, |d| d.hover(|s| s.bg(rgb(PANEL_HOVER))))
                                        .child(
                                            row()
                                                .id(("online-row-pick", index))
                                                .flex_1()
                                                .min_w(px(0.))
                                                .h_full()
                                                .gap(px(10.))
                                                .overflow_hidden()
                                                .cursor_pointer()
                                                .child(
                                                    col()
                                                        .flex_1()
                                                        .min_w(px(0.))
                                                        .gap(px(2.))
                                                        .child(
                                                            div()
                                                                .w_full()
                                                                .text_size(px(FS_BASE))
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .text_color(rgb(TEXT))
                                                                .overflow_hidden()
                                                                .whitespace_nowrap()
                                                                .text_ellipsis()
                                                                .child(name.clone()),
                                                        )
                                                        .child(
                                                            div()
                                                                .w_full()
                                                                .text_size(px(FS_XS))
                                                                .text_color(rgb(TEXT_FAINT))
                                                                .overflow_hidden()
                                                                .whitespace_nowrap()
                                                                .text_ellipsis()
                                                                .child(cn.to_string()),
                                                        ),
                                                )
                                                .when_some(update_to.clone(), |d, update| {
                                                    let installed_for_badge = installed.clone();
                                                    d.child(badge(
                                                        crate::state::version_transition(
                                                            installed_for_badge
                                                                .as_deref()
                                                                .unwrap_or(""),
                                                            Some(&update),
                                                        ),
                                                        WARNING,
                                                        WARNING_SOFT,
                                                    ))
                                                })
                                                .child(
                                                    div().flex_shrink_0().child({
                                                        let mut tag_row = row().gap(px(4.));
                                                        for value in tags.split(';') {
                                                            let value = value.trim();
                                                            if !value.is_empty() {
                                                                tag_row = tag_row
                                                                    .child(tag(value.to_string()));
                                                            }
                                                        }
                                                        tag_row
                                                    }),
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(idx) = this
                                                        .state
                                                        .online_filtered_index_of(&pick_name)
                                                    {
                                                        this.state.online.selected = idx;
                                                    }
                                                    this.state.toggle_detail(
                                                        DetailTarget::HollowOnline(pick_name.clone()),
                                                    );
                                                    cx.notify();
                                                })),
                                        )
                                        .when(!has_task, |d| d.child(outer_star))
                                        .child(action)
                                        .into_any_element(),
                                );
                            }
                            rows
                        }),
                    )
                    .track_scroll(online_scroll.clone())
                    .flex_1()
                    .min_h(px(0.)),
                )
                .into_any_element()
        };

        // 筛选状态收进统一的「筛选」下拉；第二行与丝之歌一致：排序 / 筛选 / 刷新 / 数量。
        let active_filters = self.state.online_included_tags.len()
            + self.state.online_excluded_tags.len();

        let status_text = if loading {
            "拉取中…".to_string()
        } else if !source.is_empty() {
            format!("来源 {source} · {total} 个")
        } else {
            "尚未拉取".to_string()
        };
        div()
            .id("online-page")
            .size_full()
            .flex()
            .flex_col()
            .child(
                col()
                    .gap(px(10.))
                    .flex_1()
                    .min_h(px(0.))
                    .child(
                        // 与丝之歌在线页完全同一工具栏：搜索独占首行，按钮放第二行。
                        online_toolbar()
                            .child(
                                row()
                                    .gap(px(8.))
                                    .child(
                                        div().flex_1().min_w(px(0.)).child(
                                            self.search_field_with_clear(
                                                self.online_search.clone(),
                                                "online-search-clear",
                                                cx,
                                            ),
                                        ),
                                    )
                                    .child(
                                        btn_icon("AI 找 Mod", "sparkle", Btn::Primary)
                                            .id("btn-ai-find")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.state.close_dropdowns();
                                                this.state.notice_open = false;
                                                this.state.ai_drawer_open = true;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            // 第二行：排序 / 筛选 / 刷新 / 数量（去掉一键翻译）。
                            .child(
                                row()
                                    .gap(px(8.))
                                    .items_center()
                                    .child(
                                        btn_toolbar_icon(
                                            format!("排序：{}  ▾", self.state.online_sort.label()),
                                            "sliders",
                                        )
                                        .id("btn-online-sort")
                                        .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                                            let pos = event.position();
                                            this.state.dropdown_origin = Some(gpui::point(
                                                pos.x - px(88.),
                                                pos.y + px(20.),
                                            ));
                                            this.state.online_sort_open = !this.state.online_sort_open;
                                            this.state.local_sort_open = false;
                                            this.state.online_filter_open = false;
                                            cx.notify();
                                        })),
                                    )
                                    .child(
                                        btn_toolbar_icon(
                                            if active_filters == 0 {
                                                "筛选  ▾".to_string()
                                            } else {
                                                format!("筛选 {}  ▾", active_filters)
                                            },
                                            "box",
                                        )
                                        .id("btn-online-filter")
                                        .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                                            let pos = event.position();
                                            this.state.dropdown_origin = Some(gpui::point(
                                                pos.x - px(120.),
                                                pos.y + px(20.),
                                            ));
                                            this.state.online_filter_open = !this.state.online_filter_open;
                                            this.state.local_sort_open = false;
                                            this.state.online_sort_open = false;
                                            cx.notify();
                                        })),
                                    )
                                    .child(
                                        btn_favorite(
                                            self.state.favorites_only,
                                            self.state.favorite_count(false),
                                        )
                                        .id("btn-online-favorites")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.state.favorites_only = !this.state.favorites_only;
                                            cx.notify();
                                        })),
                                    )
                                    .child(
                                        btn_toolbar_icon(
                                            if loading { "拉取中…" } else { "刷新数据" },
                                            "refresh",
                                        )
                                        .id("btn-online-refresh")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.refresh_online(cx);
                                            cx.notify();
                                        })),
                                    )
                                    .child(badge(
                                        if loading {
                                            format!("{total} · 拉取中")
                                        } else {
                                            format!("{total} 个")
                                        },
                                        ACCENT,
                                        ACCENT_SOFT,
                                    )),
                            ),
                    )
                    .child(
                        col()
                            .px(px(18.))
                            .flex_1()
                            .min_w(px(0.))
                            .min_h(px(0.))
                            .gap(px(8.))
                            .child(
                                row()
                                    .gap(px(10.))
                                    .flex_wrap()
                                    .items_center()
                                    .child(icon("box", 17., ACCENT))
                                    .child(title("模组列表"))
                                    // 与本地模组页一致：安装状态横排标签紧跟在标题右侧。
                                    .child({
                                        let labels = self.state.online_install_labels();
                                        let current = self.state.online_install_filter;
                                        let mut chips = row().gap(px(2.));
                                        for (index, (value, label)) in OnlineInstallFilter::ALL
                                            .iter()
                                            .zip(labels)
                                            .enumerate()
                                        {
                                            let value = *value;
                                            chips = chips.child(
                                                chip(label, current == value)
                                                    .id(("online-install-chip", index))
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.state.online_install_filter = value;
                                                            this.state.online.selected = 0;
                                                            cx.notify();
                                                        },
                                                    )),
                                            );
                                        }
                                        chips
                                    }),
                            )
                            .child(
                                div()
                                    .id("online-list-pane")
                                    .track_scroll(&scroll_bounds)
                                    .flex()
                                    .flex_row()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .min_h(px(0.))
                                    .pr(px(SCROLL_GUTTER))
                                    .child(list)
                                    .child(Scrollbar::new_with_bounds(
                                        base_scroll,
                                        scroll_bounds,
                                        self.online_scrollbar_drag.clone(),
                                    )),
                            )
                            .child(row().child(faint(status_text))),
                    )
                    .when(!error.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(FS_XS))
                                .text_color(rgb(DANGER))
                                .child(format!("拉取失败：{error}")),
                        )
                    }),
            )
    }

    /// 抽屉内容：依赖、联动与 README 直接内嵌滚动，安装 / 外链按钮固定底栏。
    pub(crate) fn hollow_online_detail(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
    ) -> DetailSections {
        let Some(item) = self
            .state
            .online
            .mods
            .iter()
            .find(|m| m.name == key)
            .cloned()
        else {
            return DetailSections {
                body: common::empty_detail("Mod 已下架", "它不在当前在线目录里了。")
                    .into_any_element(),
                actions: div().into_any_element(),
            };
        };
        let name = item.name.clone();
        let selected_index = self
            .state
            .online_filtered_index_of(&name)
            .or_else(|| self.state.online_index_of(&name))
            .unwrap_or(0);
        let cn_name = if item.name_cn.is_empty() || item.name_cn == item.name {
            "未收录中文名".to_string()
        } else {
            item.name_cn.clone()
        };
        let version = item.version.clone();
        let summary = item.summary().to_string();
        let repository = item.repository.clone();
        // 详情一打开就补齐 README；已缓存或正在加载时 ensure 会直接跳过。
        self.ensure_hollow_online_readme(name.clone(), repository.clone(), cx);
        let readme = self.hollow_online_readmes.get(&name).cloned();
        let auto_translate = self.state.settings.hollow_detail_auto_translate;
        let readme_translating = self.hollow_detail_translating.as_deref() == Some(name.as_str());
        let showing_readme_translated =
            self.hollow_detail_showing_translated.as_deref() == Some(name.as_str());
        let readme_translation = self.hollow_detail_translations.get(&name).cloned();
        let installed = self.state.installed_version(&item.name);
        let update_to = self.state.online_update_for(&item.name);
        let task = self.state.online.tasks.get(&item.name).cloned();
        let size = self
            .state
            .online
            .sizes
            .get(&item.name)
            .copied()
            .or_else(|| task.as_ref().map(|t| t.total).filter(|total| *total > 0))
            .map(format_size)
            .unwrap_or_else(|| {
                if self.state.online.sizes_loading {
                    "大小获取中".to_string()
                } else {
                    "未知大小".to_string()
                }
            });
        let can_install = self.state.version.ok && !self.state.game_path.is_empty();
        let install_disabled_hint = if self.state.game_path.is_empty() {
            "先选择游戏目录"
        } else if !self.state.version.ok {
            "版本不符，无法更新"
        } else {
            ""
        };

        // 与丝之歌详情一致：分隔线 + section_head + badge 芯片，不再用竖排圆点列表。
        let mut deps_row = col().w_full().gap(px(6.));
        if !item.dependencies.is_empty() {
            let mut deps = row().gap(px(5.)).flex_wrap();
            for dep in &item.dependencies {
                let label = crate::pages::silksong::clean_md(dep);
                if self.state.has_installed(&label) {
                    deps = deps.child(
                        row()
                            .gap(px(4.))
                            .child(badge(label, SUCCESS, SUCCESS_SOFT))
                            .child(installed_dot()),
                    );
                } else {
                    deps = deps.child(badge(label, ACCENT, ACCENT_SOFT));
                }
            }
            deps_row = deps_row
                .child(divider())
                .child(section_head("link", "依赖"))
                .child(deps);
        }

        let mut integrations_row = col().w_full().gap(px(6.));
        if !item.integrations.is_empty() {
            let mut integrations = row().gap(px(5.)).flex_wrap();
            for (integration_index, integration) in item.integrations.iter().enumerate() {
                let target = integration.clone();
                integrations = integrations.child(
                    badge(
                        crate::pages::silksong::clean_md(integration),
                        ACCENT,
                        ACCENT_SOFT,
                    )
                    .id(("hollow-integration", integration_index))
                    .cursor_pointer()
                    // 常态与「依赖」完全一致：蓝字 + 深蓝底。
                    // 基础 text_color 会压住 hover 字色，所以只把底色提亮一档，蓝字仍清晰。
                    .hover(|s| s.bg(rgb(0x20345A)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.online.query.clear();
                        let field = this.online_search.clone();
                        let _ = field.update(cx, |field, cx| field.clear(cx));
                        if let Some(index) = this.state.online_index_of(&target) {
                            this.state.online.selected = index;
                            this.state.detail_target =
                                Some(DetailTarget::HollowOnline(target.clone()));
                        } else {
                            this.state.log_info(format!(
                                "联动 Mod「{target}」不在当前目录中"
                            ));
                        }
                        cx.notify();
                    })),
                );
            }
            integrations_row = integrations_row
                .child(divider())
                .child(section_head("link", "联动"))
                .child(integrations);
        }

        let readme_body: AnyElement = match readme {
            Some(Ok((text, base_url))) if !text.trim().is_empty() => {
                let display = if showing_readme_translated {
                    readme_translation.clone().unwrap_or_else(|| text.clone())
                } else {
                    text.clone()
                };
                crate::app::markdown_view(
                    &display,
                    &base_url,
                    crate::theme::DETAIL_DRAWER_W - 56.0,
                    cx,
                )
                .into_any_element()
            }
            Some(Ok(_)) => div()
                .w_full()
                .text_size(px(FS_SM))
                .text_color(rgb(TEXT_MUTED))
                .child("这个 Mod 没有提供 README 文档。")
                .into_any_element(),
            Some(Err(error)) => div()
                .w_full()
                .text_size(px(FS_SM))
                .text_color(rgb(DANGER))
                .child(format!("README 加载失败：{error}"))
                .into_any_element(),
            None => div()
                .w_full()
                .text_size(px(FS_SM))
                .text_color(rgb(TEXT_MUTED))
                .child(if repository.trim().is_empty() {
                    "这个 Mod 没有提供仓库地址，无法加载 README。"
                } else {
                    "README 加载中…"
                })
                .into_any_element(),
        };
        let translate_body = match self.hollow_online_readmes.get(&name) {
            Some(Ok((text, _))) => text.clone(),
            _ => String::new(),
        };

        let body = col()
            .w_full()
            .min_w(px(0.))
            .gap(px(10.))
            .child(
                col()
                    .w_full()
                    .min_w(px(0.))
                    .gap(px(4.))
                    .child(
                        div()
                            .w_full()
                            .whitespace_nowrap()
                            .text_size(px(FS_XL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT))
                            .child(name.clone()),
                    )
                    .child(
                        div()
                            .w_full()
                            .text_size(px(FS_XS))
                            .text_color(rgb(TEXT_FAINT))
                            .child(cn_name),
                    )
                    .child(
                        row()
                            .gap(px(5.))
                            .flex_wrap()
                            .child(badge(
                                if version.is_empty() {
                                    "版本未知".to_string()
                                } else {
                                    format!("v{version}")
                                },
                                ACCENT_HOVER,
                                ACCENT_SOFT,
                            ))
                            .when(installed.is_some(), |d| {
                                d.child(badge("已安装", INSTALLED_FG, INSTALLED_BG))
                            })
                            .when(update_to.is_some(), |d| {
                                let update = update_to.clone().unwrap_or_default();
                                let text = crate::state::version_transition(
                                    installed.as_deref().unwrap_or(""),
                                    Some(&update),
                                );
                                d.child(badge(format!("有更新 {text}"), WARNING, WARNING_SOFT))
                            })
                            .child(badge(format!("大小 {size}"), TEAL, TEAL_SOFT)),
                    ),
            )
            .child(description_box(if summary.is_empty() {
                "这个 Mod 没有填写简介。".to_string()
            } else {
                summary
            }))
            .child(deps_row)
            .child(integrations_row)
            .child(divider())
            .child(section_head("book", "说明（README）"))
            .child(readme_body);

        let translate_name = name.clone();
        let actions = col()
            .w_full()
            .gap(px(8.))
            .child(
                row()
                    .id("hollow-detail-auto-translate")
                    .h(px(28.))
                    .gap(px(8.))
                    .items_center()
                    .cursor_pointer()
                    .px(px(2.))
                    .rounded(px(R_SM))
                    .hover(|s| s.bg(rgb(RAISED)))
                    .child(filter_checkbox(auto_translate))
                    .child(
                        div()
                            .text_size(px(FS_SM))
                            .text_color(rgb(if auto_translate { SUCCESS } else { TEXT_MUTED }))
                            .child("总是打开一键翻译"),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_hollow_detail_auto_translate(cx);
                    })),
            )
            .child(if let Some(task) = task {
                let pause_key = item.name.clone();
                let cancel_key = item.name.clone();
                let paused = task.paused;
                col()
                    .gap(px(6.))
                    .child(task_progress(&task))
                    .child(
                        row()
                            .gap(px(6.))
                            .items_center()
                            .child(div().flex_1())
                            .child(
                                btn_icon(
                                    if paused { "继续" } else { "暂停" },
                                    if paused { "play" } else { "pause" },
                                    Btn::Control,
                                )
                                .flex_1()
                                .h(px(34.))
                                .rounded(px(7.))
                                .id("online-detail-pause")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_online_pause(pause_key.clone(), cx);
                                })),
                            )
                            .child(
                                btn_icon("取消", "close", Btn::Control)
                                    .flex_1()
                                    .h(px(34.))
                                    .rounded(px(7.))
                                    .id("online-detail-cancel")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.cancel_online(cancel_key.clone(), cx);
                                    })),
                            ),
                    )
                    .into_any_element()
            } else if let Some(update) = update_to.clone() {
                if can_install {
                    btn_icon(format!("更新到 v{update}"), "download", Btn::Warning)
                        .h(px(34.))
                        .rounded(px(7.))
                        .w_full()
                        .id("online-detail-install")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.install_online(selected_index, cx);
                            cx.notify();
                        }))
                        .into_any_element()
                } else {
                    btn_disabled_icon(install_disabled_hint, "download")
                        .h(px(34.))
                        .rounded(px(7.))
                        .w_full()
                        .id("online-detail-install")
                        .into_any_element()
                }
            } else if installed.is_some() {
                btn_icon("已安装", "check", Btn::Success)
                    .h(px(34.))
                    .rounded(px(7.))
                    .w_full()
                    .id("online-detail-install")
                    .into_any_element()
            } else if can_install {
                let install_index = selected_index;
                btn_icon("安装", "download", Btn::Install)
                    .h(px(34.))
                    .rounded(px(7.))
                    .w_full()
                    .id("online-detail-install")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.install_online(install_index, cx);
                        cx.notify();
                    }))
                    .into_any_element()
            } else {
                btn_disabled_icon(install_disabled_hint, "download")
                    .h(px(34.))
                    .rounded(px(7.))
                    .w_full()
                    .id("online-detail-install")
                    .into_any_element()
            })
            .when(!repository.is_empty(), |actions| {
                let repo = repository.clone();
                actions.child(
                    btn_icon("在 GitHub 打开", "external", Btn::Subtle)
                        .h(px(34.))
                        .rounded(px(7.))
                        .w_full()
                        .id("online-detail-open")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Err(e) = crate::backend::launch::open_url_direct(&repo) {
                                this.state.log_error(e);
                            }
                            cx.notify();
                        })),
                )
            })
            .child(
                btn_icon(
                    if readme_translating {
                        "翻译中…".to_string()
                    } else if showing_readme_translated {
                        "显示原文".to_string()
                    } else {
                        "一键翻译".to_string()
                    },
                    "sparkle",
                    Btn::Subtle,
                )
                .h(px(34.))
                .rounded(px(7.))
                .w_full()
                .id("hollow-detail-translate")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_hollow_detail_translate(
                        translate_name.clone(),
                        translate_body.clone(),
                        cx,
                    );
                })),
            );

        DetailSections {
            body: body.into_any_element(),
            actions: actions.into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn downloading_row_shows_installing_and_keeps_favorite_on_right() {
        let src = include_str!("online.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let start = code
            .find("let action: AnyElement = if let Some(task) = task")
            .expect("应有下载态操作区");
        let end = code[start..]
            .find("} else if update_to.is_some()")
            .map(|offset| start + offset)
            .unwrap_or(code.len());
        let block = &code[start..end];
        let progress = block.find("task_progress").expect("下载态应有进度");
        let pause = block.find("if task.paused").expect("下载态应有暂停按钮");
        let cancel = block
            .find("btn_row_icon(\"取消\", \"close\", Btn::Control)")
            .expect("下载态应有取消按钮");
        let star = block
            .find("make_star(cx)")
            .expect("下载态收藏星标应在操作区内");
        let installing = block
            .find("btn_row_disabled(\"安装中\", \"download\", true)")
            .expect("最右按钮应改为安装中");
        assert!(
            progress < pause && pause < cancel && cancel < star && star < installing,
            "暂停/取消须在收藏左边，安装中按钮保持在最右，不影响右侧布局"
        );
        assert!(
            block.contains(".w(px(140.))"),
            "进度区须留足宽度，阶段文字不能被截断"
        );
    }

    #[test]
    fn online_favorite_star_keeps_gap_from_install_button() {
        let code = include_str!("online.rs");
        let code = code.split("#[cfg(test)]").next().unwrap_or(code);
        let row_start = code
            .find(".id((\"online-row\", index))")
            .expect("列表行应有外壳");
        let row_shell = &code[row_start..code.find(".child(outer_star)").unwrap_or(code.len())];
        assert!(
            row_shell.contains(".gap(px(10.))"),
            "行外壳统一 gap 10，收藏星标与安装按钮不再额外塞占位 div"
        );
        let star_at = code
            .find(".child(outer_star)")
            .expect("列表行应有收藏星标");
        let after = &code[star_at..];
        let install_at = after.find(".child(action)").expect("星标后应紧跟安装按钮");
        assert!(
            !after[..install_at].contains("div().w(px("),
            "间距由行外壳 gap 统一提供，不能再夹占位 div"
        );
    }

    #[test]
    fn online_toolbar_has_search_row_and_no_translate_button() {
        let code = include_str!("online.rs");
        let code = code.split("#[cfg(test)]").next().unwrap_or(code);
        assert!(
            code.contains("online_toolbar()"),
            "空洞骑士在线页应复用共享工具栏容器"
        );
        assert!(
            code.contains("online_toolbar()")
                && code.contains(".child(badge("),
            "工具栏应与丝之歌同款：搜索独占一行，第二行带数量徽章"
        );
        let detail_start = code
            .find("pub(crate) fn hollow_online_detail(")
            .unwrap_or(code.len());
        let toolbar_code = &code[..detail_start];
        assert!(
            !toolbar_code.contains("silk-list-translate")
                && !toolbar_code.contains("toggle_silk_list_translate"),
            "一键翻译只能放在详情抽屉，不能塞进在线列表工具栏"
        );
        assert!(
            !code.contains("OnlineFilter") && !code.contains("online_chips"),
            "空洞骑士在线页不应再有全部/已安装/有更新三项状态筛选"
        );
        assert!(
            code.contains("btn_icon(")
                && code.contains("if loading { \"拉取中…\" } else { \"刷新数据\" },")
                && code.contains("\"refresh\",")
                && !code.contains("btn(\"刷新数据\""),
            "刷新数据按钮必须带 refresh 图标"
        );
        let layout_start = code.find(".id(\"online-page\")").expect("应有在线页根容器");
        let layout = &code[layout_start..layout_start + 220];
        assert!(
            !layout.contains(".p(px(20.))") && layout.contains(".gap(px(10.))"),
            "在线页外层不能有内边距，工具栏要像丝之歌那样顶满，间距也要一致"
        );
        let list_header = code
            .find("title(\"模组列表\")")
            .expect("空洞骑士在线页也应有带图标的模组列表标题");
        let before_header = &code[list_header.saturating_sub(600)..list_header];
        assert!(
            before_header.contains("icon(\"box\", 17., ACCENT)")
                && before_header.contains(".px(px(18.))")
                && before_header.contains(".gap(px(10.))"),
            "列表标题必须用与顶部相同的图标尺寸/间距，并随 18px 列表边距一起对齐"
        );
        assert!(
            code.contains("online-install-chip")
                && code.contains("online_install_labels()")
                && code.contains("chip(label, current == value)")
                && !code.contains("btn-online-install-filter")
                && !code.contains("faint(format!(\"{} / {total}\", rows_data.len()))"),
            "模组列表右侧应是和本地页同款的横排安装状态标签，不再是下拉或 x/total 文本"
        );
        let title_at = code
            .find("title(\"模组列表\")")
            .expect("应有模组列表标题");
        let chip_at = code
            .find("online-install-chip")
            .expect("应有安装状态标签");
        assert!(
            !code[title_at..chip_at].contains("flex_1()"),
            "安装状态标签必须紧贴「模组列表」标题右侧，不能被占位撑到最右边"
        );
        assert!(
            !code.contains(".silk_filtered()")
                && code.contains("current = self.state.online_install_filter")
                && code.contains("this.state.online_install_filter = value"),
            "空洞在线列表应按当前安装状态筛选，标签点击直接写入筛选状态"
        );
        assert!(
            code.contains(".track_scroll(&scroll_bounds)")
                && code.contains("Scrollbar::new_with_bounds("),
            "在线列表滚动条必须按卡片几何定位，不能压住列表行"
        );
        let app = include_str!("../app.rs");
        let app = app.split("#[cfg(test)]").next().unwrap_or(app);
        let menu_start = app
            .find("} else if self.state.online_filter_open {")
            .expect("应有筛选下拉");
        let menu_end = app[menu_start..]
            .find("} else if self.state.online_sort_open {")
            .map(|offset| menu_start + offset)
            .unwrap_or(app.len());
        let menu = &app[menu_start..menu_end];
        assert!(
            !menu.contains("有更新") && !menu.contains("已安装"),
            "筛选下拉里不能再出现三项状态"
        );
        assert!(
            menu.contains("filter_checkbox(checked)")
                && menu.contains("online-filter-ban")
                && menu.contains("清除全部筛选")
                && menu.contains("Scrollbar::new(filter_scroll, filter_scrollbar_drag)"),
            "空洞骑士筛选弹窗必须和丝之歌同款：复选框、⊘ 排除、固定清除按钮、滚动条"
        );
        assert!(
            !app.contains("online_install_filter_open")
                && !app.contains("online-install-filter-menu")
                && !app.contains("online-install-filter-option"),
            "两个在线页的安装状态已改成横排标签，不能再保留下拉菜单"
        );
        let state = include_str!("../state.rs");
        let state = state.split("#[cfg(test)]").next().unwrap_or(state);
        assert!(
            !state.contains("OnlineFilter")
                && !state.contains("online_filter:")
                && !state.contains("pub online_tag:")
                && state.contains("pub online_included_tags:")
                && state.contains("pub online_excluded_tags:"),
            "状态里应彻底删除 OnlineFilter 和单标签，改为包含/排除双集合"
        );
    }

    #[test]
    fn hollow_online_detail_shows_inline_readme_and_silk_style_actions() {
        let src = include_str!("online.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let start = code
            .find("pub(crate) fn hollow_online_detail(")
            .expect("应有空洞骑士在线详情");
        let detail = &code[start..];
        for needle in [
            "self.ensure_hollow_online_readme(name.clone(), repository.clone(), cx)",
            "self.hollow_online_readmes.get(&name).cloned()",
            "crate::app::markdown_view(",
            "crate::theme::DETAIL_DRAWER_W - 56.0",
            "section_head(\"book\", \"说明（README）\")",
        ] {
            assert!(detail.contains(needle), "详情应自动加载并内嵌 README: {needle}");
        }
        let deps = detail.find(".child(deps_row)").expect("详情应保留依赖区");
        let integrations = detail
            .find(".child(integrations_row)")
            .expect("详情应保留联动区");
        let readme = detail
            .find("section_head(\"book\", \"说明（README）\")")
            .expect("详情应有 README 区");
        assert!(
            deps < integrations && integrations < readme,
            "依赖和联动必须放在简介后、README 前"
        );
        for needle in [
            "section_head(\"link\", \"依赖\")",
            "section_head(\"link\", \"联动\")",
            "crate::pages::silksong::clean_md(dep)",
            "crate::pages::silksong::clean_md(integration)",
        ] {
            assert!(
                detail.contains(needle),
                "空洞详情依赖/联动应与丝之歌同为分隔线 + 标题 + badge 芯片: {needle}"
            );
        }
        assert!(
            !detail.contains("btn-online-readme")
                && !detail.contains("open_mod_readme")
                && !detail.contains("\"README 文档\""),
            "README 不能再靠点击按钮弹窗"
        );
        for needle in [
            ".w_full()",
            "btn_icon(\"安装\", \"download\", Btn::Install)",
            "btn_icon(format!(\"更新到 v{update}\"), \"download\", Btn::Warning)",
            "btn_icon(\"已安装\", \"check\", Btn::Success)",
            ".id(\"online-detail-install\")",
            "btn_icon(\"在 GitHub 打开\", \"external\", Btn::Subtle)",
            ".id(\"online-detail-open\")",
            "crate::backend::launch::open_url_direct(&repo)",
            "id(\"hollow-detail-auto-translate\")",
            "总是打开一键翻译",
            "toggle_hollow_detail_auto_translate(cx)",
            "id(\"hollow-detail-translate\")",
            "toggle_hollow_detail_translate(",
        ] {
            assert!(detail.contains(needle), "详情按钮应复刻丝之歌整行样式: {needle}");
        }
    }

    #[test]
    fn hollow_integration_hover_keeps_text_readable() {
        let src = include_str!("online.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let start = code
            .find("let mut integrations = row()")
            .expect("应有联动标签渲染");
        let end = code
            .find("integrations_row = integrations_row")
            .expect("应能定位联动标签末尾");
        let block = &code[start..end];
        assert!(
            block.contains("ACCENT,") && block.contains("ACCENT_SOFT,"),
            "联动标签常态必须与依赖一致：蓝字 + 深蓝底"
        );
        assert!(
            block.contains(".hover(|s| s.bg(rgb(0x20345A)))"),
            "悬停只把底色提亮一档，保持蓝字清晰"
        );
        assert!(
            !block.contains(".hover(|s| s.bg(rgb(ACCENT_HOVER)))")
                && !block.contains(".text_color(rgb(BG))")
                && !block.contains("ACCENT_DEEP"),
            "不能再出现浅蓝底蓝字，也不能改常态文字颜色"
        );
    }
}
