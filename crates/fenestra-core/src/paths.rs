//! Server paths are always POSIX, whatever computer Fenestra runs on, so
//! these helpers work on strings instead of `std::path`.

use crate::ssh::Entry;

pub fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

pub fn parent(path: &str) -> Option<String> {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.rfind('/') {
        Some(0) => Some("/".into()),
        Some(i) => Some(trimmed[..i].to_string()),
        None => None,
    }
}

pub fn file_name(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/";
    }
    trimmed.rsplit('/').next().unwrap_or(trimmed)
}

/// `/home/dev/site` -> `["/", "home", "dev", "site"]` with the path of each.
pub fn crumbs(path: &str) -> Vec<(String, String)> {
    let mut out = vec![("/".to_string(), "/".to_string())];
    let mut acc = String::new();
    for part in path.split('/').filter(|p| !p.is_empty()) {
        acc.push('/');
        acc.push_str(part);
        out.push((part.to_string(), acc.clone()));
    }
    out
}

/// The extension in lower case, without the dot.
pub fn extension(name: &str) -> Option<String> {
    let (stem, ext) = name.rsplit_once('.')?;
    if stem.is_empty() || ext.is_empty() {
        return None;
    }
    Some(ext.to_ascii_lowercase())
}

pub fn sort_entries(entries: &mut [Entry]) {
    entries.sort_by(|a, b| {
        b.is_dir()
            .cmp(&a.is_dir())
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
}

/// Refuses to delete the paths that would wreck the server.
pub fn check_safe_to_delete(path: &str) -> anyhow::Result<()> {
    let p = path.trim_end_matches('/');
    const GUARDED: [&str; 18] = [
        "", "/bin", "/boot", "/dev", "/etc", "/home", "/lib", "/lib64", "/proc", "/root", "/run",
        "/sbin", "/sys", "/usr", "/var", "/opt", "/srv", "/snap",
    ];
    if GUARDED.contains(&p) || !path.starts_with('/') || path.split('/').any(|s| s == "..") {
        anyhow::bail!("Fenestra won't delete {path}, because the server needs it.");
    }
    Ok(())
}

/// `0o100755` -> `rwxr-xr-x`.
pub fn rwx(mode: u32) -> String {
    let bits = [
        (0o400, 'r'),
        (0o200, 'w'),
        (0o100, 'x'),
        (0o040, 'r'),
        (0o020, 'w'),
        (0o010, 'x'),
        (0o004, 'r'),
        (0o002, 'w'),
        (0o001, 'x'),
    ];
    bits.iter()
        .map(|(b, c)| if mode & b != 0 { *c } else { '-' })
        .collect()
}

/// What kind of file this is, the way File Explorer's Type column says it.
pub fn kind_label(name: &str, is_dir: bool) -> String {
    if is_dir {
        return "File folder".into();
    }
    match extension(name).as_deref() {
        Some("txt") => "Text Document".into(),
        Some("md") => "Markdown File".into(),
        Some("log") => "Log File".into(),
        Some("conf" | "cfg" | "ini" | "toml" | "yaml" | "yml") => "Configuration File".into(),
        Some("json") => "JSON File".into(),
        Some("sh" | "bash") => "Shell Script".into(),
        Some("exe") => "Application".into(),
        Some("msi") => "Windows Installer Package".into(),
        Some("py") => "Python File".into(),
        Some("js" | "mjs" | "cjs") => "JavaScript File".into(),
        Some("ts") => "TypeScript File".into(),
        Some("rs") => "Rust File".into(),
        Some("html" | "htm") => "HTML Document".into(),
        Some("css") => "CSS File".into(),
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg") => "Image".into(),
        Some("zip" | "gz" | "tgz" | "xz" | "bz2" | "zst" | "tar" | "7z") => {
            "Compressed Archive".into()
        }
        Some("deb") => "Debian Package".into(),
        Some("pdf") => "PDF Document".into(),
        Some("sql") => "SQL File".into(),
        Some(e) => format!("{} File", e.to_ascii_uppercase()),
        None => "File".into(),
    }
}

/// Files the Notepad app can open.
pub fn is_text_like(name: &str) -> bool {
    match extension(name).as_deref() {
        None => true,
        Some(e) => matches!(
            e,
            "txt"
                | "md"
                | "log"
                | "conf"
                | "cfg"
                | "ini"
                | "toml"
                | "yaml"
                | "yml"
                | "json"
                | "sh"
                | "bash"
                | "zsh"
                | "py"
                | "js"
                | "mjs"
                | "cjs"
                | "ts"
                | "tsx"
                | "jsx"
                | "rs"
                | "go"
                | "c"
                | "h"
                | "cpp"
                | "hpp"
                | "java"
                | "kt"
                | "rb"
                | "php"
                | "html"
                | "htm"
                | "css"
                | "scss"
                | "xml"
                | "sql"
                | "env"
                | "service"
                | "timer"
                | "socket"
                | "csv"
                | "tsv"
                | "lock"
                | "gitignore"
                | "dockerfile"
                | "properties"
                | "list"
                | "rules"
                | "pem"
                | "pub"
                | "crt"
                | "key"
                | "vue"
                | "svelte"
                | "lua"
                | "pl"
                | "swift"
                | "dart"
        ),
    }
}

pub fn is_image(name: &str) -> bool {
    matches!(
        extension(name).as_deref(),
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_and_splits() {
        assert_eq!(join("/", "etc"), "/etc");
        assert_eq!(join("/home/dev", "a b"), "/home/dev/a b");
        assert_eq!(parent("/home/dev"), Some("/home".into()));
        assert_eq!(parent("/home"), Some("/".into()));
        assert_eq!(parent("/"), None);
        assert_eq!(file_name("/etc/nginx/"), "nginx");
        assert_eq!(file_name("/"), "/");
        let c = crumbs("/var/log");
        assert_eq!(c.len(), 3);
        assert_eq!(c[2], ("log".to_string(), "/var/log".to_string()));
    }

    #[test]
    fn guards_system_folders() {
        assert!(check_safe_to_delete("/").is_err());
        assert!(check_safe_to_delete("/etc/").is_err());
        assert!(check_safe_to_delete("/home/dev/../..").is_err());
        assert!(check_safe_to_delete("relative").is_err());
        assert!(check_safe_to_delete("/home/dev/old.txt").is_ok());
    }

    #[test]
    fn labels() {
        assert_eq!(rwx(0o100755), "rwxr-xr-x");
        assert_eq!(kind_label("a.tar.gz", false), "Compressed Archive");
        assert_eq!(kind_label("x", true), "File folder");
        assert!(is_text_like("nginx.conf"));
        assert!(is_text_like("Makefile"));
        assert!(!is_text_like("photo.png"));
        assert!(is_image("photo.PNG"));
        assert_eq!(extension(".bashrc"), None);
    }
}
