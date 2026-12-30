//! 通用小组件。除 `icon()` 返回 `Svg` 外，其余全部返回 `Div`，调用方可以继续接
//! `.id()` / `.on_click()`。
//!
//! gpui 没有内置 Button/Label，Zed 的做法也是用 div 拼样式，这里保持一致：
//! 视觉对齐 SpaceKnife A2：扁平填色 + 1px 细描边，控件圆角 6px、面板 8px，
//! 图标统一 16px 描边；事件、id 与状态逻辑全部留在调用方。

use std::io::Cursor;
use std::sync::{Arc, Mutex};

use gpui::{
    div, fill, linear_color_stop, linear_gradient, point, prelude::*, px, radians, Animation,
    AnimationExt, App, Bounds, BoxShadow, Div, Element, FontWeight, GlobalElementId, Hitbox,
    HitboxBehavior, InspectorElementId, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, ScrollHandle, Stateful, Style, Svg, Transformation, Window,
};
use image::{DynamicImage, ImageFormat as ImgFormat, Rgba, RgbaImage};
use qrcode::{Color, QrCode};

use crate::state::DownloadTask;
use crate::theme::*;

/// 描边图标（16×16 SVG，颜色走 `currentColor`）。
pub fn icon(name: &str, size: f32, color: u32) -> Svg {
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

        // 保留空洞骑士原来的淡轨道 + 冷蓝半透明滑块；悬停/拖动只略微提亮。
        let thumb_hovered = geometry.hitbox.is_hovered(window)
            || self.drag.lock().map(|drag| drag.is_some()).unwrap_or(false);
        window.paint_quad(fill(geometry.track, rgba(0xFFFFFF0C)).corner_radii(px(4.)));
        window.paint_quad(
            fill(
                geometry.thumb,
                rgba(with_alpha(
                    if thumb_hovered {
                        SCROLL_THUMB_HOVER
                    } else {
                        SCROLL_THUMB
                    },
                    0x66,
                )),
            )
            .corner_radii(px(4.)),
        );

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
        .min_w(px(196.))
        .max_h(px(380.))
        .p(px(6.))
        .bg(rgb(RAISED))
        .border_1()
        .border_color(rgb(BORDER_STRONG))
        .rounded(px(10.))
        .flex()
        .flex_col()
        .gap(px(3.))
}

pub fn dropdown_item(label: impl Into<gpui::SharedString>, active: bool) -> Div {
    div()
        .w_full()
        .px(px(12.))
        .py(px(9.))
        .rounded(px(R_MD))
        .cursor_pointer()
        .text_size(px(FS_BASE))
        .text_color(rgb(if active { ACCENT_HOVER } else { TEXT_MUTED }))
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
        .when(active, |d| {
            d.hover(|s| {
                s.bg(rgba(0xFFFFFF00))
                    .text_color(rgb(ACCENT_HOVER))
            })
        })
        .when(!active, |d| {
            d.hover(|s| s.bg(rgb(PANEL_HOVER)).text_color(rgb(TEXT)))
        })
        .child(label.into())
}

/// 筛选复选框：16×16 圆角 5，勾选为 SUCCESS 实底 + INSTALLED_FG 对勾。
pub fn filter_checkbox(checked: bool) -> Div {
    div()
        .size(px(16.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(5.))
        .border_1()
        .border_color(rgb(if checked { SUCCESS } else { BORDER_STRONG }))
        .when(checked, |d| d.bg(rgb(SUCCESS)))
        .when(!checked, |d| d.bg(rgb(PANEL)))
        .when(checked, |d| d.child(icon("check", 11., INSTALLED_FG)))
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
        .min_h(px(36.))
        .px(px(10.))
        .py(px(7.))
        .rounded(px(R_MD))
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(10.))
        .text_size(px(FS_BASE))
        .text_color(rgb(if checked { TEXT } else { TEXT_MUTED }))
        .when(checked, |d| d.bg(rgb(SUCCESS_SOFT)))
        .when(!checked, |d| {
            d.hover(|s| s.bg(rgb(PANEL_HOVER)).text_color(rgb(TEXT)))
        })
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

/// 通过 / 已应用状态圆点：固定使用空洞骑士的绿色，丝之歌主题下不映射成莓果粉。
pub fn ok_dot() -> Div {
    div()
        .size(px(6.))
        .rounded_full()
        .bg(raw_rgb(SUCCESS))
        .flex_shrink_0()
}

/// 软件内统一 toast 样式：与插件页 toast 一致（深色半透明胶囊 + 蓝色圆点 + 投影）。
pub fn toast_pill(text: impl Into<gpui::SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .flex_shrink_0()
        .pt(px(9.))
        .pb(px(9.))
        .pl(px(13.))
        .pr(px(16.))
        .rounded(px(999.))
        .bg(gpui::rgba(0x151C29F0))
        .border_1()
        .border_color(gpui::rgba(0xFFFFFF1A))
        .text_size(px(FS_SM))
        .font_weight(FontWeight::MEDIUM)
        .text_color(gpui::rgb(0xE9EEF8))
        .whitespace_nowrap()
        .shadow(vec![BoxShadow {
            color: gpui::rgba(0x00000073).into(),
            offset: point(px(0.), px(10.)),
            blur_radius: px(30.),
            spread_radius: px(0.),
        }])
        .child(
            div()
                .size(px(6.))
                .rounded_full()
                .bg(gpui::rgb(0x5B8CFF))
                .flex_shrink_0(),
        )
        .child(text.into())
}

/// 彩色首字方块：没有封面图时当占位图标用。
pub fn icon_tile(text: impl Into<gpui::SharedString>, size: f32) -> Div {
    div()
        .size(px(size))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(R_MD))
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
        .px(px(6.))
        .py(px(1.))
        .rounded(px(R_SM))
        .bg(rgb(bg))
        .font_family(MONO_FONT)
        .text_size(px(FS_XS))
        .font_weight(FontWeight::NORMAL)
        .text_color(rgb(fg))
        .whitespace_nowrap()
        .child(text.into())
}

/// 已安装依赖的小标记：成功色实心圆 + 深色勾选，不占用文字宽度。
pub fn installed_dot() -> Div {
    div()
        .size(px(16.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(rgb(SUCCESS))
        .flex_shrink_0()
        .child(icon("check", 10., INSTALLED_FG))
}

/// 细节 UI 的固定语义色板：标签、状态胶囊与按钮共用。
/// 颜色含义固定，不随空洞骑士 / 丝之歌主题映射；只有 Neutral 跟随主题表面色。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Green,
    Amber,
    Red,
    Blue,
    Violet,
    /// 笔记专属：与详情页笔记按钮同色，跟随主题强调色（HK 蓝 / SS 红）。
    Note,
    Cyan,
    Teal,
    Pink,
    Orange,
    Neutral,
}

impl Tone {
    pub fn fg_hex(self) -> u32 {
        match self {
            Tone::Green => ST_GREEN,
            Tone::Amber => ST_AMBER,
            Tone::Red => ST_RED,
            Tone::Blue => ST_BLUE,
            Tone::Violet => ST_VIOLET,
            Tone::Note => RAIL_ICON,
            Tone::Cyan => ST_CYAN,
            Tone::Teal => ST_TEAL,
            Tone::Pink => ST_PINK,
            Tone::Orange => ST_ORANGE,
            Tone::Neutral => TEXT_MUTED,
        }
    }

    /// (前景, 柔色底, 描边)。彩色语义固定使用原始色值，Neutral 跟随主题表面。
    pub fn colors(self) -> (gpui::Rgba, gpui::Rgba, gpui::Rgba) {
        let raw = |fg: u32, bg: u32, bd: u32| (raw_rgb(fg), raw_rgb(bg), raw_rgb(bd));
        match self {
            Tone::Green => raw(ST_GREEN, ST_GREEN_BG, ST_GREEN_BD),
            Tone::Amber => raw(ST_AMBER, ST_AMBER_BG, ST_AMBER_BD),
            Tone::Red => raw(ST_RED, ST_RED_BG, ST_RED_BD),
            Tone::Blue => raw(ST_BLUE, ST_BLUE_BG, ST_BLUE_BD),
            Tone::Violet => raw(ST_VIOLET, ST_VIOLET_BG, ST_VIOLET_BD),
            Tone::Note => (
                rgb(RAIL_ICON),
                rgb(ACCENT_SOFT),
                rgba(with_alpha(ACCENT, 0x73)),
            ),
            Tone::Cyan => raw(ST_CYAN, ST_CYAN_BG, ST_CYAN_BD),
            Tone::Teal => raw(ST_TEAL, ST_TEAL_BG, ST_TEAL_BD),
            Tone::Pink => raw(ST_PINK, ST_PINK_BG, ST_PINK_BD),
            Tone::Orange => raw(ST_ORANGE, ST_ORANGE_BG, ST_ORANGE_BD),
            Tone::Neutral => (rgb(TEXT_MUTED), rgb(RAISED), rgb(BORDER_STRONG)),
        }
    }

    /// 筛选胶囊上的状态圆点：彩色语义用原始色，Neutral 用弱化灰。
    pub fn dot_rgba(self) -> gpui::Rgba {
        match self {
            Tone::Neutral => rgb(TEXT_FAINT),
            Tone::Note => rgb(RAIL_ICON),
            other => raw_rgb(other.fg_hex()),
        }
    }
}

/// 不随主题映射的图标（固定语义色）。
pub fn icon_fixed(name: &str, size: f32, color: u32) -> Svg {
    gpui::svg()
        .path(format!("icons/{name}.svg"))
        .w(px(size))
        .h(px(size))
        .flex_shrink_0()
        .text_color(raw_rgb(color))
}

/// 旋转圆环加载指示器：与设计稿「安装中」按钮一致，0.9 秒一圈循环旋转。
pub fn spinner(size: f32, color: u32) -> impl IntoElement {
    icon_fixed("spinner", size, color).with_animation(
        "spinner-rotate",
        Animation::new(std::time::Duration::from_millis(900)).repeat(),
        |svg, delta| {
            svg.with_transformation(Transformation::rotate(radians(
                delta * std::f32::consts::TAU,
            )))
        },
    )
}

fn tone_icon(name: &str, size: f32, tone: Tone) -> Svg {
    match tone {
        Tone::Neutral => icon(name, size, TEXT_MUTED),
        _ => icon_fixed(name, size, tone.fg_hex()),
    }
}

/// 细节 UI 标签：高 21、圆角 6、11px/500、柔色底 + 同色细描边，可带 11px 图标或等宽字体。
pub fn tone_tag(
    text: impl Into<gpui::SharedString>,
    tone: Tone,
    icon_name: Option<&str>,
    mono: bool,
) -> Div {
    let (fg, bg, bd) = tone.colors();
    let mut d = div()
        .flex()
        .items_center()
        .gap(px(4.))
        .h(px(TAG_H))
        .px(px(7.))
        .rounded(px(TAG_R))
        .border_1()
        .border_color(bd)
        .bg(bg)
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .whitespace_nowrap()
        .flex_shrink_0();
    if mono {
        d = d.font_family(MONO_FONT);
    }
    if let Some(name) = icon_name {
        d = d.child(tone_icon(name, 11., tone));
    }
    d.child(text.into())
}

/// 无图标语义标签。
pub fn tone_label(text: impl Into<gpui::SharedString>, tone: Tone) -> Div {
    tone_tag(text, tone, None, false)
}

/// 带图标的语义徽章（来源 / 更新 / 笔记 / 游戏 / 已是最新）。
pub fn icon_tag(
    text: impl Into<gpui::SharedString>,
    icon_name: &str,
    tone: Tone,
) -> Div {
    tone_tag(text, tone, Some(icon_name), false)
}

/// 本地状态弱化标签：保留绿/琥珀色相，只降低饱和与亮度。
fn soft_tag(text: impl Into<gpui::SharedString>, icon_name: Option<&str>, fg: u32, bg: u32, bd: u32) -> Div {
    let mut d = div()
        .flex()
        .items_center()
        .gap(px(4.))
        .h(px(TAG_H))
        .px(px(7.))
        .rounded(px(TAG_R))
        .border_1()
        .border_color(raw_rgb(bd))
        .bg(raw_rgb(bg))
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(raw_rgb(fg))
        .whitespace_nowrap()
        .flex_shrink_0();
    if let Some(name) = icon_name {
        d = d.child(icon_fixed(name, 11., fg));
    }
    d.child(text.into())
}

/// 弱化绿标签（已是最新 / 前置框架等本地提示）。
pub fn soft_green_tag(text: impl Into<gpui::SharedString>, icon_name: Option<&str>) -> Div {
    soft_tag(text, icon_name, ST_SOFT_GREEN, ST_SOFT_GREEN_BG, ST_SOFT_GREEN_BD)
}

/// 弱化琥珀标签（本地可更新提示）。
pub fn soft_amber_tag(text: impl Into<gpui::SharedString>, icon_name: Option<&str>) -> Div {
    soft_tag(text, icon_name, ST_SOFT_AMBER, ST_SOFT_AMBER_BG, ST_SOFT_AMBER_BD)
}

/// 纯文字元信息（来源 / 版本号 / 大小）：11px、21px 行高，不带底色与描边。
fn meta_text(text: impl Into<gpui::SharedString>, mono: bool, color: u32) -> Div {
    let mut d = div()
        .flex()
        .items_center()
        .h(px(TAG_H))
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(color))
        .whitespace_nowrap()
        .flex_shrink_0();
    if mono {
        d = d.font_family(MONO_FONT);
    }
    d.child(text.into())
}

/// 来源元信息（一键安装 / 手动安装）：muted 纯文字，无胶囊。
pub fn meta_source(text: impl Into<gpui::SharedString>) -> Div {
    meta_text(text, false, TEXT_MUTED)
}

/// 版本号元信息（列表用）：等宽纯文字，TEXT_MUTED。
pub fn meta_version(text: impl Into<gpui::SharedString>) -> Div {
    meta_text(text, true, TEXT_MUTED)
}

/// 大小元信息（列表用）：等宽纯文字，TEXT_FAINT。
pub fn meta_size(text: impl Into<gpui::SharedString>) -> Div {
    meta_text(text, true, TEXT_FAINT)
}

/// 元信息之间的分隔细点：`·`，BORDER_STRONG 色。
pub fn meta_sep() -> Div {
    div()
        .flex()
        .items_center()
        .h(px(TAG_H))
        .text_size(px(11.))
        .text_color(rgb(BORDER_STRONG))
        .whitespace_nowrap()
        .flex_shrink_0()
        .child("·")
}

/// 等宽小标签（版本号 / 大小）：版本号沿用中性灰，大小使用低饱和钢蓝。
pub fn mono_tag(text: impl Into<gpui::SharedString>, tone: Tone) -> Div {
    tone_tag(text, tone, None, true)
}

/// 大小标签（详情页用）：固定低饱和钢蓝，等宽字体，与分类和版本号错开。
pub fn tag_size(text: impl Into<gpui::SharedString>) -> Div {
    let text: gpui::SharedString = text.into();
    div()
        .flex()
        .items_center()
        .h(px(TAG_H))
        .px(px(7.))
        .rounded(px(TAG_R))
        .border_1()
        .border_color(raw_rgb(ST_SIZE_BD))
        .bg(raw_rgb(ST_SIZE_BG))
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .font_family(MONO_FONT)
        .text_color(raw_rgb(ST_SIZE))
        .whitespace_nowrap()
        .flex_shrink_0()
        .child(text)
}

/// 版本号标签（详情页用）：中性灰等宽胶囊。
pub fn tag_version(text: impl Into<gpui::SharedString>) -> Div {
    mono_tag(text, Tone::Neutral)
}

/// 按关键字取标签语义色：分类标签颜色含义固定，不随主题映射。
pub fn tag_tone(tag: &str) -> Tone {
    let tag = tag.trim();
    let lower = tag.to_lowercase();
    if tag.contains("BOSS") || tag.contains("Boss") || tag.contains("敌人") {
        Tone::Red
    } else if tag.contains("玩法") {
        Tone::Violet
    } else if tag.contains("挑战") || tag.contains("版本管理") {
        Tone::Amber
    } else if tag.contains("装饰") || tag.contains("皮肤") || tag.contains("外观") {
        Tone::Pink
    } else if tag.contains("前置") || tag.contains("依赖") {
        Tone::Teal
    } else if tag.contains("工具") || tag.contains("辅助") {
        Tone::Blue
    } else if tag.contains("优化") {
        Tone::Teal
    } else if tag.contains("音乐") || tag.contains("音频") || lower.contains("steam") {
        Tone::Cyan
    } else if tag.contains("地图") || tag.contains("场景") || tag.contains("多版本") {
        Tone::Orange
    } else if lower.contains("custom knight") {
        Tone::Violet
    } else {
        const FALLBACK: &[Tone] = &[
            Tone::Blue,
            Tone::Violet,
            Tone::Cyan,
            Tone::Orange,
            Tone::Pink,
            Tone::Teal,
            Tone::Amber,
        ];
        let hash = tag
            .bytes()
            .fold(0usize, |acc, b| acc.wrapping_mul(31).wrapping_add(b as usize));
        FALLBACK[hash % FALLBACK.len()]
    }
}

/// 分类标签：按关键词使用柔色，区别于版本号（中性灰）与大小（钢蓝）。
pub fn category_tag(text: impl Into<gpui::SharedString>) -> Div {
    let text: gpui::SharedString = text.into();
    let tone = tag_tone(&text);
    tone_tag(text, tone, None, false)
}

/// 分类标签旧入口：保留中性灰版本给插件标签等非分类场景。
pub fn tag(text: impl Into<gpui::SharedString>) -> Div {
    let text: gpui::SharedString = text.into();
    div()
        .flex()
        .items_center()
        .h(px(TAG_H))
        .px(px(7.))
        .rounded(px(TAG_R))
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgb(PANEL_HOVER))
        .text_size(px(11.))
        .font_weight(FontWeight::NORMAL)
        .text_color(rgb(TEXT_MUTED))
        .whitespace_nowrap()
        .flex_shrink_0()
        .child(text)
}

fn status_shell(fg: gpui::Rgba, bg: gpui::Rgba, bd: gpui::Rgba) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(STATUS_H))
        .px(px(9.))
        .rounded_full()
        .border_1()
        .border_color(bd)
        .bg(bg)
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg)
        .whitespace_nowrap()
        .flex_shrink_0()
}

fn status_dot(tone: Tone) -> Div {
    div()
        .size(px(6.))
        .rounded_full()
        .flex_shrink_0()
        .bg(tone.dot_rgba())
}

/// 实心圆点状态胶囊：已启用（绿）/ 可更新（琥珀）。
pub fn status_dot_pill(text: impl Into<gpui::SharedString>, tone: Tone) -> Div {
    let (fg, bg, bd) = tone.colors();
    status_shell(fg, bg, bd)
        .child(status_dot(tone))
        .child(text.into())
}

/// 本地列表的弱化「已启用」胶囊：低饱和绿、5px 圆点、字重 500。
pub fn status_soft_on(text: impl Into<gpui::SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(STATUS_H))
        .px(px(9.))
        .rounded_full()
        .border_1()
        .border_color(raw_rgb(ST_SOFT_GREEN_BD))
        .bg(raw_rgb(ST_SOFT_GREEN_BG))
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(raw_rgb(ST_SOFT_GREEN))
        .whitespace_nowrap()
        .flex_shrink_0()
        .child(
            div()
                .size(px(5.))
                .rounded_full()
                .flex_shrink_0()
                .bg(raw_rgb(ST_SOFT_GREEN)),
        )
        .child(text.into())
}

/// 本地列表的「笔记」胶囊：与详情页笔记按钮同色（主题强调色，不再紫色）。
pub fn status_note_pill(text: impl Into<gpui::SharedString>) -> Div {
    let (fg, bg, border) = Tone::Note.colors();
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(STATUS_H))
        .px(px(9.))
        .rounded_full()
        .border_1()
        .border_color(border)
        .bg(bg)
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .whitespace_nowrap()
        .flex_shrink_0()
        .child(
            div()
                .size(px(5.))
                .rounded_full()
                .flex_shrink_0()
                .bg(fg),
        )
        .child(text.into())
}

/// 空心圆点状态胶囊：已停用 / 未安装（灰）。
pub fn status_off(text: impl Into<gpui::SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(STATUS_H))
        .px(px(9.))
        .rounded_full()
        .border_1()
        .border_color(rgb(BORDER_STRONG))
        .bg(rgb(RAISED))
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(TEXT_FAINT))
        .whitespace_nowrap()
        .flex_shrink_0()
        .child(
            div()
                .size(px(6.))
                .rounded_full()
                .border_1()
                .border_color(rgb(TEXT_FAINT))
                .flex_shrink_0(),
        )
        .child(text.into())
}

/// 对勾状态胶囊：已安装（绿）。
pub fn status_check_pill(text: impl Into<gpui::SharedString>) -> Div {
    let (fg, bg, bd) = Tone::Green.colors();
    status_shell(fg, bg, bd)
        .gap(px(5.))
        .child(icon_fixed("check", 11., ST_GREEN))
        .child(text.into())
}

/// 下载中状态胶囊：序号等宽小胶囊（名称前）+ Mod 名称（超长省略）+ 蓝点 + 文字 + 迷你进度条 + 等宽百分比。
pub fn status_download_pill(
    name: impl Into<gpui::SharedString>,
    index: usize,
    total: usize,
    pct: u32,
) -> Div {
    let name: gpui::SharedString = name.into();
    let pct = pct.min(100);
    let total = total.max(1);
    let index = index.clamp(1, total);
    let (fg, bg, bd) = Tone::Blue.colors();
    status_shell(fg, bg, bd)
        .child(
            div()
                .font_family(MONO_FONT)
                .text_size(px(10.))
                .font_weight(FontWeight::SEMIBOLD)
                .line_height(px(10.))
                .px(px(4.))
                .py(px(3.))
                .rounded(px(4.))
                .bg(gpui::rgba(0x6FA0FF2E))
                .text_color(fg)
                .flex_shrink_0()
                .child(format!("{index}/{total}")),
        )
        .child(
            div()
                .max_w(px(112.))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg)
                .child(name),
        )
        .child(status_dot(Tone::Blue))
        .child("下载中")
        .child(
            div()
                .w(px(54.))
                .h(px(4.))
                .rounded_full()
                .overflow_hidden()
                .bg(gpui::rgba(0x6FA0FF38))
                .flex_shrink_0()
                .child(
                    div()
                        .h(px(4.))
                        .w(gpui::relative(pct.max(2) as f32 / 100.))
                        .rounded_full()
                        .bg(linear_gradient(
                            90.,
                            linear_color_stop(raw_rgb(0x6FA0FF), 0.),
                            linear_color_stop(raw_rgb(0x9BC0FF), 1.),
                        )),
                ),
        )
        .child(
            div()
                .font_family(MONO_FONT)
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg)
                .child(format!("{pct}%")),
        )
}

/// 轻量勾选项（如「总是打开一键翻译」）：14×14 小方框 + 11.5px 文字。
pub fn option_checkbox(checked: bool, label: &str) -> Div {
    let checkbox = div()
        .size(px(14.))
        .rounded(px(4.))
        .border_1()
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .when(checked, |d| {
            d.bg(raw_rgb(ST_GREEN))
                .border_color(raw_rgb(ST_GREEN))
                .child(icon_fixed("check", 10., 0x08120D))
        })
        .when(!checked, |d| {
            d.bg(rgb(FIELD)).border_color(rgb(BORDER_STRONG))
        });
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(24.))
        .cursor_pointer()
        .text_size(px(11.5))
        .text_color(if checked { rgb(TEXT) } else { rgb(TEXT_MUTED) })
        .child(checkbox)
        .child(label.to_string())
}

/// 统计型筛选胶囊：高 30、圆角 8、可选语义圆点与右侧等宽计数小胶囊。
pub fn filter_chip(label: &str, count: usize, active: bool, dot: Option<Tone>) -> Div {
    let base = div()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(CHIP_H))
        .pl(px(10.))
        .pr(px(9.))
        .rounded(px(8.))
        .border_1()
        .text_size(px(12.))
        .whitespace_nowrap()
        .flex_shrink_0()
        .cursor_pointer();
    let base = if active {
        base.bg(rgb(ACCENT_SOFT))
            .border_color(rgb(ACCENT))
            .text_color(rgb(TEXT))
            .font_weight(FontWeight::SEMIBOLD)
    } else {
        base.bg(rgb(PANEL))
            .border_color(rgb(BORDER))
            .text_color(rgb(TEXT_MUTED))
            .font_weight(FontWeight::MEDIUM)
            .hover(|s| {
                s.bg(rgb(PANEL_HOVER))
                    .border_color(rgb(BORDER_STRONG))
                    .text_color(rgb(TEXT))
            })
    };
    let mut d = base;
    if let Some(tone) = dot {
        d = d.child(status_dot(tone));
    }
    d = d.child(label.to_string());
    let count_pill = div()
        .flex()
        .items_center()
        .justify_center()
        .min_w(px(20.))
        .h(px(17.))
        .px(px(5.))
        .rounded(px(5.))
        .font_family(MONO_FONT)
        .text_size(px(10.5))
        .font_weight(FontWeight::SEMIBOLD)
        .when(active, |p| {
            p.bg(rgb(ACCENT)).text_color(rgb(0xFFFFFF))
        })
        .when(!active, |p| {
            p.bg(rgb(BORDER_STRONG)).text_color(rgb(TEXT_MUTED))
        })
        .child(count.to_string());
    d.child(count_pill)
}

/// 详情卡 2×2 次级操作按钮：30px 高、圆角 7、12px/600、图标 13px 的中性按钮。
pub fn btn_grid_icon(text: impl Into<gpui::SharedString>, icon_name: &str) -> Div {
    neutral_surface(
        div()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.))
            .h(px(30.))
            .px(px(8.))
            .rounded(px(7.))
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .whitespace_nowrap()
            .cursor_pointer(),
    )
    .child(icon(icon_name, 13., TEXT_MUTED))
    .child(text.into())
}

/// 详情卡次级轻量操作：无底无框的「图标 + 文字」文字链，悬停才显底色，
/// 用来替代一排排带边框的按钮，降低本地详情操作区的视觉负担。
pub fn btn_detail_link(text: impl Into<gpui::SharedString>, icon_name: &str) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .h(px(30.))
        .px(px(8.))
        .rounded(px(7.))
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(TEXT_MUTED))
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(|s| s.bg(rgb(PANEL_HOVER)).text_color(rgb(TEXT)))
        .child(icon(icon_name, 13., TEXT_MUTED))
        .child(text.into())
}

/// 详情卡次级轻量操作的禁用态：同尺寸、同布局，纯弱色文字链。
pub fn btn_detail_link_disabled(text: impl Into<gpui::SharedString>, icon_name: &str) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .h(px(30.))
        .px(px(8.))
        .rounded(px(7.))
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(TEXT_FAINT))
        .whitespace_nowrap()
        .child(icon(icon_name, 13., TEXT_FAINT))
        .child(text.into())
}

/// 详情卡 2×2 次级操作按钮的禁用态：同尺寸，中性灰不发虚。
pub fn btn_grid_disabled(text: impl Into<gpui::SharedString>, icon_name: &str) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .h(px(30.))
        .px(px(8.))
        .rounded(px(7.))
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgb(RAISED))
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(TEXT_FAINT))
        .whitespace_nowrap()
        .child(icon(icon_name, 13., TEXT_FAINT))
        .child(text.into())
}

/// 详情卡底栏「删除这个 Mod」：28px 柔红按钮（红字 + 柔红底 + 红描边）。
pub fn btn_danger_soft_sm(text: impl Into<gpui::SharedString>, icon_name: &str) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(5.))
        .h(px(28.))
        .px(px(11.))
        .rounded(px(7.))
        .border_1()
        .border_color(raw_rgb(ST_RED_BD))
        .bg(raw_rgb(ST_RED_BG))
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(raw_rgb(ST_RED))
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(|s| {
            s.bg(gpui::rgb(0x5D292E))
                .border_color(raw_rgb(ST_RED))
                .text_color(raw_rgb(ST_RED))
        })
        .child(icon_fixed(icon_name, 13., ST_RED))
        .child(text.into())
}

/// 工具栏排序小按钮：中性 28px 按钮 + 等宽排序名 + 下拉箭头。
pub fn btn_sort_small(label: &str) -> Div {
    neutral_surface(
        div()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(5.))
            .h(px(28.))
            .px(px(11.))
            .rounded(px(7.))
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .whitespace_nowrap()
            .cursor_pointer(),
    )
    .child(icon("sliders", 13., TEXT_MUTED))
    .child("排序")
    .child(
        div()
            .font_family(MONO_FONT)
            .text_size(px(10.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(TEXT_MUTED))
            .child(label.to_string()),
    )
    .child(icon("chevron-down", 11., TEXT_MUTED))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Btn {
    Primary,
    /// 蓝底白字的强主按钮（插件中心「打开插件」）：40px 高、10px 圆角。
    Open,
    Install,
    Success,
    Subtle,
    /// 下载暂停 / 继续 / 取消等控制按钮：与中性按钮同一表面。
    Control,
    Ghost,
    Warning,
    Danger,
    /// 柔红按钮（详情卡「删除这个 Mod」）：红字 + 柔红底 + 红描边。
    DangerSoft,
}

/// 所有按钮共用的尺寸与圆角：高 32px、圆角 8px、12.5px/600、图标与文字间距 7px。
fn btn_shape() -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(7.))
        .h(px(32.))
        .px(px(14.))
        .rounded(px(8.))
        .border_1()
        .border_color(rgba(0x00000000))
        .text_size(px(12.5))
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
}

fn vgrad(top: u32, bottom: u32) -> gpui::Background {
    linear_gradient(
        180.,
        linear_color_stop(raw_rgb(top), 0.),
        linear_color_stop(raw_rgb(bottom), 1.),
    )
}

fn button_shadow(color: u32, blur: f32) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: gpui::rgba(color).into(),
        offset: point(px(0.), px(3.)),
        blur_radius: px(blur),
        spread_radius: px(0.),
    }]
}

/// 中性表面：上亮下暗微渐变 + 细描边；悬停只亮起主题色描边。
fn neutral_surface(base: Div) -> Div {
    base.bg(linear_gradient(
        180.,
        linear_color_stop(rgb(RAISED), 0.),
        linear_color_stop(rgb(PANEL), 1.),
    ))
    .border_1()
    .border_color(rgb(BORDER_STRONG))
    .text_color(rgb(TEXT))
    .hover(|s| {
        s.bg(rgb(PANEL_HOVER))
            .border_color(rgb(ACCENT))
            .text_color(rgb(TEXT))
    })
}

fn btn_surface(kind: Btn) -> Div {
    let base = btn_shape().cursor_pointer();

    // 实色按钮颜色含义固定（蓝=安装/打开、琥珀=更新、红=删除、青=下载、绿=安装插件），
    // 上亮下暗微渐变 + 同色柔和投影；其余按钮走中性 / 柔和 / 幽灵层级。
    match kind {
        Btn::Primary => base
            .bg(rgb(ACCENT_SOFT))
            .border_color(rgba(with_alpha(ACCENT, 0x73)))
            .text_color(rgb(ACCENT_HOVER))
            .hover(|s| {
                s.bg(rgb(ACCENT_SOFT_HOVER))
                    .border_color(rgba(with_alpha(ACCENT, 0x99)))
                    .text_color(rgb(TEXT))
            }),
        Btn::Open => base
            .h(px(40.))
            .rounded(px(10.))
            .bg(vgrad(BTN_BLUE_TOP, BTN_BLUE_BOTTOM))
            .border_color(gpui::rgba(BTN_BLUE_BORDER))
            .text_color(raw_rgb(0xFFFFFF))
            .shadow(button_shadow(BTN_BLUE_SHADOW, 10.))
            .hover(|s| {
                s.bg(vgrad(BTN_BLUE_HOVER_TOP, BTN_BLUE_HOVER_BOTTOM))
                    .shadow(button_shadow(BTN_BLUE_SHADOW_HOVER, 14.))
                    .text_color(raw_rgb(0xFFFFFF))
            }),
        Btn::Install => base
            .bg(vgrad(BTN_BLUE_TOP, BTN_BLUE_BOTTOM))
            .border_color(gpui::rgba(BTN_BLUE_BORDER))
            .text_color(raw_rgb(0xFFFFFF))
            .shadow(button_shadow(BTN_BLUE_SHADOW, 10.))
            .hover(|s| {
                s.bg(vgrad(BTN_BLUE_HOVER_TOP, BTN_BLUE_HOVER_BOTTOM))
                    .shadow(button_shadow(BTN_BLUE_SHADOW_HOVER, 14.))
                    .text_color(raw_rgb(0xFFFFFF))
            }),
        // 已安装 = 禁用按钮配色（RAISED 底 + BORDER 描边 + TEXT_FAINT 字与图标），悬停不变。
        Btn::Success => base
            .bg(rgb(RAISED))
            .border_color(rgb(BORDER))
            .text_color(rgb(TEXT_FAINT))
            .cursor(gpui::CursorStyle::Arrow)
            .hover(|s| {
                s.bg(rgb(RAISED))
                    .border_color(rgb(BORDER))
                    .text_color(rgb(TEXT_FAINT))
            }),
        Btn::Warning => base
            .bg(vgrad(BTN_AMBER_TOP, BTN_AMBER_BOTTOM))
            .border_color(gpui::rgba(BTN_AMBER_BORDER))
            .text_color(raw_rgb(BTN_AMBER_FG))
            .shadow(button_shadow(BTN_AMBER_SHADOW, 10.))
            .hover(|s| {
                s.bg(vgrad(BTN_AMBER_HOVER_TOP, BTN_AMBER_HOVER_BOTTOM))
                    .shadow(button_shadow(BTN_AMBER_SHADOW_HOVER, 14.))
                    .text_color(raw_rgb(BTN_AMBER_FG))
            }),
        Btn::Danger => base
            .bg(vgrad(BTN_RED_TOP, BTN_RED_BOTTOM))
            .border_color(gpui::rgba(BTN_RED_BORDER))
            .text_color(raw_rgb(0xFFFFFF))
            .shadow(button_shadow(BTN_RED_SHADOW, 10.))
            .hover(|s| {
                s.bg(vgrad(BTN_RED_HOVER_TOP, BTN_RED_HOVER_BOTTOM))
                    .shadow(button_shadow(0xCE3A4659, 14.))
                    .text_color(raw_rgb(0xFFFFFF))
            }),
        Btn::DangerSoft => base
            .bg(raw_rgb(ST_RED_BG))
            .border_color(raw_rgb(ST_RED_BD))
            .text_color(raw_rgb(ST_RED))
            .hover(|s| {
                s.bg(gpui::rgb(0x5D292E))
                    .border_color(raw_rgb(ST_RED))
                    .text_color(raw_rgb(ST_RED))
            }),
        Btn::Subtle | Btn::Control => neutral_surface(base),
        Btn::Ghost => base
            .bg(rgba(0x00000000))
            .border_color(rgba(0x00000000))
            .text_color(rgb(TEXT_MUTED))
            .hover(|s| {
                s.bg(rgb(RAISED))
                    .border_color(rgba(0x00000000))
                    .text_color(rgb(TEXT))
            }),
    }
}

pub fn btn(text: impl Into<gpui::SharedString>, kind: Btn) -> Div {
    btn_surface(kind).child(text.into())
}

/// 按钮内图标色：与语义文字同色系，悬停不改。
fn btn_icon_color(kind: Btn) -> u32 {
    match kind {
        Btn::Primary => ACCENT_HOVER,
        Btn::Open => 0xFFFFFF,
        Btn::Install => 0xFFFFFF,
        Btn::Success => TEXT_FAINT,
        Btn::Warning => BTN_AMBER_FG,
        Btn::Danger => 0xFFFFFF,
        Btn::DangerSoft => ST_RED,
        Btn::Subtle => TEXT_MUTED,
        Btn::Control => TEXT_MUTED,
        Btn::Ghost => TEXT_FAINT,
    }
}

/// 带图标的按钮（图标在左，统一 15px）。
pub fn btn_icon(
    text: impl Into<gpui::SharedString>,
    icon_name: &str,
    kind: Btn,
) -> Div {
    let color = btn_icon_color(kind);
    btn_surface(kind)
        .child(icon(icon_name, 15., color))
        .child(text.into())
}

/// 顶栏无按钮样式操作：去掉底色和描边，只保留图标和文字，尺寸与普通按钮一致；
/// 悬停时图标与文字一起转白（由调用方传入 hovered 状态，避免 gpui 悬停文字色不重排）。
pub fn btn_header_link(
    text: impl Into<gpui::SharedString>,
    icon_name: &'static str,
    hovered: bool,
) -> Div {
    let color = if hovered { 0xFFFFFF } else { TEXT_MUTED };
    btn_shape()
        .cursor_pointer()
        .border_1()
        .border_color(rgba(0x00000000))
        .text_color(rgb(color))
        .child(icon(icon_name, 16., color))
        .child(text.into())
}

/// 小号按钮共用外形：高 28px、圆角 7px、12px/600、内边距 11px。
fn btn_small_shape() -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(5.))
        .h(px(28.))
        .px(px(11.))
        .rounded(px(7.))
        .border_1()
        .border_color(rgba(0x00000000))
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
}

/// 在线 / 本地列表行内紧凑按钮：固定 78×28、圆角 7、12px 字、图标 13px、间距 5。
pub fn btn_row_icon(
    text: impl Into<gpui::SharedString>,
    icon_name: &'static str,
    kind: Btn,
) -> Div {
    let color = btn_icon_color(kind);
    btn_surface(kind)
        .w(px(78.))
        .h(px(28.))
        .px(px(0.))
        .rounded(px(7.))
        .gap(px(5.))
        .text_size(px(12.))
        .child(icon(icon_name, 13., color))
        .child(text.into())
}

/// 28px 小号语义按钮（批量操作 / 弹窗内小按钮）：图标 13px、圆角 7。
pub fn btn_sm_icon(
    text: impl Into<gpui::SharedString>,
    icon_name: &'static str,
    kind: Btn,
) -> Div {
    let color = btn_icon_color(kind);
    btn_surface(kind)
        .h(px(28.))
        .px(px(11.))
        .rounded(px(7.))
        .gap(px(5.))
        .text_size(px(12.))
        .child(icon(icon_name, 13., color))
        .child(text.into())
}

/// 行内 26×26 中性图标按钮（下载暂停 / 取消）。
pub fn btn_row_icon_only(name: &'static str) -> Div {
    neutral_surface(
        div()
            .flex()
            .items_center()
            .justify_center()
            .w(px(26.))
            .h(px(26.))
            .rounded(px(7.))
            .cursor_pointer(),
    )
    .child(icon(name, 13., TEXT_MUTED))
}

/// 列表行内禁用/进行中按钮（安装中 / 已应用）：安装中为压暗蓝渐变 + 白字白图标；
/// 已应用等普通禁用为 RAISED 底 + BORDER 描边 + TEXT_FAINT，图标 13px。
pub fn btn_row_disabled(
    text: impl Into<gpui::SharedString>,
    icon_name: &'static str,
    install_style: bool,
) -> Div {
    let base = btn_shape()
        .w(px(78.))
        .h(px(28.))
        .px(px(0.))
        .rounded(px(7.))
        .gap(px(5.))
        .text_size(px(12.));
    if install_style {
        base.bg(vgrad(BTN_LOADING_TOP, BTN_LOADING_BOTTOM))
            .border_color(gpui::rgba(BTN_LOADING_BORDER))
            .text_color(gpui::rgba(0xFFFFFFDB))
            .child(spinner(14., 0xFFFFFF))
            .child(text.into())
    } else {
        base.bg(rgb(RAISED))
            .border_color(rgb(BORDER))
            .text_color(rgb(TEXT_FAINT))
            .child(icon(icon_name, 13., TEXT_FAINT))
            .child(text.into())
    }
}

/// 列表行内收藏按钮：26×26 带中性底与细描边的小胶囊。
/// 未收藏：中性底 + 灰描边空心星；已收藏：琥珀渐变实底 + 深色实心星，两态一眼可辨。
pub fn btn_row_star(filled: bool) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .w(px(26.))
        .h(px(26.))
        .rounded(px(7.))
        .border_1()
        .flex_shrink_0()
        .cursor_pointer()
        .when(filled, |d| {
            d.bg(vgrad(FAV_ON_TOP, FAV_ON_BOTTOM))
                .border_color(raw_rgb(FAV_ON_BORDER))
                .child(icon_fixed("star-fill", 14., FAV_ON_FG))
        })
        .when(!filled, |d| {
            d.bg(rgb(RAISED))
                .border_color(rgb(BORDER_STRONG))
                .hover(|s| {
                    s.bg(raw_rgb(ST_AMBER_BG))
                        .border_color(raw_rgb(ST_AMBER_BD))
                })
                .child(icon("star", 14., FAV_STAR_IDLE))
        })
}

/// 右侧悬浮操作栏按钮的语义类型。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RailKind {
    Normal,
    Amber,
    Blue,
    Danger,
    /// 启用 / 停用开关：true = 已启用（绿），false = 已停用（灰）。
    Toggle(bool),
}

/// 详情页底部操作栏的单个按钮：默认就是完整状态（图标 + 文字常显），不再折叠成仅图标。
pub fn rail_button(
    label: impl Into<gpui::SharedString>,
    icon_name: &'static str,
    kind: RailKind,
    is_logo: bool,
    _expanded: bool,
    _expand_right: bool,
) -> Div {
    let label: gpui::SharedString = label.into();
    let icon_size = if is_logo { 17. } else { 15. };

    // 完整圆角矩形：高 32、圆角 10、四边完整描边，图标与文字横排。
    let mut btn = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(7.))
        .h(px(RAIL_BTN_H))
        .px(px(9.))
        .flex_shrink_0()
        .rounded(px(10.))
        .border_1()
        .cursor_pointer()
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .line_height(px(12.))
        .whitespace_nowrap();

    let btn_icon = match kind {
        RailKind::Normal => {
            btn = btn
                .bg(rgb(RAISED))
                .border_color(rgb(BORDER_STRONG))
                .text_color(rgb(TEXT))
                .hover(|s| s.bg(rgb(PANEL_HOVER)).border_color(rgb(ACCENT)));
            icon(icon_name, icon_size, RAIL_ICON)
        }
        RailKind::Amber => {
            btn = btn
                .bg(raw_rgb(ST_AMBER_BG))
                .border_color(raw_rgb(ST_AMBER_BD))
                .text_color(raw_rgb(ST_AMBER))
                .hover(|s| s.border_color(raw_rgb(0xFFD396)));
            icon_fixed(icon_name, icon_size, ST_AMBER)
        }
        RailKind::Blue => {
            btn = btn
                .bg(raw_rgb(ST_BLUE_BG))
                .border_color(raw_rgb(ST_BLUE_BD))
                .text_color(raw_rgb(ST_BLUE))
                .hover(|s| s.border_color(raw_rgb(ST_BLUE)));
            icon_fixed(icon_name, icon_size, ST_BLUE)
        }
        RailKind::Danger => {
            btn = btn
                .bg(raw_rgb(ST_RED_BG))
                .border_color(raw_rgb(ST_RED_BD))
                .text_color(raw_rgb(ST_RED))
                .hover(|s| s.border_color(raw_rgb(ST_RED)));
            icon_fixed(icon_name, icon_size, ST_RED)
        }
        RailKind::Toggle(on) => {
            btn = btn.bg(rgb(RAISED)).border_color(rgb(BORDER_STRONG));
            if on {
                btn = btn.text_color(raw_rgb(ST_GREEN));
                icon_fixed(icon_name, icon_size, ST_GREEN)
            } else {
                btn = btn.text_color(rgb(TEXT_FAINT));
                icon_fixed(icon_name, icon_size, TEXT_FAINT)
            }
        }
    };
    btn = btn.child(btn_icon).child(label);
    if let RailKind::Toggle(on) = kind {
        let knob = div()
            .size(px(11.))
            .rounded_full()
            .flex_shrink_0()
            .bg(raw_rgb(if on { 0xFFFFFF } else { TEXT_FAINT }));
        let track = div()
            .w(px(26.))
            .h(px(15.))
            .flex_shrink_0()
            .flex()
            .when(on, |t| t.justify_end())
            .when(!on, |t| t.justify_start())
            .items_center()
            .px(px(2.))
            .rounded_full()
            .bg(raw_rgb(if on { ST_GREEN } else { RAISED }))
            .when(!on, |t| t.border_1().border_color(rgb(BORDER_STRONG)))
            .child(knob);
        btn = btn.child(track);
    }
    btn
}

/// 在线页工具栏按钮底：中性小号按钮（上亮下暗微渐变 + 细描边）。
fn toolbar_btn() -> Div {
    neutral_surface(btn_small_shape().cursor_pointer())
}

/// 在线页工具栏按钮（排序 / 筛选 / 一键翻译 / 刷新数据）：28px 中性小按钮，图标 13px。
pub fn btn_toolbar_icon(
    text: impl Into<gpui::SharedString>,
    icon_name: &'static str,
) -> Div {
    toolbar_btn()
        .child(icon(icon_name, 13., TEXT_MUTED))
        .child(text.into())
}

/// 工具栏按钮内的计数胶囊：与筛选胶囊的计数样式一致（等宽、最小宽 20、圆角 5、RAISED 底 + FAINT 字）。
pub fn toolbar_count_pill(count: usize) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .min_w(px(20.))
        .h(px(17.))
        .px(px(5.))
        .rounded(px(5.))
        .bg(rgb(BORDER_STRONG))
        .text_color(rgb(TEXT_MUTED))
        .font_family(MONO_FONT)
        .text_size(px(10.5))
        .font_weight(FontWeight::SEMIBOLD)
        .child(count.to_string())
}

/// 工具栏「收藏夹」按钮：小号中性按钮，未开启时星标也是柔和金色空心星，
/// 开启收藏夹后整颗按钮转为琥珀柔底 + 实心星 + 琥珀文字。
pub fn btn_favorite(active: bool, count: usize) -> Div {
    let base = toolbar_btn();
    let d = if active {
        base.bg(raw_rgb(ST_AMBER_BG))
            .border_color(raw_rgb(ST_AMBER_BD))
            .text_color(raw_rgb(ST_AMBER))
            .child(icon_fixed("star-fill", 13., ST_AMBER))
    } else {
        base.child(icon_fixed("star", 13., 0xC9A45E))
    };
    d.child("收藏夹").child(toolbar_count_pill(count))
}

/// 侧边栏通栏启动按钮：鲜艳渐变 42px 高、白字常规字重，带柔和投影。
/// `alt = true` 为原版游戏（青蓝渐变），否则为 Mod 版（主色渐变）。
pub fn btn_vivid(
    text: impl Into<gpui::SharedString>,
    icon_name: &'static str,
    alt: bool,
) -> Div {
    let (c0, c1, h0, h1) = if alt {
        (0x14BFAE, 0x2C96E8, 0x2CD6C5, 0x48ABF4)
    } else if current_theme_is_silk() {
        (0xFF5A55, 0xFF8A4C, 0xFF7772, 0xFFA066)
    } else {
        (0x4F7DFF, 0x7C5CFF, 0x6B92FF, 0x987BFF)
    };
    let grad = |a: u32, b: u32| {
        linear_gradient(
            135.,
            linear_color_stop(gpui::rgb(a), 0.),
            linear_color_stop(gpui::rgb(b), 1.),
        )
    };
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(7.))
        .w_full()
        .h(px(42.))
        .rounded(px(R_LG))
        .border_1()
        .border_color(rgba(0xFFFFFF00))
        .bg(grad(c0, c1))
        .text_size(px(FS_BASE))
        .font_weight(FontWeight::NORMAL)
        .text_color(gpui::rgb(0xFFFFFF))
        .cursor_pointer()
        .shadow(vec![BoxShadow {
            color: gpui::rgba(0x00000047).into(),
            offset: point(px(0.), px(6.)),
            blur_radius: px(18.),
            spread_radius: px(0.),
        }])
        .hover(move |s| {
            s.border_color(rgba(0xFFFFFF47))
                .bg(grad(h0, h1))
        })
        .child(icon(icon_name, 16., 0xFFFFFF))
        .child(text.into())
}

/// 日志坞内的无描边小按钮：24px 高、透明底、悬停浅底。
pub fn btn_log(text: impl Into<gpui::SharedString>, icon_name: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .h(px(24.))
        .px(px(8.))
        .rounded(px(5.))
        .border_1()
        .border_color(rgba(0xFFFFFF00))
        .text_size(px(FS_XS))
        .text_color(rgb(TEXT_MUTED))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(RAISED)).text_color(rgb(TEXT)))
        .child(icon(icon_name, 12., TEXT_MUTED))
        .child(text.into())
}

/// 方案卡底部操作按钮：与通用对话框按钮共用同一套通用按钮规范（高 32、圆角 6、13/400）。
pub fn btn_profile_action(
    text: impl Into<gpui::SharedString>,
    icon_name: &'static str,
    kind: Btn,
) -> Div {
    btn_icon(text, icon_name, kind)
}

/// 方案弹窗底部操作栏的主按钮「应用」：比普通按钮更大、亮绿色实色渐变，
/// 是弹窗里最显眼的唯一主操作。
pub fn btn_profile_apply(
    text: impl Into<gpui::SharedString>,
    icon_name: &'static str,
) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(7.))
        .h(px(42.))
        .w(px(128.))
        .px(px(0.))
        .rounded(px(11.))
        .border_1()
        .border_color(gpui::rgba(BTN_GREEN_BORDER))
        .text_size(px(15.))
        .font_weight(FontWeight::BOLD)
        .text_color(raw_rgb(0xFFFFFF))
        .bg(vgrad(BTN_GREEN_TOP, BTN_GREEN_BOTTOM))
        .shadow(button_shadow(0x45C98C59, 14.))
        .cursor_pointer()
        .hover(|s| {
            s.bg(vgrad(BTN_GREEN_HOVER_TOP, BTN_GREEN_HOVER_BOTTOM))
                .shadow(button_shadow(0x45C98C73, 18.))
                .text_color(raw_rgb(0xFFFFFF))
        })
        .child(icon(icon_name, 18., 0xFFFFFF))
        .child(text.into())
}

/// 方案已应用后的禁用主按钮：与「应用」保持完全相同的 42px 尺寸与字号，
/// 换成暗绿色禁用配色：底色 / 描边 / 文字都压暗，表示当前已应用且不可再点。
pub fn btn_profile_apply_disabled(
    text: impl Into<gpui::SharedString>,
    icon_name: &'static str,
) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(7.))
        .h(px(42.))
        .w(px(128.))
        .px(px(0.))
        .rounded(px(11.))
        .border_1()
        .border_color(rgb(0x244A39))
        .text_size(px(15.))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(0x5E8C78))
        .bg(rgb(0x143326))
        .cursor(gpui::CursorStyle::Arrow)
        .child(icon(icon_name, 18., 0x5E8C78))
        .child(text.into())
}

/// 方案卡「已应用」禁用按钮：与通用禁用按钮一致（RAISED 底 + BORDER 边 + TEXT_FAINT）。
pub fn btn_profile_disabled(
    text: impl Into<gpui::SharedString>,
    icon_name: &'static str,
) -> Div {
    btn_disabled_icon(text, icon_name)
}

/// 弹窗标题行右上角红色圆形关闭按钮（22×22）。
pub fn dialog_close_btn() -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .size(px(22.))
        .rounded_full()
        .bg(rgb(DANGER))
        .border_1()
        .border_color(rgba(0xFFFFFF38))
        .cursor_pointer()
        .shadow(vec![BoxShadow {
            color: gpui::rgba(0x00000059).into(),
            offset: point(px(0.), px(2.)),
            blur_radius: px(6.),
            spread_radius: px(0.),
        }])
        .hover(|s| s.bg(rgb(DANGER_DEEP)).border_color(rgb(DANGER_DEEP)))
        .child(icon("close", 11., 0xFFFFFF))
}

/// 只有图标的方形按钮，用于工具栏：30×30、圆角 8、中性表面。
pub fn icon_button(name: &'static str, _color: u32) -> Div {
    neutral_surface(
        div()
            .flex()
            .items_center()
            .justify_center()
            .w(px(30.))
            .h(px(30.))
            .rounded(px(8.))
            .cursor_pointer(),
    )
    .child(icon(name, 15., TEXT_MUTED))
}

/// API 进度条内的 26px 圆形控制按钮（暂停/继续、取消）：白色半透明底 + 白色描边与图标，
/// 在 ACCENT_SOFT 进度条上清晰可见，不再使用 RAISED 底融进背景。
pub fn api_round_button(name: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .size(px(26.))
        .flex_shrink_0()
        .rounded_full()
        .bg(rgba(0xFFFFFF29))
        .border_1()
        .border_color(rgba(0xFFFFFF57))
        .cursor_pointer()
        .hover(|s| {
            s.bg(rgba(0xFFFFFF47))
                .border_color(rgba(0xFFFFFF85))
        })
        .child(icon(name, 16., 0xFFFFFF))
}

pub fn chip(text: impl Into<gpui::SharedString>, active: bool) -> Div {
    let text: gpui::SharedString = text.into();
    let base = div()
        .px(px(10.))
        .h(px(28.))
        .flex()
        .items_center()
        .rounded_full()
        .text_size(px(FS_SM))
        .font_weight(FontWeight::NORMAL)
        .cursor_pointer();
    if active {
        base.bg(rgb(ACCENT_SOFT))
            .text_color(rgb(ACCENT_HOVER))
            .child(text)
    } else {
        base.text_color(rgb(TEXT_MUTED))
            .hover(|s| s.bg(rgb(PANEL_HOVER)).text_color(rgb(TEXT)))
            .child(text)
    }
}

/// 侧边栏导航项：纯色选中态 + 冷蓝描边。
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
        base.bg(rgb(ACCENT_SOFT))
        .border_1()
        .border_color(rgb(0x22324F))
        .text_color(rgb(TEXT))
        .font_weight(FontWeight::SEMIBOLD)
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

/// 不可点击的按钮（版本不符 / 有任务在执行）：中性底 + 暗字，保持可见但不抢眼。
pub fn btn_disabled(text: impl Into<gpui::SharedString>) -> Div {
    btn_shape()
        .bg(rgb(RAISED))
        .border_color(rgb(BORDER))
        .text_color(rgb(TEXT_FAINT))
        .child(text.into())
}

/// 带图标的禁用按钮，和 `btn_icon` 的图标位置保持一致。
pub fn btn_disabled_icon(text: impl Into<gpui::SharedString>, icon_name: &'static str) -> Div {
    btn_shape()
        .bg(rgb(RAISED))
        .border_color(rgb(BORDER))
        .text_color(rgb(TEXT_FAINT))
        .child(icon(icon_name, 15., TEXT_FAINT))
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

/// 两游戏行内下载进度统一组件：状态行（阶段与当前 Mod 名 + 百分比）+ 进度条。
/// 直接收任务，百分比只在这里显示一次；当前包名随本体/前置依赖切换。
pub fn task_progress(task: &DownloadTask) -> Div {
    let pct = task.percent();
    col()
        .w_full()
        .gap(px(4.))
        .child(progress_label(task.progress_text(), pct))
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
        let shape_end = code.find("fn vgrad(").expect("应有按钮渐变底色");
        let shape = &code[shape_start..shape_end];
        assert!(shape.contains(".h(px(32.))"));
        assert!(shape.contains(".rounded(px(8.))"));
        assert!(shape.contains(".font_weight(FontWeight::SEMIBOLD)"));
        assert!(shape.contains(".gap(px(7.))"));
        assert!(shape.contains(".text_size(px(12.5))"));

        let start = code.find("fn btn_surface(").expect("应有按钮样式入口");
        let end = code.find("pub fn btn(").expect("应有按钮组件");
        let block = &code[start..end];
        let names = [
            "Btn::Primary",
            "Btn::Open",
            "Btn::Install",
            "Btn::Success",
            "Btn::Warning",
            "Btn::Danger",
            "Btn::DangerSoft",
            "Btn::Subtle",
            "Btn::Control",
            "Btn::Ghost",
        ];
        let positions: Vec<usize> = names
            .iter()
            .map(|name| block.find(name).unwrap_or_else(|| panic!("缺少 {name}")))
            .collect();
        // 实色主按钮统一用上亮下暗微渐变 + 同色描边 + 同色投影。
        for (index, name) in [
            (1usize, "Btn::Open"),
            (2, "Btn::Install"),
            (4, "Btn::Warning"),
            (5, "Btn::Danger"),
        ] {
            let end_ix = positions.get(index + 1).copied().unwrap_or(block.len());
            let variant = &block[positions[index]..end_ix];
            assert!(
                variant.contains(".bg(vgrad(")
                    && variant.contains(".border_color(")
                    && variant.contains(".shadow(button_shadow("),
                "{name} 应为渐变实色按钮 + 同色描边与投影"
            );
        }
        let blue = &block[positions[1]..positions[3]];
        assert!(
            blue.contains("BTN_BLUE_TOP")
                && blue.contains("BTN_BLUE_BOTTOM")
                && blue.contains("BTN_BLUE_BORDER")
                && blue.contains("BTN_BLUE_SHADOW")
                && blue.contains("BTN_BLUE_SHADOW_HOVER"),
            "安装 / 打开按钮应为固定蓝色渐变"
        );
        let warning = &block[positions[4]..positions[5]];
        assert!(
            warning.contains("BTN_AMBER_TOP")
                && warning.contains("BTN_AMBER_BOTTOM")
                && warning.contains("text_color(raw_rgb(BTN_AMBER_FG))"),
            "更新按钮应为琥珀渐变 + 深色字"
        );
        let danger = &block[positions[5]..positions[6]];
        assert!(
            danger.contains("BTN_RED_TOP")
                && danger.contains("BTN_RED_BOTTOM")
                && danger.contains("text_color(raw_rgb(0xFFFFFF))"),
            "删除按钮应为红色渐变 + 白字"
        );
        let success = &block[positions[3]..positions[4]];
        assert!(
            success.contains(".bg(rgb(RAISED))")
                && success.contains(".border_color(rgb(BORDER))")
                && success.contains(".text_color(rgb(TEXT_FAINT))"),
            "已安装应沿用禁用按钮配色（RAISED 底 + BORDER 边 + TEXT_FAINT 字）"
        );
        let primary = &block[positions[0]..positions[1]];
        assert!(
            primary.contains(".bg(rgb(ACCENT_SOFT))")
                && primary.contains(".text_color(rgb(ACCENT_HOVER))"),
            "Primary 应为柔强调表面"
        );
        let danger_soft = &block[positions[6]..positions[7]];
        assert!(
            danger_soft.contains("ST_RED_BG")
                && danger_soft.contains("ST_RED_BD")
                && danger_soft.contains("text_color(raw_rgb(ST_RED))"),
            "DangerSoft 应为红字 + 柔红底 + 红描边"
        );
        let neutral = &block[positions[7]..positions[9]];
        assert!(
            neutral.contains("neutral_surface(base)"),
            "Subtle / Control 应使用统一中性表面"
        );
        let ghost = &block[positions[9]..block.len()];
        assert!(
            ghost.contains(".bg(rgba(0x00000000))")
                && ghost.contains(".text_color(rgb(TEXT_MUTED))")
                && ghost.contains(".hover(|s| {")
                && ghost.contains(".bg(rgb(RAISED))"),
            "幽灵按钮应透明底，悬停用 RAISED 底"
        );
        let neutral_fn_start = code.find("fn neutral_surface(").expect("应有中性表面");
        let neutral_fn_end = code.find("fn btn_surface(").expect("应有按钮样式入口");
        let neutral_fn = &code[neutral_fn_start..neutral_fn_end];
        assert!(
            neutral_fn.contains("linear_gradient(")
                && neutral_fn.contains(".border_color(rgb(BORDER_STRONG))")
                && neutral_fn.contains(".hover(|s| {")
                && neutral_fn.contains(".border_color(rgb(ACCENT))"),
            "中性表面应为上下微渐变 + BORDER_STRONG 边，悬停转主题色描边"
        );
        let header_start = code.find("pub fn btn_header_link(").expect("应有顶栏无按钮样式操作");
        let header_end = code.find("pub fn btn_row_icon(").expect("应有列表行内按钮");
        let header_link = &code[header_start..header_end];
        assert!(
            !header_link.contains(".bg(")
                && header_link.contains(".border_color(rgba(0x00000000))")
                && header_link.contains("if hovered { 0xFFFFFF } else { TEXT_MUTED }")
                && header_link.contains(".text_color(rgb(color))")
                && header_link.contains(".child(icon(icon_name, 16., color))"),
            "顶栏按钮应去掉底色和描边，只保留图标与文字，悬停图标和文字都转白"
        );
        let disabled_start = code.find("pub fn btn_disabled(").expect("应有禁用按钮");
        let disabled_end = code.find("pub fn progress_bar(").expect("应有进度条组件");
        let disabled = &code[disabled_start..disabled_end];
        assert!(
            disabled.contains(".bg(rgb(RAISED))")
                && disabled.contains(".text_color(rgb(TEXT_FAINT))")
                && !disabled.contains("rgb(ACTIVE)")
                && !disabled.contains("TEXT_DISABLED"),
            "禁用按钮应有可见的深色底，不能和背景融为一体"
        );
        let icon_start = code.find("fn btn_icon_color(").expect("应有按钮图标配色表");
        let icon_end = code.find("pub fn btn_icon(").expect("应有图标按钮组件");
        let icon_block = &code[icon_start..icon_end];
        for needle in [
            "Btn::Primary => ACCENT_HOVER",
            "Btn::Open => 0xFFFFFF",
            "Btn::Install => 0xFFFFFF",
            "Btn::Success => TEXT_FAINT",
            "Btn::Warning => BTN_AMBER_FG",
            "Btn::Danger => 0xFFFFFF",
            "Btn::DangerSoft => ST_RED",
            "Btn::Subtle => TEXT_MUTED",
            "Btn::Control => TEXT_MUTED",
            "Btn::Ghost => TEXT_FAINT",
        ] {
            assert!(icon_block.contains(needle), "图标按钮配色应与深色文字同色系: {needle}");
        }
        let icon_only_start = code.find("pub fn icon_button(").expect("应有纯图标按钮组件");
        let icon_only_end = code.find("pub fn chip(").expect("应有 chip 组件");
        let icon_only = &code[icon_only_start..icon_only_end];
        assert!(
            icon_only.contains("neutral_surface(") && icon_only.contains(".rounded(px(8.))"),
            "纯图标按钮也要统一为 30×30 圆角 8 的中性表面"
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
        assert!(block.contains("task.progress_text()"), "状态行须显示阶段与当前 Mod 名");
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
