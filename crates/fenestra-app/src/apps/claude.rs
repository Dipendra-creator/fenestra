//! The Claude app: chat with Claude about your server, and let it act on the
//! server and the desktop. Talks to the Anthropic API with the person's own
//! API key; every change waits for their Allow.

use std::collections::HashMap;
use std::sync::Arc;

use fenestra_core::ai::{self, oneshot, Agent, AgentEvent};
use gpui::{
    div, prelude::*, px, AnyWindowHandle, App, Context, Entity, FocusHandle, Focusable, FontWeight,
    ScrollHandle, SharedString, Window,
};

use crate::chat::{self, AskState, ChatItem, Palette, ToolState};
use crate::desktop::{AppCtx, Launch};
use crate::secrets;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::Theme;
use crate::ui::{self, accent_button, button, glyph, icon, theme};

type Shared = Arc<ai::AsyncMutex<Agent>>;

pub struct ClaudeApp {
    ctx: AppCtx,
    agent: Option<Shared>,
    model: String,
    items: Vec<ChatItem>,
    busy: bool,
    input: Entity<TextInput>,
    key_input: Entity<TextInput>,
    remember: bool,
    key_note: Option<String>,
    asks: HashMap<usize, oneshot::Sender<bool>>,
    next_key: usize,
    scroll: ScrollHandle,
    window: AnyWindowHandle,
    focus: FocusHandle,
    _subs: Vec<gpui::Subscription>,
}

const SUGGESTIONS: [&str; 4] = [
    "How is my server doing?",
    "What's using the most memory?",
    "Show me the last errors in the system log",
    "Find big files in my home folder",
];

impl ClaudeApp {
    pub fn new(ctx: AppCtx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new(cx).placeholder("Ask Claude about your server…"));
        let key_input = cx.new(|cx| TextInput::new(cx).placeholder("sk-ant-…").password());
        let subs = vec![
            cx.subscribe(&input, |this, _, ev, cx| {
                if let InputEvent::Submit = ev {
                    this.send(cx);
                }
            }),
            cx.subscribe(&key_input, |this, _, ev, cx| {
                if let InputEvent::Submit = ev {
                    this.save_key(cx);
                }
            }),
        ];
        let focus = cx.focus_handle();
        let model = cx
            .global::<crate::theme::AppSettings>()
            .claude_model
            .clone()
            .unwrap_or_else(|| ai::DEFAULT_MODEL.to_string());
        let mut this = Self {
            ctx,
            agent: None,
            model,
            items: Vec::new(),
            busy: false,
            input,
            key_input,
            remember: true,
            key_note: None,
            asks: HashMap::new(),
            next_key: 1,
            scroll: ScrollHandle::new(),
            window: window.window_handle(),
            focus,
            _subs: subs,
        };
        if let Some(k) = secrets::api_key() {
            this.make_agent(&k);
        }
        if this.agent.is_some() {
            this.input.focus_handle(cx).focus(window);
        } else {
            this.key_input.focus_handle(cx).focus(window);
        }
        this
    }

    fn make_agent(&mut self, key: &str) {
        match Agent::new(key, &self.model, &self.ctx.server) {
            Ok(a) => self.agent = Some(Arc::new(ai::AsyncMutex::new(a))),
            Err(e) => self.key_note = Some(e.to_string()),
        }
    }

    fn save_key(&mut self, cx: &mut Context<Self>) {
        let key = self.key_input.read(cx).text().trim().to_string();
        if !key.starts_with("sk-ant-") || key.len() < 20 {
            self.key_note =
                Some("That doesn't look like an Anthropic API key. It starts with sk-ant-.".into());
            cx.notify();
            return;
        }
        let saved = secrets::set_api_key(&key, self.remember);
        self.key_note = if self.remember && !saved {
            Some("This computer's secret store couldn't keep the key, so Fenestra will ask again next time.".into())
        } else {
            None
        };
        self.key_input.update(cx, |i, cx| i.set_text("", cx));
        self.make_agent(&key);
        let input = self.input.clone();
        let _ = self
            .window
            .update(cx, |_, window, cx| input.focus_handle(cx).focus(window));
        cx.notify();
    }

    fn forget_key(&mut self, cx: &mut Context<Self>) {
        secrets::forget_api_key();
        self.agent = None;
        self.items.clear();
        cx.notify();
    }

    fn new_chat(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.items.clear();
        if let Some(a) = &self.agent {
            let a = a.clone();
            let fut = ui::io(cx, async move { a.lock().await.clear() });
            cx.background_spawn(fut).detach();
        }
        cx.notify();
    }

    fn cycle_model(&mut self, cx: &mut Context<Self>) {
        let i = ai::MODELS
            .iter()
            .position(|(id, _)| *id == self.model)
            .unwrap_or(0);
        self.model = ai::MODELS[(i + 1) % ai::MODELS.len()].0.to_string();
        let m = self.model.clone();
        crate::app::update_settings(cx, |s| s.claude_model = Some(m.clone()));
        if let Some(a) = &self.agent {
            let (a, m) = (a.clone(), self.model.clone());
            let fut = ui::io(cx, async move { a.lock().await.set_model(&m) });
            cx.background_spawn(fut).detach();
        }
        cx.notify();
    }

    fn ask(&mut self, text: String, cx: &mut Context<Self>) {
        self.input.update(cx, |i, cx| i.set_text(text, cx));
        self.send(cx);
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().trim().to_string();
        if text.is_empty() || self.busy {
            return;
        }
        let Some(agent) = self.agent.clone() else {
            return;
        };
        self.input.update(cx, |i, cx| i.set_text("", cx));
        self.items.push(ChatItem::User(text.clone()));
        self.busy = true;
        let (tx, mut rx) = ai::mpsc::unbounded_channel();
        let server = self.ctx.server.clone();
        let fut = ui::io(cx, async move {
            agent.lock().await.turn(&server, text, &tx).await;
        });
        cx.background_spawn(fut).detach();
        cx.spawn(async move |this, cx| {
            while let Some(ev) = rx.recv().await {
                let done = matches!(ev, AgentEvent::Done | AgentEvent::Failed(_));
                if this.update(cx, |a, cx| a.on_event(ev, cx)).is_err() {
                    break;
                }
                if done {
                    break;
                }
            }
            let _ = this.update(cx, |a, cx| {
                a.busy = false;
                cx.notify();
            });
        })
        .detach();
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    fn on_event(&mut self, ev: AgentEvent, cx: &mut Context<Self>) {
        match ev {
            AgentEvent::Text(t) => ChatItem::push_text(&mut self.items, &t),
            AgentEvent::ToolStarted { id, title } => self.items.push(ChatItem::Tool {
                id,
                title,
                state: ToolState::Running,
                output: String::new(),
                open: false,
            }),
            AgentEvent::ToolFinished { id, ok, output } => {
                ChatItem::finish_tool(&mut self.items, &id, ok, output)
            }
            AgentEvent::Approve {
                title,
                detail,
                reply,
                ..
            } => {
                let key = self.next_key;
                self.next_key += 1;
                self.asks.insert(key, reply);
                self.items.push(ChatItem::Ask {
                    key,
                    title,
                    detail,
                    state: AskState::Waiting,
                });
            }
            AgentEvent::NeedSudo { reason, reply } => {
                let rx = self.ctx.elevate(reason, cx);
                cx.background_spawn(async move {
                    let _ = reply.send(rx.await.unwrap_or(false));
                })
                .detach();
            }
            AgentEvent::OpenApp { app, path } => {
                let launch = match app.as_str() {
                    "explorer" => Launch::Explorer(path),
                    "notepad" => Launch::Notepad(path),
                    "terminal" => Launch::Terminal {
                        dir: path,
                        command: None,
                    },
                    "taskmanager" => Launch::TaskManager(None),
                    "settings" => Launch::Settings(None),
                    "store" => Launch::Store,
                    _ => Launch::Explorer(path),
                };
                let ctx = self.ctx.clone();
                let _ = self
                    .window
                    .update(cx, |_, window, cx| ctx.open(launch, window, cx));
            }
            AgentEvent::Done => {}
            AgentEvent::Failed(msg) => self.items.push(ChatItem::Note {
                error: true,
                text: msg,
            }),
        }
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    fn answer(&mut self, key: usize, allow: bool, cx: &mut Context<Self>) {
        if let Some(tx) = self.asks.remove(&key) {
            let _ = tx.send(allow);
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
        cx.notify();
    }

    fn toggle(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some(ChatItem::Tool { open, .. }) = self.items.get_mut(i) {
            *open = !*open;
            cx.notify();
        }
    }

    fn render_setup(
        &self,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let remember = self.remember;
        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(520.))
                    .p(px(28.))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .rounded(px(10.))
                    .bg(t.card)
                    .border_1()
                    .border_color(t.stroke)
                    .child(icon("claude", 56.))
                    .child(div().text_size(px(22.)).font_weight(FontWeight::SEMIBOLD).child("Connect Claude"))
                    .child(
                        div().text_size(px(13.)).text_color(t.text_muted).child(
                            "The Claude app talks to Claude through the Anthropic API with your own API key. \
                             Create one in the Claude Console at platform.claude.com, then paste it here.",
                        ),
                    )
                    .child(ui::text_box(&self.key_input, window, cx))
                    .child(
                        div()
                            .id("remember-key")
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .cursor_pointer()
                            .child(ui::toggle(remember, t))
                            .child(div().text_size(px(13.)).child("Remember it in this computer's secret store"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.remember = !this.remember;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .items_start()
                            .text_size(px(12.))
                            .text_color(t.text_muted)
                            .child(glyph("shield", 14., t.text_muted))
                            .child(div().flex_1().min_w_0().child("The key stays on this computer, and the Claude app sends it only to Anthropic, never to your server. Every change Claude wants to make waits for your Allow.")),
                    )
                    .when_some(self.key_note.clone(), |d, n| {
                        d.child(div().text_size(px(13.)).text_color(t.warning).child(n))
                    })
                    .child(
                        div().flex().justify_end().child(
                            accent_button("save-key", "Connect", t)
                                .min_w(px(120.))
                                .on_click(cx.listener(|this, _, _, cx| this.save_key(cx))),
                        ),
                    ),
            )
    }
}

impl Focusable for ClaudeApp {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.agent.is_some() {
            self.input.focus_handle(cx)
        } else {
            self.key_input.focus_handle(cx)
        }
    }
}

impl Render for ClaudeApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let mono = crate::text_input::mono_font_family();
        let model_label = ai::MODELS
            .iter()
            .find(|(id, _)| *id == self.model)
            .map(|(_, l)| *l)
            .unwrap_or("Claude");
        let header = div()
            .h(px(52.))
            .px(px(16.))
            .flex()
            .items_center()
            .gap(px(10.))
            .border_b_1()
            .border_color(t.stroke)
            .child(icon("claude", 24.))
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Claude"),
            )
            .child(div().flex_1())
            .when(self.agent.is_some(), |d| {
                d.child(
                    button("model", SharedString::from(model_label.to_string()), &t)
                        .on_click(cx.listener(|this, _, _, cx| this.cycle_model(cx))),
                )
                .child(
                    button("new-chat", "New chat", &t)
                        .on_click(cx.listener(|this, _, _, cx| this.new_chat(cx))),
                )
                .child(
                    ui::icon_button("forget-key", "key", &t)
                        .on_click(cx.listener(|this, _, _, cx| this.forget_key(cx))),
                )
            });
        let body: gpui::AnyElement = if self.agent.is_none() {
            self.render_setup(&t, window, cx).into_any_element()
        } else if self.items.is_empty() {
            let hover = t.hover;
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(14.))
                .child(icon("claude", 64.))
                .child(
                    div()
                        .text_size(px(22.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!("What can I do on {}?", self.ctx.server.info.hostname)),
                )
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(t.text_muted)
                        .child("I can read files and logs, check health, run commands, edit files, manage services and open apps for you. You approve every change."),
                )
                .child(
                    div()
                        .pt(px(8.))
                        .flex()
                        .flex_wrap()
                        .justify_center()
                        .gap(px(8.))
                        .max_w(px(620.))
                        .children(SUGGESTIONS.iter().enumerate().map(|(i, s)| {
                            let s = s.to_string();
                            div()
                                .id(("suggest", i))
                                .px(px(14.))
                                .py(px(8.))
                                .rounded_full()
                                .bg(t.card)
                                .border_1()
                                .border_color(t.stroke)
                                .text_size(px(13.))
                                .hover(move |st| st.bg(hover))
                                .cursor_pointer()
                                .child(s.clone())
                                .on_click(cx.listener(move |this, _, _, cx| this.ask(s.clone(), cx)))
                        })),
                )
                .into_any_element()
        } else {
            let pal = Palette::window(&t);
            div()
                .id("chat-scroll")
                .flex_1()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .px(px(24.))
                .py(px(16.))
                .child(
                    div()
                        .max_w(px(820.))
                        .mx_auto()
                        .child(chat::transcript(
                            &self.items,
                            pal,
                            mono,
                            cx,
                            Self::answer,
                            Self::toggle,
                        ))
                        .when(self.busy, |d| {
                            d.child(div().pt(px(12.)).child(chat::thinking_dots(t.accent)))
                        }),
                )
                .into_any_element()
        };
        let composer = div()
            .p(px(14.))
            .border_t_1()
            .border_color(t.stroke)
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().flex_1().child(ui::text_box(&self.input, window, cx)))
            .child(
                accent_button("send", "", &t)
                    .w(px(40.))
                    .child(glyph("send", 16., t.on_accent))
                    .when(self.busy, |d| d.opacity(0.5))
                    .on_click(cx.listener(|this, _, _, cx| this.send(cx))),
            );
        div()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(t.layer)
            .child(header)
            .child(body)
            .when(self.agent.is_some(), |d| d.child(composer))
    }
}
