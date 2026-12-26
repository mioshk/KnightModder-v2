//! 四种列表共用的右侧详情抽屉：右半屏常驻，正文滚动，底部悬浮操作栏与左侧可拖动翻译按钮。
//! 不再保留固定底部操作区：操作按钮横排贴底居中，默认只显示图标、悬停时在正上方浮出完整按钮；
//! 翻译入口固定显示在详情顶部（Mod 名上方），由「翻译说明 / 显示原文」按钮与「总是翻译」开关组成。
//! 详情右上角固定「笔记」按钮，点击后从右侧滑出笔记抽屉：查看 / 编辑 / 删除笔记都在这里完成。

use gpui::{
    div, img, linear_color_stop, linear_gradient, prelude::*, px, AnyElement, BoxShadow, Context,
    CursorStyle, Div, FontWeight, ObjectFit, ScrollHandle, Stateful,
};

use crate::app::AppRoot;
use crate::backend::mods;
use crate::state::{DetailTarget, Dialog, DialogAction};
use crate::theme::*;
use crate::widgets::{icon, row, Scrollbar};

/// 正文、右侧悬浮操作栏、顶部翻译栏与右上角笔记入口分开返回：只有正文滚动。
pub(crate) struct DetailSections {
    pub body: AnyElement,
    pub rail: AnyElement,
    pub translate: AnyElement,
    pub note_entry: AnyElement,
}

/// 笔记抽屉标题栏 / 空状态共用的小按钮：高 28、圆角 7；danger=柔红，否则中性。
fn drawer_small_btn(
    id: &'static str,
    label: &'static str,
    icon_name: &'static str,
    danger: bool,
) -> Stateful<Div> {
    let btn = div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .gap(px(4.))
        .h(px(28.))
        .px(px(8.))
        .rounded(px(7.))
        .border_1()
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .cursor_pointer()
        .child(icon(icon_name, 13., if danger { ST_RED } else { TEXT_MUTED }))
        .child(label);
    if danger {
        btn.bg(raw_rgb(ST_RED_BG))
            .border_color(raw_rgb(ST_RED_BD))
            .text_color(raw_rgb(ST_RED))
            .hover(|s| s.bg(raw_rgb(0x5D292E)).border_color(raw_rgb(ST_RED)))
    } else {
        btn.bg(linear_gradient(
            180.,
            linear_color_stop(rgb(RAISED), 0.),
            linear_color_stop(rgb(PANEL), 1.),
        ))
        .border_color(rgb(BORDER_STRONG))
        .text_color(rgb(TEXT))
        .hover(|s| s.bg(rgb(PANEL_HOVER)).border_color(rgb(ACCENT)))
    }
}

impl AppRoot {
    /// 翻译按钮是否展开：鼠标悬停，或按钮被拖离左边缘；拖回左边缘（贴边停靠）后自动恢复半隐藏。
    pub(crate) fn detail_translate_open(&self) -> bool {
        self.detail_translate_hover
            || (self.detail_translate_pinned
                && self.detail_translate_pos.map_or(false, |(left, _)| left > 0.5))
    }

    /// 详情右上角「笔记」入口：有笔记为强调色柔底 + 同色圆点，无笔记为中性按钮。
    pub(crate) fn note_entry_button(&self, has_note: bool, cx: &mut Context<Self>) -> AnyElement {
        let base = div()
            .id("detail-note-trigger")
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(5.))
            .h(px(30.))
            .px(px(9.))
            .rounded(px(8.))
            .border_1()
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .whitespace_nowrap()
            .cursor_pointer()
            .child(icon(
                "book",
                15.,
                if has_note { RAIL_ICON } else { TEXT_MUTED },
            ))
            .child("笔记");
        let styled = if has_note {
            base.bg(rgb(ACCENT_SOFT))
                .border_color(rgba(with_alpha(ACCENT, 0x73)))
                .text_color(rgb(RAIL_ICON))
                .hover(|s| s.bg(rgb(ACCENT_SOFT_HOVER)).border_color(rgb(ACCENT)))
                .child(
                    div()
                        .absolute()
                        .top(px(3.))
                        .right(px(4.))
                        .size(px(6.))
                        .rounded_full()
                        .bg(rgb(RAIL_ICON))
                        .border_1()
                        .border_color(rgb(ACCENT_SOFT)),
                )
        } else {
            base.bg(rgb(RAISED))
                .border_color(rgb(BORDER_STRONG))
                .text_color(rgb(TEXT_MUTED))
                .hover(|s| {
                    s.bg(rgb(PANEL_HOVER))
                        .border_color(rgb(ACCENT))
                        .text_color(rgb(TEXT))
                })
        };
        styled
            .on_click(cx.listener(|this, _, _, cx| {
                this.note_drawer_open = true;
                this.note_drawer_scroll = ScrollHandle::default();
                cx.notify();
            }))
            .into_any_element()
    }

    /// 右侧滑出的笔记抽屉：遮罩 + 标题栏（编辑 / 删除 / 关闭）+ 可滚动图文正文（或空状态）。
    fn note_drawer_overlay(&mut self, target: &DetailTarget, cx: &mut Context<Self>) -> AnyElement {
        let (game_path, name) = match target {
            DetailTarget::HollowLocal(key) | DetailTarget::HollowOnline(key) => {
                (self.state.game_path.clone(), key.clone())
            }
            DetailTarget::SilkLocal(key) | DetailTarget::SilkOnline(key) => {
                (self.state.silksong_game_path.clone(), key.clone())
            }
        };
        let note = mods::read_note_data(&game_path, &name);
        let has_note = !note.is_empty();
        let note_scroll = self.note_drawer_scroll.clone();

        let body: AnyElement = if has_note {
            let mut body = div()
                .id("note-drawer-body")
                .track_scroll(&note_scroll)
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .gap(px(9.))
                .px(px(13.))
                .py(px(12.));
            for (index, piece) in mods::split_note(&note).into_iter().enumerate() {
                match piece {
                    mods::NotePiece::Text(text) => {
                        for line in text.lines() {
                            body = body.child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(12.))
                                    .line_height(px(21.6))
                                    .text_color(rgb(TEXT))
                                    .child(line.to_string()),
                            );
                        }
                    }
                    mods::NotePiece::Image(url) => {
                        let (width, height) = self.note_image_display_size(&url, 260., 180.);
                        let Some(image) = self.note_image_asset(&url) else {
                            continue;
                        };
                        let open_url = url.clone();
                        body = body.child(
                            div()
                                .w(px(width))
                                .h(px(height))
                                .flex_shrink_0()
                                .rounded(px(8.))
                                .overflow_hidden()
                                .border_1()
                                .border_color(rgb(BORDER))
                                .bg(rgb(RAISED))
                                .cursor(CursorStyle::PointingHand)
                                .id(("note-drawer-image", index))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_note_image_viewer(open_url.clone(), cx);
                                }))
                                .child(img(image).w_full().h_full().object_fit(ObjectFit::Contain)),
                        );
                    }
                }
            }
            body.into_any_element()
        } else {
            let add_game = game_path.clone();
            let add_name = name.clone();
            div()
                .flex_1()
                .min_h(px(0.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .p(px(16.))
                .child(icon("book", 26., TEXT_FAINT))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT))
                        .child("还没有笔记"),
                )
                .child(
                    div()
                        .max_w(px(220.))
                        .text_size(px(11.5))
                        .line_height(px(19.5))
                        .text_color(rgb(TEXT_FAINT))
                        .text_center()
                        .child("可以写通关要点、配置说明或贴图，随时点右上角笔记按钮回来查看。"),
                )
                .child(
                    drawer_small_btn("note-drawer-add", "添加笔记", "plus", false).on_click(
                        cx.listener(move |this, _, _, cx| {
                            let saved = mods::read_note_data(&add_game, &add_name);
                            this.state.note_editor = Some(crate::state::NoteEditorState {
                                game_path: add_game.clone(),
                                name: add_name.clone(),
                                initial: saved.text,
                                images: saved.images,
                            });
                            cx.notify();
                        }),
                    ),
                )
                .into_any_element()
        };

        let mut actions = row().gap(px(5.)).flex_shrink_0();
        if has_note {
            let edit_game = game_path.clone();
            let edit_name = name.clone();
            let delete_game = game_path.clone();
            let delete_name = name.clone();
            actions = actions
                .child(
                    drawer_small_btn("note-drawer-edit", "编辑", "edit", false).on_click(
                        cx.listener(move |this, _, _, cx| {
                            let saved = mods::read_note_data(&edit_game, &edit_name);
                            this.state.note_editor = Some(crate::state::NoteEditorState {
                                game_path: edit_game.clone(),
                                name: edit_name.clone(),
                                initial: saved.text,
                                images: saved.images,
                            });
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    drawer_small_btn("note-drawer-delete", "删除", "trash", true).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.state.dialog = Some(Dialog {
                                id: this.state.next_dialog_id(),
                                title: "删除笔记".to_string(),
                                body: format!(
                                    "确定删除「{delete_name}」的笔记吗？\n\n笔记的文字和图片都会一并删除，无法撤销。"
                                ),
                                danger: true,
                                confirm_label: Some("删除".to_string()),
                                action: DialogAction::DeleteNote {
                                    game_path: delete_game.clone(),
                                    name: delete_name.clone(),
                                },
                                choices: Vec::new(),
                            });
                            cx.notify();
                        }),
                    ),
                );
        }
        actions = actions.child(
            div()
                .id("note-drawer-close")
                .size(px(26.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(RAISED)))
                .child(icon("close", 14., TEXT_MUTED))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.note_drawer_open = false;
                    cx.notify();
                })),
        );

        let head = row()
            .h(px(46.))
            .flex_shrink_0()
            .gap(px(6.))
            .pl(px(12.))
            .pr(px(8.))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(
                row()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(6.))
                    .child(icon("book", 15., RAIL_ICON))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT))
                            .whitespace_nowrap()
                            .child("笔记"),
                    ),
            )
            .child(actions);

        let backdrop = div()
            .id("note-drawer-backdrop")
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .bg(rgba(0x04070C85))
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| {
                this.note_drawer_open = false;
                cx.notify();
                cx.stop_propagation();
            }));

        let panel = div()
            .id("note-drawer-panel")
            .absolute()
            .top(px(0.))
            .right(px(0.))
            .bottom(px(0.))
            .w(px(320.))
            .flex()
            .flex_col()
            .bg(rgb(PANEL))
            .border_l_1()
            .border_color(rgb(BORDER_STRONG))
            .shadow(vec![BoxShadow {
                color: gpui::rgba(0x00000073).into(),
                offset: gpui::point(px(-14.), px(0.)),
                blur_radius: px(32.),
                spread_radius: px(0.),
            }])
            // 面板内的点击（含查看图片、编辑、删除、滚动）不能穿透到遮罩或下层列表。
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(head)
            .child(body);

        div()
            .id("note-drawer-layer")
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .child(backdrop)
            .child(panel)
            .into_any_element()
    }

    pub(crate) fn detail_drawer(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(target) = self.state.detail_target.clone() else {
            return div().into_any_element();
        };
        let title = self.state.detail_title();
        let sections = match target.clone() {
            DetailTarget::HollowLocal(key) => self.hollow_local_detail(&key, cx),
            DetailTarget::HollowOnline(key) => self.hollow_online_detail(&key, cx),
            DetailTarget::SilkLocal(key) => self.silk_local_detail(&key, cx),
            DetailTarget::SilkOnline(key) => self.silk_online_detail(&key, cx),
        };
        if self.detail_scroll_target.as_ref() != Some(&target) {
            self.detail_scroll = ScrollHandle::default();
            self.detail_scroll_bounds = ScrollHandle::default();
            self.detail_scroll_target = Some(target.clone());
            self.detail_rail_hover = None;
            self.detail_translate_hover = false;
            self.detail_translate_pos = None;
            self.detail_translate_drag = None;
            self.detail_translate_moved = false;
            self.detail_translate_pinned = false;
            self.note_drawer_open = false;
            self.note_drawer_scroll = ScrollHandle::default();
        }
        let note_layer: AnyElement = if self.note_drawer_open
            && matches!(
                target,
                DetailTarget::HollowLocal(_) | DetailTarget::SilkLocal(_)
            )
        {
            self.note_drawer_overlay(&target, cx)
        } else {
            div().into_any_element()
        };
        let detail_scroll = self.detail_scroll.clone();
        let detail_scroll_bounds = self.detail_scroll_bounds.clone();
        let detail_scrollbar_drag = self.detail_scrollbar_drag.clone();

        div()
            .id("detail-drawer")
            .relative()
            .overflow_hidden()
            .w(px(DETAIL_DRAWER_W))
            .min_w(px(DETAIL_DRAWER_W))
            .h_full()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .bg(rgb(PANEL))
            .border_l_1()
            .border_color(rgb(BORDER))
            .child(
                row()
                    .h(px(48.))
                    .flex_shrink_0()
                    .gap(px(8.))
                    .px(px(14.))
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(FS_LG))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(if title.is_empty() {
                                "Mod 详情".to_string()
                            } else {
                                title
                            }),
                    )
                    .child(
                        div()
                            .id("detail-drawer-close")
                            .w(px(26.))
                            .h(px(26.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(R_SM))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(RAISED)))
                            .child(icon("close", 14., TEXT_MUTED))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.close_detail();
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .relative()
                    .w_full()
                    .flex_shrink_0()
                    .child(sections.translate)
                    .child(
                        div()
                            .absolute()
                            .top(px(9.))
                            .right(px(12.))
                            .child(sections.note_entry),
                    ),
            )
            .child(
                div()
                    .id("detail-drawer-scroll-pane")
                    .track_scroll(&detail_scroll_bounds)
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_w(px(0.))
                    .min_h(px(0.))
                    .pr(px(SCROLL_GUTTER))
                    .child(
                        div()
                            .id("detail-drawer-body")
                            .track_scroll(&detail_scroll)
                            .flex_1()
                            .min_w(px(0.))
                            .min_h(px(0.))
                            .overflow_y_scroll()
                            .pl(px(14.))
                            .pt(px(14.))
                            .pb(px(56.))
                            .pr(px(14.))
                            .child(sections.body),
                    )
                    .child(Scrollbar::new_with_bounds(
                        detail_scroll,
                        detail_scroll_bounds,
                        detail_scrollbar_drag,
                    )),
            )
            .child(
                div()
                    .id("detail-drawer-rail-bg")
                    .absolute()
                    .left(px(0.))
                    .right(px(0.))
                    .bottom(px(0.))
                    .h(px(RAIL_H + 16.))
                    .bg(raw_rgb(BG_SOFT))
                    .border_t_1()
                    .border_color(rgb(BORDER_STRONG))
                    .shadow(vec![BoxShadow {
                        color: gpui::rgba(0x00000080).into(),
                        offset: gpui::point(px(0.), px(-4.)),
                        blur_radius: px(16.),
                        spread_radius: px(0.),
                    }]),
            )
            .child(
                div()
                    .id("detail-drawer-rail")
                    .absolute()
                    .left(px(0.))
                    .right(px(0.))
                    .bottom(px(0.))
                    .h(px(RAIL_H + 16.))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(6.))
                    .child(sections.rail),
            )
            .child(note_layer)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn drawer_keeps_actions_floating_over_the_scrolling_body() {
        let src = include_str!("detail.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let body = code.find("id(\"detail-drawer-body\")").unwrap();
        let rail = code.find("id(\"detail-drawer-rail\")").unwrap();
        let overflow = body + code[body..].find(".overflow_y_scroll()").unwrap();
        assert!(body < overflow && overflow < rail);
        assert!(code.contains("id(\"detail-drawer-close\")"));
        assert!(code.contains("id(\"detail-drawer-scroll-pane\")"));
        assert!(code.contains(".pr(px(SCROLL_GUTTER))"));
        assert!(code.contains(".track_scroll(&detail_scroll)"));
        assert!(code.contains("Scrollbar::new_with_bounds("));
        assert!(!code.contains("id(\"detail-drawer-actions\")"), "固定底部操作区已移除");
        assert!(code.contains(".overflow_hidden()"), "详情抽屉裁切贴边半隐藏的翻译按钮");
        assert!(code.contains(".absolute()"), "右侧悬浮栏覆盖在正文上方");
    }

    #[test]
    fn all_four_pages_render_through_one_shared_drawer() {
        for key in [
            "DetailTarget::HollowLocal",
            "DetailTarget::HollowOnline",
            "DetailTarget::SilkLocal",
            "DetailTarget::SilkOnline",
        ] {
            assert!(include_str!("detail.rs").contains(key));
        }
    }

    #[test]
    fn note_drawer_provides_view_edit_delete_from_detail_header() {
        let src = include_str!("detail.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        assert!(code.contains("pub(crate) fn note_entry_button("));
        assert!(code.contains("detail-note-trigger"));
        assert!(code.contains("\"笔记\""));
        assert!(code.contains("\"note-drawer-edit\""));
        assert!(code.contains("\"note-drawer-delete\""));
        assert!(code.contains("id(\"note-drawer-close\")"));
        assert!(code.contains("\"note-drawer-add\""));
        assert!(code.contains("id(\"note-drawer-backdrop\")"));
        assert!(code.contains("id(\"note-drawer-panel\")"));
        assert!(code.contains("open_note_image_viewer"));
        assert!(code.contains("this.state.note_editor = Some(crate::state::NoteEditorState {"));
    }
}
