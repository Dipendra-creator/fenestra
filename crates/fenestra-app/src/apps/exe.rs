//! A Windows program, run on the server with Wine.
//!
//! Console programs open in Terminal. A program with windows runs on its own
//! screen on the server and fills this window: its title bar is Fenestra's,
//! and the program's own window is streamed here at full sharpness (see
//! [`super::remote`]). If Wine isn't on the server, it says what it would
//! install and does so in Terminal only when the person presses Install.

use fenestra_core::stream::Program;
use fenestra_core::wine::{self, Arch, PeInfo, Subsystem, Tools};
use gpui::{div, prelude::*, px, App, Context, Entity, FocusHandle, Focusable, Window};

use super::remote::{RemoteScreen, ScreenEvent, ScreenState};
use crate::desktop::{AppCtx, Launch};
use crate::ui::{self, glyph, theme};

enum State {
    Checking,
    /// Wine or its helpers are missing.
    Missing {
        tools: Tools,
        pe: PeInfo,
    },
    NotWindows,
    Screen(Entity<RemoteScreen>),
    Failed(String),
}

pub struct ExeApp {
    ctx: AppCtx,
    path: String,
    state: State,
    window: gpui::AnyWindowHandle,
    focus: FocusHandle,
}

impl ExeApp {
    pub fn new(ctx: AppCtx, path: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window);
        let mut this = Self {
            ctx,
            path,
            state: State::Checking,
            window: window.window_handle(),
            focus,
        };
        this.check(cx);
        this
    }

    fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }

    /// Reads the program's header and what's on the server, then starts it
    /// or says what's missing.
    fn check(&mut self, cx: &mut Context<Self>) {
        self.state = State::Checking;
        cx.notify();
        let session = self.ctx.server.session.clone();
        let path = self.path.clone();
        let fut = ui::io(cx, async move {
            let head = session
                .exec(&wine::head_command(&path))
                .await?
                .into_result()?;
            let tools = session.exec(wine::tools_probe()).await?;
            anyhow::Ok((
                wine::parse_pe(&wine::parse_hex(&head)),
                wine::parse_tools(&tools.stdout),
            ))
        });
        cx.spawn(async move |this, cx| {
            let res = fut.await.and_then(|r| r);
            let _ = this.update(cx, |this, cx| {
                match res {
                    Err(e) => this.state = State::Failed(e.to_string()),
                    Ok((None, _)) => this.state = State::NotWindows,
                    Ok((Some(pe), tools)) if !tools.ready_for(&pe) => {
                        this.state = State::Missing { tools, pe }
                    }
                    Ok((Some(pe), _)) if pe.subsystem == Subsystem::Console => {
                        // Text programs belong in Terminal, drawn by the app.
                        let launch = Launch::Terminal {
                            dir: fenestra_core::paths::parent(&this.path),
                            command: Some(wine::console_command(&this.path)),
                        };
                        let (ctx, handle) = (this.ctx.clone(), this.window);
                        cx.defer(move |cx| {
                            let _ = handle.update(cx, |_, window, cx| {
                                ctx.open(launch, window, cx);
                                ctx.close(cx);
                            });
                        });
                    }
                    Ok(_) => this.start(cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn install(&mut self, x86: bool, window: &mut Window, cx: &mut Context<Self>) {
        let launch = Launch::Terminal {
            dir: None,
            command: Some(wine::install_command(x86)),
        };
        self.ctx.open(launch, window, cx);
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let session = self.ctx.server.session.clone();
        let program = Program::Wine {
            exe: self.path.clone(),
        };
        let handle = self.window;
        let screen = handle
            .update(cx, |_, window, cx| {
                cx.new(|cx| RemoteScreen::new(session, program, false, window, cx))
            })
            .ok();
        let Some(screen) = screen else { return };
        cx.subscribe(&screen, |this, _, ev, cx| match ev {
            ScreenEvent::Title(t) if !t.is_empty() => this.ctx.set_title(t.clone(), cx),
            ScreenEvent::Fit(size) => this.ctx.fit(*size, cx),
            _ => cx.notify(),
        })
        .detach();
        let focus = screen.focus_handle(cx);
        let _ = handle.update(cx, |_, window, _| focus.focus(window));
        self.state = State::Screen(screen);
    }
}

impl Focusable for ExeApp {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.state {
            State::Screen(s) => s.focus_handle(cx),
            _ => self.focus.clone(),
        }
    }
}

impl Render for ExeApp {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let message = |g: &'static str, title: String, body: String| {
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.))
                .p(px(32.))
                .child(glyph(g, 40., t.text_muted))
                .child(div().text_size(px(18.)).child(title))
                .child(
                    div()
                        .max_w(px(520.))
                        .text_size(px(13.))
                        .text_color(t.text_muted)
                        .text_center()
                        .child(body),
                )
        };
        let body: gpui::AnyElement = match &self.state {
            State::Checking => message(
                "play",
                format!("Starting {}…", self.name()),
                "The first start can take a minute while Wine sets itself up on the server.".into(),
            )
            .into_any_element(),
            State::NotWindows => message(
                "warning",
                "This isn't a Windows program".into(),
                format!("{} doesn't look like a Windows .exe file.", self.name()),
            )
            .into_any_element(),
            State::Failed(e) => {
                message("error", "Couldn't start it".into(), e.clone()).into_any_element()
            }
            State::Screen(screen) => {
                let state = screen.read(cx).state.clone();
                match state {
                    ScreenState::Ended => message(
                        "info",
                        "Program closed".into(),
                        format!("{} has closed.", self.name()),
                    )
                    .child(
                        ui::button("exe-again", "Run again", &t)
                            .on_click(cx.listener(|this, _, _, cx| this.check(cx))),
                    )
                    .into_any_element(),
                    ScreenState::Failed(e) => {
                        message("error", "Couldn't start it".into(), e).into_any_element()
                    }
                    ScreenState::Waiting | ScreenState::Starting => div()
                        .size_full()
                        .relative()
                        .child(screen.clone())
                        .child(
                            message(
                                "play",
                                format!("Starting {}…", self.name()),
                                "The first start can take a minute while Wine sets itself up on the server.".into(),
                            )
                            .absolute()
                            .inset_0()
                            .bg(t.layer),
                        )
                        .into_any_element(),
                    ScreenState::Running => screen.clone().into_any_element(),
                }
            }
            State::Missing { tools, pe } => {
                let x86 = pe.arch == Arch::X86 && !tools.wine32;
                let console = pe.subsystem == Subsystem::Console;
                let mut what = vec![];
                if !tools.wine {
                    what.push("Wine");
                }
                if x86 {
                    what.push("Wine's 32-bit support");
                }
                if !console {
                    if !tools.xvfb {
                        what.push("a virtual screen (Xvfb)");
                    }
                    if !tools.ffmpeg {
                        what.push("ffmpeg");
                    }
                    if !tools.xdotool {
                        what.push("xdotool");
                    }
                }
                let how = if console {
                    "This program works in a console, so it will open in Terminal."
                } else {
                    "This program has windows. It runs on a screen on your server, and Fenestra shows that screen here as pictures and sends your clicks and keys to it, so it can feel slower than the rest of Fenestra."
                };
                message(
                    "play",
                    format!("Run {} with Wine?", self.name()),
                    format!(
                        "Windows programs run on your server with Wine. To run this one, Fenestra needs to install {} there, which uses about 800 MB and needs your admin password. {how}",
                        what.join(", ")
                    ),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(
                            ui::accent_button("exe-install", "Install in Terminal", &t).on_click(
                                cx.listener(move |this, _, w, cx| this.install(x86, w, cx)),
                            ),
                        )
                        .child(
                            ui::button("exe-check", "Check again", &t)
                                .on_click(cx.listener(|this, _, _, cx| this.check(cx))),
                        ),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(t.text_muted)
                        .child(wine::install_command(x86)),
                )
                .into_any_element()
            }
        };
        div()
            .id("exe")
            .track_focus(&self.focus)
            .size_full()
            .bg(t.layer)
            .child(body)
    }
}
