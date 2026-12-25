//! The Claude app: chat with Claude about your server, and let it act on the
//! server and the desktop. It thinks through Claude Code on the server,
//! signed in there with the person's own Claude account, or through the
//! Anthropic API with their API key. Every change waits for their Allow.
//!
//! The layout follows Claude's own app: a sidebar with New chat, Chats,
//! starred and recent chats that folds to a narrow rail; a greeting, one big
//! message box and topic chips when a chat is empty; and a centred
//! conversation with the message box at the bottom otherwise. Chats are kept
//! on this computer, per server, and Claude Code chats carry on where they
//! left off.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use chrono::Timelike;
use fenestra_core::ai::{self, oneshot, Agent, AgentEvent, Brain, CodeAgent, Persona};
use gpui::{
    div, prelude::*, px, AnyWindowHandle, App, Context, Entity, FocusHandle, Focusable, FontWeight,
    MouseButton, MouseDownEvent, Pixels, Point, Rgba, ScrollHandle, Window,
};
use serde::{Deserialize, Serialize};

use crate::app::StoreGlobal;
use crate::chat::{self, serif, AskState, ChatItem, Palette, ToolState};
use crate::code_login::{self, CodeState, HasCode};
use crate::desktop::{AppCtx, Dialog, MenuItem};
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
    starred: bool,
    /// When the chat last changed, in seconds since 1970.
    updated: i64,
    /// The Claude Code conversation to continue, for chats from earlier.
    session: Option<String>,
    /// Stops the reply under way.
    stop: Option<oneshot::Sender<()>>,
}

impl Chat {
    fn empty(id: usize) -> Self {
        Chat {
            id,
            title: "New chat".into(),
            items: Vec::new(),
            agent: None,
            busy: false,
            starred: false,
            updated: now(),
            session: None,
            stop: None,
        }
    }
}

/// What's kept on this computer between runs.
#[derive(Serialize, Deserialize, Default)]
struct Saved {
    chats: Vec<SavedChat>,
}

#[derive(Serialize, Deserialize)]
struct SavedChat {
    title: String,
    #[serde(default)]
    starred: bool,
    items: Vec<ChatItem>,
    #[serde(default)]
    session: Option<String>,
    #[serde(default)]
    updated: i64,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// "5 minutes ago", as the chats list says it.
fn ago(ts: i64) -> String {
    let s = (now() - ts).max(0);
    let plural = |n: i64, w: &str| format!("{n} {w}{} ago", if n == 1 { "" } else { "s" });
    match s {
        0..=59 => "Just now".into(),
        60..=3599 => plural(s / 60, "minute"),
        3600..=86_399 => plural(s / 3600, "hour"),
        86_400..=2_591_999 => plural(s / 86_400, "day"),
        _ => chrono::DateTime::from_timestamp(ts, 0)
            .map(|d| {
                d.with_timezone(&chrono::Local)
                    .format("%b %-d, %Y")
                    .to_string()
            })
            .unwrap_or_default(),
    }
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
                side_hover: gpui::rgb(0x2c2b28),
                side_active: gpui::rgb(0x34332f),
                composer: gpui::rgb(0x30302e),
                border: gpui::rgb(0x45443f),
                chip: gpui::rgb(0x262624),
            }
        } else {
            Self {
                bg: gpui::rgb(0xfaf9f5),
                side: gpui::rgb(0xf3f1ea),
                side_hover: gpui::rgb(0xe9e6dc),
                side_active: gpui::rgb(0xe2dfd3),
                composer: gpui::rgb(0xffffff),
                border: gpui::rgb(0xdedbd0),
                chip: gpui::rgb(0xfaf9f5),
            }
        }
    }
}

/// The title bar colour of the Claude window, so it reads as one surface
/// with the sidebar, as Claude's own app does.
pub fn titlebar(dark: bool) -> Rgba {
    Look::new(dark).side
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Chat,
    /// Every chat, with a search box.
    History,
}

pub struct ClaudeApp {
    ctx: AppCtx,
    model: String,
    chats: Vec<Chat>,
    current: usize,
    next_chat: usize,
    has_key: bool,
    code: CodeState,
    /// The sidebar open wide, or folded to a narrow rail.
    side_open: bool,
    page: Page,
    /// The topic chip whose prompts show under the message box.
    topic: Option<usize>,
    /// Server files to point Claude at with the next message.
    attached: Vec<String>,
    /// The reply whose Copy was just pressed, to show a tick.
    copied: Option<usize>,
    input: Entity<TextInput>,
    search: Entity<TextInput>,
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

/// Topics under the message box on a new chat, each with a few prompts,
/// like the chips in Claude's own app.
const TOPICS: [(&str, &str, [&str; 4]); 5] = [
    (
        "gauge",
        "Health",
        [
            "How is my server doing?",
            "What's using the most memory right now?",
            "Is the disk getting full?",
            "Which services have failed?",
        ],
    ),
    (
        "search",
        "Find",
        [
            "Find the biggest files in my home folder",
            "Where are the nginx config files?",
            "Find files I changed today",
            "What's listening on which ports?",
        ],
    ),
    (
        "warning",
        "Logs",
        [
            "Show me the last errors in the system log",
            "Why did the last boot take long?",
            "Who signed in to this server recently?",
            "Summarise today's log warnings",
        ],
    ),
    (
        "update",
        "Updates",
        [
            "Are there updates waiting?",
            "Does the server need a restart after updates?",
            "Which packages did I install most recently?",
            "Is automatic security updating turned on?",
        ],
    ),
    (
        "sparkle",
        "Claude's choice",
        [
            "Give my server a quick check-up",
            "Suggest one thing to make this server safer",
            "Explain what this server is set up to do",
            "Tidy up old logs and caches (ask me first)",
        ],
    ),
];

impl ClaudeApp {
    pub fn new(ctx: AppCtx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            TextInput::new(cx)
                .chat()
                .placeholder("How can I help you today?")
        });
        let search = cx.new(|cx| TextInput::new(cx).placeholder("Search your chats…"));
        let key_input = cx.new(|cx| TextInput::new(cx).placeholder("sk-ant-…").password());
        let subs = vec![
            cx.subscribe(&input, |this, _, ev, cx| {
                if let InputEvent::Submit = ev {
                    this.send(cx);
                }
            }),
            cx.subscribe(&search, |_, _, ev, cx| {
                if let InputEvent::Changed = ev {
                    cx.notify();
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
            page: Page::Chat,
            topic: None,
            attached: Vec::new(),
            copied: None,
            input,
            search,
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
        this.load(cx);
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

    fn index_of(&self, id: usize) -> Option<usize> {
        self.chats.iter().position(|c| c.id == id)
    }

    /// Chats are kept per server, since they talk about that server.
    fn doc_name(&self) -> String {
        let i = &self.ctx.server.info;
        format!("claude-chats-{}@{}", i.user, i.hostname)
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let saved: Saved = cx.global::<StoreGlobal>().0.doc(&self.doc_name());
        for s in saved.chats {
            let id = self.next_chat;
            self.next_chat += 1;
            let mut items = s.items;
            // Nothing was waiting any more once the app closed.
            for it in &mut items {
                match it {
                    ChatItem::Ask { state, .. } if *state == AskState::Waiting => {
                        *state = AskState::Denied
                    }
                    ChatItem::Tool { state, .. } if *state == ToolState::Running => {
                        *state = ToolState::Failed
                    }
                    _ => {}
                }
            }
            self.chats.push(Chat {
                title: s.title,
                items,
                starred: s.starred,
                updated: s.updated,
                session: s.session,
                ..Chat::empty(id)
            });
        }
    }

    fn save(&self, cx: &mut Context<Self>) {
        let saved = Saved {
            chats: self
                .chats
                .iter()
                .filter(|c| !c.items.is_empty())
                .map(|c| SavedChat {
                    title: c.title.clone(),
                    starred: c.starred,
                    items: c.items.clone(),
                    session: c.session.clone(),
                    updated: c.updated,
                })
                .collect(),
        };
        let _ = cx
            .global::<StoreGlobal>()
            .0
            .save_doc(&self.doc_name(), &saved);
    }

    /// Chats that have something in them, newest first.
    fn listed(&self) -> Vec<usize> {
        let mut v: Vec<usize> = (0..self.chats.len())
            .filter(|&i| !self.chats[i].items.is_empty())
            .collect();
        v.sort_by_key(|&i| std::cmp::Reverse(self.chats[i].updated));
        v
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
        self.focus_input(cx);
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
            self.chats.insert(0, Chat::empty(id));
            self.current = 0;
        }
        self.page = Page::Chat;
        self.topic = None;
        self.attached.clear();
        self.set_placeholder(cx);
        self.input.update(cx, |i, cx| i.set_text("", cx));
        self.focus_input(cx);
        cx.notify();
    }

    fn open_chat(&mut self, i: usize, cx: &mut Context<Self>) {
        if i < self.chats.len() {
            self.current = i;
            self.page = Page::Chat;
            self.set_placeholder(cx);
            self.scroll.scroll_to_bottom();
            self.focus_input(cx);
            cx.notify();
        }
    }

    fn set_placeholder(&mut self, cx: &mut Context<Self>) {
        let p = if self.chat().items.is_empty() {
            "How can I help you today?"
        } else {
            "Reply to Claude…"
        };
        self.input.update(cx, |i, cx| i.set_placeholder(p, cx));
    }

    fn focus_input(&self, cx: &mut Context<Self>) {
        // Deferred, since this runs inside clicks while the window is busy.
        let (input, w) = (self.input.clone(), self.window);
        cx.defer(move |cx| {
            let _ = w.update(cx, |_, window, cx| input.focus_handle(cx).focus(window));
        });
    }

    fn rename(&mut self, id: usize, title: String, cx: &mut Context<Self>) {
        let title = title.trim().to_string();
        if let (false, Some(c)) = (title.is_empty(), self.chat_mut(id)) {
            c.title = title;
            self.save(cx);
            cx.notify();
        }
    }

    fn star(&mut self, id: usize, cx: &mut Context<Self>) {
        if let Some(c) = self.chat_mut(id) {
            c.starred = !c.starred;
            self.save(cx);
            cx.notify();
        }
    }

    fn delete(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(i) = self.index_of(id) else { return };
        if let Some(s) = self.chats[i].stop.take() {
            let _ = s.send(());
        }
        let current_id = self.chat().id;
        self.chats.remove(i);
        if self.chats.is_empty() {
            self.chats.push(Chat::empty(self.next_chat));
            self.next_chat += 1;
        }
        self.current = self.index_of(current_id).unwrap_or(0);
        if current_id == id {
            self.new_chat(cx);
        }
        self.save(cx);
        cx.notify();
    }

    /// Star, Rename and Delete for one chat, as in Claude's own app.
    fn chat_menu(&mut self, id: usize, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(c) = self.chats.iter().find(|c| c.id == id) else {
            return;
        };
        let (title, starred) = (c.title.clone(), c.starred);
        let me = cx.entity().downgrade();
        let ctx = self.ctx.clone();
        let (m1, m2, m3) = (me.clone(), me.clone(), me);
        let (ctx2, ctx3) = (ctx.clone(), ctx.clone());
        let items = vec![
            MenuItem::new(
                if starred { "Unstar" } else { "Star" },
                "star",
                move |_, cx| {
                    let _ = m1.update(cx, |this, cx| this.star(id, cx));
                },
            ),
            MenuItem::new("Rename", "rename", move |window, cx| {
                let m = m2.clone();
                let d = Dialog::prompt("Rename chat", "", &title, "Save", cx, move |t, _, cx| {
                    let _ = m.update(cx, |this, cx| this.rename(id, t, cx));
                });
                ctx2.dialog(d, window, cx);
            }),
            MenuItem::separator(),
            MenuItem::new("Delete", "delete", move |window, cx| {
                let m = m3.clone();
                let d = Dialog::confirm(
                    "Delete chat?",
                    "Are you sure you want to delete this chat? This can't be undone.",
                    "Delete",
                    move |_, cx| {
                        let _ = m.update(cx, |this, cx| this.delete(id, cx));
                    },
                )
                .danger();
                ctx3.dialog(d, window, cx);
            })
            .danger(),
        ];
        ctx.menu(pos, items, cx);
    }

    /// The models to choose from, under the model name in the message box.
    fn model_menu(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        let items = ai::MODELS
            .iter()
            .map(|(id, label)| {
                let (m, id) = (me.clone(), id.to_string());
                let name = label.replace("Claude ", "");
                let current = id == self.model;
                MenuItem::new(name, if current { "check" } else { "" }, move |_, cx| {
                    let _ = m.update(cx, |this, cx| this.set_model(id.clone(), cx));
                })
            })
            .collect();
        self.ctx.menu(pos, items, cx);
    }

    fn set_model(&mut self, model: String, cx: &mut Context<Self>) {
        self.model = model;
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

    /// The + in the message box: point Claude at a file on the server.
    fn plus_menu(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        let ctx = self.ctx.clone();
        let home = self.ctx.server.home.clone();
        let m2 = me.clone();
        let items = vec![
            MenuItem::new("Add a file from the server", "attach", move |window, cx| {
                let m = me.clone();
                let d = Dialog::prompt(
                    "Add a file from the server",
                    "Claude will read this file when it answers your next message.",
                    &format!("{home}/"),
                    "Add",
                    cx,
                    move |path, _, cx| {
                        let _ = m.update(cx, |this, cx| this.attach(path, cx));
                    },
                );
                ctx.dialog(d, window, cx);
            }),
            MenuItem::new("New chat", "plus", move |_, cx| {
                let _ = m2.update(cx, |this, cx| this.new_chat(cx));
            }),
        ];
        self.ctx.menu(pos, items, cx);
    }

    fn attach(&mut self, path: String, cx: &mut Context<Self>) {
        let path = path.trim().to_string();
        if path.is_empty() || path.ends_with('/') || self.attached.contains(&path) {
            return;
        }
        // Check it's there before Claude is told to read it.
        let session = self.ctx.server.session.clone();
        let p = path.clone();
        let fut = ui::io(cx, async move {
            let cmd = format!("test -f {}", fenestra_core::quote::sh_quote(&p));
            session.exec(&cmd).await.map(|o| o.status == Some(0))
        });
        cx.spawn(async move |this, cx| {
            let found = matches!(fut.await, Ok(Ok(true)));
            let _ = this.update(cx, |this, cx| {
                if found {
                    this.attached.push(path);
                } else {
                    this.ctx.toast(
                        crate::desktop::ToastKind::Error,
                        "File not found",
                        format!("There's no file at {path} on the server."),
                        cx,
                    );
                }
                cx.notify();
            });
        })
        .detach();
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
        let attached = std::mem::take(&mut self.attached);
        let chat = &mut self.chats[self.current];
        let mut earlier = None;
        let agent = match chat.agent.clone() {
            Some(a) => a,
            None => {
                let made = match (has_key, code_path) {
                    (true, _) | (false, None) => {
                        let key = secrets::api_key().unwrap_or_default();
                        Agent::new(&key, &model, &server).map(Brain::Api)
                    }
                    (false, Some(path)) => {
                        let mut c =
                            CodeAgent::new(&path, &server, Persona::Chat, server.home.clone());
                        if let Some(s) = chat.session.clone() {
                            c.resume(s);
                        }
                        Ok(Brain::Code(c))
                    }
                };
                match made {
                    Ok(a) => {
                        // A chat from an earlier run that can't be resumed
                        // gets its transcript as context instead.
                        if !chat.items.is_empty() && !(a.is_code() && chat.session.is_some()) {
                            earlier = Some(transcript_text(&chat.items));
                        }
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
        let shown = if attached.is_empty() {
            text.clone()
        } else {
            let names: Vec<&str> = attached
                .iter()
                .map(|p| p.rsplit('/').next().unwrap_or(p))
                .collect();
            format!("{text}\n\n📎 {}", names.join(", "))
        };
        let mut prompt = String::new();
        if let Some(e) = earlier {
            prompt.push_str("Earlier in this chat, for context:\n");
            prompt.push_str(&e);
            prompt.push_str("\n\nThe person's new message:\n");
        }
        prompt.push_str(&text);
        if !attached.is_empty() {
            prompt
                .push_str("\n\nThe person attached these files on the server; read them first:\n");
            for p in &attached {
                prompt.push_str(&format!("- {p}\n"));
            }
        }
        chat.items.push(ChatItem::User(shown));
        chat.busy = true;
        chat.updated = now();
        let (stop_tx, stop_rx) = oneshot::channel();
        chat.stop = Some(stop_tx);
        let chat_id = chat.id;
        self.topic = None;
        self.copied = None;
        self.input.update(cx, |i, cx| i.set_text("", cx));
        self.set_placeholder(cx);
        let (tx, mut rx) = ai::mpsc::unbounded_channel();
        let turn = cx.background_spawn(ui::io(cx, async move {
            let mut a = agent.lock().await;
            a.turn_until(&server, prompt, &tx, stop_rx).await;
            a.session_id()
        }));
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
            let session = turn.await.ok().flatten();
            let _ = this.update(cx, |a, cx| {
                if let Some(c) = a.chat_mut(chat_id) {
                    c.busy = false;
                    c.stop = None;
                    c.updated = now();
                    if session.is_some() {
                        c.session = session;
                    }
                }
                a.save(cx);
                cx.notify();
            });
        })
        .detach();
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    /// Stops the reply under way, like the square button in Claude's app.
    fn stop(&mut self, cx: &mut Context<Self>) {
        let cur = self.current;
        let Some(s) = self.chats[cur].stop.take() else {
            return;
        };
        let _ = s.send(());
        let mut dropped = Vec::new();
        for it in &mut self.chats[cur].items {
            match it {
                ChatItem::Tool { state, .. } if *state == ToolState::Running => {
                    *state = ToolState::Failed
                }
                ChatItem::Ask { key, state, .. } if *state == AskState::Waiting => {
                    *state = AskState::Denied;
                    dropped.push(*key);
                }
                _ => {}
            }
        }
        for k in dropped {
            self.asks.remove(&k);
        }
        self.chats[cur].items.push(ChatItem::Note {
            error: false,
            text: "You stopped this reply.".into(),
        });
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

    fn copy_reply(&mut self, i: usize, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        self.copied = Some(i);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1600))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.copied == Some(i) {
                    this.copied = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        let last = self.chat().items.iter().rev().find_map(|i| match i {
            ChatItem::User(t) => Some(t.split("\n\n📎 ").next().unwrap_or(t).to_string()),
            _ => None,
        });
        if let Some(t) = last {
            self.ask(t, cx);
        }
    }

    fn greeting(&self) -> String {
        let hour = chrono::Local::now().hour();
        let part = match hour {
            5..=11 => "Good morning",
            12..=16 => "Good afternoon",
            17..=21 => "Good evening",
            _ => "Hello, night owl",
        };
        let who = &self.ctx.server.info.user;
        if who == "root" || part.contains(',') {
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
                color: gpui::hsla(0., 0., 0., 0.10),
                offset: gpui::point(px(0.), px(4.)),
                blur_radius: px(20.),
                spread_radius: px(0.),
            }])
            .when(!self.attached.is_empty(), |d| {
                d.child(div().flex().flex_wrap().gap(px(8.)).children(
                    self.attached.iter().enumerate().map(|(i, path)| {
                        let name = path.rsplit('/').next().unwrap_or(path).to_string();
                        div()
                            .h(px(30.))
                            .pl(px(10.))
                            .pr(px(4.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .rounded(px(8.))
                            .bg(look.side)
                            .border_1()
                            .border_color(look.border)
                            .text_size(px(12.))
                            .text_color(p.text)
                            .child(glyph("attach", 13., p.muted))
                            .child(name)
                            .child(
                                div()
                                    .id(("unattach", i))
                                    .size(px(22.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(6.))
                                    .hover(move |s| s.bg(hover))
                                    .child(glyph("close", 11., p.muted))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if i < this.attached.len() {
                                            this.attached.remove(i);
                                            cx.notify();
                                        }
                                    })),
                            )
                    }),
                ))
            })
            .child(
                div()
                    .min_h(px(28.))
                    .max_h(px(220.))
                    .overflow_hidden()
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
                            .id("claude-plus")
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
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.plus_menu(e.position, cx)
                                }),
                            ),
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
                            .when(!on_code, |d| d.hover(move |s| s.bg(hover)).cursor_pointer())
                            .child(model_label)
                            .when(!on_code, |d| {
                                d.child(glyph("chevron-down", 12., p.muted)).on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, e: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        this.model_menu(e.position, cx)
                                    }),
                                )
                            }),
                    )
                    .child(if busy {
                        div()
                            .id("claude-stop")
                            .size(px(32.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .bg(p.text)
                            .cursor_pointer()
                            .child(glyph("stop", 14., look.composer))
                            .on_click(cx.listener(|this, _, _, cx| this.stop(cx)))
                    } else {
                        div()
                            .id("claude-send")
                            .size(px(32.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .bg(p.accent)
                            .when(!typed, |d| d.opacity(0.45))
                            .cursor_pointer()
                            .child(glyph("arrow-up", 16., gpui::rgb(0xffffff)))
                            .on_click(cx.listener(|this, _, _, cx| this.send(cx)))
                    }),
            )
    }

    /// A small square button with one glyph, for the sidebar and toolbars.
    fn tool_btn(
        id: &'static str,
        g: &'static str,
        p: Palette,
        look: Look,
    ) -> gpui::Stateful<gpui::Div> {
        let hover = look.side_hover;
        div()
            .id(id)
            .size(px(32.))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .hover(move |s| s.bg(hover))
            .cursor_pointer()
            .child(glyph(g, 16., p.muted))
    }

    fn toggle_side(&mut self, cx: &mut Context<Self>) {
        self.side_open = !self.side_open;
        cx.notify();
    }

    fn avatar(&self) -> impl IntoElement {
        div()
            .size(px(30.))
            .flex()
            .flex_none()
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
            )
    }

    /// One chat in a list: its title, a dot while Claude works on it, and a
    /// … button that shows on hover.
    fn chat_row(
        &self,
        i: usize,
        p: Palette,
        look: Look,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let c = &self.chats[i];
        let id = c.id;
        let active = i == self.current && self.page == Page::Chat;
        let hover = look.side_hover;
        let active_bg = look.side_active;
        div()
            .id(("chat", id))
            .group("chat-row")
            .h(px(32.))
            .pl(px(10.))
            .pr(px(4.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .rounded(px(8.))
            .when(active, |d| d.bg(active_bg))
            .hover(move |s| s.bg(if active { active_bg } else { hover }))
            .cursor_pointer()
            .text_size(px(13.))
            .text_color(p.text)
            .child(div().flex_1().min_w_0().truncate().child(c.title.clone()))
            .when(c.busy, |d| d.child(chat::thinking_spark(p.accent, 13.)))
            .child(
                div()
                    .id(("chat-more", id))
                    .size(px(24.))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .opacity(if active { 1. } else { 0. })
                    .group_hover("chat-row", |s| s.opacity(1.))
                    .hover(move |s| s.bg(active_bg))
                    .child(glyph("more", 14., p.muted))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.chat_menu(id, e.position, cx)
                        }),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(i) = this.index_of(id) {
                    this.open_chat(i, cx)
                }
            }))
    }

    fn nav_row(
        id: &'static str,
        leading: gpui::AnyElement,
        label: &'static str,
        active: bool,
        p: Palette,
        look: Look,
    ) -> gpui::Stateful<gpui::Div> {
        let hover = look.side_hover;
        div()
            .id(id)
            .mx(px(8.))
            .px(px(8.))
            .h(px(34.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .rounded(px(8.))
            .when(active, |d| d.bg(look.side_active))
            .hover(move |s| s.bg(hover))
            .cursor_pointer()
            .text_size(px(14.))
            .text_color(p.text)
            .child(leading)
            .child(label)
    }

    fn new_chat_dot(p: Palette) -> gpui::AnyElement {
        div()
            .size(px(22.))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(p.accent)
            .child(glyph("plus", 13., gpui::rgb(0xffffff)))
            .into_any_element()
    }

    fn sidebar(&self, p: Palette, look: Look, cx: &mut Context<Self>) -> gpui::AnyElement {
        if !self.side_open {
            // The narrow rail, as Claude's app shows when the sidebar folds.
            return div()
                .w(px(52.))
                .h_full()
                .flex_none()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(6.))
                .py(px(10.))
                .bg(look.side)
                .border_r_1()
                .border_color(look.border)
                .child(
                    Self::tool_btn("side-toggle", "panel", p, look)
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_side(cx))),
                )
                .child(
                    div()
                        .id("rail-new")
                        .size(px(32.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .child(Self::new_chat_dot(p))
                        .on_click(cx.listener(|this, _, _, cx| this.new_chat(cx))),
                )
                .child(
                    Self::tool_btn("rail-chats", "chat", p, look)
                        .when(self.page == Page::History, |d| d.bg(look.side_active))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.page = Page::History;
                            cx.notify();
                        })),
                )
                .child(div().flex_1())
                .child(self.avatar())
                .into_any_element();
        }
        let listed = self.listed();
        let starred: Vec<usize> = listed
            .iter()
            .copied()
            .filter(|&i| self.chats[i].starred)
            .collect();
        let recent: Vec<usize> = listed
            .iter()
            .copied()
            .filter(|&i| !self.chats[i].starred)
            .take(30)
            .collect();
        let hover = look.side_hover;
        let label = |t: &'static str| {
            div()
                .px(px(18.))
                .pt(px(16.))
                .pb(px(6.))
                .text_size(px(12.))
                .text_color(p.muted)
                .child(t)
        };
        div()
            .w(px(260.))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(look.side)
            .border_r_1()
            .border_color(look.border)
            .child(
                div()
                    .h(px(52.))
                    .flex_none()
                    .pl(px(18.))
                    .pr(px(10.))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(20.))
                            .font_family(serif())
                            .text_color(p.text)
                            .child("Claude"),
                    )
                    .child(
                        Self::tool_btn("side-toggle", "panel", p, look)
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_side(cx))),
                    ),
            )
            .child(
                Self::nav_row(
                    "claude-new",
                    Self::new_chat_dot(p),
                    "New chat",
                    false,
                    p,
                    look,
                )
                .text_color(p.accent)
                .font_weight(FontWeight::MEDIUM)
                .on_click(cx.listener(|this, _, _, cx| this.new_chat(cx))),
            )
            .child(
                Self::nav_row(
                    "claude-history",
                    div()
                        .w(px(22.))
                        .flex()
                        .justify_center()
                        .child(glyph("chat", 16., p.muted))
                        .into_any_element(),
                    "Chats",
                    self.page == Page::History,
                    p,
                    look,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.page = Page::History;
                    cx.notify();
                })),
            )
            .child(
                div()
                    .id("claude-chats")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .when(!starred.is_empty(), |d| {
                        d.child(label("Starred")).child(
                            div()
                                .px(px(8.))
                                .flex()
                                .flex_col()
                                .gap(px(1.))
                                .children(starred.iter().map(|&i| self.chat_row(i, p, look, cx))),
                        )
                    })
                    .when(!recent.is_empty(), |d| {
                        d.child(label("Recents")).child(
                            div()
                                .px(px(8.))
                                .pb(px(8.))
                                .flex()
                                .flex_col()
                                .gap(px(1.))
                                .children(recent.iter().map(|&i| self.chat_row(i, p, look, cx))),
                        )
                    }),
            )
            .child(
                div()
                    .p(px(10.))
                    .border_t_1()
                    .border_color(look.border)
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(self.avatar())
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
                                    .child(if self.has_key {
                                        "Anthropic API key".to_string()
                                    } else {
                                        format!("Claude Code on {}", self.ctx.server.info.hostname)
                                    }),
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
            .into_any_element()
    }

    /// Copy and Retry under Claude's last reply, as in Claude's own app.
    fn reply_actions(
        &self,
        index: usize,
        reply: String,
        p: Palette,
        look: Look,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let copied = self.copied == Some(index);
        div()
            .pt(px(6.))
            .flex()
            .gap(px(2.))
            .child(
                Self::tool_btn("reply-copy", if copied { "check" } else { "copy" }, p, look)
                    .size(px(28.))
                    .on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.copy_reply(index, reply.clone(), cx)
                        }),
                    ),
            )
            .child(
                Self::tool_btn("reply-retry", "refresh", p, look)
                    .size(px(28.))
                    .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
            )
            .when(copied, |d| {
                d.child(
                    div()
                        .h(px(28.))
                        .px(px(4.))
                        .flex()
                        .items_center()
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .child("Copied"),
                )
            })
    }

    fn render_home(&self, p: Palette, look: Look, cx: &mut Context<Self>) -> gpui::AnyElement {
        let chip_hover = look.side_hover;
        let topics: gpui::AnyElement = match self.topic {
            Some(t) => {
                let (g, name, prompts) = TOPICS[t];
                div()
                    .flex()
                    .flex_col()
                    .rounded(px(14.))
                    .bg(look.composer)
                    .border_1()
                    .border_color(look.border)
                    .overflow_hidden()
                    .child(
                        div()
                            .h(px(42.))
                            .pl(px(14.))
                            .pr(px(6.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(13.))
                            .text_color(p.muted)
                            .child(glyph(g, 14., p.muted))
                            .child(div().flex_1().child(name))
                            .child(Self::tool_btn("topic-close", "close", p, look).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.topic = None;
                                    cx.notify();
                                }),
                            )),
                    )
                    .children(prompts.iter().enumerate().map(|(i, s)| {
                        let s = s.to_string();
                        div()
                            .id(("topic-prompt", i))
                            .px(px(14.))
                            .py(px(11.))
                            .border_t_1()
                            .border_color(look.border)
                            .text_size(px(14.))
                            .text_color(p.text)
                            .hover(move |st| st.bg(chip_hover))
                            .cursor_pointer()
                            .child(s.clone())
                            .on_click(cx.listener(move |this, _, _, cx| this.ask(s.clone(), cx)))
                    }))
                    .into_any_element()
            }
            None => div()
                .flex()
                .flex_wrap()
                .justify_center()
                .gap(px(8.))
                .children(TOPICS.iter().enumerate().map(|(i, (g, name, _))| {
                    div()
                        .id(("topic", i))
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
                        .child(*name)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.topic = Some(i);
                            cx.notify();
                        }))
                }))
                .into_any_element(),
        };
        div()
            .flex_1()
            .flex()
            .flex_col()
            .justify_center()
            .px(px(32.))
            .pb(px(70.))
            .child(
                div().flex().justify_center().child(
                    div()
                        .flex_1()
                        .max_w(px(680.))
                        .flex()
                        .flex_col()
                        .gap(px(24.))
                        .child(
                            div()
                                .flex()
                                .justify_center()
                                .items_center()
                                .gap(px(14.))
                                .child(glyph("sparkle", 34., p.accent))
                                .child(
                                    div()
                                        .text_size(px(38.))
                                        .font_family(serif())
                                        .text_color(p.text)
                                        .child(self.greeting()),
                                ),
                        )
                        .child(self.composer(p, look, cx))
                        .child(topics),
                ),
            )
            .into_any_element()
    }

    fn render_conversation(
        &self,
        p: Palette,
        look: Look,
        mono: &'static str,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let items = self.chat().items.clone();
        let busy = self.chat().busy;
        let id = self.chat().id;
        let starred = self.chat().starred;
        let hover = look.side_hover;
        let last_reply = (!busy)
            .then(|| match items.last() {
                Some(ChatItem::Reply(r)) => Some((items.len() - 1, r.clone())),
                _ => None,
            })
            .flatten();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(48.))
                    .flex_none()
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .id("chat-title")
                            .max_w(px(480.))
                            .h(px(32.))
                            .px(px(10.))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .rounded(px(8.))
                            .hover(move |s| s.bg(hover))
                            .cursor_pointer()
                            .text_size(px(14.))
                            .text_color(p.text)
                            .when(starred, |d| d.child(glyph("star", 13., p.accent)))
                            .child(div().min_w_0().truncate().child(self.chat().title.clone()))
                            .child(glyph("chevron-down", 12., p.muted))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.chat_menu(id, e.position, cx)
                                }),
                            ),
                    ),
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
                            .when_some(last_reply, |d, (i, reply)| {
                                d.child(self.reply_actions(i, reply, p, look, cx))
                            })
                            .when(busy, |d| {
                                d.child(
                                    div().pt(px(14.)).child(chat::thinking_spark(p.accent, 24.)),
                                )
                            }),
                    ),
            )
            .child(
                div()
                    .px(px(32.))
                    .pb(px(14.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div().w_full().flex().justify_center().child(
                            div()
                                .flex_1()
                                .max_w(px(720.))
                                .child(self.composer(p, look, cx)),
                        ),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(p.muted)
                            .child("Claude can make mistakes. Please double-check responses."),
                    ),
            )
            .into_any_element()
    }

    /// Every chat, with a search box, like the Chats page in Claude's app.
    fn render_history(&self, p: Palette, look: Look, cx: &mut Context<Self>) -> gpui::AnyElement {
        let q = self.search.read(cx).text().trim().to_lowercase();
        let all = self.listed();
        let shown: Vec<usize> = all
            .iter()
            .copied()
            .filter(|&i| {
                q.is_empty()
                    || self.chats[i].title.to_lowercase().contains(&q)
                    || self.chats[i].items.iter().any(|it| match it {
                        ChatItem::User(t) | ChatItem::Reply(t) => t.to_lowercase().contains(&q),
                        _ => false,
                    })
            })
            .collect();
        let hover = look.side_hover;
        let count = if q.is_empty() {
            match all.len() {
                0 => "No chats yet. Start one with New chat.".to_string(),
                1 => "You have 1 chat with Claude".to_string(),
                n => format!("You have {n} chats with Claude"),
            }
        } else {
            match shown.len() {
                1 => "1 chat matches".to_string(),
                n => format!("{n} chats match"),
            }
        };
        div()
            .id("history")
            .flex_1()
            .overflow_y_scroll()
            .px(px(32.))
            .child(
                div()
                    .w_full()
                    .max_w(px(760.))
                    .mx_auto()
                    .pt(px(44.))
                    .pb(px(32.))
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(30.))
                                    .font_family(serif())
                                    .text_color(p.text)
                                    .child("Your chat history"),
                            )
                            .child(
                                div()
                                    .id("history-new")
                                    .h(px(34.))
                                    .px(px(14.))
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .rounded(px(8.))
                                    .bg(p.accent)
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(gpui::rgb(0xffffff))
                                    .cursor_pointer()
                                    .child(glyph("plus", 13., gpui::rgb(0xffffff)))
                                    .child("New chat")
                                    .on_click(cx.listener(|this, _, _, cx| this.new_chat(cx))),
                            ),
                    )
                    .child(
                        div()
                            .h(px(44.))
                            .px(px(14.))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .rounded(px(10.))
                            .bg(look.composer)
                            .border_1()
                            .border_color(look.border)
                            .text_size(px(14.))
                            .text_color(p.text)
                            .child(glyph("search", 15., p.muted))
                            .child(div().flex_1().child(self.search.clone())),
                    )
                    .child(div().text_size(px(13.)).text_color(p.muted).child(count))
                    .child(div().flex().flex_col().children(shown.iter().map(|&i| {
                        let c = &self.chats[i];
                        let id = c.id;
                        div()
                            .id(("hist", id))
                            .group("hist-row")
                            .px(px(14.))
                            .py(px(12.))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .rounded(px(10.))
                            .hover(move |s| s.bg(hover))
                            .cursor_pointer()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(3.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(p.text)
                                            .when(c.starred, |d| {
                                                d.child(glyph("star", 12., p.accent))
                                            })
                                            .child(
                                                div().min_w_0().truncate().child(c.title.clone()),
                                            ),
                                    )
                                    .child(div().text_size(px(12.)).text_color(p.muted).child(
                                        format!("Last message {}", ago(c.updated).to_lowercase()),
                                    )),
                            )
                            .child(
                                div()
                                    .id(("hist-more", id))
                                    .size(px(28.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(6.))
                                    .opacity(0.)
                                    .group_hover("hist-row", |s| s.opacity(1.))
                                    .child(glyph("more", 15., p.muted))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                                            cx.stop_propagation();
                                            this.chat_menu(id, e.position, cx)
                                        }),
                                    ),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(i) = this.index_of(id) {
                                    this.open_chat(i, cx)
                                }
                            }))
                    }))),
            )
            .into_any_element()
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
}

/// A chat's title from its first message.
fn title_from(text: &str) -> String {
    let t = text.trim().lines().next().unwrap_or("").trim();
    let mut out: String = t.chars().take(40).collect();
    if t.chars().count() > 40 {
        if let Some(i) = out.rfind(' ') {
            out.truncate(i);
        }
        out.push('…');
    }
    out
}

/// A chat's words as plain text, newest kept when it's long, to give a
/// fresh conversation the context of one from an earlier run.
fn transcript_text(items: &[ChatItem]) -> String {
    let mut out = String::new();
    for it in items {
        match it {
            ChatItem::User(t) => out.push_str(&format!("Person: {t}\n")),
            ChatItem::Reply(t) => out.push_str(&format!("You: {t}\n")),
            _ => {}
        }
    }
    const MAX: usize = 8000;
    if out.len() > MAX {
        let mut cut = out.len() - MAX;
        while !out.is_char_boundary(cut) {
            cut += 1;
        }
        out = format!("…{}", &out[cut..]);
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
        // Chats pick up the new way to think with their next message.
        for c in &mut self.chats {
            if !c.busy {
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
        let main: gpui::AnyElement = if !self.ready() {
            self.render_setup(p, look, window, cx).into_any_element()
        } else if self.page == Page::History {
            self.render_history(p, look, cx)
        } else if self.chat().items.is_empty() {
            self.render_home(p, look, cx)
        } else {
            self.render_conversation(p, look, mono, cx)
        };
        div()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .bg(look.bg)
            .text_color(p.text)
            .when(self.ready(), |d| d.child(self.sidebar(p, look, cx)))
            .child(main)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_are_short() {
        assert_eq!(
            title_from("How is my server doing?"),
            "How is my server doing?"
        );
        let long = title_from("Please look at the nginx configuration and tell me why it fails");
        assert!(long.ends_with('…') && long.chars().count() <= 41, "{long}");
        assert_eq!(title_from("First line\nsecond"), "First line");
    }

    #[test]
    fn earlier_chats_become_context() {
        let items = vec![
            ChatItem::User("hi".into()),
            ChatItem::Reply("Hello!".into()),
            ChatItem::Note {
                error: false,
                text: "x".into(),
            },
        ];
        assert_eq!(transcript_text(&items), "Person: hi\nYou: Hello!\n");
        let long = vec![ChatItem::User("é".repeat(9000))];
        assert!(transcript_text(&long).starts_with('…'));
    }

    #[test]
    fn ages_read_naturally() {
        assert_eq!(ago(now()), "Just now");
        assert_eq!(ago(now() - 120), "2 minutes ago");
        assert_eq!(ago(now() - 3600), "1 hour ago");
    }
}
