//! A Windows program, run on the server with Wine.
//!
//! Console programs open in Terminal. A program with windows runs on its own
//! screen on the server; this window shows that screen as it comes in, a
//! picture at a time, and sends clicks and keys back. If Wine isn't on the
//! server, it says what it would install and does so in Terminal only when
//! the person presses Install.

use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fenestra_core::ssh::{ProcessEvent, Spawned};
use fenestra_core::wine::{self, Arch, Input, PeInfo, Screen, Subsystem, Tools};
use gpui::{
    div, img, prelude::*, px, App, Bounds, Context, FocusHandle, Focusable, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, RenderImage,
    ScrollWheelEvent, Window,
};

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
    Starting,
    Running,
    Ended(String),
    Failed(String),
}

pub struct ExeApp {
    ctx: AppCtx,
    path: String,
    state: State,
    screen: Screen,
    frame: Option<Arc<RenderImage>>,
    /// Pictures to free on the next draw.
    old: Vec<Arc<RenderImage>>,
    proc: Option<Spawned>,
    /// Where the picture was last drawn, to map the mouse onto it.
    shown: Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    held: Option<u8>,
    last_move: Instant,
    window: gpui::AnyWindowHandle,
    focus: FocusHandle,
}

impl ExeApp {
    pub fn new(ctx: AppCtx, path: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window);
        let dark = theme(cx).dark;
        let mut this = Self {
            ctx,
            path,
            state: State::Checking,
            screen: Screen {
                display: wine::pick_display(),
                // The window's default inside, so the picture shows 1:1.
                width: 1056,
                height: 736,
                fps: 10,
                background: if dark { (32, 32, 32) } else { (243, 243, 243) },
            },
            frame: None,
            old: Vec::new(),
            proc: None,
            shown: Default::default(),
            held: None,
            last_move: Instant::now(),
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
        self.state = State::Starting;
        let script = wine::session_script(&self.path, self.screen);
        let session = self.ctx.server.session.clone();
        let fut = ui::io(cx, async move {
            session
                .spawn(&format!(
                    "bash -c {}",
                    fenestra_core::quote::sh_quote(&script)
                ))
                .await
        });
        cx.spawn(async move |this, cx| {
            let mut proc = match fut.await.and_then(|r| r) {
                Ok(p) => p,
                Err(e) => {
                    let _ = this.update(cx, |this, cx| {
                        this.state = State::Failed(e.to_string());
                        cx.notify();
                    });
                    return;
                }
            };
            let Some(mut out) = proc.take_output() else {
                return;
            };
            if this.update(cx, |this, _| this.proc = Some(proc)).is_err() {
                return;
            }
            let mut frames = wine::Frames::default();
            let mut errors = String::new();
            let mut shown = false;
            while let Some(ev) = out.recv().await {
                match ev {
                    ProcessEvent::Stdout(bytes) => {
                        for jpeg in frames.push(&bytes) {
                            let decoded = cx
                                .background_executor()
                                .spawn(async move { decode(&jpeg) })
                                .await;
                            if let Some(image) = decoded {
                                shown = true;
                                let alive = this.update(cx, |this, cx| {
                                    if let Some(old) = this.frame.replace(image) {
                                        this.old.push(old);
                                    }
                                    this.state = State::Running;
                                    cx.notify();
                                });
                                if alive.is_err() {
                                    return;
                                }
                            }
                        }
                    }
                    ProcessEvent::Stderr(b) => {
                        if errors.len() < 2000 {
                            errors.push_str(&String::from_utf8_lossy(&b));
                        }
                    }
                    ProcessEvent::Exited(_) | ProcessEvent::Closed => break,
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.proc = None;
                // What it printed matters only if it never showed a window.
                this.state = if !shown && !errors.trim().is_empty() {
                    State::Failed(errors.trim().to_string())
                } else {
                    State::Ended(format!("{} has closed.", this.name()))
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn send(&self, input: Input) {
        if let (Some(p), Some(line)) = (&self.proc, input.line()) {
            p.send(format!("{line}\n"));
        }
    }

    /// The program's pixel under the mouse, if it's over the picture.
    fn to_screen(&self, pos: gpui::Point<Pixels>) -> Option<(u32, u32)> {
        let b = self.shown.get()?;
        if !b.contains(&pos) {
            return None;
        }
        let fx = f32::from(pos.x - b.origin.x) / f32::from(b.size.width);
        let fy = f32::from(pos.y - b.origin.y) / f32::from(b.size.height);
        Some((
            (fx * self.screen.width as f32) as u32,
            (fy * self.screen.height as f32) as u32,
        ))
    }

    fn button(b: MouseButton) -> u8 {
        match b {
            MouseButton::Right => 3,
            MouseButton::Middle => 2,
            _ => 1,
        }
    }

    fn on_down(&mut self, e: &MouseDownEvent, window: &mut Window, _: &mut Context<Self>) {
        self.focus.focus(window);
        if let Some((x, y)) = self.to_screen(e.position) {
            let b = Self::button(e.button);
            self.send(Input::Move { x, y });
            self.send(Input::Down { button: b });
            self.held = Some(b);
        }
    }

    fn on_up(&mut self, e: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        if let Some(b) = self.held.take() {
            if let Some((x, y)) = self.to_screen(e.position) {
                self.send(Input::Move { x, y });
            }
            self.send(Input::Up { button: b });
        }
    }

    fn on_move(&mut self, e: &MouseMoveEvent, _: &mut Window, _: &mut Context<Self>) {
        // Enough for menus and drags without flooding the link.
        let gap = if self.held.is_some() { 30 } else { 80 };
        if self.last_move.elapsed() < Duration::from_millis(gap) {
            return;
        }
        if let Some((x, y)) = self.to_screen(e.position) {
            self.last_move = Instant::now();
            self.send(Input::Move { x, y });
        }
    }

    fn on_scroll(&mut self, e: &ScrollWheelEvent, _: &mut Window, _: &mut Context<Self>) {
        let dy = match e.delta {
            gpui::ScrollDelta::Lines(l) => l.y,
            gpui::ScrollDelta::Pixels(p) => f32::from(p.y) / 20.,
        };
        if dy.abs() < 0.5 {
            return;
        }
        if let Some((x, y)) = self.to_screen(e.position) {
            self.send(Input::Move { x, y });
        }
        for _ in 0..(dy.abs().round() as usize).min(5) {
            self.send(Input::Scroll { up: dy > 0. });
        }
    }

    fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.proc.is_none() {
            return;
        }
        let k = &e.keystroke;
        let m = k.modifiers;
        let chord = m.control || m.alt || m.platform;
        if !chord {
            if let Some(ch) = k
                .key_char
                .as_ref()
                .filter(|c| !c.chars().any(char::is_control))
            {
                self.send(Input::Type(ch.clone()));
                cx.stop_propagation();
                return;
            }
        }
        if let Some(name) = wine::key_name(&k.key) {
            let mut parts = Vec::new();
            if m.control {
                parts.push("ctrl");
            }
            if m.alt {
                parts.push("alt");
            }
            if m.shift {
                parts.push("shift");
            }
            if m.platform {
                parts.push("super");
            }
            parts.push(&name);
            self.send(Input::Key(parts.join("+")));
            cx.stop_propagation();
        }
    }
}

/// A JPEG into a picture the app can draw.
fn decode(jpeg: &[u8]) -> Option<Arc<RenderImage>> {
    let mut rgba = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg)
        .ok()?
        .into_rgba8();
    for px in rgba.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(smallvec::smallvec![
        image::Frame::new(rgba)
    ])))
}

impl Focusable for ExeApp {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Drop for ExeApp {
    fn drop(&mut self) {
        // Closing stdin ends the program and its screen on the server.
        if let Some(p) = self.proc.take() {
            p.close();
        }
    }
}

impl Render for ExeApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for old in self.old.drain(..) {
            let _ = window.drop_image(old);
        }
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
            State::Checking | State::Starting => message(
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
            State::Ended(msg) => message("info", "Program closed".into(), msg.clone())
                .child(
                    ui::button("exe-again", "Run again", &t)
                        .on_click(cx.listener(|this, _, _, cx| this.check(cx))),
                )
                .into_any_element(),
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
                        "Windows programs run on your server with Wine. To run this one, Fenestra needs to install {} there, which uses about 1 GB and needs your admin password. {how}",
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
            State::Running => {
                let shown = self.shown.clone();
                let (w, h) = (self.screen.width as f32, self.screen.height as f32);
                div()
                    .size_full()
                    .relative()
                    .bg(gpui::black())
                    .child(
                        gpui::canvas(
                            move |b, _, _| {
                                // Fit the program's screen, keeping its shape.
                                let s =
                                    (f32::from(b.size.width) / w).min(f32::from(b.size.height) / h);
                                let size = gpui::size(px(w * s), px(h * s));
                                let origin = gpui::point(
                                    b.origin.x + (b.size.width - size.width) / 2.,
                                    b.origin.y + (b.size.height - size.height) / 2.,
                                );
                                shown.set(Some(Bounds::new(origin, size)));
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .when_some(self.frame.clone(), |d, f| {
                        d.child(
                            img(f)
                                .absolute()
                                .size_full()
                                .object_fit(gpui::ObjectFit::Contain),
                        )
                    })
                    .into_any_element()
            }
        };
        div()
            .id("exe")
            .track_focus(&self.focus)
            .size_full()
            .bg(t.layer)
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::on_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_up))
            .on_mouse_move(cx.listener(Self::on_move))
            .on_scroll_wheel(cx.listener(Self::on_scroll))
            .child(body)
    }
}
