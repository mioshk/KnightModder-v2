//! 通用小组件。除 `icon()` 返回 `Svg` 外，其余全部返回 `Div`，调用方可以继续接
//! `.id()` / `.on_click()`。
//!
//! gpui 没有内置 Button/Label，Zed 的做法也是用 div 拼样式，这里保持一致：
//! 靠 1px 描边、背景层级和少量渐变区分层次，圆角 6–12px，图标统一 16px 描边。

use std::io::Cursor;
use std::sync::{Arc, Mutex};

use gpui::{
    div, fill, linear_color_stop, linear_gradient, point, prelude::*, px, App, Bounds,
    Div, Element, FontWeight, GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, ScrollHandle, Stateful, Style,
    Svg, Window,
};
use image::{DynamicImage, ImageFormat as ImgFormat, Rgba, RgbaImage};
use qrcode::{Color, QrCode};

use crate::state::DownloadTask;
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

/// 两个在线模组页共用的搜索/操作工具栏容器：面板底色 + 边框，不带圆角。
/// 调用方按顺序放两行：首行搜索框，第二行操作按钮。
pub(crate) fn online_toolbar() -> Div {
    div()
        .flex()
        .flex_col()
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(BORDER))
        .p(px(10.))
        .gap(px(8.))
}

/// 可拖动的纵向滚动条。
///
/// gpui 0.2 的 `overflow_y_scroll` 只预留滚动条宽度，不负责绘制/拖动，
/// 所以这里自己画一个轻量滚动条；关键是同时往 prepaint 里塞一个真实 hitbox，
/// 这样鼠标按下才会命中滚动条而不是穿透到列表行。
pub struct Scrollbar {
    handle: ScrollHandle,
    /// 只用来量滚动条轨道位置；虚拟列表的内部 handle 边界会把轨道压到行内容上。
    bounds_handle: ScrollHandle,
    drag: Arc<Mutex<Option<ScrollbarDrag>>>,
}

/// 一次拖动的起点快照。拖动期间列表高度/最大偏移可能变化，固定住它们滑块才不会乱跳。
#[derive(Clone, Copy)]
pub struct ScrollbarDrag {
    start_y: f32,
    start_offset: f32,
    max_offset: f32,
    travel: f32,
}

impl Scrollbar {
    pub fn new(handle: ScrollHandle, drag: Arc<Mutex<Option<ScrollbarDrag>>>) -> Self {
        Self::new_with_bounds(handle.clone(), handle, drag)
    }

    /// 滚动位置来自 `handle`，轨道几何来自 `bounds_handle`。
    /// 虚拟列表的 base handle 只包含内容区，直接拿来画轨道会压住列表行。
    pub fn new_with_bounds(
        handle: ScrollHandle,
        bounds_handle: ScrollHandle,
        drag: Arc<Mutex<Option<ScrollbarDrag>>>,
    ) -> Self {
        Self {
            handle,
            bounds_handle,
            drag,
        }
    }
}

#[derive(Clone)]
pub struct ScrollbarGeometry {
    thumb: Bounds<Pixels>,
    track: Bounds<Pixels>,
    hitbox: Hitbox,
    max_offset: f32,
    travel: f32,
    thumb_height: f32,
}

impl IntoElement for Scrollbar {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Scrollbar {
    type RequestLayoutState = ();
    type PrepaintState = Option<ScrollbarGeometry>;

    fn id(&self) -> Option<gpui::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = px(0.).into();
        style.size.height = px(0.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
        let bounds = self.bounds_handle.bounds();
        let viewport = f32::from(bounds.size.height);
        let max = f32::from(self.handle.max_offset().height);
        if viewport <= 0. || max <= 0. {
            return None;
        }

        let inset = 2.;
        let track_height = viewport - inset * 2.;
        if track_height <= 0. {
            return None;
        }
        let ratio = viewport / (viewport + max);
        let thumb_height = (track_height * ratio).max(28.).min(track_height);
        let travel = track_height - thumb_height;
        if thumb_height <= 0. || travel <= 0. {
            return None;
        }

        let progress = (-f32::from(self.handle.offset().y) / max).clamp(0., 1.);
        let track_top = bounds.top() + px(inset);
        let x1 = bounds.right() - px(10.);
        let x2 = bounds.right() - px(2.);
        let thumb_top = track_top + px(travel * progress);
        let track = Bounds::from_corners(
            point(x1, track_top),
            point(x2, track_top + px(track_height)),
        );
        let thumb = Bounds::from_corners(
            point(x1, thumb_top),
            point(x2, thumb_top + px(thumb_height)),
        );

        // 这块 hitbox 让滚动条成为真正可命中的控件；BlockMouseExceptScroll 保留滚轮滚动列表。
        let hitbox = window.insert_hitbox(track, HitboxBehavior::BlockMouseExceptScroll);
        Some(ScrollbarGeometry {
            thumb,
            track,
            hitbox,
            max_offset: max,
            travel,
            thumb_height,
        })
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        _cx: &mut App,
    ) {
        let Some(geometry) = prepaint.clone() else {
            return;
        };

        // 轨道宽 8px，半径取 4px 让两端正好是半圆，和圆角列表卡片不再冲突。
        window.paint_quad(fill(geometry.track, rgba(0xFFFFFF0C)).corner_radii(px(4.)));
        window.paint_quad(fill(geometry.thumb, rgba(0x9AB4FF66)).corner_radii(px(4.)));

        let view = window.current_view();
        let handle = self.handle.clone();
        let drag = self.drag.clone();
        let down_geometry = geometry.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if !phase.bubble()
                || event.button != MouseButton::Left
                || !down_geometry.hitbox.is_hovered(window)
                || !down_geometry.track.contains(&event.position)
            {
                return;
            }

            let max = down_geometry.max_offset;
            let travel = down_geometry.travel;
            let mut start_offset = f32::from(handle.offset().y);
            if !down_geometry.thumb.contains(&event.position) && travel > 0. {
                // 点击轨道：先把滑块跳到点击位置，再按普通拖动处理。
                let click_y = f32::from(event.position.y - down_geometry.track.top());
                let progress = ((click_y - down_geometry.thumb_height / 2.) / travel).clamp(0., 1.);
                start_offset = -progress * max;
                handle.set_offset(point(handle.offset().x, px(start_offset)));
            }
            *drag.lock().unwrap() = Some(ScrollbarDrag {
                start_y: f32::from(event.position.y),
                start_offset,
                max_offset: max,
                travel,
            });
            cx.stop_propagation();
            cx.notify(view);
            window.refresh();
        });

        let handle = self.handle.clone();
        let drag = self.drag.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if !phase.bubble() || !event.dragging() {
                return;
            }
            let Some(state) = *drag.lock().unwrap() else {
                return;
            };
            let delta = f32::from(event.position.y) - state.start_y;
            let next = dragged_offset(state.start_offset, delta, state.max_offset, state.travel);
            handle.set_offset(point(handle.offset().x, px(next)));
            cx.notify(view);
            window.refresh();
        });

        let drag = self.drag.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if !phase.bubble() || event.button != MouseButton::Left {
                return;
            }
            if drag.lock().unwrap().take().is_some() {
                cx.stop_propagation();
                cx.notify(view);
                window.refresh();
            }
        });
    }
}

/// 把鼠标纵向位移换算成滚动偏移。GPUI 的 `ScrollHandle` 向下滚动为负值。
fn dragged_offset(start_offset: f32, delta: f32, max_offset: f32, travel: f32) -> f32 {
    if max_offset <= 0. || travel <= 0. {
        return start_offset.min(0.).max(-max_offset);
    }
    (start_offset - delta / travel * max_offset)
        .min(0.)
        .max(-max_offset)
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

/// 筛选复选框：空框是圆角描边方块，勾选是绿色填充 + 白色矢量勾。
/// 不用字体里的 ■/☐，避免字形粗细、圆角和基线跟参考图对不上。
pub fn filter_checkbox(checked: bool) -> Div {
    div()
        .size(px(14.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(3.))
        .border_1()
        .border_color(rgb(if checked { SUCCESS } else { BORDER_STRONG }))
        .when(checked, |d| d.bg(rgb(SUCCESS)))
        .when(!checked, |d| d.bg(rgb(PANEL)))
        .when(checked, |d| d.child(icon("check", 10., TEXT)))
}

/// 其他筛选项的两态方框：分区/分类行在 app.rs 里按 Thunderstore 原样单独绘制。
#[derive(Clone, Copy)]
pub enum FilterMark {
    None,
    CheckOn,
}

pub fn filter_item(label: impl Into<gpui::SharedString>, mark: FilterMark) -> Div {
    let checked = matches!(mark, FilterMark::CheckOn);
    div()
        .w_full()
        .min_h(px(30.))
        .px(px(10.))
        .py(px(6.))
        .rounded(px(R_SM))
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(8.))
        .text_size(px(FS_SM))
        .text_color(rgb(if checked { TEXT } else { TEXT_MUTED }))
        .when(checked, |d| d.bg(rgb(SUCCESS_SOFT)))
        .when(!checked, |d| d.hover(|s| s.bg(rgb(PANEL_HOVER))))
        .child(filter_checkbox(checked))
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

/// 已安装依赖的小标记：绿色实心圆 + 白色勾选，不占用文字宽度。
pub fn installed_dot() -> Div {
    div()
        .size(px(16.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(rgb(SUCCESS))
        .flex_shrink_0()
        .child(icon("check", 10., 0xFFFFFF))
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
    Warning,
    Danger,
}

/// 所有按钮共用的尺寸与圆角，保证 Primary / Warning / Subtle / Disabled 视觉统一。
fn btn_shape() -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .h(px(30.))
        .px(px(14.))
        .rounded(px(R_MD))
        .text_size(px(FS_BASE))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
}

fn btn_surface(kind: Btn) -> Div {
    let base = btn_shape().cursor_pointer();

    match kind {
        Btn::Primary => base
            .bg(linear_gradient(
                110.,
                linear_color_stop(rgb(ACCENT), 0.),
                linear_color_stop(rgb(ACCENT_DEEP), 1.),
            ))
            .border_1()
            .border_color(rgb(ACCENT_HOVER))
            .text_color(rgb(0xFFFFFF))
            .hover(|s| {
                s.bg(linear_gradient(
                    110.,
                    linear_color_stop(rgb(ACCENT_HOVER), 0.),
                    linear_color_stop(rgb(ACCENT), 1.),
                ))
            }),
        Btn::Warning => base
            .bg(linear_gradient(
                110.,
                linear_color_stop(rgb(ORANGE), 0.),
                linear_color_stop(rgb(ORANGE_DEEP), 1.),
            ))
            .border_1()
            .border_color(rgb(ORANGE_HOVER))
            .text_color(rgb(0xFFFFFF))
            .hover(|s| {
                s.bg(linear_gradient(
                    110.,
                    linear_color_stop(rgb(ORANGE_HOVER), 0.),
                    linear_color_stop(rgb(ORANGE), 1.),
                ))
                .border_color(rgb(WARNING))
            }),
        Btn::Danger => base
            .bg(linear_gradient(
                110.,
                linear_color_stop(rgb(DANGER), 0.),
                linear_color_stop(rgb(DANGER_DEEP), 1.),
            ))
            .border_1()
            .border_color(rgb(DANGER))
            .text_color(rgb(0xFFFFFF))
            .hover(|s| s.bg(rgb(DANGER)).border_color(rgb(DANGER))),
        Btn::Subtle => base
            .bg(linear_gradient(
                180.,
                linear_color_stop(rgb(RAISED), 0.),
                linear_color_stop(rgb(PANEL), 1.),
            ))
            .border_1()
            .border_color(rgb(BORDER_STRONG))
            .text_color(rgb(TEXT))
            .hover(|s| s.bg(rgb(PANEL_HOVER)).border_color(rgb(ACCENT))),
        Btn::Ghost => base
            .text_color(rgb(TEXT_MUTED))
            .hover(|s| s.bg(rgb(PANEL_HOVER)).text_color(rgb(TEXT))),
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
        Btn::Primary | Btn::Warning | Btn::Danger => 0xFFFFFF,
        Btn::Subtle => TEXT,
        Btn::Ghost => TEXT_MUTED,
    };
    btn_surface(kind)
        .child(icon(icon_name, 14., color))
        .child(text.into())
}

/// 只有图标的方形按钮，用于工具栏。
pub fn icon_button(name: &'static str, color: u32) -> Div {
    btn_shape()
        .w(px(30.))
        .px(px(0.))
        .cursor_pointer()
        .bg(rgb(RAISED))
        .border_1()
        .border_color(rgb(BORDER_STRONG))
        .text_color(rgb(color))
        .hover(|s| s.bg(rgb(PANEL_HOVER)).border_color(rgb(ACCENT)))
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
    btn_shape()
        .bg(rgb(BG_SOFT))
        .border_1()
        .border_color(rgb(BORDER))
        .text_color(rgb(TEXT_FAINT))
        .child(text.into())
}

/// 带图标的禁用按钮，和 `btn_icon` 的图标位置保持一致。
pub fn btn_disabled_icon(text: impl Into<gpui::SharedString>, icon_name: &'static str) -> Div {
    btn_shape()
        .bg(rgb(BG_SOFT))
        .border_1()
        .border_color(rgb(BORDER))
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

/// 状态文字 + 百分比共用一行：阶段文字完整显示不截断，百分比仍靠右。
pub fn progress_label(status: impl Into<gpui::SharedString>, pct: u32) -> Div {
    row()
        .w_full()
        .gap(px(6.))
        .items_center()
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(FS_XS))
                .text_color(rgb(TEXT_MUTED))
                .whitespace_nowrap()
                .child(status.into()),
        )
        .child(div().flex_1().min_w(px(0.)))
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(FS_XS))
                .text_color(rgb(ACCENT))
                .child(format!("{pct}%")),
        )
}

/// 两游戏行内下载进度统一组件：状态行（含百分比）+ 进度条。
/// 直接收任务，阶段文字用 `stage_text()`（不带百分比），百分比只在这里显示一次。
pub fn task_progress(task: &DownloadTask) -> Div {
    let pct = task.percent();
    col()
        .w_full()
        .gap(px(4.))
        .child(progress_label(task.stage_text(), pct))
        .child(progress_bar(pct))
}

/// 首页路径设置行：图标 + 固定宽度标签 + 只读路径 + 一组操作按钮。
pub fn path_setting_row(
    label: &'static str,
    icon_name: &'static str,
    color: u32,
    path: impl Into<gpui::SharedString>,
    actions: Vec<Stateful<Div>>,
) -> Div {
    let mut line = row()
        .gap(px(8.))
        .child(icon(icon_name, 14., color))
        .child(
            div()
                .w(px(84.))
                .flex_shrink_0()
                .text_size(px(FS_SM))
                .text_color(rgb(TEXT_MUTED))
                .whitespace_nowrap()
                .child(label),
        )
        .child(path_box(path));
    for action in actions {
        line = line.child(action);
    }
    line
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

#[cfg(test)]
mod tests {
    use super::dragged_offset;
    use crate::theme::SCROLL_GUTTER;

    #[test]
    fn solid_buttons_use_unified_surface() {
        let src = include_str!("widgets.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);

        let shape_start = code.find("fn btn_shape(").expect("应有按钮统一外形");
        let shape_end = code.find("fn btn_surface(").expect("应有按钮样式入口");
        let shape = &code[shape_start..shape_end];
        assert!(shape.contains(".h(px(30.))"));
        assert!(shape.contains(".rounded(px(R_MD))"));
        assert!(shape.contains(".font_weight(FontWeight::MEDIUM)"));

        let start = shape_end;
        let end = code.find("pub fn btn(").expect("应有按钮组件");
        let block = &code[start..end];
        let names = [
            "Btn::Primary",
            "Btn::Warning",
            "Btn::Danger",
            "Btn::Subtle",
            "Btn::Ghost",
        ];
        let positions: Vec<usize> = names
            .iter()
            .map(|name| block.find(name).unwrap_or_else(|| panic!("缺少 {name}")))
            .collect();
        for index in 0..3 {
            let solid = names[index];
            let variant = &block[positions[index]..positions[index + 1]];
            assert!(variant.contains("linear_gradient("), "{solid} 应为实心渐变");
            assert!(variant.contains(".border_1()"), "{solid} 应有统一描边");
            assert!(variant.contains(".text_color(rgb(0xFFFFFF))"), "{solid} 应为白色文字");
        }
        assert!(block.contains("linear_color_stop(rgb(ORANGE), 0.)"));
        assert!(block.contains("linear_color_stop(rgb(ORANGE_DEEP), 1.)"));
        assert!(!block.contains("bg(rgb(ORANGE_SOFT))"), "更新按钮不能再是软底描边");

        let icon_start = code.find("pub fn btn_icon(").expect("应有图标按钮组件");
        let icon_end = code.find("pub fn icon_button(").expect("应有纯图标按钮组件");
        let icon_block = &code[icon_start..icon_end];
        assert!(
            icon_block.contains("Btn::Primary | Btn::Warning | Btn::Danger => 0xFFFFFF"),
            "实心按钮图标必须统一为白色"
        );
    }

    #[test]
    fn progress_label_keeps_status_whole_and_percent() {
        let src = include_str!("widgets.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let start = code.find("pub fn progress_label(").expect("应有共用状态文字组件");
        let end = code.find("pub fn task_progress(").expect("应有共用进度组件");
        let block = &code[start..end];
        assert!(
            !block.contains("text_ellipsis()"),
            "阶段文字不能被省略号截断"
        );
        assert!(block.contains("whitespace_nowrap()"), "阶段文字须完整单行显示");
        assert!(block.contains(".min_w(px(0.))"), "中间弹性列负责吸收剩余宽度");
        assert!(block.contains("format!(\"{pct}%\")"), "百分比须独立显示");
        assert!(block.contains(".flex_shrink_0()"), "百分比不可被压缩");

        let start = code.find("pub fn task_progress(").expect("应有共用进度组件");
        let end = code[start..]
            .find("\n}\n")
            .map(|offset| start + offset + 3)
            .unwrap_or(code.len());
        let block = &code[start..end];
        assert!(block.contains("task.stage_text()"), "状态行只用阶段文字");
        assert!(
            !block.contains("status_text()"),
            "进度组件不能再拿带百分比的状态文字，否则会出现两个百分比"
        );
    }

    #[test]
    fn scrollbar_drag_maps_pixels_to_scroll_offset() {
        // 鼠标往下拖（delta > 0）应该让 offset 更负，也就是列表向下滚动。
        assert_eq!(dragged_offset(-500., 100., 1000., 200.), -1000.);
        // 鼠标往上拖（delta < 0）应该回到顶部方向。
        assert_eq!(dragged_offset(-500., -100., 1000., 200.), 0.);
    }

    #[test]
    fn scrollbar_drag_stays_inside_scroll_range() {
        assert_eq!(dragged_offset(-900., 500., 1000., 200.), -1000.);
        assert_eq!(dragged_offset(-100., -500., 1000., 200.), 0.);
        assert_eq!(dragged_offset(-300., 50., 0., 200.), 0.);
    }

    #[test]
    fn custom_scrollbar_lists_reserve_right_gutter() {
        assert!(
            SCROLL_GUTTER > 10.0,
            "滚动条占用右侧 10px，留白必须更大"
        );
        for src in [
            include_str!("pages/local.rs"),
            include_str!("pages/silksong.rs"),
            include_str!("pages/online.rs"),
            include_str!("pages/detail.rs"),
        ] {
            let code = src.split("#[cfg(test)]").next().unwrap_or(src);
            if code.contains("Scrollbar::new(") || code.contains("Scrollbar::new_with_bounds(") {
                assert!(
                    code.contains(".pr(px(SCROLL_GUTTER))"),
                    "使用自定义滚动条的列表必须预留右侧留白"
                );
            }
        }
        let widgets = include_str!("widgets.rs");
        assert!(
            widgets.contains("pub fn new_with_bounds(")
                && widgets.contains("let bounds = self.bounds_handle.bounds()"),
            "滚动条必须支持用独立 handle 取几何，避免虚拟列表内容区压住轨道"
        );
        assert!(
            widgets.contains(".corner_radii(px(4.))"),
            "轨道和滑块必须是两端半圆的胶囊形"
        );
    }
}
