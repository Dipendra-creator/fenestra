//! Notepad: open, edit and save text files on the server.

use fenestra_core::paths::file_name;
use gpui::{
    actions, div, prelude::*, px, Action, App, Context, Entity, FocusHandle, Focusable, KeyBinding,
    MouseButton, MouseDownEvent, Pixels, Point, SharedString, Window,
};

use crate::desktop::{AppCtx, Dialog, Launch, MenuItem, ToastKind};
use crate::text_input::{self, InputEvent, TextInput};
use crate::ui::{glyph, io, theme};

actions!(
    notepad,
    [SaveFile, SaveFileAs, NewWindow, OpenFile, ZoomIn, ZoomOut, ZoomReset, TimeDate]
);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("secondary-s", SaveFile, Some("Notepad")),
        KeyBinding::new("secondary-shift-s", SaveFileAs, Some("Notepad")),
        KeyBinding::new("secondary-n", NewWindow, Some("Notepad")),
        KeyBinding::new("secondary-o", OpenFile, Some("Notepad")),
        KeyBinding::new("secondary-=", ZoomIn, Some("Notepad")),
        KeyBinding::new("secondary-+", ZoomIn, Some("Notepad")),
        KeyBinding::new("secondary--", ZoomOut, Some("Notepad")),
        KeyBinding::new("secondary-0", ZoomReset, Some("Notepad")),
        KeyBinding::new("f5", TimeDate, Some("Notepad")),
    ]);
}

/// Text size at 100% zoom.
const BASE_SIZE: f32 = 14.;

const MAX: u64 = 8 * 1024 * 1024;

/// Notepad windows with unsaved changes, so quitting or updating can warn.
static UNSAVED: std::sync::Mutex<Vec<gpui::EntityId>> = std::sync::Mutex::new(Vec::new());

pub fn unsaved_count() -> usize {
    UNSAVED.lock().map(|v| v.len()).unwrap_or(0)
}

fn mark_unsaved(id: gpui::EntityId, dirty: bool) {
    if let Ok(mut v) = UNSAVED.lock() {
        v.retain(|x| *x != id);
        if dirty {
            v.push(id);
        }
    }
}

pub struct Notepad {
    id: gpui::EntityId,
    ctx: AppCtx,
    path: Option<String>,
    title: String,
    editor: Entity<TextInput>,
    dirty: bool,
    read_only: bool,
    loading: bool,
    saving: bool,
    error: Option<String>,
    crlf: bool,
    /// Zoom in percent, as Notepad's status bar shows it.
    zoom: u32,
    status_bar: bool,
    _sub: gpui::Subscription,
}

impl Notepad {
    pub fn new(
        ctx: AppCtx,
        path: Option<String>,
        text: Option<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let read_only = text.is_some();
        let editor = cx.new(|cx| {
            let mut t = TextInput::new(cx).multiline(30).mono();
            if read_only {
                t = t.read_only();
            }
            t
        });
        let sub = cx.subscribe(&editor, |this: &mut Self, _, ev, cx| {
            if let InputEvent::Changed = ev {
                if !this.dirty {
                    this.dirty = true;
                    this.sync_title(cx);
                }
                cx.notify();
            }
        });
        editor.focus_handle(cx).focus(window);
        let title = match (&path, &text) {
            (Some(p), _) => file_name(p).to_string(),
            (None, Some((t, _))) => t.clone(),
            _ => "Untitled".into(),
        };
        let mut this = Self {
            id: cx.entity_id(),
            ctx,
            path: path.clone(),
            title,
            editor,
            dirty: false,
            read_only,
            loading: false,
            saving: false,
            error: None,
            crlf: false,
            zoom: 100,
            status_bar: true,
            _sub: sub,
        };
        if let Some((_, text)) = text {
            this.editor.update(cx, |e, cx| e.set_text(text, cx));
        }
        if let Some(p) = path {
            this.load(p, cx);
        }
        this.sync_title(cx);
        this
    }

    fn new_window(&mut self, _: &NewWindow, window: &mut Window, cx: &mut Context<Self>) {
        self.ctx.open(Launch::Notepad(None), window, cx);
    }

    fn open_file(&mut self, _: &OpenFile, window: &mut Window, cx: &mut Context<Self>) {
        let ctx = self.ctx.clone();
        let start = self
            .path
            .as_deref()
            .and_then(fenestra_core::paths::parent)
            .unwrap_or_else(|| self.ctx.server.home.clone());
        let d = Dialog::prompt(
            "Open",
            "The path of a text file on the server.",
            &format!("{}/", start.trim_end_matches('/')),
            "Open",
            cx,
            move |path, window, cx| {
                let path = path.trim().to_string();
                if !path.is_empty() && !path.ends_with('/') {
                    ctx.open(Launch::Notepad(Some(path)), window, cx);
                }
            },
        );
        self.ctx.dialog(d, window, cx);
    }

    fn zoom_in(&mut self, _: &ZoomIn, _: &mut Window, cx: &mut Context<Self>) {
        self.zoom = (self.zoom + 10).min(500);
        cx.notify();
    }

    fn zoom_out(&mut self, _: &ZoomOut, _: &mut Window, cx: &mut Context<Self>) {
        self.zoom = self.zoom.saturating_sub(10).max(10);
        cx.notify();
    }

    fn zoom_reset(&mut self, _: &ZoomReset, _: &mut Window, cx: &mut Context<Self>) {
        self.zoom = 100;
        cx.notify();
    }

    fn time_date(&mut self, _: &TimeDate, _: &mut Window, cx: &mut Context<Self>) {
        // Notepad's F5: the time and date, as Windows writes them.
        let now = chrono::Local::now()
            .format("%-I:%M %p %-m/%-d/%Y")
            .to_string();
        self.editor.update(cx, |e, cx| e.insert_text(&now, cx));
    }

    /// File, Edit and View, as in Windows 11's Notepad.
    fn show_menu(&mut self, which: &str, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        let act = |label: &'static str, icon: &'static str, keys: &str, a: Box<dyn Action>| {
            let me = me.clone();
            MenuItem::new(label, icon, move |window, cx| {
                // Edits go to the text, so it takes focus first.
                if let Some(n) = me.upgrade() {
                    n.read(cx).editor.focus_handle(cx).focus(window);
                }
                window.dispatch_action(a.boxed_clone(), cx);
            })
            .shortcut(keys)
        };
        let writable = !self.read_only;
        let items = match which {
            "file" => vec![
                act("New window", "plus", "Ctrl+N", Box::new(NewWindow)),
                act("Open…", "folder", "Ctrl+O", Box::new(OpenFile)),
                act("Save", "save", "Ctrl+S", Box::new(SaveFile)).enabled(writable),
                act("Save as", "save", "Ctrl+Shift+S", Box::new(SaveFileAs)),
                MenuItem::separator(),
                {
                    let me = me.clone();
                    MenuItem::new("Reload from server", "refresh", move |_, cx| {
                        let _ = me.update(cx, |n, cx| {
                            if let Some(p) = n.path.clone() {
                                n.load(p, cx);
                            }
                        });
                    })
                    .enabled(self.path.is_some())
                },
                MenuItem::separator(),
                {
                    let ctx = self.ctx.clone();
                    MenuItem::new("Close window", "close", move |_, cx| ctx.close(cx))
                },
            ],
            "edit" => vec![
                act("Undo", "undo", "Ctrl+Z", Box::new(text_input::Undo)).enabled(writable),
                MenuItem::separator(),
                act("Cut", "cut", "Ctrl+X", Box::new(text_input::Cut)).enabled(writable),
                act("Copy", "copy", "Ctrl+C", Box::new(text_input::Copy)),
                act("Paste", "paste", "Ctrl+V", Box::new(text_input::Paste)).enabled(writable),
                MenuItem::separator(),
                act("Select all", "", "Ctrl+A", Box::new(text_input::SelectAll)),
                act("Time/Date", "clock", "F5", Box::new(TimeDate)).enabled(writable),
            ],
            _ => {
                let status = self.status_bar;
                let m = me.clone();
                vec![
                    act("Zoom in", "zoom-in", "Ctrl+Plus", Box::new(ZoomIn)),
                    act("Zoom out", "zoom-out", "Ctrl+Minus", Box::new(ZoomOut)),
                    act("Restore default zoom", "", "Ctrl+0", Box::new(ZoomReset)),
                    MenuItem::separator(),
                    MenuItem::new(
                        "Status bar",
                        if status { "check" } else { "" },
                        move |_, cx| {
                            let _ = m.update(cx, |n, cx| {
                                n.status_bar = !n.status_bar;
                                cx.notify();
                            });
                        },
                    ),
                ]
            }
        };
        // Under the menu's name, as Windows opens it.
        let pos = gpui::point(pos.x - px(14.), pos.y + px(18.));
        self.ctx.menu(pos, items, cx);
    }

    fn sync_title(&self, cx: &mut Context<Self>) {
        mark_unsaved(self.id, self.dirty);
        let t = if self.dirty {
            format!("• {}", self.title)
        } else {
            self.title.clone()
        };
        self.ctx.set_title(t, cx);
    }

    fn load(&mut self, path: String, cx: &mut Context<Self>) {
        self.loading = true;
        let s = self.ctx.server.session.clone();
        let p = path.clone();
        let fut = io(cx, async move { s.read_file(&p, MAX).await });
        self.ctx.add_recent(path, cx);
        cx.spawn(async move |this, cx| {
            let res = fut.await;
            let _ = this.update(cx, |n, cx| {
                n.loading = false;
                match res {
                    Ok(Ok(bytes)) => {
                        if bytes.iter().take(8000).any(|b| *b == 0) {
                            n.error = Some(
                                "This looks like a binary file, so Notepad opened it read-only."
                                    .into(),
                            );
                            n.read_only = true;
                        }
                        let text = String::from_utf8_lossy(&bytes).into_owned();
                        n.crlf = text.contains("\r\n");
                        let text = text.replace("\r\n", "\n");
                        n.editor.update(cx, |e, cx| e.set_text(text, cx));
                        n.dirty = false;
                        n.sync_title(cx);
                    }
                    Ok(Err(e)) | Err(e) => {
                        n.error = Some(crate::apps::explorer::friendly(&e.to_string()))
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn save(&mut self, _: &SaveFile, window: &mut Window, cx: &mut Context<Self>) {
        match self.path.clone() {
            Some(p) if !self.read_only => self.write(p, cx),
            _ => self.save_as(&SaveFileAs, window, cx),
        }
    }

    fn save_as(&mut self, _: &SaveFileAs, window: &mut Window, cx: &mut Context<Self>) {
        let suggestion = self
            .path
            .clone()
            .unwrap_or_else(|| format!("{}/untitled.txt", self.ctx.server.home));
        let this = cx.entity().downgrade();
        let d = Dialog::prompt(
            "Save as",
            "Where on the server should this file go?",
            &suggestion,
            "Save",
            cx,
            move |path, _, cx| {
                let path = path.trim().to_string();
                if !path.starts_with('/') {
                    return;
                }
                let _ = this.update(cx, |n, cx| {
                    n.path = Some(path.clone());
                    n.title = file_name(&path).to_string();
                    n.read_only = false;
                    n.write(path, cx);
                });
            },
        );
        self.ctx.dialog(d, window, cx);
    }

    fn write(&mut self, path: String, cx: &mut Context<Self>) {
        let mut text = self.editor.read(cx).text().to_string();
        if self.crlf {
            text = text.replace('\n', "\r\n");
        }
        self.saving = true;
        let s = self.ctx.server.session.clone();
        let p = path.clone();
        let fut = io(cx, async move { s.write_file(&p, text.as_bytes()).await });
        let ctx = self.ctx.clone();
        cx.spawn(async move |this, cx| {
            let res = fut.await;
            let _ = this.update(cx, |n, cx| {
                n.saving = false;
                match res {
                    Ok(Ok(())) => {
                        n.dirty = false;
                        n.sync_title(cx);
                        ctx.add_recent(path.clone(), cx);
                    }
                    Ok(Err(e)) | Err(e) => ctx.toast(
                        ToastKind::Error,
                        "Couldn't save",
                        crate::apps::explorer::friendly(&e.to_string()),
                        cx,
                    ),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Focusable for Notepad {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.focus_handle(cx)
    }
}

impl Render for Notepad {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let (line, col) = self.editor.read(cx).cursor_line_col();
        let chars = self.editor.read(cx).text().chars().count();
        let hover = t.hover;
        let menu = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .h(px(32.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .text_size(px(13.))
                .hover(move |s| s.bg(hover))
                .child(label)
        };
        let status: SharedString = if self.loading {
            "Opening…".into()
        } else if self.saving {
            "Saving…".into()
        } else {
            self.path
                .clone()
                .unwrap_or_else(|| "Not saved yet".into())
                .into()
        };
        div()
            .key_context("Notepad")
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::save_as))
            .on_action(cx.listener(Self::new_window))
            .on_action(cx.listener(Self::open_file))
            .on_action(cx.listener(Self::zoom_in))
            .on_action(cx.listener(Self::zoom_out))
            .on_action(cx.listener(Self::zoom_reset))
            .on_action(cx.listener(Self::time_date))
            .size_full()
            .flex()
            .flex_col()
            .bg(t.layer)
            .child(
                div()
                    .h(px(40.))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .border_b_1()
                    .border_color(t.stroke)
                    .child(menu("np-file", "File").on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.show_menu("file", e.position, cx)
                        }),
                    ))
                    .child(menu("np-edit", "Edit").on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.show_menu("edit", e.position, cx)
                        }),
                    ))
                    .child(menu("np-view", "View").on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.show_menu("view", e.position, cx)
                        }),
                    ))
                    .when(self.read_only, |d| {
                        d.child(
                            div()
                                .ml(px(8.))
                                .px(px(8.))
                                .py(px(2.))
                                .rounded(px(4.))
                                .bg(t.accent_soft)
                                .text_size(px(12.))
                                .child("Read-only"),
                        )
                    }),
            )
            .when_some(self.error.clone(), |d, e| {
                d.child(
                    div()
                        .px(px(14.))
                        .py(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .bg(t.accent_soft)
                        .text_size(px(13.))
                        .child(glyph("info", 16., t.accent))
                        .child(e),
                )
            })
            .child(
                div()
                    .id("np-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(14.))
                    .py(px(10.))
                    .text_size(px(BASE_SIZE * self.zoom as f32 / 100.))
                    .child(self.editor.clone()),
            )
            .when(self.status_bar, |d| {
                d.child(
                    div()
                        .h(px(28.))
                        .px(px(14.))
                        .flex()
                        .items_center()
                        .gap(px(24.))
                        .text_size(px(12.))
                        .text_color(t.text_muted)
                        .border_t_1()
                        .border_color(t.stroke)
                        .child(
                            div()
                                .flex_1()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(status),
                        )
                        .child(format!("Ln {line}, Col {col}"))
                        .child(format!("{chars} characters"))
                        .child(format!("{}%", self.zoom))
                        .child(if self.crlf {
                            "Windows (CRLF)"
                        } else {
                            "Unix (LF)"
                        })
                        .child("UTF-8"),
                )
            })
    }
}

impl Drop for Notepad {
    fn drop(&mut self) {
        mark_unsaved(self.id, false);
    }
}
