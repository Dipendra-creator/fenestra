//! The elevation prompt. When an admin action needs the sudo password, the
//! desktop dims and asks for it the way Windows' User Account Control does.
//! The password goes to the server once to check it, then stays in memory for
//! this connection only. It is never saved.

use futures::channel::oneshot;
use gpui::{
    div, prelude::*, px, Context, Entity, Focusable, FontWeight, MouseButton, SharedString, Window,
};

use super::Desktop;
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::ui::{self, accent_button, button, glyph, icon, io, shadow};

pub struct Uac {
    pub reason: SharedString,
    pub input: Entity<TextInput>,
    pub error: Option<SharedString>,
    pub busy: bool,
    pub focus_pending: bool,
    pub reply: Option<oneshot::Sender<bool>>,
}

impl Desktop {
    /// Shows the prompt. `reply` gets true once a working password is held.
    pub fn ask_elevation(
        &mut self,
        reason: SharedString,
        reply: oneshot::Sender<bool>,
        cx: &mut Context<Self>,
    ) {
        if let Some(old) = self.uac.take() {
            if let Some(r) = old.reply {
                let _ = r.send(false);
            }
        }
        let input = cx.new(|cx| TextInput::new(cx).placeholder("Password").password());
        let sub = cx.subscribe(&input, |this, _, ev, cx| {
            if let crate::text_input::InputEvent::Submit = ev {
                this.uac_submit(cx);
            }
        });
        self._subs.push(sub);
        self.uac = Some(Uac {
            reason,
            input,
            error: None,
            busy: false,
            focus_pending: true,
            reply: Some(reply),
        });
        cx.notify();
    }

    fn uac_answer(&mut self, ok: bool, cx: &mut Context<Self>) {
        if let Some(u) = self.uac.take() {
            if let Some(r) = u.reply {
                let _ = r.send(ok);
            }
        }
        cx.notify();
    }

    fn uac_submit(&mut self, cx: &mut Context<Self>) {
        let Some(u) = &mut self.uac else { return };
        if u.busy {
            return;
        }
        let pw = u.input.read(cx).text().to_string();
        if pw.is_empty() {
            u.error = Some("Type the password for this server account.".into());
            cx.notify();
            return;
        }
        u.busy = true;
        u.error = None;
        let session = self.server.session.clone();
        let fut = io(cx, async move { session.set_sudo_password(&pw).await });
        cx.spawn(async move |this, cx| {
            let res = fut.await;
            let _ = this.update(cx, |d, cx| match res {
                Ok(Ok(())) => d.uac_answer(true, cx),
                Ok(Err(e)) | Err(e) => {
                    if let Some(u) = &mut d.uac {
                        u.busy = false;
                        u.error = Some(if e.is::<fenestra_core::SudoPasswordWrong>() {
                            "That password didn't work. Try again.".into()
                        } else {
                            e.to_string().into()
                        });
                        u.input.update(cx, |i, cx| i.set_text("", cx));
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub fn render_uac(
        &mut self,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let user = self.server.info.user.clone();
        let host = self.server.info.hostname.clone();
        let u = self.uac.as_mut().expect("uac");
        if u.focus_pending {
            u.focus_pending = false;
            u.input.focus_handle(cx).focus(window);
        }
        let (reason, input, error, busy) =
            (u.reason.clone(), u.input.clone(), u.error.clone(), u.busy);
        div()
            .id("uac-smoke")
            .absolute()
            .size_full()
            .bg(gpui::Rgba { r: 0., g: 0., b: 0., a: 0.55 })
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .w(px(460.))
                    .rounded(px(8.))
                    .overflow_hidden()
                    .bg(t.window)
                    .border_1()
                    .border_color(t.stroke_strong)
                    .shadow(shadow(t, 32., 64.))
                    .child(
                        div()
                            .px(px(24.))
                            .py(px(14.))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .bg(t.accent)
                            .text_color(t.on_accent)
                            .child(glyph("shield", 18., t.on_accent))
                            .child(div().text_size(px(13.)).child("Administrator permission")),
                    )
                    .child(
                        div()
                            .p(px(24.))
                            .flex()
                            .flex_col()
                            .gap(px(14.))
                            .bg(t.layer)
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Do you want to allow this change on your server?"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(12.))
                                    .child(icon("server", 36.))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.))
                                            .child(
                                                div()
                                                    .text_size(px(14.))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .child(reason),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(12.))
                                                    .text_color(t.text_muted)
                                                    .child(format!("Runs with sudo on {host}")),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(t.text_muted)
                                    .child(format!(
                                        "Type the sudo password for {user} to continue. Fenestra keeps it in memory until you sign out and never saves it."
                                    )),
                            )
                            .child(ui::text_box(&input, window, cx))
                            .when_some(error, |d, e| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .text_size(px(13.))
                                        .text_color(t.danger)
                                        .child(glyph("warning", 14., t.danger))
                                        .child(e),
                                )
                            }),
                    )
                    .child(
                        div()
                            .p(px(24.))
                            .flex()
                            .gap(px(8.))
                            .justify_end()
                            .border_t_1()
                            .border_color(t.stroke)
                            .child(
                                accent_button("uac-yes", if busy { "Checking…" } else { "Yes" }, t)
                                    .min_w(px(120.))
                                    .on_click(cx.listener(|this, _, _, cx| this.uac_submit(cx))),
                            )
                            .child(
                                button("uac-no", "No", t)
                                    .min_w(px(120.))
                                    .on_click(cx.listener(|this, _, _, cx| this.uac_answer(false, cx))),
                            ),
                    ),
            )
    }
}
