//! Containers: the server's Docker containers, with start, stop, restart,
//! remove, logs, a shell in Terminal and their web pages.
//!
//! Every change asks first. When the user can't reach Docker directly, the
//! commands run through the administrator prompt.

use std::time::Duration;

use fenestra_core::containers::{self, Action, Container, Listing};
use gpui::{div, prelude::*, px, App, Context, FocusHandle, Focusable, FontWeight, Task, Window};

use crate::desktop::{AppCtx, Dialog, Launch, ToastKind};
use crate::theme::Theme;
use crate::ui::{self, glyph, theme};

enum Load {
    Loading,
    Ready,
    NoDocker,
    NoDaemon,
    Failed(String),
    NeedsAdmin,
}

pub struct Containers {
    ctx: AppCtx,
    list: Vec<Container>,
    /// Docker needs sudo for this user.
    admin: bool,
    selected: Option<String>,
    logs: Option<(String, String)>,
    load: Load,
    busy: Option<String>,
    _poll: Option<Task<()>>,
    focus: FocusHandle,
}

impl Containers {
    pub fn new(ctx: AppCtx, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            ctx,
            list: Vec::new(),
            admin: false,
            selected: None,
            logs: None,
            load: Load::Loading,
            busy: None,
            _poll: None,
            focus: cx.focus_handle(),
        };
        this.reload(cx);
        this._poll = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let Ok(()) = this.update(cx, |t, cx| {
                if matches!(t.load, Load::Ready) && t.busy.is_none() {
                    t.reload(cx);
                }
            }) else {
                break;
            };
        }));
        this
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let server = self.ctx.server.clone();
        let ctx = self.ctx.clone();
        let admin = self.admin;
        cx.spawn(async move |this, cx| {
            let res: anyhow::Result<(Listing, bool)> = async {
                let first = cx
                    .update(|cx| {
                        let s = server.clone();
                        ui::io(cx, async move {
                            if admin {
                                s.session
                                    .exec_admin(containers::list_command(), s.is_root())
                                    .await
                            } else {
                                s.session.exec(containers::list_command()).await
                            }
                        })
                    })?
                    .await??;
                let listing = containers::parse_list(&first.stdout);
                if matches!(listing, Listing::Denied) && !admin {
                    let out = ui::admin(&ctx, "See and manage Docker containers", cx, || {
                        let s = server.clone();
                        async move {
                            s.session
                                .exec_admin(containers::list_command(), s.is_root())
                                .await
                        }
                    })
                    .await?;
                    return Ok((containers::parse_list(&out.stdout), true));
                }
                Ok((listing, admin))
            }
            .await;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok((Listing::Containers(list), admin)) => {
                        this.admin = admin;
                        this.list = list;
                        this.load = Load::Ready;
                        if let Some(s) = &this.selected {
                            if !this.list.iter().any(|c| &c.name == s) {
                                this.selected = None;
                            }
                        }
                    }
                    Ok((Listing::NoDocker, _)) => this.load = Load::NoDocker,
                    Ok((Listing::NoDaemon, _)) => this.load = Load::NoDaemon,
                    Ok((Listing::Denied, _)) => this.load = Load::NeedsAdmin,
                    Err(e) if ui::is_cancelled(&e) => this.load = Load::NeedsAdmin,
                    Err(e) => this.load = Load::Failed(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn selected(&self) -> Option<Container> {
        let s = self.selected.as_ref()?;
        self.list.iter().find(|c| &c.name == s).cloned()
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.selected() else { return };
        let name = c.name.clone();
        let (title, body, primary, danger) = match action {
            Action::Start => (
                format!("Start {name}?"),
                format!("It runs {} again.", c.image),
                "Start",
                false,
            ),
            Action::Stop => (
                format!("Stop {name}?"),
                "Docker asks it to stop and gives it 10 seconds before ending it. Whatever it serves goes offline until you start it again.".into(),
                "Stop",
                true,
            ),
            Action::Restart => (
                format!("Restart {name}?"),
                "It stops and starts again. Whatever it serves is offline for a moment.".into(),
                "Restart",
                false,
            ),
            Action::Remove => (
                format!("Remove {name}?"),
                "The container and the files it changed inside itself are deleted. Its image and any volumes stay. This can't be undone.".into(),
                "Remove",
                true,
            ),
        };
        let this = cx.entity().downgrade();
        let mut d = Dialog::confirm(title, body, primary, move |_, cx| {
            let name = name.clone();
            let _ = this.update(cx, |t, cx| t.run(name, action, cx));
        });
        if danger {
            d = d.danger();
        }
        self.ctx.dialog(d, window, cx);
    }

    fn run(&mut self, name: String, action: Action, cx: &mut Context<Self>) {
        let cmd = match containers::action_command(&name, action) {
            Ok(c) => c,
            Err(e) => {
                self.ctx
                    .toast(ToastKind::Error, "That didn't work", e.to_string(), cx);
                return;
            }
        };
        let verb = action.verb();
        let doing = match action {
            Action::Start => "Starting",
            Action::Stop => "Stopping",
            Action::Restart => "Restarting",
            Action::Remove => "Removing",
        };
        self.busy = Some(format!("{doing} {name}…"));
        cx.notify();
        let (server, ctx, admin) = (self.ctx.server.clone(), self.ctx.clone(), self.admin);
        let reason = format!("{} the {name} container", capitalize(verb));
        cx.spawn(async move |this, cx| {
            let res = ui::admin(&ctx, &reason, cx, || {
                let (s, cmd) = (server.clone(), cmd.clone());
                async move {
                    let out = if admin {
                        s.session.exec_admin(&cmd, s.is_root()).await?
                    } else {
                        s.session.exec(&cmd).await?
                    };
                    if out.ok() {
                        Ok(())
                    } else {
                        anyhow::bail!("{}", out.stderr.trim())
                    }
                }
            })
            .await;
            let _ = this.update(cx, |t, cx| {
                t.busy = None;
                match res {
                    Ok(()) => {
                        ctx.toast(
                            ToastKind::Success,
                            format!("{} {name}", capitalize(verb)),
                            "Done.",
                            cx,
                        );
                        if action == Action::Remove {
                            t.selected = None;
                            t.logs = None;
                        }
                    }
                    Err(e) if ui::is_cancelled(&e) => {}
                    Err(e) => ctx.toast(ToastKind::Error, "That didn't work", e.to_string(), cx),
                }
                t.reload(cx);
            });
        })
        .detach();
    }

    fn show_logs(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.selected() else { return };
        let cmd = match containers::logs_command(&c.name, 400) {
            Ok(c) => c,
            Err(_) => return,
        };
        let (server, admin) = (self.ctx.server.clone(), self.admin);
        let name = c.name.clone();
        self.logs = Some((name.clone(), "Reading…".into()));
        cx.notify();
        let fut = ui::io(cx, async move {
            if admin {
                server.session.exec_admin(&cmd, server.is_root()).await
            } else {
                server.session.exec(&cmd).await
            }
        });
        cx.spawn(async move |this, cx| {
            let text = match fut.await {
                Ok(Ok(out)) => out.stdout,
                Ok(Err(e)) | Err(e) => e.to_string(),
            };
            let _ = this.update(cx, |t, cx| {
                if t.logs.as_ref().map(|l| &l.0) == Some(&name) {
                    t.logs = Some((
                        name,
                        if text.trim().is_empty() {
                            "It hasn't written anything.".into()
                        } else {
                            text
                        },
                    ));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_shell(&self, window: &mut Window, cx: &mut App) {
        let Some(c) = self.selected() else { return };
        if let Ok(cmd) =
            containers::shell_command(&c.name, self.admin && !self.ctx.server.is_root())
        {
            self.ctx.open(
                Launch::Terminal {
                    dir: None,
                    command: Some(cmd),
                },
                window,
                cx,
            );
        }
    }

    fn open_page(&self, port: u16, window: &mut Window, cx: &mut App) {
        if let Some(target) = crate::apps::web::WebTarget::typed(&format!(":{port}")) {
            self.ctx.open(Launch::Web(target), window, cx);
        }
    }

    fn table(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let head = div()
            .h(px(30.))
            .px(px(18.))
            .flex()
            .items_center()
            .text_size(px(12.))
            .text_color(t.text_muted)
            .border_b_1()
            .border_color(t.stroke)
            .child(div().w(px(190.)).child("Name"))
            .child(div().w(px(180.)).child("Image"))
            .child(div().w(px(170.)).child("Status"))
            .child(div().w(px(80.)).child("CPU"))
            .child(div().w(px(110.)).child("Memory"))
            .child(div().flex_1().child("Ports"));
        let hover = t.hover;
        let mut rows = div()
            .id("ct-rows")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(8.));
        if self.list.is_empty() {
            rows = rows.child(
                div()
                    .p(px(16.))
                    .text_size(px(13.))
                    .text_color(t.text_muted)
                    .child("There are no containers on this server."),
            );
        }
        for (i, c) in self.list.iter().enumerate() {
            let sel = self.selected.as_deref() == Some(c.name.as_str());
            let name = c.name.clone();
            let color = match c.state.as_str() {
                "running" => t.success,
                "restarting" | "paused" => t.warning,
                "dead" => t.danger,
                _ => t.text_muted,
            };
            let mem = c
                .memory
                .as_deref()
                .map(|m| m.split('/').next().unwrap_or(m).trim().to_string())
                .unwrap_or_default();
            rows = rows.child(
                div()
                    .id(("ct-row", i))
                    .h(px(32.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .text_size(px(13.))
                    .rounded(px(4.))
                    .when(sel, |d| d.bg(t.accent_soft))
                    .hover(move |s| s.bg(hover))
                    .child(
                        div()
                            .w(px(190.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(div().size(px(8.)).rounded_full().bg(color))
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(c.name.clone()),
                            ),
                    )
                    .child(
                        div()
                            .w(px(180.))
                            .pr(px(8.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_color(t.text_muted)
                            .child(c.image.clone()),
                    )
                    .child(
                        div()
                            .w(px(170.))
                            .pr(px(8.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(c.status.clone()),
                    )
                    .child(
                        div()
                            .w(px(80.))
                            .text_color(t.text_muted)
                            .child(c.cpu.clone().unwrap_or_default()),
                    )
                    .child(div().w(px(110.)).text_color(t.text_muted).child(mem))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_color(t.text_muted)
                            .child(c.ports.clone()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.selected.as_deref() != Some(name.as_str()) {
                            this.logs = None;
                        }
                        this.selected = Some(name.clone());
                        cx.notify();
                    })),
            );
        }
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(head)
            .child(rows)
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

impl Focusable for Containers {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Containers {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let sel = self.selected();
        let can = sel.is_some() && self.busy.is_none();
        let running = sel.as_ref().is_some_and(|c| c.running());
        let ports = sel.as_ref().map(|c| c.host_ports()).unwrap_or_default();
        let mut actions = div()
            .flex()
            .flex_wrap()
            .gap(px(4.))
            .child(
                ui::tool_button("ct-start", "play", "Start", &t, can && !running)
                    .on_click(cx.listener(|this, _, w, cx| this.act(Action::Start, w, cx))),
            )
            .child(
                ui::tool_button("ct-stop", "stop", "Stop", &t, can && running)
                    .on_click(cx.listener(|this, _, w, cx| this.act(Action::Stop, w, cx))),
            )
            .child(
                ui::tool_button("ct-restart", "restart", "Restart", &t, can && running)
                    .on_click(cx.listener(|this, _, w, cx| this.act(Action::Restart, w, cx))),
            )
            .child(
                ui::tool_button("ct-remove", "delete", "Remove", &t, can && !running)
                    .on_click(cx.listener(|this, _, w, cx| this.act(Action::Remove, w, cx))),
            )
            .child(
                ui::tool_button("ct-logs", "note", "Logs", &t, can)
                    .on_click(cx.listener(|this, _, _, cx| this.show_logs(cx))),
            )
            .child(
                ui::tool_button("ct-shell", "terminal", "Open a shell", &t, can && running)
                    .on_click(cx.listener(|this, _, w, cx| this.open_shell(w, cx))),
            );
        if running {
            for p in ports.into_iter().take(2) {
                actions = actions.child(
                    ui::tool_button(
                        gpui::ElementId::Name(format!("ct-page-{p}").into()),
                        "globe",
                        &format!("Open :{p}"),
                        &t,
                        can,
                    )
                    .on_click(cx.listener(move |this, _, w, cx| this.open_page(p, w, cx))),
                );
            }
        }
        actions = actions.child(
            ui::tool_button("ct-refresh", "refresh", "Refresh", &t, true)
                .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
        );
        let message = |text: String| {
            div()
                .p(px(24.))
                .text_size(px(14.))
                .child(text)
                .into_any_element()
        };
        let body = match &self.load {
            Load::Loading => message("Looking for containers…".into()),
            Load::NoDocker => {
                let ctx = self.ctx.clone();
                div()
                    .p(px(24.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .items_start()
                    .child(div().text_size(px(14.)).child("Docker isn't installed on this server."))
                    .child(
                        ui::button("ct-store", "Get Docker in Store", &t).on_click(
                            move |_, window, cx| ctx.open(Launch::Store, window, cx),
                        ),
                    )
                    .into_any_element()
            }
            Load::NoDaemon => message(
                "Docker is installed but not running. Start the docker service in Task Manager's Services."
                    .into(),
            ),
            Load::NeedsAdmin => div()
                .p(px(24.))
                .flex()
                .flex_col()
                .gap(px(12.))
                .items_start()
                .child(
                    div()
                        .text_size(px(14.))
                        .child("Seeing containers needs admin rights for this user."),
                )
                .child(
                    ui::accent_button("ct-retry", "Try again", &t)
                        .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                )
                .into_any_element(),
            Load::Failed(e) => message(e.clone()),
            Load::Ready => self.table(&t, cx).into_any_element(),
        };
        let logs = self.logs.clone().map(|(name, text)| {
            div()
                .h(px(240.))
                .flex_none()
                .border_t_1()
                .border_color(t.stroke)
                .bg(t.layer)
                .p(px(12.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!("Logs of {name}")),
                        )
                        .child(
                            ui::tool_button("ct-logs-close", "close", "", &t, true).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.logs = None;
                                    cx.notify();
                                }),
                            ),
                        ),
                )
                .child(
                    div()
                        .id("ct-log-text")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .rounded(px(4.))
                        .bg(t.card)
                        .border_1()
                        .border_color(t.card_border)
                        .p(px(10.))
                        .font_family("monospace")
                        .text_size(px(12.))
                        .child(text),
                )
        });
        let summary = if matches!(self.load, Load::Ready) {
            let up = self.list.iter().filter(|c| c.running()).count();
            format!("{up} running, {} stopped", self.list.len() - up)
        } else {
            String::new()
        };
        div()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(t.layer)
            .text_color(t.text)
            .child(
                div()
                    .px(px(20.))
                    .pt(px(16.))
                    .flex()
                    .items_end()
                    .gap(px(12.))
                    .child(
                        div()
                            .text_size(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Containers"),
                    )
                    .child(
                        div()
                            .pb(px(3.))
                            .text_size(px(13.))
                            .text_color(t.text_muted)
                            .child(summary),
                    )
                    .child(div().flex_1())
                    .children(self.busy.clone().map(|b| {
                        div()
                            .pb(px(3.))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(13.))
                            .text_color(t.text_muted)
                            .child(glyph("clock", 14., t.text_muted))
                            .child(b)
                    })),
            )
            .child(div().px(px(14.)).py(px(8.)).child(actions))
            .child(body)
            .children(logs)
    }
}
