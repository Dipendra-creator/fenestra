//! API keys: Anthropic's for the Claude app and the assistant, and OpenAI's
//! for the assistant's voice.
//!
//! When the person asks Fenestra to remember a key, it goes into the
//! system's own secret store (Keychain on macOS, Credential Manager on
//! Windows, the Secret Service on Linux). Otherwise it lives in memory until
//! Fenestra closes. Keys are never written to a file. The Anthropic key is
//! sent only to Anthropic, the OpenAI key only to OpenAI. The one exception,
//! which the person turns on themselves, is the assistant's "Use your API
//! key" for Claude Code, which hands the Anthropic key to Claude Code on the
//! server in memory.

use std::collections::HashMap;
use std::sync::Mutex;

const SERVICE: &str = "dev.fenestra.app";

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Key {
    Anthropic,
    OpenAi,
}

impl Key {
    fn account(self) -> &'static str {
        match self {
            Key::Anthropic => "anthropic-api-key",
            Key::OpenAi => "openai-api-key",
        }
    }
}

static SESSION: Mutex<Option<HashMap<Key, String>>> = Mutex::new(None);

fn entry(k: Key) -> Option<keyring::Entry> {
    keyring::Entry::new(SERVICE, k.account()).ok()
}

/// A key, from memory or the system's secret store.
pub fn get(k: Key) -> Option<String> {
    if let Some(v) = SESSION.lock().unwrap().as_ref().and_then(|m| m.get(&k)) {
        return Some(v.clone());
    }
    let v = entry(k)?.get_password().ok()?;
    SESSION
        .lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(k, v.clone());
    Some(v)
}

/// Keeps a key. With `remember`, also saves it in the secret store.
/// Returns false when the store couldn't save it (the key is still kept for
/// this run).
pub fn set(k: Key, value: &str, remember: bool) -> bool {
    SESSION
        .lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(k, value.to_string());
    if !remember {
        return true;
    }
    entry(k).is_some_and(|e| e.set_password(value).is_ok())
}

/// Forgets a key here and in the secret store.
pub fn forget(k: Key) {
    if let Some(m) = SESSION.lock().unwrap().as_mut() {
        m.remove(&k);
    }
    if let Some(e) = entry(k) {
        let _ = e.delete_credential();
    }
}

pub fn api_key() -> Option<String> {
    get(Key::Anthropic)
}

pub fn set_api_key(key: &str, remember: bool) -> bool {
    set(Key::Anthropic, key, remember)
}

pub fn forget_api_key() {
    forget(Key::Anthropic)
}

/// A short, safe way to show which key is in use: `sk-ant-…a1b2`.
pub fn masked(key: &str) -> String {
    let tail: String = key
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let head: String = key.chars().take(7).collect();
    format!("{head}…{tail}")
}

/// Other small secrets kept only in the system's secret store, such as the
/// last page of each web app (a panel's address can be private). Returns
/// None when there's nothing saved or no store.
pub fn get_named(account: &str) -> Option<String> {
    keyring::Entry::new(SERVICE, account)
        .ok()?
        .get_password()
        .ok()
}

pub fn set_named(account: &str, value: &str) -> bool {
    keyring::Entry::new(SERVICE, account)
        .ok()
        .is_some_and(|e| e.set_password(value).is_ok())
}
