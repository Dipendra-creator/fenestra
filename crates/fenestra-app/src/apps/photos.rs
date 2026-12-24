//! Photos: shows a picture from the server.

use std::sync::Arc;

use fenestra_core::paths::{extension, file_name};
use gpui::{
    div, img, prelude::*, px, App, Context, FocusHandle, Focusable, Image, ImageFormat, ObjectFit,
    Window,
};

use crate::desktop::AppCtx;
use crate::ui::{glyph, io, theme};

pub struct Photos {
    image: Option<Arc<Image>>,
    error: Option<String>,
    zoom: f32,
    focus: FocusHandle,
}

impl Photos {
    pub fn new(ctx: AppCtx, path: String, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        ctx.set_title(file_name(&path).to_string(), cx);
        ctx.add_recent(path.clone(), cx);
        let format = match extension(&path).as_deref() {
            Some("jpg" | "jpeg") => ImageFormat::Jpeg,
            Some("gif") => ImageFormat::Gif,
            Some("webp") => ImageFormat::Webp,
            Some("bmp") => ImageFormat::Bmp,
            _ => ImageFormat::Png,
        };
        let s = ctx.server.session.clone();
        let fut = io(
            cx,
            async move { s.read_file(&path, 40 * 1024 * 1024).await },
        );
        cx.spawn(async move |this, cx| {
            let res = fut.await;
            let _ = this.update(cx, |p, cx| {
                match res {
                    Ok(Ok(bytes)) => p.image = Some(Arc::new(Image::from_bytes(format, bytes))),
                    Ok(Err(e)) | Err(e) => p.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        Self {
            image: None,
            error: None,
            zoom: 1.0,
            focus: cx.focus_handle(),
        }
    }
}

impl Focusable for Photos {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Photos {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let body = match (&self.image, &self.error) {
            (Some(i), _) => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    img(i.clone())
                        .w(gpui::relative(self.zoom))
                        .h(gpui::relative(self.zoom))
                        .object_fit(ObjectFit::Contain),
                ),
            (None, Some(e)) => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .child(glyph("warning", 20., t.warning))
                .child(e.clone()),
            _ => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(t.text_muted)
                .child("Opening…"),
        };
        div()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(if t.dark {
                gpui::rgb(0x161616)
            } else {
                gpui::rgb(0xf0f0f0)
            })
            .child(div().flex_1().min_h_0().p(px(12.)).child(body))
            .child(
                div()
                    .h(px(44.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(4.))
                    .bg(t.layer)
                    .border_t_1()
                    .border_color(t.stroke)
                    .child(crate::ui::icon_button("zoom-out", "zoom-out", &t).on_click(
                        cx.listener(|p, _, _, cx| {
                            p.zoom = (p.zoom - 0.25).max(0.25);
                            cx.notify();
                        }),
                    ))
                    .child(
                        div()
                            .w(px(56.))
                            .text_center()
                            .text_size(px(12.))
                            .child(format!("{:.0}%", self.zoom * 100.)),
                    )
                    .child(
                        crate::ui::icon_button("zoom-in", "zoom-in", &t).on_click(cx.listener(
                            |p, _, _, cx| {
                                p.zoom = (p.zoom + 0.25).min(1.0);
                                cx.notify();
                            },
                        )),
                    ),
            )
    }
}
