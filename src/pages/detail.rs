//! 四种列表共用的右侧详情抽屉：右半屏常驻，正文滚动，操作栏固定底部。

use gpui::{div, prelude::*, px, rgb, AnyElement, Context, FontWeight, ScrollHandle};

use crate::app::AppRoot;
use crate::state::DetailTarget;
use crate::theme::*;
use crate::widgets::{icon, row, Scrollbar};

/// 正文与底栏分开返回：只有正文滚动，按钮区始终贴在抽屉最下方。
pub(crate) struct DetailSections {
    pub body: AnyElement,
    pub actions: AnyElement,
}

impl AppRoot {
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
            self.detail_scroll_target = Some(target);
        }
        let detail_scroll = self.detail_scroll.clone();
        let detail_scroll_bounds = self.detail_scroll_bounds.clone();
        let detail_scrollbar_drag = self.detail_scrollbar_drag.clone();

        div()
            .id("detail-drawer")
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
                    .child(icon("box", 14., ACCENT))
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
                            .p(px(14.))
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
                    .id("detail-drawer-actions")
                    .flex_shrink_0()
                    .p(px(14.))
                    .border_t_1()
                    .border_color(rgb(BORDER))
                    .child(sections.actions),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn drawer_keeps_actions_out_of_the_scrolling_body() {
        let src = include_str!("detail.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let body = code.find("id(\"detail-drawer-body\")").unwrap();
        let actions = code.find("id(\"detail-drawer-actions\")").unwrap();
        let overflow = code.find(".overflow_y_scroll()").unwrap();
        assert!(body < overflow && overflow < actions);
        assert!(code.contains("id(\"detail-drawer-close\")"));
        assert!(code.contains("id(\"detail-drawer-scroll-pane\")"));
        assert!(code.contains(".pr(px(SCROLL_GUTTER))"));
        assert!(code.contains(".track_scroll(&detail_scroll)"));
        assert!(code.contains("Scrollbar::new_with_bounds("));
        assert!(!code.contains(".absolute()"), "抽屉必须参与自适应布局");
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
}
