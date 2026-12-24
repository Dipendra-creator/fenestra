//! Safe quoting for the few commands Fenestra builds itself.

/// Wraps `s` in single quotes for a POSIX shell, so it is always one word
/// and nothing inside it runs.
pub fn sh_quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(c, '/' | '.' | '_' | '-' | '+' | ':' | '@' | '=' | ',')
        })
    {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// A systemd unit name we are willing to pass to `systemctl`.
pub fn is_unit_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 256
        && !s.starts_with('-')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '@' | ':' | '\\'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes() {
        assert_eq!(sh_quote("/var/log"), "/var/log");
        assert_eq!(sh_quote("my file"), "'my file'");
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
        assert_eq!(sh_quote("$(rm -rf /)"), "'$(rm -rf /)'");
        assert_eq!(sh_quote(""), "''");
        assert_eq!(sh_quote("-n"), "-n");
    }

    #[test]
    fn unit_names() {
        assert!(is_unit_name("nginx.service"));
        assert!(is_unit_name("getty@tty1.service"));
        assert!(!is_unit_name("nginx; reboot"));
        assert!(!is_unit_name("--now"));
        assert!(!is_unit_name(""));
    }
}
