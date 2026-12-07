//! 通用小组件。除 `icon()` 返回 `Svg` 外，其余全部返回 `Div`，调用方可以继续接
//! `.id()` / `.on_click()`。
//!
//! gpui 没有内置 Button/Label，Zed 的做法也是用 div 拼样式，这里保持一致：
//! 靠 1px 描边、背景层级和少量渐变区分层次，圆角 6–12px，图标统一 16px 描边。

use std::io::Cursor;
use std::sync::Arc;

use gpui::{
    div, linear_color_stop, linear_gradient, prelude::*, px, rgb, Div, FontWeight, Svg,
};
use image::{DynamicImage, ImageFormat as ImgFormat, Rgba, RgbaImage};
use qrcode::{Color, QrCode};

use crate::theme::*;

/// 描边图标（16×16 SVG，颜色走 `currentColor`）。
pub fn icon(name: &'static str, size: f32, color: u32) -> Svg {
    gpui::svg()
        .path(format!("icons/{name}.svg"))
        .w(px(size))
        .h(px(size))
        .flex_shrink_0()
        .text_color(rgb(color))
}

pub fn row() -> Div {
    div().flex().flex_row().items_center()
}

pub fn col() -> Div {
    div().flex().flex_col()
}

pub fn card() -> Div {
    div()
        .flex()
        .flex_col()
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(BORDER))
        .rounded(px(R_LG))
}

/// Mod 简介：用左侧强调线的引用样式突出文字，同时避免看起来像按钮。
pub fn description_box(text: impl Into<gpui::SharedString>) -> Div {
    div()
        .w_full()
        .pl(px(12.))
        .py(px(6.))
        .border_l_2()
        .border_color(rgb(ACCENT))
        .text_size(px(FS_SM))
        .line_height(px(18.))
        .text_color(rgb(TEXT))
        .child(text.into())
}

/// 轻量下拉面板：绝对定位在触发按钮下方，和弹窗/按钮的实心卡片区分开。
pub fn dropdown_panel() -> Div {
    div()
        .absolute()
        .min_w(px(152.))
        .max_h(px(340.))
        .p(px(4.))
        .bg(rgb(RAISED))
        .border_1()
        .border_color(rgb(BORDER_STRONG))
        .rounded(px(R_MD))
        .flex()
        .flex_col()
        .gap(px(2.))
}

pub fn dropdown_item(label: impl Into<gpui::SharedString>, active: bool) -> Div {
    div()
        .w_full()
        .px(px(10.))
        .py(px(6.))
        .rounded(px(R_SM))
        .cursor_pointer()
        .text_size(px(FS_SM))
        .text_color(rgb(if active { TEXT } else { TEXT_MUTED }))
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .when(active, |d| d.bg(rgb(ACCENT_SOFT)))
        .when(!active, |d| d.hover(|s| s.bg(rgb(PANEL_HOVER))))
        .child(label.into())
}

pub fn divider() -> Div {
    div().h(px(1.)).w_full().bg(rgb(BORDER))
}

pub fn dot(color: u32) -> Div {
    div()
        .size(px(6.))
        .rounded_full()
        .bg(rgb(color))
        .flex_shrink_0()
}

/// 彩色首字方块：没有封面图时当占位图标用。
pub fn icon_tile(text: impl Into<gpui::SharedString>, size: f32) -> Div {
    div()
        .size(px(size))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(if size >= 40. { R_LG } else { R_MD }))
        .bg(linear_gradient(
            140.,
            linear_color_stop(rgb(RAISED), 0.),
            linear_color_stop(rgb(PANEL), 1.),
        ))
        .border_1()
        .border_color(rgb(BORDER_STRONG))
        .text_size(px(if size >= 40. { FS_XL } else { FS_SM }))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(ACCENT_HOVER))
        .flex_shrink_0()
        .child(text.into())
}

pub fn title(text: impl Into<gpui::SharedString>) -> Div {
    div()
        .text_size(px(FS_LG))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(TEXT))
        .child(text.into())
}

/// 带图标的小节标题：图标 + 标题 +（可选）右侧说明。
pub fn section_head(icon_name: &'static str, text: impl Into<gpui::SharedString>) -> Div {
    row()
        .gap(px(8.))
        .child(icon(icon_name, 16., ACCENT))
        .child(
            div()
                .text_size(px(FS_LG))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(TEXT))
                .child(text.into()),
        )
}

pub fn muted(text: impl Into<gpui::SharedString>) -> Div {
    div()
        .text_size(px(FS_SM))
        .text_color(rgb(TEXT_MUTED))
        .child(text.into())
}

pub fn faint(text: impl Into<gpui::SharedString>) -> Div {
    div()
        .text_size(px(FS_XS))
        .text_color(rgb(TEXT_FAINT))
        .child(text.into())
}

pub fn badge(text: impl Into<gpui::SharedString>, fg: u32, bg: u32) -> Div {
    div()
        .px(px(7.))
        .py(px(2.))
        .rounded(px(R_SM))
        .bg(rgb(bg))
        .text_size(px(FS_XS))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(fg))
        .whitespace_nowrap()
        .child(text.into())
}

/// 分类标签：颜色按 `theme::tag_color` 的关键字规则取。
pub fn tag(text: impl Into<gpui::SharedString>) -> Div {
    let text = text.into();
    let (fg, bg) = tag_color(text.as_ref());
    badge(text, fg, bg)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Btn {
    Primary,
    Subtle,
    Ghost,
    Danger,
}

fn btn_surface(kind: Btn) -> Div {
    let base = div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .h(px(30.))
        .px(px(13.))
        .rounded(px(R_MD))
        .text_size(px(FS_BASE))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .cursor_pointer();

    match kind {
        Btn::Primary => base
            .bg(linear_gradient(
                100.,
                linear_color_stop(rgb(ACCENT), 0.),
                linear_color_stop(rgb(ACCENT_DEEP), 1.),
            ))
            .text_color(rgb(0xFFFFFF))
            .hover(|s| s.bg(rgb(ACCENT_HOVER))),
        Btn::Subtle => base
            .bg(rgb(RAISED))
            .border_1()
            .border_color(rgb(BORDER_STRONG))
            .text_color(rgb(TEXT))
            .hover(|s| s.bg(rgb(PANEL_HOVER)).border_color(rgb(ACCENT))),
        Btn::Ghost => base
            .text_color(rgb(TEXT_MUTED))
            .hover(|s| s.bg(rgb(PANEL_HOVER)).text_color(rgb(TEXT))),
        Btn::Danger => base
            .bg(rgb(DANGER_SOFT))
            .border_1()
            .border_color(rgb(DANGER))
            .text_color(rgb(DANGER))
            .hover(|s| s.bg(rgb(DANGER_HOVER)).border_color(rgb(DANGER)).text_color(rgb(DANGER))),
    }
}

pub fn btn(text: impl Into<gpui::SharedString>, kind: Btn) -> Div {
    btn_surface(kind).child(text.into())
}

/// 带图标的按钮（图标在左）。
pub fn btn_icon(
    text: impl Into<gpui::SharedString>,
    icon_name: &'static str,
    kind: Btn,
) -> Div {
    let color = match kind {
        Btn::Primary => 0xFFFFFF,
        Btn::Danger => DANGER,
        Btn::Subtle => TEXT,
        Btn::Ghost => TEXT_MUTED,
    };
    btn_surface(kind)
        .child(icon(icon_name, 14., color))
        .child(text.into())
}

/// 只有图标的方形按钮，用于工具栏。
pub fn icon_button(name: &'static str, color: u32) -> Div {
    div()
        .size(px(30.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(R_MD))
        .cursor_pointer()
        .text_color(rgb(color))
        .hover(|s| s.bg(rgb(PANEL_HOVER)))
        .child(icon(name, 16., color))
}

pub fn chip(text: impl Into<gpui::SharedString>, active: bool) -> Div {
    let text: gpui::SharedString = text.into();
    let base = div()
        .px(px(10.))
        .h(px(26.))
        .flex()
        .items_center()
        .rounded(px(R_SM))
        .text_size(px(FS_SM))
        .cursor_pointer();
    if active {
        base.bg(rgb(ACCENT_SOFT))
            .text_color(rgb(ACCENT_HOVER))
            .font_weight(FontWeight::MEDIUM)
            .child(text)
    } else {
        base.text_color(rgb(TEXT_MUTED))
            .hover(|s| s.bg(rgb(PANEL_HOVER)).text_color(rgb(TEXT)))
            .child(text)
    }
}

/// 侧边栏导航项：图标 + 文字，选中时左侧一道强调色竖条。
pub fn nav_item(icon_name: &'static str, label: &'static str, active: bool) -> Div {
    let base = div()
        .relative()
        .flex()
        .items_center()
        .gap(px(10.))
        .h(px(36.))
        .px(px(10.))
        .rounded(px(R_MD))
        .text_size(px(FS_BASE))
        .cursor_pointer();

    if active {
        base.bg(linear_gradient(
            90.,
            linear_color_stop(rgb(ACCENT_SOFT), 0.),
            linear_color_stop(rgb(PANEL), 1.),
        ))
        .border_1()
        .border_color(rgb(0x22324F))
        .text_color(rgb(TEXT))
        .font_weight(FontWeight::MEDIUM)
        .child(icon(icon_name, 16., ACCENT_HOVER))
        .child(label)
    } else {
        base.text_color(rgb(TEXT_MUTED))
            .hover(|s| s.bg(rgb(PANEL)).text_color(rgb(TEXT)))
            .child(icon(icon_name, 16., TEXT_FAINT))
            .child(label)
    }
}

/// 只读路径框：等宽字体、单行省略。
pub fn path_box(text: impl Into<gpui::SharedString>) -> Div {
    div()
        .flex_1()
        .min_w(px(0.))
        .h(px(32.))
        .flex()
        .items_center()
        .px(px(10.))
        .rounded(px(R_MD))
        .bg(rgb(BG_SOFT))
        .border_1()
        .border_color(rgb(BORDER))
        .font_family(MONO_FONT)
        .text_size(px(FS_SM))
        .text_color(rgb(TEXT_MUTED))
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .child(text.into())
}

/// 不可点击的按钮（版本不符 / 有任务在执行）。
pub fn btn_disabled(text: impl Into<gpui::SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .h(px(30.))
        .px(px(13.))
        .rounded(px(R_MD))
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(BORDER))
        .text_size(px(FS_BASE))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .text_color(rgb(TEXT_FAINT))
        .child(text.into())
}

/// 带图标的禁用按钮，和 `btn_icon` 的图标位置保持一致。
pub fn btn_disabled_icon(text: impl Into<gpui::SharedString>, icon_name: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .h(px(30.))
        .px(px(13.))
        .rounded(px(R_MD))
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(BORDER))
        .text_size(px(FS_BASE))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .text_color(rgb(TEXT_FAINT))
        .child(icon(icon_name, 14., TEXT_FAINT))
        .child(text.into())
}

/// 细进度条：`pct` 取 0~100（安装/下载时给用户一个「还在动」的信号）。
pub fn progress_bar(pct: u32) -> Div {
    let ratio = pct.min(100) as f32 / 100.0;
    div()
        .h(px(6.))
        .w_full()
        .rounded_full()
        .bg(rgb(RAISED))
        .overflow_hidden()
        .child(
            div()
                .h(px(6.))
                .w(gpui::relative(ratio.max(0.02)))
                .rounded_full()
                .bg(linear_gradient(
                    90.,
                    linear_color_stop(rgb(ACCENT), 0.),
                    linear_color_stop(rgb(VIOLET), 1.),
                )),
        )
}

/// 大数字 + 说明的小统计块（首页横幅里用）。
pub fn stat_block(
    icon_name: &'static str,
    value: impl Into<gpui::SharedString>,
    label: impl Into<gpui::SharedString>,
    color: u32,
) -> Div {
    row()
        .flex_1()
        .min_w(px(0.))
        .gap(px(8.))
        .child(
            div()
                .size(px(28.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(R_MD))
                .bg(rgb(BG_SOFT))
                .border_1()
                .border_color(rgb(BORDER))
                .child(icon(icon_name, 14., color)),
        )
        .child(
            col()
                .flex_1()
                .min_w(px(0.))
                .gap(px(0.))
                .child(
                    div()
                        .w_full()
                        .text_size(px(FS_BASE))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(value.into()),
                )
                .child(
                    div()
                        .w_full()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(faint(label)),
                ),
        )
}

/// 本地生成的二维码：直接画成黑白 PNG，避免 gpui 单色 svg() 把整张图染黑。
pub fn qrcode(data: &str, size: f32) -> Div {
    let card_style = || {
        div()
            .w(px(size))
            .h(px(size))
            .rounded(px(R_SM))
            .bg(rgb(0xFFFFFF))
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
    };

    let Ok(code) = QrCode::new(data) else {
        return card_style().p(px(8.)).child(
            div()
                .text_size(px(FS_XS))
                .text_color(rgb(TEXT_MUTED))
                .child("二维码生成失败"),
        );
    };
    let width = code.width();
    let colors = code.to_colors();
    // PNG 只画模块本身；静区完全交给白卡内边距，避免“两层白边”。
    // 预留 4 模块静区后取最大整数模块尺寸，保证黑块尽量大且不出现半像素。
    let cell = (size / (width + 8) as f32).floor().max(1.0) as u32;
    let pixel_size = width as u32 * cell;
    let pad = (size - pixel_size as f32) / 2.0;
    let mut bitmap = RgbaImage::from_pixel(pixel_size, pixel_size, Rgba([255, 255, 255, 255]));
    for (y, row) in colors.chunks(width).enumerate() {
        for (x, color) in row.iter().enumerate() {
            if !matches!(color, Color::Dark) {
                continue;
            }
            let ox = x as u32 * cell;
            let oy = y as u32 * cell;
            for dy in 0..cell {
                for dx in 0..cell {
                    bitmap.put_pixel(ox + dx, oy + dy, Rgba([0, 0, 0, 255]));
                }
            }
        }
    }
    let mut png = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(bitmap)
        .write_to(&mut png, ImgFormat::Png)
        .expect("encode qr png");
    let source = gpui::Image::from_bytes(gpui::ImageFormat::Png, png.into_inner());
    card_style().p(px(pad)).child(
        gpui::img(Arc::new(source))
            .w(px(pixel_size as f32))
            .h(px(pixel_size as f32))
            .flex_shrink_0(),
    )
}
