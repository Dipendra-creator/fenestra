//! Windows programs on the server, through Wine.
//!
//! A console program runs in Fenestra's Terminal, so its text is drawn by
//! the app like any other command's. A program with windows runs on a
//! virtual screen on the server and its window is streamed to the app (see
//! [`crate::stream`]): Windows programs only know how to draw themselves.
//!
//! Nothing here installs anything. [`install_command`] is what the app runs
//! in Terminal once the person agrees.

use crate::quote::sh_quote;

/// Which processor a program was built for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arch {
    X86,
    X64,
    Other,
}

/// Whether a program opens windows or writes to a console.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Subsystem {
    Windows,
    Console,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeInfo {
    pub arch: Arch,
    pub subsystem: Subsystem,
}

/// Reads the start of an .exe file. `None` when it isn't a Windows program.
pub fn parse_pe(head: &[u8]) -> Option<PeInfo> {
    let u16_at = |o: usize| head.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let u32_at = |o: usize| {
        head.get(o..o + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    if head.get(0..2)? != b"MZ" {
        return None;
    }
    let pe = u32_at(0x3c)? as usize;
    if head.get(pe..pe + 4)? != b"PE\0\0" {
        return None;
    }
    let arch = match u16_at(pe + 4)? {
        0x14c => Arch::X86,
        0x8664 => Arch::X64,
        _ => Arch::Other,
    };
    // The optional header follows the 20-byte file header; the subsystem
    // sits 68 bytes into it for both 32- and 64-bit programs.
    let subsystem = match u16_at(pe + 24 + 68)? {
        2 => Subsystem::Windows,
        3 => Subsystem::Console,
        _ => Subsystem::Other,
    };
    Some(PeInfo { arch, subsystem })
}

/// A command that prints the start of a file as hex, which survives the
/// trip as text.
pub fn head_command(path: &str) -> String {
    format!("od -An -tx1 -v -N 1024 {}", sh_quote(path))
}

pub fn parse_hex(out: &str) -> Vec<u8> {
    out.split_whitespace()
        .filter_map(|b| u8::from_str_radix(b, 16).ok())
        .collect()
}

/// What's on the server for running Windows programs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tools {
    pub wine: bool,
    /// Wine for 32-bit programs.
    pub wine32: bool,
    pub xvfb: bool,
    pub ffmpeg: bool,
    pub xdotool: bool,
}

impl Tools {
    /// Enough for console programs.
    pub fn console_ready(&self) -> bool {
        self.wine
    }

    /// Enough for programs with windows.
    pub fn windows_ready(&self) -> bool {
        self.wine && self.xvfb && self.ffmpeg && self.xdotool
    }

    pub fn ready_for(&self, pe: &PeInfo) -> bool {
        let base = match pe.subsystem {
            Subsystem::Console => self.console_ready(),
            _ => self.windows_ready(),
        };
        base && (pe.arch != Arch::X86 || self.wine32)
    }
}

/// One command that reports the tools, a line each, as `name yes|no`.
pub fn tools_probe() -> &'static str {
    "for t in wine Xvfb ffmpeg xdotool; do \
       if command -v $t >/dev/null 2>&1; then echo \"$t yes\"; else echo \"$t no\"; fi; \
     done; \
     if [ -e /usr/lib/wine/wine ] || [ -d /usr/lib/i386-linux-gnu/wine ] || dpkg -s wine32:i386 >/dev/null 2>&1; \
       then echo 'wine32 yes'; else echo 'wine32 no'; fi"
}

pub fn parse_tools(out: &str) -> Tools {
    let mut t = Tools::default();
    for line in out.lines() {
        let mut parts = line.split_whitespace();
        let (Some(name), Some(v)) = (parts.next(), parts.next()) else {
            continue;
        };
        let yes = v == "yes";
        match name {
            "wine" => t.wine = yes,
            "wine32" => t.wine32 = yes,
            "Xvfb" => t.xvfb = yes,
            "ffmpeg" => t.ffmpeg = yes,
            "xdotool" => t.xdotool = yes,
            _ => {}
        }
    }
    t
}

/// What to run in Terminal, with sudo, to install what's missing. With
/// `x86`, also adds 32-bit support, which Ubuntu keeps apart.
pub fn install_command(x86: bool) -> String {
    let mut s = String::from("sudo apt-get update && ");
    if x86 {
        s.push_str("sudo dpkg --add-architecture i386 && sudo apt-get update && ");
    }
    s.push_str(
        "sudo DEBIAN_FRONTEND=noninteractive apt-get install -y wine wine64 xvfb ffmpeg xdotool",
    );
    if x86 {
        s.push_str(" wine32:i386");
    }
    s
}

/// Settings that keep Wine quiet: no debug noise, and no offers to download
/// .NET or a web engine on first run.
pub(crate) const WINE_ENV: &str = "WINEDEBUG=-all WINEDLLOVERRIDES='mscoree,mshtml='";

/// Runs a console program in a terminal, from its own folder.
pub fn console_command(exe: &str) -> String {
    let dir = crate::paths::parent(exe).unwrap_or_else(|| "/".into());
    format!("cd {} && {WINE_ENV} wine {}", sh_quote(&dir), sh_quote(exe))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pe(machine: u16, subsystem: u16) -> Vec<u8> {
        let mut v = vec![0u8; 512];
        v[0] = b'M';
        v[1] = b'Z';
        v[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        v[0x80..0x84].copy_from_slice(b"PE\0\0");
        v[0x84..0x86].copy_from_slice(&machine.to_le_bytes());
        let o = 0x80 + 24 + 68;
        v[o..o + 2].copy_from_slice(&subsystem.to_le_bytes());
        v
    }

    #[test]
    fn reads_windows_programs() {
        assert_eq!(
            parse_pe(&pe(0x8664, 2)),
            Some(PeInfo {
                arch: Arch::X64,
                subsystem: Subsystem::Windows
            })
        );
        assert_eq!(
            parse_pe(&pe(0x14c, 3)),
            Some(PeInfo {
                arch: Arch::X86,
                subsystem: Subsystem::Console
            })
        );
        assert_eq!(parse_pe(b"#!/bin/sh\n"), None);
        assert_eq!(parse_hex(" 4d 5a 90\n 00 03"), vec![0x4d, 0x5a, 0x90, 0, 3]);
        assert_eq!(parse_pe(&pe(0x14c, 3)[..100]), None);
    }

    #[test]
    fn reads_the_tools() {
        let t = parse_tools("wine yes\nXvfb yes\nffmpeg no\nxdotool yes\nwine32 no\n");
        assert!(t.console_ready() && !t.windows_ready());
        let x64_gui = PeInfo {
            arch: Arch::X64,
            subsystem: Subsystem::Windows,
        };
        assert!(!t.ready_for(&x64_gui));
        let full = parse_tools("wine yes\nXvfb yes\nffmpeg yes\nxdotool yes\nwine32 no\n");
        assert!(full.ready_for(&x64_gui));
        assert!(!full.ready_for(&PeInfo {
            arch: Arch::X86,
            subsystem: Subsystem::Console
        }));
        assert!(install_command(true).contains("wine32:i386"));
        assert!(!install_command(false).contains("i386"));
    }

    #[test]
    fn console_commands_quote_paths() {
        assert!(console_command("/tmp/a b.exe").contains(&sh_quote("/tmp/a b.exe")));
    }
}
