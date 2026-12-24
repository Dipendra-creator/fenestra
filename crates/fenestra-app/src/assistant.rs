//! The assistant: a heads-up panel on the right of the desktop that runs
//! Claude Code on the server. You talk; it works on the server itself, and
//! asks before every step that needs your permission.
//!
//! Its name is the person's to choose in Settings (Atlas until then).

use std::collections::HashMap;
use std::f32::consts::TAU;
use std::time::Duration;

use fenestra_core::claude_code::{self, CcEvent, CcSession, Installed, StartOptions};
use gpui::{
    canvas, div, point, prelude::*, px, Animation, AnimationExt, AnyWindowHandle, App, Bounds,
    Context, Entity, FocusHandle, Focusable, FontWeight, PathBuilder, Pixels, ScrollHandle,
    SharedString, Window,
};
use serde_json::Value;

use crate::chat::{self, AskState, ChatItem, Palette, ToolState};
use crate::desktop::{AppCtx, Launch};
use crate::secrets;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::AppSettings;
use crate::ui::{glyph, io};

pub const WIDTH: f32 = 440.;

#[derive(Clone, PartialEq)]
enum Setup {
    Checking,
    Missing,
    Installing,
    Ready(Installed),
    Failed(String),
}

enum Live {
    Off,
    Starting,
    On(Box<CcSession>),
}

pub struct Assistant {
    ctx: AppCtx,
    setup: Setup,
    live: Live,
    session_id: Option<String>,
    items: Vec<ChatItem>,
    asks: HashMap<usize, (String, Value)>,
    next_key: usize,
    busy: bool,
    status: SharedString,
    cost: f64,
    use_key: bool,
    input: Entity<TextInput>,
    scroll: ScrollHandle,
    window: AnyWindowHandle,
    focus: FocusHandle,
    pending: Option<String>,
    _subs: Vec<gpui::Subscription>,
}

pub enum AssistantEvent {
    Close,
}

impl gpui::EventEmitter<AssistantEvent> for Assistant {}

impl Assistant {
    pub fn new(ctx: AppCtx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input =
            cx.new(|cx| TextInput::new(cx).placeholder("Tell me what to do on the server…"));
        let subs = vec![cx.subscribe(&input, |this, _, ev, cx| {
            if let InputEvent::Submit = ev {
                this.send(cx);
            }
        })];
        let mut this = Self {
            ctx,
            setup: Setup::Checking,
            live: Live::Off,
            session_id: None,
            items: Vec::new(),
            asks: HashMap::new(),
            next_key: 1,
            busy: false,
            status: "Getting ready".into(),
            cost: 0.,
            use_key: false,
            input,
            scroll: ScrollHandle::new(),
            window: window.window_handle(),
            focus: cx.focus_handle(),
            pending: None,
            _subs: subs,
        };
        this.check(cx);
        this
    }

    pub fn name(cx: &App) -> String {
        let n = cx.global::<AppSettings>().assistant_name.trim().to_string();
        if n.is_empty() {
            "Atlas".into()
        } else {
            n
        }
    }

    pub fn input(&self) -> Entity<TextInput> {
        self.input.clone()
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        self.setup = Setup::Checking;
        let session = self.ctx.server.session.clone();
        let fut = io(cx, async move { claude_code::detect(&session).await });
        cx.spawn(async move |this, cx| {
            let res = fut.await;
            let _ = this.update(cx, |a, cx| {
                a.setup = match res {
                    Ok(Ok(Some(i))) => {
                        a.status = "Ready".into();
                        Setup::Ready(i)
                    }
                    Ok(Ok(None)) => Setup::Missing,
                    Ok(Err(e)) | Err(e) => Setup::Failed(e.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn install(&mut self, cx: &mut Context<Self>) {
        self.setup = Setup::Installing;
        let session = self.ctx.server.session.clone();
        let fut = io(cx, async move { claude_code::install(&session).await });
        cx.spawn(async move |this, cx| {
            let res = fut.await;
            let _ = this.update(cx, |a, cx| match res {
                Ok(Ok(())) => a.check(cx),
                Ok(Err(e)) | Err(e) => {
                    a.setup = Setup::Failed(format!("The installer stopped: {e}"));
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Opens Terminal running Claude Code, where the person signs in once.
    fn sign_in(&mut self, cx: &mut Context<Self>) {
        let Setup::Ready(i) = &self.setup else { return };
        let cmd = fenestra_core::quote::sh_quote(&i.path);
        let ctx = self.ctx.clone();
        let _ = self.window.update(cx, |_, window, cx| {
            ctx.open(
                Launch::Terminal {
                    dir: None,
                    command: Some(cmd),
                },
                window,
                cx,
            )
        });
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let Setup::Ready(inst) = self.setup.clone() else {
            return;
        };
        if !matches!(self.live, Live::Off) {
            return;
        }
        self.live = Live::Starting;
        self.status = "Starting Claude Code".into();
        let dir = cx
            .global::<AppSettings>()
            .assistant_dir
            .clone()
            .filter(|d| d.starts_with('/'))
            .unwrap_or_else(|| self.ctx.server.home.clone());
        let name = Self::name(cx);
        let opts = StartOptions {
            dir,
            resume: self.session_id.clone(),
            model: None,
            api_key: if self.use_key { secrets::api_key() } else { None },
            append_system: Some(format!(
                "You are {name}, the assistant inside Fenestra, a desktop app that shows this Ubuntu server as a \
                 Windows 11-style desktop. The person talks to you from that desktop. Keep replies short and plain, \
                 in the person's language. You run on the server itself as the signed-in user."
            )),
        };
        let session = self.ctx.server.session.clone();
        let fut = io(cx, async move {
            CcSession::start(&session, &inst.path, &opts).await
        });
        cx.spawn(async move |this, cx| {
            let res = fut.await;
            let rx = this.update(cx, |a, cx| match res {
                Ok(Ok((cc, rx))) => {
                    a.live = Live::On(Box::new(cc));
                    a.status = "Ready".into();
                    if let Some(text) = a.pending.take() {
                        a.say(text, cx);
                    }
                    cx.notify();
                    Some(rx)
                }
                Ok(Err(e)) | Err(e) => {
                    a.live = Live::Off;
                    a.items.push(ChatItem::Note {
                        error: true,
                        text: format!("Couldn't start Claude Code: {e}"),
                    });
                    a.busy = false;
                    cx.notify();
                    None
                }
            });
            let Ok(Some(mut rx)) = rx else { return };
            while let Some(ev) = rx.recv().await {
                if this.update(cx, |a, cx| a.on_event(ev, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().trim().to_string();
        if text.is_empty() || self.busy {
            return;
        }
        self.input.update(cx, |i, cx| i.set_text("", cx));
        self.items.push(ChatItem::User(text.clone()));
        self.busy = true;
        self.status = "Thinking".into();
        match &mut self.live {
            Live::On(_) => self.say(text, cx),
            Live::Starting => self.pending = Some(text),
            Live::Off => {
                self.pending = Some(text);
                self.start(cx);
            }
        }
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    fn say(&mut self, text: String, cx: &mut Context<Self>) {
        if let Live::On(cc) = &mut self.live {
            if !cc.say(&text) {
                self.live = Live::Off;
                self.pending = Some(text);
                self.start(cx);
            }
        }
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if let Live::On(cc) = &mut self.live {
            cc.interrupt();
        }
        for (_, (rid, input)) in self.asks.drain() {
            if let Live::On(cc) = &mut self.live {
                cc.answer(&rid, false, &input);
            }
        }
        self.status = "Stopping".into();
        cx.notify();
    }

    fn new_chat(&mut self, cx: &mut Context<Self>) {
        if let Live::On(cc) = &self.live {
            cc.close();
        }
        self.live = Live::Off;
        self.session_id = None;
        self.items.clear();
        self.asks.clear();
        self.busy = false;
        self.cost = 0.;
        self.status = "Ready".into();
        cx.notify();
    }

    fn on_event(&mut self, ev: CcEvent, cx: &mut Context<Self>) {
        match ev {
            CcEvent::Started { session_id, .. } => {
                if !session_id.is_empty() {
                    self.session_id = Some(session_id);
                }
            }
            CcEvent::Text(t) => {
                if matches!(self.items.last(), Some(ChatItem::Reply(_))) {
                    ChatItem::push_text(&mut self.items, "\n\n");
                }
                ChatItem::push_text(&mut self.items, &t);
                self.status = "Thinking".into();
            }
            CcEvent::ToolUse { id, title, name } => {
                self.status = format!("Working: {name}").into();
                self.items.push(ChatItem::Tool {
                    id,
                    title,
                    state: ToolState::Running,
                    output: String::new(),
                    open: false,
                });
            }
            CcEvent::ToolResult { id, ok, output } => {
                ChatItem::finish_tool(&mut self.items, &id, ok, output)
            }
            CcEvent::Permission {
                request_id,
                title,
                detail,
                input,
                ..
            } => {
                let key = self.next_key;
                self.next_key += 1;
                self.asks.insert(key, (request_id, input));
                self.status = "Waiting for you".into();
                self.items.push(ChatItem::Ask {
                    key,
                    title,
                    detail,
                    state: AskState::Waiting,
                });
            }
            CcEvent::Finished {
                ok,
                text,
                cost_usd,
                session_id,
            } => {
                self.busy = false;
                self.status = "Ready".into();
                if !session_id.is_empty() {
                    self.session_id = Some(session_id);
                }
                if let Some(c) = cost_usd {
                    self.cost += c;
                }
                if !ok {
                    self.items.push(ChatItem::Note {
                        error: true,
                        text: if text.is_empty() {
                            "That didn't finish.".into()
                        } else {
                            text
                        },
                    });
                }
                for it in &mut self.items {
                    if let ChatItem::Tool { state, .. } = it {
                        if *state == ToolState::Running {
                            *state = ToolState::Done;
                        }
                    }
                }
            }
            CcEvent::Log(l) => {
                let low = l.to_lowercase();
                if low.contains("login")
                    || low.contains("api key")
                    || low.contains("authenticat")
                    || low.contains("error")
                {
                    self.items.push(ChatItem::Note {
                        error: true,
                        text: l,
                    });
                }
            }
            CcEvent::Exited(_) => {
                self.live = Live::Off;
                if self.busy {
                    self.busy = false;
                    self.items.push(ChatItem::Note {
                        error: true,
                        text: "Claude Code stopped. If it isn't signed in yet, use Sign in below, then try again.".into(),
                    });
                }
                self.status = "Ready".into();
            }
        }
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    fn answer(&mut self, key: usize, allow: bool, cx: &mut Context<Self>) {
        if let Some((rid, input)) = self.asks.remove(&key) {
            if let Live::On(cc) = &mut self.live {
                cc.answer(&rid, allow, &input);
            }
        }
        for it in &mut self.items {
            if let ChatItem::Ask { key: k, state, .. } = it {
                if *k == key {
                    *state = if allow {
                        AskState::Allowed
                    } else {
                        AskState::Denied
                    };
                }
            }
        }
        self.status = if allow {
            "Working".into()
        } else {
            "Thinking".into()
        };
        cx.notify();
    }

    fn toggle(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some(ChatItem::Tool { open, .. }) = self.items.get_mut(i) {
            *open = !*open;
            cx.notify();
        }
    }
}

/// The animated rings at the top of the panel.
fn rings(active: bool) -> impl IntoElement {
    let speed = if active { 2600 } else { 9000 };
    div().size(px(76.)).flex_none().child(
        canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window, _| {
                let c = bounds.center();
                let t = (std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0)
                    % speed as u128) as f32
                    / speed as f32;
                let arc =
                    |r: f32, start: f32, sweep: f32, w: f32, color: u32, window: &mut Window| {
                        let mut b = PathBuilder::stroke(px(w));
                        let steps = 28;
                        for s in 0..=steps {
                            let a = start + sweep * s as f32 / steps as f32;
                            let pt = point(c.x + px(r * a.cos()), c.y + px(r * a.sin()));
                            if s == 0 {
                                b.move_to(pt);
                            } else {
                                b.line_to(pt);
                            }
                        }
                        if let Ok(p) = b.build() {
                            window.paint_path(p, gpui::rgba(color));
                        }
                    };
                for k in 0..3 {
                    let a = t * TAU + k as f32 * TAU / 3.;
                    arc(34., a, TAU / 4.5, 2.5, 0x38d9f5cc, window);
                }
                for k in 0..4 {
                    let a = -t * TAU * 1.6 + k as f32 * TAU / 4.;
                    arc(25., a, TAU / 7., 3.5, 0x7ff3ffee, window);
                }
                arc(16., 0., TAU, 1.5, 0x38d9f566, window);
                window.request_animation_frame();
            },
        )
        .size_full(),
    )
}

impl Focusable for Assistant {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Assistant {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::hud();
        let mono = crate::text_input::mono_font_family();
        let name = Self::name(cx);
        let hover = gpui::rgba(0x38d9f522);
        let small_btn = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .h(px(28.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .border_1()
                .border_color(p.card_border)
                .text_size(px(12.))
                .text_color(p.text)
                .hover(move |s| s.bg(hover))
                .cursor_pointer()
                .child(label)
        };
        let primary_btn = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .h(px(32.))
                .px(px(16.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .bg(p.accent)
                .text_color(gpui::rgb(0x041016))
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .child(label)
        };

        let header = div()
            .px(px(18.))
            .pt(px(18.))
            .pb(px(12.))
            .flex()
            .items_center()
            .gap(px(14.))
            .child(rings(self.busy))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(22.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.text)
                            .child(name.to_uppercase()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(12.))
                            .text_color(p.muted)
                            .child(div().size(px(7.)).rounded_full().bg(if self.busy {
                                p.accent
                            } else {
                                p.success
                            }))
                            .child(self.status.clone())
                            .when(self.cost > 0., |d| {
                                d.child(format!("· ${:.2} so far", self.cost))
                            }),
                    ),
            )
            .child(
                div()
                    .id("hud-close")
                    .size(px(30.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .hover(move |s| s.bg(hover))
                    .child(glyph("close", 14., p.text))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(AssistantEvent::Close))),
            );

        let body: gpui::AnyElement = match &self.setup {
            Setup::Checking => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .child(chat::thinking_dots(p.accent))
                .into_any_element(),
            Setup::Missing | Setup::Installing | Setup::Failed(_) => {
                let installing = self.setup == Setup::Installing;
                let failed = match &self.setup {
                    Setup::Failed(e) => Some(e.clone()),
                    _ => None,
                };
                div()
                    .flex_1()
                    .p(px(22.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(format!("{name} runs on Claude Code")))
                    .child(div().text_size(px(13.)).text_color(p.muted).child(
                        "Claude Code isn't on this server yet. Fenestra can install it with Anthropic's installer, for your user only (no sudo). Then sign in once with your Claude account, or use an API key.",
                    ))
                    .when_some(failed, |d, e| d.child(div().text_size(px(12.)).text_color(p.danger).child(e)))
                    .child(if installing {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .text_size(px(13.))
                            .text_color(p.text)
                            .child(chat::thinking_dots(p.accent))
                            .child("Installing Claude Code…")
                            .into_any_element()
                    } else {
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(
                                primary_btn("hud-install", "Install Claude Code")
                                    .on_click(cx.listener(|this, _, _, cx| this.install(cx))),
                            )
                            .child(small_btn("hud-recheck", "Check again").on_click(cx.listener(|this, _, _, cx| this.check(cx))))
                            .into_any_element()
                    })
                    .into_any_element()
            }
            Setup::Ready(inst) => {
                let empty = self.items.is_empty();
                let has_key = secrets::api_key().is_some();
                let use_key = self.use_key;
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .when(empty, |d| {
                        d.child(
                            div()
                                .px(px(22.))
                                .py(px(10.))
                                .flex()
                                .flex_col()
                                .gap(px(10.))
                                .child(div().text_size(px(15.)).text_color(p.text).child(format!(
                                    "Hi. I'm {name}. I work right on {} through Claude Code.",
                                    self.ctx.server.info.hostname
                                )))
                                .child(div().text_size(px(12.)).text_color(p.muted).child(format!(
                                    "Claude Code {} · I ask before every change.",
                                    inst.version
                                )))
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap(px(6.))
                                        .child(
                                            small_btn("hud-signin", "Sign in to Claude Code")
                                                .on_click(
                                                    cx.listener(|this, _, _, cx| this.sign_in(cx)),
                                                ),
                                        )
                                        .when(has_key, |d| {
                                            d.child(
                                                small_btn(
                                                    "hud-usekey",
                                                    if use_key {
                                                        "Using your API key ✓"
                                                    } else {
                                                        "Use your API key"
                                                    },
                                                )
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.use_key = !this.use_key;
                                                    if let Live::On(cc) = &this.live {
                                                        cc.close();
                                                    }
                                                    this.live = Live::Off;
                                                    cx.notify();
                                                })),
                                            )
                                        }),
                                )
                                .when(use_key, |d| {
                                    d.child(div().text_size(px(12.)).text_color(p.muted).child(
                                        "Claude Code on the server gets your API key in memory for this chat. It isn't written to the server's disk.",
                                    ))
                                }),
                        )
                    })
                    .child(
                        div()
                            .id("hud-scroll")
                            .flex_1()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .px(px(18.))
                            .py(px(8.))
                            .child(chat::transcript(
                                &self.items,
                                p,
                                mono,
                                cx,
                                Self::answer,
                                Self::toggle,
                            ))
                            .when(self.busy, |d| {
                                d.child(div().pt(px(10.)).child(chat::thinking_dots(p.accent)))
                            }),
                    )
                    .into_any_element()
            }
        };

        let ready = matches!(self.setup, Setup::Ready(_));
        let composer = div()
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .border_t_1()
            .border_color(p.card_border)
            .child(
                div()
                    .px(px(10.))
                    .min_h(px(36.))
                    .flex()
                    .items_center()
                    .rounded(px(18.))
                    .bg(gpui::rgba(0x02080ccc))
                    .border_1()
                    .border_color(p.card_border)
                    .text_color(p.text)
                    .child(div().flex_1().child(self.input.clone())),
            )
            .child(
                div()
                    .flex()
                    .gap(px(6.))
                    .child(
                        small_btn("hud-new", "New chat")
                            .on_click(cx.listener(|this, _, _, cx| this.new_chat(cx))),
                    )
                    .when(self.busy, |d| {
                        d.child(
                            small_btn("hud-stop", "Stop")
                                .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        primary_btn("hud-send", "Send")
                            .when(self.busy, |d| d.opacity(0.5))
                            .on_click(cx.listener(|this, _, _, cx| this.send(cx))),
                    ),
            );
        let _ = window;
        div()
            .id("assistant")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(gpui::rgba(0x050d14f2))
            .border_l_1()
            .border_color(gpui::rgba(0x38d9f566))
            .text_color(p.text)
            .child(header)
            .child(div().mx(px(18.)).h(px(1.)).bg(gpui::linear_gradient(
                90.,
                gpui::linear_color_stop(gpui::rgba(0x38d9f500), 0.),
                gpui::linear_color_stop(gpui::rgba(0x38d9f5cc), 0.5),
            )))
            .child(body)
            .when(ready, |d| d.child(composer))
            .with_animation(
                "hud-in",
                Animation::new(Duration::from_millis(220)).with_easing(gpui::ease_out_quint()),
                |el, d| el.opacity(d),
            )
    }
}
