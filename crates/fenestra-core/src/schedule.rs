//! Task Scheduler: the user's cron jobs, which Fenestra can add, pause and
//! delete, and the server's own timed jobs (systemd timers and system cron
//! files), which it only shows.
//!
//! A task Fenestra adds is a crontab line with a `# fenestra-task: <name>`
//! line above it. A paused line starts with `#off# `, so pausing keeps the
//! line and its schedule. Every change rewrites the crontab with
//! `crontab -`, and only if it hasn't changed since it was read.

use sha2::{Digest, Sha256};

use crate::quote::sh_quote;

const MARK: &str = "# fenestra-task: ";
const OFF: &str = "#off# ";

pub const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

/// When a task runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum When {
    EveryMinutes(u32),
    Hourly {
        minute: u32,
    },
    Daily {
        hour: u32,
        minute: u32,
    },
    Weekly {
        day: u32,
        hour: u32,
        minute: u32,
    },
    Monthly {
        day: u32,
        hour: u32,
        minute: u32,
    },
    Startup,
    /// Any other cron schedule, as written.
    Custom(String),
}

fn two(n: u32) -> String {
    format!("{n:02}")
}

fn clock(hour: u32, minute: u32) -> String {
    let (h, ampm) = match hour {
        0 => (12, "AM"),
        1..=11 => (hour, "AM"),
        12 => (12, "PM"),
        _ => (hour - 12, "PM"),
    };
    format!("{h}:{} {ampm}", two(minute))
}

fn ordinal(n: u32) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

impl When {
    pub fn to_cron(&self) -> String {
        match self {
            When::EveryMinutes(n) => format!("*/{} * * * *", (*n).clamp(1, 59)),
            When::Hourly { minute } => format!("{} * * * *", minute % 60),
            When::Daily { hour, minute } => format!("{} {} * * *", minute % 60, hour % 24),
            When::Weekly { day, hour, minute } => {
                format!("{} {} * * {}", minute % 60, hour % 24, day % 7)
            }
            When::Monthly { day, hour, minute } => {
                format!("{} {} {} * *", minute % 60, hour % 24, (*day).clamp(1, 28))
            }
            When::Startup => "@reboot".into(),
            When::Custom(s) => s.clone(),
        }
    }

    /// Reads the schedule part of a crontab line.
    pub fn from_cron(s: &str) -> When {
        let s = s.trim();
        match s {
            "@reboot" => return When::Startup,
            "@hourly" => return When::Hourly { minute: 0 },
            "@daily" | "@midnight" => return When::Daily { hour: 0, minute: 0 },
            "@weekly" => {
                return When::Weekly {
                    day: 0,
                    hour: 0,
                    minute: 0,
                }
            }
            "@monthly" => {
                return When::Monthly {
                    day: 1,
                    hour: 0,
                    minute: 0,
                }
            }
            _ => {}
        }
        let f: Vec<&str> = s.split_whitespace().collect();
        let num = |x: &str, max: u32| x.parse::<u32>().ok().filter(|n| *n <= max);
        if f.len() == 5 {
            if let Some(n) = f[0].strip_prefix("*/").and_then(|n| num(n, 59)) {
                if f[1..] == ["*", "*", "*", "*"] && n > 0 {
                    return When::EveryMinutes(n);
                }
            }
            if let (Some(m), true) = (num(f[0], 59), f[2] == "*" && f[3] == "*") {
                match (f[1], f[4]) {
                    ("*", "*") => return When::Hourly { minute: m },
                    (h, "*") => {
                        if let Some(h) = num(h, 23) {
                            return When::Daily { hour: h, minute: m };
                        }
                    }
                    (h, d) => {
                        if let (Some(h), Some(d)) = (num(h, 23), num(d, 7)) {
                            return When::Weekly {
                                day: d % 7,
                                hour: h,
                                minute: m,
                            };
                        }
                    }
                }
            }
            if let (Some(m), Some(h), Some(d)) = (num(f[0], 59), num(f[1], 23), num(f[2], 31)) {
                if f[3] == "*" && f[4] == "*" && d > 0 {
                    return When::Monthly {
                        day: d,
                        hour: h,
                        minute: m,
                    };
                }
            }
        }
        When::Custom(s.to_string())
    }

    /// "Every day at 2:30 AM".
    pub fn describe(&self) -> String {
        match self {
            When::EveryMinutes(1) => "Every minute".into(),
            When::EveryMinutes(n) => format!("Every {n} minutes"),
            When::Hourly { minute: 0 } => "Every hour, on the hour".into(),
            When::Hourly { minute } => format!("Every hour at :{}", two(*minute)),
            When::Daily { hour, minute } => format!("Every day at {}", clock(*hour, *minute)),
            When::Weekly { day, hour, minute } => format!(
                "Every {} at {}",
                DAYS[(*day % 7) as usize],
                clock(*hour, *minute)
            ),
            When::Monthly { day, hour, minute } => format!(
                "On the {} of every month at {}",
                ordinal(*day),
                clock(*hour, *minute)
            ),
            When::Startup => "When the server starts".into(),
            When::Custom(s) => format!("Custom schedule ({s})"),
        }
    }

    /// A cron schedule Fenestra will write: five fields of digits and
    /// `*,-/`, or one of the @ words.
    pub fn valid(&self) -> bool {
        let s = self.to_cron();
        if s.starts_with('@') {
            return matches!(
                s.as_str(),
                "@reboot"
                    | "@hourly"
                    | "@daily"
                    | "@midnight"
                    | "@weekly"
                    | "@monthly"
                    | "@yearly"
                    | "@annually"
            );
        }
        let f: Vec<&str> = s.split_whitespace().collect();
        f.len() == 5
            && f.iter().all(|x| {
                !x.is_empty() && x.chars().all(|c| c.is_ascii_digit() || "*,-/".contains(c))
            })
    }
}

/// One line of the user's crontab that runs something.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    /// The line's index in the crontab text (its schedule line).
    pub line: usize,
    pub name: String,
    pub when: When,
    pub command: String,
    pub enabled: bool,
    /// Added by Fenestra (it has a name line above it).
    pub ours: bool,
}

/// Splits a crontab schedule line into its schedule and command.
fn split_line(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    if line.starts_with('@') {
        let (w, rest) = line.split_once(char::is_whitespace)?;
        return Some((w.to_string(), rest.trim().to_string()));
    }
    let mut parts = line
        .splitn(6, char::is_whitespace)
        .filter(|p| !p.is_empty());
    let mut fields = Vec::new();
    for _ in 0..5 {
        fields.push(parts.next()?);
    }
    let first = fields[0].chars().next()?;
    if !(first.is_ascii_digit() || first == '*') {
        return None;
    }
    // splitn keeps empty pieces for double spaces; rebuild the rest from the
    // original text after the fifth field.
    let mut idx = 0;
    let bytes = line.as_bytes();
    for _ in 0..5 {
        while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
            idx += 1;
        }
        while idx < bytes.len() && !bytes[idx].is_ascii_whitespace() {
            idx += 1;
        }
    }
    let command = line[idx..].trim().to_string();
    if command.is_empty() {
        return None;
    }
    Some((fields.join(" "), command))
}

/// In crontab, `%` starts the command's input; a literal one is `\%`.
fn cron_escape(cmd: &str) -> String {
    cmd.replace('%', "\\%")
}

fn cron_unescape(cmd: &str) -> String {
    cmd.replace("\\%", "%")
}

fn short_name(command: &str) -> String {
    let first = command.split_whitespace().next().unwrap_or(command);
    first.rsplit('/').next().unwrap_or(first).to_string()
}

/// The jobs in a crontab, in order.
pub fn parse_crontab(text: &str) -> Vec<Job> {
    let lines: Vec<&str> = text.lines().collect();
    let mut jobs = Vec::new();
    for (i, raw) in lines.iter().enumerate() {
        let (enabled, body) = match raw.strip_prefix(OFF) {
            Some(rest) => (false, rest),
            None => (true, *raw),
        };
        if enabled && raw.trim_start().starts_with('#') {
            continue;
        }
        let Some((sched, cmd)) = split_line(body) else {
            continue;
        };
        let name = i
            .checked_sub(1)
            .and_then(|p| lines[p].strip_prefix(MARK))
            .map(|n| n.trim().to_string());
        let command = cron_unescape(&cmd);
        jobs.push(Job {
            line: i,
            ours: name.is_some(),
            name: name.unwrap_or_else(|| short_name(&command)),
            when: When::from_cron(&sched),
            command,
            enabled,
        });
    }
    jobs
}

fn one_line(s: &str) -> bool {
    !s.trim().is_empty() && !s.contains(['\n', '\r', '\0'])
}

/// The crontab with a new task added at the end.
pub fn add(text: &str, name: &str, when: &When, command: &str) -> anyhow::Result<String> {
    if !one_line(name) || name.len() > 80 {
        anyhow::bail!("Give the task a short name on one line.");
    }
    if !one_line(command) {
        anyhow::bail!("The command has to be one line.");
    }
    if !when.valid() {
        anyhow::bail!("That schedule isn't one cron understands.");
    }
    let mut out = text.to_string();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&format!(
        "{MARK}{}\n{} {}\n",
        name.trim(),
        when.to_cron(),
        cron_escape(command.trim())
    ));
    Ok(out)
}

fn with_lines(text: &str, f: impl FnOnce(&mut Vec<String>)) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    f(&mut lines);
    let mut out = lines.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

/// Pauses or resumes the job on `line`.
pub fn set_enabled(text: &str, line: usize, enabled: bool) -> anyhow::Result<String> {
    let jobs = parse_crontab(text);
    let job = jobs
        .iter()
        .find(|j| j.line == line)
        .ok_or_else(|| anyhow::anyhow!("That task isn't in the schedule any more."))?;
    if job.enabled == enabled {
        return Ok(text.to_string());
    }
    Ok(with_lines(text, |lines| {
        let l = &mut lines[line];
        *l = if enabled {
            l.strip_prefix(OFF).unwrap_or(l).to_string()
        } else {
            format!("{OFF}{l}")
        };
    }))
}

/// Removes the job on `line`, and its name line if Fenestra added it.
pub fn remove(text: &str, line: usize) -> anyhow::Result<String> {
    let jobs = parse_crontab(text);
    let job = jobs
        .iter()
        .find(|j| j.line == line)
        .ok_or_else(|| anyhow::anyhow!("That task isn't in the schedule any more."))?;
    let ours = job.ours;
    Ok(with_lines(text, |lines| {
        lines.remove(line);
        if ours {
            lines.remove(line - 1);
        }
    }))
}

/// Reads the user's crontab. Prints nothing when there is none, and
/// `nocron` when cron isn't installed.
pub fn read_command() -> &'static str {
    "command -v crontab >/dev/null 2>&1 || { echo nocron; exit 0; }; crontab -l 2>/dev/null; true"
}

pub fn fingerprint(text: &str) -> String {
    let mut h = Sha256::new();
    h.update(text.as_bytes());
    format!("{:x}", h.finalize())
}

/// Writes a new crontab (sent on stdin) only if the current one still has
/// the fingerprint it had when it was read. Prints `changed` if it didn't.
pub fn write_command(old_fingerprint: &str) -> String {
    format!(
        "cur=$(crontab -l 2>/dev/null; printf x); cur=${{cur%x}}; \
         if [ \"$(printf %s \"$cur\" | sha256sum | cut -d' ' -f1)\" = {} ]; then crontab -; else cat >/dev/null; echo changed; fi",
        sh_quote(old_fingerprint)
    )
}

/// A timed job of the server's own: a systemd timer or a system cron file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemTask {
    pub name: String,
    pub when: String,
    /// What it starts (a service, or a command).
    pub runs: String,
    /// Microseconds since 1970, when known.
    pub next: Option<u64>,
    pub last: Option<u64>,
}

/// Lists systemd timers and system cron jobs. Each part prints a marker
/// line first.
pub fn system_command() -> &'static str {
    "echo '@@timers'; systemctl list-timers --all --no-pager -o json 2>/dev/null; echo; \
     echo '@@crontab'; cat /etc/crontab 2>/dev/null; \
     for f in /etc/cron.d/*; do [ -f \"$f\" ] && { echo \"@@crond $(basename \"$f\")\"; cat \"$f\" 2>/dev/null; }; done; \
     for p in hourly daily weekly monthly; do for f in /etc/cron.$p/*; do [ -f \"$f\" ] && echo \"@@periodic $p $(basename \"$f\")\"; done; done; true"
}

fn json_usec(v: &serde_json::Value) -> Option<u64> {
    match v {
        serde_json::Value::Number(n) => n.as_u64().filter(|n| *n > 0),
        _ => None,
    }
}

pub fn parse_system(out: &str) -> Vec<SystemTask> {
    let mut tasks = Vec::new();
    let mut section = String::new();
    let mut file = String::new();
    let mut json = String::new();
    for line in out.lines() {
        if let Some(rest) = line.strip_prefix("@@") {
            let mut it = rest.split_whitespace();
            section = it.next().unwrap_or("").to_string();
            match section.as_str() {
                "crond" => file = it.next().unwrap_or("").to_string(),
                "periodic" => {
                    let period = it.next().unwrap_or("");
                    let name = it.collect::<Vec<_>>().join(" ");
                    let when = match period {
                        "hourly" => "Every hour",
                        "daily" => "Every day",
                        "weekly" => "Every week",
                        _ => "Every month",
                    };
                    tasks.push(SystemTask {
                        name,
                        when: when.into(),
                        runs: format!("/etc/cron.{period}"),
                        next: None,
                        last: None,
                    });
                }
                _ => {}
            }
            continue;
        }
        match section.as_str() {
            "timers" => json.push_str(line),
            "crontab" | "crond" => {
                let l = line.trim();
                if l.is_empty() || l.starts_with('#') || l.contains('=') && !l.contains(' ') {
                    continue;
                }
                // System crontabs have a user field after the schedule.
                if let Some((sched, rest)) = split_line(l) {
                    let mut it = rest.splitn(2, char::is_whitespace);
                    let _user = it.next();
                    let cmd = it.next().unwrap_or("").trim().to_string();
                    if cmd.contains("run-parts") || cmd.is_empty() {
                        continue;
                    }
                    let name = if section == "crond" {
                        file.clone()
                    } else {
                        short_name(&cmd)
                    };
                    tasks.push(SystemTask {
                        name,
                        when: When::from_cron(&sched).describe(),
                        runs: cron_unescape(&cmd),
                        next: None,
                        last: None,
                    });
                }
            }
            _ => {}
        }
    }
    if let Ok(serde_json::Value::Array(items)) =
        serde_json::from_str::<serde_json::Value>(json.trim())
    {
        let mut timers: Vec<SystemTask> = items
            .iter()
            .filter_map(|t| {
                let unit = t.get("unit")?.as_str()?.to_string();
                Some(SystemTask {
                    name: unit.trim_end_matches(".timer").to_string(),
                    when: "Timer".into(),
                    runs: t
                        .get("activates")
                        .and_then(|a| a.as_str())
                        .unwrap_or("")
                        .to_string(),
                    next: t.get("next").and_then(json_usec),
                    last: t.get("last").and_then(json_usec),
                })
            })
            .collect();
        timers.append(&mut tasks);
        return timers;
    }
    tasks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedules_round_trip() {
        for w in [
            When::EveryMinutes(15),
            When::Hourly { minute: 5 },
            When::Daily {
                hour: 2,
                minute: 30,
            },
            When::Weekly {
                day: 1,
                hour: 9,
                minute: 0,
            },
            When::Monthly {
                day: 3,
                hour: 23,
                minute: 59,
            },
            When::Startup,
        ] {
            assert_eq!(When::from_cron(&w.to_cron()), w, "{}", w.to_cron());
            assert!(w.valid());
        }
        assert_eq!(
            When::Daily {
                hour: 2,
                minute: 30
            }
            .describe(),
            "Every day at 2:30 AM"
        );
        assert_eq!(
            When::Weekly {
                day: 5,
                hour: 18,
                minute: 5
            }
            .describe(),
            "Every Friday at 6:05 PM"
        );
        assert_eq!(
            When::from_cron("0 0 1 1 *"),
            When::Custom("0 0 1 1 *".into())
        );
        assert!(!When::Custom("0 0 * * * ; rm".into()).valid());
        assert!(!When::Custom("@sometimes".into()).valid());
    }

    #[test]
    fn edits_a_crontab() {
        let start = "MAILTO=\"\"\n# my notes\n*/5 * * * * /usr/bin/check.sh --quiet\n";
        let jobs = parse_crontab(start);
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].name, "check.sh");
        assert!(!jobs[0].ours);
        assert_eq!(jobs[0].when, When::EveryMinutes(5));

        let t = add(
            start,
            "Backup",
            &When::Daily { hour: 3, minute: 0 },
            "tar czf /tmp/b-$(date +%F).tgz ~/site",
        )
        .unwrap();
        assert!(t.contains(
            "# fenestra-task: Backup\n0 3 * * * tar czf /tmp/b-$(date +\\%F).tgz ~/site\n"
        ));
        let jobs = parse_crontab(&t);
        assert_eq!(jobs.len(), 2);
        let b = &jobs[1];
        assert!(b.ours && b.enabled);
        assert_eq!(b.name, "Backup");
        assert_eq!(b.command, "tar czf /tmp/b-$(date +%F).tgz ~/site");

        let paused = set_enabled(&t, b.line, false).unwrap();
        assert!(paused.contains("#off# 0 3 * * *"));
        let jobs = parse_crontab(&paused);
        assert!(!jobs[1].enabled);
        assert_eq!(jobs[1].name, "Backup");
        let back = set_enabled(&paused, b.line, true).unwrap();
        assert_eq!(back, t);

        let gone = remove(&t, b.line).unwrap();
        assert_eq!(gone, start);
        let gone2 = remove(start, 2).unwrap();
        assert_eq!(gone2, "MAILTO=\"\"\n# my notes\n");
        assert!(remove(start, 0).is_err());
        assert!(add(start, "x", &When::Startup, "a\nb").is_err());
        assert!(add(start, "", &When::Startup, "a").is_err());
    }

    #[test]
    fn reads_system_tasks() {
        let out = r#"@@timers
[{"next":1766700000000000,"left":100,"last":null,"passed":null,"unit":"apt-daily.timer","activates":"apt-daily.service"}]

@@crontab
SHELL=/bin/sh
17 *	* * *	root	cd / && run-parts --report /etc/cron.hourly
@@crond certbot
0 */12 * * * root test -x /usr/bin/certbot && certbot -q renew
@@periodic daily logrotate
"#;
        let t = parse_system(out);
        assert_eq!(t.len(), 3);
        assert_eq!(t[0].name, "apt-daily");
        assert_eq!(t[0].next, Some(1766700000000000));
        assert_eq!(t[0].last, None);
        assert_eq!(t[1].name, "certbot");
        assert!(t[1].runs.starts_with("test -x"));
        assert_eq!(t[2].name, "logrotate");
        assert_eq!(t[2].when, "Every day");
        assert!(write_command("abc").contains("abc ]"));
    }
}
