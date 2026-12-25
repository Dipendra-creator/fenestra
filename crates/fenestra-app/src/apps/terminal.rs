//! Terminal: a login shell on the server, drawn cell by cell on this computer.

use std::time::Duration;

use fenestra_core::terminal::{Color, Terminal};
use fenestra_core::{Shell, ShellEvent};
use gpui::{
    canvas, div, prelude::*, px, App, ClipboardItem, Context, FocusHandle, Focusable, Font,
    FontWeight, HighlightStyle, Hsla, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    Pixels, Point, Rgba, ScrollWheelEvent, SharedString, StyledText, Task, Window,
};

use crate::desktop::{AppCtx, MenuItem, ToastKind};
use crate::text_input::mono_font_family;
use crate::theme::AppSettings;
use crate::ui::{glyph, io};

/// The colour scheme: our own, tuned for a dark background.
const PALETTE: [u32; 16] = [
    0x1d1f21, 0xe0565b, 0x5fcf80, 0xe8c25c, 0x4f9cf0, 0xb77ef2, 0x3fc6d0, 0xd6d8de, //
    0x5c6370, 0xff7b80, 0x86e3a3, 0xf6d885, 0x7db6ff, 0xcfa3ff, 0x6fe0e8, 0xffffff,
];
const BG: u32 = 0x16171d;
const FG: u32 = 0xd6d8de;

fn xterm(i: u8) -> u32 {
    match i {
        0..=15 => PALETTE[i as usize],
        16..=231 => {
            let i = i - 16;
            let step = |v: u8| if v == 0 { 0 } else { 55 + v as u32 * 40 };
            (step(i / 36) << 16) | (step((i / 6) % 6) << 8) | step(i % 6)
        }
        _ => {
            let v = 8 + (i as u32 - 232) * 10;
            (v << 16) | (v << 8) | v
        }
    }
}

fn color(c: Color, default: u32, bold: bool) -> Rgba {
    let hex = match c {
        Color::Default => default,
        Color::Idx(i) if bold && i < 8 => xterm(i + 8),
        Color::Idx(i) => xterm(i),
        Color::Rgb(r, g, b) => ((r as u32) << 16) | ((g as u32) << 8) | b as u32,
    };
    gpui::rgb(hex)
}

pub struct TerminalApp {
    ctx: AppCtx,
    term: Terminal,
    shell: Option<Shell>,
    status: Option<SharedString>,
    focus: FocusHandle,
    cell: (Pixels, Pixels),
    origin: Point<Pixels>,
    selection: Option<((u16, u16), (u16, u16))>,
    selecting: bool,
    _task: Option<Task<()>>,
}

impl TerminalApp {
    pub fn new(
        ctx: AppCtx,
        dir: Option<String>,
        command: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window);
        let mut this = Self {
            ctx,
            term: Terminal::new(30, 100),
            shell: None,
            status: Some("Connecting…".into()),
            focus,
            cell: (px(8.4), px(18.)),
            origin: Point::default(),
            selection: None,
            selecting: false,
            _task: None,
        };
        this.start(dir, command, cx);
        this
    }

    fn start(&mut self, dir: Option<String>, command: Option<String>, cx: &mut Context<Self>) {
        let session = self.ctx.server.session.clone();
        let (rows, cols) = self.term.size();
        let fut = io(cx, async move { session.open_shell(cols, rows, dir).await });
        self._task = Some(cx.spawn(async move |this, cx| {
            let shell = match fut.await {
                Ok(Ok(s)) => s,
                Ok(Err(e)) | Err(e) => {
                    let _ = this.update(cx, |t, cx| {
                        t.status = Some(format!("Couldn't open a shell: {e}").into());
                        cx.notify();
                    });
                    return;
                }
            };
            let mut shell = shell;
            let Some(mut rx) = shell.take_output() else { return };
            if let Some(cmd) = command {
                shell.send(format!("{cmd}\r").into_bytes());
            }
            if this
                .update(cx, |t, cx| {
                    t.shell = Some(shell);
                    t.status = None;
                    cx.notify();
                })
                .is_err()
            {
                return;
            }
            while let Some(ev) = rx.recv().await {
                let mut chunks = vec![ev];
                while let Ok(more) = rx.try_recv() {
                    chunks.push(more);
                }
                let alive = this.update(cx, |t, cx| {
                    for ev in chunks {
                        match ev {
                            ShellEvent::Output(bytes) => t.term.feed(&bytes),
                            ShellEvent::Exited(_) | ShellEvent::Closed => {
                                t.status = Some("The shell has ended. Close this window or press Enter to start a new one.".into());
                                t.shell = None;
                            }
                        }
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
    }

    fn send(&mut self, bytes: impl Into<Vec<u8>>) {
        if let Some(s) = &self.shell {
            s.send(bytes);
        }
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let m = k.modifiers;
        if self.shell.is_none() {
            if k.key == "enter" && self.status.as_ref().is_some_and(|s| s.contains("ended")) {
                self.term = Terminal::new(self.term.size().0, self.term.size().1);
                self.status = Some("Connecting…".into());
                self.start(None, None, cx);
            }
            return;
        }
        // Copy and paste, the Windows Terminal way.
        let copy_combo = (m.control && m.shift && k.key == "c") || (m.platform && k.key == "c");
        let paste_combo = (m.control && m.shift && k.key == "v") || (m.platform && k.key == "v");
        if copy_combo {
            self.copy(cx);
            cx.stop_propagation();
            return;
        }
        if paste_combo {
            self.paste(cx);
            cx.stop_propagation();
            return;
        }
        let app_cursor = self.term.application_cursor();
        let arrow = |c: char| {
            if app_cursor {
                format!("\x1bO{c}")
            } else {
                format!("\x1b[{c}")
            }
        };
        let bytes: Option<Vec<u8>> = match k.key.as_str() {
            "enter" => Some(b"\r".to_vec()),
            "backspace" => Some(if m.alt {
                b"\x1b\x7f".to_vec()
            } else {
                b"\x7f".to_vec()
            }),
            "tab" => Some(if m.shift {
                b"\x1b[Z".to_vec()
            } else {
                b"\t".to_vec()
            }),
            "escape" => Some(b"\x1b".to_vec()),
            "up" => Some(arrow('A').into_bytes()),
            "down" => Some(arrow('B').into_bytes()),
            "right" => Some(if m.control {
                b"\x1b[1;5C".to_vec()
            } else {
                arrow('C').into_bytes()
            }),
            "left" => Some(if m.control {
                b"\x1b[1;5D".to_vec()
            } else {
                arrow('D').into_bytes()
            }),
            "home" => Some(b"\x1b[H".to_vec()),
            "end" => Some(b"\x1b[F".to_vec()),
            "pageup" if m.shift => {
                self.term.scroll_by(self.term.size().0 as i32 / 2);
                cx.notify();
                None
            }
            "pagedown" if m.shift => {
                self.term.scroll_by(-(self.term.size().0 as i32 / 2));
                cx.notify();
                None
            }
            "pageup" => Some(b"\x1b[5~".to_vec()),
            "pagedown" => Some(b"\x1b[6~".to_vec()),
            "delete" => Some(b"\x1b[3~".to_vec()),
            "insert" => Some(b"\x1b[2~".to_vec()),
            f if f.len() >= 2 && f.starts_with('f') && f[1..].parse::<u8>().is_ok() => {
                let n: u8 = f[1..].parse().unwrap();
                let s = match n {
                    1 => "\x1bOP",
                    2 => "\x1bOQ",
                    3 => "\x1bOR",
                    4 => "\x1bOS",
                    5 => "\x1b[15~",
                    6 => "\x1b[17~",
                    7 => "\x1b[18~",
                    8 => "\x1b[19~",
                    9 => "\x1b[20~",
                    10 => "\x1b[21~",
                    11 => "\x1b[23~",
                    12 => "\x1b[24~",
                    _ => "",
                };
                Some(s.as_bytes().to_vec())
            }
            "space" if m.control => Some(vec![0]),
            key if m.control && !m.alt && key.len() == 1 => {
                let c = key.as_bytes()[0].to_ascii_lowercase();
                match c {
                    b'a'..=b'z' => Some(vec![c - b'a' + 1]),
                    b'[' => Some(vec![0x1b]),
                    b'\\' => Some(vec![0x1c]),
                    b']' => Some(vec![0x1d]),
                    b'/' => Some(vec![0x1f]),
                    _ => None,
                }
            }
            _ => {
                let text = k
                    .key_char
                    .clone()
                    .or_else(|| (k.key == "space").then(|| " ".to_string()));
                text.filter(|_| !m.platform).map(|t| {
                    if m.alt {
                        let mut v = vec![0x1b];
                        v.extend(t.into_bytes());
                        v
                    } else {
                        t.into_bytes()
                    }
                })
            }
        };
        if let Some(b) = bytes {
            if !b.is_empty() {
                self.selection = None;
                self.send(b);
                cx.stop_propagation();
            }
        }
        let _ = window;
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
            let text = text.replace("\r\n", "\r").replace('\n', "\r");
            if self.term.bracketed_paste() {
                self.send(format!("\x1b[200~{text}\x1b[201~").into_bytes());
            } else {
                self.send(text.into_bytes());
            }
        }
    }

    fn selected_text(&self) -> Option<String> {
        let ((r1, c1), (r2, c2)) = self.selection?;
        let (start, end) = if (r1, c1) <= (r2, c2) {
            ((r1, c1), (r2, c2))
        } else {
            ((r2, c2), (r1, c1))
        };
        let snap = self.term.snapshot();
        let mut out = String::new();
        for r in start.0..=end.0 {
            let Some(row) = snap.rows.get(r as usize) else {
                continue;
            };
            let from = if r == start.0 { start.1 as usize } else { 0 };
            let to = if r == end.0 {
                end.1 as usize + 1
            } else {
                row.len()
            };
            let line: String = row
                .iter()
                .skip(from)
                .take(to.saturating_sub(from))
                .map(|c| c.text.as_str())
                .collect();
            out.push_str(line.trim_end());
            if r != end.0 {
                out.push('\n');
            }
        }
        Some(out)
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let text = self.selected_text().unwrap_or_else(|| self.term.contents());
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    fn cell_at(&self, pos: Point<Pixels>) -> (u16, u16) {
        let (rows, cols) = self.term.size();
        let x = ((pos.x - self.origin.x) / self.cell.0).floor().max(0.) as u16;
        let y = ((pos.y - self.origin.y) / self.cell.1).floor().max(0.) as u16;
        (y.min(rows - 1), x.min(cols - 1))
    }

    fn fit(&mut self, width: Pixels, height: Pixels, origin: Point<Pixels>) {
        self.origin = origin;
        let cols = ((width / self.cell.0).floor() as u16).clamp(20, 500);
        let rows = ((height / self.cell.1).floor() as u16).clamp(4, 300);
        if (rows, cols) != self.term.size() {
            self.term.resize(rows, cols);
            if let Some(s) = &self.shell {
                s.resize(cols, rows);
            }
        }
    }
}

impl Focusable for TerminalApp {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TerminalApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let font_size = px(cx.global::<AppSettings>().terminal_font_size);
        let font: Font = gpui::font(mono_font_family());
        let font_id = window.text_system().resolve_font(&font);
        let cw = window
            .text_system()
            .advance(font_id, font_size, 'm')
            .map(|s| s.width)
            .unwrap_or(font_size * 0.6);
        self.cell = (cw, (font_size * 1.3).round());
        let line_h = self.cell.1;
        let focused = self.focus.is_focused(window);
        let snap = self.term.snapshot();
        let sel = self
            .selection
            .map(|(a, b)| if a <= b { (a, b) } else { (b, a) });

        let rows = snap.rows.iter().enumerate().map(|(r, row)| {
            let mut text = String::new();
            let mut highlights: Vec<(std::ops::Range<usize>, HighlightStyle)> = Vec::new();
            for (c, cell) in row.iter().enumerate() {
                let start = text.len();
                text.push_str(&cell.text);
                let end = text.len();
                let (mut fg, mut bg) = (color(cell.fg, FG, cell.bold), color(cell.bg, BG, false));
                if cell.inverse {
                    std::mem::swap(&mut fg, &mut bg);
                }
                let in_sel = sel
                    .is_some_and(|(a, b)| (r as u16, c as u16) >= a && (r as u16, c as u16) <= b);
                let is_cursor = focused && snap.cursor == Some((r as u16, c as u16));
                if in_sel {
                    bg = gpui::rgba(0x3b78ffaa);
                }
                if is_cursor {
                    std::mem::swap(&mut fg, &mut bg);
                    if bg == gpui::rgb(BG) {
                        bg = gpui::rgb(FG);
                        fg = gpui::rgb(BG);
                    }
                }
                let style = HighlightStyle {
                    color: Some(Hsla::from(fg)),
                    background_color: (bg != gpui::rgb(BG)).then(|| Hsla::from(bg)),
                    font_weight: cell.bold.then_some(FontWeight::BOLD),
                    font_style: cell.italic.then_some(gpui::FontStyle::Italic),
                    underline: cell.underline.then(|| gpui::UnderlineStyle {
                        thickness: px(1.),
                        ..Default::default()
                    }),
                    ..Default::default()
                };
                if end > start {
                    highlights.push((start..end, style));
                }
            }
            div()
                .h(line_h)
                .whitespace_nowrap()
                .child(StyledText::new(text).with_highlights(highlights))
        });

        let this = cx.entity().downgrade();
        div()
            .id("terminal")
            .key_context("Terminal")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &crate::text_input::Paste, _, cx| this.paste(cx)))
            .size_full()
            .relative()
            .bg(gpui::rgb(BG))
            .text_color(gpui::rgb(FG))
            .font_family(mono_font_family())
            .text_size(font_size)
            .line_height(line_h)
            .px(px(10.))
            .py(px(6.))
            .cursor(gpui::CursorStyle::IBeam)
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, window, cx| {
                    this.focus.focus(window);
                    let c = this.cell_at(e.position);
                    this.selection = Some((c, c));
                    this.selecting = true;
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if this.selecting && e.dragging() {
                    let c = this.cell_at(e.position);
                    if let Some((a, _)) = this.selection {
                        this.selection = Some((a, c));
                        cx.notify();
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.selecting = false;
                    if let Some((a, b)) = this.selection {
                        if a == b {
                            this.selection = None;
                        } else if let Some(text) = this.selected_text() {
                            // Like most Linux terminals: what you select is copied.
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                        }
                    }
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    let (a, b) = (cx.entity().downgrade(), cx.entity().downgrade());
                    let items = vec![
                        MenuItem::new("Copy", "copy", move |_, cx| {
                            let _ = a.update(cx, |t, cx| t.copy(cx));
                        })
                        .shortcut("Ctrl+Shift+C"),
                        MenuItem::new("Paste", "paste", move |_, cx| {
                            let _ = b.update(cx, |t, cx| t.paste(cx));
                        })
                        .shortcut("Ctrl+Shift+V"),
                        MenuItem::separator(),
                        MenuItem::new("Bigger text", "zoom-in", |_, cx| {
                            crate::app::update_settings(cx, |s| {
                                s.terminal_font_size = (s.terminal_font_size + 1.).min(28.)
                            });
                        }),
                        MenuItem::new("Smaller text", "zoom-out", |_, cx| {
                            crate::app::update_settings(cx, |s| {
                                s.terminal_font_size = (s.terminal_font_size - 1.).max(9.)
                            });
                        }),
                    ];
                    this.ctx.menu(e.position, items, cx);
                }),
            )
            .on_scroll_wheel(cx.listener(|this, e: &ScrollWheelEvent, _, cx| {
                let dy = e.delta.pixel_delta(this.cell.1).y;
                let lines = (dy / this.cell.1).round() as i32;
                if lines != 0 {
                    this.term.scroll_by(lines);
                    cx.notify();
                }
            }))
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let a = this.clone();
                        let (w, h, o) = (bounds.size.width, bounds.size.height, bounds.origin);
                        cx.defer(move |cx| {
                            let _ = a.update(cx, |t, cx| {
                                let before = t.term.size();
                                t.fit(w, h, o);
                                if t.term.size() != before {
                                    cx.notify();
                                }
                            });
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top(px(6.))
                .left(px(10.))
                .right(px(10.))
                .bottom(px(6.)),
            )
            .children(rows)
            .when_some(self.status.clone(), |d, s| {
                d.child(
                    div()
                        .absolute()
                        .bottom(px(12.))
                        .left(px(12.))
                        .right(px(12.))
                        .p(px(10.))
                        .rounded(px(6.))
                        .bg(gpui::rgba(0x2b2d36ee))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .font_family(crate::theme::ui_font())
                        .text_size(px(13.))
                        .child(glyph("info", 16., gpui::rgb(0x7db6ff)))
                        .child(s),
                )
            })
    }
}

impl Drop for TerminalApp {
    fn drop(&mut self) {
        if let Some(s) = &self.shell {
            s.close();
        }
    }
}

#[allow(dead_code)]
fn _unused(_: ToastKind, _: Duration) {}
