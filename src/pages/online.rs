use gpui::{
    div, prelude::*, px, rgb, uniform_list, Context, FontWeight, IntoElement,
};

use crate::app::AppRoot;
use crate::state::OnlineFilter;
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
        let list = if items.is_empty() {
            card()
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
                                let Some((display, name, name_cn, tags)) =
                                    row_source.get(index)
                                else {
                                    continue;
                                };
                                let cn = if name_cn.is_empty() || name_cn == name {
                                    ""
                                } else {
                                    name_cn.as_str()
                                };
                                let selected = this.state.online.selected == index;
                                let installing =
                                    this.state.online.installing.as_deref() == Some(display.as_str());
                                let installed = this.state.installed_version(name);
                                let update_to = this.state.online_update_for(name);
                                let pct = this
                                    .state
                                    .online
                                    .progress
                                    .map(|(done, total)| {
                                        if total > 0 {
                                            (done as f64 / total as f64 * 100.0).round() as u32
                                        } else {
                                            0
                                        }
                                    })
                                    .unwrap_or(0);
                                // 行内动作：装 / 更新 / 进度，和详情卡按钮同一套逻辑。
                                // 三个分支都返回 Stateful<Div>、共用同一个 id，重渲染时
                                // 状态连续；按钮与「选中区」是兄弟节点（父子都挂 click 时
                                // gpui 的嵌套行为不可靠，实测常只有一层能收到事件）。
                                let action_id = ("online-row-action", index);
                                let action = if installing {
                                    btn_disabled(if pct > 0 {
                                        format!("{pct}%")
                                    } else {
                                        "安装中".to_string()
                                    })
                                    .w(px(64.))
                                    .id(action_id)
                                } else if update_to.is_some() {
                                    btn("更新", Btn::Subtle)
                                        .w(px(64.))
                                        .id(action_id)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.install_online(index, cx);
                                            cx.notify();
                                        }))
                                } else if installed.is_some() {
                                    btn_disabled("已安装")
                                        .w(px(64.))
                                        .text_color(rgb(SUCCESS))
                                        .id(action_id)
                                } else {
                                    btn("安装", Btn::Primary)
                                        .w(px(64.))
                                        .id(action_id)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.install_online(index, cx);
                                            cx.notify();
                                        }))
                                };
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
                                                    this.state.online.selected = index;
                                                    cx.notify();
                                                })),
                                        )
                                        .child(div().w(px(8.)).flex_shrink_0())
                                        .child(div().w(px(64.)).flex_shrink_0().child(action))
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

        // 详情
        let detail = self.state.selected_online().cloned();
        let selected_index = self.state.online.selected;
        let mut detail_card = card()
            .w(px(DETAIL_W))
            .flex_shrink_0()
            .min_h(px(0.))
            .id("detail-card")
            .overflow_y_scroll()
            .p(px(16.))
            .gap(px(10.));
        if let Some(item) = &detail {
            let title_text = item.name.clone();
            let readme_name = item.name.clone();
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
            let installing = self
                .state
                .online
                .installing
                .as_deref()
                .map(|s| s == item.display_label())
                .unwrap_or(false);
            let progress = self.state.online.progress;
            let can_install =
                self.state.version.ok && !self.state.game_path.is_empty();
            let install_disabled_hint = if !self.state.version.ok {
                "版本不符，无法更新"
            } else {
                "先选择游戏目录"
            };

            // 依赖只显示 Mod 名，用颜色区分：本地已装（绿）/ 目录内（灰）/ 目录缺失（红）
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

            // 联动 Mod（XML <Integrations>）：和依赖一样一行一个，点一下切到详情。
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
                                match this.state.online_index_of(&target) {
                                    Some(index) => this.state.online.selected = index,
                                    None => this.state.log_info(format!(
                                        "联动 Mod「{target}」不在当前目录中"
                                    )),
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

            detail_card = detail_card
                .child(
                    col()
                        .w_full()
                        .min_w(px(0.))
                        .gap(px(4.))
                        .child(
                            div()
                                .w_full()
                                .whitespace_nowrap()
                                .text_size(px(FS_LG))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(TEXT))
                                .child(title_text),
                        )
                        .child(
                            div()
                                .w_full()
                                .whitespace_nowrap()
                                .text_size(px(FS_XS))
                                .text_color(rgb(TEXT_FAINT))
                                .child(cn_name),
                        )
                        .child(
                            row()
                                .gap(px(5.))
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
                                }),
                        ),
                )
                .child(divider())
                .child(description_box(if summary.is_empty() {
                    "这个 Mod 没有填写简介。".to_string()
                } else {
                    summary
                }))
                .child(deps_row)
                .child(integrations_row)
                .child(div().flex_1())
                // 详情卡只保留更新入口；未安装的 Mod 从列表行安装
                .child(if installing {
                    let pct = progress
                        .map(|(done, total)| {
                            if total > 0 {
                                (done as f64 / total as f64 * 100.0).round() as u32
                            } else {
                                0
                            }
                        })
                        .unwrap_or(0);
                    let stage = if self.state.online.stage.is_empty() {
                        "安装中".to_string()
                    } else {
                        self.state.online.stage.clone()
                    };
                    col()
                        .gap(px(6.))
                        .child(progress_bar(pct))
                        .child(
                            div()
                                .text_size(px(FS_XS))
                                .text_color(rgb(TEXT_MUTED))
                                .child(format!("{stage} · {pct}%")),
                        )
                        .into_any_element()
                } else if installed.is_some() && update_to.is_none() {
                    // 已装同版本：不用再给「重新安装」按钮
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
                    // 未安装：详情卡不再显示「安装到本地」
                    div().into_any_element()
                })
                .child(
                    row()
                        .gap(px(6.))
                        .flex_wrap()
                        .child(if repository.is_empty() {
                            div().into_any_element()
                        } else {
                            let repo = repository.clone();
                            let name = readme_name.clone();
                            btn_icon("README 文档", "book", Btn::Subtle)
                                .id("btn-online-readme")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_mod_readme(name.clone(), None, repo.clone(), cx);
                                }))
                                .into_any_element()
                        })
                        .child(if repository.is_empty() {
                            div().into_any_element()
                        } else {
                            let repo = repository.clone();
                            btn_icon("Mod 仓库", "github", Btn::Subtle)
                                .id("btn-online-repo")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Err(e) = crate::backend::launch::open_url(&repo) {
                                        this.state.log_error(e);
                                    }
                                    cx.notify();
                                }))
                                .into_any_element()
                        }),
                );
        } else {
            detail_card = detail_card.child(
                col()
                    .gap(px(6.))
                    .p(px(6.))
                    .child(title("选择一个 Mod"))
                    .child(muted("在左侧列表中点选，查看简介、依赖与下载入口。")),
            );
        }

        let installed_count = self
            .state
            .online
            .mods
            .iter()
            .filter(|m| self.state.has_installed(&m.name))
            .count();
        let update_count = self
            .state
            .online
            .mods
            .iter()
            .filter(|m| self.state.online_update_for(&m.name).is_some())
            .count();
        let mut online_chips = row().gap(px(2.));
        for (value, count) in [
            (OnlineFilter::All, total),
            (OnlineFilter::Installed, installed_count),
            (OnlineFilter::Update, update_count),
        ] {
            let label = format!("{} {count}", value.label());
            online_chips = online_chips.child(
                chip(label, self.state.online_filter == value)
                    .id(("online-chip", value as usize))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.online_filter = value;
                        this.state.online.selected = 0;
                        cx.notify();
                    })),
            );
        }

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
                    .gap(px(12.))
                    .p(px(20.))
                    .flex_1()
                    .min_h(px(0.))
                    .child(
                        row()
                            .gap(px(8.))
                            .child(div().flex_1().child(self.online_search.clone()))
                            .child(if loading {
                                btn_disabled("刷新中…")
                                    .id("btn-online-refresh")
                                    .into_any_element()
                            } else {
                                btn("刷新列表", Btn::Subtle)
                                    .id("btn-online-refresh")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.fetch_online(cx);
                                        cx.notify();
                                    }))
                                    .into_any_element()
                            }),
                    )
                    .child(
                        row()
                            .gap(px(8.))
                            .child(online_chips)
                            .child(div().flex_1())
                            .child(
                                btn_icon(
                                    format!(
                                        "标签：{}  ▾",
                                        self.state.online_tag.as_deref().unwrap_or("全部")
                                    ),
                                    "pin",
                                    Btn::Subtle,
                                )
                                .id("btn-online-tag")
                                .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                                    let pos = event.position();
                                    this.state.dropdown_origin = Some(gpui::point(
                                        pos.x - px(100.),
                                        pos.y + px(20.),
                                    ));
                                    this.state.online_tag_open = !this.state.online_tag_open;
                                    this.state.local_sort_open = false;
                                    this.state.online_sort_open = false;
                                    cx.notify();
                                })),
                            )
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
                                    this.state.online_tag_open = false;
                                    cx.notify();
                                })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(LIST_GAP))
                            .flex_1()
                            .min_h(px(0.))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .min_h(px(0.))
                                    .child(list)
                                    .child(Scrollbar::new(
                                        base_scroll,
                                        self.online_scrollbar_drag.clone(),
                                    )),
                            )
                            .child(detail_card),
                    )
                    .when(!error.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(FS_XS))
                                .text_color(rgb(DANGER))
                                .child(format!("拉取失败：{error}")),
                        )
                    })
                    .child(row().child(faint(status_text))),
            )
    }
}
