//! 底部日志坞的可选中文本视图。
//!
//! gpui 0.2.2 没有可选中静态文本控件，这里按 `text_field.rs` 的画法做一份只读多行的：
//! 鼠标拖选、Ctrl+C 复制选中内容、右键复制（有选中复制选中，否则复制全部）。

use gpui::{
    div, fill, point, prelude::*, px, relative, rgb, rgba, App, Bounds, ClipboardItem, Context,
    CursorStyle, DispatchPhase, Element, Entity, FocusHandle, Focusable, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PaintQuad, Pixels, Point, Render, ShapedLine, Style, TextRun, Window,
};

use crate::theme::*;
use crate::widgets::faint;

#[derive(Clone)]
pub struct LogLineData {
    pub display: String,
    pub time_len: usize,
    pub label_len: usize,
    pub text_len: usize,
    pub color: u32,
}

pub struct LogView {
    focus_handle: FocusHandle,
    lines: Vec<LogLineData>,
    text: String,
    offsets: Vec<usize>,
    anchor: usize,
    selection: std::ops::Range<usize>,
    selecting: bool,
    last_lines: Vec<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
    line_height: Pixels,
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
            last_lines: Vec::new(),
            last_bounds: None,
            line_height: px(16.),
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
        let row = ((position.y - bounds.top()) / self.line_height)
            .floor()
            .max(0.)
            as usize;
        let row = row.min(self.lines.len() - 1);
        let col = self
            .last_lines
            .get(row)
            .map(|line| line.closest_index_for_x(position.x - bounds.left()))
            .unwrap_or(0)
            .min(self.lines[row].display.len());
        self.offsets[row] + col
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
            .min_h(self.line_height * self.lines.len().max(1) as f32)
            .font_family(MONO_FONT)
            .text_size(px(FS_XS))
            .line_height(px(16.))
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
    lines: Vec<ShapedLine>,
    selection: Vec<PaintQuad>,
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
        style.size.height = (view.line_height * view.lines.len().max(1) as f32).into();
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
        let font = style.font();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = view.line_height;
        let make_run = |len: usize, color: u32| TextRun {
            len,
            font: font.clone(),
            color: rgb(color).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };

        let mut shaped = Vec::with_capacity(view.lines.len());
        for line in &view.lines {
            let runs = vec![
                make_run(line.time_len, TEXT_FAINT),
                make_run(2, TEXT_FAINT), // " ["
                make_run(line.label_len, line.color),
                make_run(2, TEXT_FAINT), // "] "
                make_run(line.text_len, line.color),
            ];
            shaped.push(window.text_system().shape_line(
                line.display.clone().into(),
                font_size,
                &runs,
                None,
            ));
        }

        let mut selection = Vec::new();
        if !view.selection.is_empty() {
            for (index, line) in shaped.iter().enumerate() {
                let Some(start) = view.offsets.get(index).copied() else {
                    continue;
                };
                let end = start + view.lines[index].display.len();
                let from = view.selection.start.max(start);
                let to = view.selection.end.min(end);
                if from >= to {
                    continue;
                }
                let x1 = line.x_for_index(from - start);
                let x2 = line.x_for_index(to - start);
                let y = bounds.top() + line_height * index as f32;
                selection.push(fill(
                    Bounds::from_corners(
                        point(bounds.left() + x1, y),
                        point(bounds.left() + x2, y + line_height),
                    ),
                    rgba(0x4C8DFF55),
                ));
            }
        }

        self.view.update(cx, |view, _| {
            view.last_lines = shaped.clone();
            view.last_bounds = Some(bounds);
        });

        LogTextPrepaint { lines: shaped, selection }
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

        for quad in prepaint.selection.drain(..) {
            window.paint_quad(quad);
        }
        let line_height = self.view.read(cx).line_height;
        for (index, line) in prepaint.lines.iter().enumerate() {
            let y = bounds.top() + line_height * index as f32;
            let _ = line.paint(point(bounds.left(), y), line_height, window, cx);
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
