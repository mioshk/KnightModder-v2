//! 多行文本输入框，供本地 Mod 笔记编辑使用。
//!
//! 与 `text_field.rs` 的单行输入分开：这里保留换行、支持上下移动与回车换行，
//! 并且不会改变搜索框 / Cookie 输入框的单行行为。

use std::ops::Range;

use gpui::{
    actions, div, fill, point, prelude::*, px, relative, size, App, Bounds,
    ClipboardItem, Context, CursorStyle, Element, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, FocusHandle, Focusable, FontWeight, GlobalElementId, InspectorElementId,
    KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad,
    Pixels, Point, Render, SharedString, Style, TextAlign, TextRun, UTF16Selection,
    UnderlineStyle, Window, WrappedLine,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::theme::*;

actions!(
    knightmodder_textarea,
    [
        Backspace,
        Delete,
        Left,
        Right,
        Up,
        Down,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectAll,
        Home,
        End,
        SelectHome,
        SelectEnd,
        Paste,
        Copy,
        Cut,
        Enter,
    ]
);

/// 多行输入专用键位。带 `TextArea` 上下文，优先级高于全局单行输入框绑定。
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, Some("TextArea")),
        KeyBinding::new("delete", Delete, Some("TextArea")),
        KeyBinding::new("left", Left, Some("TextArea")),
        KeyBinding::new("right", Right, Some("TextArea")),
        KeyBinding::new("up", Up, Some("TextArea")),
        KeyBinding::new("down", Down, Some("TextArea")),
        KeyBinding::new("shift-left", SelectLeft, Some("TextArea")),
        KeyBinding::new("shift-right", SelectRight, Some("TextArea")),
        KeyBinding::new("shift-up", SelectUp, Some("TextArea")),
        KeyBinding::new("shift-down", SelectDown, Some("TextArea")),
        KeyBinding::new("ctrl-a", SelectAll, Some("TextArea")),
        KeyBinding::new("home", Home, Some("TextArea")),
        KeyBinding::new("end", End, Some("TextArea")),
        KeyBinding::new("shift-home", SelectHome, Some("TextArea")),
        KeyBinding::new("shift-end", SelectEnd, Some("TextArea")),
        KeyBinding::new("ctrl-v", Paste, Some("TextArea")),
        KeyBinding::new("ctrl-c", Copy, Some("TextArea")),
        KeyBinding::new("ctrl-x", Cut, Some("TextArea")),
        KeyBinding::new("enter", Enter, Some("TextArea")),
    ]);
}

fn line_height() -> Pixels {
    px(20.)
}

fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// 系统截图有时会把图片文件路径一起塞进剪贴板文本。
/// 这类路径不应该被粘贴进笔记正文，图片本身会由编辑器单独插入。
fn is_image_path_text(text: &str) -> bool {
    let trimmed = text.trim().trim_matches('"').trim_matches('\'');
    if trimmed.is_empty() || trimmed.lines().count() != 1 {
        return false;
    }
    let file_name = trimmed
        .rsplit(|ch| ch == '\\' || ch == '/')
        .next()
        .unwrap_or(trimmed)
        .to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp", ".tif", ".tiff"]
        .iter()
        .any(|ext| file_name.ends_with(ext))
}

/// 按 `\n` 切成逻辑行的字节区间；空文本也算一行，保证光标总落在某一行上。
fn logical_lines(text: &str) -> Vec<Range<usize>> {
    let mut lines = Vec::new();
    let mut start = 0;
    for (index, ch) in text.char_indices() {
        if ch == '\n' {
            lines.push(start..index);
            start = index + 1;
        }
    }
    lines.push(start..text.len());
    lines
}

fn line_index_for_offset(lines: &[Range<usize>], offset: usize) -> usize {
    lines
        .iter()
        .position(|line| offset <= line.end)
        .unwrap_or_else(|| lines.len().saturating_sub(1))
}

/// 一个逻辑行折行后每一视觉行的起始字节（相对逻辑行起点），末尾附逻辑行长度。
fn row_breaks(line: &WrappedLine) -> Vec<usize> {
    let mut breaks = Vec::with_capacity(line.wrap_boundaries().len() + 2);
    breaks.push(0);
    let runs = line.runs();
    let line_len = line.len();
    for boundary in line.wrap_boundaries() {
        let Some(index) = runs
            .get(boundary.run_ix)
            .and_then(|run| run.glyphs.get(boundary.glyph_ix))
            .map(|glyph| glyph.index.min(line_len))
        else {
            continue;
        };
        if index > *breaks.last().unwrap_or(&0) && index < line_len {
            breaks.push(index);
        }
    }
    breaks.push(line_len);
    breaks
}

fn offset_for_column(text: &str, line: &Range<usize>, column: usize) -> usize {
    text[line.clone()]
        .char_indices()
        .nth(column)
        .map(|(index, _)| line.start + index)
        .unwrap_or(line.end)
}

fn column_for_offset(text: &str, line: &Range<usize>, offset: usize) -> usize {
    let end = offset.clamp(line.start, line.end);
    text[line.start..end].chars().count()
}

pub struct TextArea {
    focus_handle: FocusHandle,
    content: SharedString,
    placeholder: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    last_lines: Vec<WrappedLine>,
    line_ranges: Vec<Range<usize>>,
    /// 每个逻辑行在视觉行里的起始行号，末尾多一个总视觉行数哨兵。
    last_row_offsets: Vec<usize>,
    last_bounds: Option<Bounds<Pixels>>,
    is_selecting: bool,
    /// 分排模式下文字输入框不自己画边框（由弹层统一画）。
    framed: bool,
}

impl TextArea {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            content: "".into(),
            placeholder: placeholder.into(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            last_lines: Vec::new(),
            line_ranges: Vec::new(),
            last_row_offsets: Vec::new(),
            last_bounds: None,
            is_selecting: false,
            framed: true,
        }
    }

    /// 清空内容，新建 / 取消方案编辑时复用同一个输入框。
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.set_content("", cx);
    }

    /// 给全局 Ctrl+A 判断焦点用，避免抢走列表的全选。
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus_handle
    }

    pub fn content(&self) -> String {
        self.content.to_string()
    }

    /// 当前光标所在的 UTF-8 字节位置，供图片块插入到文字中间。
    pub fn caret_offset(&self) -> usize {
        self.cursor_offset()
    }

    /// 把光标移到开头，用于图片插入后从图片后面继续输入。
    pub fn move_caret_to_start(&mut self, cx: &mut Context<Self>) {
        self.move_to(0, cx);
    }

    /// 跨文字段移动光标时，把光标放到指定字节位置。
    pub fn set_caret(&mut self, offset: usize, cx: &mut Context<Self>) {
        let offset = offset.min(self.content.len());
        self.move_to(offset, cx);
    }

    /// 分排模式下文字输入框不自己画边框，由弹层统一绘制。
    pub fn set_bare(&mut self, cx: &mut Context<Self>) {
        self.framed = false;
        cx.notify();
    }

    /// 编辑器级 Ctrl+A：由外层调用，全选这段文字。
    pub fn select_all_text(&mut self, cx: &mut Context<Self>) {
        self.move_to(0, cx);
        self.select_to(self.content.len(), cx);
    }

    /// 打开不同 Mod 的笔记时整段替换内容，并把光标放到末尾。
    pub fn set_content(&mut self, text: &str, cx: &mut Context<Self>) {
        self.content = normalize_newlines(text).into();
        let end = self.content.len();
        self.selected_range = end..end;
        self.selection_reversed = false;
        self.marked_range = None;
        cx.notify();
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), cx);
        } else {
            self.move_to(self.selected_range.start, cx);
        }
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), cx);
        } else {
            self.move_to(self.selected_range.end, cx);
        }
    }

    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(-1, false, cx);
    }

    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(1, false, cx);
    }

    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(-1, true, cx);
    }

    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(1, true, cx);
    }

    fn move_vertical(&mut self, delta: isize, selecting: bool, cx: &mut Context<Self>) {
        // 已渲染过就按折行后的视觉行上下移动，长说明换行后也能逐行走。
        if self.layout_is_current() {
            if let Some(target) = self.vertical_target(delta) {
                if selecting {
                    self.select_to(target, cx);
                } else {
                    self.move_to(target, cx);
                }
            }
            return;
        }
        let lines = logical_lines(&self.content);
        let offset = self.cursor_offset();
        let current = line_index_for_offset(&lines, offset);
        let target_index = current as isize + delta;
        if target_index < 0 || target_index >= lines.len() as isize {
            return;
        }
        let target_line = &lines[target_index as usize];
        let column = column_for_offset(&self.content, &lines[current], offset);
        let target = offset_for_column(&self.content, target_line, column);
        if selecting {
            self.select_to(target, cx);
        } else {
            self.move_to(target, cx);
        }
    }

    fn layout_is_current(&self) -> bool {
        if self.last_lines.is_empty()
            || self.line_ranges.is_empty()
            || self.last_lines.len() != self.line_ranges.len()
            || self.last_row_offsets.len() != self.line_ranges.len() + 1
        {
            return false;
        }
        self.line_ranges == logical_lines(&self.content)
    }

    /// 光标在折行后布局里的全局视觉行号与行内 x 偏移。
    fn visual_caret(&self, offset: usize) -> Option<(usize, Pixels)> {
        if self.last_lines.is_empty()
            || self.line_ranges.is_empty()
            || self.last_lines.len() != self.line_ranges.len()
            || self.last_row_offsets.len() != self.line_ranges.len() + 1
        {
            return None;
        }
        let line_ix = line_index_for_offset(&self.line_ranges, offset)
            .min(self.last_lines.len().saturating_sub(1));
        let line_range = &self.line_ranges[line_ix];
        let shaped = self.last_lines.get(line_ix)?;
        let rel = offset.clamp(line_range.start, line_range.end) - line_range.start;
        let rel = rel.min(shaped.len());
        let pos = shaped.position_for_index(rel, line_height())?;
        let rows = row_breaks(shaped).len().saturating_sub(1).max(1);
        let row_in_line = ((pos.y / line_height()).round().max(0.) as usize).min(rows - 1);
        let row = self.last_row_offsets.get(line_ix).copied()? + row_in_line;
        Some((row, pos.x))
    }

    fn vertical_target(&self, delta: isize) -> Option<usize> {
        let offset = self.cursor_offset();
        let (row, x) = self.visual_caret(offset)?;
        let total_rows = *self.last_row_offsets.last()?;
        let target_row = row as isize + delta;
        if target_row < 0 || target_row >= total_rows as isize {
            return None;
        }
        let target_row = target_row as usize;
        let target_line = (0..self.line_ranges.len()).find(|&i| {
            target_row >= self.last_row_offsets[i] && target_row < self.last_row_offsets[i + 1]
        })?;
        let shaped = self.last_lines.get(target_line)?;
        let rel_row = target_row - self.last_row_offsets[target_line];
        let y = line_height() * (rel_row as f32 + 0.5);
        let index = match shaped.index_for_position(point(x, y), line_height()) {
            Ok(ix) | Err(ix) => ix,
        };
        let line_range = &self.line_ranges[target_line];
        let index = index.min(shaped.len()).min(line_range.len());
        Some(line_range.start + index)
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), cx);
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
        self.select_to(self.content.len(), cx);
    }

    fn current_line(&self) -> Range<usize> {
        let lines = logical_lines(&self.content);
        lines[line_index_for_offset(&lines, self.cursor_offset())].clone()
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        let start = self.current_line().start;
        self.move_to(start, cx);
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        let end = self.current_line().end;
        self.move_to(end, cx);
    }

    fn select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        let start = self.current_line().start;
        self.select_to(start, cx);
    }

    fn select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        let end = self.current_line().end;
        self.select_to(end, cx);
    }

    fn enter(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        self.replace_text_in_range(None, "\n", window, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.previous_boundary(self.cursor_offset()), cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.next_boundary(self.cursor_offset()), cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        if is_image_path_text(&text) {
            return;
        }
        self.replace_text_in_range(None, &normalize_newlines(&text), window, cx);
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
            self.replace_text_in_range(None, "", window, cx);
        }
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle);
        self.is_selecting = true;
        if event.modifiers.shift {
            self.select_to(self.index_for_mouse_position(event.position), cx);
        } else {
            self.move_to(self.index_for_mouse_position(event.position), cx);
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_selecting {
            self.select_to(self.index_for_mouse_position(event.position), cx);
        }
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.selected_range = offset..offset;
        cx.notify();
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        // 空内容时显示的是占位提示，点击位置不能换算成占位文字的字节偏移，
        // 否则光标会落到一段并不存在的内容里，输入被写到错误位置。
        if self.content.is_empty() {
            return 0;
        }
        if self.last_lines.is_empty()
            || self.line_ranges.is_empty()
            || self.last_lines.len() != self.line_ranges.len()
            || self.last_row_offsets.len() != self.line_ranges.len() + 1
        {
            return 0;
        }
        let Some(bounds) = self.last_bounds.as_ref() else {
            return 0;
        };
        let total_rows = self.last_row_offsets.last().copied().unwrap_or(0);
        if total_rows == 0 {
            return 0;
        }
        let y = (position.y - bounds.top()).max(px(0.));
        let row = ((y / line_height()).floor().max(0.) as usize).min(total_rows - 1);
        let line_ix = (0..self.line_ranges.len())
            .find(|&i| row >= self.last_row_offsets[i] && row < self.last_row_offsets[i + 1])
            .unwrap_or(self.line_ranges.len() - 1)
            .min(self.last_lines.len() - 1);
        let line_range = &self.line_ranges[line_ix];
        let content_len = self.content.len();
        let line_start = line_range.start.min(content_len);
        let line_end = line_range.end.min(content_len).max(line_start);
        let Some(shaped) = self.last_lines.get(line_ix) else {
            return line_start;
        };
        let rel_row = row.saturating_sub(self.last_row_offsets[line_ix]);
        let x = (position.x - bounds.left()).max(px(0.));
        let y_in_line = line_height() * (rel_row as f32 + 0.5);
        let index = match shaped.index_for_position(point(x, y_in_line), line_height()) {
            Ok(ix) | Err(ix) => ix,
        };
        let index = index.min(shaped.len()).min(line_end - line_start);
        line_start + index
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        if self.selection_reversed {
            self.selected_range.start = offset;
        } else {
            self.selected_range.end = offset;
        }
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        cx.notify();
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;
        for ch in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }
        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;
        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }
        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(idx, _)| (idx < offset).then_some(idx))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(idx, _)| (idx > offset).then_some(idx))
            .unwrap_or(self.content.len())
    }
}

impl EntityInputHandler for TextArea {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        self.marked_range = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let len = self.content.len();
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        let start = range.start.min(len);
        let end = range.end.min(len).max(start);
        let new_text = normalize_newlines(new_text);
        self.content = (self.content[0..start].to_owned() + &new_text + &self.content[end..]).into();
        let caret = start + new_text.len();
        self.selected_range = caret..caret;
        self.selection_reversed = false;
        self.marked_range.take();
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let len = self.content.len();
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        let start = range.start.min(len);
        let end = range.end.min(len).max(start);
        let new_text = normalize_newlines(new_text);
        self.content = (self.content[0..start].to_owned() + &new_text + &self.content[end..]).into();
        if !new_text.is_empty() {
            self.marked_range = Some(start..start + new_text.len());
        } else {
            self.marked_range = None;
        }
        self.selected_range = new_selected_range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .map(|new_range| {
                (start + new_range.start.min(new_text.len()))
                    ..(start + new_range.end.min(new_text.len()))
            })
            .unwrap_or_else(|| {
                let caret = start + new_text.len();
                caret..caret
            });
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.range_from_utf16(&range_utf16);
        if self.last_lines.is_empty()
            || self.line_ranges.is_empty()
            || self.last_lines.len() != self.line_ranges.len()
            || self.last_row_offsets.len() != self.line_ranges.len() + 1
        {
            return None;
        }
        let start = range.start.min(self.content.len());
        let line_ix = line_index_for_offset(&self.line_ranges, start)
            .min(self.last_lines.len().saturating_sub(1));
        let line_range = &self.line_ranges[line_ix];
        let shaped = self.last_lines.get(line_ix)?;
        let line_len = shaped.len();
        let s = (start.clamp(line_range.start, line_range.end) - line_range.start).min(line_len);
        let e = (range
            .end
            .clamp(range.start, line_range.end)
            .saturating_sub(line_range.start))
        .min(line_len);
        let breaks = row_breaks(shaped);
        let row_base = self.last_row_offsets.get(line_ix).copied()?;
        if s >= e {
            // 空选区只返回光标位置的零宽矩形。
            let pos = shaped.position_for_index(s, line_height())?;
            let rows = breaks.len().saturating_sub(1).max(1);
            let row_in_line = ((pos.y / line_height()).round().max(0.) as usize).min(rows - 1);
            let top = bounds.top() + line_height() * (row_base + row_in_line) as f32;
            return Some(Bounds::from_corners(
                point(bounds.left() + pos.x, top),
                point(bounds.left() + pos.x, top + line_height()),
            ));
        }
        let mut top_row: Option<usize> = None;
        let mut bottom_row = 0usize;
        let mut min_x = px(0.);
        let mut max_x = px(0.);
        for row_ix in 0..breaks.len().saturating_sub(1) {
            let row_start = breaks[row_ix];
            let row_end = breaks[row_ix + 1];
            let a = s.max(row_start).min(row_end);
            let b = e.max(row_start).min(row_end);
            if a >= b {
                continue;
            }
            let origin_x = shaped.unwrapped_layout.x_for_index(row_start);
            let x1 = shaped.unwrapped_layout.x_for_index(a) - origin_x;
            let x2 = shaped.unwrapped_layout.x_for_index(b) - origin_x;
            let row = row_base + row_ix;
            if top_row.is_none() {
                top_row = Some(row);
                min_x = x1;
                max_x = x2;
            } else {
                max_x = max_x.max(x2);
            }
            bottom_row = row;
        }
        let top_row = top_row?;
        let max_x = max_x.min(bounds.size.width);
        Some(Bounds::from_corners(
            point(bounds.left() + min_x, bounds.top() + line_height() * top_row as f32),
            point(
                bounds.left() + max_x,
                bounds.top() + line_height() * (bottom_row + 1) as f32,
            ),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.offset_to_utf16(self.index_for_mouse_position(point)))
    }
}

struct TextAreaElement {
    input: Entity<TextArea>,
}

struct PrepaintState {
    lines: Vec<WrappedLine>,
    line_ranges: Vec<Range<usize>>,
    row_offsets: Vec<usize>,
    cursor: Option<PaintQuad>,
    selections: Vec<PaintQuad>,
}

impl IntoElement for TextAreaElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for TextAreaElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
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
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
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
        let input = self.input.read(cx);
        let content = input.content.clone();
        let placeholder = input.placeholder.clone();
        let selected_range = input.selected_range.clone();
        let marked_range = input.marked_range.clone();
        let show_placeholder = content.is_empty() && !placeholder.is_empty();
        let display_text = if show_placeholder { placeholder } else { content };
        let line_ranges = logical_lines(&display_text);
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let text_color = if show_placeholder { rgb(TEXT_FAINT) } else { rgb(TEXT) };

        let mut lines = Vec::with_capacity(line_ranges.len());
        for line_range in &line_ranges {
            let line_text = display_text[line_range.clone()].to_string();
            let base = TextRun {
                len: line_text.len(),
                font: style.font(),
                color: text_color.into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let mut runs = Vec::new();
            if !show_placeholder {
                if let Some(marked) = marked_range.as_ref() {
                    let marked_start = marked.start.max(line_range.start);
                    let marked_end = marked.end.min(line_range.end);
                    if marked_start < marked_end {
                        if marked_start > line_range.start {
                            runs.push(TextRun { len: marked_start - line_range.start, ..base.clone() });
                        }
                        runs.push(TextRun {
                            len: marked_end - marked_start,
                            underline: Some(UnderlineStyle {
                                color: Some(base.color),
                                thickness: px(1.),
                                wavy: false,
                            }),
                            ..base.clone()
                        });
                        if line_range.end > marked_end {
                            runs.push(TextRun { len: line_range.end - marked_end, ..base.clone() });
                        }
                    }
                }
            }
            if runs.is_empty() {
                runs.push(base);
            }
            let wrap_width = bounds.size.width.max(px(1.));
            let wrapped = window
                .text_system()
                .shape_text(line_text.into(), font_size, &runs, Some(wrap_width), None)
                .ok()
                .and_then(|mut shaped| shaped.drain(..).next())
                .unwrap_or_default();
            lines.push(wrapped);
        }

        let mut row_offsets = Vec::with_capacity(lines.len() + 1);
        row_offsets.push(0usize);
        for line in &lines {
            let rows = row_breaks(line).len().saturating_sub(1).max(1);
            let prev = row_offsets.last().copied().unwrap_or(0);
            row_offsets.push(prev + rows);
        }

        let mut selections = Vec::new();
        if !selected_range.is_empty() {
            for (line_ix, line_range) in line_ranges.iter().enumerate() {
                let start = selected_range.start.max(line_range.start);
                let end = selected_range.end.min(line_range.end);
                if start >= end {
                    continue;
                }
                let Some(shaped) = lines.get(line_ix) else {
                    continue;
                };
                let line_len = shaped.len();
                let s = (start - line_range.start).min(line_len);
                let e = (end - line_range.start).min(line_len);
                if s >= e {
                    continue;
                }
                let breaks = row_breaks(shaped);
                let row_base = row_offsets[line_ix];
                for row_ix in 0..breaks.len().saturating_sub(1) {
                    let row_start = breaks[row_ix];
                    let row_end = breaks[row_ix + 1];
                    let a = s.max(row_start).min(row_end);
                    let b = e.max(row_start).min(row_end);
                    if a >= b {
                        continue;
                    }
                    let origin_x = shaped.unwrapped_layout.x_for_index(row_start);
                    let x1 = shaped.unwrapped_layout.x_for_index(a) - origin_x;
                    let x2 = shaped.unwrapped_layout.x_for_index(b) - origin_x;
                    let top = bounds.top() + line_height() * (row_base + row_ix) as f32;
                    selections.push(fill(
                        Bounds::from_corners(
                            point(bounds.left() + x1, top),
                            point(bounds.left() + x2, top + line_height()),
                        ),
                        rgba(0x4C8DFF40),
                    ));
                }
            }
        }

        // 空内容（显示占位提示）时也要画光标，否则输入框看起来完全没有插入符；
        // 占位提示不是真实内容，光标一律落在最前面。
        let cursor = if selected_range.is_empty() {
            let offset_in_display = if show_placeholder {
                0
            } else {
                selected_range.start.min(display_text.len())
            };
            let line_ix = line_index_for_offset(&line_ranges, offset_in_display);
            lines.get(line_ix).and_then(|shaped| {
                let line_range = &line_ranges[line_ix];
                let rel =
                    offset_in_display.clamp(line_range.start, line_range.end) - line_range.start;
                let rel = rel.min(shaped.len());
                shaped.position_for_index(rel, line_height()).map(|pos| {
                    let rows = row_breaks(shaped).len().saturating_sub(1).max(1);
                    let row_in_line =
                        ((pos.y / line_height()).round().max(0.) as usize).min(rows - 1);
                    let row = row_offsets.get(line_ix).copied().unwrap_or(0) + row_in_line;
                    fill(
                        Bounds::new(
                            point(
                                bounds.left() + pos.x,
                                bounds.top() + line_height() * row as f32,
                            ),
                            size(px(1.5), line_height()),
                        ),
                        rgb(ACCENT),
                    )
                })
            })
        } else {
            None
        };

        PrepaintState { lines, line_ranges, row_offsets, cursor, selections }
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
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );

        for selection in prepaint.selections.drain(..) {
            window.paint_quad(selection);
        }
        for (line_ix, line) in prepaint.lines.iter().enumerate() {
            let row_base = prepaint.row_offsets.get(line_ix).copied().unwrap_or(0);
            let origin = point(bounds.left(), bounds.top() + line_height() * row_base as f32);
            line.paint(
                origin,
                line_height(),
                TextAlign::Left,
                Some(bounds),
                window,
                cx,
            )
            .ok();
        }
        if focus_handle.is_focused(window) {
            if let Some(cursor) = prepaint.cursor.take() {
                window.paint_quad(cursor);
            }
        }

        self.input.update(cx, |input, _cx| {
            input.last_lines = std::mem::take(&mut prepaint.lines);
            input.line_ranges = std::mem::take(&mut prepaint.line_ranges);
            input.last_row_offsets = std::mem::take(&mut prepaint.row_offsets);
            input.last_bounds = Some(bounds);
        });
    }
}

impl Render for TextArea {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus_handle.is_focused(window);
        let framed = self.framed;
        div()
            .flex()
            .key_context("TextArea")
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::IBeam)
            .h_full()
            .w_full()
            .pl(if framed { px(10.) } else { px(2.) })
            .pr(if framed { px(10.) } else { px(2.) })
            .py(if framed { px(6.) } else { px(1.) })
            .overflow_hidden()
            .when(framed, |d| {
                d.rounded(px(R_MD))
                    .bg(rgb(BG))
                    .border_1()
                    .border_color(rgb(if focused { ACCENT } else { BORDER }))
            })
            .text_size(px(FS_BASE))
            .line_height(line_height())
            .text_color(rgb(TEXT))
            .font_weight(FontWeight::NORMAL)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_home))
            .on_action(cx.listener(Self::select_end))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::enter))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .child(
                div()
                    .h_full()
                    .w_full()
                    .child(TextAreaElement { input: cx.entity() }),
            )
    }
}

impl Focusable for TextArea {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logical_lines_keep_empty_trailing_line() {
        assert_eq!(logical_lines(""), vec![0..0]);
        assert_eq!(logical_lines("one\ntwo"), vec![0..3, 4..7]);
        assert_eq!(logical_lines("one\n"), vec![0..3, 4..4]);
    }

    #[test]
    fn normalize_newlines_accepts_all_platforms() {
        assert_eq!(normalize_newlines("a\r\nb\rc\nd"), "a\nb\nc\nd");
    }

    #[test]
    fn image_paths_are_not_pasted_as_text() {
        assert!(is_image_path_text(r"C:\Users\me\Pictures\截图.png"));
        assert!(is_image_path_text("\"D:/tmp/shot.JPG\""));
        assert!(is_image_path_text("/tmp/snap.webp"));
        assert!(!is_image_path_text("这是一段普通笔记"));
        assert!(!is_image_path_text("C:\\tmp\\shot.png\n另一行"));
        assert!(!is_image_path_text("C:\\tmp\\note.txt"));
    }

    #[test]
    fn vertical_movement_keeps_utf8_boundaries() {
        let text = "中文\n短\n最后一行";
        let lines = logical_lines(text);
        let column = column_for_offset(text, &lines[0], "中文".len());
        let target = offset_for_column(text, &lines[2], column);
        assert_eq!(&text[target..], "一行");
    }

    #[test]
    fn caret_stays_visible_with_placeholder_only_content() {
        let src = include_str!("text_area.rs");
        // 仓库里这个文件是 CRLF 换行，比对前先统一成 LF。
        let code = src
            .split("#[cfg(test)]")
            .next()
            .unwrap_or(src)
            .replace("\r\n", "\n");
        // 空内容时显示的是占位提示，但光标必须照常画出来，否则输入框看着完全没有插入符。
        assert!(
            !code.contains("selected_range.is_empty() && !show_placeholder"),
            "占位提示状态下也必须画光标"
        );
        assert!(
            code.contains("if show_placeholder {\n                0"),
            "占位提示状态下光标一律落在最前面"
        );
        // 点击空输入框不能把光标换算成占位文字的字节偏移。
        assert!(
            code.contains("if self.content.is_empty() {\n            return 0;"),
            "空内容时点击必须落到开头"
        );
    }
}
