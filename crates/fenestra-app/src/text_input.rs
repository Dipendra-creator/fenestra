// Shared with Ricochet; some options are not used here yet.
#![allow(dead_code)]

//! A text field and code editor, built on GPUI's input handler.
//!
//! One type covers the URL bar (single line, `{{variable}}` highlighting), the
//! body editor (many lines, JSON colouring) and the response viewer (read-only,
//! selectable). Only the lines on screen are laid out, so multi-megabyte
//! responses stay smooth.

use std::ops::Range;

use gpui::{
    actions, div, fill, point, prelude::*, px, relative, size, App, Bounds, ClipboardItem, Context,
    CursorStyle, ElementId, ElementInputHandler, Entity, EntityInputHandler, EventEmitter,
    FocusHandle, Focusable, Font, GlobalElementId, Hsla, KeyBinding, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, ShapedLine,
    SharedString, Style, TextRun, UTF16Selection, UnderlineStyle, Window,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::theme::Theme;

actions!(
    text_input,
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
        WordLeft,
        WordRight,
        SelectWordLeft,
        SelectWordRight,
        DeleteWordLeft,
        Paste,
        Cut,
        Copy,
        Enter,
        NewLine,
        Tab,
        Undo,
        Redo,
        Escape
    ]
);

pub const CONTEXT: &str = "TextInput";

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, Some(CONTEXT)),
        KeyBinding::new("delete", Delete, Some(CONTEXT)),
        KeyBinding::new("left", Left, Some(CONTEXT)),
        KeyBinding::new("right", Right, Some(CONTEXT)),
        KeyBinding::new("up", Up, Some(CONTEXT)),
        KeyBinding::new("down", Down, Some(CONTEXT)),
        KeyBinding::new("shift-left", SelectLeft, Some(CONTEXT)),
        KeyBinding::new("shift-right", SelectRight, Some(CONTEXT)),
        KeyBinding::new("shift-up", SelectUp, Some(CONTEXT)),
        KeyBinding::new("shift-down", SelectDown, Some(CONTEXT)),
        KeyBinding::new("secondary-a", SelectAll, Some(CONTEXT)),
        KeyBinding::new("home", Home, Some(CONTEXT)),
        KeyBinding::new("end", End, Some(CONTEXT)),
        KeyBinding::new("shift-home", SelectHome, Some(CONTEXT)),
        KeyBinding::new("shift-end", SelectEnd, Some(CONTEXT)),
        KeyBinding::new("secondary-left", Home, Some(CONTEXT)),
        KeyBinding::new("secondary-right", End, Some(CONTEXT)),
        KeyBinding::new("alt-left", WordLeft, Some(CONTEXT)),
        KeyBinding::new("alt-right", WordRight, Some(CONTEXT)),
        KeyBinding::new("ctrl-left", WordLeft, Some(CONTEXT)),
        KeyBinding::new("ctrl-right", WordRight, Some(CONTEXT)),
        KeyBinding::new("alt-shift-left", SelectWordLeft, Some(CONTEXT)),
        KeyBinding::new("alt-shift-right", SelectWordRight, Some(CONTEXT)),
        KeyBinding::new("alt-backspace", DeleteWordLeft, Some(CONTEXT)),
        KeyBinding::new("ctrl-backspace", DeleteWordLeft, Some(CONTEXT)),
        KeyBinding::new("secondary-v", Paste, Some(CONTEXT)),
        KeyBinding::new("secondary-c", Copy, Some(CONTEXT)),
        KeyBinding::new("secondary-x", Cut, Some(CONTEXT)),
        KeyBinding::new("secondary-z", Undo, Some(CONTEXT)),
        KeyBinding::new("secondary-shift-z", Redo, Some(CONTEXT)),
        KeyBinding::new("ctrl-y", Redo, Some(CONTEXT)),
        KeyBinding::new("enter", Enter, Some(CONTEXT)),
        KeyBinding::new("shift-enter", NewLine, Some(CONTEXT)),
        KeyBinding::new("tab", Tab, Some(CONTEXT)),
        KeyBinding::new("escape", Escape, Some(CONTEXT)),
    ]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Highlight {
    None,
    /// Colour `{{variables}}`.
    Vars,
    /// JSON tokens plus `{{variables}}`.
    Json,
}

pub enum InputEvent {
    Changed,
    /// Text was pasted (sent after Changed), so callers can react to a whole paste.
    Pasted(String),
    /// Enter in a single-line field.
    Submit,
    Blur,
}

impl EventEmitter<InputEvent> for TextInput {}

pub struct TextInput {
    focus_handle: FocusHandle,
    content: String,
    placeholder: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    is_selecting: bool,
    multiline: bool,
    /// Enter sends and Shift+Enter starts a new line, as in chat apps.
    submit_on_enter: bool,
    read_only: bool,
    mono: bool,
    password: bool,
    highlight: Highlight,
    min_lines: usize,
    scroll_x: Pixels,
    undo: Vec<(String, Range<usize>)>,
    redo: Vec<(String, Range<usize>)>,
    // Filled in while painting, used for mouse and IME positions.
    last_bounds: Option<Bounds<Pixels>>,
    last_lines: Vec<LaidOutLine>,
    line_height: Pixels,
}

#[derive(Clone)]
struct LaidOutLine {
    index: usize,
    start: usize,
    shaped: ShapedLine,
}

pub fn mono_font_family() -> &'static str {
    if cfg!(target_os = "macos") {
        "Menlo"
    } else if cfg!(target_os = "windows") {
        "Consolas"
    } else {
        "DejaVu Sans Mono"
    }
}

impl TextInput {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            content: String::new(),
            placeholder: SharedString::default(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            is_selecting: false,
            multiline: false,
            submit_on_enter: false,
            read_only: false,
            mono: false,
            password: false,
            highlight: Highlight::None,
            min_lines: 1,
            scroll_x: px(0.),
            undo: Vec::new(),
            redo: Vec::new(),
            last_bounds: None,
            last_lines: Vec::new(),
            line_height: px(20.),
        }
    }

    pub fn placeholder(mut self, p: impl Into<SharedString>) -> Self {
        self.placeholder = p.into();
        self
    }

    pub fn multiline(mut self, min_lines: usize) -> Self {
        self.multiline = true;
        self.min_lines = min_lines.max(1);
        self
    }

    /// A message box that grows with its text: Enter sends, Shift+Enter
    /// starts a new line.
    pub fn chat(mut self) -> Self {
        self.multiline = true;
        self.submit_on_enter = true;
        self
    }

    pub fn read_only(mut self) -> Self {
        self.read_only = true;
        self
    }

    pub fn mono(mut self) -> Self {
        self.mono = true;
        self
    }

    /// Shows a star for every byte, so offsets still line up, and blocks copying.
    pub fn password(mut self) -> Self {
        self.password = true;
        self
    }

    pub fn highlight(mut self, h: Highlight) -> Self {
        self.highlight = h;
        self
    }

    pub fn with_text(mut self, text: impl Into<String>) -> Self {
        self.content = text.into();
        self
    }

    pub fn set_placeholder(&mut self, p: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.placeholder = p.into();
        cx.notify();
    }

    /// Line and column of the cursor, both counted from 1.
    pub fn cursor_line_col(&self) -> (usize, usize) {
        let off = self.cursor_offset().min(self.content.len());
        let before = &self.content[..off];
        let line = before.matches('\n').count() + 1;
        let start = before.rfind('\n').map(|i| i + 1).unwrap_or(0);
        (line, before[start..].chars().count() + 1)
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus_handle.is_focused(window)
    }

    /// Replace the whole text (no Changed event, clears undo).
    pub fn set_text(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        let text = text.into();
        if text == self.content {
            return;
        }
        self.content = text;
        let end = self.content.len();
        self.selected_range = end.min(self.selected_range.end)..end.min(self.selected_range.end);
        self.selected_range =
            self.clamp(self.selected_range.start)..self.clamp(self.selected_range.start);
        self.marked_range = None;
        self.undo.clear();
        self.redo.clear();
        self.scroll_x = px(0.);
        cx.notify();
    }

    fn clamp(&self, mut ix: usize) -> usize {
        ix = ix.min(self.content.len());
        while !self.content.is_char_boundary(ix) {
            ix -= 1;
        }
        ix
    }

    /// Types `text` over the selection, as if pasted.
    pub fn insert_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if !self.read_only {
            self.edit(self.selected_range.clone(), text, cx);
        }
    }

    pub fn select_all_text(&mut self, cx: &mut Context<Self>) {
        self.selected_range = 0..self.content.len();
        self.selection_reversed = false;
        cx.notify();
    }

    // ----- line helpers -----

    fn line_starts(&self) -> Vec<usize> {
        let mut starts = vec![0];
        for (i, b) in self.content.bytes().enumerate() {
            if b == b'\n' {
                starts.push(i + 1);
            }
        }
        starts
    }

    fn line_of(&self, offset: usize) -> (usize, usize) {
        let starts = self.line_starts();
        let line = match starts.binary_search(&offset) {
            Ok(l) => l,
            Err(l) => l - 1,
        };
        (line, starts[line])
    }

    fn line_end(&self, start: usize) -> usize {
        self.content[start..]
            .find('\n')
            .map(|i| start + i)
            .unwrap_or(self.content.len())
    }

    // ----- movement -----

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        let o = self.clamp(offset);
        self.selected_range = o..o;
        self.selection_reversed = false;
        cx.notify();
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        let offset = self.clamp(offset);
        if self.selection_reversed {
            self.selected_range.start = offset
        } else {
            self.selected_range.end = offset
        };
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        cx.notify()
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

    fn previous_word(&self, offset: usize) -> usize {
        let before = &self.content[..offset];
        let trimmed = before.trim_end_matches(|c: char| !c.is_alphanumeric());
        trimmed
            .rfind(|c: char| !c.is_alphanumeric() && c != '_')
            .map(|i| i + 1)
            .unwrap_or(0)
    }

    fn next_word(&self, offset: usize) -> usize {
        let after = &self.content[offset..];
        let skip = after
            .find(|c: char| c.is_alphanumeric())
            .unwrap_or(after.len());
        let rest = &after[skip..];
        let end = rest
            .find(|c: char| !c.is_alphanumeric() && c != '_')
            .unwrap_or(rest.len());
        offset + skip + end
    }

    /// Byte offset of the same column on the line above (-1) or below (+1).
    fn vertical(&self, offset: usize, dir: i32) -> usize {
        let starts = self.line_starts();
        let (line, start) = self.line_of(offset);
        let col = self.content[start..offset].chars().count();
        let target = line as i32 + dir;
        if target < 0 {
            return 0;
        }
        if target as usize >= starts.len() {
            return self.content.len();
        }
        let tstart = starts[target as usize];
        let tend = self.line_end(tstart);
        let mut o = tstart;
        for (n, (i, _)) in self.content[tstart..tend].char_indices().enumerate() {
            if n == col {
                return tstart + i;
            }
            o = tstart + i;
        }
        let _ = o;
        tend
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), cx);
        } else {
            self.move_to(self.selected_range.start, cx)
        }
    }
    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), cx);
        } else {
            self.move_to(self.selected_range.end, cx)
        }
    }
    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        if self.multiline {
            self.move_to(self.vertical(self.cursor_offset(), -1), cx);
        } else {
            cx.propagate();
        }
    }
    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        if self.multiline {
            self.move_to(self.vertical(self.cursor_offset(), 1), cx);
        } else {
            cx.propagate();
        }
    }
    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), cx);
    }
    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), cx);
    }
    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.vertical(self.cursor_offset(), -1), cx);
    }
    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.vertical(self.cursor_offset(), 1), cx);
    }
    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.select_all_text(cx);
    }
    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        let (_, start) = self.line_of(self.cursor_offset());
        self.move_to(start, cx);
    }
    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        let (_, start) = self.line_of(self.cursor_offset());
        self.move_to(self.line_end(start), cx);
    }
    fn select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        let (_, start) = self.line_of(self.cursor_offset());
        self.select_to(start, cx);
    }
    fn select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        let (_, start) = self.line_of(self.cursor_offset());
        self.select_to(self.line_end(start), cx);
    }
    fn word_left(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.previous_word(self.cursor_offset()), cx);
    }
    fn word_right(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.next_word(self.cursor_offset()), cx);
    }
    fn select_word_left(&mut self, _: &SelectWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_word(self.cursor_offset()), cx);
    }
    fn select_word_right(&mut self, _: &SelectWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_word(self.cursor_offset()), cx);
    }

    // ----- editing -----

    fn edit(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let text = if self.multiline {
            text.replace("\r\n", "\n")
        } else {
            text.replace(['\n', '\r'], " ")
        };
        self.undo
            .push((self.content.clone(), self.selected_range.clone()));
        if self.undo.len() > 300 {
            self.undo.remove(0);
        }
        self.redo.clear();
        let range = self.clamp(range.start)..self.clamp(range.end);
        self.content.replace_range(range.clone(), &text);
        let c = range.start + text.len();
        self.selected_range = c..c;
        self.selection_reversed = false;
        self.marked_range = None;
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.previous_boundary(self.cursor_offset()), cx)
        }
        self.edit(self.selected_range.clone(), "", cx)
    }
    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.next_boundary(self.cursor_offset()), cx)
        }
        self.edit(self.selected_range.clone(), "", cx)
    }
    fn delete_word_left(&mut self, _: &DeleteWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.previous_word(self.cursor_offset()), cx)
        }
        self.edit(self.selected_range.clone(), "", cx)
    }
    fn new_line(&mut self, _: &NewLine, _: &mut Window, cx: &mut Context<Self>) {
        if self.multiline && !self.read_only {
            self.edit(self.selected_range.clone(), "\n", cx);
        } else {
            cx.propagate();
        }
    }
    fn enter(&mut self, _: &Enter, _: &mut Window, cx: &mut Context<Self>) {
        if self.submit_on_enter {
            cx.emit(InputEvent::Submit);
        } else if self.multiline && !self.read_only {
            // Keep the current line's indentation.
            let (_, start) = self.line_of(self.cursor_offset());
            let indent: String = self.content[start..]
                .chars()
                .take_while(|c| *c == ' ' || *c == '\t')
                .collect();
            let before = self.content[..self.cursor_offset()]
                .trim_end()
                .chars()
                .last();
            let extra = if matches!(before, Some('{') | Some('[')) {
                "  "
            } else {
                ""
            };
            self.edit(
                self.selected_range.clone(),
                &format!("\n{indent}{extra}"),
                cx,
            );
        } else if !self.multiline {
            cx.emit(InputEvent::Submit);
        } else {
            cx.propagate();
        }
    }
    fn tab(&mut self, _: &Tab, window: &mut Window, cx: &mut Context<Self>) {
        if self.multiline && !self.read_only {
            self.edit(self.selected_range.clone(), "  ", cx);
        } else {
            window.focus_next();
        }
    }
    fn escape(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        window.blur();
        cx.emit(InputEvent::Blur);
    }
    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((text, sel)) = self.undo.pop() {
            self.redo.push((
                std::mem::replace(&mut self.content, text),
                self.selected_range.clone(),
            ));
            self.selected_range = self.clamp(sel.start)..self.clamp(sel.end);
            cx.emit(InputEvent::Changed);
            cx.notify();
        }
    }
    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((text, sel)) = self.redo.pop() {
            self.undo.push((
                std::mem::replace(&mut self.content, text),
                self.selected_range.clone(),
            ));
            self.selected_range = self.clamp(sel.start)..self.clamp(sel.end);
            cx.emit(InputEvent::Changed);
            cx.notify();
        }
    }
    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.edit(self.selected_range.clone(), &text, cx);
            cx.emit(InputEvent::Pasted(text));
        }
    }
    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() && !self.password {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
        }
    }
    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() && !self.password {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
            self.edit(self.selected_range.clone(), "", cx)
        }
    }

    // ----- mouse -----

    fn index_for_position(&self, position: Point<Pixels>) -> usize {
        let Some(bounds) = self.last_bounds else {
            return 0;
        };
        if self.content.is_empty() {
            return 0;
        }
        let rel_y = position.y - bounds.top();
        let line_ix = if rel_y < px(0.) {
            0
        } else {
            (rel_y / self.line_height).floor() as usize
        };
        let starts = self.line_starts();
        if line_ix >= starts.len() {
            return self.content.len();
        }
        let x = position.x - bounds.left() + self.scroll_x;
        match self.last_lines.iter().find(|l| l.index == line_ix) {
            Some(l) => l.start + l.shaped.closest_index_for_x(x),
            None => starts[line_ix],
        }
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle);
        let ix = self.index_for_position(event.position);
        if event.click_count >= 3 {
            let (_, start) = self.line_of(ix);
            self.selected_range = start..self.line_end(start);
            cx.notify();
            return;
        }
        if event.click_count == 2 {
            let start = self.previous_word(self.next_boundary(ix).min(self.content.len()));
            let end = self.next_word(start);
            self.selected_range = start..end.max(start);
            cx.notify();
            return;
        }
        self.is_selecting = true;
        if event.modifiers.shift {
            self.select_to(ix, cx);
        } else {
            self.move_to(ix, cx)
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_selecting {
            self.select_to(self.index_for_position(event.position), cx);
        }
    }

    // ----- utf16 -----

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8 = 0;
        let mut utf16 = 0;
        for ch in self.content.chars() {
            if utf16 >= offset {
                break;
            }
            utf16 += ch.len_utf16();
            utf8 += ch.len_utf8();
        }
        utf8
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16 = 0;
        let mut utf8 = 0;
        for ch in self.content.chars() {
            if utf8 >= offset {
                break;
            }
            utf8 += ch.len_utf8();
            utf16 += ch.len_utf16();
        }
        utf16
    }

    fn range_to_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(r.start)..self.offset_to_utf16(r.end)
    }

    fn range_from_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(r.start)..self.offset_from_utf16(r.end)
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|r| self.range_to_utf16(r))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked_range = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        self.edit(range, text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_sel: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        self.content.replace_range(range.clone(), new_text);
        self.marked_range =
            (!new_text.is_empty()).then(|| range.start..range.start + new_text.len());
        self.selected_range = new_sel
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .map(|r| r.start + range.start..r.end + range.start)
            .unwrap_or_else(|| range.start + new_text.len()..range.start + new_text.len());
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.range_from_utf16(&range_utf16);
        let (line, start) = self.line_of(range.start);
        let l = self.last_lines.iter().find(|l| l.index == line)?;
        let top = bounds.top() + self.line_height * line as f32;
        Some(Bounds::from_corners(
            point(
                bounds.left() + l.shaped.x_for_index(range.start - start) - self.scroll_x,
                top,
            ),
            point(
                bounds.left()
                    + l.shaped
                        .x_for_index((range.end - start).min(l.shaped.len()))
                    - self.scroll_x,
                top + self.line_height,
            ),
        ))
    }

    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.offset_to_utf16(self.index_for_position(p)))
    }
}

// ----- syntax colouring -----

fn var_spans(line: &str, out: &mut Vec<(Range<usize>, u8)>) {
    let mut from = 0;
    while let Some(s) = line[from..].find("{{") {
        let s = from + s;
        match line[s..].find("}}") {
            Some(e) => {
                out.push((s..s + e + 2, 6));
                from = s + e + 2;
            }
            None => break,
        }
    }
}

/// Token kinds: 1 key, 2 string, 3 number, 4 bool/null, 5 punctuation, 6 variable.
fn json_spans(line: &str) -> Vec<(Range<usize>, u8)> {
    let b = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'"' {
            let start = i;
            i += 1;
            while i < b.len() && b[i] != b'"' {
                if b[i] == b'\\' {
                    i += 1;
                }
                i += 1;
            }
            i = (i + 1).min(b.len());
            // A string followed by ':' is a key.
            let rest = line[i..].trim_start();
            let kind = if rest.starts_with(':') { 1 } else { 2 };
            out.push((start..i, kind));
            continue;
        }
        if c == b'-' || c.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < b.len()
                && (b[i].is_ascii_digit() || matches!(b[i], b'.' | b'e' | b'E' | b'+' | b'-'))
            {
                i += 1;
            }
            out.push((start..i, 3));
            continue;
        }
        if c.is_ascii_alphabetic() {
            let start = i;
            while i < b.len() && b[i].is_ascii_alphabetic() {
                i += 1;
            }
            if matches!(&line[start..i], "true" | "false" | "null") {
                out.push((start..i, 4));
            }
            continue;
        }
        if matches!(c, b'{' | b'}' | b'[' | b']' | b':' | b',') {
            out.push((i..i + 1, 5));
        }
        i += 1;
    }
    // Variables win over whatever they sit inside.
    let mut vars = Vec::new();
    var_spans(line, &mut vars);
    if vars.is_empty() {
        return out;
    }
    let mut merged: Vec<(Range<usize>, u8)> = Vec::new();
    for (r, k) in out {
        let mut cur = r.start;
        for (v, _) in vars
            .iter()
            .filter(|(v, _)| v.start < r.end && v.end > r.start)
        {
            if v.start > cur {
                merged.push((cur..v.start, k));
            }
            cur = cur.max(v.end);
        }
        if cur < r.end {
            merged.push((cur..r.end, k));
        }
    }
    merged.extend(vars);
    merged.sort_by_key(|(r, _)| r.start);
    merged
}

fn runs_for_line(
    line: &str,
    highlight: Highlight,
    font: &Font,
    base: Hsla,
    theme: &Theme,
) -> Vec<TextRun> {
    let mut spans = match highlight {
        Highlight::None => Vec::new(),
        Highlight::Vars => {
            let mut v = Vec::new();
            var_spans(line, &mut v);
            v
        }
        Highlight::Json => json_spans(line),
    };
    spans.retain(|(r, _)| r.start < r.end && r.end <= line.len());
    let color = |k: u8| -> Hsla {
        match k {
            1 => theme.syn_key.into(),
            2 => theme.syn_string.into(),
            3 => theme.syn_number.into(),
            4 => theme.syn_bool.into(),
            5 => theme.syn_punct.into(),
            _ => theme.syn_var.into(),
        }
    };
    let run = |len: usize, color: Hsla| TextRun {
        len,
        font: font.clone(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let mut runs = Vec::new();
    let mut at = 0;
    for (r, k) in spans {
        if r.start < at {
            continue;
        }
        if r.start > at {
            runs.push(run(r.start - at, base));
        }
        runs.push(run(r.end - r.start, color(k)));
        at = r.end;
    }
    if at < line.len() || runs.is_empty() {
        runs.push(run(line.len() - at, base));
    }
    runs
}

// ----- element -----

struct TextElement {
    input: Entity<TextInput>,
}

struct PrepaintState {
    lines: Vec<(LaidOutLine, Point<Pixels>)>,
    cursor: Option<PaintQuad>,
    selections: Vec<PaintQuad>,
    placeholder: Option<ShapedLine>,
}

impl IntoElement for TextElement {
    type Element = Self;
    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for TextElement {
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
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let input = self.input.read(cx);
        let lines = if input.multiline {
            input.content.matches('\n').count() + 1
        } else {
            1
        };
        let lines = lines.max(input.min_lines);
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = (window.line_height() * lines as f32).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> PrepaintState {
        let theme = cx.global::<Theme>().clone();
        let lh = window.line_height();
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let mut font = style.font();
        let focused;
        {
            let input = self.input.read(cx);
            focused = input.focus_handle.is_focused(window);
            if input.mono {
                font.family = mono_font_family().into();
            }
        }
        let input = self.input.read(cx);
        let base: Hsla = style.color;
        let content = if input.password {
            "*".repeat(input.content.len())
        } else {
            input.content.clone()
        };
        let highlight = input.highlight;
        let sel = input.selected_range.clone();
        let cursor_ix = input.cursor_offset();
        let mut scroll_x = input.scroll_x;

        // Only lay out what's on screen.
        let mask = window.content_mask().bounds;
        let first_visible = if mask.top() > bounds.top() {
            ((mask.top() - bounds.top()) / lh).floor() as usize
        } else {
            0
        };
        let last_visible = ((mask.bottom() - bounds.top()) / lh).ceil().max(0.) as usize;

        let mut laid = Vec::new();
        let mut start = 0usize;
        for (index, line) in content.split('\n').enumerate() {
            let line_start = start;
            start += line.len() + 1;
            let cursor_here = cursor_ix >= line_start && cursor_ix <= line_start + line.len();
            if (index < first_visible || index > last_visible) && !cursor_here {
                if index > last_visible && cursor_ix < line_start {
                    break;
                }
                continue;
            }
            let runs = runs_for_line(line, highlight, &font, base, &theme);
            let shaped = window.text_system().shape_line(
                SharedString::from(line.to_string()),
                font_size,
                &runs,
                None,
            );
            laid.push(LaidOutLine {
                index,
                start: line_start,
                shaped,
            });
        }

        // Keep the cursor in view horizontally.
        let width = bounds.size.width;
        if let Some(l) = laid
            .iter()
            .find(|l| cursor_ix >= l.start && cursor_ix <= l.start + l.shaped.len())
        {
            let cx_ = l.shaped.x_for_index(cursor_ix - l.start);
            let margin = px(24.).min(width / 4.);
            if cx_ - scroll_x > width - margin {
                scroll_x = cx_ - width + margin;
            } else if cx_ - scroll_x < px(0.) {
                scroll_x = (cx_ - margin).max(px(0.));
            }
            if !input.multiline && l.shaped.width < width {
                scroll_x = px(0.);
            }
        }

        let origin_for =
            |index: usize| point(bounds.left() - scroll_x, bounds.top() + lh * index as f32);
        let mut selections = Vec::new();
        let mut cursor = None;
        for l in &laid {
            let line_end = l.start + l.shaped.len();
            if !sel.is_empty() && sel.start <= line_end && sel.end >= l.start {
                let s = sel.start.max(l.start) - l.start;
                let e = sel.end.min(line_end) - l.start;
                let o = origin_for(l.index);
                let mut x1 = l.shaped.x_for_index(e);
                if sel.end > line_end {
                    x1 += px(6.);
                }
                selections.push(fill(
                    Bounds::from_corners(
                        point(o.x + l.shaped.x_for_index(s), o.y),
                        point(o.x + x1, o.y + lh),
                    ),
                    theme.selection,
                ));
            }
            if sel.is_empty() && cursor_ix >= l.start && cursor_ix <= line_end {
                let o = origin_for(l.index);
                let x = l.shaped.x_for_index(cursor_ix - l.start);
                cursor = Some(fill(
                    Bounds::new(point(o.x + x, o.y + px(2.)), size(px(1.5), lh - px(4.))),
                    theme.accent,
                ));
            }
        }

        let placeholder = (content.is_empty() && !input.placeholder.is_empty()).then(|| {
            let run = TextRun {
                len: input.placeholder.len(),
                font: font.clone(),
                color: theme.text_faint.into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            window
                .text_system()
                .shape_line(input.placeholder.clone(), font_size, &[run], None)
        });

        let lines = laid
            .iter()
            .map(|l| (l.clone(), origin_for(l.index)))
            .collect();
        let _ = focused;
        self.input.update(cx, |input, _| {
            input.scroll_x = scroll_x;
            input.line_height = lh;
        });
        PrepaintState {
            lines,
            cursor,
            selections,
            placeholder,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        prepaint: &mut PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        let read_only = self.input.read(cx).read_only;
        if !read_only {
            window.handle_input(
                &focus_handle,
                ElementInputHandler::new(bounds, self.input.clone()),
                cx,
            );
        }
        let lh = window.line_height();
        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
            for s in prepaint.selections.drain(..) {
                window.paint_quad(s);
            }
            if let Some(p) = prepaint.placeholder.take() {
                p.paint(bounds.origin, lh, window, cx).ok();
            }
            for (l, origin) in &prepaint.lines {
                l.shaped.paint(*origin, lh, window, cx).ok();
            }
            if focus_handle.is_focused(window) {
                if let Some(c) = prepaint.cursor.take() {
                    window.paint_quad(c);
                }
            }
        });
        let lines: Vec<LaidOutLine> = prepaint.lines.drain(..).map(|(l, _)| l).collect();
        self.input.update(cx, |input, _| {
            input.last_lines = lines;
            input.last_bounds = Some(bounds);
        });
        let _ = UnderlineStyle::default();
    }
}

impl Render for TextInput {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>();
        let mut d = div()
            .w_full()
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::IBeam)
            .text_color(theme.text)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::delete_word_left))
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
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(Self::new_line))
            .on_action(cx.listener(Self::tab))
            .on_action(cx.listener(Self::escape))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move));
        if self.mono {
            d = d.font_family(mono_font_family());
        }
        d.child(TextElement { input: cx.entity() })
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_tokens() {
        let s = json_spans(r#"  "id": "{{$uuid}}", "n": 12, "ok": true"#);
        let kinds: Vec<u8> = s.iter().map(|(_, k)| *k).collect();
        // key, :, string quote, var, string quote, ',', key, :, number, ',', key, :, bool
        assert!(
            kinds.contains(&1) && kinds.contains(&6) && kinds.contains(&3) && kinds.contains(&4)
        );
        for w in s.windows(2) {
            assert!(w[0].0.end <= w[1].0.start, "{s:?}");
        }
    }
}
