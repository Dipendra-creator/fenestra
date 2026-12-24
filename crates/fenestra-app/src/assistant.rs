//! The assistant: a heads-up panel on the right of the desktop that you can
//! talk to.
//!
//! With an Anthropic API key it has its own Claude brain: it controls the
//! whole desktop (apps, windows, the look), looks after the server, notices
//! how you sound, and hands bigger jobs to Claude Code on the server.
//! Without a key it is Claude Code on the server, as before.
//!
//! Voice goes through OpenAI with the person's own key: Whisper writes down
//! what they say, and OpenAI's speech model answers out loud, in a tone that
//! fits their mood. Audio is never saved and never sent to the server.
//!
//! Its name is the person's to choose in Settings (Atlas until then).

use std::collections::HashMap;
use std::f32::consts::TAU;
use std::sync::Arc;
use std::time::Duration;

use fenestra_core::ai::{self, oneshot, Agent, AgentEvent, Persona};
use fenestra_core::claude_code::{self, CcEvent, CcSession, Installed, StartOptions};
use fenestra_core::voice;
use gpui::{
    canvas, div, point, prelude::*, px, Animation, AnimationExt, AnyWindowHandle, App, Bounds,
    Context, Entity, FocusHandle, Focusable, FontWeight, PathBuilder, Pixels, Rgba, ScrollHandle,
    SharedString, Window,
};
use serde_json::Value;

use crate::audio::{Player, Recorder};
use crate::chat::{self, AskState, ChatItem, Palette, ToolState};
use crate::desktop::{AppCtx, Launch};
use crate::secrets::{self, Key};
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

/// What the voice is doing.
enum Voice {
    Idle,
    Listening(Recorder),
    Transcribing,
    Speaking(Player),
}

/// A question waiting for the person.
enum Pending {
    Api(oneshot::Sender<bool>),
    Code(String, Value),
}

pub struct Assistant {
    ctx: AppCtx,
    setup: Setup,
    live: Live,
    agent: Option<Arc<ai::AsyncMutex<Agent>>>,
    session_id: Option<String>,
    items: Vec<ChatItem>,
    asks: HashMap<usize, Pending>,
    next_key: usize,
    busy: bool,
    /// Where this turn's reply starts in `items`.
    turn_start: usize,
    status: SharedString,
    mood: Option<(String, String)>,
    cost: f64,
    use_key: bool,
    voice: Voice,
    level: f32,
    voice_note: Option<String>,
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

const YES: [&str; 12] = [
    "yes",
    "yeah",
    "yep",
    "allow",
    "go ahead",
    "do it",
    "sure",
    "ok",
    "okay",
    "haan",
    "ha",
    "हाँ",
];
const NO: [&str; 8] = [
    "no",
    "nope",
    "don't",
    "do not",
    "stop",
    "cancel",
    "nahi",
    "नहीं",
];

fn yes_or_no(text: &str) -> Option<bool> {
    let t: String = text
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace() || *c == '\'')
        .collect();
    let t = t.trim();
    if t.split_whitespace().count() > 4 {
        return None;
    }
    let starts = |w: &str| t == w || t.starts_with(&format!("{w} "));
    if NO.iter().any(|w| starts(w)) {
        Some(false)
    } else if YES.iter().any(|w| starts(w)) {
        Some(true)
    } else {
        None
    }
}

impl Assistant {
    pub fn new(ctx: AppCtx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new(cx).placeholder("Type, or press the mic and talk…"));
        let subs = vec![cx.subscribe(&input, |this, _, ev, cx| {
            if let InputEvent::Submit = ev {
                let text = this.input.read(cx).text().trim().to_string();
                this.input.update(cx, |i, cx| i.set_text("", cx));
                this.send(text, cx);
            }
        })];
        let mut this = Self {
            ctx,
            setup: Setup::Checking,
            live: Live::Off,
            agent: None,
            session_id: None,
            items: Vec::new(),
            asks: HashMap::new(),
            next_key: 1,
            busy: false,
            turn_start: 0,
            status: "Getting ready".into(),
            mood: None,
            cost: 0.,
            use_key: false,
            voice: Voice::Idle,
            level: 0.,
            voice_note: None,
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

    /// Whether it thinks with its own Claude brain (an Anthropic key is set)
    /// rather than only through Claude Code.
    fn smart(&self) -> bool {
        secrets::api_key().is_some()
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        self.setup = Setup::Checking;
        let session = self.ctx.server.session.clone();
        let fut = io(cx, async move { claude_code::detect(&session).await });
        cx.spawn(async move |this, cx| {
            let res = fut.await;
            let _ = this.update(cx, |a, cx| {
                a.setup = match res {
                    Ok(Ok(Some(i))) => Setup::Ready(i),
                    Ok(Ok(None)) => Setup::Missing,
                    Ok(Err(e)) | Err(e) => Setup::Failed(e.to_string()),
                };
                a.status = "Ready".into();
                // A new brain picks up Claude Code if it just appeared.
                if a.items.is_empty() {
                    a.agent = None;
                }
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

    fn work_dir(&self, cx: &App) -> String {
        cx.global::<AppSettings>()
            .assistant_dir
            .clone()
            .filter(|d| d.starts_with('/'))
            .unwrap_or_else(|| self.ctx.server.home.clone())
    }

    // ----- sending -----

    fn send(&mut self, text: String, cx: &mut Context<Self>) {
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        // A spoken or typed yes/no answers a waiting question.
        if let Some(allow) = yes_or_no(&text) {
            if let Some(&key) = self.asks.keys().max() {
                self.items.push(ChatItem::User(text));
                self.answer(key, allow, cx);
                return;
            }
        }
        if self.busy {
            self.voice_note = Some("Still working on the last one. Press Stop to cut in.".into());
            cx.notify();
            return;
        }
        self.items.push(ChatItem::User(text.clone()));
        self.busy = true;
        self.turn_start = self.items.len();
        self.status = "Thinking".into();
        if self.smart() {
            self.send_to_claude(text, cx);
        } else {
            match &mut self.live {
                Live::On(_) => self.say(text, cx),
                Live::Starting => self.pending = Some(text),
                Live::Off => {
                    self.pending = Some(text);
                    self.start(cx);
                }
            }
        }
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    fn send_to_claude(&mut self, text: String, cx: &mut Context<Self>) {
        let agent = match self.agent.clone() {
            Some(a) => a,
            None => {
                let key = secrets::api_key().unwrap_or_default();
                let model = cx
                    .global::<AppSettings>()
                    .claude_model
                    .clone()
                    .unwrap_or_else(|| ai::DEFAULT_MODEL.to_string());
                let persona = Persona::Assistant {
                    name: Self::name(cx),
                    person: None,
                    claude_code: match &self.setup {
                        Setup::Ready(i) => Some(i.path.clone()),
                        _ => None,
                    },
                    work_dir: self.work_dir(cx),
                };
                match Agent::with_persona(&key, &model, &self.ctx.server, persona) {
                    Ok(a) => {
                        let a = Arc::new(ai::AsyncMutex::new(a));
                        self.agent = Some(a.clone());
                        a
                    }
                    Err(e) => {
                        self.busy = false;
                        self.items.push(ChatItem::Note {
                            error: true,
                            text: e.to_string(),
                        });
                        cx.notify();
                        return;
                    }
                }
            }
        };
        let (tx, mut rx) = ai::mpsc::unbounded_channel();
        let server = self.ctx.server.clone();
        let fut = io(cx, async move {
            agent.lock().await.turn(&server, text, &tx).await;
        });
        cx.background_spawn(fut).detach();
        cx.spawn(async move |this, cx| {
            while let Some(ev) = rx.recv().await {
                let done = matches!(ev, AgentEvent::Done | AgentEvent::Failed(_));
                if this.update(cx, |a, cx| a.on_agent(ev, cx)).is_err() || done {
                    break;
                }
            }
        })
        .detach();
    }

    fn on_agent(&mut self, ev: AgentEvent, cx: &mut Context<Self>) {
        match ev {
            AgentEvent::Text(t) => {
                ChatItem::push_text(&mut self.items, &t);
                self.status = "Answering".into();
            }
            AgentEvent::ToolStarted { id, title } => {
                self.status = SharedString::from(title.clone());
                self.items.push(ChatItem::Tool {
                    id,
                    title,
                    state: ToolState::Running,
                    output: String::new(),
                    open: false,
                });
            }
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
                self.asks.insert(key, Pending::Api(reply));
                self.status = "Waiting for you".into();
                self.items.push(ChatItem::Ask {
                    key,
                    title: title.clone(),
                    detail,
                    state: AskState::Waiting,
                });
                self.speak_line(format!("Can I {}? Say yes or no.", lower_first(&title)), cx);
            }
            AgentEvent::NeedSudo { reason, reply } => {
                let rx = self.ctx.elevate(reason, cx);
                cx.background_spawn(async move {
                    let _ = reply.send(rx.await.unwrap_or(false));
                })
                .detach();
            }
            AgentEvent::Desktop { command, reply } => {
                let ctx = self.ctx.clone();
                let _ = self.window.update(cx, |_, window, cx| {
                    ctx.desktop_command(command, reply, window, cx)
                });
            }
            AgentEvent::Mood { mood, note } => {
                self.mood = Some((mood, note));
            }
            AgentEvent::Done => {
                self.busy = false;
                self.status = "Ready".into();
                self.finish_turn(cx);
            }
            AgentEvent::Failed(msg) => {
                self.busy = false;
                self.status = "Ready".into();
                self.items.push(ChatItem::Note {
                    error: true,
                    text: msg,
                });
            }
        }
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    // ----- Claude Code only -----

    fn start(&mut self, cx: &mut Context<Self>) {
        let Setup::Ready(inst) = self.setup.clone() else {
            self.busy = false;
            self.items.push(ChatItem::Note {
                error: true,
                text: "Claude Code isn't ready on this server yet.".into(),
            });
            cx.notify();
            return;
        };
        if !matches!(self.live, Live::Off) {
            return;
        }
        self.live = Live::Starting;
        self.status = "Starting Claude Code".into();
        let name = Self::name(cx);
        let opts = StartOptions {
            dir: self.work_dir(cx),
            resume: self.session_id.clone(),
            model: None,
            api_key: if self.use_key {
                secrets::api_key()
            } else {
                None
            },
            append_system: Some(format!(
                "You are {name}, the assistant inside Fenestra, a desktop app that shows this Ubuntu server as a \
                 Windows 11-style desktop. The person talks to you from that desktop, often by voice, and your \
                 replies may be read aloud: keep them short and plain, in the person's language. You run on the \
                 server itself as the signed-in user."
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
                    a.status = "Thinking".into();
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
                if this.update(cx, |a, cx| a.on_code(ev, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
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

    fn on_code(&mut self, ev: CcEvent, cx: &mut Context<Self>) {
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
                self.asks.insert(key, Pending::Code(request_id, input));
                self.status = "Waiting for you".into();
                self.items.push(ChatItem::Ask {
                    key,
                    title: title.clone(),
                    detail,
                    state: AskState::Waiting,
                });
                self.speak_line(format!("Can I {}? Say yes or no.", lower_first(&title)), cx);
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
                self.finish_turn(cx);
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

    // ----- shared -----

    fn stop(&mut self, cx: &mut Context<Self>) {
        if let Live::On(cc) = &mut self.live {
            cc.interrupt();
        }
        for (_, p) in self.asks.drain() {
            match p {
                Pending::Api(tx) => {
                    let _ = tx.send(false);
                }
                Pending::Code(rid, input) => {
                    if let Live::On(cc) = &mut self.live {
                        cc.answer(&rid, false, &input);
                    }
                }
            }
        }
        for it in &mut self.items {
            if let ChatItem::Ask { state, .. } = it {
                if *state == AskState::Waiting {
                    *state = AskState::Denied;
                }
            }
        }
        self.stop_voice();
        self.status = "Stopping".into();
        cx.notify();
    }

    fn new_chat(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            self.stop(cx);
        }
        if let Live::On(cc) = &self.live {
            cc.close();
        }
        self.live = Live::Off;
        self.agent = None;
        self.session_id = None;
        self.items.clear();
        self.asks.clear();
        self.busy = false;
        self.cost = 0.;
        self.mood = None;
        self.status = "Ready".into();
        cx.notify();
    }

    fn answer(&mut self, key: usize, allow: bool, cx: &mut Context<Self>) {
        match self.asks.remove(&key) {
            Some(Pending::Api(tx)) => {
                let _ = tx.send(allow);
            }
            Some(Pending::Code(rid, input)) => {
                if let Live::On(cc) = &mut self.live {
                    cc.answer(&rid, allow, &input);
                }
            }
            None => {}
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
        if matches!(self.voice, Voice::Speaking(_)) {
            self.stop_voice();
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

    /// The turn is over: read the reply out loud if voice is on.
    fn finish_turn(&mut self, cx: &mut Context<Self>) {
        let reply: Vec<String> = self.items[self.turn_start.min(self.items.len())..]
            .iter()
            .filter_map(|i| match i {
                ChatItem::Reply(r) => Some(r.clone()),
                _ => None,
            })
            .collect();
        let text = reply.join("\n\n");
        if !text.trim().is_empty() {
            self.speak_line(text, cx);
        } else if self.hands_free(cx) {
            self.listen(cx);
        }
    }

    // ----- voice -----

    fn hands_free(&self, cx: &App) -> bool {
        cx.global::<AppSettings>().hands_free
    }

    fn stop_voice(&mut self) {
        if let Voice::Speaking(p) = &self.voice {
            p.stop();
        }
        self.voice = Voice::Idle;
        self.level = 0.;
    }

    /// The mic button and Ctrl+Shift+Space.
    pub fn toggle_listen(&mut self, cx: &mut Context<Self>) {
        match self.voice {
            Voice::Listening(_) => self.finish_listening(cx),
            Voice::Transcribing => {}
            Voice::Speaking(_) => {
                self.stop_voice();
                self.listen(cx);
            }
            Voice::Idle => self.listen(cx),
        }
    }

    fn listen(&mut self, cx: &mut Context<Self>) {
        if secrets::get(Key::OpenAi).is_none() {
            self.voice_note = Some(
                "Add your OpenAI key in Settings > AI assistant so I can hear you (Whisper)."
                    .into(),
            );
            cx.notify();
            return;
        }
        match Recorder::start() {
            Ok(r) => {
                self.voice = Voice::Listening(r);
                self.voice_note = None;
                self.status = "Listening".into();
                self.tick(cx);
            }
            Err(e) => {
                self.voice_note = Some(e.to_string());
            }
        }
        cx.notify();
    }

    /// Watches the microphone or the speaker while either is busy.
    fn tick(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(70))
                .await;
            let go_on = this.update(cx, |a, cx| a.on_tick(cx)).unwrap_or(false);
            if !go_on {
                break;
            }
        })
        .detach();
    }

    fn on_tick(&mut self, cx: &mut Context<Self>) -> bool {
        match &self.voice {
            Voice::Listening(r) => {
                self.level = r.level();
                let heard = r.heard_speech();
                let quiet = r.quiet_for();
                let elapsed = r.elapsed();
                cx.notify();
                if heard && quiet > Duration::from_millis(1300) || elapsed > Duration::from_secs(90)
                {
                    self.finish_listening(cx);
                    return false;
                }
                if !heard && elapsed > Duration::from_secs(8) {
                    self.voice = Voice::Idle;
                    self.level = 0.;
                    self.status = "Ready".into();
                    self.voice_note =
                        Some("I didn't hear anything. Press the mic to try again.".into());
                    cx.notify();
                    return false;
                }
                true
            }
            Voice::Speaking(p) => {
                if p.is_playing() {
                    let t = (std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis())
                        .unwrap_or(0)
                        % 600) as f32
                        / 600.;
                    self.level = 0.04 + 0.05 * (t * TAU).sin().abs();
                    cx.notify();
                    true
                } else {
                    self.voice = Voice::Idle;
                    self.level = 0.;
                    if self.hands_free(cx) && !self.busy || !self.asks.is_empty() {
                        self.listen(cx);
                    }
                    cx.notify();
                    false
                }
            }
            _ => false,
        }
    }

    fn finish_listening(&mut self, cx: &mut Context<Self>) {
        let Voice::Listening(r) = std::mem::replace(&mut self.voice, Voice::Transcribing) else {
            return;
        };
        self.level = 0.;
        self.status = "Writing down what you said".into();
        let heard = r.heard_speech();
        let wav = r.finish();
        if !heard {
            self.voice = Voice::Idle;
            self.status = "Ready".into();
            cx.notify();
            return;
        }
        let key = secrets::get(Key::OpenAi).unwrap_or_default();
        let lang = cx.global::<AppSettings>().voice_language.clone();
        let fut = io(cx, async move {
            voice::transcribe(&key, wav, Some(lang.as_str()).filter(|l| !l.is_empty())).await
        });
        cx.spawn(async move |this, cx| {
            let res = fut.await;
            let _ = this.update(cx, |a, cx| {
                a.voice = Voice::Idle;
                a.status = "Ready".into();
                match res {
                    Ok(Ok(text)) if !text.trim().is_empty() => a.send(text, cx),
                    Ok(Ok(_)) => a.voice_note = Some("I couldn't make that out.".into()),
                    Ok(Err(e)) | Err(e) => a.voice_note = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Says something out loud, if voice replies are on and a key is set.
    fn speak_line(&mut self, text: String, cx: &mut Context<Self>) {
        let s = cx.global::<AppSettings>().clone();
        let Some(key) = secrets::get(Key::OpenAi).filter(|_| s.speak_replies) else {
            if s.hands_free && !self.busy {
                self.listen(cx);
            }
            return;
        };
        if matches!(self.voice, Voice::Listening(_) | Voice::Transcribing) {
            return;
        }
        self.stop_voice();
        let tone = voice::tone_for(self.mood.as_ref().map(|m| m.0.as_str()).unwrap_or(""));
        let voice_name = if s.voice.is_empty() {
            voice::DEFAULT_VOICE.to_string()
        } else {
            s.voice.clone()
        };
        let fut = io(cx, async move {
            voice::speak(&key, &text, &voice_name, tone).await
        });
        cx.spawn(async move |this, cx| {
            let res = fut.await;
            let _ = this.update(cx, |a, cx| match res {
                Ok(Ok(wav)) => {
                    if matches!(a.voice, Voice::Idle) {
                        a.voice = Voice::Speaking(Player::play(wav));
                        a.tick(cx);
                        cx.notify();
                    }
                }
                Ok(Err(e)) | Err(e) => {
                    a.voice_note = Some(format!("Couldn't speak the reply: {e}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_lowercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

fn mood_color(mood: &str) -> Rgba {
    match mood {
        "stressed" | "frustrated" | "angry" => gpui::rgb(0xffb36b),
        "sad" | "tired" => gpui::rgb(0x9db4ff),
        "happy" | "excited" => gpui::rgb(0x5ef0a8),
        "confused" => gpui::rgb(0xc8a6ff),
        _ => gpui::rgb(0x7fb6c4),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum OrbMode {
    Idle,
    Listening,
    Thinking,
    Speaking,
}

/// The animated rings at the top of the panel. They spin while it thinks,
/// swell with your voice while it listens, and pulse while it speaks.
fn orb(mode: OrbMode, level: f32, size: f32) -> impl IntoElement {
    div().size(px(size)).flex_none().child(
        canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window, _| {
                let c = bounds.center();
                let scale = size / 76.;
                let speed = match mode {
                    OrbMode::Thinking => 1800,
                    OrbMode::Idle => 9000,
                    _ => 4200,
                };
                let t = (std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0)
                    % speed as u128) as f32
                    / speed as f32;
                let swell = 1.0 + (level * 9.).min(0.45);
                let (outer, inner) = match mode {
                    OrbMode::Listening => (0x5ef0a8cc, 0xb8ffd9ee),
                    OrbMode::Speaking => (0x38d9f5ee, 0xe6fbffff),
                    _ => (0x38d9f5cc, 0x7ff3ffee),
                };
                let arc =
                    |r: f32, start: f32, sweep: f32, w: f32, color: u32, window: &mut Window| {
                        let mut b = PathBuilder::stroke(px(w * scale));
                        let steps = 32;
                        for s in 0..=steps {
                            let a = start + sweep * s as f32 / steps as f32;
                            let pt =
                                point(c.x + px(r * scale * a.cos()), c.y + px(r * scale * a.sin()));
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
                    arc(34. * swell.min(1.1), a, TAU / 4.5, 2.5, outer, window);
                }
                for k in 0..4 {
                    let a = -t * TAU * 1.6 + k as f32 * TAU / 4.;
                    arc(25. * swell, a, TAU / 7., 3.5, inner, window);
                }
                arc(16. * swell, 0., TAU, 1.5, 0x38d9f566, window);
                if mode == OrbMode::Listening || mode == OrbMode::Speaking {
                    arc(9. * swell, 0., TAU, 4.0, inner, window);
                }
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
        let smart = self.smart();
        let has_voice = secrets::get(Key::OpenAi).is_some();
        let settings = cx.global::<AppSettings>().clone();
        let hover = gpui::rgba(0x38d9f522);
        let small_btn = |id: &'static str, label: SharedString, on: bool| {
            div()
                .id(id)
                .h(px(28.))
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(14.))
                .border_1()
                .border_color(if on { p.accent } else { p.card_border })
                .when(on, |d| d.bg(gpui::rgba(0x38d9f522)))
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
        let mode = match self.voice {
            Voice::Listening(_) => OrbMode::Listening,
            Voice::Speaking(_) => OrbMode::Speaking,
            Voice::Transcribing => OrbMode::Thinking,
            Voice::Idle if self.busy => OrbMode::Thinking,
            Voice::Idle => OrbMode::Idle,
        };

        let header = div()
            .px(px(18.))
            .pt(px(18.))
            .pb(px(12.))
            .flex()
            .items_center()
            .gap(px(14.))
            .child(orb(mode, self.level, 76.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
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
                            .child(div().size(px(7.)).rounded_full().bg(match mode {
                                OrbMode::Listening => p.success,
                                OrbMode::Idle => p.success,
                                _ => p.accent,
                            }))
                            .child(div().truncate().child(self.status.clone()))
                            .when(self.cost > 0., |d| d.child(format!("· ${:.2}", self.cost))),
                    )
                    .when_some(self.mood.clone(), |d, (mood, note)| {
                        let c = mood_color(&mood);
                        d.child(
                            div()
                                .mt(px(2.))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .text_size(px(11.))
                                .text_color(c)
                                .child(div().size(px(6.)).rounded_full().bg(c))
                                .child(div().truncate().child(if note.is_empty() {
                                    format!("You sound {mood}")
                                } else {
                                    note
                                })),
                        )
                    }),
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

        let empty = self.items.is_empty();
        let mut body = div().flex_1().min_h_0().flex().flex_col();
        match &self.setup {
            Setup::Checking => {
                body = body.child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(chat::thinking_dots(p.accent)),
                );
            }
            Setup::Missing | Setup::Installing | Setup::Failed(_) if !smart || empty => {
                let installing = self.setup == Setup::Installing;
                let failed = match &self.setup {
                    Setup::Failed(e) => Some(e.clone()),
                    _ => None,
                };
                if smart {
                    body = body.child(self.greeting(&name, smart, has_voice, p, cx));
                }
                body = body.child(
                    div()
                        .mx(px(18.))
                        .my(px(8.))
                        .p(px(14.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(p.card_border)
                        .bg(p.card)
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .child(div().text_size(px(13.)).text_color(p.muted).child(if smart {
                            "Claude Code isn't on this server yet. Install it and I can hand bigger server jobs to it. Fenestra uses Anthropic's installer, for your user only (no sudo)."
                        } else {
                            "I run on Claude Code, which isn't on this server yet. Fenestra can install it with Anthropic's installer, for your user only (no sudo). Or add an Anthropic API key in the Claude app and I'll think for myself."
                        }))
                        .when_some(failed, |d, e| {
                            d.child(div().text_size(px(12.)).text_color(p.danger).child(e))
                        })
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
                                .child(
                                    small_btn("hud-recheck", "Check again".into(), false)
                                        .on_click(cx.listener(|this, _, _, cx| this.check(cx))),
                                )
                                .into_any_element()
                        }),
                );
            }
            _ => {
                if empty {
                    body = body.child(self.greeting(&name, smart, has_voice, p, cx));
                }
            }
        }
        let can_talk = smart || matches!(self.setup, Setup::Ready(_));
        if !matches!(self.setup, Setup::Checking) {
            body = body.child(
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
            );
        }

        let listening = matches!(self.voice, Voice::Listening(_));
        let mic_color = if listening { p.success } else { p.accent };
        let level = self.level;
        let mic = div()
            .id("hud-mic")
            .size(px(56.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .border_2()
            .border_color(mic_color)
            .bg(if listening {
                gpui::rgba(0x5ef0a833)
            } else {
                gpui::rgba(0x38d9f51a)
            })
            .when(listening, |d| {
                d.shadow(vec![gpui::BoxShadow {
                    color: gpui::hsla(0.42, 0.8, 0.6, 0.25 + (level * 6.).min(0.5)),
                    offset: point(px(0.), px(0.)),
                    blur_radius: px(10. + level * 300.),
                    spread_radius: px(2. + level * 60.),
                }])
            })
            .hover(move |s| s.bg(gpui::rgba(0x38d9f533)))
            .cursor_pointer()
            .child(glyph(
                if listening { "stop" } else { "mic" },
                22.,
                mic_color,
            ))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_listen(cx)));

        let composer = div()
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .border_t_1()
            .border_color(p.card_border)
            .when_some(self.voice_note.clone(), |d, n| {
                d.child(div().text_size(px(12.)).text_color(p.muted).child(n))
            })
            .child(
                div().flex().items_center().gap(px(12.)).child(mic).child(
                    div()
                        .flex_1()
                        .px(px(12.))
                        .min_h(px(40.))
                        .flex()
                        .items_center()
                        .rounded(px(20.))
                        .bg(gpui::rgba(0x02080ccc))
                        .border_1()
                        .border_color(p.card_border)
                        .text_color(p.text)
                        .child(div().flex_1().child(self.input.clone())),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(
                        small_btn("hud-new", "New chat".into(), false)
                            .on_click(cx.listener(|this, _, _, cx| this.new_chat(cx))),
                    )
                    .when(self.busy || matches!(self.voice, Voice::Speaking(_)), |d| {
                        d.child(
                            small_btn("hud-stop", "Stop".into(), false)
                                .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
                        )
                    })
                    .child(div().flex_1())
                    .when(has_voice, |d| {
                        d.child(
                            small_btn("hud-speak", "Voice replies".into(), settings.speak_replies)
                                .on_click(cx.listener(|_, _, _, cx| {
                                    crate::app::update_settings(cx, |s| {
                                        s.speak_replies = !s.speak_replies
                                    });
                                })),
                        )
                        .child(
                            small_btn("hud-hands", "Hands-free".into(), settings.hands_free)
                                .on_click(cx.listener(|_, _, _, cx| {
                                    crate::app::update_settings(cx, |s| {
                                        s.hands_free = !s.hands_free
                                    });
                                })),
                        )
                    }),
            );
        let _ = window;
        div()
            .id("assistant")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(gpui::rgb(0x050d14))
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
            .when(can_talk, |d| d.child(composer))
            .with_animation(
                "hud-in",
                Animation::new(Duration::from_millis(220)).with_easing(gpui::ease_out_quint()),
                |el, d| el.opacity(d),
            )
    }
}

impl Assistant {
    fn greeting(
        &self,
        name: &str,
        smart: bool,
        has_voice: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let host = self.ctx.server.info.hostname.clone();
        let use_key = self.use_key;
        let has_key = secrets::api_key().is_some();
        let small = |id: &'static str, label: String| {
            div()
                .id(id)
                .h(px(28.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(px(14.))
                .border_1()
                .border_color(p.card_border)
                .text_size(px(12.))
                .text_color(p.text)
                .hover(|s| s.bg(gpui::rgba(0x38d9f522)))
                .cursor_pointer()
                .child(label)
        };
        let ideas: [&str; 4] = [
            "Snap Terminal to the left and open my logs on the right",
            "How is the server doing?",
            "Switch to light mode",
            "Set up nginx for my site",
        ];
        div()
            .px(px(22.))
            .py(px(10.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(div().text_size(px(15.)).text_color(p.text).child(if smart {
                format!("Hi, I'm {name}. I run this desktop and {host} for you. Talk to me or type.")
            } else {
                format!("Hi, I'm {name}. I work right on {host} through Claude Code.")
            }))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(p.muted)
                    .child(match (smart, has_voice) {
                        (true, true) => "I ask before every change. Press the mic or Ctrl+Shift+Space and just talk.",
                        (true, false) => "I ask before every change. To talk to me, add an OpenAI key for Whisper in Settings > AI assistant.",
                        (false, _) => "I ask before every change. Add an Anthropic API key in the Claude app and I can also run the desktop itself.",
                    }),
            )
            .when(smart, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .children(ideas.iter().enumerate().map(|(i, s)| {
                            let s = s.to_string();
                            div()
                                .id(("hud-idea", i))
                                .px(px(12.))
                                .py(px(7.))
                                .rounded(px(6.))
                                .bg(p.card)
                                .border_1()
                                .border_color(p.card_border)
                                .text_size(px(12.))
                                .text_color(p.text)
                                .hover(|st| st.bg(gpui::rgba(0x38d9f522)))
                                .cursor_pointer()
                                .child(format!("“{s}”"))
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.send(s.clone(), cx)),
                                )
                        })),
                )
            })
            .when(!smart && matches!(self.setup, Setup::Ready(_)), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .child(
                            small("hud-signin", "Sign in to Claude Code".into())
                                .on_click(cx.listener(|this, _, _, cx| this.sign_in(cx))),
                        )
                        .when(has_key, |d| {
                            d.child(
                                small(
                                    "hud-usekey",
                                    if use_key {
                                        "Using your API key ✓".into()
                                    } else {
                                        "Use your API key".into()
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
            })
    }
}

#[cfg(test)]
mod tests {
    use super::yes_or_no;

    #[test]
    fn hears_yes_and_no() {
        assert_eq!(yes_or_no("Yes."), Some(true));
        assert_eq!(yes_or_no("haan kar do"), Some(true));
        assert_eq!(yes_or_no("go ahead"), Some(true));
        assert_eq!(yes_or_no("No, don't"), Some(false));
        assert_eq!(yes_or_no("नहीं"), Some(false));
        assert_eq!(
            yes_or_no("yes please restart nginx and then check the logs"),
            None
        );
        assert_eq!(yes_or_no("show me the logs"), None);
    }
}
