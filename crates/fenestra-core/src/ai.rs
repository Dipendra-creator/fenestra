//! The Claude app's engine: a conversation with Claude through the Anthropic
//! API, with tools that look at and change the server.
//!
//! Reading tools run straight away. Tools that change something wait for the
//! person's yes: the engine sends [`AgentEvent::Approve`] and waits on its
//! answer. Tools that need sudo send [`AgentEvent::NeedSudo`], so the front
//! end can ask for the password. Tools about the desktop itself (opening an
//! app) are passed on as [`AgentEvent::OpenApp`]. No UI code lives here, so a
//! phone app can drive the same engine.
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
    /// Open an app on the desktop.
    OpenApp { app: String, path: Option<String> },
    /// The turn is over.
    Done,
    /// Something went wrong; the turn is over.
    Failed(String),
}

/// One conversation with Claude.
pub struct Agent {
    client: anthropic::Client,
    model: String,
    system: String,
    history: Vec<BetaMessageParam>,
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

fn tools() -> Vec<BetaTool> {
    vec![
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
        tool(
            "open_app",
            "Open an app on the person's Fenestra desktop: explorer (optionally at a folder), notepad (optionally a file), terminal, taskmanager, settings or store.",
            json!({"type":"object","properties":{"app":{"type":"string","enum":["explorer","notepad","terminal","taskmanager","settings","store"]},"path":{"type":"string"}},"required":["app"],"additionalProperties":false}),
        ),
    ]
}

fn system_prompt(server: &Server) -> String {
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

impl Agent {
    pub fn new(api_key: &str, model: &str, server: &Server) -> anyhow::Result<Agent> {
        let client = anthropic::Client::new(api_key)?;
        Ok(Agent {
            client,
            model: model.to_string(),
            system: system_prompt(server),
            history: Vec::new(),
        })
    }

    pub fn set_model(&mut self, model: &str) {
        self.model = model.to_string();
    }

    pub fn clear(&mut self) {
        self.history.clear();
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
        self.history.push(BetaMessageParam::user(text));
        match self.run(server, events).await {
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
            let mut params =
                MessageCreateParams::new(self.model.clone(), self.history.clone(), 32000)
                    .system(self.system.clone())
                    .thinking(BetaThinkingConfigAdaptive::new())
                    .output_config(BetaOutputConfig::new().effort(BetaEffortLevel::Medium))
                    .add_beta("server-side-fallback-2026-07-01")
                    .fallbacks(BetaFallbacksParam::Default);
            for t in tools() {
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
            "run_command" | "write_file" | "service_action"
        );
        if needs_yes {
            let detail = match call.name.as_str() {
                "run_command" => str_arg(&input, "command").unwrap_or("").to_string(),
                "write_file" => clip(str_arg(&input, "content").unwrap_or(""), 4000),
                _ => str_arg(&input, "reason").unwrap_or("").to_string(),
            };
            if !Self::approve(events, &id, title.clone(), detail).await {
                return call.error_result(
                    "The person said no to this. Don't try it another way; ask what they want.",
                );
            }
        }
        let _ = events.send(AgentEvent::ToolStarted {
            id: id.clone(),
            title,
        });
        let res = tokio::time::timeout(
            Duration::from_secs(180),
            self.exec_tool(server, &call.name, &input, events),
        )
        .await;
        let res = match res {
            Ok(r) => r,
            Err(_) => Err(anyhow::anyhow!(
                "the tool took longer than 3 minutes and was stopped"
            )),
        };
        match res {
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
            "open_app" => {
                let app = str_arg(input, "app").unwrap_or("explorer").to_string();
                let path = str_arg(input, "path").map(str::to_string);
                let _ = events.send(AgentEvent::OpenApp {
                    app: app.clone(),
                    path,
                });
                Ok(format!("Opened {app} on the desktop."))
            }
            other => anyhow::bail!("unknown tool {other}"),
        }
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
        "open_app" => format!("Open {}", s("app")),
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
        let t = tools();
        assert_eq!(t.len(), 11);
        assert!(t.iter().all(|t| t.description.is_some()));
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
