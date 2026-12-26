//! 本地模组：左侧列表 + 右侧详情。
//!
//! 详情卡是这个页面的主入口——打开 Mod 文件夹、改配置文件、启停、
//! 删除都放在这里，列表行只负责「选中」和「有更新时一键更新」。

use std::sync::Arc;

use gpui::{
    div, prelude::*, px, AnyElement, Context, FontWeight, IntoElement, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Window,
};

use crate::app::AppRoot;
use crate::backend::{mods, paths};
use crate::pages::detail::DetailSections;
use crate::pages::local_common as common;
use crate::state::{DetailTarget, Dialog, DialogAction, Filter};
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
        let game_path = self.state.game_path.clone();
        // 计数只看当前方案名下的 Mod：方案之间互不干扰。
        let (total, enabled, noted, outdated) = {
            let profile_mods = self.state.profile_local_mods();
            let total = profile_mods.len();
            let enabled = profile_mods.iter().filter(|m| m.enabled).count();
            let noted = profile_mods
                .iter()
                .filter(|m| mods::has_note_data(&game_path, &m.name))
                .count();
            let outdated = profile_mods
                .iter()
                .filter(|m| self.state.online_update_for(&m.name).is_some())
                .count();
            (total, enabled, noted, outdated)
        };

        let mut chips = row().gap(px(6.));
        for (value, label, count, dot) in [
            (Filter::All, "全部", total, None),
            (
                Filter::Enabled,
                "已启用",
                enabled,
                Some(Tone::Green),
            ),
            (
                Filter::Disabled,
                "已停用",
                total.saturating_sub(enabled),
                Some(Tone::Neutral),
            ),
            (Filter::Outdated, "有更新", outdated, Some(Tone::Amber)),
            (Filter::Noted, "笔记", noted, Some(Tone::Note)),
        ] {
            chips = chips.child(
                filter_chip(label, count, filter == value, dot)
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
        let visible_names: Vec<String> = visible
            .iter()
            .map(|(name, _, _, _, _, _)| name.clone())
            .collect();
        // 目录里已拉过时，逐行标出「在线有更新」
        let updates: Vec<Option<String>> = visible
            .iter()
            .map(|(name, _, _, _, _, _)| self.state.online_update_for(name))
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
                    "当前模组预设方案还没有 Mod：到在线模组页安装的 Mod 会自动归到这个模组预设方案"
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
            let name_for_detail = name.clone();
            let row_task = self.state.online_task_for(&name);
            let row_downloading = row_task.is_some();
            let row_paused = row_task.map(|task| task.paused).unwrap_or(false);
            let row_percent = row_task.map(|task| task.percent()).unwrap_or(0);

            // 两行结构：第一行名称 + 中文名，第二行徽章（来源 / 版本）；笔记胶囊放行尾「已启用」之前。
            let mut tags: Vec<AnyElement> = Vec::new();
            tags.push(common::source_meta(source));
            if !version.trim().is_empty() {
                tags.push(meta_sep().into_any_element());
                tags.push(meta_version(format!("v{version}")).into_any_element());
            }
            let note_status = if mods::has_note_data(&game_path, &name) {
                Some(status_note_pill("笔记").into_any_element())
            } else {
                None
            };
            // 有更新且不在下载中时，行尾显示「可更新」状态胶囊 + 行内「更新」按钮（与在线模组位置一致）。
            let update_action = if !row_downloading {
                update_to.clone().map(|update| {
                    let text = crate::state::version_transition(&version, Some(&update));
                    let name_for_update = name.clone();
                    row()
                        .gap(px(8.))
                        .flex_shrink_0()
                        .items_center()
                        .child(status_dot_pill(format!("可更新 {text}"), Tone::Amber))
                        .child(
                            btn_row_icon("更新", "refresh", Btn::Warning)
                                .id(("mod-row-update", id))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.update_local_mod(&name_for_update, cx);
                                    cx.notify();
                                })),
                        )
                        .into_any_element()
                })
            } else {
                None
            };

            // 下载中：进度胶囊放行尾（与在线模组一致），后跟暂停 / 取消按钮。
            let downloading = if row_downloading {
                let (pos, total) = row_task
                    .as_ref()
                    .map(|task| task.pill_position(self.state.online_task_position(&name)))
                    .unwrap_or((1, 1));
                let pill_name = row_task
                    .as_ref()
                    .map(|task| task.current_name())
                    .unwrap_or_else(|| name.clone());
                let pause_name = name.clone();
                let cancel_name = name.clone();
                Some(
                    row()
                        .gap(px(6.))
                        .flex_shrink_0()
                        .items_center()
                        .child(status_download_pill(
                            pill_name,
                            pos,
                            total,
                            row_percent,
                        ))
                        .child(
                            btn_row_icon_only(if row_paused { "play" } else { "pause" })
                                .id(("mod-row-pause", id))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_online_pause(pause_name.clone(), cx);
                                    cx.notify();
                                })),
                        )
                        .child(
                            btn_row_icon_only("close")
                                .id(("mod-row-cancel", id))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.cancel_online(cancel_name.clone(), cx);
                                    cx.notify();
                                })),
                        )
                        .into_any_element(),
                )
            } else {
                None
            };

            row_elements.push(common::local_row(
                common::LocalRowContent {
                    id: ("mod-row", id),
                    pick_id: ("mod-pick", id),
                    selected: is_selected,
                    enabled: is_enabled,
                    leading: None,
                    primary: name.clone(),
                    secondary: cn.clone(),
                    tags,
                    update_action,
                    downloading,
                    note_status,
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
                            this.local_drag_origin = Some((
                                f32::from(event.position.x),
                                f32::from(event.position.y),
                            ));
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
                                let reached = match this.local_drag_origin {
                                    Some((ox, oy)) => {
                                        let dx = f32::from(event.position.x) - ox;
                                        let dy = f32::from(event.position.y) - oy;
                                        dx * dx + dy * dy >= 36.0
                                    }
                                    None => true,
                                };
                                if !reached {
                                    return;
                                }
                                this.local_drag_origin = None;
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
                            this.local_drag_origin = None;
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
                        div()
                            .flex()
                            .flex_col()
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

        // 底部不留边距：列表滚动区直接贴住日志坞顶部。
        let content = col()
            .gap(px(12.))
            .pt(pad)
            .pl(pad)
            .pr(pad)
            .flex_1()
            .min_h(px(0.))
            .child(
                row()
                    .gap(px(8.))
                    .flex_nowrap()
                    .items_center()
                    .flex_shrink_0()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .child(self.search_field_with_clear(
                                self.local_search.clone(),
                                "local-search-clear",
                                cx,
                            )),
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
                    .flex_nowrap()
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
                    .child(
                        div()
                            .min_w(px(0.))
                            .flex_shrink()
                            .overflow_hidden()
                            .child(chips),
                    )
                    .child(div().flex_1())
                    .child(
                        common::sort_button(self.state.local_sort.label(), "btn-local-sort")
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

        // 选中后在列表底部出现操作栏：单选给这个 Mod 的启用 / 停用 / 删除，多选给批量操作；
        // 详情抽屉底栏不再放启停与删除按钮。
        let selected = self.state.local_selected.clone();
        let has_selection = !selected.is_empty();
        let mut bottom_bar = common::bottom_bar(pad, compact);
        if has_selection {
            if selected.len() == 1 {
                let name = selected[0].clone();
                let enabled_now = self
                    .state
                    .local_mods
                    .iter()
                    .find(|m| m.name == name)
                    .map(|m| m.enabled)
                    .unwrap_or(true);
                let for_toggle = name.clone();
                let for_delete = name.clone();
                let toggle_button = if enabled_now {
                    common::single_disable_button("local-disable")
                } else {
                    common::single_enable_button("local-enable")
                };
                bottom_bar = bottom_bar
                    .child(toggle_button.on_click(cx.listener(move |this, _, _, cx| {
                        let path = this.state.game_path.clone();
                        let target = !enabled_now;
                        match mods::set_enabled(&path, &for_toggle, target) {
                            Ok(()) => {
                                if enabled_now {
                                    this.state.log_success(format!("已停用：{for_toggle}"));
                                } else {
                                    this.state.log_success(format!("已启用：{for_toggle}"));
                                }
                                this.state.refresh_mods();
                            }
                            Err(e) => this.state.show_error("操作失败", e),
                        }
                        cx.notify();
                    })))
                    .child(
                        common::single_remove_button("local-delete").on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.state.dialog = Some(Dialog {
                                    id: this.state.next_dialog_id(),
                                    title: "删除 Mod".to_string(),
                                    body: format!(
                                        "确定永久删除「{for_delete}」吗？\n\n\
                                         会从 Mods 与 Mods/Disabled 中一并删除，无法撤销。"
                                    ),
                                    danger: true,
                                    confirm_label: Some("删除".to_string()),
                                    action: DialogAction::DeleteMod(for_delete.clone()),
                                    choices: Vec::new(),
                                });
                                cx.notify();
                            }),
                        ),
                    )
                    .child(div().w(px(1.)).h(px(20.)).bg(rgb(BORDER)))
                    .child(common::right_click_hint());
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
                    .child(common::selected_count(selected.len()))
                    .child(common::right_click_hint());
            }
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
                rail: div().into_any_element(),
                translate: div().into_any_element(),
                note_entry: div().into_any_element(),
            };
        };

        let name = item.name.clone();
        let cn_name = self.state.local_cn_name(&name);
        let update_to = self.state.online_update_for(&name);
        let game_path = self.state.game_path.clone();
        let path = mods::mod_path(&game_path, &name);
        let config_file = mods::find_config_file(&game_path, &name);
        let has_note = mods::has_note_data(&game_path, &name);
        let note_entry = self.note_entry_button(has_note, cx);
        let summary = self.state.local_summary(&name);
        let summary_text = if summary.is_empty() {
            "这个 Mod 没有填写简介。".to_string()
        } else {
            summary
        };
        self.ensure_hollow_local_readme(&name, cx);
        let local_readme = self
            .hollow_local_readmes
            .get(&name)
            .cloned()
            .filter(|text| !text.trim().is_empty());
        let online_readme = self.hollow_online_readmes.get(&name).cloned();
        let cache_key = format!("hk:{name}");
        if !self.local_detail_translations.contains_key(&cache_key) {
            self.maybe_auto_translate_hollow_local(&name, cx);
        }
        let readme_translating =
            self.local_detail_translating.as_deref() == Some(cache_key.as_str());
        let showing_translated =
            self.local_detail_showing_translated.as_deref() == Some(cache_key.as_str());
        let readme_translation = self.local_detail_translations.get(&cache_key).cloned();
        let image_width = DETAIL_DRAWER_W - 56.0;
        let online_ok = match &online_readme {
            Some(Ok((text, base_url))) if !text.trim().is_empty() => {
                Some((text.clone(), base_url.clone()))
            }
            _ => None,
        };
        let use_online = match (&local_readme, &online_ok) {
            (Some(local), Some((online, _))) => online.chars().count() > local.chars().count(),
            (None, Some(_)) => true,
            _ => false,
        };
        let chosen = if use_online {
            online_ok
        } else {
            local_readme.map(|text| (text, String::new()))
        };
        let mut readme_plain = String::new();
        let readme_body: AnyElement = if let Some((text, base_url)) = chosen {
            readme_plain = text.clone();
            let display = if showing_translated {
                readme_translation.clone().unwrap_or_else(|| text.clone())
            } else {
                text
            };
            crate::app::markdown_view(&display, &base_url, image_width, cx).into_any_element()
        } else {
            match online_readme {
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
                None => {
                    let mut repo = self.state.online_repository_for(&name);
                    if repo.trim().is_empty() {
                        repo = mods::metadata_for(&game_path, &name)
                            .map(|(_, _, _, repo)| repo)
                            .unwrap_or_default();
                    }
                    div()
                        .w_full()
                        .text_size(px(FS_SM))
                        .text_color(rgb(TEXT_MUTED))
                        .child(if repo.trim().is_empty() {
                            "本地 Mod 文件夹里没有 README 文档，在线目录也没有它的仓库地址。"
                        } else {
                            "README 加载中…"
                        })
                        .into_any_element()
                }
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
                            .when(update_to.is_some(), |r| {
                                r.child(soft_amber_tag(
                                    format!("可更新 v{}", update_to.clone().unwrap_or_default()),
                                    None,
                                ))
                            })
                            .child(common::source_badge(item.source)),
                    ),
            )
            .child(divider())
            .child(description_box(summary_text))
            .child(divider())
            .child(section_head("book", "说明（README）"))
            .child(readme_body);

        let auto_translate = self.state.settings.hollow_detail_auto_translate;
        let translate_key = cache_key.clone();
        let translate_target = DetailTarget::HollowLocal(name.clone());
        let mut repo = self.state.online_repository_for(&name);
        if repo.trim().is_empty() {
            repo = mods::metadata_for(&game_path, &name)
                .map(|(_, _, _, repo)| repo)
                .unwrap_or_default();
        }
        let task = self.state.online_task_for(&name).cloned();
        let hovered = self.detail_rail_hover;
        let translate_hovered = self.detail_translate_open();
        let mut rail = row().gap(px(6.)).items_center();
        if let Some(task) = task {
            let pause_key = name.clone();
            let cancel_key = name.clone();
            let paused = task.paused;
            rail = rail
                .child(
                    common::detail_rail_button(
                        cx,
                        hovered,
                        "btn-local-pause",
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
                        "btn-local-cancel",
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
            let folder_btn = if let Some(target) = path.clone() {
                let dir = if target.is_dir() {
                    target
                } else {
                    target.parent().map(|p| p.to_path_buf()).unwrap_or_default()
                };
                common::detail_rail_button(
                    cx,
                    hovered,
                    "btn-local-folder",
                    "打开",
                    "folder",
                    RailKind::Normal,
                    false,
                    true,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_in_shell(Some(dir.clone()), "Mod 文件夹");
                    cx.notify();
                }))
            } else {
                common::detail_rail_button(
                    cx,
                    hovered,
                    "btn-local-folder",
                    "打开",
                    "folder",
                    RailKind::Normal,
                    false,
                    true,
                )
                .opacity(0.55)
            };
            rail = rail.child(folder_btn);
            rail = rail.child(common::detail_rail_config(
                cx,
                hovered,
                "btn-local-config",
                config_file,
                true,
            ));
            let github_btn = if repo.trim().is_empty() {
                common::detail_rail_button(
                    cx,
                    hovered,
                    "hollow-local-github",
                    "GitHub",
                    "github",
                    RailKind::Normal,
                    true,
                    true,
                )
                .opacity(0.55)
            } else {
                let repo = repo.clone();
                common::detail_rail_button(
                    cx,
                    hovered,
                    "hollow-local-github",
                    "GitHub",
                    "github",
                    RailKind::Normal,
                    true,
                    true,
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
                showing_translated,
                auto: auto_translate,
                pos: self.detail_translate_pos.unwrap_or_else(|| {
                    common::default_translate_pos(self.detail_viewport_h)
                }),
            },
            move |this, cx| {
                this.toggle_local_detail_translate(
                    translate_key.clone(),
                    readme_plain.clone(),
                    translate_target.clone(),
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
            note_entry,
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
    // 点列表就是在面板外操作，顺手把展开的方案管理面板收起来。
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
