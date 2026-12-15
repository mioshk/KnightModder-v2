//! 底部日志坞的可选中文本视图。
//!
//! gpui 0.2.2 没有可选中静态文本控件，这里按 `text_field.rs` 的画法做一份只读多行的：
//! 鼠标拖选、Ctrl+C 复制选中内容、右键复制（有选中复制选中，否则复制全部）。
//!
//! 视觉样式对齐组件库 `.log-view / .log-line / .log-time / .log-tag / .log-msg`：
//! 左右 12、上下 6/8、行间距 2；每行 = 等宽 10.5px 时间（TEXT_FAINT）+ 圆角 4 级别标签
//! （10px / 600，各自 soft 底）+ 12px 正文（TEXT 90%，单行省略）。

use gpui::{
    div, fill, point, prelude::*, px, relative, size, App, Bounds, ClipboardItem, Context,
    CursorStyle, DispatchPhase, Element, Entity, FocusHandle, Focusable, FontWeight,
    GlobalElementId, InspectorElementId, IntoElement, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, Render, ShapedLine, Style, TextRun,
    Window,
};

use crate::theme::*;
use crate::widgets::faint;

const ROW_GAP: f32 = 2.0;
const ROW_STRIDE: f32 = 24.0;
const CONTENT_HEIGHT: f32 = 20.0;
const TIME_FONT_SIZE: f32 = 10.5;
const TAG_FONT_SIZE: f32 = 10.0;
const MSG_FONT_SIZE: f32 = 12.0;
const TAG_PAD_X: f32 = 6.0;
const TAG_RADIUS: f32 = 4.0;

#[derive(Clone)]
pub struct LogLineData {
    pub display: String,
    pub time_len: usize,
    pub label_len: usize,
    pub text_len: usize,
    pub color: u32,
    pub tag_bg: u32,
}

impl LogLineData {
    fn parts(&self) -> (&str, &str, &str) {
        let time_end = self.time_len.min(self.display.len());
        let time = &self.display[..time_end];
        let label_start = (time_end + 1).min(self.display.len());
        let label_end = (label_start + self.label_len).min(self.display.len());
        let label = &self.display[label_start..label_end];
        let msg_start = (label_end + 1).min(self.display.len());
        let msg = &self.display[msg_start..];
        (time, label, msg)
    }
}

#[derive(Clone)]
struct LogRowLayout {
    time: ShapedLine,
    label: ShapedLine,
    msg: ShapedLine,
    time_x: Pixels,
    label_bg_x: Pixels,
    label_text_x: Pixels,
    label_bg_w: Pixels,
    msg_x: Pixels,
    msg_display_len: usize,
}

pub struct LogView {
    focus_handle: FocusHandle,
    lines: Vec<LogLineData>,
    text: String,
    offsets: Vec<usize>,
    anchor: usize,
    selection: std::ops::Range<usize>,
    selecting: bool,
    last_rows: Vec<LogRowLayout>,
    last_bounds: Option<Bounds<Pixels>>,
}

impl LogView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            lines: Vec::new(),
            text: String::new(),
            offsets: Vec::new(),
            anchor: 0,
            selection: 0..0,
            selecting: false,
            last_rows: Vec::new(),
            last_bounds: None,
        }
    }

    pub fn set_lines(&mut self, lines: Vec<LogLineData>) {
        let same = self.lines.len() == lines.len()
            && self
                .lines
                .iter()
                .zip(lines.iter())
                .all(|(a, b)| a.display == b.display);
        if same {
            return;
        }
        self.lines = lines;
        let mut text = String::new();
        let mut offsets = Vec::with_capacity(self.lines.len());
        for line in &self.lines {
            offsets.push(text.len());
            text.push_str(&line.display);
            text.push('\n');
        }
        self.text = text;
        self.offsets = offsets;
        self.anchor = 0;
        self.selection = 0..0;
    }

    fn content_height(&self) -> f32 {
        let n = self.lines.len();
        if n == 0 {
            0.0
        } else {
            n as f32 * ROW_STRIDE - ROW_GAP
        }
    }

    fn selected_text(&self) -> Option<String> {
        if self.selection.is_empty() {
            return None;
        }
        self.text.get(self.selection.clone()).map(str::to_string)
    }

    fn copy_selected(&mut self, _: &crate::text_field::Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn copy_right_click(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let text = self.selected_text().unwrap_or_else(|| self.text.clone());
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle);
        self.selecting = true;
        let offset = self.index_for_position(event.position);
        self.anchor = offset;
        self.selection = offset..offset;
        cx.notify();
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.selecting = false;
    }

    fn select_to(&mut self, position: Point<Pixels>) {
        let offset = self.index_for_position(position);
        self.selection = self.anchor.min(offset)..self.anchor.max(offset);
    }

    fn index_for_position(&self, position: Point<Pixels>) -> usize {
        let Some(bounds) = self.last_bounds else {
            return 0;
        };
        if self.lines.is_empty() {
            return 0;
        }
        let row = ((position.y - bounds.top()) / px(ROW_STRIDE))
            .floor()
            .max(0.) as usize;
        let row = row.min(self.lines.len() - 1);
        let Some(layout) = self.last_rows.get(row) else {
            return self.offsets[row];
        };
        let line = &self.lines[row];
        let x = position.x - bounds.left();
        let local_x = |base: Pixels| if x < base { px(0.) } else { x - base };
        let time_end = layout.time_x + layout.time.width;
        let label_end = layout.label_bg_x + layout.label_bg_w;
        if x <= time_end + px(4.) {
            let col = layout
                .time
                .closest_index_for_x(local_x(layout.time_x))
                .min(line.time_len);
            self.offsets[row] + col
        } else if x <= label_end + px(4.) {
            let col = layout
                .label
                .closest_index_for_x(local_x(layout.label_text_x))
                .min(line.label_len);
            self.offsets[row] + line.time_len + 1 + col
        } else {
            let col = layout
                .msg
                .closest_index_for_x(local_x(layout.msg_x))
                .min(layout.msg_display_len);
            self.offsets[row] + line.time_len + 1 + line.label_len + 1 + col
        }
    }
}

impl Focusable for LogView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for LogView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .track_focus(&self.focus_handle)
            .key_context("LogView")
            .cursor(CursorStyle::IBeam)
            .w_full()
            .px(px(12.))
            .pt(px(6.))
            .pb(px(8.))
            .min_h(px(self.content_height()))
            .font_family(UI_FONT)
            .text_size(px(FS_SM))
            .line_height(px(CONTENT_HEIGHT))
            .on_action(cx.listener(Self::copy_selected))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::copy_right_click))
            .when(self.lines.is_empty(), |d| d.child(faint("（暂无日志）")))
            .child(LogTextElement { view: cx.entity() })
    }
}

struct LogTextElement {
    view: Entity<LogView>,
}

struct LogTextPrepaint {
    rows: Vec<LogRowLayout>,
    tag_bgs: Vec<PaintQuad>,
    selection: Vec<PaintQuad>,
}

fn shape_piece(
    window: &mut Window,
    text: &str,
    font_size: Pixels,
    font: gpui::Font,
    color: gpui::Rgba,
) -> ShapedLine {
    let runs = [TextRun {
        len: text.len(),
        font,
        color: color.into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    }];
    window
        .text_system()
        .shape_line(text.to_owned().into(), font_size, &runs, None)
}

impl IntoElement for LogTextElement {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for LogTextElement {
    type RequestLayoutState = ();
    type PrepaintState = LogTextPrepaint;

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
        let view = self.view.read(cx);
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = px(view.content_height()).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let view = self.view.read(cx);
        let style = window.text_style();
        let base_font = style.font();
        let mut time_font = base_font.clone();
        time_font.family = MONO_FONT.into();
        let mut tag_font = base_font.clone();
        tag_font.weight = FontWeight::SEMIBOLD;
        let msg_color = rgba(with_alpha(TEXT, 0xE6));

        let mut rows = Vec::with_capacity(view.lines.len());
        let mut tag_bgs = Vec::with_capacity(view.lines.len());

        for (index, line) in view.lines.iter().enumerate() {
            let (time, label, msg) = line.parts();
            let time_line = shape_piece(
                window,
                time,
                px(TIME_FONT_SIZE),
                time_font.clone(),
                rgb(TEXT_FAINT),
            );
            let label_line = shape_piece(
                window,
                label,
                px(TAG_FONT_SIZE),
                tag_font.clone(),
                rgb(line.color),
            );
            let msg_full = shape_piece(
                window,
                msg,
                px(MSG_FONT_SIZE),
                base_font.clone(),
                msg_color,
            );

            let time_x = px(0.);
            let label_bg_x = time_line.width + px(8.);
            let label_text_x = label_bg_x + px(TAG_PAD_X);
            let label_bg_w = label_line.width + px(TAG_PAD_X * 2.);
            let msg_x = label_bg_x + label_bg_w + px(8.);

            let available = bounds.size.width - msg_x;
            let (msg_line, msg_display_len) =
                if msg_full.width > available && available > px(0.) && !msg.is_empty() {
                    let ellipsis = shape_piece(
                        window,
                        "…",
                        px(MSG_FONT_SIZE),
                        base_font.clone(),
                        msg_color,
                    );
                    let cut_x = (available - ellipsis.width).max(px(0.));
                    let mut cut = msg_full.closest_index_for_x(cut_x).min(msg.len());
                    while cut > 0 && !msg.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    let truncated = format!("{}…", &msg[..cut]);
                    let line = shape_piece(
                        window,
                        &truncated,
                        px(MSG_FONT_SIZE),
                        base_font.clone(),
                        msg_color,
                    );
                    (line, cut)
                } else {
                    (msg_full, msg.len())
                };

            let row_top = bounds.top() + px(ROW_STRIDE * index as f32);
            tag_bgs.push(
                fill(
                    Bounds::new(
                        point(bounds.left() + label_bg_x, row_top + px(2.)),
                        size(label_bg_w, px(18.)),
                    ),
                    rgb(line.tag_bg),
                )
                .corner_radii(px(TAG_RADIUS)),
            );

            rows.push(LogRowLayout {
                time: time_line,
                label: label_line,
                msg: msg_line,
                time_x,
                label_bg_x,
                label_text_x,
                label_bg_w,
                msg_x,
                msg_display_len,
            });
        }

        let mut selection = Vec::new();
        if !view.selection.is_empty() {
            for (index, layout) in rows.iter().enumerate() {
                let Some(base) = view.offsets.get(index).copied() else {
                    continue;
                };
                let line = &view.lines[index];
                let time_start = base;
                let time_end = time_start + line.time_len;
                let label_start = time_end + 1;
                let label_end = label_start + line.label_len;
                let msg_start = label_end + 1;
                let msg_end = msg_start + layout.msg_display_len;
                let row_top = bounds.top() + px(ROW_STRIDE * index as f32) + px(1.);
                let mut push_piece = |piece_start: usize,
                                      piece_end: usize,
                                      shaped: &ShapedLine,
                                      x0: Pixels| {
                    let from = view.selection.start.max(piece_start);
                    let to = view.selection.end.min(piece_end);
                    if from >= to {
                        return;
                    }
                    let x1 = x0 + shaped.x_for_index(from - piece_start);
                    let x2 = x0 + shaped.x_for_index(to - piece_start);
                    if x2 > x1 {
                        selection.push(fill(
                            Bounds::from_corners(
                                point(bounds.left() + x1, row_top),
                                point(bounds.left() + x2, row_top + px(CONTENT_HEIGHT)),
                            ),
                            rgba(0x4C8DFF55),
                        ));
                    }
                };
                push_piece(time_start, time_end, &layout.time, layout.time_x);
                push_piece(label_start, label_end, &layout.label, layout.label_text_x);
                push_piece(msg_start, msg_end, &layout.msg, layout.msg_x);
            }
        }

        self.view.update(cx, |view, _| {
            view.last_rows = rows.clone();
            view.last_bounds = Some(bounds);
        });

        LogTextPrepaint {
            rows,
            tag_bgs,
            selection,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        // 拖拽期间监听整个窗口的鼠标移动，移出日志框后仍能继续框选。
        window.on_mouse_event({
            let view = self.view.clone();
            move |event: &MouseMoveEvent, phase, _window, cx| {
                if phase != DispatchPhase::Bubble || !event.dragging() {
                    return;
                }
                view.update(cx, |view, cx| {
                    if !view.selecting {
                        return;
                    }
                    view.select_to(event.position);
                    cx.notify();
                });
            }
        });

        window.on_mouse_event({
            let view = self.view.clone();
            move |event: &MouseUpEvent, phase, _window, cx| {
                if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
                    return;
                }
                view.update(cx, |view, cx| {
                    if view.selecting {
                        view.selecting = false;
                        cx.notify();
                    }
                });
            }
        });

        for quad in prepaint.tag_bgs.drain(..) {
            window.paint_quad(quad);
        }
        for quad in prepaint.selection.drain(..) {
            window.paint_quad(quad);
        }
        for (index, layout) in prepaint.rows.iter().enumerate() {
            let row_top = bounds.top() + px(ROW_STRIDE * index as f32);
            let content_top = row_top + px(1.);
            let _ = layout.time.paint(
                point(bounds.left() + layout.time_x, content_top),
                px(CONTENT_HEIGHT),
                window,
                cx,
            );
            let _ = layout.label.paint(
                point(bounds.left() + layout.label_text_x, row_top + px(3.)),
                px(16.),
                window,
                cx,
            );
            let _ = layout.msg.paint(
                point(bounds.left() + layout.msg_x, content_top),
                px(CONTENT_HEIGHT),
                window,
                cx,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn log_text_is_inset_from_edges() {
        let src = include_str!("log_view.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let start = code
            .find("impl Render for LogView")
            .expect("日志视图应有 Render 实现");
        let end = code[start..]
            .find("struct LogTextElement")
            .expect("日志文本元素应紧跟 Render 实现")
            + start;
        let block = &code[start..end];
        assert!(block.contains(".px(px(12.))"), "日志文本应左右留白");
    }
}
