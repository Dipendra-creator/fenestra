//! The Properties window for a file or folder.

use fenestra_core::paths::{file_name, kind_label, parent};
use fenestra_core::quote::sh_quote;
use fenestra_core::Entry;
use gpui::{
    div, prelude::*, px, App, Context, FocusHandle, Focusable, FontWeight, SharedString, Window,
};

use crate::assets::file_icon;
use crate::desktop::AppCtx;
use crate::ui::{format_time, icon, io, theme};

pub struct Properties {
    path: String,
    entry: Option<Entry>,
    total: Option<(u64, u64)>,
    error: Option<String>,
    focus: FocusHandle,
}

impl Properties {
    pub fn new(ctx: AppCtx, path: String, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        ctx.set_title(format!("{} Properties", file_name(&path)), cx);
        let s = ctx.server.session.clone();
        let p = path.clone();
        let fut = io(cx, async move {
            let entry = s.stat(&p).await?;
            let total = if entry.is_dir() {
                let out = s
                    .exec(&format!(
                        "du -sb {0} 2>/dev/null | cut -f1; find {0} -xdev 2>/dev/null | wc -l",
                        sh_quote(&p)
                    ))
                    .await?;
                let mut it = out.stdout.lines();
                let bytes = it.next().and_then(|l| l.trim().parse().ok()).unwrap_or(0);
                let count: u64 = it.next().and_then(|l| l.trim().parse().ok()).unwrap_or(1);
                Some((bytes, count.saturating_sub(1)))
            } else {
                None
            };
            anyhow::Ok((entry, total))
        });
        cx.spawn(async move |this, cx| {
            let res = fut.await;
            let _ = this.update(cx, |p, cx| {
                match res {
                    Ok(Ok((e, total))) => {
                        p.entry = Some(e);
                        p.total = total;
                    }
                    Ok(Err(e)) | Err(e) => p.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        Self {
            path,
            entry: None,
            total: None,
            error: None,
            focus: cx.focus_handle(),
        }
    }
}

impl Focusable for Properties {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Properties {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let row = |label: &str, value: SharedString| {
            div()
                .flex()
                .gap(px(12.))
                .text_size(px(13.))
                .child(
                    div()
                        .w(px(110.))
                        .flex_none()
                        .text_color(t.text_muted)
                        .child(label.to_string()),
                )
                .child(div().flex_1().min_w_0().child(value))
        };
        let mut body = div().p(px(20.)).flex().flex_col().gap(px(12.));
        match (&self.entry, &self.error) {
            (Some(e), _) => {
                let size = match self.total {
                    Some((b, n)) => format!(
                        "{} ({} items inside)",
                        fenestra_core::parse::human_bytes(b),
                        n
                    ),
                    None => format!(
                        "{} ({} bytes)",
                        fenestra_core::parse::human_bytes(e.size),
                        e.size
                    ),
                };
                let owner = if e.owner.is_empty() {
                    format!("uid {}", e.uid)
                } else {
                    e.owner.clone()
                };
                let group = if e.group.is_empty() {
                    format!("gid {}", e.gid)
                } else {
                    e.group.clone()
                };
                body = body
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(14.))
                            .pb(px(8.))
                            .border_b_1()
                            .border_color(t.stroke)
                            .child(icon(file_icon(&e.name, e.is_dir(), false), 40.))
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(e.name.clone()),
                            ),
                    )
                    .child(row("Type", kind_label(&e.name, e.is_dir()).into()))
                    .child(row(
                        "Location",
                        parent(&self.path).unwrap_or_else(|| "/".into()).into(),
                    ))
                    .child(row(
                        if self.total.is_some() {
                            "Size on server"
                        } else {
                            "Size"
                        },
                        size.into(),
                    ))
                    .child(row("Modified", format_time(e.modified).into()))
                    .child(row("Owner", format!("{owner} : {group}").into()))
                    .child(row(
                        "Permissions",
                        format!("{}  ({:o})", e.permissions(), e.mode & 0o7777).into(),
                    ));
            }
            (None, Some(err)) => body = body.child(err.clone()),
            _ => body = body.child(div().text_color(t.text_muted).child("Reading…")),
        }
        div()
            .track_focus(&self.focus)
            .size_full()
            .bg(t.layer)
            .child(body)
    }
}
