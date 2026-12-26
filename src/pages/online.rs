use gpui::{
    div, prelude::*, px, uniform_list, AnyElement, Context, FontWeight, IntoElement,
};

use crate::app::AppRoot;
use crate::backend::mods;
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
        let error = self.state.online.error.clone();
        let query = self.state.online.query.clone();

        let rows_data: Vec<(String, String, String, String, String, String)> = self
            .state
            .online_filtered()
            .into_iter()
            .map(|m| {
                let size = self
                    .state
                    .online
                    .sizes
                    .get(&m.name)
                    .copied()
                    .map(format_size)
                    .unwrap_or_else(|| "未知大小".to_string());
                (
                    m.display_label(),
                    m.name.clone(),
                    m.name_cn.clone(),
                    m.tags.clone(),
                    m.version.clone(),
                    size,
                )
            })
            .collect();

        // 707 个 Mod 全量建元素会拖慢滚动，这里用 gpui 的虚拟列表：
        // 只构建视口内的行，行高固定 52。
        let items: std::sync::Arc<Vec<(String, String, String, String, String, String)>> =
            std::sync::Arc::new(rows_data.clone());
        let row_source = items.clone();
        let online_scroll = self.online_scroll.clone();
        let base_scroll = online_scroll.0.borrow().base_handle.clone();
        let scroll_bounds = self.online_scroll_bounds.clone();
        let list = if items.is_empty() {
            div()
                .flex()
                .flex_col()
                .id("online-list")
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
            div()
                .flex()
                .flex_col()
                .id("online-list")
                .flex_1()
                .min_h(px(0.))
                .child(
                    uniform_list(
                        "online-rows",
                        items.len(),
                        cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                            let mut rows = Vec::with_capacity(range.len());
                            for index in range {
                                let Some((_display, name, name_cn, _tags, version, size)) =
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
                                let star_key = crate::state::AppState::hk_favorite_key(name);
                                let is_fav = this.state.is_favorite(&star_key);
                                let star_name = name.clone();
                                let outer_star: AnyElement = btn_row_star(is_fav)
                                    .id(("online-star", index))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let key =
                                            crate::state::AppState::hk_favorite_key(&star_name);
                                        let label = if this.state.is_favorite(&key) {
                                            "已取消收藏"
                                        } else {
                                            "已收藏"
                                        };
                                        match this.state.toggle_favorite(key) {
                                            Ok(_) => this.state.log_info(label),
                                            Err(e) => {
                                                this.state.log_error(format!("收藏失败：{e}"))
                                            }
                                        }
                                        cx.notify();
                                    }))
                                    .into_any_element();
                                // 行尾：状态胶囊 + 操作按钮，按下载 / 可更新 / 已安装 / 未安装切换。
                                let action_id = ("online-row-action", index);
                                let side: AnyElement = if let Some(task) = task {
                                    let pause_key = name.clone();
                                    let cancel_key = name.clone();
                                    let paused = task.paused;
                                    let (pos, total) =
                                        task.pill_position(this.state.online_task_position(&name));
                                    row()
                                        .gap(px(6.))
                                        .flex_shrink_0()
                                        .items_center()
                                        .child(status_download_pill(
                                            task.current_name(),
                                            pos,
                                            total,
                                            task.percent(),
                                        ))
                                        .child(
                                            btn_row_icon_only(if paused { "play" } else { "pause" })
                                                .id(("online-pause", index))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.toggle_online_pause(
                                                        pause_key.clone(),
                                                        cx,
                                                    );
                                                })),
                                        )
                                        .child(
                                            btn_row_icon_only("close")
                                                .id(("online-cancel", index))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.cancel_online(cancel_key.clone(), cx);
                                                })),
                                        )
                                        .child(
                                            btn_row_disabled("安装中", "download", true)
                                                .id(action_id),
                                        )
                                        .into_any_element()
                                } else if let Some(update) = update_to.clone() {
                                    let text = crate::state::version_transition(
                                        installed.as_deref().unwrap_or(""),
                                        Some(&update),
                                    );
                                    row()
                                        .gap(px(8.))
                                        .flex_shrink_0()
                                        .items_center()
                                        .child(status_dot_pill(
                                            format!("可更新 {text}"),
                                            Tone::Amber,
                                        ))
                                        .child(
                                            btn_row_icon("更新", "refresh", Btn::Warning)
                                                .id(action_id)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.install_online(index, cx);
                                                    cx.notify();
                                                })),
                                        )
                                        .into_any_element()
                                } else if let Some(installed_v) = installed.clone() {
                                    let _ = installed_v;
                                    row()
                                        .gap(px(8.))
                                        .flex_shrink_0()
                                        .items_center()
                                        .child(
                                            crate::widgets::btn_row_disabled(
                                                "已安装",
                                                "check",
                                                false,
                                            )
                                            .id(action_id),
                                        )
                                        .into_any_element()
                                } else {
                                    row()
                                        .gap(px(8.))
                                        .flex_shrink_0()
                                        .items_center()
                                        .child(
                                            btn_row_icon("安装", "download", Btn::Install)
                                                .id(action_id)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.install_online(index, cx);
                                                    cx.notify();
                                                })),
                                        )
                                        .into_any_element()
                                };
                                let pick_name = name.clone();
                                // 行与行之间留 6px 间隙（行卡片高 60 + 间隙 6 = 66）的独立圆角行卡片。
                                rows.push(
                                    col()
                                        .w_full()
                                        .h(px(66.))
                                        .flex_shrink_0()
                                        .pb(px(6.))
                                        .child(
                                            row()
                                                .id(("online-row", index))
                                                .relative()
                                                .w_full()
                                                .h(px(60.))
                                                .px(px(10.))
                                                .gap(px(10.))
                                                .rounded(px(8.))
                                                .border_1()
                                                .border_color(rgb(BORDER))
                                                .bg(rgb(PANEL))
                                        .when(selected, |d| {
                                            d.bg(rgb(ACCENT_SOFT)).border_color(rgb(ACCENT))
                                        })
                                        .when(!selected, |d| {
                                            d.hover(|s| {
                                                s.bg(rgb(PANEL_HOVER)).border_color(rgb(BORDER_STRONG))
                                            })
                                        })
                                        .child(outer_star)
                                        .child(
                                            row()
                                                .id(("online-row-pick", index))
                                                .flex_1()
                                                .min_w(px(0.))
                                                .h_full()
                                                .gap(px(10.))
                                                .items_center()
                                                .overflow_hidden()
                                                .cursor_pointer()
                                                .child(
                                                    col()
                                                        .flex_1()
                                                        .min_w(px(0.))
                                                        .gap(px(4.))
                                                        .child(
                                                            row()
                                                                .gap(px(7.))
                                                                .min_w(px(0.))
                                                                .items_center()
                                                                .child(
                                                                    div()
                                                                        .min_w(px(0.))
                                                                        .text_size(px(13.))
                                                                        .font_weight(
                                                                            FontWeight::SEMIBOLD,
                                                                        )
                                                                        .text_color(rgb(TEXT))
                                                                        .overflow_hidden()
                                                                        .whitespace_nowrap()
                                                                        .text_ellipsis()
                                                                        .child(name.clone()),
                                                                )
                                                                .when(!cn.is_empty(), |r| {
                                                                    r.child(
                                                                        div()
                                                                            .flex_shrink_0()
                                                                            .text_size(px(11.5))
                                                                            .text_color(rgb(
                                                                                TEXT_FAINT,
                                                                            ))
                                                                            .whitespace_nowrap()
                                                                            .child(cn.to_string()),
                                                                    )
                                                                }),
                                                        )
                                                        .child({
                                                            let mut badge_row = row()
                                                                .gap(px(5.))
                                                                .flex_nowrap()
                                                                .overflow_hidden();
                                                            if !version.trim().is_empty() {
                                                                badge_row = badge_row
                                                                    .child(meta_version(format!(
                                                                        "v{version}"
                                                                    )))
                                                                    .child(meta_sep());
                                                            }
                                                            badge_row.child(meta_size(size.clone()))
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
                                                        DetailTarget::HollowOnline(
                                                            pick_name.clone(),
                                                        ),
                                                    );
                                                    cx.notify();
                                                })),
                                        )
                                        .child(side),
                                        )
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
                            )
                            // 第二行：排序 / 筛选 / 刷新 / 数量（去掉一键翻译）。
                            .child(
                                row()
                                    .gap(px(8.))
                                    .items_center()
                                    .child(
                                        btn_sort_small(self.state.online_sort.label())
                                            .id("btn-online-sort")
                                            .on_click(cx.listener(
                                                |this, event: &gpui::ClickEvent, _, cx| {
                                                    let pos = event.position();
                                                    this.state.dropdown_origin =
                                                        Some(gpui::point(
                                                            pos.x - px(88.),
                                                            pos.y + px(20.),
                                                        ));
                                                    this.state.online_sort_open =
                                                        !this.state.online_sort_open;
                                                    this.state.local_sort_open = false;
                                                    this.state.online_filter_open = false;
                                                    cx.notify();
                                                },
                                            )),
                                    )
                                    .child({
                                        let mut filter_btn = btn_toolbar_icon("筛选", "box")
                                            .id("btn-online-filter");
                                        if active_filters > 0 {
                                            filter_btn = filter_btn.child(
                                                toolbar_count_pill(active_filters),
                                            );
                                        }
                                        filter_btn.on_click(cx.listener(
                                            |this, event: &gpui::ClickEvent, _, cx| {
                                                let pos = event.position();
                                                this.state.dropdown_origin = Some(gpui::point(
                                                    pos.x - px(120.),
                                                    pos.y + px(20.),
                                                ));
                                                this.state.online_filter_open =
                                                    !this.state.online_filter_open;
                                                this.state.local_sort_open = false;
                                                this.state.online_sort_open = false;
                                                cx.notify();
                                            },
                                        ))
                                    })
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
                                    .child(div().flex_1())
                                    .child(faint(if loading {
                                        format!("{total} · 拉取中…")
                                    } else {
                                        format!("共 {total} 个")
                                    })),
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
                                    .flex_nowrap()
                                    .items_center()
                                    .child(icon("box", 17., ACCENT))
                                    .child(title("模组列表"))
                                    // 与本地模组页一致：安装状态横排标签紧跟在标题右侧。
                                    .child(div().min_w(px(0.)).flex_shrink().overflow_hidden().child({
                                        let labels = self.state.online_install_labels();
                                        let counts = self.state.online_install_counts();
                                        let current = self.state.online_install_filter;
                                        let mut chips = row().gap(px(6.));
                                        for (index, (value, label)) in OnlineInstallFilter::ALL
                                            .iter()
                                            .zip(labels)
                                            .enumerate()
                                        {
                                            let value = *value;
                                            let text = label
                                                .split(' ')
                                                .next()
                                                .unwrap_or(label.as_str())
                                                .to_string();
                                            let dot = match value {
                                                OnlineInstallFilter::All => None,
                                                OnlineInstallFilter::Installed => {
                                                    Some(Tone::Green)
                                                }
                                                OnlineInstallFilter::NotInstalled => {
                                                    Some(Tone::Neutral)
                                                }
                                                OnlineInstallFilter::Outdated => {
                                                    Some(Tone::Amber)
                                                }
                                            };
                                            chips = chips.child(
                                                filter_chip(
                                                    &text,
                                                    counts[index],
                                                    current == value,
                                                    dot,
                                                )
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
                                    })),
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
                            ),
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
                rail: div().into_any_element(),
                translate: div().into_any_element(),
                note_entry: div().into_any_element(),
            };
        };
        let name = item.name.clone();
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

        let mut header_tags = row().gap(px(5.)).flex_wrap();
        for value in item.tags.split(';') {
            let value = value.trim();
            if !value.is_empty() {
                header_tags = header_tags.child(category_tag(value.to_string()));
            }
        }
        header_tags = header_tags
            .child(tag_version(if version.is_empty() {
                "版本未知".to_string()
            } else {
                format!("v{version}")
            }))
            .child(tag_size(size.clone()));

        let mut status_row = row().gap(px(5.)).flex_wrap();
        if let Some(task) = task.as_ref() {
            let (pos, total) = task.pill_position(self.state.online_task_position(&name));
            status_row = status_row.child(status_download_pill(
                task.current_name(),
                pos,
                total,
                task.percent(),
            ));
        } else if let Some(update) = update_to.clone() {
            let text = crate::state::version_transition(
                installed.as_deref().unwrap_or(""),
                Some(&update),
            );
            status_row = status_row.child(status_dot_pill(format!("可更新 {text}"), Tone::Amber));
            if let Some(installed_v) = installed.clone() {
                let label = if installed_v.trim().is_empty() {
                    "已安装".to_string()
                } else {
                    format!("已安装 v{installed_v}")
                };
                status_row = status_row.child(status_check_pill(label));
            }
        } else if let Some(installed_v) = installed.clone() {
            let label = if installed_v.trim().is_empty() {
                "已安装".to_string()
            } else {
                format!("已安装 v{installed_v}")
            };
            status_row = status_row.child(status_check_pill(label));
        }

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
                    .child(header_tags),
            )
            .child(divider())
            .child(status_row)
            .child(divider())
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
        let hovered = self.detail_rail_hover;
        let translate_hovered = self.detail_translate_open();
        let mut rail = row().gap(px(6.)).items_center();
        if let Some(task) = task {
            let pause_key = item.name.clone();
            let cancel_key = item.name.clone();
            let paused = task.paused;
            rail = rail
                .child(
                    common::detail_rail_button(
                        cx,
                        hovered,
                        "online-detail-pause",
                        if paused { "继续下载" } else { "暂停下载" },
                        if paused { "play" } else { "pause" },
                        RailKind::Normal,
                        false,
                        false,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_online_pause(pause_key.clone(), cx);
                    })),
                )
                .child(
                    common::detail_rail_button(
                        cx,
                        hovered,
                        "online-detail-cancel",
                        "取消下载",
                        "close",
                        RailKind::Danger,
                        false,
                        false,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.cancel_online(cancel_key.clone(), cx);
                    })),
                );
        } else {
            let github_btn = if repository.trim().is_empty() {
                common::detail_rail_button(
                    cx,
                    hovered,
                    "online-detail-open",
                    "GitHub",
                    "github",
                    RailKind::Normal,
                    true,
                    false,
                )
                .opacity(0.55)
            } else {
                let repo = repository.clone();
                common::detail_rail_button(
                    cx,
                    hovered,
                    "online-detail-open",
                    "GitHub",
                    "github",
                    RailKind::Normal,
                    true,
                    false,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Err(e) = crate::backend::launch::open_url_direct(&repo) {
                        this.state.log_error(e);
                    }
                    cx.notify();
                }))
            };
            rail = rail.child(github_btn);
        }
        let translate = common::detail_translate_rail(
            cx,
            common::TranslateRailState {
                hovered: translate_hovered,
                translating: readme_translating,
                showing_translated: showing_readme_translated,
                auto: auto_translate,
                pos: self.detail_translate_pos.unwrap_or_else(|| {
                    common::default_translate_pos(self.detail_viewport_h)
                }),
            },
            move |this, cx| {
                this.toggle_hollow_detail_translate(
                    translate_name.clone(),
                    translate_body.clone(),
                    cx,
                );
            },
            |this, cx| {
                this.toggle_hollow_detail_auto_translate(cx);
            },
        );

        DetailSections {
            body: body.into_any_element(),
            rail: rail.into_any_element(),
            translate,
            note_entry: div().into_any_element(),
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
            .find("let side: AnyElement = if let Some(task) = task")
            .expect("应有下载态操作区");
        let end = code[start..]
            .find("} else if let Some(update) = update_to.clone()")
            .map(|offset| start + offset)
            .unwrap_or(code.len());
        let block = &code[start..end];
        let progress = block
            .find("status_download_pill(")
            .expect("下载态应有进度状态胶囊");
        let pause = block.find("if paused").expect("下载态应有暂停按钮");
        let cancel = block
            .find("btn_row_icon_only(\"close\")")
            .expect("下载态应有取消按钮");
        let installing = block
            .find("btn_row_disabled(\"安装中\", \"download\", true)")
            .expect("最右按钮应改为安装中");
        assert!(
            progress < pause && pause < cancel && cancel < installing,
            "下载态应为 进度胶囊 → 暂停 → 取消 → 安装中"
        );
        let row_at = code.find(".id((\"online-row\", index))").unwrap();
        let row = &code[row_at..row_at + 4500];
        assert!(
            row.contains(".child(outer_star)")
                && row.find(".child(outer_star)").unwrap()
                    < row.find(".child(side)").unwrap_or(row.len()),
            "收藏星标固定在行首，行尾为状态 + 操作"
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
        let install_at = after.find(".child(side)").expect("星标后应有行尾操作区");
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
                && code.contains("btn_sort_small(")
                && code.contains("filter_chip("),
            "工具栏应与丝之歌同款：搜索独占一行，第二行排序 / 筛选 / 刷新 / 数量"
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
            code.contains("btn_toolbar_icon(")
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
                && code.contains("filter_chip(")
                && !code.contains("btn-online-install-filter")
                && !code.contains("faint(format!(\"{} / {total}\", rows_data.len()))"),
            "模组列表应是和本地页同款的筛选胶囊，不再是下拉或 x/total 文本"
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
        for banned in [
            "online-detail-install",
            "online-detail-folder",
            "online-detail-config",
            "note_entry_button",
            "更新到 v",
            "RailKind::Amber",
            "RailKind::Blue",
            "\"安装\"",
        ] {
            assert!(
                !detail.contains(banned),
                "详情底部操作栏不再放安装/更新按钮（只在模组列表页）: {banned}"
            );
        }
        for needle in [
            ".w_full()",
            "common::detail_rail_button(",
            "\"online-detail-open\"",
            "\"github\"",
            "crate::backend::launch::open_url_direct(&repo)",
            "common::detail_translate_rail(",
            "toggle_hollow_detail_auto_translate(cx)",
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
