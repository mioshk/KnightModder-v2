//! 本地模组：左侧列表 + 右侧详情。
//!
//! 详情卡是这个页面的主入口——打开 Mod 文件夹、改配置文件、看 README、启停、
//! 删除都放在这里，列表行只负责「选中」和「有更新时一键更新」。

use gpui::{
    div, prelude::*, px, relative, rgb, Context, FontWeight, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent,
};

use crate::app::AppRoot;
use crate::backend::{config, launch, mods, paths};
use crate::state::{Dialog, DialogAction, Filter, Page};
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
        for (value, label) in [
            (Filter::All, format!("全部 {total}")),
            (Filter::Enabled, format!("已启用 {enabled}")),
            (Filter::Disabled, format!("已停用 {}", total - enabled)),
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
        let visible: Vec<(String, String, bool, String, bool)> = self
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
                )
            })
            .collect();
        // 目录里已拉过时，逐行标出「在线有更新」
        let updates: Vec<Option<String>> = visible
            .iter()
            .map(|(name, _, _, _, _)| self.state.online_update_for(name))
            .collect();
        let selected_name = self.state.selected_local.clone();
        let visible_names: Vec<String> = visible
            .iter()
            .map(|(name, _, _, _, _)| name.clone())
            .collect();

        let local_scroll = self.local_scroll.clone();
        let mut rows = col().gap(px(2.));
        if visible.is_empty() {
            rows = rows.child(
                col()
                    .gap(px(6.))
                    .p(px(28.))
                    .items_center()
                    .child(icon("box", 26., BORDER_STRONG))
                    .child(muted(if !has_path {
                        "还没有选择游戏路径"
                    } else if !mods_dir_exists {
                        "Mods目录还不存在，请到在线模组页安装第一个 Mod"
                    } else if total == 0 {
                        "Mods目录是空的，请到在线模组页挑选你想要安装的mod"
                    } else {
                        "没有符合条件的 Mod"
                    })),
            );
        }

        for (index, ((name, cn, is_enabled, version, is_dir), update_to)) in
            visible.into_iter().zip(updates).enumerate()
        {
            let is_selected = selected_name.as_deref() == Some(name.as_str())
                || self.state.local_selected.iter().any(|value| value == &name);
            let names_for_click = visible_names.clone();
            let names_for_drag = visible_names.clone();
            let name_for_right = name.clone();
            let name_for_update = name.clone();

            rows = rows.child(
                row()
                    // 用 Mod 名做 id：列表重排后不会把交互状态串到别的 Mod
                    .id(("mod-row", mod_element_id(&name)))
                    .w_full()
                    .gap(px(8.))
                    .h(px(54.))
                    .px(px(8.))
                    .rounded(px(R_MD))
                    .when(is_selected, |d| {
                        d.bg(rgb(ACCENT_SOFT))
                            .border_1()
                            .border_color(rgb(0x2A3D63))
                    })
                    .when(!is_selected, |d| d.hover(|s| s.bg(rgb(PANEL_HOVER))))
                    // 选中区：点击只改 selected_local，动作全在右侧详情卡里
                    .child(
                        row()
                            .id(("mod-pick", mod_element_id(&name)))
                            .flex_1()
                            .min_w(px(0.))
                            .h_full()
                            .gap(px(10.))
                            .cursor_pointer()
                            .child(
                                col()
                                    .min_w(px(0.))
                                    .gap(px(1.))
                                    .child(
                                        div()
                                            .text_size(px(FS_BASE))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(if is_enabled { TEXT } else { TEXT_MUTED }))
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
                                            .child(cn.clone()),
                                    ),
                            )
                            .child(div().flex_1())
                            .when_some(update_to.clone(), |d, update| {
                                let text =
                                    crate::state::version_transition(&version, Some(&update));
                                d.child(badge(format!("待更新 {text}"), WARNING, WARNING_SOFT))
                            })
                            .when(!is_dir, |d| {
                                d.child(badge("DLL", TEXT_MUTED, RAISED))
                            })
                            .child(
                                row()
                                    .gap(px(5.))
                                    .child(dot(if is_enabled { SUCCESS } else { TEXT_FAINT }))
                                    .child(
                                        div()
                                            .text_size(px(FS_XS))
                                            .text_color(rgb(if is_enabled {
                                                SUCCESS
                                            } else {
                                                TEXT_FAINT
                                            }))
                                            .child(if is_enabled { "已启用" } else { "已停用" }),
                                    ),
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                    this.state.local_dragging = true;
                                    apply_local_selection(
                                        &mut this.state,
                                        &names_for_click,
                                        index,
                                        event.modifiers.control,
                                        event.modifiers.shift,
                                        false,
                                    );
                                    cx.notify();
                                }),
                            )
                            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                                if event.pressed_button == Some(MouseButton::Left)
                                    && this.state.local_dragging
                                {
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
                            }))
                            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                                this.state.local_dragging = false;
                                cx.notify();
                            }))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, _, _, cx| {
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
                                                this.state.log_warning(format!(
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
                                }),
                            ),
                    )
                    .when_some(update_to.clone(), |d, _| {
                        let name_for_update = name_for_update.clone();
                        d.child(
                            btn_icon("更新", "download", Btn::Subtle)
                                .id(("update", index))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    match this.state.online_index_of(&name_for_update) {
                                        Some(idx) => {
                                            this.state.online.query.clear();
                                            this.state.close_dropdowns();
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
                                })),
                        )
                    })
                    .child(icon("chevron", 14., TEXT_FAINT)),
            );
        }

        // ---------------- 右侧详情 ----------------
        let selected = self.state.selected_mod().cloned();
        let game_path = self.state.game_path.clone();
        // 窗口变矮时详情内容可能比卡片高，允许卡片内部滚动，避免底部按钮顶出边框。
        let mut detail = card()
            .min_w(px(0.))
            .min_h(px(0.))
            .id("local-detail")
            .overflow_y_scroll()
            .p(px(12.))
            .gap(px(8.))
            .when(!compact, |d| {
                d.w(relative(0.34))
                    .min_w(px(260.))
                    .max_w(px(DETAIL_W))
                    .h_full()
                    .flex_shrink_0()
            })
            .when(compact, |d| d.w_full().flex_1());

        if let Some(item) = selected {
            let name = item.name.clone();
            let cn_name = self.state.local_cn_name(&name);
            let is_dir = item.is_dir;
            let is_enabled = item.enabled;
            let update_to = self.state.online_update_for(&name);
            let version = crate::state::version_transition(&item.version, update_to.as_deref());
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
                let short: String = summary.chars().take(72).collect();
                if summary.chars().count() > 72 {
                    format!("{short}…")
                } else {
                    short
                }
            };

            detail = detail
                .child(
                    col()
                        .w_full()
                        .min_w(px(0.))
                        .gap(px(4.))
                        .child(
                            div()
                                .text_size(px(FS_LG))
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
                                .child(badge(version.clone(), ACCENT_HOVER, ACCENT_SOFT))
                                .child(if is_enabled {
                                    badge("已启用", SUCCESS, SUCCESS_SOFT)
                                } else {
                                    badge("已停用", TEXT_MUTED, RAISED)
                                })
                                .when(!is_dir, |d| {
                                    d.child(badge("DLL", TEXT_MUTED, RAISED))
                                }),
                        ),
                )
                .child(divider())
                .child(description_box(summary_text))
                .child(div().flex_1().min_h(px(0.)))
                .child(divider())
                // 打开 / 编辑：这两个是用户最常点的，放最上面
                .child(
                    col()
                        .gap(px(5.))
                        .child({
                            let target = path.clone();
                            if let Some(target) = target {
                                let dir = if target.is_dir() {
                                    target
                                } else {
                                    target.parent().map(|p| p.to_path_buf()).unwrap_or_default()
                                };
                                btn_icon("打开 Mod 文件夹", "folder", Btn::Subtle)
                                    .w_full()
                                    .id("btn-local-folder")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_in_shell(Some(dir.clone()), "Mod 文件夹");
                                        cx.notify();
                                    }))
                                    .into_any_element()
                            } else {
                                btn_icon("打开 Mod 文件夹", "folder", Btn::Ghost)
                                    .w_full()
                                    .text_color(rgb(TEXT_FAINT))
                                    .id("btn-local-folder")
                                    .into_any_element()
                            }
                        })
                        .child({
                            if let Some(file) = config_file.clone() {
                                btn_icon("编辑配置文件", "sliders", Btn::Subtle)
                                    .w_full()
                                    .id("btn-local-config")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Err(e) = launch::open_path(&file) {
                                            this.state.show_error("无法打开配置文件", e);
                                        } else {
                                            this.state.log_info(format!(
                                                "已打开配置文件：{}",
                                                file.display()
                                            ));
                                        }
                                        cx.notify();
                                    }))
                                    .into_any_element()
                            } else {
                                btn_icon("编辑配置文件", "sliders", Btn::Ghost)
                                    .w_full()
                                    .text_color(rgb(TEXT_FAINT))
                                    .id("btn-local-config")
                                    .into_any_element()
                            }
                        })
                        .child(
                                row()
                                .gap(px(6.))
                                .child({
                                    let local_readme = readme.clone();
                                    let repo = repository.clone();
                                    let mod_name = name.clone();
                                    btn_icon(
                                        "README",
                                        "book",
                                        if local_readme.is_some() || !repo.trim().is_empty() {
                                            Btn::Subtle
                                        } else {
                                            Btn::Ghost
                                        },
                                    )
                                    .flex_1()
                                    .text_color(if local_readme.is_some() || !repo.trim().is_empty() {
                                        rgb(TEXT)
                                    } else {
                                        rgb(TEXT_FAINT)
                                    })
                                    .id("btn-local-readme")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_mod_readme(
                                            mod_name.clone(),
                                            local_readme.clone(),
                                            repo.clone(),
                                            cx,
                                        );
                                    }))
                                    .into_any_element()
                                })
                                .child({
                                    let settings = settings.clone();
                                    btn_icon("设置目录", "grid", Btn::Subtle)
                                        .flex_1()
                                        .id("btn-local-settings-dir")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if settings.is_dir() {
                                                this.open_in_shell(
                                                    Some(settings.clone()),
                                                    "Mod 设置目录",
                                                );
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
                                        }))
                                        .into_any_element()
                                }),
                        ),
                )
                .child(divider())
                .child(
                    row()
                        .w_full()
                        .flex_shrink_0()
                        .gap(px(5.))
                        .child({
                            let name_for_toggle = name.clone();
                            btn_icon(
                                if is_enabled { "停用" } else { "启用" },
                                "power",
                                Btn::Subtle,
                            )
                            .id("btn-local-toggle")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let path = this.state.game_path.clone();
                                match mods::set_enabled(&path, &name_for_toggle, !is_enabled) {
                                    Ok(()) => {
                                        if is_enabled {
                                            this.state
                                                .log_warning(format!("已停用：{name_for_toggle}"));
                                        } else {
                                            this.state
                                                .log_success(format!("已启用：{name_for_toggle}"));
                                        }
                                        this.state.refresh_mods();
                                    }
                                    Err(e) => this.state.show_error("操作失败", e),
                                }
                                cx.notify();
                            }))
                        })
                        .child(div().flex_1())
                        .child({
                            let name_for_delete = name.clone();
                            btn_icon("删除", "trash", Btn::Danger)
                                .id("btn-local-remove")
                                .on_click(cx.listener(move |this, _, _, cx| {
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
                                    });
                                    cx.notify();
                                }))
                        }),
                );
        } else {
            detail = detail.child(
                col()
                    .gap(px(8.))
                    .p(px(8.))
                    .items_center()
                    .child(icon_tile("?", 44.))
                    .child(title("没有选中 Mod"))
                    .child(muted("在左侧点选一个 Mod，这里会显示版本、路径、配置文件与操作按钮。")),
            );
        }

        let list_pane = col()
            .flex_1()
            .h_full()
            .min_w(px(0.))
            .min_h(px(0.))
            .gap(px(10.))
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
            .child(Scrollbar::new(
                local_scroll,
                self.local_scrollbar_drag.clone(),
            ));

        // 窄窗口把列表和详情改成上下两栏，避免把列表挤成一条缝。
        let main = if compact {
            col()
                .gap(px(10.))
                .flex_1()
                .min_h(px(0.))
                .child(list_pane)
                .child(detail)
        } else {
            // 不能用 widgets::row()：它自带 items_center()，会把按内容高度的列表
            // 垂直居中，从而盖住上面的搜索栏和下面的底栏。
            div()
                .flex()
                .flex_row()
                .gap(px(LIST_GAP))
                .flex_1()
                .min_h(px(0.))
                .child(list_pane)
                .child(detail)
        };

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
                        btn_icon("安装 Mod 文件", "download", Btn::Primary)
                            .id("btn-install-mod")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pick_mod_files(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        icon_button("refresh", TEXT_MUTED)
                            .id("btn-local-refresh")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.refresh_mods();
                                this.state.log_info(format!(
                                    "已刷新：{} 个 Mod",
                                    this.state.local_mods.len()
                                ));
                                cx.notify();
                            })),
                    ),
            )
            .child(
                row()
                    .gap(px(8.))
                    .flex_wrap()
                    .items_center()
                    .flex_shrink_0()
                    .child(chips)
                    .child(div().flex_1())
                    .child(
                        btn_icon(
                            format!("排序：{}  ▾", self.state.local_sort.label()),
                            "sliders",
                            Btn::Subtle,
                        )
                        .id("btn-local-sort")
                        .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                            let pos = event.position();
                            this.state.dropdown_origin =
                                Some(gpui::point(pos.x - px(88.), pos.y + px(20.)));
                            this.state.local_sort_open = !this.state.local_sort_open;
                            this.state.online_sort_open = false;
                            this.state.online_tag_open = false;
                            cx.notify();
                        })),
                    ),
            )
            .child(main);

        let mut bottom_bar = row()
            .gap(px(8.))
            .flex_wrap()
            .items_center()
            .flex_shrink_0()
            .px(pad)
            .py(px(if compact { 8. } else { 10. }))
            .border_t_1()
            .border_color(rgb(BORDER));
        if self.state.local_selected.len() > 1 {
            let selected = self.state.local_selected.clone();
            let for_enable = selected.clone();
            let for_disable = selected.clone();
            let for_delete = selected.clone();
            bottom_bar = bottom_bar
                .child(
                    btn_icon("批量启用", "power", Btn::Subtle)
                        .id("batch-enable")
                        .on_click(cx.listener(move |this, _, _, cx| {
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
                    btn_icon("批量停用", "power", Btn::Subtle)
                        .id("batch-disable")
                        .on_click(cx.listener(move |this, _, _, cx| {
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
                            this.state.log_warning(format!(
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
                    btn_icon("批量删除", "trash", Btn::Danger)
                        .id("batch-delete")
                        .on_click(cx.listener(move |this, _, _, cx| {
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
                            });
                            cx.notify();
                        })),
                )
                .child(div().w(px(1.)).h(px(20.)).bg(rgb(BORDER)))
                .child(faint(format!("已选 {} 个", selected.len())));
        }
        let bottom_bar = bottom_bar
            .child(div().flex_1())
            .child(
                btn_icon("打开 Mod 目录", "folder", Btn::Subtle)
                    .id("btn-open-mods")
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.state.game_path.is_empty() {
                            this.state.show_error("未选择游戏路径", "请先到首页选择游戏目录。");
                        } else {
                            let dir = paths::mods_dir(std::path::Path::new(&this.state.game_path));
                            if dir.is_dir() {
                                this.open_in_shell(Some(dir), "Mod 目录");
                            } else {
                                this.state.show_error(
                                    "Mod 目录不存在",
                                    format!(
                                        "{} 不存在，请先到在线模组页安装一个 Mod，目录会自动创建。",
                                        dir.display()
                                    ),
                                );
                            }
                        }
                        cx.notify();
                    })),
            )
            .child(
                btn_icon("下载缓存", "cloud", Btn::Subtle)
                    .id("btn-open-cache")
                    .on_click(cx.listener(|this, _, _, cx| {
                        let dir = config::download_dir();
                        let _ = std::fs::create_dir_all(&dir);
                        this.open_in_shell(Some(dir), "下载缓存目录");
                        cx.notify();
                    })),
            );

        div()
            .id("local-page")
            .size_full()
            .flex()
            .flex_col()
            .child(content)
            .child(bottom_bar)
    }
}

/// 用 Mod 目录名生成稳定元素 id：列表重排后不会把交互状态串到别的 Mod。
fn mod_element_id(name: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in name.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// 处理本地列表的点击 / 连选 / 拖拽选，统一写回 AppState。
fn apply_local_selection(
    state: &mut crate::state::AppState,
    names: &[String],
    index: usize,
    ctrl: bool,
    shift: bool,
    dragging: bool,
) {
    let Some(name) = names.get(index).cloned() else {
        return;
    };
    if dragging {
        if !state.local_selected.contains(&name) {
            state.local_selected.push(name.clone());
        }
        state.selected_local = Some(name);
        return;
    }
    if shift {
        let anchor = state.local_anchor.unwrap_or(0).min(names.len().saturating_sub(1));
        let (start, end) = if anchor <= index {
            (anchor, index)
        } else {
            (index, anchor)
        };
        state.local_selected = names[start..=end].to_vec();
    } else if ctrl {
        if let Some(position) = state.local_selected.iter().position(|value| value == &name) {
            state.local_selected.remove(position);
        } else {
            state.local_selected.push(name.clone());
        }
        state.local_anchor = Some(index);
    } else {
        state.local_selected = vec![name.clone()];
        state.local_anchor = Some(index);
    }
    state.selected_local = Some(name);
}
