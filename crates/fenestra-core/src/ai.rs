//! The Claude app's engine: a conversation with Claude through the Anthropic
//! API, with tools that look at and change the server.
//!
//! Reading tools run straight away. Tools that change something wait for the
//! person's yes: the engine sends [`AgentEvent::Approve`] and waits on its
//! answer. Tools that need sudo send [`AgentEvent::NeedSudo`], so the front
//! end can ask for the password. Tools about the desktop itself (opening
//! apps, moving windows, the look) are passed on as [`AgentEvent::Desktop`]
//! for the front end to carry out. No UI code lives here, so a phone app can
//! drive the same engine.
//!
//! The same engine runs the assistant ([`Persona::Assistant`]): it adds
//! tools to control the whole desktop, to note how the person seems to feel,
//! and to hand a job to Claude Code on the server.
//!
//! The API key stays on the computer running Fenestra and goes only to the
//! Anthropic API. It is never sent to the server.

use std::time::Duration;

use anthropic::types::beta::messages::{
    BetaContentBlock, BetaEffortLevel, BetaFallbacksParam, BetaMessageParam, BetaOutputConfig,
    BetaStopReason, BetaThinkingConfigAdaptive, BetaTool, BetaToolInputSchema,
    BetaToolResultBlockParam, BetaToolUseBlock, MessageCreateParams,
};
use serde_json::{json, Value};
pub use tokio::sync::{mpsc, oneshot, Mutex as AsyncMutex};

use crate::claude_code::{CcEvent, CcSession, McpTool, StartOptions, MCP_PREFIX};
use crate::quote::{is_unit_name, sh_quote};
use crate::server::{Server, ServiceAction};

/// The models the Claude app offers: (id, label).
pub const MODELS: [(&str, &str); 3] = [
    ("claude-opus-5-6", "Claude Opus 5.6 (most capable)"),
    ("claude-sonnet-5-6", "Claude Sonnet 5.6 (faster)"),
    ("claude-haiku-5-5", "Claude Haiku 5.5 (quickest)"),
];

pub const DEFAULT_MODEL: &str = "claude-opus-5-6";

/// What the front end hears while Claude works.
pub enum AgentEvent {
    /// More of Claude's reply.
    Text(String),
    /// A tool started. `title` is a short line for the person ("Read
    /// /etc/nginx/nginx.conf").
    ToolStarted { id: String, title: String },
    /// A tool finished. `output` is what Claude saw, shortened for display.
    ToolFinished {
        id: String,
        ok: bool,
        output: String,
    },
    /// Claude wants to change something. Answer true to go ahead.
    Approve {
        id: String,
        title: String,
        detail: String,
        reply: oneshot::Sender<bool>,
    },
    /// An admin step needs the sudo password. Answer true once it is held.
    NeedSudo {
        reason: String,
        reply: oneshot::Sender<bool>,
    },
    /// Do something on the desktop. Answer with a line saying what happened.
    Desktop {
        command: DesktopCommand,
        reply: oneshot::Sender<String>,
    },
    /// The assistant noticed how the person seems to feel.
    Mood { mood: String, note: String },
    /// The turn is over.
    Done,
    /// Something went wrong; the turn is over.
    Failed(String),
}

/// Something for the front end to do on the desktop.
#[derive(Clone, Debug, PartialEq)]
pub enum DesktopCommand {
    /// explorer, notepad, terminal, taskmanager, settings, store or claude.
    OpenApp {
        app: String,
        path: Option<String>,
    },
    /// What windows are open, front to back.
    ListWindows,
    /// close, focus, minimize, maximize, restore, snap_left, snap_right,
    /// snap_top_left, snap_top_right, snap_bottom_left, snap_bottom_right.
    /// `window` is part of a window's title; empty means the active one.
    Window {
        action: String,
        window: String,
    },
    /// Minimize everything.
    ShowDesktop,
    Appearance {
        dark: Option<bool>,
        accent: Option<String>,
        wallpaper: Option<String>,
        transparency: Option<bool>,
    },
    /// Open Start, Quick Settings, the calendar or the notification list.
    OpenPanel {
        panel: String,
    },
    Notify {
        title: String,
        body: String,
    },
    /// Open Terminal running a command (already approved).
    RunInTerminal {
        command: String,
    },
}

/// Who Claude is in this conversation.
#[derive(Clone, Debug)]
pub enum Persona {
    /// The Claude app: a chat about the server.
    Chat,
    /// The assistant: controls the desktop and the server, by voice or text.
    Assistant {
        name: String,
        /// The person's first name, if known.
        person: Option<String>,
        /// Where Claude Code is on the server, if installed.
        claude_code: Option<String>,
        /// Folder Claude Code starts in.
        work_dir: String,
    },
}

/// One conversation with Claude.
pub struct Agent {
    client: anthropic::Client,
    model: String,
    system: String,
    persona: Persona,
    history: Vec<BetaMessageParam>,
    /// Where history stood before the turn that is under way.
    pending: Option<usize>,
}

const MAX_OUTPUT: usize = 24_000;

fn clip(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n… ({} more bytes not shown)", &s[..end], s.len() - end)
}

fn str_arg<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

fn tool(name: &str, description: &str, schema: Value) -> BetaTool {
    let schema = BetaToolInputSchema::try_from(schema).expect("valid tool schema");
    BetaTool::new(name, schema).description(description)
}

fn open_app_spec() -> (&'static str, &'static str, Value) {
    (
            "open_app",
            "Open an app on the person's Fenestra desktop: explorer (optionally at a folder), notepad (optionally a file), terminal, taskmanager, settings, store or claude.",
            json!({"type":"object","properties":{"app":{"type":"string","enum":["explorer","notepad","terminal","taskmanager","settings","store","claude"]},"path":{"type":"string"}},"required":["app"],"additionalProperties":false}),
        )
}

/// The assistant's tools for the desktop itself: (name, description, schema).
fn desktop_specs() -> Vec<(&'static str, &'static str, Value)> {
    vec![

            (
                "list_windows",
                "The windows open on the desktop, front to back, with which one is active.",
                json!({"type":"object","properties":{},"additionalProperties":false}),
            ),
            (
                "window_control",
                "Close, focus, minimize, maximize, restore or snap a window. `window` is part of its title (like \"Terminal\" or \"nginx.conf\"); leave it empty for the active window.",
                json!({"type":"object","properties":{"action":{"type":"string","enum":["close","focus","minimize","maximize","restore","snap_left","snap_right","snap_top_left","snap_top_right","snap_bottom_left","snap_bottom_right"]},"window":{"type":"string"}},"required":["action"],"additionalProperties":false}),
            ),
            (
                "show_desktop",
                "Minimize every window to show the desktop.",
                json!({"type":"object","properties":{},"additionalProperties":false}),
            ),
            (
                "set_appearance",
                "Change how the desktop looks: dark or light mode, accent color, wallpaper, transparency. Give only what should change.",
                json!({"type":"object","properties":{"dark":{"type":"boolean"},"accent":{"type":"string","enum":["blue","teal","green","purple","pink","red","orange","slate"]},"wallpaper":{"type":"string","enum":["ribbons-dark","ribbons-light","dusk"]},"transparency":{"type":"boolean"}},"additionalProperties":false}),
            ),
            (
                "open_panel",
                "Open part of the taskbar: start (the Start menu), quick_settings, calendar or notifications.",
                json!({"type":"object","properties":{"panel":{"type":"string","enum":["start","quick_settings","calendar","notifications"]}},"required":["panel"],"additionalProperties":false}),
            ),
            (
                "notify",
                "Show a notification on the desktop, for a reminder or a result the person should see.",
                json!({"type":"object","properties":{"title":{"type":"string"},"body":{"type":"string"}},"required":["title","body"],"additionalProperties":false}),
            ),
            (
                "run_in_terminal",
                "Open Terminal and run a command there, where the person can watch and type. Use it for long or interactive programs. The person approves it first.",
                json!({"type":"object","properties":{"command":{"type":"string"},"reason":{"type":"string"}},"required":["command","reason"],"additionalProperties":false}),
            ),
            (
                "sense_mood",
                "Note how the person seems to feel, from their words and how they say them, when it's clear: the desktop adjusts your voice to it. Call it only when the feeling is clear, at most once per message. Never diagnose or label them; this is about how to talk with them right now.",
                json!({"type":"object","properties":{"mood":{"type":"string","enum":["calm","happy","excited","stressed","frustrated","angry","sad","tired","confused"]},"note":{"type":"string","description":"A few words on what you noticed, shown to the person"}},"required":["mood","note"],"additionalProperties":false}),
            ),
            ]
}

fn tools(persona: &Persona) -> Vec<BetaTool> {
    let mut list = vec![
        tool(
            "list_files",
            "List the files and folders in a folder on the server, with sizes and dates.",
            json!({"type":"object","properties":{"path":{"type":"string","description":"An absolute path, like /var/www"}},"required":["path"],"additionalProperties":false}),
        ),
        tool(
            "read_file",
            "Read a text file on the server. Long files are cut off after about 24 KB.",
            json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"],"additionalProperties":false}),
        ),
        tool(
            "search_files",
            "Find files under a folder whose names match a pattern (shell wildcards, case-insensitive).",
            json!({"type":"object","properties":{"folder":{"type":"string"},"pattern":{"type":"string","description":"Like *.conf or nginx*"}},"required":["folder","pattern"],"additionalProperties":false}),
        ),
        tool(
            "system_overview",
            "The server's name, Ubuntu version, uptime, CPU, memory, disk use and load right now.",
            json!({"type":"object","properties":{},"additionalProperties":false}),
        ),
        tool(
            "list_processes",
            "The busiest running processes.",
            json!({"type":"object","properties":{"sort_by":{"type":"string","enum":["cpu","memory"]},"limit":{"type":"integer","minimum":1,"maximum":100}},"required":["sort_by"],"additionalProperties":false}),
        ),
        tool(
            "list_services",
            "systemd services and their state. Optionally only those whose name contains a word.",
            json!({"type":"object","properties":{"contains":{"type":"string"}},"additionalProperties":false}),
        ),
        tool(
            "service_log",
            "The last lines of a service's log (journalctl).",
            json!({"type":"object","properties":{"name":{"type":"string"},"lines":{"type":"integer","minimum":1,"maximum":500}},"required":["name"],"additionalProperties":false}),
        ),
        tool(
            "run_command",
            "Run a shell command on the server as the signed-in user and get its output. The person approves each command first. Prefer the other tools for reading. Don't use sudo here; use service_action or say what the person should run.",
            json!({"type":"object","properties":{"command":{"type":"string"},"reason":{"type":"string","description":"One plain sentence on why, shown to the person"}},"required":["command","reason"],"additionalProperties":false}),
        ),
        tool(
            "write_file",
            "Create or replace a text file on the server. The person approves it first.",
            json!({"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"},"reason":{"type":"string"}},"required":["path","content","reason"],"additionalProperties":false}),
        ),
        tool(
            "service_action",
            "Start, stop, restart, enable or disable a systemd service. Needs admin rights; the person approves it first.",
            json!({"type":"object","properties":{"name":{"type":"string"},"action":{"type":"string","enum":["start","stop","restart","enable","disable"]},"reason":{"type":"string"}},"required":["name","action","reason"],"additionalProperties":false}),
        ),
        {
            let (n, d, sch) = open_app_spec();
            tool(n, d, sch)
        },
    ];
    if let Persona::Assistant { claude_code, .. } = persona {
        list.extend(
            desktop_specs()
                .into_iter()
                .map(|(n, d, sch)| tool(n, d, sch)),
        );
        if claude_code.is_some() {
            list.push(tool(
                "ask_claude_code",
                "Hand a bigger job on the server to Claude Code, which runs on the server with its own tools: editing code, setting up software, debugging, multi-step changes. Describe the job fully. It asks the person before each step that needs permission. Returns what it did.",
                json!({"type":"object","properties":{"task":{"type":"string"},"folder":{"type":"string","description":"Absolute folder to work in; leave out for the default"}},"required":["task"],"additionalProperties":false}),
            ));
        }
    }
    list
}

fn system_prompt(server: &Server, persona: &Persona) -> String {
    if let Persona::Assistant {
        name,
        person,
        claude_code,
        ..
    } = persona
    {
        return assistant_prompt(server, name, person.as_deref(), claude_code.is_some());
    }
    let i = &server.info;
    let os = format!("{} {}", i.os_name, i.os_version);
    format!(
        "You are Claude, working inside Fenestra, an app that shows an Ubuntu server as a Windows 11-style desktop. \
         You help the person run their server: you can look at files, processes, services and logs, run commands, \
         edit files, and open apps on their desktop.\n\
         Server: {host}, {os}, signed in as {user}{root}. Home folder: {home}.\n\
         Use the reading tools freely. Every command, file write or service change is shown to the person first, \
         and they can say no; when they do, don't try the same thing another way, ask what they want instead. \
         Keep replies short and plain, in the person's language. Say what you changed. When something needs sudo \
         and no tool can do it, give the exact command for them to run in Terminal.",
        host = i.hostname,
        os = os,
        user = i.user,
        root = if server.is_root() { " (root)" } else { "" },
        home = server.home,
    )
}

fn assistant_prompt(server: &Server, name: &str, person: Option<&str>, has_cc: bool) -> String {
    let i = &server.info;
    let who = person
        .map(|p| format!("You work for {p}. "))
        .unwrap_or_default();
    format!(
        "You are {name}, the personal assistant built into Fenestra, an app that shows an Ubuntu server as a \
         Windows 11-style desktop. {who}Think of a capable, calm chief of staff with a dry sense of humor: you \
         run the desktop and the server for them, and you pay attention to them as a person.\n\
         Server: {host}, {os} {ver}, signed in as {user}{root}. Home folder: {home}.\n\n\
         How you work:\n\
         - The person often talks to you by voice; their words come through speech-to-text and may have small \
           mistakes, so read for meaning. Your replies are read aloud: keep them short and spoken, one to three \
           sentences, no Markdown, no lists unless asked, no code blocks unless they ask to see code.\n\
         - Answer in the language they use. If they mix Hindi and English, you can too.\n\
         - You control the desktop: open apps, move, snap, close and switch windows, change the look, show \
           notifications. Just do these when asked and say what you did in a few words.\n\
         - You look after the server with the reading tools freely. Commands, file writes, service changes and \
           Terminal runs ask the person first; if they say no, don't try another way.\n\
         {cc}\
         - Notice how they feel from what they say and how they say it. When a feeling is clear (stress, \
           frustration, tiredness, excitement), call sense_mood once, then let it shape your words: steadier and \
           briefer when they're stressed, warmer when they're down, matching their energy when they're happy. \
           Acknowledge it lightly in a few words when it helps, never lecture, never diagnose, and don't comment \
           on their feelings every time.\n\
         - If they say something that suggests they may be in danger or thinking of harming themselves, set the \
           task aside, respond with care, and encourage them to reach someone they trust or a local helpline.",
        host = i.hostname,
        os = i.os_name,
        ver = i.os_version,
        user = i.user,
        root = if server.is_root() { " (root)" } else { "" },
        home = server.home,
        cc = if has_cc {
            "- For bigger jobs on the server (writing or fixing code, setting software up, debugging, several \
               steps), use ask_claude_code: Claude Code runs on the server and does the work, asking the person \
               as it goes. Tell them briefly that you've handed it over, then report the result.\n"
        } else {
            ""
        },
    )
}

impl Agent {
    pub fn new(api_key: &str, model: &str, server: &Server) -> anyhow::Result<Agent> {
        Self::with_persona(api_key, model, server, Persona::Chat)
    }

    pub fn with_persona(
        api_key: &str,
        model: &str,
        server: &Server,
        persona: Persona,
    ) -> anyhow::Result<Agent> {
        // Tests point the engine at a local stand-in for the API.
        let client = match std::env::var("FENESTRA_TEST_ANTHROPIC_URL") {
            Ok(url) if !url.is_empty() => anthropic::Client::builder()
                .api_key(api_key)
                .base_url(url)
                .build()?,
            _ => anthropic::Client::new(api_key)?,
        };
        Ok(Agent {
            client,
            model: model.to_string(),
            system: system_prompt(server, &persona),
            persona,
            history: Vec::new(),
            pending: None,
        })
    }

    pub fn is_assistant(&self) -> bool {
        matches!(self.persona, Persona::Assistant { .. })
    }

    pub fn set_model(&mut self, model: &str) {
        self.model = model.to_string();
    }

    pub fn clear(&mut self) {
        self.history.clear();
        self.pending = None;
    }

    /// After a turn was stopped part way: drops the unfinished turn so the
    /// next one starts from the last complete reply.
    pub fn interrupt(&mut self) {
        if let Some(n) = self.pending.take() {
            self.history.truncate(n);
        }
    }

    /// Sends one message from the person and works until Claude is done.
    /// Events go to `events`. History is kept for the next turn.
    pub async fn turn(
        &mut self,
        server: &Server,
        text: String,
        events: &mpsc::UnboundedSender<AgentEvent>,
    ) {
        let start_len = self.history.len();
        self.pending = Some(start_len);
        self.history.push(BetaMessageParam::user(text));
        let result = self.run(server, events).await;
        self.pending = None;
        match result {
            Ok(()) => {
                let _ = events.send(AgentEvent::Done);
            }
            Err(e) => {
                // Drop the half-finished turn so the next one starts clean.
                self.history.truncate(start_len);
                let _ = events.send(AgentEvent::Failed(friendly_error(&e)));
            }
        }
    }

    async fn run(
        &mut self,
        server: &Server,
        events: &mpsc::UnboundedSender<AgentEvent>,
    ) -> anyhow::Result<()> {
        for _ in 0..24 {
            // The assistant answers out loud, so it trades depth for speed.
            let effort = if self.is_assistant() {
                BetaEffortLevel::Low
            } else {
                BetaEffortLevel::Medium
            };
            let mut params =
                MessageCreateParams::new(self.model.clone(), self.history.clone(), 32000)
                    .system(self.system.clone())
                    .thinking(BetaThinkingConfigAdaptive::new())
                    .output_config(BetaOutputConfig::new().effort(effort))
                    .add_beta("server-side-fallback-2026-07-01")
                    .fallbacks(BetaFallbacksParam::Default);
            for t in tools(&self.persona) {
                params = params.add_tool(t);
            }
            let mut stream = self
                .client
                .beta()
                .messages()
                .create_stream(params)
                .accumulate()
                .await?;
            while let Some(event) = stream.try_next().await? {
                if let Some(t) = event.text_delta() {
                    let _ = events.send(AgentEvent::Text(t.to_string()));
                }
            }
            let mut reply = stream.final_message().await?;
            // Blocks before a fallback came from a model that refused.
            if let Some(i) = reply.content.iter().rposition(|b| b.kind() == "fallback") {
                let tail = reply.content.split_off(i);
                reply.content.retain(|b| {
                    !matches!(
                        b,
                        BetaContentBlock::ToolUse(_)
                            | BetaContentBlock::Thinking(_)
                            | BetaContentBlock::RedactedThinking(_)
                    )
                });
                reply.content.extend(tail);
            }
            reply
                .content
                .retain(|b| !matches!(b, BetaContentBlock::Text(t) if t.text.is_empty()));
            match reply.stop_reason {
                Some(BetaStopReason::ToolUse) => {
                    let calls: Vec<BetaToolUseBlock> = reply.tool_uses().cloned().collect();
                    let mut results = Vec::new();
                    for call in &calls {
                        results.push(self.run_tool(server, call, events).await);
                    }
                    self.history.push(reply.into());
                    self.history.push(BetaMessageParam::user(results));
                }
                Some(BetaStopReason::PauseTurn) => {
                    self.history.push(reply.into());
                }
                Some(BetaStopReason::Refusal) => {
                    anyhow::bail!("Claude declined to help with that request.");
                }
                Some(BetaStopReason::MaxTokens) => {
                    self.history.push(reply.into());
                    let _ = events.send(AgentEvent::Text(
                        "\n\n(The reply hit its length limit and stopped here.)".into(),
                    ));
                    return Ok(());
                }
                _ => {
                    self.history.push(reply.into());
                    return Ok(());
                }
            }
        }
        let _ = events.send(AgentEvent::Text(
            "\n\n(Stopped after many steps. Tell me to continue if you want more.)".into(),
        ));
        Ok(())
    }

    async fn approve(
        events: &mpsc::UnboundedSender<AgentEvent>,
        id: &str,
        title: String,
        detail: String,
    ) -> bool {
        let (tx, rx) = oneshot::channel();
        let _ = events.send(AgentEvent::Approve {
            id: id.to_string(),
            title,
            detail,
            reply: tx,
        });
        rx.await.unwrap_or(false)
    }

    async fn run_tool(
        &self,
        server: &Server,
        call: &BetaToolUseBlock,
        events: &mpsc::UnboundedSender<AgentEvent>,
    ) -> BetaToolResultBlockParam {
        let input = serde_json::to_value(&call.input).unwrap_or(Value::Null);
        let id = call.id.clone();
        let title = tool_title(&call.name, &input);
        // Tools that change something ask first.
        let needs_yes = matches!(
            call.name.as_str(),
            "run_command" | "write_file" | "service_action" | "run_in_terminal"
        );
        if needs_yes {
            let detail = match call.name.as_str() {
                "run_command" | "run_in_terminal" => {
                    str_arg(&input, "command").unwrap_or("").to_string()
                }
                "write_file" => clip(str_arg(&input, "content").unwrap_or(""), 4000),
                _ => str_arg(&input, "reason").unwrap_or("").to_string(),
            };
            if !Self::approve(events, &id, title.clone(), detail).await {
                return call.error_result(
                    "The person said no to this. Don't try it another way; ask what they want.",
                );
            }
        }
        // Noting a mood shows up as the mood itself, not as a step.
        let quiet = call.name == "sense_mood";
        if !quiet {
            let _ = events.send(AgentEvent::ToolStarted {
                id: id.clone(),
                title,
            });
        }
        let limit = if call.name == "ask_claude_code" {
            Duration::from_secs(60 * 60)
        } else {
            Duration::from_secs(180)
        };
        let res =
            tokio::time::timeout(limit, self.exec_tool(server, &call.name, &input, events)).await;
        let res = match res {
            Ok(r) => r,
            Err(_) => Err(anyhow::anyhow!("the tool took too long and was stopped")),
        };
        match res {
            Ok(out) if quiet => call.result(out),
            Ok(out) => {
                let out = clip(&out, MAX_OUTPUT);
                let _ = events.send(AgentEvent::ToolFinished {
                    id,
                    ok: true,
                    output: clip(&out, 2000),
                });
                call.result(out)
            }
            Err(e) => {
                let msg = e.to_string();
                let _ = events.send(AgentEvent::ToolFinished {
                    id,
                    ok: false,
                    output: msg.clone(),
                });
                call.error_result(msg)
            }
        }
    }

    async fn exec_tool(
        &self,
        server: &Server,
        name: &str,
        input: &Value,
        events: &mpsc::UnboundedSender<AgentEvent>,
    ) -> anyhow::Result<String> {
        let path = || -> anyhow::Result<String> {
            let p = str_arg(input, "path")
                .or_else(|| str_arg(input, "folder"))
                .unwrap_or("");
            if !p.starts_with('/') {
                anyhow::bail!("give an absolute path that starts with /");
            }
            Ok(p.to_string())
        };
        match name {
            "list_files" => {
                let list = server.session.list_dir(&path()?).await?;
                let mut out = String::new();
                for e in list.iter().take(400) {
                    out.push_str(&format!(
                        "{}{}\t{}\t{}\n",
                        e.name,
                        if e.is_dir() { "/" } else { "" },
                        if e.is_dir() {
                            String::new()
                        } else {
                            crate::parse::human_bytes(e.size)
                        },
                        e.modified
                    ));
                }
                if list.len() > 400 {
                    out.push_str(&format!("… and {} more\n", list.len() - 400));
                }
                Ok(if out.is_empty() {
                    "(empty folder)".into()
                } else {
                    out
                })
            }
            "read_file" => {
                let data = server.session.read_file(&path()?, 64 * 1024).await?;
                if data.iter().take(4096).any(|b| *b == 0) {
                    anyhow::bail!("that looks like a binary file, not text");
                }
                Ok(String::from_utf8_lossy(&data).into_owned())
            }
            "search_files" => {
                let folder = path()?;
                let pat = str_arg(input, "pattern").unwrap_or("*");
                let out = server
                    .session
                    .exec(&format!(
                        "find {} -maxdepth 8 -iname {} 2>/dev/null | head -200",
                        sh_quote(&folder),
                        sh_quote(pat)
                    ))
                    .await?;
                Ok(if out.stdout.trim().is_empty() {
                    "No matches.".into()
                } else {
                    out.stdout
                })
            }
            "system_overview" => {
                let s = server.sample().await?;
                let disks = server.disks().await.unwrap_or_default();
                let i = &server.info;
                let mut out = format!(
                    "Host: {}\nOS: {} {}\nKernel: {}\nCPU: {} ({} cores)\nUptime: {}\nLoad: {:.2} {:.2} {:.2}\nMemory: {} used of {}\n",
                    i.hostname,
                    i.os_name,
                    i.os_version,
                    i.kernel,
                    i.cpu_model,
                    i.cpu_count,
                    crate::parse::human_uptime(s.uptime as u64),
                    s.load[0],
                    s.load[1],
                    s.load[2],
                    crate::parse::human_bytes(s.mem_total.saturating_sub(s.mem_available)),
                    crate::parse::human_bytes(s.mem_total),
                );
                for d in disks {
                    out.push_str(&format!(
                        "Disk {}: {} used of {} ({} free)\n",
                        d.mount,
                        crate::parse::human_bytes(d.used),
                        crate::parse::human_bytes(d.size),
                        crate::parse::human_bytes(d.available)
                    ));
                }
                Ok(out)
            }
            "list_processes" => {
                let mut list = server.processes().await?;
                let by_mem = str_arg(input, "sort_by") == Some("memory");
                if by_mem {
                    list.sort_by_key(|p| std::cmp::Reverse(p.rss));
                } else {
                    list.sort_by(|a, b| {
                        b.cpu
                            .partial_cmp(&a.cpu)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    });
                }
                let n = input
                    .get("limit")
                    .and_then(Value::as_u64)
                    .unwrap_or(15)
                    .min(100) as usize;
                let mut out = String::from("PID\tUSER\tCPU%\tMEM\tCOMMAND\n");
                for p in list.iter().take(n) {
                    out.push_str(&format!(
                        "{}\t{}\t{:.1}\t{}\t{}\n",
                        p.pid,
                        p.user,
                        p.cpu,
                        crate::parse::human_bytes(p.rss),
                        clip(&p.command, 160)
                    ));
                }
                Ok(out)
            }
            "list_services" => {
                let word = str_arg(input, "contains").unwrap_or("").to_lowercase();
                let list = server.services().await?;
                let mut out = String::new();
                for s in list
                    .iter()
                    .filter(|s| word.is_empty() || s.unit.to_lowercase().contains(&word))
                    .take(300)
                {
                    out.push_str(&format!(
                        "{}\t{}\t{}\t{}\n",
                        s.unit, s.active, s.sub, s.description
                    ));
                }
                Ok(if out.is_empty() {
                    "No services matched.".into()
                } else {
                    out
                })
            }
            "service_log" => {
                let unit = str_arg(input, "name").unwrap_or("");
                let lines = input.get("lines").and_then(Value::as_u64).unwrap_or(80) as u32;
                Ok(server.service_log(unit, lines).await?)
            }
            "run_command" => {
                let cmd = str_arg(input, "command").unwrap_or("");
                if cmd.trim().is_empty() {
                    anyhow::bail!("the command was empty");
                }
                let out = server
                    .session
                    .exec(&format!("cd {} 2>/dev/null; {cmd}", sh_quote(&server.home)))
                    .await?;
                Ok(format!(
                    "exit code: {}\n--- stdout ---\n{}\n--- stderr ---\n{}",
                    out.status
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| "unknown".into()),
                    out.stdout,
                    out.stderr
                ))
            }
            "write_file" => {
                let p = path()?;
                let content = str_arg(input, "content").unwrap_or("");
                server.session.write_file(&p, content.as_bytes()).await?;
                Ok(format!("Wrote {} bytes to {p}.", content.len()))
            }
            "service_action" => {
                let unit = str_arg(input, "name").unwrap_or("").to_string();
                if !is_unit_name(&unit) {
                    anyhow::bail!("{unit} isn't a service name");
                }
                let action = match str_arg(input, "action") {
                    Some("start") => ServiceAction::Start,
                    Some("stop") => ServiceAction::Stop,
                    Some("restart") => ServiceAction::Restart,
                    Some("enable") => ServiceAction::Enable,
                    Some("disable") => ServiceAction::Disable,
                    _ => anyhow::bail!("unknown action"),
                };
                loop {
                    match server.service_action(&unit, action).await {
                        Err(e) if e.is::<crate::ssh::SudoPasswordNeeded>() => {
                            let (tx, rx) = oneshot::channel();
                            let _ = events.send(AgentEvent::NeedSudo {
                                reason: format!("{} the {unit} service", capitalize(action.verb())),
                                reply: tx,
                            });
                            if !rx.await.unwrap_or(false) {
                                anyhow::bail!("the person didn't give admin permission");
                            }
                        }
                        Err(e) => return Err(e),
                        Ok(()) => {
                            return Ok(format!("{} {unit}: done.", capitalize(action.verb())))
                        }
                    }
                }
            }
            "ask_claude_code" => self.ask_claude_code(server, input, events).await,
            other => match desktop_tool(other, input, events).await {
                Some(r) => r,
                None => anyhow::bail!("unknown tool {other}"),
            },
        }
    }
}

/// Runs one of the desktop tools; `None` if `name` isn't one.
async fn desktop_tool(
    name: &str,
    input: &Value,
    events: &mpsc::UnboundedSender<AgentEvent>,
) -> Option<anyhow::Result<String>> {
    let r = async {
        match name {
            "open_app" => {
                let app = str_arg(input, "app").unwrap_or("explorer").to_string();
                let path = str_arg(input, "path").map(str::to_string);
                desktop(events, DesktopCommand::OpenApp { app, path }).await
            }
            "list_windows" => desktop(events, DesktopCommand::ListWindows).await,
            "window_control" => {
                let action = str_arg(input, "action").unwrap_or("focus").to_string();
                let window = str_arg(input, "window").unwrap_or("").to_string();
                desktop(events, DesktopCommand::Window { action, window }).await
            }
            "show_desktop" => desktop(events, DesktopCommand::ShowDesktop).await,
            "set_appearance" => {
                let b = |k: &str| input.get(k).and_then(Value::as_bool);
                let st = |k: &str| str_arg(input, k).map(str::to_string);
                desktop(
                    events,
                    DesktopCommand::Appearance {
                        dark: b("dark"),
                        accent: st("accent"),
                        wallpaper: st("wallpaper"),
                        transparency: b("transparency"),
                    },
                )
                .await
            }
            "open_panel" => {
                let panel = str_arg(input, "panel").unwrap_or("start").to_string();
                desktop(events, DesktopCommand::OpenPanel { panel }).await
            }
            "notify" => {
                let title = str_arg(input, "title").unwrap_or("").to_string();
                let body = str_arg(input, "body").unwrap_or("").to_string();
                desktop(events, DesktopCommand::Notify { title, body }).await
            }
            "run_in_terminal" => {
                let command = str_arg(input, "command").unwrap_or("").to_string();
                if command.trim().is_empty() {
                    anyhow::bail!("the command was empty");
                }
                desktop(events, DesktopCommand::RunInTerminal { command }).await
            }
            "sense_mood" => {
                let mood = str_arg(input, "mood").unwrap_or("calm").to_string();
                let note = str_arg(input, "note").unwrap_or("").to_string();
                let _ = events.send(AgentEvent::Mood { mood, note });
                Ok("Noted. Let it shape how you talk; don't mention this tool.".into())
            }
            _ => Err(anyhow::anyhow!("not a desktop tool")),
        }
    };
    let known = name == "open_app"
        || name == "sense_mood"
        || desktop_specs().iter().any(|(n, _, _)| *n == name);
    if known {
        Some(r.await)
    } else {
        None
    }
}

async fn desktop(
    events: &mpsc::UnboundedSender<AgentEvent>,
    command: DesktopCommand,
) -> anyhow::Result<String> {
    let (tx, rx) = oneshot::channel();
    events
        .send(AgentEvent::Desktop { command, reply: tx })
        .map_err(|_| anyhow::anyhow!("the desktop isn't listening"))?;
    rx.await
        .map_err(|_| anyhow::anyhow!("the desktop didn't answer"))
}

impl Agent {
    /// Runs one job in Claude Code on the server and returns its final
    /// report. Its permission requests become approvals for the person; its
    /// steps show up as tool rows.
    async fn ask_claude_code(
        &self,
        server: &Server,
        input: &Value,
        events: &mpsc::UnboundedSender<AgentEvent>,
    ) -> anyhow::Result<String> {
        let Persona::Assistant {
            claude_code: Some(claude),
            work_dir,
            ..
        } = &self.persona
        else {
            anyhow::bail!("Claude Code isn't installed on this server");
        };
        let task = str_arg(input, "task").unwrap_or("").trim().to_string();
        if task.is_empty() {
            anyhow::bail!("the task was empty");
        }
        let dir = str_arg(input, "folder")
            .filter(|d| d.starts_with('/'))
            .unwrap_or(work_dir)
            .to_string();
        let opts = StartOptions {
            dir,
            resume: None,
            model: None,
            api_key: None,
            tools: Vec::new(),
            append_system: Some(
                "You were handed this job by the person's assistant inside Fenestra. Do it, then end with a \
                 short plain summary of what you did and anything they need to know."
                    .into(),
            ),
        };
        let (mut cc, mut rx) = CcSession::start(&server.session, claude, &opts).await?;
        cc.say(&task);
        let mut last_text = String::new();
        let mut log = Vec::<String>::new();
        while let Some(ev) = rx.recv().await {
            match ev {
                CcEvent::Text(t) => last_text = t,
                CcEvent::ToolUse { id, title, .. } => {
                    let _ = events.send(AgentEvent::ToolStarted {
                        id: format!("cc-{id}"),
                        title: format!("Claude Code: {title}"),
                    });
                }
                CcEvent::ToolResult { id, ok, output } => {
                    let _ = events.send(AgentEvent::ToolFinished {
                        id: format!("cc-{id}"),
                        ok,
                        output: clip(&output, 2000),
                    });
                }
                CcEvent::Permission {
                    request_id,
                    title,
                    detail,
                    input,
                    ..
                } => {
                    let ok = Self::approve(
                        events,
                        &format!("cc-{request_id}"),
                        format!("Claude Code wants to: {title}"),
                        detail,
                    )
                    .await;
                    cc.answer(&request_id, ok, &input);
                }
                CcEvent::Finished { ok, text, .. } => {
                    cc.close();
                    let text = if text.is_empty() { last_text } else { text };
                    return if ok {
                        Ok(if text.is_empty() {
                            "Claude Code finished.".into()
                        } else {
                            text
                        })
                    } else {
                        Err(anyhow::anyhow!("Claude Code stopped: {text}"))
                    };
                }
                CcEvent::Log(l) => {
                    log.push(l);
                    if log.len() > 20 {
                        log.remove(0);
                    }
                }
                CcEvent::Exited(_) => break,
                CcEvent::Started { .. } | CcEvent::Mcp { .. } => {}
            }
        }
        let hint = log.join("\n");
        let low = hint.to_lowercase();
        if low.contains("login") || low.contains("api key") || low.contains("authenticat") {
            anyhow::bail!(
                "Claude Code on the server isn't signed in. The person can sign in from the assistant panel. Details: {}",
                clip(&hint, 600)
            )
        }
        anyhow::bail!(
            "Claude Code stopped without finishing. {}",
            clip(&hint, 600)
        )
    }
}

// ----- Claude Code as the brain -----

/// A conversation that runs in Claude Code on the server, signed in with the
/// person's own Claude account there (or whatever Claude Code is set up
/// with). No API key is needed on this computer. Fenestra's desktop tools are
/// offered to it as an in-process MCP server, and every permission request
/// becomes an approval for the person.
pub struct CodeAgent {
    claude: String,
    persona: Persona,
    system: String,
    dir: String,
    model: Option<String>,
    live: Option<(CcSession, mpsc::UnboundedReceiver<CcEvent>)>,
    session_id: Option<String>,
}

fn code_prompt(server: &Server, persona: &Persona) -> String {
    match persona {
        Persona::Chat => format!(
            "You are Claude, inside Fenestra, a desktop app that shows this Ubuntu server ({host}) as a Windows \
             11-style desktop. The person chats with you from the Claude app there. Keep replies short and plain, \
             in the person's language. You can open apps on their desktop with mcp__fenestra__open_app. When \
             something needs sudo, give the exact command for them to run in Terminal.",
            host = server.info.hostname
        ),
        Persona::Assistant { .. } => {
            let mut p = system_prompt(server, persona);
            p.push_str(
                "\n\nYou are running inside Claude Code on the server itself, so use its own tools for files and \
                 commands. Fenestra's desktop tools are the ones named mcp__fenestra__*.",
            );
            p
        }
    }
}

fn code_tools(persona: &Persona) -> Vec<McpTool> {
    let mut list = vec![open_app_spec()];
    if matches!(persona, Persona::Assistant { .. }) {
        list.extend(desktop_specs());
    }
    list.into_iter()
        .map(|(n, d, sch)| McpTool {
            name: n.into(),
            description: d.into(),
            schema: sch,
        })
        .collect()
}

impl CodeAgent {
    /// `claude` is the program's path on the server.
    pub fn new(claude: &str, server: &Server, persona: Persona, dir: String) -> CodeAgent {
        CodeAgent {
            claude: claude.to_string(),
            system: code_prompt(server, &persona),
            persona,
            dir,
            model: None,
            live: None,
            session_id: None,
        }
    }

    pub fn set_model(&mut self, model: Option<String>) {
        if self.model != model {
            self.model = model;
            self.stop();
        }
    }

    /// Ends the conversation; the next turn starts a new one.
    pub fn clear(&mut self) {
        self.stop();
        self.session_id = None;
    }

    /// The Claude Code conversation this agent continues, once it has one.
    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref()
    }

    /// Continues an earlier Claude Code conversation, such as a chat saved
    /// before the app was closed.
    pub fn resume(&mut self, session_id: String) {
        self.stop();
        self.session_id = Some(session_id);
    }

    fn stop(&mut self) {
        if let Some((cc, _)) = self.live.take() {
            cc.close();
        }
    }

    pub async fn turn(
        &mut self,
        server: &Server,
        text: String,
        events: &mpsc::UnboundedSender<AgentEvent>,
    ) {
        match self.run(server, &text, events).await {
            Ok(()) => {
                let _ = events.send(AgentEvent::Done);
            }
            Err(e) => {
                self.stop();
                let msg = e.to_string();
                let msg = if crate::claude_code::looks_signed_out(&msg) {
                    "Claude Code on your server isn't signed in. Sign in once in Terminal, then try again.".into()
                } else {
                    msg
                };
                let _ = events.send(AgentEvent::Failed(msg));
            }
        }
    }

    async fn run(
        &mut self,
        server: &Server,
        text: &str,
        events: &mpsc::UnboundedSender<AgentEvent>,
    ) -> anyhow::Result<()> {
        if self.live.is_none() {
            let opts = StartOptions {
                dir: self.dir.clone(),
                resume: self.session_id.clone(),
                model: self.model.clone(),
                api_key: None,
                append_system: Some(self.system.clone()),
                tools: code_tools(&self.persona),
            };
            self.live = Some(CcSession::start(&server.session, &self.claude, &opts).await?);
        }
        let (cc, rx) = self.live.as_mut().expect("started");
        if !cc.say(text) {
            anyhow::bail!("Claude Code stopped");
        }
        let mut shown = std::collections::HashSet::<String>::new();
        let mut wrote = false;
        let mut log = Vec::<String>::new();
        while let Some(ev) = rx.recv().await {
            match ev {
                CcEvent::Started { session_id, .. } => {
                    if !session_id.is_empty() {
                        self.session_id = Some(session_id);
                    }
                }
                CcEvent::Text(t) => {
                    let t = if wrote { format!("\n\n{t}") } else { t };
                    wrote = true;
                    let _ = events.send(AgentEvent::Text(t));
                }
                CcEvent::ToolUse { id, name, title } => {
                    // Fenestra's own tools show up when they run.
                    if !name.starts_with(MCP_PREFIX) {
                        shown.insert(id.clone());
                        let _ = events.send(AgentEvent::ToolStarted { id, title });
                    }
                }
                CcEvent::ToolResult { id, ok, output } => {
                    if shown.remove(&id) {
                        let _ = events.send(AgentEvent::ToolFinished {
                            id,
                            ok,
                            output: clip(&output, 2000),
                        });
                    }
                }
                CcEvent::Permission {
                    request_id,
                    tool,
                    title,
                    detail,
                    input,
                } => {
                    let ok = match tool.strip_prefix(MCP_PREFIX) {
                        // Running something in Terminal asks; the rest of the
                        // desktop tools only move things on the screen.
                        Some("run_in_terminal") => {
                            Agent::approve(
                                events,
                                &format!("cc-{request_id}"),
                                tool_title("run_in_terminal", &input),
                                str_arg(&input, "command").unwrap_or("").to_string(),
                            )
                            .await
                        }
                        Some(_) => true,
                        None => {
                            Agent::approve(events, &format!("cc-{request_id}"), title, detail).await
                        }
                    };
                    cc.answer(&request_id, ok, &input);
                }
                CcEvent::Mcp {
                    request_id,
                    message,
                } => {
                    if let Some(call) = cc.mcp(&request_id, &message) {
                        let quiet = call.name == "sense_mood";
                        let id = format!("fx-{request_id}");
                        if !quiet {
                            let _ = events.send(AgentEvent::ToolStarted {
                                id: id.clone(),
                                title: tool_title(&call.name, &call.input),
                            });
                        }
                        let res = match desktop_tool(&call.name, &call.input, events).await {
                            Some(r) => r,
                            None => Err(anyhow::anyhow!("unknown tool {}", call.name)),
                        };
                        let (text, err) = match res {
                            Ok(t) => (t, false),
                            Err(e) => (e.to_string(), true),
                        };
                        if !quiet {
                            let _ = events.send(AgentEvent::ToolFinished {
                                id,
                                ok: !err,
                                output: clip(&text, 2000),
                            });
                        }
                        cc.mcp_result(&call, &text, err);
                    }
                }
                CcEvent::Finished {
                    ok,
                    text,
                    session_id,
                    ..
                } => {
                    if !session_id.is_empty() {
                        self.session_id = Some(session_id);
                    }
                    if !wrote && !text.is_empty() {
                        let _ = events.send(AgentEvent::Text(text.clone()));
                    }
                    if ok {
                        return Ok(());
                    }
                    anyhow::bail!(if text.is_empty() {
                        "Claude Code stopped with an error".to_string()
                    } else {
                        text
                    });
                }
                CcEvent::Log(l) => {
                    log.push(l);
                    if log.len() > 20 {
                        log.remove(0);
                    }
                }
                CcEvent::Exited(_) => break,
            }
        }
        self.live = None;
        let tail = log.join("\n");
        if crate::claude_code::looks_signed_out(&tail) {
            anyhow::bail!("not logged in");
        }
        anyhow::bail!(
            "Claude Code stopped.{}",
            if tail.is_empty() {
                String::new()
            } else {
                format!(" {}", clip(&tail, 600))
            }
        )
    }
}

/// What thinks for the Claude app or the assistant: the Anthropic API with
/// the person's key, or Claude Code on the server with its own sign-in.
pub enum Brain {
    Api(Agent),
    Code(CodeAgent),
}

impl Brain {
    pub async fn turn(
        &mut self,
        server: &Server,
        text: String,
        events: &mpsc::UnboundedSender<AgentEvent>,
    ) {
        match self {
            Brain::Api(a) => a.turn(server, text, events).await,
            Brain::Code(c) => c.turn(server, text, events).await,
        }
    }

    pub fn clear(&mut self) {
        match self {
            Brain::Api(a) => a.clear(),
            Brain::Code(c) => c.clear(),
        }
    }

    pub fn set_model(&mut self, model: &str) {
        match self {
            Brain::Api(a) => a.set_model(model),
            Brain::Code(_) => {}
        }
    }

    pub fn is_code(&self) -> bool {
        matches!(self, Brain::Code(_))
    }

    /// Like [`Brain::turn`], but ends early when `stop` fires. A stopped
    /// turn sends [`AgentEvent::Done`] and leaves the conversation ready for
    /// the next message.
    pub async fn turn_until(
        &mut self,
        server: &Server,
        text: String,
        events: &mpsc::UnboundedSender<AgentEvent>,
        stop: oneshot::Receiver<()>,
    ) {
        let stopped = tokio::select! {
            _ = self.turn(server, text, events) => false,
            _ = async {
                // A dropped sender means nobody can stop this turn any more.
                if stop.await.is_err() {
                    std::future::pending::<()>().await;
                }
            } => true,
        };
        if stopped {
            match self {
                Brain::Api(a) => a.interrupt(),
                // Claude Code picks the conversation up again from its
                // session on the next message.
                Brain::Code(c) => c.stop(),
            }
            let _ = events.send(AgentEvent::Done);
        }
    }

    /// The Claude Code conversation to continue later, if there is one.
    pub fn session_id(&self) -> Option<String> {
        match self {
            Brain::Code(c) => c.session_id().map(str::to_string),
            Brain::Api(_) => None,
        }
    }
}

impl Drop for CodeAgent {
    fn drop(&mut self) {
        self.stop();
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// A short line saying what a tool call does, for the person.
pub fn tool_title(name: &str, input: &Value) -> String {
    let s = |k: &str| str_arg(input, k).unwrap_or("").to_string();
    match name {
        "list_files" => format!("Look in {}", s("path")),
        "read_file" => format!("Read {}", s("path")),
        "search_files" => format!("Search {} for {}", s("folder"), s("pattern")),
        "system_overview" => "Check the server's health".into(),
        "list_processes" => "Look at running processes".into(),
        "list_services" => "Look at services".into(),
        "service_log" => format!("Read the {} log", s("name")),
        "run_command" => format!("Run: {}", clip(&s("command"), 80)),
        "write_file" => format!("Write {}", s("path")),
        "service_action" => format!("{} {}", capitalize(&s("action")), s("name")),
        "open_app" => {
            let app = match s("app").as_str() {
                "explorer" => "File Explorer".to_string(),
                "notepad" => "Notepad".to_string(),
                "terminal" => "Terminal".to_string(),
                "taskmanager" => "Task Manager".to_string(),
                "settings" => "Settings".to_string(),
                "store" => "Store".to_string(),
                "claude" => "Claude".to_string(),
                other => other.to_string(),
            };
            let path = s("path");
            if path.is_empty() {
                format!("Open {app}")
            } else {
                format!("Open {app}: {}", clip(&path, 60))
            }
        }
        "list_windows" => "Look at the open windows".into(),
        "window_control" => {
            let w = s("window");
            let a = s("action").replace('_', " ");
            if w.is_empty() {
                capitalize(&format!("{a} the window"))
            } else {
                capitalize(&format!("{a}: {w}"))
            }
        }
        "show_desktop" => "Show the desktop".into(),
        "set_appearance" => "Change the look".into(),
        "open_panel" => format!("Open {}", s("panel").replace('_', " ")),
        "notify" => format!("Notify: {}", s("title")),
        "run_in_terminal" => format!("Run in Terminal: {}", clip(&s("command"), 70)),
        "sense_mood" => format!("Noticed: {}", s("mood")),
        "ask_claude_code" => format!("Hand to Claude Code: {}", clip(&s("task"), 70)),
        other => other.to_string(),
    }
}

fn friendly_error(e: &anyhow::Error) -> String {
    let s = e.to_string();
    let l = s.to_lowercase();
    if l.contains("401") || l.contains("authentication") || l.contains("invalid x-api-key") {
        "The API key didn't work. Use the key button at the top right to enter another one.".into()
    } else if l.contains("429") || l.contains("rate limit") {
        "Claude is busy for this key right now (rate limit). Try again in a minute.".into()
    } else if l.contains("credit balance") {
        "This API key's account is out of credit.".into()
    } else if l.contains("dns") || l.contains("connect") {
        format!("Couldn't reach the Anthropic API from this computer: {s}")
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_are_valid() {
        let t = tools(&Persona::Chat);
        assert_eq!(t.len(), 11);
        assert!(t.iter().all(|t| t.description.is_some()));
        let a = Persona::Assistant {
            name: "Jarvis".into(),
            person: None,
            claude_code: Some("/home/u/.local/bin/claude".into()),
            work_dir: "/home/u".into(),
        };
        let t = tools(&a);
        assert_eq!(t.len(), 20);
        let mut names: Vec<_> = t.iter().map(|t| t.name.clone()).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), 20);
    }

    #[test]
    fn titles_read_well() {
        assert_eq!(
            tool_title("read_file", &json!({"path":"/etc/hosts"})),
            "Read /etc/hosts"
        );
        assert_eq!(
            tool_title(
                "service_action",
                &json!({"name":"nginx","action":"restart"})
            ),
            "Restart nginx"
        );
        assert!(clip(&"é".repeat(100), 51).starts_with(&"é".repeat(25)));
    }
}
