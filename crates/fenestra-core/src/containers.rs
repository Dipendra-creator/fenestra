//! Containers: Docker on the server, read with `docker ps` and changed with
//! `docker start`, `stop`, `restart` and `rm`.
//!
//! When the user can't reach Docker's socket directly, the app runs the same
//! commands through `exec_admin`.

use crate::quote::sh_quote;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Container {
    pub id: String,
    pub name: String,
    pub image: String,
    /// `running`, `exited`, `paused`, `restarting`, `created`, `dead`.
    pub state: String,
    /// Docker's own words, like "Up 3 hours" or "Exited (3) 2 days ago".
    pub status: String,
    pub ports: String,
    pub created: String,
    pub cpu: Option<String>,
    pub memory: Option<String>,
}

impl Container {
    pub fn running(&self) -> bool {
        self.state == "running" || self.state == "restarting"
    }

    /// Ports published on the server, like 8080 for "0.0.0.0:8080->80/tcp".
    pub fn host_ports(&self) -> Vec<u16> {
        let mut out = Vec::new();
        for part in self.ports.split(',') {
            let Some((host, _)) = part.trim().split_once("->") else {
                continue;
            };
            if let Some(p) = host.rsplit(':').next().and_then(|p| p.parse().ok()) {
                if !out.contains(&p) {
                    out.push(p);
                }
            }
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Start,
    Stop,
    Restart,
    Remove,
}

impl Action {
    pub fn verb(self) -> &'static str {
        match self {
            Action::Start => "start",
            Action::Stop => "stop",
            Action::Restart => "restart",
            Action::Remove => "remove",
        }
    }
}

/// A container name or ID that's safe to pass to docker.
pub fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && !s.starts_with('-')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

/// Lists every container, then their CPU and memory. Prints `nodocker`
/// when Docker isn't installed, and `denied` when the socket is out of reach.
pub fn list_command() -> &'static str {
    "command -v docker >/dev/null 2>&1 || { echo nodocker; exit 0; }; \
     out=$(docker ps -a --no-trunc --format '{{json .}}' 2>&1); \
     case \"$out\" in *'permission denied'*) echo denied; exit 0;; *'Cannot connect'*|*'failed to connect'*) echo nodaemon; exit 0;; esac; \
     printf '%s\\n' \"$out\"; echo '@@stats'; docker stats --no-stream --no-trunc --format '{{json .}}' 2>/dev/null; true"
}

pub enum Listing {
    NoDocker,
    NoDaemon,
    Denied,
    Containers(Vec<Container>),
}

pub fn parse_list(out: &str) -> Listing {
    let t = out.trim();
    match t {
        "nodocker" => return Listing::NoDocker,
        "denied" => return Listing::Denied,
        "nodaemon" => return Listing::NoDaemon,
        _ => {}
    }
    let (list, stats) = out.split_once("@@stats").unwrap_or((out, ""));
    let mut usage = std::collections::HashMap::new();
    for line in stats.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line.trim()) else {
            continue;
        };
        let id = v
            .get("Container")
            .or_else(|| v.get("ID"))
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let get = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
        usage.insert(id, (get("CPUPerc"), get("MemUsage")));
    }
    let mut out = Vec::new();
    for line in list.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line.trim()) else {
            continue;
        };
        let get = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        let id = get("ID");
        let (cpu, memory) = usage
            .iter()
            .find(|(k, _)| !k.is_empty() && id.starts_with(k.as_str()))
            .map(|(_, v)| v.clone())
            .unwrap_or((None, None));
        out.push(Container {
            name: get("Names").split(',').next().unwrap_or("").to_string(),
            image: get("Image"),
            state: get("State").to_lowercase(),
            status: get("Status"),
            ports: get("Ports"),
            created: get("CreatedAt"),
            id,
            cpu,
            memory,
        });
    }
    // Running first, then by name.
    out.sort_by(|a, b| b.running().cmp(&a.running()).then(a.name.cmp(&b.name)));
    Listing::Containers(out)
}

/// The command for an action on a container. Remove only takes a stopped
/// one, so a running container is never killed by accident.
pub fn action_command(name: &str, action: Action) -> anyhow::Result<String> {
    if !valid_name(name) {
        anyhow::bail!("{name} isn't a container name Fenestra understands.");
    }
    let n = sh_quote(name);
    Ok(match action {
        Action::Start => format!("docker start {n}"),
        Action::Stop => format!("docker stop {n}"),
        Action::Restart => format!("docker restart {n}"),
        Action::Remove => format!("docker rm {n}"),
    })
}

pub fn logs_command(name: &str, lines: u32) -> anyhow::Result<String> {
    if !valid_name(name) {
        anyhow::bail!("{name} isn't a container name Fenestra understands.");
    }
    Ok(format!(
        "docker logs --tail {} --timestamps {} 2>&1",
        lines.clamp(10, 5000),
        sh_quote(name)
    ))
}

/// A shell inside the container, for Terminal.
pub fn shell_command(name: &str, admin: bool) -> anyhow::Result<String> {
    if !valid_name(name) {
        anyhow::bail!("{name} isn't a container name Fenestra understands.");
    }
    let sudo = if admin { "sudo " } else { "" };
    Ok(format!(
        "{sudo}docker exec -it {0} sh -c 'command -v bash >/dev/null && exec bash || exec sh'",
        sh_quote(name)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_containers() {
        let out = r#"{"ID":"2aa943d10ab3103d","Image":"nginx:alpine","Names":"web-demo","Ports":"0.0.0.0:8088->80/tcp, :::8088->80/tcp","State":"running","Status":"Up 2 minutes","CreatedAt":"2026-12-25 14:35:25 +0000 UTC"}
{"ID":"2d3a3c7281ea","Image":"nginx:alpine","Names":"old-job","Ports":"","State":"exited","Status":"Exited (3) 1 minute ago"}
@@stats
{"Container":"2aa943d10ab3103d","CPUPerc":"0.17%","MemUsage":"5.0MiB / 15.7GiB"}
"#;
        let Listing::Containers(c) = parse_list(out) else {
            panic!("containers")
        };
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].name, "web-demo");
        assert!(c[0].running());
        assert_eq!(c[0].host_ports(), vec![8088]);
        assert_eq!(c[0].cpu.as_deref(), Some("0.17%"));
        assert!(!c[1].running());
        assert_eq!(c[1].cpu, None);
        assert!(matches!(parse_list("denied\n"), Listing::Denied));
        assert!(matches!(parse_list("nodocker"), Listing::NoDocker));
    }

    #[test]
    fn builds_commands() {
        assert_eq!(
            action_command("web-demo", Action::Remove).unwrap(),
            "docker rm web-demo"
        );
        assert!(action_command("x; rm -rf /", Action::Stop).is_err());
        assert!(action_command("--all", Action::Stop).is_err());
        assert!(logs_command("cache", 100).unwrap().contains("--tail 100"));
        assert!(shell_command("cache", true)
            .unwrap()
            .starts_with("sudo docker exec -it cache"));
    }
}
