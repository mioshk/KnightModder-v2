//! 通用小组件。除 `icon()` 返回 `Svg` 外，其余全部返回 `Div`，调用方可以继续接
//! `.id()` / `.on_click()`。
//!
//! gpui 没有内置 Button/Label，Zed 的做法也是用 div 拼样式，这里保持一致：
//! 视觉对齐 SpaceKnife A2：扁平填色 + 1px 细描边，控件圆角 6px、面板 8px，
//! 图标统一 16px 描边；事件、id 与状态逻辑全部留在调用方。

use std::io::Cursor;
use std::sync::{Arc, Mutex};

use gpui::{
    div, fill, linear_color_stop, linear_gradient, point, prelude::*, px, App, Bounds, BoxShadow,
    Div, Element, FontWeight, GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId,
    LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, ScrollHandle,
    Stateful, Style, Svg, Window,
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

/// 分类标签：颜色按 `theme::tag_color` 的关键字规则取。
pub fn tag(text: impl Into<gpui::SharedString>) -> Div {
    let text = text.into();
    let (fg, bg) = tag_color(text.as_ref());
    badge(text, fg, bg)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Btn {
    Primary,
    /// 蓝底白字的强主按钮（插件中心「打开插件」）：40px 高、10px 圆角。
    Open,
    Install,
    Success,
    Subtle,
    /// 下载暂停 / 继续 / 取消等控制按钮：ACCENT_SOFT 底 + ACCENT 描边，避免融进列表/进度背景。
    Control,
    Ghost,
    Warning,
    Danger,
}

/// 所有按钮共用的尺寸与圆角，对齐 SpaceKnife 的 32px 控件高度与 6px 圆角。
fn btn_shape() -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .h(px(32.))
        .px(px(14.))
        .rounded(px(R_MD))
        .text_size(px(FS_BASE))
        .font_weight(FontWeight::NORMAL)
        .whitespace_nowrap()
}

fn btn_surface(kind: Btn) -> Div {
    let base = btn_shape().cursor_pointer();

    // 安装 / 已安装 / 更新为实色亮底 + 白字白图标（两套主题共用）；
    // Primary / Danger / Subtle / Ghost 保持深色语义底 + 同色系文字。
    match kind {
        Btn::Primary => base
            .bg(rgb(ACCENT_SOFT))
            .border_1()
            .border_color(rgb(ACCENT_SOFT))
            .text_color(rgb(ACCENT_HOVER))
            .hover(|s| {
                s.bg(rgb(ACCENT_SOFT_HOVER))
                    .border_color(rgb(ACCENT_SOFT_HOVER))
                    .text_color(rgb(TEXT))
            }),
        Btn::Open => base
            .h(px(40.))
            .rounded(px(10.))
            .bg(rgb(INSTALL_BG))
            .border_1()
            .border_color(rgb(INSTALL_BG))
            .text_color(rgb(0xFFFFFF))
            .font_weight(FontWeight::SEMIBOLD)
            .hover(|s| {
                s.bg(rgb(INSTALL_BG_HOVER))
                    .border_color(rgb(INSTALL_BG_HOVER))
                    .text_color(rgb(0xFFFFFF))
            }),
        Btn::Install => base
            .bg(rgb(INSTALL_BG))
            .border_1()
            .border_color(rgb(INSTALL_BG))
            .text_color(rgb(0xFFFFFF))
            .hover(|s| {
                s.bg(rgb(INSTALL_BG_HOVER))
                    .border_color(rgb(INSTALL_BG_HOVER))
                    .text_color(rgb(0xFFFFFF))
            }),
        // 已安装 = 禁用按钮配色（RAISED 底 + BORDER 描边 + TEXT_FAINT 字与图标），悬停不变。
        Btn::Success => base
            .bg(rgb(RAISED))
            .border_1()
            .border_color(rgb(BORDER))
            .text_color(rgb(TEXT_FAINT))
            .cursor(gpui::CursorStyle::Arrow)
            .hover(|s| {
                s.bg(rgb(RAISED))
                    .border_color(rgb(BORDER))
                    .text_color(rgb(TEXT_FAINT))
            }),
        Btn::Warning => base
            .bg(rgb(WARNING_BTN_BG))
            .border_1()
            .border_color(rgb(WARNING_BTN_BG))
            .text_color(rgb(0xFFFFFF))
            .hover(|s| {
                s.bg(rgb(WARNING_BTN_BG_HOVER))
                    .border_color(rgb(WARNING_BTN_BG_HOVER))
                    .text_color(rgb(0xFFFFFF))
            }),
        Btn::Danger => base
            .bg(rgb(DANGER_SOFT))
            .border_1()
            .border_color(rgb(DANGER_SOFT))
            .text_color(rgb(DANGER))
            .hover(|s| {
                s.bg(rgb(DANGER_SOFT_HOVER))
                    .border_color(rgb(DANGER_SOFT_HOVER))
                    .text_color(rgb(TEXT))
            }),
        Btn::Subtle => base
            .bg(rgb(RAISED))
            .border_1()
            .border_color(rgb(RAISED))
            .text_color(rgb(TEXT))
            .hover(|s| s.bg(rgb(PANEL_HOVER)).border_color(rgb(PANEL_HOVER))),
        // 下载控制（暂停/继续/取消）：ACCENT_SOFT 底 + ACCENT 描边，保证在列表与进度条上清晰可见。
        Btn::Control => base
            .bg(rgb(ACCENT_SOFT))
            .border_1()
            .border_color(rgb(ACCENT))
            .text_color(rgb(ACCENT_HOVER))
            .hover(|s| {
                s.bg(rgb(ACCENT_SOFT_HOVER))
                    .border_color(rgb(ACCENT_HOVER))
                    .text_color(rgb(TEXT))
            }),
        // 次要 / 取消：深色面板底 + 明显描边，不再透明融进背景。
        Btn::Ghost => base
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(BORDER_STRONG))
            .text_color(rgb(TEXT_MUTED))
            .hover(|s| {
                s.bg(rgb(PANEL_HOVER))
                    .border_color(rgb(ACCENT))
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
        Btn::Warning => 0xFFFFFF,
        Btn::Danger => DANGER,
        Btn::Subtle => TEXT,
        Btn::Control => ACCENT_HOVER,
        Btn::Ghost => TEXT_MUTED,
    }
}

/// 带图标的按钮（图标在左）。
pub fn btn_icon(
    text: impl Into<gpui::SharedString>,
    icon_name: &str,
    kind: Btn,
) -> Div {
    let color = btn_icon_color(kind);
    btn_surface(kind)
        .child(icon(icon_name, 16., color))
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

/// 在线 / 本地列表行内紧凑按钮：固定 76×28、圆角 6、12px 字、图标 13px、间距 5。
pub fn btn_row_icon(
    text: impl Into<gpui::SharedString>,
    icon_name: &'static str,
    kind: Btn,
) -> Div {
    let color = btn_icon_color(kind);
    btn_surface(kind)
        .w(px(76.))
        .h(px(28.))
        .px(px(0.))
        .gap(px(5.))
        .text_size(px(12.))
        .child(icon(icon_name, 13., color))
        .child(text.into())
}

/// 列表行内禁用/进行中按钮（安装中 / 已应用）：安装中为亮蓝底 + 白字白图标；
/// 已应用等普通禁用为 RAISED 底 + BORDER 描边 + TEXT_FAINT，图标 13px。
pub fn btn_row_disabled(
    text: impl Into<gpui::SharedString>,
    icon_name: &'static str,
    install_style: bool,
) -> Div {
    let base = btn_shape()
        .w(px(76.))
        .h(px(28.))
        .px(px(0.))
        .gap(px(5.))
        .text_size(px(12.));
    if install_style {
        base.bg(rgb(INSTALL_BG))
            .border_1()
            .border_color(rgb(INSTALL_BG))
            .text_color(rgb(0xFFFFFF))
            .child(icon(icon_name, 13., 0xFFFFFF))
            .child(text.into())
    } else {
        base.bg(rgb(RAISED))
            .border_1()
            .border_color(rgb(BORDER))
            .text_color(rgb(TEXT_FAINT))
            .child(icon(icon_name, 13., TEXT_FAINT))
            .child(text.into())
    }
}

/// 列表行内收藏星标：40×28 图标按钮，Subtle 同款底色，已收藏换 star-fill + ACCENT。
pub fn btn_row_star(filled: bool) -> Div {
    let fg = if filled { ACCENT } else { TEXT };
    btn_shape()
        .w(px(40.))
        .h(px(28.))
        .px(px(0.))
        .gap(px(0.))
        .cursor_pointer()
        .bg(rgb(RAISED))
        .border_1()
        .border_color(rgb(RAISED))
        .hover(|s| s.bg(rgb(PANEL_HOVER)).border_color(rgb(PANEL_HOVER)))
        .child(icon(if filled { "star-fill" } else { "star" }, 14., fg))
}

/// 在线页工具栏按钮底：Subtle 样式 + 1px 浅色描边（悬停描边提亮）。
fn toolbar_btn() -> Div {
    btn_shape()
        .cursor_pointer()
        .bg(rgb(RAISED))
        .border_1()
        .border_color(rgba(0xFFFFFF24))
        .text_color(rgb(TEXT))
        .hover(|s| {
            s.bg(rgb(PANEL_HOVER))
                .border_color(rgba(0xFFFFFF42))
        })
}

/// 在线页工具栏按钮（排序 / 筛选 / 一键翻译 / 刷新数据）。
pub fn btn_toolbar_icon(
    text: impl Into<gpui::SharedString>,
    icon_name: &'static str,
) -> Div {
    toolbar_btn()
        .child(icon(icon_name, 16., TEXT))
        .child(text.into())
}

/// 工具栏「收藏夹」按钮：Subtle 样式 + 浅描边，文字后带当前游戏已收藏的 Mod 数量；
/// 只看收藏开启时文字与 star-fill 转 ACCENT。
pub fn btn_favorite(active: bool, count: usize) -> Div {
    let fg = if active { ACCENT } else { TEXT };
    toolbar_btn()
        .text_color(rgb(fg))
        .child(icon(if active { "star-fill" } else { "star" }, 16., fg))
        .child(format!("收藏夹 {count}"))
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

/// 只有图标的方形按钮，用于工具栏：统一深色底，悬停换成面板悬停色。
pub fn icon_button(name: &'static str, _color: u32) -> Div {
    btn_shape()
        .w(px(32.))
        .px(px(0.))
        .cursor_pointer()
        .bg(rgb(RAISED))
        .border_1()
        .border_color(rgb(RAISED))
        .text_color(rgb(TEXT_MUTED))
        .hover(|s| {
            s.bg(rgb(PANEL_HOVER))
                .border_color(rgb(PANEL_HOVER))
                .text_color(rgb(TEXT))
        })
        .child(icon(name, 16., TEXT_MUTED))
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

/// 不可点击的按钮（版本不符 / 有任务在执行）：深色实底 + 暗字，保持可见但不抢眼。
pub fn btn_disabled(text: impl Into<gpui::SharedString>) -> Div {
    btn_shape()
        .bg(rgb(RAISED))
        .border_1()
        .border_color(rgb(BORDER))
        .text_color(rgb(TEXT_FAINT))
        .child(text.into())
}

/// 带图标的禁用按钮，和 `btn_icon` 的图标位置保持一致。
pub fn btn_disabled_icon(text: impl Into<gpui::SharedString>, icon_name: &'static str) -> Div {
    btn_shape()
        .bg(rgb(RAISED))
        .border_1()
        .border_color(rgb(BORDER))
        .text_color(rgb(TEXT_FAINT))
        .child(icon(icon_name, 16., TEXT_FAINT))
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
        assert!(shape.contains(".h(px(32.))"));
        assert!(shape.contains(".rounded(px(R_MD))"));
        assert!(shape.contains(".font_weight(FontWeight::NORMAL)"));

        let start = shape_end;
        let end = code.find("pub fn btn(").expect("应有按钮组件");
        let block = &code[start..end];
        let names = [
            "Btn::Primary",
            "Btn::Open",
            "Btn::Install",
            "Btn::Success",
            "Btn::Warning",
            "Btn::Danger",
            "Btn::Subtle",
            "Btn::Control",
            "Btn::Ghost",
        ];
        let positions: Vec<usize> = names
            .iter()
            .map(|name| block.find(name).unwrap_or_else(|| panic!("缺少 {name}")))
            .collect();
        // 按钮不使用渐变；安装 / 已安装 / 更新为实色亮底白字，其余保持深色语义底。
        assert!(
            !block.contains("linear_gradient(")
                && !block.contains("linear_color_stop(")
                && !block.contains("ON_ACCENT")
                && !block.contains("INSTALLED_BG")
                && !block.contains("INSTALLED_FG"),
            "按钮不得使用渐变或旧绿底令牌"
        );
        for index in 0..names.len() {
            let name = names[index];
            let end_ix = positions.get(index + 1).copied().unwrap_or(block.len());
            let variant = &block[positions[index]..end_ix];
            assert!(variant.contains(".bg(rgb("), "{name} 应有实色底");
            assert!(variant.contains(".border_1()"), "{name} 应有统一描边");
        }
        let dark_semantic = [
            (0usize, "ACCENT_SOFT", "ACCENT_HOVER", "ACCENT_SOFT_HOVER"),
            (5usize, "DANGER_SOFT", "DANGER", "DANGER_SOFT_HOVER"),
        ];
        for (index, bg, fg, hover_bg) in dark_semantic {
            let name = names[index];
            let end_ix = positions.get(index + 1).copied().unwrap_or(block.len());
            let variant = &block[positions[index]..end_ix];
            assert!(
                variant.contains(&format!(".bg(rgb({bg}))"))
                    && variant.contains(&format!(".text_color(rgb({fg}))")),
                "{name} 应为深色语义底 + 同色文字"
            );
            assert!(
                variant.contains(&format!(".bg(rgb({hover_bg}))")),
                "{name} 悬停应混合同色系深底"
            );
        }
        let solid = [
            (1usize, "INSTALL_BG", "INSTALL_BG_HOVER"),
            (2usize, "INSTALL_BG", "INSTALL_BG_HOVER"),
            (4usize, "WARNING_BTN_BG", "WARNING_BTN_BG_HOVER"),
        ];
        for (index, bg, hover_bg) in solid {
            let name = names[index];
            let end_ix = positions.get(index + 1).copied().unwrap_or(block.len());
            let variant = &block[positions[index]..end_ix];
            assert!(
                variant.contains(&format!(".bg(rgb({bg}))"))
                    && variant.contains(".text_color(rgb(0xFFFFFF))"),
                "{name} 应为实色亮底 + 白字"
            );
            assert!(
                variant.contains(&format!(".bg(rgb({hover_bg}))")),
                "{name} 悬停应提亮实色底"
            );
        }
        let success = &block[positions[3]..positions[4]];
        assert!(
            success.contains(".bg(rgb(RAISED))")
                && success.contains(".border_color(rgb(BORDER))")
                && success.contains(".text_color(rgb(TEXT_FAINT))"),
            "已安装应沿用禁用按钮配色（RAISED 底 + BORDER 边 + TEXT_FAINT 字）"
        );
        let subtle = &block[positions[6]..positions[7]];
        assert!(
            subtle.contains(".bg(rgb(RAISED))") && subtle.contains(".text_color(rgb(TEXT))"),
            "次级按钮应为深色实底 + 亮色文字"
        );
        let control = &block[positions[7]..positions[8]];
        assert!(
            control.contains(".bg(rgb(ACCENT_SOFT))")
                && control.contains(".border_color(rgb(ACCENT))")
                && control.contains(".text_color(rgb(ACCENT_HOVER))"),
            "暂停 / 取消控制按钮应为 ACCENT_SOFT 底 + ACCENT 描边 + ACCENT_HOVER 字，不能和背景同色"
        );
        let ghost = &block[positions[8]..block.len()];
        assert!(
            ghost.contains(".bg(rgb(PANEL))")
                && ghost.contains(".border_color(rgb(BORDER_STRONG))")
                && ghost.contains(".text_color(rgb(TEXT_MUTED))"),
            "取消 / 次要按钮必须有可见的深色底和描边，不能透明融进背景"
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
            "Btn::Warning => 0xFFFFFF",
            "Btn::Danger => DANGER",
            "Btn::Subtle => TEXT",
            "Btn::Control => ACCENT_HOVER",
            "Btn::Ghost => TEXT_MUTED",
        ] {
            assert!(icon_block.contains(needle), "图标按钮配色应与深色文字同色系: {needle}");
        }
        let icon_only_start = code.find("pub fn icon_button(").expect("应有纯图标按钮组件");
        let icon_only_end = code.find("pub fn chip(").expect("应有 chip 组件");
        let icon_only = &code[icon_only_start..icon_only_end];
        assert!(
            icon_only.contains(".bg(rgb(RAISED))") && icon_only.contains("rgb(PANEL_HOVER)"),
            "纯图标按钮也要统一深色底"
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
