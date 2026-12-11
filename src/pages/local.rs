//! 本地模组：左侧列表 + 右侧详情。
//!
//! 详情卡是这个页面的主入口——打开 Mod 文件夹、改配置文件、看 README、启停、
//! 删除都放在这里，列表行只负责「选中」和「有更新时一键更新」。

use std::sync::Arc;

use gpui::{
    div, prelude::*, px, rgb, AnyElement, Context, FontWeight, IntoElement, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Window,
};

use crate::app::AppRoot;
use crate::backend::{mods, paths};
use crate::pages::detail::DetailSections;
use crate::pages::local_common as common;
use crate::state::{DetailTarget, Dialog, DialogAction, Filter, Page};
use crate::theme::*;
use crate::widgets::*;

impl AppRoot {
    pub(crate) fn local_view(
        &mut self,
        page_width: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        // 窄窗口改成上下两栏，宽窗口才并排；详情卡宽度按比例伸缩并设上下限。
        let compact = page_width < 720.;
        let pad = if compact { px(12.) } else { px(20.) };
        let has_path = !self.state.game_path.is_empty();
        let mods_dir = if has_path {
            paths::mods_dir(std::path::Path::new(&self.state.game_path))
        } else {
            Default::default()
        };
        let mods_dir_exists = mods_dir.is_dir();

        let filter = self.state.local_filter;
        let total = self.state.local_mods.len();
        let enabled = self.state.local_mods.iter().filter(|m| m.enabled).count();

        let mut chips = row().gap(px(2.));
        let labels = common::filter_labels(total, enabled);
        for (value, label) in [
            (Filter::All, labels[0].clone()),
            (Filter::Enabled, labels[1].clone()),
            (Filter::Disabled, labels[2].clone()),
        ] {
            chips = chips.child(
                chip(label, filter == value)
                    .id(("chip", value as usize))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.local_filter = value;
                        cx.notify();
                    })),
            );
        }

        // 先算出要显示哪些行，避免边遍历边借 self.state
        let visible: Vec<(String, String, bool, String, bool, mods::ModSource)> = self
            .state
            .local_filtered()
            .into_iter()
            .map(|m| {
                (
                    m.name.clone(),
                    self.state.local_cn_name(&m.name),
                    m.enabled,
                    m.version.clone(),
                    m.is_dir,
                    m.source,
                )
            })
            .collect();
        // 目录里已拉过时，逐行标出「在线有更新」
        let updates: Vec<Option<String>> = visible
            .iter()
            .map(|(name, _, _, _, _, _)| self.state.online_update_for(name))
            .collect();
        let visible_names: Vec<String> = visible
            .iter()
            .map(|(name, _, _, _, _, _)| name.clone())
            .collect();

        let local_scroll = self.local_scroll.clone();
        let local_scroll_bounds = self.local_scroll_bounds.clone();
        let mut row_elements: Vec<AnyElement> = Vec::new();
        if visible.is_empty() {
            row_elements.push(
                common::empty_list(if !has_path {
                    "还没有选择游戏路径"
                } else if !mods_dir_exists {
                    "Mods目录还不存在，请到在线模组页安装第一个 Mod"
                } else if total == 0 {
                    "Mods目录是空的，请到在线模组页挑选你想要安装的mod"
                } else {
                    "没有符合条件的 Mod"
                })
                .into_any_element(),
            );
        }

        for (index, ((name, cn, is_enabled, version, _is_dir, source), update_to)) in
            visible.into_iter().zip(updates).enumerate()
        {
            let is_selected = self
                .state
                .is_detail_target(&DetailTarget::HollowLocal(name.clone()))
                || self.state.local_selected.iter().any(|v| v == &name);
            let id = common::mod_element_id(&name);
            let names_for_click = visible_names.clone();
            let names_for_drag = visible_names.clone();
            let name_for_right = name.clone();
            let name_for_update = name.clone();
            let name_for_detail = name.clone();

            let mut badges: Vec<AnyElement> = Vec::new();
            if let Some(update) = update_to.clone() {
                let text = crate::state::version_transition(&version, Some(&update));
                badges.push(
                    badge(format!("待更新 {text}"), WARNING, WARNING_SOFT).into_any_element(),
                );
            }
            badges.push(common::source_badge(source));
            let trailing = update_to.clone().map(|_| {
                let name_for_update = name_for_update.clone();
                common::row_update_button("update", index).on_click(cx.listener(
                    move |this, _, _, cx| {
                        match this.state.online_index_of(&name_for_update) {
                            Some(idx) => {
                                this.state.online.query.clear();
                                this.state.close_dropdowns();
                                this.state.close_detail();
                                this.state.page = Page::Online;
                                this.state.online.selected = idx;
                                this.install_online(idx, cx);
                            }
                            None => this.state.show_error(
                                "在线目录里没有这个 Mod",
                                format!(
                                    "「{name_for_update}」不在当前在线目录中，\
                                     可能已下架。可以到「在线模组」搜索，\
                                     或手动下载后从「安装 Mod 文件」导入。"
                                ),
                            ),
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            });

            row_elements.push(common::local_row(
                common::LocalRowContent {
                    id: ("mod-row", id),
                    pick_id: ("mod-pick", id),
                    selected: is_selected,
                    enabled: is_enabled,
                    leading: None,
                    primary: name.clone(),
                    secondary: cn.clone(),
                    badges,
                    trailing,
                },
                common::LocalRowCallbacks {
                    left_down: Arc::new(
                        move |this: &mut AppRoot,
                              event: &MouseDownEvent,
                              _window: &mut Window,
                              cx: &mut Context<AppRoot>| {
                            let multi = event.modifiers.control
                                || event.modifiers.shift
                                || this.state.multi_select_mode;
                            this.state.local_dragging = true;
                            apply_local_selection(
                                &mut this.state,
                                &names_for_click,
                                index,
                                multi && !event.modifiers.shift,
                                event.modifiers.shift,
                                false,
                            );
                            if multi {
                                this.state.close_detail();
                            } else {
                                let target = DetailTarget::HollowLocal(name_for_detail.clone());
                                let closing =
                                    this.state.detail_target.as_ref() == Some(&target);
                                this.state.toggle_detail(target);
                                if closing {
                                    this.state.local_selected.clear();
                                    this.state.local_anchor = None;
                                    this.state.selected_local = None;
                                }
                            }
                            cx.notify();
                        },
                    ),
                    mouse_move: Arc::new(
                        move |this: &mut AppRoot,
                              event: &MouseMoveEvent,
                              _window: &mut Window,
                              cx: &mut Context<AppRoot>| {
                            if event.pressed_button == Some(gpui::MouseButton::Left)
                                && this.state.local_dragging
                            {
                                this.state.close_detail();
                                apply_local_selection(
                                    &mut this.state,
                                    &names_for_drag,
                                    index,
                                    false,
                                    false,
                                    true,
                                );
                                cx.notify();
                            }
                        },
                    ),
                    left_up: Arc::new(
                        move |this: &mut AppRoot,
                              _event: &MouseUpEvent,
                              _window: &mut Window,
                              cx: &mut Context<AppRoot>| {
                            this.state.local_dragging = false;
                            cx.notify();
                        },
                    ),
                    right_down: Arc::new(
                        move |this: &mut AppRoot,
                              _event: &MouseDownEvent,
                              _window: &mut Window,
                              cx: &mut Context<AppRoot>| {
                            if !this.state.local_selected.contains(&name_for_right) {
                                this.state.local_selected = vec![name_for_right.clone()];
                                this.state.local_anchor = None;
                            }
                            this.state.selected_local = Some(name_for_right.clone());
                            let path = this.state.game_path.clone();
                            let enabled_now = this
                                .state
                                .local_mods
                                .iter()
                                .find(|m| m.name == name_for_right)
                                .map(|m| m.enabled)
                                .unwrap_or(is_enabled);
                            match mods::set_enabled(&path, &name_for_right, !enabled_now) {
                                Ok(()) => {
                                    if enabled_now {
                                        this.state.log_success(format!(
                                            "已快速停用：{name_for_right}"
                                        ));
                                    } else {
                                        this.state.log_success(format!(
                                            "已快速启用：{name_for_right}"
                                        ));
                                    }
                                    this.state.refresh_mods();
                                }
                                Err(e) => this.state.show_error("操作失败", e),
                            }
                            cx.notify();
                        },
                    ),
                },
                cx,
            ));
        }
        let rows = common::local_rows(None, row_elements);
        let list_pane = col()
            .flex_1()
            .h_full()
            .min_w(px(0.))
            .min_h(px(0.))
            .child(
                div()
                    .id("local-list-pane")
                    .track_scroll(&local_scroll_bounds)
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_w(px(0.))
                    .min_h(px(0.))
                    .pr(px(SCROLL_GUTTER))
                    .child(
                        card()
                            .p(px(6.))
                            .flex_1()
                            .min_w(px(0.))
                            .min_h(px(0.))
                            .id("local-list-scroll")
                            .overflow_y_scroll()
                            .track_scroll(&local_scroll)
                            .child(rows),
                    )
                    .child(Scrollbar::new_with_bounds(
                        local_scroll,
                        local_scroll_bounds,
                        self.local_scrollbar_drag.clone(),
                    )),
            );
        let main = list_pane;

        let content = col()
            .gap(px(12.))
            .p(pad)
            .flex_1()
            .min_h(px(0.))
            .child(
                row()
                    .gap(px(8.))
                    .flex_wrap()
                    .items_center()
                    .flex_shrink_0()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(180.))
                            .child(self.local_search.clone()),
                    )
                    .child(
                        common::install_files_button("btn-install-mod").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.pick_mod_files(cx);
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        common::mod_dir_button("btn-open-mods").on_click(cx.listener(
                            |this, _, _, cx| {
                                if this.state.game_path.is_empty() {
                                    this.state.show_error("未选择游戏路径", "请先到首页选择游戏目录。");
                                } else {
                                    let dir = paths::mods_dir(std::path::Path::new(&this.state.game_path));
                                    if dir.is_dir() {
                                        this.open_in_shell(Some(dir), "模组目录");
                                    } else {
                                        this.state.show_error(
                                            "模组目录不存在",
                                            format!(
                                                "{} 不存在，请先到在线模组页安装一个 Mod，目录会自动创建。",
                                                dir.display()
                                            ),
                                        );
                                    }
                                }
                                cx.notify();
                            },
                        )),
                    ),
            )
            .child(
                row()
                    .gap(px(8.))
                    .flex_wrap()
                    .items_center()
                    .flex_shrink_0()
                    .child(
                        common::multi_select_checkbox(
                            self.state.multi_select_mode,
                            "btn-local-multi-select",
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            let enabled = !this.state.multi_select_mode;
                            this.state.set_multi_select_mode(enabled);
                            cx.notify();
                        })),
                    )
                    .child(chips)
                    .child(div().flex_1())
                    .child(
                        common::sort_button(
                            common::sort_label(self.state.local_sort.label()),
                            "btn-local-sort",
                        )
                        .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                            let was_open = this.state.local_sort_open;
                            this.state.close_dropdowns();
                            let pos = event.position();
                            this.state.dropdown_origin =
                                Some(gpui::point(pos.x - px(88.), pos.y + px(20.)));
                            this.state.local_sort_open = !was_open;
                            cx.notify();
                        })),
                    ),
            )
            .child(main);

        // 底栏在选中本地模组时出现：单选放单项操作，多选放批量操作。
        let selected = self.state.local_selected.clone();
        let has_selection = !selected.is_empty();
        let single_name = if selected.len() == 1 {
            selected.first().cloned()
        } else {
            None
        };
        let mut bottom_bar = common::bottom_bar(pad, compact);
        if let Some(name) = single_name {
            let is_enabled = self
                .state
                .local_mods
                .iter()
                .find(|m| m.name == name)
                .map(|m| m.enabled)
                .unwrap_or(false);
            let name_for_toggle = name.clone();
            let name_for_delete = name;
            bottom_bar = bottom_bar
                .child(
                    common::toggle_button(is_enabled, "btn-local-toggle").on_click(
                        cx.listener(move |this, _, _, cx| {
                            let path = this.state.game_path.clone();
                            let enabled_now = this
                                .state
                                .local_mods
                                .iter()
                                .find(|m| m.name == name_for_toggle)
                                .map(|m| m.enabled)
                                .unwrap_or(is_enabled);
                            let target = !enabled_now;
                            match mods::set_enabled(&path, &name_for_toggle, target) {
                                Ok(()) => {
                                    if enabled_now {
                                        this.state
                                            .log_success(format!("已停用：{name_for_toggle}"));
                                    } else {
                                        this.state
                                            .log_success(format!("已启用：{name_for_toggle}"));
                                    }
                                    this.state.refresh_mods();
                                }
                                Err(e) => this.state.show_error("操作失败", e),
                            }
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    common::delete_button("btn-local-remove").on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.state.dialog = Some(Dialog {
                                id: this.state.next_dialog_id(),
                                title: "删除 Mod".to_string(),
                                body: format!(
                                    "确定永久删除「{name_for_delete}」吗？\n\n\
                                     会从 Mods 与 Mods/Disabled 中一并删除，无法撤销。"
                                ),
                                danger: true,
                                confirm_label: Some("删除".to_string()),
                                action: DialogAction::DeleteMod(name_for_delete.clone()),
                                choices: Vec::new(),
                            });
                            cx.notify();
                        },
                    )),
                )
                .child(div().w(px(1.)).h(px(20.)).bg(rgb(BORDER)))
                .child(common::selected_count(1));
        } else {
            let for_enable = selected.clone();
            let for_disable = selected.clone();
            let for_delete = selected.clone();
            bottom_bar = bottom_bar
                .child(
                    common::batch_enable_button("batch-enable").on_click(
                        cx.listener(move |this, _, _, cx| {
                            let path = this.state.game_path.clone();
                            let mut ok = 0;
                            let mut errors = Vec::new();
                            for name in &for_enable {
                                match mods::set_enabled(&path, name, true) {
                                    Ok(()) => ok += 1,
                                    Err(e) => errors.push(format!("{name}：{e}")),
                                }
                            }
                            this.state.refresh_mods();
                            this.state.log_info(format!(
                                "批量启用 {ok} 个，失败 {} 个",
                                errors.len()
                            ));
                            for error in errors {
                                this.state.log_error(error);
                            }
                            cx.notify();
                        })),
                )
                .child(
                    common::batch_disable_button("batch-disable").on_click(
                        cx.listener(move |this, _, _, cx| {
                            let path = this.state.game_path.clone();
                            let mut ok = 0;
                            let mut errors = Vec::new();
                            for name in &for_disable {
                                match mods::set_enabled(&path, name, false) {
                                    Ok(()) => ok += 1,
                                    Err(e) => errors.push(format!("{name}：{e}")),
                                }
                            }
                            this.state.refresh_mods();
                            this.state.log_info(format!(
                                "批量停用 {ok} 个，失败 {} 个",
                                errors.len()
                            ));
                            for error in errors {
                                this.state.log_error(error);
                            }
                            cx.notify();
                        })),
                )
                .child(
                    common::batch_remove_button("batch-delete").on_click(
                        cx.listener(move |this, _, _, cx| {
                            let names = for_delete.clone();
                            let body = format!(
                                "确定永久删除选中的 {} 个 Mod 吗？\n\n\
                                 会从 Mods 与 Mods/Disabled 中一并删除，无法撤销。",
                                names.len()
                            );
                            this.state.dialog = Some(Dialog {
                                id: this.state.next_dialog_id(),
                                title: "批量删除 Mod".to_string(),
                                body,
                                danger: true,
                                confirm_label: Some("删除".to_string()),
                                action: DialogAction::DeleteMods(names),
                                choices: Vec::new(),
                            });
                            cx.notify();
                        })),
                )
                .child(div().w(px(1.)).h(px(20.)).bg(rgb(BORDER)))
                .child(common::selected_count(selected.len()));
        }
        div()
            .id("local-page")
            .size_full()
            .flex()
            .flex_col()
            .child(content)
            .when(has_selection, |d| d.child(bottom_bar))
    }

    /// 抽屉内容：上半部分滚动，操作按钮由调用方固定到底栏。
    pub(crate) fn hollow_local_detail(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
    ) -> DetailSections {
        let Some(item) = self
            .state
            .local_mods
            .iter()
            .find(|m| m.name == key)
            .cloned()
        else {
            return DetailSections {
                body: common::empty_detail("Mod 已不存在", "它可能被删除或移出了 Mods 目录。")
                    .into_any_element(),
                actions: div().into_any_element(),
            };
        };

        let name = item.name.clone();
        let cn_name = self.state.local_cn_name(&name);
        let is_enabled = item.enabled;
        let update_to = self.state.online_update_for(&name);
        let version = crate::state::version_transition(&item.version, update_to.as_deref());
        let game_path = self.state.game_path.clone();
        let meta = mods::metadata_for(&game_path, &name);
        let repository = meta
            .as_ref()
            .map(|(_, _, _, repo)| repo.clone())
            .unwrap_or_default();
        let path = mods::mod_path(&game_path, &name);
        let config_file = mods::find_config_file(&game_path, &name);
        let readme = mods::find_readme(&game_path, &name);
        let settings = mods::settings_dir();
        let summary = self.state.local_summary(&name);
        let summary_text = if summary.is_empty() {
            "这个 Mod 没有填写简介。".to_string()
        } else {
            let short: String = summary.chars().take(120).collect();
            if summary.chars().count() > 120 {
                format!("{short}…")
            } else {
                short
            }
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
                            .text_size(px(FS_XL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT))
                            .child(name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(FS_XS))
                            .text_color(rgb(TEXT_FAINT))
                            .child(if cn_name.is_empty() {
                                "未收录中文名".to_string()
                            } else {
                                cn_name.clone()
                            }),
                    )
                    .child(
                        row()
                            .gap(px(5.))
                            .flex_wrap()
                            .child(badge(version, ACCENT_HOVER, ACCENT_SOFT))
                            .child(if is_enabled {
                                badge("已启用", SUCCESS, SUCCESS_SOFT)
                            } else {
                                badge("已停用", TEXT_MUTED, RAISED)
                            })
                            .child(common::source_badge(item.source)),
                    ),
            )
            .child(divider())
            .child(description_box(summary_text))
            .child(
                col()
                    .gap(px(6.))
                    .when_some(path.clone(), |d, path| {
                        d.child(faint(format!("安装位置：{}", path.display())))
                    })
                    .when(!repository.is_empty(), |d| {
                        d.child(faint(format!("仓库：{repository}")))
                    }),
            );

        let actions = col()
            .w_full()
            .gap(px(7.))
            .child({
                let button = common::open_mod_folder_button("btn-local-folder");
                if let Some(target) = path.clone() {
                    let dir = if target.is_dir() {
                        target
                    } else {
                        target.parent().map(|p| p.to_path_buf()).unwrap_or_default()
                    };
                    button
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_in_shell(Some(dir.clone()), "Mod 文件夹");
                            cx.notify();
                        }))
                        .into_any_element()
                } else {
                    button.text_color(rgb(TEXT_FAINT)).into_any_element()
                }
            })
            .child(common::config_file_button(
                config_file,
                "btn-local-config",
                cx,
            ))
            .child(
                row()
                    .gap(px(6.))
                    .child({
                        let local_readme = readme.clone();
                        let repo = repository.clone();
                        let mod_name = name.clone();
                        let available = local_readme.is_some() || !repo.trim().is_empty();
                        common::readme_button("btn-local-readme", available).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.open_mod_readme(
                                    mod_name.clone(),
                                    local_readme.clone(),
                                    repo.clone(),
                                    cx,
                                );
                            }),
                        )
                    })
                    .child({
                        let settings = settings.clone();
                        common::settings_dir_button("btn-local-settings-dir").on_click(
                            cx.listener(move |this, _, _, cx| {
                                if settings.is_dir() {
                                    this.open_in_shell(Some(settings.clone()), "Mod 设置目录");
                                } else {
                                    this.state.show_error(
                                        "设置目录不存在",
                                        format!(
                                            "{} 还没生成，进游戏跑一次就会出现。",
                                            settings.display()
                                        ),
                                    );
                                }
                                cx.notify();
                            }),
                        )
                    }),
            );

        DetailSections {
            body: body.into_any_element(),
            actions: actions.into_any_element(),
        }
    }
}

/// 空洞骑士的薄包装：共用选区核心，只把结果写回本游戏的字段。
fn apply_local_selection(
    state: &mut crate::state::AppState,
    names: &[String],
    index: usize,
    ctrl: bool,
    shift: bool,
    dragging: bool,
) {
    let Some(outcome) = common::selection_outcome(
        names,
        &state.local_selected,
        state.local_anchor,
        index,
        ctrl,
        shift,
        dragging,
    ) else {
        return;
    };
    state.local_selected = outcome.selected;
    if let common::AnchorUpdate::Set(anchor) = outcome.anchor {
        state.local_anchor = Some(anchor);
    }
    state.selected_local = Some(outcome.current);
}
