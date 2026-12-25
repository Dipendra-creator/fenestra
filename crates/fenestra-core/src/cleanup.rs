//! Disk Cleanup: what takes space on the server, and safe ways to free it.
//!
//! Folder sizes come from `du`. Each cleanup is one well-known command that
//! only removes caches, old logs and leftovers the server can do without.

use crate::quote::sh_quote;

/// What `journalctl --vacuum-size` keeps.
const JOURNAL_KEEP: u64 = 200 * 1024 * 1024;

/// Something that can be cleaned up.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Item {
    /// Downloaded package files apt keeps after installing.
    AptCache,
    /// The system journal, shrunk to its newest 200 MB.
    Journal,
    /// Rotated, compressed logs in /var/log (`*.gz`, `*.1`).
    OldLogs,
    /// Docker images no container uses and that have no name, and build cache.
    DockerLeftovers,
    /// The user's own cache folder (~/.cache).
    UserCache,
}

impl Item {
    pub const ALL: [Item; 5] = [
        Item::AptCache,
        Item::Journal,
        Item::OldLogs,
        Item::DockerLeftovers,
        Item::UserCache,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Item::AptCache => "apt",
            Item::Journal => "journal",
            Item::OldLogs => "logs",
            Item::DockerLeftovers => "docker",
            Item::UserCache => "cache",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Item::AptCache => "Downloaded package files",
            Item::Journal => "System journal",
            Item::OldLogs => "Old log files",
            Item::DockerLeftovers => "Unused Docker images and build cache",
            Item::UserCache => "Your cache folder",
        }
    }

    pub fn explain(self) -> &'static str {
        match self {
            Item::AptCache => "Copies of packages apt already installed. It downloads them again if it needs them.",
            Item::Journal => "Older system log entries. The newest 200 MB stay, so recent events are still in Event Viewer.",
            Item::OldLogs => "Logs that were rotated and compressed in /var/log. Today's logs aren't touched.",
            Item::DockerLeftovers => "Untagged images no container uses, and Docker's build cache. Containers and named images stay.",
            Item::UserCache => "Files programs keep in ~/.cache to go faster. They make them again when needed.",
        }
    }

    /// Whether cleaning needs admin rights.
    pub fn admin(self) -> bool {
        !matches!(self, Item::UserCache)
    }

    pub fn clean_command(self) -> &'static str {
        match self {
            Item::AptCache => "apt-get clean",
            Item::Journal => "journalctl --vacuum-size=200M",
            Item::OldLogs => {
                "find /var/log -xdev -type f \\( -name '*.gz' -o -name '*.[0-9]' -o -name '*.old' \\) -delete"
            }
            Item::DockerLeftovers => "docker image prune -f && docker builder prune -f",
            Item::UserCache => "find \"$HOME/.cache\" -mindepth 1 -maxdepth 1 -exec rm -rf {} +",
        }
    }
}

/// Prints `key bytes` for each item it can measure. Run as admin, so it
/// sees every log; the user's own cache is measured by
/// [`user_cache_command`] as the user.
pub fn measure_command() -> &'static str {
    "echo apt $(du -sb /var/cache/apt/archives 2>/dev/null | cut -f1); \
     j=$(journalctl --disk-usage 2>/dev/null | grep -oE '[0-9.]+[KMGT]?B?' | head -1); echo journal \"$j\"; \
     echo logs $(find /var/log -xdev -type f \\( -name '*.gz' -o -name '*.[0-9]' -o -name '*.old' \\) -printf '%s\\n' 2>/dev/null | awk '{s+=$1} END {print s+0}'); \
     command -v docker >/dev/null 2>&1 && echo docker $(docker system df --format '{{.Type}}|{{.Reclaimable}}' 2>/dev/null | grep -E '^(Images|Build Cache)[|]' | cut -d'|' -f2 | awk '{print $1}' | tr '\\n' ' '); true"
}

pub fn user_cache_command() -> &'static str {
    "echo cache $(du -sb \"$HOME/.cache\" 2>/dev/null | cut -f1)"
}

/// "1.2G", "800M", "512.0K", "3.5GB" → bytes.
pub fn parse_size(s: &str) -> Option<u64> {
    let s = s.trim().trim_start_matches('(');
    let s = s.split_whitespace().next()?;
    let digits: String = s
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let num: f64 = digits.parse().ok()?;
    let unit = s[digits.len()..].trim().to_uppercase();
    let mult = match unit.trim_end_matches('B').trim_end_matches('I') {
        "" => 1.0,
        "K" => 1024.0,
        "M" => 1024.0 * 1024.0,
        "G" => 1024.0 * 1024.0 * 1024.0,
        "T" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((num * mult) as u64)
}

pub fn parse_measure(out: &str) -> Vec<(Item, u64)> {
    let mut found = Vec::new();
    for line in out.lines() {
        let (k, rest) = line.split_once(' ').unwrap_or((line, ""));
        let Some(item) = Item::ALL.iter().find(|i| i.key() == k) else {
            continue;
        };
        let bytes: u64 = match item {
            // Only what's over the 200 MB that vacuuming keeps.
            Item::Journal => rest
                .split_whitespace()
                .filter_map(parse_size)
                .sum::<u64>()
                .saturating_sub(JOURNAL_KEEP),
            Item::DockerLeftovers => rest.split_whitespace().filter_map(parse_size).sum(),
            _ => rest.trim().parse().unwrap_or(0),
        };
        if !found.iter().any(|(i, _)| i == item) {
            found.push((*item, bytes));
        }
    }
    found
}

/// One folder and its size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folder {
    pub path: String,
    pub bytes: u64,
}

/// The size of `path` and of each folder in it, on the same disk, biggest
/// first. Stops after two minutes on a very large disk.
pub fn sizes_command(path: &str) -> String {
    format!(
        "timeout 120 du -x -b -d 1 {} 2>/dev/null | sort -rn | head -60",
        sh_quote(path)
    )
}

/// Returns the total for `path` and the folders inside it.
pub fn parse_sizes(out: &str, path: &str) -> (u64, Vec<Folder>) {
    let mut total = 0;
    let mut list = Vec::new();
    let want = path.trim_end_matches('/');
    for line in out.lines() {
        let Some((n, p)) = line.split_once('\t') else {
            continue;
        };
        let Ok(bytes) = n.trim().parse::<u64>() else {
            continue;
        };
        let p = p.trim_end();
        if p.trim_end_matches('/') == want || (want.is_empty() && p == "/") {
            total = bytes;
        } else {
            list.push(Folder {
                path: p.to_string(),
                bytes,
            });
        }
    }
    list.sort_by_key(|f| std::cmp::Reverse(f.bytes));
    (total, list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(parse_size("1.5G"), Some(1610612736));
        assert_eq!(parse_size("800M"), Some(838860800));
        assert_eq!(parse_size("3.2GB"), Some(3435973836));
        assert_eq!(parse_size("12kB"), Some(12288));
        assert_eq!(parse_size("0B"), Some(0));
        assert_eq!(parse_size("x"), None);
        let m =
            parse_measure("apt 104857600\njournal 1.5G\nlogs 2048\ndocker 120MB 1.1GB \ncache \n");
        assert_eq!(m[0], (Item::AptCache, 104857600));
        assert_eq!(m[1], (Item::Journal, 1610612736 - 200 * 1024 * 1024));
        assert_eq!(m[2], (Item::OldLogs, 2048));
        assert_eq!(m[3].1, 125829120 + 1181116006);
        assert_eq!(m[4], (Item::UserCache, 0));
    }

    #[test]
    fn folders() {
        let out = "5000\t/var\n3000\t/var/lib\n1500\t/var/log\n500\t/var/cache\n";
        let (total, list) = parse_sizes(out, "/var/");
        assert_eq!(total, 5000);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].path, "/var/lib");
        let (t, l) = parse_sizes("9\t/\n4\t/usr\n", "/");
        assert_eq!((t, l.len()), (9, 1));
        assert!(sizes_command("/a b").contains("'/a b'"));
    }
}
