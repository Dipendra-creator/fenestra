//! The Claude app: chat with Claude about your server, and let it act on the
//! server and the desktop. It thinks through Claude Code on the server,
//! signed in there with the person's own Claude account, or through the
//! Anthropic API with their API key. Every change waits for their Allow.
//!
//! The look is calm and warm: chats down the side, a greeting and one big
//! message box when a chat is empty, and a centred conversation otherwise.

use std::collections::HashMap;
use std::sync::Arc;

use chrono::Timelike;
use fenestra_core::ai::{self, oneshot, Agent, AgentEvent, Brain, CodeAgent, Persona};
use gpui::{
    div, prelude::*, px, AnyWindowHandle, App, Context, Entity, FocusHandle, Focusable, FontWeight,
    Rgba, ScrollHandle, Window,
};

use crate::chat::{self, serif, AskState, ChatItem, Palette, ToolState};
use crate::code_login::{self, CodeState, HasCode};
use crate::desktop::AppCtx;
use crate::secrets;
use crate::text_input::{InputEvent, TextInput};
use crate::ui::{self, glyph, icon, theme};

type Shared = Arc<ai::AsyncMutex<Brain>>;

struct Chat {
    id: usize,
    title: String,
    items: Vec<ChatItem>,
    agent: Option<Shared>,
    busy: bool,
}

/// Colours around the conversation, matching [`Palette::claude`].
#[derive(Clone, Copy)]
struct Look {
    bg: Rgba,
    side: Rgba,
    side_hover: Rgba,
    side_active: Rgba,
    composer: Rgba,
    border: Rgba,
    chip: Rgba,
}

impl Look {
    fn new(dark: bool) -> Self {
        if dark {
            Self {
                bg: gpui::rgb(0x262624),
                side: gpui::rgb(0x1f1e1d),
                side_hover: gpui::rgb(0x2a2927),
                side_active: gpui::rgb(0x30302e),
                composer: gpui::rgb(0x30302e),
                border: gpui::rgb(0x45443f),
                chip: gpui::rgb(0x2b2a27),
            }
        } else {
            Self {
                bg: gpui::rgb(0xfaf9f5),
                side: gpui::rgb(0xf3f1ea),
                side_hover: gpui::rgb(0xebe8de),
                side_active: gpui::rgb(0xe6e3d8),
                composer: gpui::rgb(0xffffff),
                border: gpui::rgb(0xdedbd0),
                chip: gpui::rgb(0xf3f1ea),
            }
        }
    }
}

pub struct ClaudeApp {
    ctx: AppCtx,
    model: String,
    chats: Vec<Chat>,
    current: usize,
    next_chat: usize,
    has_key: bool,
    code: CodeState,
    /// The chats list on the left, which the person can fold away.
    side_open: bool,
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

const SUGGESTIONS: [(&str, &str); 4] = [
    ("gauge", "How is my server doing?"),
    ("memory", "What's using the most memory?"),
    ("warning", "Show me the last errors in the system log"),
    ("search", "Find big files in my home folder"),
];

impl ClaudeApp {
    pub fn new(ctx: AppCtx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new(cx).placeholder("How can I help you today?"));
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
        let model = cx
            .global::<crate::theme::AppSettings>()
            .claude_model
            .clone()
            .unwrap_or_else(|| ai::DEFAULT_MODEL.to_string());
        let mut this = Self {
            ctx,
            model,
            chats: Vec::new(),
            current: 0,
            next_chat: 1,
            has_key: secrets::api_key().is_some(),
            code: CodeState::Checking,
            side_open: true,
            input,
            key_input,
            remember: true,
            key_note: None,
            asks: HashMap::new(),
            next_key: 1,
            scroll: ScrollHandle::new(),
            window: window.window_handle(),
            focus: cx.focus_handle(),
            _subs: subs,
        };
        this.new_chat(cx);
        let ctx = this.ctx.clone();
        code_login::watch(&ctx, cx);
        this
    }

    /// Whether there's something to think with: an API key, or Claude Code
    /// signed in on the server.
    fn ready(&self) -> bool {
        self.has_key || self.code.ready().is_some()
    }

    fn chat(&self) -> &Chat {
        &self.chats[self.current]
    }

    fn chat_mut(&mut self, id: usize) -> Option<&mut Chat> {
        self.chats.iter_mut().find(|c| c.id == id)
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
        self.has_key = true;
        for c in &mut self.chats {
            c.agent = None;
        }
        let input = self.input.clone();
        let _ = self
            .window
            .update(cx, |_, window, cx| input.focus_handle(cx).focus(window));
        cx.notify();
    }

    fn forget_key(&mut self, cx: &mut Context<Self>) {
        secrets::forget_api_key();
        self.has_key = false;
        for c in &mut self.chats {
            c.agent = None;
        }
        cx.notify();
    }

    fn new_chat(&mut self, cx: &mut Context<Self>) {
        // Reuse an empty chat instead of piling them up.
        if let Some(i) = self.chats.iter().position(|c| c.items.is_empty()) {
            self.current = i;
        } else {
            let id = self.next_chat;
            self.next_chat += 1;
            self.chats.insert(
                0,
                Chat {
                    id,
                    title: "New chat".into(),
                    items: Vec::new(),
                    agent: None,
                    busy: false,
                },
            );
            self.current = 0;
        }
        self.input.update(cx, |i, cx| i.set_text("", cx));
        cx.notify();
    }

    fn open_chat(&mut self, i: usize, cx: &mut Context<Self>) {
        if i < self.chats.len() {
            self.current = i;
            self.scroll.scroll_to_bottom();
            cx.notify();
        }
    }

    fn cycle_model(&mut self, cx: &mut Context<Self>) {
        let i = ai::MODELS
            .iter()
            .position(|(id, _)| *id == self.model)
            .unwrap_or(0);
        self.model = ai::MODELS[(i + 1) % ai::MODELS.len()].0.to_string();
        let m = self.model.clone();
        crate::app::update_settings(cx, |s| s.claude_model = Some(m.clone()));
        for c in &self.chats {
            if let Some(a) = &c.agent {
                let (a, m) = (a.clone(), self.model.clone());
                let fut = ui::io(cx, async move { a.lock().await.set_model(&m) });
                cx.background_spawn(fut).detach();
            }
        }
        cx.notify();
    }

    fn ask(&mut self, text: String, cx: &mut Context<Self>) {
        self.input.update(cx, |i, cx| i.set_text(text, cx));
        self.send(cx);
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().trim().to_string();
        if text.is_empty() || self.chat().busy || !self.ready() {
            return;
        }
        let code_path = self.code.ready().map(str::to_string);
        let has_key = self.has_key;
        let model = self.model.clone();
        let server = self.ctx.server.clone();
        let chat = &mut self.chats[self.current];
        let agent = match chat.agent.clone() {
            Some(a) => a,
            None => {
                let made = match (has_key, code_path) {
                    (true, _) | (false, None) => {
                        let key = secrets::api_key().unwrap_or_default();
                        Agent::new(&key, &model, &server).map(Brain::Api)
                    }
                    (false, Some(path)) => Ok(Brain::Code(CodeAgent::new(
                        &path,
                        &server,
                        Persona::Chat,
                        server.home.clone(),
                    ))),
                };
                match made {
                    Ok(a) => {
                        let a = Arc::new(ai::AsyncMutex::new(a));
                        chat.agent = Some(a.clone());
                        a
                    }
                    Err(e) => {
                        chat.items.push(ChatItem::Note {
                            error: true,
                            text: e.to_string(),
                        });
                        cx.notify();
                        return;
                    }
                }
            }
        };
        if chat.items.is_empty() {
            chat.title = title_from(&text);
        }
        chat.items.push(ChatItem::User(text.clone()));
        chat.busy = true;
        let chat_id = chat.id;
        self.input.update(cx, |i, cx| i.set_text("", cx));
        let (tx, mut rx) = ai::mpsc::unbounded_channel();
        let fut = ui::io(cx, async move {
            agent.lock().await.turn(&server, text, &tx).await;
        });
        cx.background_spawn(fut).detach();
        cx.spawn(async move |this, cx| {
            while let Some(ev) = rx.recv().await {
                let done = matches!(ev, AgentEvent::Done | AgentEvent::Failed(_));
                if this
                    .update(cx, |a, cx| a.on_event(chat_id, ev, cx))
                    .is_err()
                    || done
                {
                    break;
                }
            }
            let _ = this.update(cx, |a, cx| {
                if let Some(c) = a.chat_mut(chat_id) {
                    c.busy = false;
                }
                cx.notify();
            });
        })
        .detach();
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    fn on_event(&mut self, chat_id: usize, ev: AgentEvent, cx: &mut Context<Self>) {
        let ctx = self.ctx.clone();
        let window = self.window;
        let next_key = self.next_key;
        let Some(chat) = self.chats.iter_mut().find(|c| c.id == chat_id) else {
            return;
        };
        match ev {
            AgentEvent::Text(t) => ChatItem::push_text(&mut chat.items, &t),
            AgentEvent::ToolStarted { id, title } => chat.items.push(ChatItem::Tool {
                id,
                title,
                state: ToolState::Running,
                output: String::new(),
                open: false,
            }),
            AgentEvent::ToolFinished { id, ok, output } => {
                ChatItem::finish_tool(&mut chat.items, &id, ok, output)
            }
            AgentEvent::Approve {
                title,
                detail,
                reply,
                ..
            } => {
                chat.items.push(ChatItem::Ask {
                    key: next_key,
                    title,
                    detail,
                    state: AskState::Waiting,
                });
                self.next_key += 1;
                self.asks.insert(next_key, reply);
            }
            AgentEvent::NeedSudo { reason, reply } => {
                let rx = ctx.elevate(reason, cx);
                cx.background_spawn(async move {
                    let _ = reply.send(rx.await.unwrap_or(false));
                })
                .detach();
            }
            AgentEvent::Desktop { command, reply } => {
                let _ = window.update(cx, |_, window, cx| {
                    ctx.desktop_command(command, reply, window, cx)
                });
            }
            AgentEvent::Mood { .. } | AgentEvent::Done => {}
            AgentEvent::Failed(msg) => chat.items.push(ChatItem::Note {
                error: true,
                text: msg,
            }),
        }
        if self.chats.get(self.current).map(|c| c.id) == Some(chat_id) {
            self.scroll.scroll_to_bottom();
        }
        cx.notify();
    }

    fn answer(&mut self, key: usize, allow: bool, cx: &mut Context<Self>) {
        if let Some(tx) = self.asks.remove(&key) {
            let _ = tx.send(allow);
        }
        for c in &mut self.chats {
            for it in &mut c.items {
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
        }
        cx.notify();
    }

    fn toggle(&mut self, i: usize, cx: &mut Context<Self>) {
        let cur = self.current;
        if let Some(ChatItem::Tool { open, .. }) = self.chats[cur].items.get_mut(i) {
            *open = !*open;
            cx.notify();
        }
    }

    fn greeting(&self) -> String {
        let hour = chrono::Local::now().hour();
        let part = match hour {
            5..=11 => "Good morning",
            12..=16 => "Good afternoon",
            17..=21 => "Good evening",
            _ => "Up late",
        };
        let who = &self.ctx.server.info.user;
        if who == "root" {
            part.to_string()
        } else {
            format!("{part}, {who}")
        }
    }

    fn composer(&self, p: Palette, look: Look, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.chat().busy;
        let typed = !self.input.read(cx).text().trim().is_empty();
        let on_code = !self.has_key;
        let model_label = if on_code {
            "Claude Code".to_string()
        } else {
            ai::MODELS
                .iter()
                .find(|(id, _)| *id == self.model)
                .map(|(_, l)| l.split(" (").next().unwrap_or(l).replace("Claude ", ""))
                .unwrap_or_else(|| "Claude".into())
        };
        let hover = look.side_hover;
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(10.))
            .px(px(16.))
            .pt(px(14.))
            .pb(px(10.))
            .rounded(px(20.))
            .bg(look.composer)
            .border_1()
            .border_color(look.border)
            .shadow(vec![gpui::BoxShadow {
                color: gpui::hsla(0., 0., 0., 0.12),
                offset: gpui::point(px(0.), px(4.)),
                blur_radius: px(18.),
                spread_radius: px(0.),
            }])
            .child(
                div()
                    .min_h(px(28.))
                    .text_size(px(16.))
                    .text_color(p.text)
                    .child(self.input.clone()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .id("claude-new-inline")
                            .size(px(32.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(look.border)
                            .hover(move |s| s.bg(hover))
                            .cursor_pointer()
                            .child(glyph("plus", 15., p.muted))
                            .on_click(cx.listener(|this, _, _, cx| this.new_chat(cx))),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .id("claude-model")
                            .h(px(32.))
                            .px(px(10.))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .rounded(px(8.))
                            .text_size(px(13.))
                            .text_color(p.muted)
                            .hover(move |s| s.bg(hover))
                            .cursor_pointer()
                            .child(model_label)
                            .when(!on_code, |d| {
                                d.child(glyph("chevron-down", 12., p.muted))
                                    .on_click(cx.listener(|this, _, _, cx| this.cycle_model(cx)))
                            }),
                    )
                    .child(
                        div()
                            .id("claude-send")
                            .size(px(32.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .bg(p.accent)
                            .when(!typed || busy, |d| d.opacity(0.45))
                            .cursor_pointer()
                            .child(glyph("arrow-up", 16., gpui::rgb(0xffffff)))
                            .on_click(cx.listener(|this, _, _, cx| this.send(cx))),
                    ),
            )
    }

    fn render_setup(
        &self,
        p: Palette,
        look: Look,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = theme(cx).clone();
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
                    .rounded(px(16.))
                    .bg(look.composer)
                    .border_1()
                    .border_color(look.border)
                    .child(icon("claude", 52.))
                    .child(
                        div()
                            .text_size(px(26.))
                            .font_family(serif())
                            .text_color(p.text)
                            .child("Connect Claude"),
                    )
                    .child(self.code_card(p, look, cx))
                    .child(
                        div().text_size(px(13.)).text_color(p.muted).child(
                            "Or use an Anthropic API key. Create one in the Claude Console at \
                             platform.claude.com, then paste it here.",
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
                            .child(ui::toggle(remember, &t))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(p.text)
                                    .child("Remember it in this computer's secret store"),
                            )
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
                            .text_color(p.muted)
                            .child(glyph("shield", 14., p.muted))
                            .child(div().flex_1().min_w_0().child(
                                "The key stays on this computer, and the Claude app sends it only to Anthropic, never to your server. Either way, every change Claude wants to make waits for your Allow.",
                            )),
                    )
                    .when_some(self.key_note.clone(), |d, n| {
                        d.child(div().text_size(px(13.)).text_color(t.warning).child(n))
                    })
                    .child(
                        div().flex().justify_end().child(
                            div()
                                .id("save-key")
                                .h(px(36.))
                                .px(px(18.))
                                .flex()
                                .items_center()
                                .rounded(px(10.))
                                .bg(p.accent)
                                .text_color(gpui::rgb(0xffffff))
                                .text_size(px(14.))
                                .font_weight(FontWeight::MEDIUM)
                                .cursor_pointer()
                                .child("Connect")
                                .on_click(cx.listener(|this, _, _, cx| this.save_key(cx))),
                        ),
                    ),
            )
    }

    /// The Claude Code part of the setup card: where it stands, and the one
    /// button that moves it on.
    fn code_card(&self, p: Palette, look: Look, cx: &mut Context<Self>) -> impl IntoElement {
        let host = self.ctx.server.info.hostname.clone();
        let hover = look.side_hover;
        let button = match &self.code {
            CodeState::SignedOut { .. } => Some(("Sign in in Terminal", 0)),
            CodeState::Missing => Some(("Install Claude Code", 1)),
            CodeState::Failed(_) => Some(("Check again", 2)),
            _ => None,
        };
        div()
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .rounded(px(12.))
            .border_1()
            .border_color(look.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(glyph("terminal", 15., p.text))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text)
                            .child("Use Claude Code on your server"),
                    ),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(p.muted)
                    .child(self.code.line(&host)),
            )
            .child(
                div().text_size(px(12.)).text_color(p.muted).child(
                    "It uses Claude Code's own sign-in on the server, so no API key is needed.",
                ),
            )
            .when_some(button, |d, (label, what)| {
                d.child(
                    div().flex().child(
                        div()
                            .id("code-action")
                            .h(px(32.))
                            .px(px(14.))
                            .flex()
                            .items_center()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(look.border)
                            .hover(move |s| s.bg(hover))
                            .cursor_pointer()
                            .text_size(px(13.))
                            .text_color(p.text)
                            .child(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let ctx = this.ctx.clone();
                                match what {
                                    0 => {
                                        if let Some(path) = this.code.path() {
                                            let path = path.to_string();
                                            code_login::sign_in(&ctx, this.window, &path, cx);
                                        }
                                    }
                                    1 => {
                                        this.code = CodeState::Installing;
                                        code_login::install(&ctx, cx);
                                    }
                                    _ => {
                                        this.code = CodeState::Checking;
                                        code_login::check(&ctx, cx);
                                    }
                                }
                                cx.notify();
                            })),
                    ),
                )
            })
    }

    /// The button that folds the chats list away or brings it back.
    fn side_toggle(
        &self,
        p: Palette,
        look: Look,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let hover = look.side_hover;
        div()
            .id("side-toggle")
            .absolute()
            .left(px(12.))
            .size(px(32.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .hover(move |s| s.bg(hover))
            .child(glyph("menu", 16., p.muted))
            .on_click(cx.listener(|this, _, _, cx| {
                this.side_open = !this.side_open;
                cx.notify();
            }))
    }

    /// Copy and Retry under Claude's last reply, as in Claude's own app.
    fn reply_actions(
        &self,
        reply: String,
        p: Palette,
        look: Look,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let hover = look.side_hover;
        let btn = |id: &'static str, g: &'static str, label: &'static str| {
            div()
                .id(id)
                .h(px(28.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(6.))
                .text_size(px(12.))
                .text_color(p.muted)
                .hover(move |s| s.bg(hover))
                .cursor_pointer()
                .child(glyph(g, 13., p.muted))
                .child(label)
        };
        div()
            .pt(px(6.))
            .flex()
            .gap(px(2.))
            .child(
                btn("reply-copy", "copy", "Copy").on_click(cx.listener(move |_, _, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(reply.clone()));
                })),
            )
            .child(btn("reply-retry", "refresh", "Retry").on_click(cx.listener(
                |this, _, _, cx| {
                    let last = this.chat().items.iter().rev().find_map(|i| match i {
                        ChatItem::User(t) => Some(t.clone()),
                        _ => None,
                    });
                    if let Some(t) = last {
                        this.ask(t, cx);
                    }
                },
            )))
    }

    fn sidebar(&self, p: Palette, look: Look, cx: &mut Context<Self>) -> impl IntoElement {
        let hover = look.side_hover;
        let current = self.current;
        div()
            .w(px(250.))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(look.side)
            .border_r_1()
            .border_color(look.border)
            .child(
                div()
                    .px(px(16.))
                    .pt(px(16.))
                    .pb(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon("claude", 22.))
                    .child(
                        div()
                            .text_size(px(19.))
                            .font_family(serif())
                            .text_color(p.text)
                            .child("Claude"),
                    ),
            )
            .child(
                div()
                    .id("claude-new")
                    .mx(px(10.))
                    .px(px(10.))
                    .h(px(36.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .rounded(px(10.))
                    .hover(move |s| s.bg(hover))
                    .cursor_pointer()
                    .child(
                        div()
                            .size(px(22.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(p.accent)
                            .child(glyph("plus", 13., gpui::rgb(0xffffff))),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .text_color(p.accent)
                            .font_weight(FontWeight::MEDIUM)
                            .child("New chat"),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.new_chat(cx))),
            )
            .child(
                div()
                    .px(px(20.))
                    .pt(px(18.))
                    .pb(px(6.))
                    .text_size(px(12.))
                    .text_color(p.muted)
                    .child("Recents"),
            )
            .child(
                div()
                    .id("claude-chats")
                    .flex_1()
                    .overflow_y_scroll()
                    .px(px(10.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .children(
                        self.chats
                            .iter()
                            .enumerate()
                            .filter(|(_, c)| !c.items.is_empty())
                            .map(|(i, c)| {
                                let active = i == current;
                                div()
                                    .id(("chat", c.id))
                                    .px(px(10.))
                                    .h(px(34.))
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .rounded(px(8.))
                                    .when(active, |d| d.bg(look.side_active))
                                    .hover(move |s| s.bg(hover))
                                    .cursor_pointer()
                                    .text_size(px(13.))
                                    .text_color(p.text)
                                    .child(
                                        div().flex_1().min_w_0().truncate().child(c.title.clone()),
                                    )
                                    .when(c.busy, |d| {
                                        d.child(div().size(px(6.)).rounded_full().bg(p.accent))
                                    })
                                    .on_click(
                                        cx.listener(move |this, _, _, cx| this.open_chat(i, cx)),
                                    )
                            }),
                    ),
            )
            .child(
                div()
                    .p(px(12.))
                    .border_t_1()
                    .border_color(look.border)
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .size(px(30.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(gpui::rgb(0x5e5d59))
                            .text_size(px(13.))
                            .text_color(gpui::rgb(0xffffff))
                            .child(
                                self.ctx
                                    .server
                                    .info
                                    .user
                                    .chars()
                                    .next()
                                    .unwrap_or('?')
                                    .to_uppercase()
                                    .to_string(),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(p.text)
                                    .truncate()
                                    .child(self.ctx.server.info.user.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(p.muted)
                                    .truncate()
                                    .child(format!("on {}", self.ctx.server.info.hostname)),
                            ),
                    )
                    .when(self.has_key, |d| {
                        d.child(
                            div()
                                .id("forget-key")
                                .size(px(28.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(6.))
                                .hover(move |s| s.bg(hover))
                                .cursor_pointer()
                                .child(glyph("key", 14., p.muted))
                                .on_click(cx.listener(|this, _, _, cx| this.forget_key(cx))),
                        )
                    }),
            )
    }
}

/// A chat's title from its first message.
fn title_from(text: &str) -> String {
    let t = text.trim();
    let mut out: String = t.chars().take(40).collect();
    if t.chars().count() > 40 {
        if let Some(i) = out.rfind(' ') {
            out.truncate(i);
        }
        out.push('…');
    }
    out
}

impl HasCode for ClaudeApp {
    fn code(&mut self) -> &mut CodeState {
        &mut self.code
    }

    fn wants_code(&self) -> bool {
        !self.has_key
    }

    fn code_changed(&mut self, _cx: &mut Context<Self>) {
        // Chats that never started pick up the new way to think.
        for c in &mut self.chats {
            if c.items.is_empty() {
                c.agent = None;
            }
        }
    }
}

impl Focusable for ClaudeApp {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.ready() {
            self.input.focus_handle(cx)
        } else {
            self.key_input.focus_handle(cx)
        }
    }
}

impl Render for ClaudeApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = theme(cx).dark;
        let p = Palette::claude(dark);
        let look = Look::new(dark);
        let mono = crate::text_input::mono_font_family();
        let chat = self.chat();
        let empty = chat.items.is_empty();
        let busy = chat.busy;

        let main: gpui::AnyElement = if !self.ready() {
            self.render_setup(p, look, window, cx).into_any_element()
        } else if empty {
            let chip_hover = look.side_hover;
            div()
                .flex_1()
                .relative()
                .flex()
                .flex_col()
                .justify_center()
                .px(px(32.))
                .pb(px(60.))
                .child(self.side_toggle(p, look, cx).top(px(8.)))
                .child(div().flex().justify_center().child(
                    div()
                        .flex_1()
                        .max_w(px(680.))
                        .flex()
                        .flex_col()
                        .gap(px(26.))
                        .child(
                            div()
                                .flex()
                                .justify_center()
                                .items_center()
                                .gap(px(14.))
                                .child(icon("claude", 40.))
                                .child(
                                    div()
                                        .text_size(px(36.))
                                        .font_family(serif())
                                        .text_color(p.text)
                                        .child(self.greeting()),
                                ),
                        )
                        .child(self.composer(p, look, cx))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .justify_center()
                                .gap(px(8.))
                                .children(SUGGESTIONS.iter().enumerate().map(|(i, (g, s))| {
                                    let s = s.to_string();
                                    div()
                                        .id(("suggest", i))
                                        .h(px(34.))
                                        .px(px(12.))
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .rounded(px(10.))
                                        .bg(look.chip)
                                        .border_1()
                                        .border_color(look.border)
                                        .text_size(px(13.))
                                        .text_color(p.text)
                                        .hover(move |st| st.bg(chip_hover))
                                        .cursor_pointer()
                                        .child(glyph(g, 14., p.muted))
                                        .child(s.clone())
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| this.ask(s.clone(), cx)),
                                        )
                                })),
                        )
                        .child(
                            div()
                                .flex()
                                .justify_center()
                                .text_size(px(12.))
                                .text_color(p.muted)
                                .child(format!(
                                    "Claude can look around {} and open apps for you. It asks before running commands or changing anything.",
                                    self.ctx.server.info.hostname
                                )),
                        ),
                ))
                .into_any_element()
        } else {
            let items = self.chat().items.clone();
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(48.))
                        .flex_none()
                        .px(px(20.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .relative()
                        .text_size(px(14.))
                        .text_color(p.text)
                        .child(self.side_toggle(p, look, cx).top(px(8.)))
                        .child(div().max_w(px(480.)).truncate().child(self.chat().title.clone())),
                )
                .child(
                    div()
                        .id("chat-scroll")
                        .flex_1()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .px(px(32.))
                        .pb(px(16.))
                        .child(
                            div()
                                .w_full()
                                .max_w(px(720.))
                                .mx_auto()
                                .pt(px(8.))
                                .child(chat::transcript(
                                    &items,
                                    p,
                                    mono,
                                    cx,
                                    Self::answer,
                                    Self::toggle,
                                ))
                                .when_some(
                                    (!busy)
                                        .then(|| match items.last() {
                                            Some(ChatItem::Reply(r)) => Some(r.clone()),
                                            _ => None,
                                        })
                                        .flatten(),
                                    |d, reply| d.child(self.reply_actions(reply, p, look, cx)),
                                )
                                .when(busy, |d| {
                                    d.child(
                                        div()
                                            .pt(px(14.))
                                            .flex()
                                            .items_center()
                                            .gap(px(10.))
                                            .child(icon("claude", 20.))
                                            .child(chat::thinking_dots(p.accent)),
                                    )
                                }),
                        ),
                )
                .child(
                    div()
                        .px(px(32.))
                        .pb(px(18.))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div().w_full().flex().justify_center().child(
                                div().flex_1().max_w(px(720.)).child(self.composer(p, look, cx)),
                            ),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(p.muted)
                                .child("Claude can make mistakes. Check what it tells you before you rely on it."),
                        ),
                )
                .into_any_element()
        };
        div()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .bg(look.bg)
            .text_color(p.text)
            .when(self.ready() && self.side_open, |d| {
                d.child(self.sidebar(p, look, cx))
            })
            .child(main)
    }
}

#[cfg(test)]
mod tests {
    use super::title_from;

    #[test]
    fn titles_are_short() {
        assert_eq!(
            title_from("How is my server doing?"),
            "How is my server doing?"
        );
        let long = title_from("Please look at the nginx configuration and tell me why it fails");
        assert!(long.ends_with('…') && long.chars().count() <= 41, "{long}");
    }
}
