//! A program's screen on the server, shown here a picture at a time, with
//! the mouse and keyboard sent back. Windows programs and web pages use it.
//!
//! The program's main window is streamed at the screen's own sharpness (two
//! pixels per point on a Retina display) and drawn at its real size, so
//! nothing is scaled. When this view changes size, the program's window is
//! asked to follow.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fenestra_core::ssh::{ProcessEvent, Session, Spawned};
use fenestra_core::stream::{self, Input, Meta, Program, Screen};
use gpui::{
    div, img, prelude::*, px, App, Bounds, Context, EventEmitter, FocusHandle, Focusable,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, RenderImage,
    ScrollWheelEvent, Size, Task, Window,
};

use crate::ui::{self, theme};

#[derive(Clone, Debug, PartialEq)]
pub enum ScreenState {
    /// Waiting to learn this view's size.
    Waiting,
    Starting,
    Running,
    Ended,
    Failed(String),
}

/// What the owner hears about.
#[derive(Clone, Debug)]
pub enum ScreenEvent {
    Title(String),
    Url(String),
    Progress(u8),
    /// The program chose a size by itself: the owner may fit its window to
    /// it. In points.
    Fit(Size<Pixels>),
    /// The page tried to save a file.
    Download,
    State,
}

pub struct RemoteScreen {
    session: Session,
    program: Program,
    /// Follow this view's size from the start (pages), or only after the
    /// person resizes the window (programs, which pick their own size).
    follow: bool,
    pub state: ScreenState,
    proc: Option<Spawned>,
    frame: Option<Arc<RenderImage>>,
    /// Pictures to free on the next draw.
    old: Vec<Arc<RenderImage>>,
    /// The program window's size, in screen pixels.
    size: Option<(u32, u32)>,
    scale: f32,
    /// This view's bounds as last drawn.
    area: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The view size the program last matched, so only real changes ask it
    /// to resize.
    baseline: Option<Size<Pixels>>,
    resize: Option<Task<()>>,
    /// Size changes until then come from fitting the window, not from the
    /// person.
    settle_until: Option<Instant>,
    held: Option<u8>,
    last_move: Instant,
    focus: FocusHandle,
}

impl EventEmitter<ScreenEvent> for RemoteScreen {}

impl RemoteScreen {
    pub fn new(
        session: Session,
        program: Program,
        follow: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            session,
            program,
            follow,
            state: ScreenState::Waiting,
            proc: None,
            frame: None,
            old: Vec::new(),
            size: None,
            scale: window.scale_factor(),
            area: Default::default(),
            baseline: None,
            resize: None,
            settle_until: None,
            held: None,
            last_move: Instant::now(),
            focus: cx.focus_handle(),
        }
    }

    pub fn running(&self) -> bool {
        self.proc.is_some()
    }

    /// Starts again, for Run again or Reload after the program closed.
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.proc.take() {
            p.close();
        }
        self.state = ScreenState::Waiting;
        self.size = None;
        self.baseline = None;
        cx.emit(ScreenEvent::State);
        cx.notify();
    }

    pub fn send(&self, input: Input) {
        if let (Some(p), Some(line)) = (&self.proc, input.line()) {
            p.send(format!("{line}\n"));
        }
    }

    fn start(&mut self, area: Size<Pixels>, cx: &mut Context<Self>) {
        self.state = ScreenState::Starting;
        cx.emit(ScreenEvent::State);
        let to_px = |p: Pixels| (f32::from(p) * self.scale).round().max(64.) as u32;
        let screen = Screen {
            display: stream::pick_display(),
            width: to_px(area.width),
            height: to_px(area.height),
            fps: 15,
            scale: self.scale,
        };
        self.baseline = Some(area);
        let script = stream::session_script(&self.program, screen);
        let session = self.session.clone();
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
                        this.state = ScreenState::Failed(e.to_string());
                        cx.emit(ScreenEvent::State);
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
            let mut frames = stream::Frames::default();
            let mut metas = stream::MetaLines::default();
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
                            let Some(image) = decoded else { continue };
                            shown = true;
                            let alive = this.update(cx, |this, cx| {
                                if let Some(old) = this.frame.replace(image) {
                                    this.old.push(old);
                                }
                                if this.state != ScreenState::Running {
                                    this.state = ScreenState::Running;
                                    cx.emit(ScreenEvent::State);
                                }
                                cx.notify();
                            });
                            if alive.is_err() {
                                return;
                            }
                        }
                    }
                    ProcessEvent::Stderr(b) => {
                        let (found, other) = metas.push(&b);
                        if errors.len() < 2000 {
                            errors.push_str(&other);
                        }
                        if found.is_empty() {
                            continue;
                        }
                        let alive = this.update(cx, |this, cx| {
                            for m in found {
                                this.on_meta(m, &mut errors, cx);
                            }
                        });
                        if alive.is_err() {
                            return;
                        }
                    }
                    ProcessEvent::Exited(_) | ProcessEvent::Closed => break,
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.proc = None;
                // What it printed matters only if it never showed anything.
                this.state = if !shown && !errors.trim().is_empty() {
                    ScreenState::Failed(errors.trim().to_string())
                } else {
                    ScreenState::Ended
                };
                cx.emit(ScreenEvent::State);
                cx.notify();
            });
        })
        .detach();
    }

    fn on_meta(&mut self, m: Meta, errors: &mut String, cx: &mut Context<Self>) {
        match m {
            Meta::Size(w, h) => {
                self.size = Some((w, h));
                let points = gpui::size(px(w as f32 / self.scale), px(h as f32 / self.scale));
                if !self.follow {
                    // Until the person resizes the window, the program picks
                    // its size: fit the window to it, and treat whatever size
                    // that gives as the starting point.
                    self.baseline = None;
                    self.settle_until = Some(Instant::now() + Duration::from_millis(700));
                    cx.emit(ScreenEvent::Fit(points));
                } else if self.follow {
                    self.baseline = Some(points);
                }
                cx.notify();
            }
            Meta::Title(t) => cx.emit(ScreenEvent::Title(t)),
            Meta::Url(u) => cx.emit(ScreenEvent::Url(u)),
            Meta::Progress(p) => cx.emit(ScreenEvent::Progress(p)),
            Meta::Download(_) => cx.emit(ScreenEvent::Download),
            Meta::Error(e) => {
                errors.push_str(&e);
                errors.push('\n');
            }
        }
    }

    /// Called on every draw: starts the program once the size is known, and
    /// asks it to follow when the person resizes the window.
    fn track_area(&mut self, cx: &mut Context<Self>) {
        let Some(area) = self.area.get().map(|b| b.size) else {
            return;
        };
        if self.state == ScreenState::Waiting {
            let this = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = this.update(cx, |this, cx| {
                    if this.state == ScreenState::Waiting {
                        this.start(area, cx);
                    }
                });
            });
            return;
        }
        if self.proc.is_none() || self.size.is_none() {
            return;
        }
        if let Some(t) = self.settle_until {
            // Let the window finish fitting, then take its size as it is.
            if Instant::now() >= t {
                self.settle_until = None;
                self.baseline = Some(area);
            }
            return;
        }
        let Some(base) = self.baseline else {
            self.baseline = Some(area);
            return;
        };
        let moved = (f32::from(area.width - base.width)).abs() > 2.
            || (f32::from(area.height - base.height)).abs() > 2.;
        if !moved {
            return;
        }
        self.follow = true;
        self.baseline = Some(area);
        let scale = self.scale;
        self.resize = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(200))
                .await;
            let _ = this.update(cx, |this, _| {
                this.send(Input::Resize {
                    width: (f32::from(area.width) * scale).round() as u32,
                    height: (f32::from(area.height) * scale).round() as u32,
                });
            });
        }));
    }

    /// Where the picture's top left sits in this view: centred when the
    /// program is smaller than the window, as a fixed-size game is.
    fn offset(&self, area: Size<Pixels>) -> (f32, f32) {
        let Some((w, h)) = self.size else {
            return (0., 0.);
        };
        let (w, h) = (w as f32 / self.scale, h as f32 / self.scale);
        (
            ((f32::from(area.width) - w) / 2.).max(0.).floor(),
            ((f32::from(area.height) - h) / 2.).max(0.).floor(),
        )
    }

    /// The program's pixel under the mouse, if it's over the picture.
    fn to_screen(&self, pos: gpui::Point<Pixels>) -> Option<(u32, u32)> {
        let b = self.area.get()?;
        let (w, h) = self.size?;
        let (ox, oy) = self.offset(b.size);
        let x = (f32::from(pos.x - b.origin.x) - ox) * self.scale;
        let y = (f32::from(pos.y - b.origin.y) - oy) * self.scale;
        (x >= 0. && y >= 0. && x < w as f32 && y < h as f32).then_some((x as u32, y as u32))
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
        // Enough for hover effects and drags without flooding the link.
        let gap = if self.held.is_some() { 25 } else { 60 };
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

    /// Types this computer's clipboard text into the program.
    fn paste(&mut self, cx: &mut Context<Self>) -> bool {
        if self.proc.is_none() {
            return false;
        }
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else {
            return false;
        };
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                self.send(Input::Key("Return".into()));
            }
            let line = line.trim_end_matches('\r');
            if !line.is_empty() {
                self.send(Input::Type(line.to_string()));
            }
        }
        true
    }

    fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.proc.is_none() {
            return;
        }
        let k = &e.keystroke;
        let m = k.modifiers;
        // Paste from this computer's clipboard, typed into the program.
        if (m.control || m.platform) && !m.alt && k.key == "v" && self.paste(cx) {
            cx.stop_propagation();
            return;
        }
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
        if let Some(name) = stream::key_name(&k.key) {
            let mut parts = Vec::new();
            // On a Mac, Command does what Control does on the server.
            if m.control || m.platform {
                parts.push("ctrl");
            }
            if m.alt {
                parts.push("alt");
            }
            if m.shift {
                parts.push("shift");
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

impl Focusable for RemoteScreen {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Drop for RemoteScreen {
    fn drop(&mut self) {
        // Closing stdin ends the program and its screen on the server.
        if let Some(p) = self.proc.take() {
            p.close();
        }
    }
}

impl Render for RemoteScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for old in self.old.drain(..) {
            let _ = window.drop_image(old);
        }
        let scale = window.scale_factor();
        if (scale - self.scale).abs() > 0.01 && self.proc.is_none() {
            self.scale = scale;
        }
        self.track_area(cx);
        if self.state == ScreenState::Waiting && self.area.get().is_none() {
            // The size is known after this frame is drawn.
            window.request_animation_frame();
        }
        let t = theme(cx).clone();
        let area = self.area.clone();
        let (ox, oy) = self
            .area
            .get()
            .map(|b| self.offset(b.size))
            .unwrap_or_default();
        let picture = match (&self.frame, self.size) {
            (Some(f), Some((w, h))) if self.proc.is_some() || self.state == ScreenState::Ended => {
                Some((f.clone(), w as f32 / self.scale, h as f32 / self.scale))
            }
            _ => None,
        };
        div()
            .id("remote-screen")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &crate::text_input::Paste, _, cx| {
                this.paste(cx);
            }))
            .size_full()
            .relative()
            .overflow_hidden()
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
            .child(
                gpui::canvas(
                    move |b, _, _| {
                        area.set(Some(b));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .when_some(picture, |d, (f, w, h)| {
                // Drawn at its real size from the top left, never stretched.
                d.child(img(f).absolute().top(px(oy)).left(px(ox)).w(px(w)).h(px(h)))
            })
    }
}
