//! The assistant's engine: Claude Code, running on the server itself.
//!
//! Fenestra starts `claude` over SSH in print mode with stream-JSON on both
//! sides, the protocol the Claude Agent SDK uses. Claude Code does the work on
//! the server; every tool call it wants to make that needs permission comes
//! back here as a request, and the person answers it in the app.

use serde_json::{json, Value};

use crate::quote::sh_quote;
use crate::ssh::{ProcessEvent, Session, Spawned};

/// Finds the `claude` program. Prints its path and version, or nothing.
pub const DETECT_COMMAND: &str = r#"for c in claude "$HOME/.local/bin/claude" "$HOME/.claude/local/claude" /usr/local/bin/claude /usr/bin/claude; do p=$(command -v "$c" 2>/dev/null) || continue; [ -x "$p" ] || continue; echo "$p"; "$p" --version 2>/dev/null | head -1; exit 0; done; exit 1"#;

/// Anthropic's installer for Claude Code. Runs as the signed-in user, no sudo.
pub const INSTALL_COMMAND: &str = "curl -fsSL https://claude.ai/install.sh | bash";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub path: String,
    pub version: String,
}

pub fn parse_detect(text: &str) -> Option<Installed> {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let path = lines.next()?.to_string();
    if !path.starts_with('/') {
        return None;
    }
    Some(Installed {
        path,
        version: lines.next().unwrap_or("").to_string(),
    })
}

pub async fn detect(session: &Session) -> anyhow::Result<Option<Installed>> {
    let out = session.exec(DETECT_COMMAND).await?;
    Ok(parse_detect(&out.stdout))
}

/// Whether Claude Code on the server is signed in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Auth {
    SignedIn,
    SignedOut,
    /// This Claude Code is too old to say (no `claude auth status`).
    Unknown,
}

/// Reads `claude auth status --json`. Only the yes/no is kept; no token is
/// ever read.
pub fn parse_auth(text: &str) -> Auth {
    let start = text.find('{');
    let Some(v) = start.and_then(|i| serde_json::from_str::<Value>(&text[i..]).ok()) else {
        return Auth::Unknown;
    };
    match v.get("loggedIn").and_then(Value::as_bool) {
        Some(true) => Auth::SignedIn,
        Some(false) => Auth::SignedOut,
        None => Auth::Unknown,
    }
}

/// Asks Claude Code on the server whether it's signed in.
pub async fn auth_status(session: &Session, claude: &str) -> anyhow::Result<Auth> {
    let out = session
        .exec(&format!(
            "{} auth status --json 2>/dev/null",
            sh_quote(claude)
        ))
        .await?;
    Ok(parse_auth(&out.stdout))
}

/// Claude Code on the server, as far as the apps need to know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Missing,
    Installed { found: Installed, auth: Auth },
}

impl Status {
    /// The program's path, when it can be used now.
    pub fn ready(&self) -> Option<&str> {
        match self {
            Status::Installed { found, auth } if *auth != Auth::SignedOut => Some(&found.path),
            _ => None,
        }
    }
}

/// Finds Claude Code and whether it's signed in.
pub async fn status(session: &Session) -> anyhow::Result<Status> {
    Ok(match detect(session).await? {
        None => Status::Missing,
        Some(found) => {
            let auth = auth_status(session, &found.path)
                .await
                .unwrap_or(Auth::Unknown);
            Status::Installed { found, auth }
        }
    })
}

/// Whether Claude Code's words mean it isn't signed in.
pub fn looks_signed_out(text: &str) -> bool {
    let l = text.to_lowercase();
    l.contains("not logged in")
        || l.contains("/login")
        || l.contains("please log in")
        || l.contains("invalid api key")
        || l.contains("oauth token has expired")
        || l.contains("authentication_error")
}

pub async fn install(session: &Session) -> anyhow::Result<()> {
    session.exec(INSTALL_COMMAND).await?.into_result()?;
    Ok(())
}

/// How to start a session.
#[derive(Clone, Debug, Default)]
pub struct StartOptions {
    /// The folder Claude Code works in.
    pub dir: String,
    /// Continue an earlier conversation.
    pub resume: Option<String>,
    pub model: Option<String>,
    /// Use this API key instead of Claude Code's own sign-in. It goes to the
    /// server only through the program's standard input, never on a command
    /// line, and isn't written to disk.
    pub api_key: Option<String>,
    /// Extra instructions added to Claude Code's own.
    pub append_system: Option<String>,
    /// Tools Fenestra itself offers, as an in-process MCP server named
    /// `fenestra` (Claude Code sees them as `mcp__fenestra__<name>`). Calls
    /// come back as [`CcEvent::Mcp`].
    pub tools: Vec<McpTool>,
}

/// A tool Fenestra offers Claude Code.
#[derive(Clone, Debug)]
pub struct McpTool {
    pub name: String,
    pub description: String,
    pub schema: Value,
}

/// The prefix Claude Code puts on Fenestra's tools.
pub const MCP_PREFIX: &str = "mcp__fenestra__";

/// The command line that starts Claude Code for Fenestra.
pub fn start_command(claude: &str, o: &StartOptions) -> String {
    let mut args = vec![
        sh_quote(claude),
        "-p".into(),
        "--input-format".into(),
        "stream-json".into(),
        "--output-format".into(),
        "stream-json".into(),
        "--verbose".into(),
        "--permission-prompt-tool".into(),
        "stdio".into(),
    ];
    if let Some(r) = &o.resume {
        args.push("--resume".into());
        args.push(sh_quote(r));
    }
    if let Some(m) = &o.model {
        args.push("--model".into());
        args.push(sh_quote(m));
    }
    if let Some(s) = &o.append_system {
        args.push("--append-system-prompt".into());
        args.push(sh_quote(s));
    }
    if !o.tools.is_empty() {
        let cfg = json!({"mcpServers": {"fenestra": {"type": "sdk", "name": "fenestra"}}});
        args.push("--mcp-config".into());
        args.push(sh_quote(&cfg.to_string()));
    }
    let run = format!("cd {} && exec {}", sh_quote(&o.dir), args.join(" "));
    if o.api_key.is_some() {
        // The first line on stdin is the key.
        format!(
            "IFS= read -r k; ANTHROPIC_API_KEY=\"$k\"; export ANTHROPIC_API_KEY; unset k; {run}"
        )
    } else {
        run
    }
}

/// What Claude Code says.
#[derive(Clone, Debug, PartialEq)]
pub enum CcEvent {
    /// The session started. Keep the id to continue it later.
    Started {
        session_id: String,
        model: String,
        cwd: String,
    },
    Text(String),
    /// A tool call: `title` is a short line for the person.
    ToolUse {
        id: String,
        name: String,
        title: String,
    },
    ToolResult {
        id: String,
        ok: bool,
        output: String,
    },
    /// Claude Code asks to use a tool. Answer with [`CcSession::answer`].
    Permission {
        request_id: String,
        tool: String,
        title: String,
        detail: String,
        input: Value,
    },
    /// A message for Fenestra's own MCP server. Answer it with
    /// [`CcSession::mcp`].
    Mcp {
        request_id: String,
        message: Value,
    },
    /// A turn ended.
    Finished {
        ok: bool,
        text: String,
        cost_usd: Option<f64>,
        session_id: String,
    },
    /// Something printed on stderr, or a line that wasn't JSON.
    Log(String),
    /// The program stopped.
    Exited(Option<u32>),
}

fn short(s: &str, n: usize) -> String {
    let s = s.trim();
    let mut out: String = s.chars().take(n).collect();
    if s.chars().count() > n {
        out.push('…');
    }
    out
}

/// A one-line description of a Claude Code tool call.
pub fn describe_tool(name: &str, input: &Value) -> (String, String) {
    let s = |k: &str| {
        input
            .get(k)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    match name {
        "Bash" => (format!("Run: {}", short(&s("command"), 90)), s("command")),
        "Read" => (format!("Read {}", s("file_path")), String::new()),
        "Write" => (
            format!("Write {}", s("file_path")),
            short(&s("content"), 4000),
        ),
        "Edit" | "MultiEdit" => (
            format!("Edit {}", s("file_path")),
            format!(
                "- {}\n+ {}",
                short(&s("old_string"), 1500),
                short(&s("new_string"), 1500)
            ),
        ),
        "Glob" => (format!("Find files: {}", s("pattern")), String::new()),
        "Grep" => (
            format!("Search for {}", short(&s("pattern"), 60)),
            String::new(),
        ),
        "WebFetch" => (format!("Open {}", s("url")), String::new()),
        "WebSearch" => (format!("Search the web: {}", s("query")), String::new()),
        "TodoWrite" => ("Update its plan".into(), String::new()),
        other => (other.to_string(), short(&input.to_string(), 600)),
    }
}

fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .filter_map(|x| x.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// Reads one line of Claude Code's output.
pub fn parse_line(line: &str) -> Vec<CcEvent> {
    let line = line.trim();
    if line.is_empty() {
        return Vec::new();
    }
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return vec![CcEvent::Log(line.to_string())];
    };
    let ty = v.get("type").and_then(Value::as_str).unwrap_or("");
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    match ty {
        "system" if v.get("subtype").and_then(Value::as_str) == Some("init") => {
            vec![CcEvent::Started {
                session_id: s("session_id"),
                model: s("model"),
                cwd: s("cwd"),
            }]
        }
        "assistant" => {
            let mut out = Vec::new();
            let content = v.pointer("/message/content").and_then(Value::as_array);
            for b in content.into_iter().flatten() {
                match b.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        let t = b.get("text").and_then(Value::as_str).unwrap_or("");
                        if !t.is_empty() {
                            out.push(CcEvent::Text(t.to_string()));
                        }
                    }
                    Some("tool_use") => {
                        let name = b
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let input = b.get("input").cloned().unwrap_or(Value::Null);
                        out.push(CcEvent::ToolUse {
                            id: b
                                .get("id")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                            title: describe_tool(&name, &input).0,
                            name,
                        });
                    }
                    _ => {}
                }
            }
            out
        }
        "user" => {
            let mut out = Vec::new();
            let content = v.pointer("/message/content").and_then(Value::as_array);
            for b in content.into_iter().flatten() {
                if b.get("type").and_then(Value::as_str) == Some("tool_result") {
                    let text = text_of(b.get("content").unwrap_or(&Value::Null));
                    out.push(CcEvent::ToolResult {
                        id: b
                            .get("tool_use_id")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        ok: !b.get("is_error").and_then(Value::as_bool).unwrap_or(false),
                        output: short(&text, 2000),
                    });
                }
            }
            out
        }
        "result" => vec![CcEvent::Finished {
            ok: !v.get("is_error").and_then(Value::as_bool).unwrap_or(false),
            text: s("result"),
            cost_usd: v.get("total_cost_usd").and_then(Value::as_f64),
            session_id: s("session_id"),
        }],
        "control_request" => {
            let req = v.get("request").cloned().unwrap_or(Value::Null);
            if req.get("subtype").and_then(Value::as_str) == Some("mcp_message") {
                return vec![CcEvent::Mcp {
                    request_id: s("request_id"),
                    message: req.get("message").cloned().unwrap_or(Value::Null),
                }];
            }
            if req.get("subtype").and_then(Value::as_str) == Some("can_use_tool") {
                let tool = req
                    .get("tool_name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let input = req.get("input").cloned().unwrap_or(json!({}));
                let (title, detail) = describe_tool(&tool, &input);
                vec![CcEvent::Permission {
                    request_id: s("request_id"),
                    tool,
                    title,
                    detail,
                    input,
                }]
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    }
}

/// A running Claude Code session on the server.
pub struct CcSession {
    proc: Spawned,
    next_request: u64,
    tools: Vec<McpTool>,
}

/// A call to one of Fenestra's tools that the caller should run.
#[derive(Clone, Debug, PartialEq)]
pub struct McpCall {
    pub request_id: String,
    pub id: Value,
    pub name: String,
    pub input: Value,
}

impl CcSession {
    /// Starts Claude Code. Its events come from the returned receiver, one
    /// [`CcEvent`] at a time.
    pub async fn start(
        session: &Session,
        claude: &str,
        opts: &StartOptions,
    ) -> anyhow::Result<(CcSession, tokio::sync::mpsc::UnboundedReceiver<CcEvent>)> {
        let mut proc = session.spawn(&start_command(claude, opts)).await?;
        if let Some(k) = &opts.api_key {
            proc.send(format!("{k}\n").into_bytes());
        }
        let mut raw = proc.take_output().expect("output");
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut buf = Vec::<u8>::new();
            let mut err = Vec::<u8>::new();
            while let Some(ev) = raw.recv().await {
                match ev {
                    ProcessEvent::Stdout(b) => {
                        buf.extend_from_slice(&b);
                        while let Some(i) = buf.iter().position(|c| *c == b'\n') {
                            let line: Vec<u8> = buf.drain(..=i).collect();
                            for e in parse_line(&String::from_utf8_lossy(&line)) {
                                if tx.send(e).is_err() {
                                    return;
                                }
                            }
                        }
                    }
                    ProcessEvent::Stderr(b) => {
                        err.extend_from_slice(&b);
                        while let Some(i) = err.iter().position(|c| *c == b'\n') {
                            let line: Vec<u8> = err.drain(..=i).collect();
                            let l = String::from_utf8_lossy(&line).trim().to_string();
                            if !l.is_empty() {
                                let _ = tx.send(CcEvent::Log(l));
                            }
                        }
                    }
                    ProcessEvent::Exited(code) => {
                        let _ = tx.send(CcEvent::Exited(code));
                    }
                    ProcessEvent::Closed => {
                        let _ = tx.send(CcEvent::Exited(None));
                        break;
                    }
                }
            }
        });
        let mut s = CcSession {
            proc,
            next_request: 1,
            tools: opts.tools.clone(),
        };
        s.send_json(&json!({
            "type": "control_request",
            "request_id": "fenestra-init",
            "request": { "subtype": "initialize" }
        }));
        Ok((s, rx))
    }

    fn send_json(&mut self, v: &Value) -> bool {
        let mut line = v.to_string();
        line.push('\n');
        self.proc.send(line.into_bytes())
    }

    /// Answers a message for Fenestra's MCP server. The handshake and the
    /// tool list are answered here; a tool call is returned for the caller
    /// to run and answer with [`CcSession::mcp_result`].
    pub fn mcp(&mut self, request_id: &str, message: &Value) -> Option<McpCall> {
        let id = message.get("id").cloned();
        let method = message.get("method").and_then(Value::as_str).unwrap_or("");
        let result = match method {
            "initialize" => json!({
                "protocolVersion": message.pointer("/params/protocolVersion").cloned().unwrap_or(json!("2024-11-05")),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "fenestra", "version": env!("CARGO_PKG_VERSION")}
            }),
            "tools/list" => json!({
                "tools": self.tools.iter().map(|t| json!({
                    "name": t.name, "description": t.description, "inputSchema": t.schema
                })).collect::<Vec<_>>()
            }),
            "tools/call" => {
                if let Some(id) = id {
                    return Some(McpCall {
                        request_id: request_id.to_string(),
                        id,
                        name: message
                            .pointer("/params/name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        input: message
                            .pointer("/params/arguments")
                            .cloned()
                            .unwrap_or(json!({})),
                    });
                }
                json!({})
            }
            _ => json!({}),
        };
        let mut resp = json!({"jsonrpc": "2.0", "result": result});
        if let Some(id) = id {
            resp["id"] = id;
        }
        self.mcp_respond(request_id, resp);
        None
    }

    /// Sends back what one of Fenestra's tools returned.
    pub fn mcp_result(&mut self, call: &McpCall, text: &str, is_error: bool) {
        let resp = json!({
            "jsonrpc": "2.0",
            "id": call.id,
            "result": {"content": [{"type": "text", "text": text}], "isError": is_error}
        });
        self.mcp_respond(&call.request_id, resp);
    }

    fn mcp_respond(&mut self, request_id: &str, resp: Value) {
        self.send_json(&json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": request_id,
                "response": {"mcp_response": resp}
            }
        }));
    }

    /// Sends a message from the person.
    pub fn say(&mut self, text: &str) -> bool {
        self.send_json(&json!({
            "type": "user",
            "message": { "role": "user", "content": [{ "type": "text", "text": text }] },
            "parent_tool_use_id": null,
            "session_id": ""
        }))
    }

    /// Answers a permission request.
    pub fn answer(&mut self, request_id: &str, allow: bool, input: &Value) -> bool {
        let response = if allow {
            json!({ "behavior": "allow", "updatedInput": input })
        } else {
            json!({ "behavior": "deny", "message": "The person said no. Don't try this another way; ask them what they want instead." })
        };
        self.send_json(&json!({
            "type": "control_response",
            "response": { "subtype": "success", "request_id": request_id, "response": response }
        }))
    }

    /// Asks Claude Code to stop what it's doing.
    pub fn interrupt(&mut self) -> bool {
        let id = format!("fenestra-{}", self.next_request);
        self.next_request += 1;
        self.send_json(&json!({
            "type": "control_request",
            "request_id": id,
            "request": { "subtype": "interrupt" }
        }))
    }

    pub fn close(&self) {
        self.proc.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_command() {
        let c = start_command(
            "/home/dev/.local/bin/claude",
            &StartOptions {
                dir: "/home/dev".into(),
                resume: Some("abc".into()),
                api_key: Some("k".into()),
                ..Default::default()
            },
        );
        assert!(c.starts_with("IFS= read -r k;"));
        assert!(c.contains(
            "cd /home/dev && exec /home/dev/.local/bin/claude -p --input-format stream-json"
        ));
        assert!(c.contains("--permission-prompt-tool stdio --resume abc"));
        assert!(!c.contains("k\n"));
    }

    #[test]
    fn reads_the_stream() {
        let e = parse_line(
            r#"{"type":"system","subtype":"init","session_id":"s1","model":"claude-opus-5-6","cwd":"/home/dev","tools":["Bash"]}"#,
        );
        assert_eq!(
            e,
            vec![CcEvent::Started {
                session_id: "s1".into(),
                model: "claude-opus-5-6".into(),
                cwd: "/home/dev".into()
            }]
        );
        let e = parse_line(
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Checking."},{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"df -h"}}]},"session_id":"s1"}"#,
        );
        assert_eq!(e.len(), 2);
        assert_eq!(
            e[1],
            CcEvent::ToolUse {
                id: "t1".into(),
                name: "Bash".into(),
                title: "Run: df -h".into()
            }
        );
        let e = parse_line(
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":[{"type":"text","text":"ok"}],"is_error":false}]}}"#,
        );
        assert_eq!(
            e,
            vec![CcEvent::ToolResult {
                id: "t1".into(),
                ok: true,
                output: "ok".into()
            }]
        );
        let e = parse_line(
            r#"{"type":"control_request","request_id":"r9","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"systemctl restart nginx"}}}"#,
        );
        match &e[0] {
            CcEvent::Permission {
                request_id, title, ..
            } => {
                assert_eq!(request_id, "r9");
                assert_eq!(title, "Run: systemctl restart nginx");
            }
            other => panic!("{other:?}"),
        }
        let e = parse_line(
            r#"{"type":"result","subtype":"success","is_error":false,"result":"Done.","total_cost_usd":0.012,"session_id":"s1"}"#,
        );
        assert!(matches!(
            &e[0],
            CcEvent::Finished {
                ok: true,
                cost_usd: Some(_),
                ..
            }
        ));
        assert_eq!(
            parse_line("not json"),
            vec![CcEvent::Log("not json".into())]
        );
        assert!(parse_detect("/home/dev/.local/bin/claude\n2.1.0 (Claude Code)\n").is_some());
        assert!(parse_detect("").is_none());
    }
}
