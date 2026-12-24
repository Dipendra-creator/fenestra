//! The Anthropic API key for the Claude app and the assistant.
//!
//! When the person asks Fenestra to remember it, it goes into the system's
//! own secret store (Keychain on macOS, Credential Manager on Windows, the
//! Secret Service on Linux). Otherwise it lives in memory until Fenestra
//! closes. It is never written to a file, and never sent to the server.

use std::sync::Mutex;

const SERVICE: &str = "dev.fenestra.app";
const ACCOUNT: &str = "anthropic-api-key";

static SESSION: Mutex<Option<String>> = Mutex::new(None);

fn entry() -> Option<keyring::Entry> {
    keyring::Entry::new(SERVICE, ACCOUNT).ok()
}

/// The key, from memory or the system's secret store.
pub fn api_key() -> Option<String> {
    if let Some(k) = SESSION.lock().unwrap().clone() {
        return Some(k);
    }
    let k = entry()?.get_password().ok()?;
    *SESSION.lock().unwrap() = Some(k.clone());
    Some(k)
}

/// Keeps the key. With `remember`, also saves it in the secret store.
/// Returns false when the store couldn't save it (the key is still kept for
/// this run).
pub fn set_api_key(key: &str, remember: bool) -> bool {
    *SESSION.lock().unwrap() = Some(key.to_string());
    if !remember {
        return true;
    }
    entry().is_some_and(|e| e.set_password(key).is_ok())
}

/// Forgets the key here and in the secret store.
pub fn forget_api_key() {
    *SESSION.lock().unwrap() = None;
    if let Some(e) = entry() {
        let _ = e.delete_credential();
    }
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
