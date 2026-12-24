//! Notepad: open, edit and save text files on the server.

use fenestra_core::paths::file_name;
use gpui::{
    actions, div, prelude::*, px, App, Context, Entity, FocusHandle, Focusable, KeyBinding,
    SharedString, Window,
};

use crate::desktop::{AppCtx, Dialog, ToastKind};
use crate::text_input::{InputEvent, TextInput};
use crate::ui::{glyph, io, theme};

actions!(notepad, [SaveFile, SaveFileAs]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("secondary-s", SaveFile, Some("Notepad")),
        KeyBinding::new("secondary-shift-s", SaveFileAs, Some("Notepad")),
    ]);
}

const MAX: u64 = 8 * 1024 * 1024;

pub struct Notepad {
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

    fn sync_title(&self, cx: &mut Context<Self>) {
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
                    .child(
                        menu("np-save", "Save")
                            .on_click(cx.listener(|this, _, w, cx| this.save(&SaveFile, w, cx))),
                    )
                    .child(
                        menu("np-saveas", "Save as").on_click(
                            cx.listener(|this, _, w, cx| this.save_as(&SaveFileAs, w, cx)),
                        ),
                    )
                    .child(
                        menu("np-reload", "Reload").on_click(cx.listener(|this, _, _, cx| {
                            if let Some(p) = this.path.clone() {
                                this.load(p, cx);
                            }
                        })),
                    )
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
                    .text_size(px(14.))
                    .child(self.editor.clone()),
            )
            .child(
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
                    .child(if self.crlf {
                        "Windows (CRLF)"
                    } else {
                        "Unix (LF)"
                    })
                    .child("UTF-8"),
            )
    }
}
