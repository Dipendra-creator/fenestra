//! Event Viewer: the server's system journal, read with `journalctl`.
//!
//! Reading every service's log usually needs admin rights, so the command
//! is run with `Session::exec_admin`. Nothing here changes the server.

use crate::quote::sh_quote;

/// Journal priorities, as Windows names its event levels.
pub fn level_name(priority: u8) -> &'static str {
    match priority {
        0..=2 => "Critical",
        3 => "Error",
        4 => "Warning",
        5 | 6 => "Information",
        _ => "Verbose",
    }
}

/// Which events a view shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Log {
    /// Everything in the journal.
    All,
    /// The kernel and the service manager, like Windows' System log.
    System,
    /// Sign-ins, sudo and other security messages.
    Security,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    pub log: Log,
    /// Show this priority and more serious ones (0 = critical … 7 = debug).
    pub max_priority: u8,
    /// Only events newer than this many seconds; `None` for all of them.
    pub since_secs: Option<u64>,
    /// Only this program or service.
    pub source: Option<String>,
    /// Only events whose message contains this, ignoring case.
    pub text: Option<String>,
    pub limit: u32,
}

impl Default for Query {
    fn default() -> Self {
        Self {
            log: Log::All,
            max_priority: 6,
            since_secs: Some(24 * 3600),
            source: None,
            text: None,
            limit: 500,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    /// Microseconds since 1970.
    pub micros: u64,
    pub priority: u8,
    /// The program that wrote it (`sshd`, `nginx`, `kernel`).
    pub source: String,
    /// The systemd unit it came from, when there is one.
    pub unit: Option<String>,
    pub pid: Option<u32>,
    pub host: String,
    pub message: String,
    pub cursor: String,
}

impl Event {
    pub fn secs(&self) -> u64 {
        self.micros / 1_000_000
    }
}

fn safe_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 120
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.@:".contains(c))
}

/// The `journalctl` command for a query. Newest first.
pub fn command(q: &Query) -> String {
    let mut cmd = format!(
        "journalctl --no-pager -q -o json -r -n {} -p 0..{}",
        q.limit.clamp(1, 5000),
        q.max_priority.min(7)
    );
    if let Some(s) = q.since_secs {
        cmd.push_str(&format!(" --since=-{}s", s.max(1)));
    }
    if let Some(text) = q.text.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        // A plain search, not a pattern: escape what PCRE treats specially.
        let mut pat = String::new();
        for c in text.chars().take(200) {
            if "\\^$.|?*+()[]{}".contains(c) {
                pat.push('\\');
            }
            pat.push(c);
        }
        cmd.push_str(&format!(" --case-sensitive=false -g {}", sh_quote(&pat)));
    }
    // Matches on the same field are "or", different fields "and", and "+"
    // joins groups with "or". A chosen source is precise enough alone, and
    // mixing it into a log's groups would widen them, so it wins.
    let source = q.source.as_deref().filter(|s| safe_name(s));
    let matches: Vec<String> = match (source, q.log) {
        (Some(s), _) => vec![source_match(s)],
        (None, Log::All) => vec![],
        (None, Log::System) => vec![
            "_TRANSPORT=kernel".into(),
            "+".into(),
            "SYSLOG_IDENTIFIER=systemd".into(),
        ],
        (None, Log::Security) => vec![
            "SYSLOG_FACILITY=4".into(),
            "SYSLOG_FACILITY=10".into(),
            "+".into(),
            "SYSLOG_IDENTIFIER=sshd".into(),
            "SYSLOG_IDENTIFIER=sudo".into(),
            "SYSLOG_IDENTIFIER=su".into(),
            "SYSLOG_IDENTIFIER=systemd-logind".into(),
            "SYSLOG_IDENTIFIER=login".into(),
        ],
    };
    if !matches.is_empty() {
        cmd.push(' ');
        cmd.push_str(&matches.join(" "));
    }
    cmd.push_str(" 2>&1");
    cmd
}

fn source_match(s: &str) -> String {
    if s.ends_with(".service") || s.ends_with(".timer") || s.ends_with(".socket") {
        format!("_SYSTEMD_UNIT={s}")
    } else {
        format!("SYSLOG_IDENTIFIER={s}")
    }
}

/// Counts of errors and warnings in the last day, and the programs that
/// wrote to the journal lately, for the overview.
pub fn summary_command() -> String {
    "echo crit $(journalctl --no-pager -q -p 0..2 --since=-86400s 2>/dev/null | wc -l); \
     echo err $(journalctl --no-pager -q -p 3..3 --since=-86400s 2>/dev/null | wc -l); \
     echo warn $(journalctl --no-pager -q -p 4..4 --since=-86400s 2>/dev/null | wc -l); \
     journalctl --no-pager -q --since=-604800s -F SYSLOG_IDENTIFIER 2>/dev/null | sort | head -300 | sed 's/^/src /'; \
     journalctl --no-pager -q -n 1 >/dev/null 2>&1 && echo journal yes || echo journal no"
        .to_string()
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub critical: u64,
    pub errors: u64,
    pub warnings: u64,
    pub sources: Vec<String>,
    pub has_journal: bool,
}

pub fn parse_summary(out: &str) -> Summary {
    let mut s = Summary::default();
    for line in out.lines() {
        let (k, v) = line.split_once(' ').unwrap_or((line, ""));
        match k {
            "crit" => s.critical = v.trim().parse().unwrap_or(0),
            "err" => s.errors = v.trim().parse().unwrap_or(0),
            "warn" => s.warnings = v.trim().parse().unwrap_or(0),
            "src" if !v.trim().is_empty() => s.sources.push(v.trim().to_string()),
            "journal" => s.has_journal = v.trim() == "yes",
            _ => {}
        }
    }
    s
}

/// A journal field is a string, or an array of bytes when it isn't UTF-8.
fn field(v: &serde_json::Value, key: &str) -> Option<String> {
    match v.get(key)? {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Array(a) => {
            let bytes: Vec<u8> = a
                .iter()
                .filter_map(|b| b.as_u64())
                .map(|b| b as u8)
                .collect();
            Some(String::from_utf8_lossy(&bytes).into_owned())
        }
        serde_json::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Reads `journalctl -o json` output. Lines that aren't events (like a note
/// that the journal can't be opened) are skipped.
pub fn parse(out: &str) -> Vec<Event> {
    let mut events = Vec::new();
    for line in out.lines() {
        let line = line.trim();
        if !line.starts_with('{') {
            continue;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let micros = field(&v, "__REALTIME_TIMESTAMP")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let priority = field(&v, "PRIORITY")
            .and_then(|s| s.parse().ok())
            .unwrap_or(6u8)
            .min(7);
        let transport = field(&v, "_TRANSPORT").unwrap_or_default();
        let source = field(&v, "SYSLOG_IDENTIFIER")
            .or_else(|| field(&v, "_COMM"))
            .unwrap_or_else(|| {
                if transport == "kernel" {
                    "kernel".into()
                } else {
                    "unknown".into()
                }
            });
        let message = field(&v, "MESSAGE")
            .unwrap_or_default()
            .replace('\r', "")
            .trim_end()
            .to_string();
        events.push(Event {
            micros,
            priority,
            source,
            unit: field(&v, "_SYSTEMD_UNIT").or_else(|| field(&v, "UNIT")),
            pid: field(&v, "_PID")
                .or_else(|| field(&v, "SYSLOG_PID"))
                .and_then(|s| s.parse().ok()),
            host: field(&v, "_HOSTNAME").unwrap_or_default(),
            message,
            cursor: field(&v, "__CURSOR").unwrap_or_default(),
        });
    }
    events
}

/// What `journalctl` said when it read nothing, for the empty view.
pub fn problem(out: &str) -> Option<String> {
    let first = out
        .lines()
        .find(|l| !l.trim().is_empty() && !l.starts_with('{'))?;
    if first.contains("insufficient permissions") {
        return Some("Reading the journal needs admin rights.".into());
    }
    if first.contains("command not found") || first.contains("not found") {
        return Some("This server has no system journal (journalctl isn't installed).".into());
    }
    if first.contains("No journal files") {
        return Some("The server's journal is empty or isn't being kept.".into());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_commands() {
        let q = Query::default();
        let c = command(&q);
        assert!(c.starts_with("journalctl --no-pager -q -o json -r -n 500 -p 0..6 --since=-86400s"));
        let q = Query {
            log: Log::Security,
            source: Some("sshd".into()),
            text: Some("fail (x)".into()),
            since_secs: None,
            ..Query::default()
        };
        let c = command(&q);
        assert!(c.contains("-g 'fail \\(x\\)'"), "{c}");
        assert!(c.ends_with("SYSLOG_IDENTIFIER=sshd 2>&1"), "{c}");
        let sec = command(&Query {
            log: Log::Security,
            ..Query::default()
        });
        assert!(sec.contains("SYSLOG_FACILITY=4 SYSLOG_FACILITY=10 + SYSLOG_IDENTIFIER=sshd"));
        assert!(!c.contains("--since"));
        let bad = Query {
            source: Some("x; rm -rf /".into()),
            ..Query::default()
        };
        assert!(!command(&bad).contains("rm"));
        let unit = Query {
            source: Some("nginx.service".into()),
            ..Query::default()
        };
        assert!(command(&unit).contains("_SYSTEMD_UNIT=nginx.service"));
    }

    #[test]
    fn reads_events() {
        let out = r#"{"__CURSOR":"s=1","__REALTIME_TIMESTAMP":"1766671773000000","PRIORITY":"3","SYSLOG_IDENTIFIER":"nginx","_PID":"42","_HOSTNAME":"box","MESSAGE":"worker exited","_SYSTEMD_UNIT":"nginx.service"}
{"__REALTIME_TIMESTAMP":"1766671772000000","_TRANSPORT":"kernel","MESSAGE":[104,105,255]}
not json"#;
        let ev = parse(out);
        assert_eq!(ev.len(), 2);
        assert_eq!(ev[0].priority, 3);
        assert_eq!(level_name(ev[0].priority), "Error");
        assert_eq!(ev[0].unit.as_deref(), Some("nginx.service"));
        assert_eq!(ev[0].pid, Some(42));
        assert_eq!(ev[0].secs(), 1766671773);
        assert_eq!(ev[1].source, "kernel");
        assert!(ev[1].message.starts_with("hi"));
        assert_eq!(level_name(ev[1].priority), "Information");
    }

    #[test]
    fn reads_summary() {
        let s = parse_summary("crit 0\nerr 4\nwarn 12\nsrc cron\nsrc sshd\njournal yes\n");
        assert_eq!((s.errors, s.warnings), (4, 12));
        assert_eq!(s.sources, vec!["cron", "sshd"]);
        assert!(s.has_journal);
        assert_eq!(
            problem("No journal files were opened due to insufficient permissions."),
            Some("Reading the journal needs admin rights.".into())
        );
    }
}
