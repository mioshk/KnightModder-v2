//! 规划中的功能入口占位页：插件中心 / 精彩视频，以及在线模组页的 AI 找 Mod 抽屉。
//! 当前只保留入口与「建设中」提示，后续再接入真实功能。

use gpui::{div, prelude::*, px, Context, Div, FontWeight, IntoElement};

use crate::app::AppRoot;
use crate::theme::*;
use crate::widgets::*;

impl AppRoot {
    /// 插件中心占位页：标题行 + 居中建设中卡片。
    pub(crate) fn plugins_view(&mut self, _cx: &mut Context<Self>) -> impl IntoElement {
        col()
            .id("plugins-page")
            .size_full()
            .gap(px(10.))
            .p(px(18.))
            .child(
                row()
                    .gap(px(8.))
                    .child(icon("grid", 16., ACCENT))
                    .child(title("插件中心"))
                    .child(badge("建设中", WARNING, WARNING_SOFT)),
            )
            .child(
                card()
                    .flex_1()
                    .min_h(px(0.))
                    .gap(px(10.))
                    .items_center()
                    .justify_center()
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
                            .child(icon("grid", 26., ACCENT_HOVER)),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT))
                            .child("建设中"),
                    )
                    .child(muted("插件中心正在建设中，敬请期待。")),
            )
    }

    /// 精彩视频占位页：页内右上角投稿按钮 + 居中建设中卡片。
    pub(crate) fn videos_view(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        col()
            .id("videos-page")
            .size_full()
            .gap(px(10.))
            .p(px(18.))
            .child(
                row()
                    .gap(px(8.))
                    .child(icon("play", 16., ACCENT))
                    .child(title("精彩视频"))
                    .child(div().flex_1())
                    .child(
                        btn_icon("投稿", "edit", Btn::Primary)
                            .id("btn-video-submit")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.show_info("投稿", "投稿功能建设中，敬请期待。");
                                cx.notify();
                            })),
                    ),
            )
            .child(
                card()
                    .flex_1()
                    .min_h(px(0.))
                    .gap(px(10.))
                    .items_center()
                    .justify_center()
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
                            .child(icon("play", 26., ACCENT_HOVER)),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT))
                            .child("建设中"),
                    )
                    .child(muted("精彩视频正在建设中，敬请期待。")),
            )
    }

    /// AI 找 Mod 右侧 360px 抽屉（占位）：标题栏齿轮打开 AI 设置占位，关闭按钮在最右。
    pub(crate) fn ai_drawer_overlay(&mut self, cx: &mut Context<Self>) -> Div {
        let backdrop = div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .bg(rgba(0x05070C80))
            .on_any_mouse_down(cx.listener(|this, _, _, cx| {
                this.state.ai_drawer_open = false;
                cx.stop_propagation();
                cx.notify();
            }));
        let drawer = col()
            .absolute()
            .top(px(0.))
            .right(px(0.))
            .h_full()
            .w(px(360.))
            .bg(rgb(BG))
            .border_l_1()
            .border_color(rgb(BORDER_STRONG))
            .shadow(vec![gpui::BoxShadow {
                color: gpui::rgba(0x00000066).into(),
                offset: gpui::point(px(-6.), px(0.)),
                blur_radius: px(24.),
                spread_radius: px(0.),
            }])
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .child(
                row()
                    .h(px(48.))
                    .flex_shrink_0()
                    .gap(px(8.))
                    .px(px(12.))
                    .bg(rgb(PANEL))
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(icon("sparkle", 16., ACCENT))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT))
                            .child("AI 找 Mod"),
                    )
                    .child(
                        icon_button("sliders", TEXT_MUTED)
                            .id("ai-settings")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.show_info("AI 设置", "AI 设置功能建设中，敬请期待。");
                                cx.notify();
                            })),
                    )
                    .child(
                        icon_button("close", TEXT_MUTED)
                            .id("ai-close")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.ai_drawer_open = false;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                col()
                    .flex_1()
                    .min_h(px(0.))
                    .items_center()
                    .justify_center()
                    .gap(px(10.))
                    .p(px(16.))
                    .child(icon("sparkle", 26., ACCENT_HOVER))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT))
                            .child("建设中"),
                    )
                    .child(muted("AI 找 Mod 功能正在建设中，敬请期待。")),
            );

        div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .child(backdrop)
            .child(drawer)
    }
}
