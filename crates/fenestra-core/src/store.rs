//! Things Fenestra remembers between runs: saved servers, the host keys it
//! has seen, and app settings. Passwords and key passphrases are never here.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuthKind {
    #[default]
    Key,
    Password,
}

/// A server the person has connected to before.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: AuthKind,
    /// Path of the private key on this computer, when `auth` is `Key`.
    #[serde(default)]
    pub key_path: String,
    /// Seconds since 1970 of the last good connect.
    #[serde(default)]
    pub last_used: u64,
}

impl Profile {
    pub fn id(&self) -> String {
        format!("{}@{}:{}", self.user, self.host, self.port)
    }
}

/// Where Fenestra keeps its files: `~/.config/fenestra` on Linux,
/// `~/Library/Application Support/fenestra` on macOS, `%APPDATA%\fenestra` on Windows.
pub fn default_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("fenestra")
}

/// The usual private keys, the ones that exist on this computer.
pub fn default_keys() -> Vec<PathBuf> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    ["id_ed25519", "id_ecdsa", "id_rsa"]
        .iter()
        .map(|n| home.join(".ssh").join(n))
        .filter(|p| p.exists())
        .collect()
}

#[derive(Clone, Debug)]
pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn open_default() -> Self {
        Self::new(default_dir())
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn read<T: for<'de> Deserialize<'de> + Default>(&self, name: &str) -> T {
        std::fs::read_to_string(self.dir.join(name))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn write<T: Serialize>(&self, name: &str, value: &T) -> anyhow::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let tmp = self.dir.join(format!("{name}.tmp"));
        std::fs::write(&tmp, serde_json::to_string_pretty(value)?)?;
        std::fs::rename(tmp, self.dir.join(name))?;
        Ok(())
    }

    pub fn profiles(&self) -> Vec<Profile> {
        let mut p: Vec<Profile> = self.read("servers.json");
        p.sort_by_key(|x| std::cmp::Reverse(x.last_used));
        p
    }

    /// Adds or replaces the profile with the same user, host and port.
    pub fn save_profile(&self, profile: Profile) -> anyhow::Result<()> {
        let mut all: Vec<Profile> = self.read("servers.json");
        all.retain(|p| p.id() != profile.id());
        all.push(profile);
        self.write("servers.json", &all)
    }

    pub fn remove_profile(&self, id: &str) -> anyhow::Result<()> {
        let mut all: Vec<Profile> = self.read("servers.json");
        all.retain(|p| p.id() != id);
        self.write("servers.json", &all)
    }

    /// The fingerprint we trusted for `host:port`.
    pub fn known_host(&self, host: &str, port: u16) -> Option<String> {
        let map: BTreeMap<String, String> = self.read("known_hosts.json");
        map.get(&format!("{host}:{port}")).cloned()
    }

    pub fn trust_host(&self, host: &str, port: u16, fingerprint: &str) -> anyhow::Result<()> {
        let mut map: BTreeMap<String, String> = self.read("known_hosts.json");
        map.insert(format!("{host}:{port}"), fingerprint.to_string());
        self.write("known_hosts.json", &map)
    }

    pub fn forget_host(&self, host: &str, port: u16) -> anyhow::Result<()> {
        let mut map: BTreeMap<String, String> = self.read("known_hosts.json");
        map.remove(&format!("{host}:{port}"));
        self.write("known_hosts.json", &map)
    }

    /// A JSON document a front end keeps, such as saved chats. `name` is
    /// made safe for a file name.
    pub fn doc<T: for<'de> Deserialize<'de> + Default>(&self, name: &str) -> T {
        self.read(&doc_file(name))
    }

    pub fn save_doc<T: Serialize>(&self, name: &str, value: &T) -> anyhow::Result<()> {
        self.write(&doc_file(name), value)
    }

    /// Any JSON settings a front end wants to keep.
    pub fn settings<T: for<'de> Deserialize<'de> + Default>(&self) -> T {
        self.read("settings.json")
    }

    pub fn save_settings<T: Serialize>(&self, settings: &T) -> anyhow::Result<()> {
        self.write("settings.json", settings)
    }
}

fn doc_file(name: &str) -> String {
    let safe: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@') {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{}.json", safe.trim_start_matches('.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_profiles_and_hosts() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        assert!(store.profiles().is_empty());
        let p = Profile {
            name: "web".into(),
            host: "203.0.113.5".into(),
            port: 22,
            user: "root".into(),
            auth: AuthKind::Key,
            key_path: "/home/me/.ssh/id_ed25519".into(),
            last_used: 5,
        };
        store.save_profile(p.clone()).unwrap();
        store
            .save_profile(Profile {
                last_used: 9,
                ..p.clone()
            })
            .unwrap();
        let all = store.profiles();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].last_used, 9);
        let text = std::fs::read_to_string(dir.path().join("servers.json")).unwrap();
        assert_eq!(doc_file("chats-dev@vm/../x"), "chats-dev@vm_.._x.json");
        assert!(!text.contains("password\":"), "no secrets on disk");

        assert_eq!(store.known_host("203.0.113.5", 22), None);
        store.trust_host("203.0.113.5", 22, "SHA256:abc").unwrap();
        assert_eq!(
            store.known_host("203.0.113.5", 22).as_deref(),
            Some("SHA256:abc")
        );
        assert_eq!(store.known_host("203.0.113.5", 2222), None);
        store.forget_host("203.0.113.5", 22).unwrap();
        assert_eq!(store.known_host("203.0.113.5", 22), None);
        store.remove_profile(&p.id()).unwrap();
        assert!(store.profiles().is_empty());
    }
}
