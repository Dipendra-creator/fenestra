//! Parsers for what Ubuntu prints. They take plain text and return plain data,
//! so they are easy to test and to reuse from any front end.

use serde::{Deserialize, Serialize};

/// One running process, from `ps`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Process {
    pub pid: u32,
    pub ppid: u32,
    pub user: String,
    pub cpu: f32,
    pub mem: f32,
    /// Resident memory in bytes.
    pub rss: u64,
    pub state: String,
    /// Seconds since the process started.
    pub elapsed: u64,
    /// A short name, like `nginx` or `[kworker/0:1]`.
    pub name: String,
    pub command: String,
}

/// The `ps` command whose output [`processes`] reads.
pub const PS_COMMAND: &str =
    "LC_ALL=C ps -eo pid=,ppid=,user:32=,pcpu=,pmem=,rss=,stat=,etimes=,args= --sort=-pcpu";

pub fn processes(text: &str) -> Vec<Process> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let (
            Some(pid),
            Some(ppid),
            Some(user),
            Some(cpu),
            Some(mem),
            Some(rss),
            Some(state),
            Some(el),
        ) = (
            it.next(),
            it.next(),
            it.next(),
            it.next(),
            it.next(),
            it.next(),
            it.next(),
            it.next(),
        )
        else {
            continue;
        };
        let Ok(pid) = pid.parse() else { continue };
        let command: Vec<&str> = it.collect();
        let command = command.join(" ");
        let name = process_name(&command);
        out.push(Process {
            pid,
            ppid: ppid.parse().unwrap_or(0),
            user: user.to_string(),
            cpu: cpu.parse().unwrap_or(0.0),
            mem: mem.parse().unwrap_or(0.0),
            rss: rss.parse::<u64>().unwrap_or(0) * 1024,
            state: state.to_string(),
            elapsed: el.parse().unwrap_or(0),
            name,
            command,
        });
    }
    out
}

fn process_name(command: &str) -> String {
    if command.starts_with('[') {
        return command.to_string();
    }
    let first = command.split_whitespace().next().unwrap_or("");
    let base = first.rsplit('/').next().unwrap_or(first);
    base.trim_end_matches(':').to_string()
}

/// Raw counters from one read of `/proc`. Two samples give rates.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Sample {
    /// Total and idle jiffies for the whole machine.
    pub cpu: (u64, u64),
    /// Total and idle jiffies for each core.
    pub cores: Vec<(u64, u64)>,
    pub mem_total: u64,
    pub mem_available: u64,
    pub swap_total: u64,
    pub swap_free: u64,
    pub net_rx: u64,
    pub net_tx: u64,
    pub disk_read: u64,
    pub disk_write: u64,
    pub load: [f32; 3],
    pub uptime: f64,
    pub procs_running: u32,
}

/// Prints every file [`sample`] reads, each after a `@@name` line.
pub const SAMPLE_COMMAND: &str =
    "for f in stat meminfo net/dev diskstats loadavg uptime; do echo \"@@$f\"; cat /proc/$f; done";

pub fn sections(text: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("@@") {
        let after = &rest[start + 2..];
        let name_end = after.find('\n').unwrap_or(after.len());
        let name = after[..name_end].trim();
        let body_start = (name_end + 1).min(after.len());
        let body = &after[body_start..];
        let end = body.find("\n@@").map(|i| i + 1).unwrap_or(body.len());
        out.push((name, &body[..end]));
        rest = &body[end..];
    }
    out
}

pub fn sample(text: &str) -> Sample {
    let mut s = Sample::default();
    for (name, body) in sections(text) {
        match name {
            "stat" => {
                for line in body.lines() {
                    if let Some(rest) = line.strip_prefix("cpu") {
                        let is_total = rest.starts_with(' ');
                        let nums: Vec<u64> = rest
                            .split_whitespace()
                            .skip(if is_total { 0 } else { 1 })
                            .filter_map(|n| n.parse().ok())
                            .collect();
                        if nums.len() >= 4 {
                            // guest and guest_nice are already counted in user and nice.
                            let total: u64 = nums.iter().take(8).sum();
                            let idle = nums[3] + nums.get(4).copied().unwrap_or(0);
                            if is_total {
                                s.cpu = (total, idle);
                            } else {
                                s.cores.push((total, idle));
                            }
                        }
                    } else if let Some(n) = line.strip_prefix("procs_running ") {
                        s.procs_running = n.trim().parse().unwrap_or(0);
                    }
                }
            }
            "meminfo" => {
                for line in body.lines() {
                    let mut it = line.split_whitespace();
                    let (Some(key), Some(val)) = (it.next(), it.next()) else {
                        continue;
                    };
                    let bytes = val.parse::<u64>().unwrap_or(0) * 1024;
                    match key {
                        "MemTotal:" => s.mem_total = bytes,
                        "MemAvailable:" => s.mem_available = bytes,
                        "SwapTotal:" => s.swap_total = bytes,
                        "SwapFree:" => s.swap_free = bytes,
                        _ => {}
                    }
                }
            }
            "net/dev" => {
                for line in body.lines().skip(2) {
                    let Some((iface, rest)) = line.split_once(':') else {
                        continue;
                    };
                    if iface.trim() == "lo" {
                        continue;
                    }
                    let nums: Vec<u64> = rest
                        .split_whitespace()
                        .filter_map(|n| n.parse().ok())
                        .collect();
                    if nums.len() >= 9 {
                        s.net_rx += nums[0];
                        s.net_tx += nums[8];
                    }
                }
            }
            "diskstats" => {
                for line in body.lines() {
                    let f: Vec<&str> = line.split_whitespace().collect();
                    if f.len() < 10 || !is_whole_disk(f[2]) {
                        continue;
                    }
                    s.disk_read += f[5].parse::<u64>().unwrap_or(0) * 512;
                    s.disk_write += f[9].parse::<u64>().unwrap_or(0) * 512;
                }
            }
            "loadavg" => {
                let v: Vec<f32> = body
                    .split_whitespace()
                    .take(3)
                    .filter_map(|n| n.parse().ok())
                    .collect();
                if v.len() == 3 {
                    s.load = [v[0], v[1], v[2]];
                }
            }
            "uptime" => {
                s.uptime = body
                    .split_whitespace()
                    .next()
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(0.0);
            }
            _ => {}
        }
    }
    s
}

fn is_whole_disk(name: &str) -> bool {
    let b = name.as_bytes();
    let tail_alpha = |prefix: &str| {
        name.strip_prefix(prefix)
            .is_some_and(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_lowercase()))
    };
    if tail_alpha("sd") || tail_alpha("vd") || tail_alpha("xvd") || tail_alpha("hd") {
        return true;
    }
    // nvme0n1 but not nvme0n1p1; mmcblk0 but not mmcblk0p1.
    if let Some(r) = name.strip_prefix("nvme") {
        return r.contains('n') && !r.contains('p');
    }
    if let Some(r) = name.strip_prefix("mmcblk") {
        return !r.is_empty() && r.chars().all(|c| c.is_ascii_digit());
    }
    let _ = b;
    false
}

/// Rates worked out from two samples taken `secs` apart.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rates {
    /// 0..=100 for the whole machine.
    pub cpu: f32,
    pub cores: Vec<f32>,
    pub net_rx: f64,
    pub net_tx: f64,
    pub disk_read: f64,
    pub disk_write: f64,
}

pub fn rates(a: &Sample, b: &Sample, secs: f64) -> Rates {
    let pct = |a: (u64, u64), b: (u64, u64)| {
        let total = b.0.saturating_sub(a.0) as f64;
        let idle = b.1.saturating_sub(a.1) as f64;
        if total <= 0.0 {
            0.0
        } else {
            (((total - idle) / total) * 100.0).clamp(0.0, 100.0) as f32
        }
    };
    let per = |a: u64, b: u64| {
        if secs <= 0.0 {
            0.0
        } else {
            b.saturating_sub(a) as f64 / secs
        }
    };
    Rates {
        cpu: pct(a.cpu, b.cpu),
        cores: a
            .cores
            .iter()
            .zip(&b.cores)
            .map(|(x, y)| pct(*x, *y))
            .collect(),
        net_rx: per(a.net_rx, b.net_rx),
        net_tx: per(a.net_tx, b.net_tx),
        disk_read: per(a.disk_read, b.disk_read),
        disk_write: per(a.disk_write, b.disk_write),
    }
}

/// One systemd service.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Service {
    pub unit: String,
    pub load: String,
    /// active, inactive, failed, ...
    pub active: String,
    /// running, exited, dead, ...
    pub sub: String,
    /// enabled, disabled, static, ... (empty when unknown)
    pub enabled: String,
    pub description: String,
}

pub const SERVICES_COMMAND: &str = "LC_ALL=C systemctl list-units --type=service --all --no-legend --plain --no-pager; echo '@@files'; LC_ALL=C systemctl list-unit-files --type=service --no-legend --no-pager";

pub fn services(text: &str) -> Vec<Service> {
    let (units, files) = match text.split_once("@@files") {
        Some((a, b)) => (a, b),
        None => (text, ""),
    };
    let mut enabled = std::collections::HashMap::new();
    for line in files.lines() {
        let mut it = line.split_whitespace();
        if let (Some(u), Some(state)) = (it.next(), it.next()) {
            enabled.insert(u.to_string(), state.to_string());
        }
    }
    let mut out = Vec::new();
    for line in units.lines() {
        let line = line.trim_start_matches(['●', '*', ' ']);
        let mut it = line.split_whitespace();
        let (Some(unit), Some(load), Some(active), Some(sub)) =
            (it.next(), it.next(), it.next(), it.next())
        else {
            continue;
        };
        if !unit.ends_with(".service") {
            continue;
        }
        let description: Vec<&str> = it.collect();
        out.push(Service {
            unit: unit.to_string(),
            load: load.to_string(),
            active: active.to_string(),
            sub: sub.to_string(),
            enabled: enabled.get(unit).cloned().unwrap_or_default(),
            description: description.join(" "),
        });
    }
    out.sort_by(|a, b| a.unit.cmp(&b.unit));
    out
}

/// One mounted file system, from `df`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Disk {
    pub device: String,
    pub fs_type: String,
    pub size: u64,
    pub used: u64,
    pub available: u64,
    pub mount: String,
}

pub const DISKS_COMMAND: &str =
    "LC_ALL=C df -PTB1 -x tmpfs -x devtmpfs -x squashfs -x overlay -x efivarfs 2>/dev/null";

pub fn disks(text: &str) -> Vec<Disk> {
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 7 {
                return None;
            }
            Some(Disk {
                device: f[0].to_string(),
                fs_type: f[1].to_string(),
                size: f[2].parse().ok()?,
                used: f[3].parse().ok()?,
                available: f[4].parse().ok()?,
                mount: f[6..].join(" "),
            })
        })
        .collect()
}

/// What the "About" page shows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SystemInfo {
    pub hostname: String,
    pub os_name: String,
    pub os_version: String,
    pub kernel: String,
    pub arch: String,
    pub cpu_model: String,
    pub cpu_count: u32,
    pub mem_total: u64,
    pub timezone: String,
    pub user: String,
    pub is_root: bool,
}

pub const SYSTEM_COMMAND: &str = "echo @@os; cat /etc/os-release 2>/dev/null; echo @@host; hostname; echo @@kernel; uname -r; echo @@arch; uname -m; echo @@cpu; LC_ALL=C grep -m1 'model name' /proc/cpuinfo; echo @@nproc; nproc; echo @@mem; grep MemTotal /proc/meminfo; echo @@tz; cat /etc/timezone 2>/dev/null || timedatectl show -p Timezone --value 2>/dev/null; echo @@id; id -un; id -u";

pub fn system_info(text: &str) -> SystemInfo {
    let mut s = SystemInfo::default();
    for (name, body) in sections(text) {
        let first = body.lines().next().unwrap_or("").trim().to_string();
        match name {
            "os" => {
                for line in body.lines() {
                    if let Some(v) = line.strip_prefix("NAME=") {
                        s.os_name = unquote(v);
                    } else if let Some(v) = line.strip_prefix("VERSION=") {
                        s.os_version = unquote(v);
                    } else if let Some(v) = line.strip_prefix("PRETTY_NAME=") {
                        if s.os_name.is_empty() {
                            s.os_name = unquote(v);
                        }
                    }
                }
            }
            "host" => s.hostname = first,
            "kernel" => s.kernel = first,
            "arch" => s.arch = first,
            "cpu" => {
                s.cpu_model = first
                    .split_once(':')
                    .map(|(_, v)| v.trim().to_string())
                    .unwrap_or_default()
            }
            "nproc" => s.cpu_count = first.parse().unwrap_or(0),
            "mem" => {
                s.mem_total = first
                    .split_whitespace()
                    .nth(1)
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(0)
                    * 1024
            }
            "tz" => s.timezone = first,
            "id" => {
                let mut it = body.lines();
                s.user = it.next().unwrap_or("").trim().to_string();
                s.is_root = it.next().map(|l| l.trim() == "0").unwrap_or(false);
            }
            _ => {}
        }
    }
    s
}

fn unquote(v: &str) -> String {
    v.trim().trim_matches('"').to_string()
}

/// A network address on one interface.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Address {
    pub iface: String,
    pub family: String,
    pub address: String,
}

pub const ADDRESSES_COMMAND: &str = "ip -o addr show 2>/dev/null";

pub fn addresses(text: &str) -> Vec<Address> {
    text.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 4 {
                return None;
            }
            let family = match f[2] {
                "inet" => "IPv4",
                "inet6" => "IPv6",
                _ => return None,
            };
            Some(Address {
                iface: f[1].trim_end_matches(':').to_string(),
                family: family.to_string(),
                address: f[3].to_string(),
            })
        })
        .collect()
}

/// A package with a newer version waiting.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Upgrade {
    pub name: String,
    pub new_version: String,
    pub old_version: String,
}

pub const UPGRADES_COMMAND: &str = "LC_ALL=C apt list --upgradable 2>/dev/null";

pub fn upgrades(text: &str) -> Vec<Upgrade> {
    text.lines()
        .filter_map(|line| {
            let (name, rest) = line.split_once('/')?;
            let mut f = rest.split_whitespace();
            let _suite = f.next()?;
            let new_version = f.next()?.to_string();
            let old_version = line
                .split_once("upgradable from: ")
                .map(|(_, v)| v.trim_end_matches(']').to_string())
                .unwrap_or_default();
            Some(Upgrade {
                name: name.to_string(),
                new_version,
                old_version,
            })
        })
        .collect()
}

/// An installed Debian package.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Package {
    pub name: String,
    pub version: String,
    /// Bytes on disk.
    pub size: u64,
    pub summary: String,
}

pub const PACKAGES_COMMAND: &str =
    "dpkg-query -W -f='${db:Status-Abbrev}\\t${Package}\\t${Version}\\t${Installed-Size}\\t${binary:Summary}\\n' 2>/dev/null";

pub fn packages(text: &str) -> Vec<Package> {
    let mut v: Vec<Package> = text
        .lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() < 5 || !f[0].starts_with("ii") {
                return None;
            }
            Some(Package {
                name: f[1].to_string(),
                version: f[2].to_string(),
                size: f[3].trim().parse::<u64>().unwrap_or(0) * 1024,
                summary: f[4].to_string(),
            })
        })
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

/// A person signed in to the server, from `who`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Login {
    pub user: String,
    pub tty: String,
    pub since: String,
    pub from: String,
}

pub const LOGINS_COMMAND: &str = "LC_ALL=C who 2>/dev/null";

pub fn logins(text: &str) -> Vec<Login> {
    text.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 4 {
                return None;
            }
            let from = line
                .rsplit_once('(')
                .map(|(_, r)| r.trim_end_matches(')').to_string())
                .unwrap_or_default();
            Some(Login {
                user: f[0].to_string(),
                tty: f[1].to_string(),
                since: format!("{} {}", f[2], f[3]),
                from,
            })
        })
        .collect()
}

/// `1536` -> `1.5 KB`.
pub fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 6] = ["bytes", "KB", "MB", "GB", "TB", "PB"];
    if n < 1024 {
        return format!("{n} bytes");
    }
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if v >= 100.0 {
        format!("{v:.0} {}", UNITS[i])
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

/// `93784` -> `1:02:03:04` (days:hours:minutes:seconds), like Task Manager's up time.
pub fn human_uptime(secs: u64) -> String {
    let d = secs / 86_400;
    let h = (secs % 86_400) / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    format!("{d}:{h:02}:{m:02}:{s:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_ps() {
        let text = "    1     0 root          0.0  0.1 11904 Ss   86400 /sbin/init splash\n  812     1 www-data      3.5  1.2 52000 S      120 nginx: worker process\n    2     0 root          0.0  0.0     0 S    86400 [kthreadd]\n";
        let p = processes(text);
        assert_eq!(p.len(), 3);
        assert_eq!(p[0].name, "init");
        assert_eq!(p[0].command, "/sbin/init splash");
        assert_eq!(p[1].name, "nginx");
        assert_eq!(p[1].user, "www-data");
        assert_eq!(p[1].rss, 52000 * 1024);
        assert!((p[1].cpu - 3.5).abs() < 0.01);
        assert_eq!(p[2].name, "[kthreadd]");
    }

    #[test]
    fn reads_samples_and_rates() {
        let a = "@@stat\ncpu  100 0 100 800 0 0 0 0 0 0\ncpu0 50 0 50 400 0 0 0 0 0 0\ncpu1 50 0 50 400 0 0 0 0 0 0\nprocs_running 2\n@@meminfo\nMemTotal:       2048 kB\nMemAvailable:   1024 kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n@@net/dev\nInter-|   Receive\n face |bytes\n    lo: 999 0 0 0 0 0 0 0 999 0 0 0 0 0 0 0\n  eth0: 1000 0 0 0 0 0 0 0 2000 0 0 0 0 0 0 0\n@@diskstats\n   8       0 sda 10 0 100 0 5 0 200 0 0 0 0\n   8       1 sda1 10 0 100 0 5 0 200 0 0 0 0\n@@loadavg\n0.50 0.25 0.10 1/200 999\n@@uptime\n12345.67 999.0\n";
        let b = a
            .replace("cpu  100 0 100 800", "cpu  150 0 150 900")
            .replace("eth0: 1000", "eth0: 3000");
        let sa = sample(a);
        let sb = sample(&b);
        assert_eq!(sa.cores.len(), 2);
        assert_eq!(sa.mem_total, 2048 * 1024);
        assert_eq!(sa.net_rx, 1000);
        assert_eq!(sa.net_tx, 2000);
        assert_eq!(sa.disk_read, 100 * 512);
        assert_eq!(sa.load, [0.5, 0.25, 0.1]);
        assert_eq!(sa.procs_running, 2);
        assert!((sa.uptime - 12345.67).abs() < 0.01);
        let r = rates(&sa, &sb, 2.0);
        assert!((r.cpu - 50.0).abs() < 0.01, "{}", r.cpu);
        assert!((r.net_rx - 1000.0).abs() < 0.01);
    }

    #[test]
    fn whole_disks_only() {
        for d in ["sda", "vdb", "nvme0n1", "mmcblk0", "xvda"] {
            assert!(is_whole_disk(d), "{d}");
        }
        for d in ["sda1", "nvme0n1p2", "mmcblk0p1", "loop0", "ram0", "dm-0"] {
            assert!(!is_whole_disk(d), "{d}");
        }
    }

    #[test]
    fn reads_services() {
        let text = "ssh.service loaded active running OpenBSD Secure Shell server\n● nginx.service loaded failed failed A high performance web server\ncron.service loaded active running Regular background program processing daemon\n@@files\nssh.service enabled enabled\nnginx.service enabled enabled\ncron.service disabled enabled\n";
        let s = services(text);
        assert_eq!(s.len(), 3);
        assert_eq!(s[0].unit, "cron.service");
        assert_eq!(s[0].enabled, "disabled");
        assert_eq!(s[1].unit, "nginx.service");
        assert_eq!(s[1].active, "failed");
        assert_eq!(s[2].description, "OpenBSD Secure Shell server");
    }

    #[test]
    fn reads_df() {
        let text = "Filesystem     Type 1-blocks       Used  Available Capacity Mounted on\n/dev/sda1      ext4 105089261568 21013000192 84059484160      21% /\n/dev/sdb1      xfs  1000 500 500 50% /mnt/my data\n";
        let d = disks(text);
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].mount, "/");
        assert_eq!(d[0].fs_type, "ext4");
        assert_eq!(d[1].mount, "/mnt/my data");
    }

    #[test]
    fn reads_system_info() {
        let text = "@@os\nNAME=\"Ubuntu\"\nVERSION=\"24.04.1 LTS (Noble Numbat)\"\n@@host\nweb-1\n@@kernel\n6.8.0-45-generic\n@@arch\nx86_64\n@@cpu\nmodel name\t: AMD EPYC 7B13\n@@nproc\n4\n@@mem\nMemTotal:       16384000 kB\n@@tz\nAsia/Kolkata\n@@id\nroot\n0\n";
        let s = system_info(text);
        assert_eq!(s.os_name, "Ubuntu");
        assert_eq!(s.os_version, "24.04.1 LTS (Noble Numbat)");
        assert_eq!(s.hostname, "web-1");
        assert_eq!(s.cpu_model, "AMD EPYC 7B13");
        assert_eq!(s.cpu_count, 4);
        assert_eq!(s.mem_total, 16_384_000 * 1024);
        assert!(s.is_root);
        assert_eq!(s.timezone, "Asia/Kolkata");
    }

    #[test]
    fn reads_addresses_upgrades_and_logins() {
        let a = addresses("1: lo    inet 127.0.0.1/8 scope host lo\\       valid_lft forever\n2: eth0    inet6 fe80::1/64 scope link\n");
        assert_eq!(a.len(), 2);
        assert_eq!(a[1].family, "IPv6");
        assert_eq!(a[1].iface, "eth0");
        let u = upgrades("Listing...\nopenssl/noble-updates 3.0.13-0ubuntu3.4 amd64 [upgradable from: 3.0.13-0ubuntu3.1]\n");
        assert_eq!(u.len(), 1);
        assert_eq!(u[0].name, "openssl");
        assert_eq!(u[0].old_version, "3.0.13-0ubuntu3.1");
        let l = logins("root     pts/0        2026-12-24 06:00 (203.0.113.9)\n");
        assert_eq!(l[0].from, "203.0.113.9");
        assert_eq!(l[0].since, "2026-12-24 06:00");
    }

    #[test]
    fn reads_packages() {
        let p = packages(
            "ii \tnginx\t1.24.0-2ubuntu7\t1234\tsmall, powerful web server\nrc \told\t1\t1\tgone\n",
        );
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].name, "nginx");
        assert_eq!(p[0].size, 1234 * 1024);
    }

    #[test]
    fn formats() {
        assert_eq!(human_bytes(512), "512 bytes");
        assert_eq!(human_bytes(1536), "1.5 KB");
        assert_eq!(human_bytes(5 * 1024 * 1024 * 1024), "5.0 GB");
        assert_eq!(human_uptime(93784), "1:02:03:04");
    }
}
