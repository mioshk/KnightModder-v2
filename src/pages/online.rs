use gpui::{
    div, prelude::*, px, rgb, uniform_list, AnyElement, Context, FontWeight, IntoElement,
};

use crate::app::AppRoot;
use crate::pages::detail::DetailSections;
use crate::pages::local_common as common;
use crate::state::{format_size, DetailTarget};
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
                                // 行内动作：装 / 更新 / 自己的进度和暂停取消按钮。
                                // 按钮与「选中区」是兄弟节点（父子都挂 click 时
                                // gpui 的嵌套行为不可靠，实测常只有一层能收到事件）。
                                let action_id = ("online-row-action", index);
                                let action: AnyElement = if let Some(task) = task {
                                    let pause_key = name.clone();
                                    let cancel_key = name.clone();
                                    row()
                                        .gap(px(4.))
                                        .w(px(168.))
                                        .items_center()
                                        .child(
                                            col()
                                                .flex_1()
                                                .min_w(px(0.))
                                                .gap(px(2.))
                                                .child(
                                                    div()
                                                        .text_size(px(FS_XS))
                                                        .text_color(rgb(TEXT_MUTED))
                                                        .whitespace_nowrap()
                                                        .child(task.status_text()),
                                                )
                                                .child(progress_bar(task.percent())),
                                        )
                                        .child(
                                            btn(if task.paused { "继续" } else { "暂停" }, Btn::Subtle)
                                                .w(px(48.))
                                                .id(("online-pause", index))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.toggle_online_pause(pause_key.clone(), cx);
                                                })),
                                        )
                                        .child(
                                            btn("取消", Btn::Subtle)
                                                .w(px(48.))
                                                .id(("online-cancel", index))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.cancel_online(cancel_key.clone(), cx);
                                                })),
                                        )
                                        .into_any_element()
                                } else if update_to.is_some() {
                                    btn("更新", Btn::Subtle)
                                        .w(px(64.))
                                        .id(action_id)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.install_online(index, cx);
                                            cx.notify();
                                        }))
                                        .into_any_element()
                                } else if installed.is_some() {
                                    btn_disabled("已安装")
                                        .w(px(64.))
                                        .text_color(rgb(SUCCESS))
                                        .id(action_id)
                                        .into_any_element()
                                } else {
                                    btn("安装", Btn::Primary)
                                        .w(px(64.))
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
                                                .h_full()
                                                .gap(px(10.))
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
                                        .child(div().w(px(8.)).flex_shrink_0())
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
                                row().child(div().flex_1().min_w(px(0.)).child(self.online_search.clone())),
                            )
                            // 第二行：排序 / 筛选 / 刷新 / 数量（去掉一键翻译）。
                            .child(
                                row()
                                    .gap(px(8.))
                                    .items_center()
                                    .child(
                                        btn_icon(
                                            format!("排序：{}  ▾", self.state.online_sort.label()),
                                            "sliders",
                                            Btn::Subtle,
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
                                        btn_icon(
                                            if active_filters == 0 {
                                                "筛选  ▾".to_string()
                                            } else {
                                                format!("筛选 {}  ▾", active_filters)
                                            },
                                            "box",
                                            Btn::Subtle,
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
                                        btn_icon(
                                            if loading { "拉取中…" } else { "刷新数据" },
                                            "refresh",
                                            Btn::Subtle,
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
                                    .items_center()
                                    .child(icon("box", 17., ACCENT))
                                    .child(title("模组列表"))
                                    .child(div().flex_1())
                                    .child(faint(format!("{} / {total}", rows_data.len()))),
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

    /// 抽屉内容：依赖、联动与说明滚动，安装 / README 按钮固定底栏。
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

        let mut deps_row = col().gap(px(4.));
        if !item.dependencies.is_empty() {
            let mut list = col().gap(px(4.));
            for dep in &item.dependencies {
                let dep_color = if self.state.has_installed(dep) {
                    (SUCCESS, SUCCESS)
                } else if self
                    .state
                    .online
                    .mods
                    .iter()
                    .any(|m| crate::state::name_key(&m.name) == crate::state::name_key(dep))
                {
                    (TEXT_MUTED, TEXT_FAINT)
                } else {
                    (DANGER, DANGER)
                };
                list = list.child(
                    row()
                        .gap(px(6.))
                        .child(dot(dep_color.0))
                        .child(
                            div()
                                .text_size(px(FS_XS))
                                .text_color(rgb(dep_color.1))
                                .child(dep.clone()),
                        ),
                );
            }
            deps_row = deps_row
                .child(
                    div()
                        .text_size(px(FS_SM))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(TEXT))
                        .child("依赖"),
                )
                .child(list);
        }

        let mut integrations_row = col().gap(px(4.));
        if !item.integrations.is_empty() {
            let mut list = col().gap(px(4.));
            for (integration_index, integration) in item.integrations.iter().enumerate() {
                let integration_color = if self.state.has_installed(integration) {
                    (SUCCESS, SUCCESS)
                } else if self
                    .state
                    .online
                    .mods
                    .iter()
                    .any(|m| crate::state::name_key(&m.name) == crate::state::name_key(integration))
                {
                    (TEXT_MUTED, TEXT_FAINT)
                } else {
                    (DANGER, DANGER)
                };
                let target = integration.clone();
                list = list.child(
                    row()
                        .gap(px(6.))
                        .cursor_pointer()
                        .id(("integration", integration_index))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.online.query.clear();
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
                        }))
                        .child(dot(integration_color.0))
                        .child(
                            div()
                                .text_size(px(FS_XS))
                                .text_color(rgb(integration_color.1))
                                .child(integration.clone()),
                        ),
                );
            }
            integrations_row = integrations_row
                .child(
                    div()
                        .text_size(px(FS_SM))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(TEXT))
                        .child(format!("联动 Mod · {}", item.integrations.len())),
                )
                .child(list);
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
                                d.child(badge("已安装", SUCCESS, SUCCESS_SOFT))
                            })
                            .when(update_to.is_some(), |d| {
                                let update = update_to.clone().unwrap_or_default();
                                let text = crate::state::version_transition(
                                    installed.as_deref().unwrap_or(""),
                                    Some(&update),
                                );
                                d.child(badge(format!("待更新 {text}"), WARNING, WARNING_SOFT))
                            })
                            .child(badge(format!("大小 {size}"), TEAL, TEAL_SOFT)),
                    ),
            )
            .child(divider())
            .child(description_box(if summary.is_empty() {
                "这个 Mod 没有填写简介。".to_string()
            } else {
                summary
            }))
            .child(deps_row)
            .child(integrations_row);

        let actions = col()
            .w_full()
            .gap(px(8.))
            .child(if let Some(task) = task {
                let pause_key = item.name.clone();
                let cancel_key = item.name.clone();
                let pct = task.percent();
                let status = task.status_text();
                let paused = task.paused;
                col()
                    .gap(px(6.))
                    .child(progress_bar(pct))
                    .child(
                        row()
                            .gap(px(6.))
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(FS_XS))
                                    .text_color(rgb(TEXT_MUTED))
                                    .child(format!("{status} · {pct}%")),
                            )
                            .child(
                                btn(if paused { "继续" } else { "暂停" }, Btn::Subtle)
                                    .w(px(64.))
                                    .id("online-detail-pause")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_online_pause(pause_key.clone(), cx);
                                    })),
                            )
                            .child(
                                btn("取消", Btn::Subtle)
                                    .w(px(64.))
                                    .id("online-detail-cancel")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.cancel_online(cancel_key.clone(), cx);
                                    })),
                            ),
                    )
                    .into_any_element()
            } else if installed.is_some() && update_to.is_none() {
                div().into_any_element()
            } else if update_to.is_some() && can_install {
                btn_icon(
                    format!("更新到 v{}", update_to.clone().unwrap_or_default()),
                    "download",
                    Btn::Primary,
                )
                .w_full()
                .id("btn-online-install")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.install_online(selected_index, cx);
                    cx.notify();
                }))
                .into_any_element()
            } else if update_to.is_some() {
                btn_disabled_icon(install_disabled_hint, "download")
                    .w_full()
                    .into_any_element()
            } else {
                div().into_any_element()
            })
            .child(
                row()
                    .gap(px(6.))
                    .flex_wrap()
                    .when(!repository.is_empty(), |d| {
                        let repo = repository.clone();
                        let mod_name = name.clone();
                        d.child(
                            btn_icon("README 文档", "book", Btn::Subtle)
                                .id("btn-online-readme")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_mod_readme(mod_name.clone(), None, repo.clone(), cx);
                                })),
                        )
                    })
                    .when(!repository.is_empty(), |d| {
                        let repo = repository.clone();
                        d.child(
                            btn_icon("Mod 仓库", "github", Btn::Subtle)
                                .id("btn-online-repo")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Err(e) = crate::backend::launch::open_url(&repo) {
                                        this.state.log_error(e);
                                    }
                                    cx.notify();
                                })),
                        )
                    }),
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
        assert!(
            !code.contains("silk-list-translate")
                && !code.contains("toggle_silk_list_translate")
                && !code.contains("btn_icon(\"一键翻译\""),
            "空洞骑士在线页不应有一键翻译按钮"
        );
        assert!(
            !code.contains("OnlineFilter") && !code.contains("online_chips"),
            "空洞骑士在线页不应再有全部/已安装/待更新三项状态筛选"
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
            !menu.contains("待更新") && !menu.contains("已安装"),
            "筛选下拉里不能再出现三项状态"
        );
        assert!(
            menu.contains("filter_checkbox(checked)")
                && menu.contains("online-filter-ban")
                && menu.contains("清除全部筛选")
                && menu.contains("Scrollbar::new(filter_scroll, filter_scrollbar_drag)"),
            "空洞骑士筛选弹窗必须和丝之歌同款：复选框、⊘ 排除、固定清除按钮、滚动条"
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
}
