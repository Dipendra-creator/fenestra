//! Disk Cleanup: free space on the server, and see which folders take it.
//!
//! "Clean up" measures caches and old logs and removes the ones the person
//! ticks, after asking. "Folder sizes" walks folders by size with `du`.

use std::collections::HashSet;

use fenestra_core::cleanup::{self, Folder, Item};
use fenestra_core::parse::human_bytes;
use fenestra_core::paths::{file_name, parent};
use gpui::{div, prelude::*, px, App, Context, FocusHandle, Focusable, FontWeight, Window};

use crate::desktop::{AppCtx, Dialog, Launch, ToastKind};
use crate::theme::Theme;
use crate::ui::{self, glyph, theme};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Clean,
    Folders,
}

enum Load<T> {
    Idle,
    Loading,
    Ready(T),
    Failed(String),
}

pub struct Cleanup {
    ctx: AppCtx,
    page: Page,
    items: Load<Vec<(Item, u64)>>,
    /// Admin rights were refused, so only the user's own cache is shown.
    limited: bool,
    ticked: HashSet<Item>,
    cleaning: bool,
    path: String,
    admin_sizes: bool,
    folders: Load<(u64, Vec<Folder>)>,
    focus: FocusHandle,
}

impl Cleanup {
    pub fn new(ctx: AppCtx, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let path = ctx.server.home.clone();
        let mut this = Self {
            ctx,
            page: Page::Clean,
            items: Load::Idle,
            limited: false,
            ticked: HashSet::new(),
            cleaning: false,
            path,
            admin_sizes: false,
            folders: Load::Idle,
            focus: cx.focus_handle(),
        };
        this.measure(cx);
        this
    }

    fn measure(&mut self, cx: &mut Context<Self>) {
        self.items = Load::Loading;
        cx.notify();
        let (server, ctx) = (self.ctx.server.clone(), self.ctx.clone());
        cx.spawn(async move |this, cx| {
            let mine = cx
                .update(|cx| {
                    let s = server.clone();
                    ui::io(cx, async move {
                        s.session.exec(cleanup::user_cache_command()).await
                    })
                })
                .ok();
            let mine = match mine {
                Some(f) => f.await.ok().and_then(|r| r.ok()).map(|o| o.stdout),
                None => None,
            }
            .unwrap_or_default();
            let all = ui::admin(&ctx, "Measure caches and old logs", cx, || {
                let s = server.clone();
                async move {
                    s.session
                        .exec_admin(cleanup::measure_command(), s.is_root())
                        .await
                }
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                let (text, limited) = match all {
                    Ok(out) => (format!("{}\n{}", out.stdout, mine), false),
                    Err(e) if ui::is_cancelled(&e) => (mine, true),
                    Err(e) => {
                        this.items = Load::Failed(e.to_string());
                        cx.notify();
                        return;
                    }
                };
                let found = cleanup::parse_measure(&text);
                this.limited = limited;
                this.ticked = found
                    .iter()
                    .filter(|(i, b)| *b > 0 && matches!(i, Item::AptCache | Item::OldLogs))
                    .map(|(i, _)| *i)
                    .collect();
                this.items = Load::Ready(found);
                cx.notify();
            });
        })
        .detach();
    }

    fn clean(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Load::Ready(found) = &self.items else {
            return;
        };
        let chosen: Vec<(Item, u64)> = found
            .iter()
            .filter(|(i, _)| self.ticked.contains(i))
            .cloned()
            .collect();
        if chosen.is_empty() {
            return;
        }
        let total: u64 = chosen.iter().map(|(_, b)| b).sum();
        let list = chosen
            .iter()
            .map(|(i, b)| format!("• {} ({})", i.title(), human_bytes(*b)))
            .collect::<Vec<_>>()
            .join("\n");
        let this = cx.entity().downgrade();
        let items: Vec<Item> = chosen.iter().map(|(i, _)| *i).collect();
        let d = Dialog::confirm(
            format!("Free about {}?", human_bytes(total)),
            format!("This deletes, for good:\n{list}"),
            "Clean up",
            move |_, cx| {
                let items = items.clone();
                let _ = this.update(cx, |t, cx| t.run(items, cx));
            },
        )
        .danger();
        self.ctx.dialog(d, window, cx);
    }

    fn run(&mut self, items: Vec<Item>, cx: &mut Context<Self>) {
        self.cleaning = true;
        cx.notify();
        let (server, ctx) = (self.ctx.server.clone(), self.ctx.clone());
        cx.spawn(async move |this, cx| {
            let mut failed = Vec::new();
            for item in items {
                let res = if item.admin() {
                    ui::admin(&ctx, "Clean up the server's disk", cx, || {
                        let s = server.clone();
                        async move {
                            let out = s
                                .session
                                .exec_admin(item.clean_command(), s.is_root())
                                .await?;
                            if out.ok() {
                                Ok(())
                            } else {
                                anyhow::bail!("{}", out.stderr.trim())
                            }
                        }
                    })
                    .await
                } else {
                    let s = server.clone();
                    match cx.update(|cx| {
                        ui::io(
                            cx,
                            async move { s.session.exec(item.clean_command()).await },
                        )
                    }) {
                        Ok(f) => match f.await {
                            Ok(Ok(out)) if out.ok() => Ok(()),
                            Ok(Ok(out)) => Err(anyhow::anyhow!("{}", out.stderr.trim())),
                            Ok(Err(e)) | Err(e) => Err(e),
                        },
                        Err(e) => Err(e),
                    }
                };
                match res {
                    Ok(()) => {}
                    Err(e) if ui::is_cancelled(&e) => break,
                    Err(e) => failed.push(format!("{}: {e}", item.title())),
                }
            }
            let _ = this.update(cx, |t, cx| {
                t.cleaning = false;
                if failed.is_empty() {
                    ctx.toast(ToastKind::Success, "Cleaned up", "", cx);
                } else {
                    ctx.toast(
                        ToastKind::Error,
                        "Some of it didn't work",
                        failed.join("\n"),
                        cx,
                    );
                }
                t.measure(cx);
            });
        })
        .detach();
    }

    fn load_folders(&mut self, path: String, cx: &mut Context<Self>) {
        self.path = path.clone();
        self.folders = Load::Loading;
        cx.notify();
        let (server, ctx, admin) = (self.ctx.server.clone(), self.ctx.clone(), self.admin_sizes);
        let cmd = cleanup::sizes_command(&path);
        cx.spawn(async move |this, cx| {
            let res = if admin {
                ui::admin(&ctx, "Measure every folder", cx, || {
                    let (s, cmd) = (server.clone(), cmd.clone());
                    async move { s.session.exec_admin(&cmd, s.is_root()).await }
                })
                .await
            } else {
                let s = server.clone();
                match cx.update(|cx| ui::io(cx, async move { s.session.exec(&cmd).await })) {
                    Ok(f) => f.await.and_then(|r| r),
                    Err(e) => Err(e),
                }
            };
            let _ = this.update(cx, |t, cx| {
                if t.path != path {
                    return;
                }
                t.folders = match res {
                    Ok(out) if out.stdout.trim().is_empty() => Load::Failed(
                        "Fenestra couldn't measure this folder. It may need admin rights.".into(),
                    ),
                    Ok(out) => Load::Ready(cleanup::parse_sizes(&out.stdout, &path)),
                    Err(e) if ui::is_cancelled(&e) => {
                        t.admin_sizes = false;
                        Load::Failed("Admin rights weren't given.".into())
                    }
                    Err(e) => Load::Failed(e.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn rail(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let hover = t.hover;
        let pages = [
            (Page::Clean, "sparkle", "Clean up"),
            (Page::Folders, "folder", "Folder sizes"),
        ];
        div()
            .w(px(200.))
            .flex_none()
            .p(px(6.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .bg(t.window)
            .children(pages.into_iter().map(|(p, g, label)| {
                let active = self.page == p;
                div()
                    .id(label)
                    .h(px(36.))
                    .px(px(12.))
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .rounded(px(4.))
                    .text_size(px(13.))
                    .when(active, |d| d.bg(t.selected))
                    .hover(move |s| s.bg(hover))
                    .when(active, |d| {
                        d.child(
                            div()
                                .absolute()
                                .left(px(0.))
                                .top(px(10.))
                                .w(px(3.))
                                .h(px(16.))
                                .rounded_full()
                                .bg(t.accent),
                        )
                    })
                    .child(glyph(g, 16., t.text))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.page = p;
                        if p == Page::Folders && matches!(this.folders, Load::Idle) {
                            let path = this.path.clone();
                            this.load_folders(path, cx);
                        }
                        cx.notify();
                    }))
            }))
    }

    fn clean_page(&self, t: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let found = match &self.items {
            Load::Idle | Load::Loading => {
                return div()
                    .p(px(24.))
                    .text_size(px(13.))
                    .text_color(t.text_muted)
                    .child("Measuring…")
                    .into_any_element()
            }
            Load::Failed(e) => {
                return div()
                    .p(px(24.))
                    .text_size(px(13.))
                    .child(e.clone())
                    .into_any_element()
            }
            Load::Ready(f) => f.clone(),
        };
        let total: u64 = found
            .iter()
            .filter(|(i, _)| self.ticked.contains(i))
            .map(|(_, b)| b)
            .sum();
        let hover = t.hover;
        let mut list = div().flex().flex_col().gap(px(6.));
        for (item, bytes) in found {
            let on = self.ticked.contains(&item);
            let empty = bytes == 0;
            list = list.child(
                ui::card(t)
                    .id(item.key())
                    .p(px(14.))
                    .flex()
                    .gap(px(14.))
                    .items_start()
                    .when(!empty, |d| d.cursor_pointer().hover(move |s| s.bg(hover)))
                    .child(
                        div()
                            .mt(px(2.))
                            .size(px(18.))
                            .flex_none()
                            .rounded(px(4.))
                            .border_1()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(on, |d| d.bg(t.accent).border_color(t.accent))
                            .when(!on, |d| d.border_color(t.text_muted))
                            .when(on, |d| d.child(glyph("check", 12., t.on_accent))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .flex()
                                    .child(div().flex_1().text_size(px(14.)).child(item.title()))
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(if empty { t.text_muted } else { t.text })
                                            .child(human_bytes(bytes)),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(t.text_muted)
                                    .child(item.explain()),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if empty {
                            return;
                        }
                        if !this.ticked.remove(&item) {
                            this.ticked.insert(item);
                        }
                        cx.notify();
                    })),
            );
        }
        div()
            .id("cl-clean")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(20.))
            .pb(px(20.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .when(self.limited, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .text_size(px(13.))
                        .text_color(t.text_muted)
                        .child("Without admin rights, only your own cache is shown.")
                        .child(
                            ui::button("cl-admin", "Show everything", t)
                                .on_click(cx.listener(|this, _, _, cx| this.measure(cx))),
                        ),
                )
            })
            .child(list)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(13.))
                            .child(format!("Selected: {}", human_bytes(total))),
                    )
                    .child(
                        ui::button("cl-remeasure", "Measure again", t)
                            .on_click(cx.listener(|this, _, _, cx| this.measure(cx))),
                    )
                    .child(
                        ui::accent_button(
                            "cl-go",
                            if self.cleaning {
                                "Cleaning…"
                            } else {
                                "Clean up"
                            },
                            t,
                        )
                        .when(total > 0 && !self.cleaning, |d| {
                            d.on_click(cx.listener(|this, _, w, cx| this.clean(w, cx)))
                        })
                        .when(total == 0 || self.cleaning, |d| d.opacity(0.5)),
                    ),
            )
            .into_any_element()
    }

    fn folders_page(&self, t: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let path = self.path.clone();
        let up = parent(&path).filter(|_| path != "/");
        let ctx = self.ctx.clone();
        let open_path = path.clone();
        let bar = div()
            .px(px(14.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.))
            .child(
                ui::tool_button("cl-up", "up", "Up", t, up.is_some()).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if let Some(u) = up.clone() {
                            this.load_folders(u, cx);
                        }
                    },
                )),
            )
            .child(
                ui::tool_button("cl-root", "drive", "Whole disk", t, path != "/")
                    .on_click(cx.listener(|this, _, _, cx| this.load_folders("/".into(), cx))),
            )
            .child(
                ui::tool_button("cl-home", "home", "Home", t, true).on_click(cx.listener(
                    |this, _, _, cx| {
                        let h = this.ctx.server.home.clone();
                        this.load_folders(h, cx)
                    },
                )),
            )
            .child(
                ui::tool_button("cl-open", "folder", "Open in File Explorer", t, true).on_click(
                    move |_, window, cx| {
                        ctx.open(Launch::Explorer(Some(open_path.clone())), window, cx)
                    },
                ),
            )
            .child(
                div()
                    .id("cl-adm")
                    .ml(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(13.))
                    .cursor_pointer()
                    .child(ui::toggle(self.admin_sizes, t))
                    .child("Include folders only admins can read")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.admin_sizes = !this.admin_sizes;
                        let p = this.path.clone();
                        this.load_folders(p, cx);
                    })),
            );
        let body: gpui::AnyElement = match &self.folders {
            Load::Idle | Load::Loading => div()
                .p(px(20.))
                .text_size(px(13.))
                .text_color(t.text_muted)
                .child(format!("Measuring {path}… a big disk can take a minute."))
                .into_any_element(),
            Load::Failed(e) => div()
                .p(px(20.))
                .text_size(px(13.))
                .child(e.clone())
                .into_any_element(),
            Load::Ready((total, list)) => {
                let hover = t.hover;
                let biggest = list.first().map(|f| f.bytes).unwrap_or(1).max(1);
                let mut rows = div().flex().flex_col().px(px(8.));
                for (i, f) in list.iter().enumerate() {
                    let p = f.path.clone();
                    let frac = f.bytes as f32 / biggest as f32;
                    let share = if *total > 0 {
                        format!("{:.0}%", f.bytes as f64 * 100.0 / *total as f64)
                    } else {
                        String::new()
                    };
                    rows = rows.child(
                        div()
                            .id(("cl-f", i))
                            .h(px(40.))
                            .px(px(10.))
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .rounded(px(4.))
                            .hover(move |s| s.bg(hover))
                            .cursor_pointer()
                            .child(ui::icon("folder", 20.))
                            .child(
                                div()
                                    .w(px(240.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(13.))
                                    .child(file_name(&f.path).to_string()),
                            )
                            .child(div().flex_1().child(ui::bar(frac, t.accent, t)))
                            .child(
                                div()
                                    .w(px(90.))
                                    .text_size(px(13.))
                                    .flex()
                                    .justify_end()
                                    .child(human_bytes(f.bytes)),
                            )
                            .child(
                                div()
                                    .w(px(44.))
                                    .text_size(px(12.))
                                    .text_color(t.text_muted)
                                    .flex()
                                    .justify_end()
                                    .child(share),
                            )
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.load_folders(p.clone(), cx)),
                            ),
                    );
                }
                if list.is_empty() {
                    rows = rows.child(
                        div()
                            .p(px(12.))
                            .text_size(px(13.))
                            .text_color(t.text_muted)
                            .child("No folders inside."),
                    );
                }
                div()
                    .id("cl-folders")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .px(px(20.))
                            .text_size(px(13.))
                            .text_color(t.text_muted)
                            .child(format!("{path} uses {} in all", human_bytes(*total))),
                    )
                    .child(rows)
                    .into_any_element()
            }
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(bar)
            .child(body)
            .into_any_element()
    }
}

impl Focusable for Cleanup {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Cleanup {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let (title, body) = match self.page {
            Page::Clean => ("Clean up", self.clean_page(&t, cx)),
            Page::Folders => ("Folder sizes", self.folders_page(&t, cx)),
        };
        div()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .bg(t.window)
            .text_color(t.text)
            .child(self.rail(&t, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .bg(t.layer)
                    .rounded_tl(px(8.))
                    .child(
                        div()
                            .px(px(20.))
                            .pt(px(16.))
                            .text_size(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(body),
            )
    }
}
