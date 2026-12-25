//! Windows programs on the server, through Wine.
//!
//! A console program runs in Fenestra's Terminal, so its text is drawn by
//! the app like any other command's. A program with windows runs on a
//! virtual screen on the server (Xvfb), and that screen comes back to the
//! app as a stream of pictures, while clicks and keys go to it with
//! xdotool. That second path is the one place where something is drawn on
//! the server rather than by the app: Windows programs only know how to draw
//! themselves.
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
const WINE_ENV: &str = "WINEDEBUG=-all WINEDLLOVERRIDES='mscoree,mshtml='";

/// Runs a console program in a terminal, from its own folder.
pub fn console_command(exe: &str) -> String {
    let dir = crate::paths::parent(exe).unwrap_or_else(|| "/".into());
    format!("cd {} && {WINE_ENV} wine {}", sh_quote(&dir), sh_quote(exe))
}

/// The size and speed of a program's screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Screen {
    pub display: u32,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// The colour behind the program, to match the app's light or dark look.
    pub background: (u8, u8, u8),
}

/// A display number that's unlikely to be taken.
pub fn pick_display() -> u32 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    100 + nanos % 400
}

/// The shell script that runs one program with windows. It prints a stream
/// of JPEG pictures of the program's screen, and reads one input command a
/// line (see [`Input`]). When the program ends, or the app stops listening,
/// everything it started stops.
pub fn session_script(exe: &str, s: Screen) -> String {
    let dir = crate::paths::parent(exe).unwrap_or_else(|| "/".into());
    let bg = format!("{} {} {}", s.background.0, s.background.1, s.background.2);
    format!(
        r#"D=:{d}; W={w}; H={h}
export {env}
cleanup() {{
  trap - EXIT INT TERM HUP
  kill $FP $MP 2>/dev/null
  for p in /proc/[0-9]*; do
    pid=${{p#/proc/}}
    [ "$pid" = "$$" ] && continue
    c=$(cat $p/comm 2>/dev/null)
    [ "$c" = wineserver ] && continue
    {{ tr '\0' '\n' < $p/environ; }} 2>/dev/null | grep -qx "DISPLAY=$D" && kill $pid 2>/dev/null
  done
  kill $XP 2>/dev/null
  exit 0
}}
trap cleanup EXIT INT TERM HUP
Xvfb $D -screen 0 ${{W}}x${{H}}x24 -nolisten tcp >/dev/null 2>&1 &
XP=$!
for i in $(seq 50); do DISPLAY=$D xdotool getdisplaygeometry >/dev/null 2>&1 && break; sleep 0.1; done
cd {dir} || exit 1
# A background that matches the app. Wine's own taskbar stays, since
# minimized program windows come back from it.
R=$(mktemp --suffix=.reg)
printf 'REGEDIT4\n\n[HKEY_CURRENT_USER\\Control Panel\\Colors]\n"Background"="{bg}"\n' > "$R"
DISPLAY=$D wine regedit /S "$R" >/dev/null 2>&1
rm -f "$R"
DISPLAY=$D wine explorer /desktop=fenestra,${{W}}x${{H}} {exe} >/dev/null 2>&1 &
WP=$!
ffmpeg -loglevel error -nostdin -f x11grab -draw_mouse 0 -framerate {fps} -video_size ${{W}}x${{H}} -i $D \
  -flush_packets 1 -f image2pipe -c:v mjpeg -q:v 6 - &
FP=$!
( while kill -0 $WP 2>/dev/null; do sleep 1; done; sleep 1; kill $$ ) &
MP=$!
while IFS= read -r line; do
  case "$line" in
    "type "*) DISPLAY=$D xdotool type --delay 0 -- "${{line#type }}" ;;
    *) DISPLAY=$D xdotool $line ;;
  esac >/dev/null 2>&1
done
"#,
        d = s.display,
        w = s.width,
        h = s.height,
        fps = s.fps,
        env = WINE_ENV,
        dir = sh_quote(&dir),
        exe = sh_quote(exe),
        bg = bg,
    )
}

/// One thing to do on a program's screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    Move {
        x: u32,
        y: u32,
    },
    Down {
        button: u8,
    },
    Up {
        button: u8,
    },
    Scroll {
        up: bool,
    },
    /// A key with modifiers, as an X key name such as `ctrl+c` or `Return`.
    Key(String),
    /// Text to type as it is.
    Type(String),
}

impl Input {
    /// The line the session script reads. Only safe characters reach the
    /// shell's word splitting: key names are checked, and typed text goes
    /// through as one quoted argument.
    pub fn line(&self) -> Option<String> {
        Some(match self {
            Input::Move { x, y } => format!("mousemove {x} {y}"),
            Input::Down { button } => format!("mousedown {button}"),
            Input::Up { button } => format!("mouseup {button}"),
            Input::Scroll { up } => format!("click {}", if *up { 4 } else { 5 }),
            Input::Key(k) => {
                if k.is_empty()
                    || !k
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '_')
                {
                    return None;
                }
                format!("key {k}")
            }
            Input::Type(t) => {
                if t.contains('\n') || t.is_empty() {
                    return None;
                }
                format!("type {t}")
            }
        })
    }
}

/// The X key name for a key the app saw, such as "enter" → "Return".
pub fn key_name(key: &str) -> Option<String> {
    let named = match key {
        "enter" => "Return",
        "backspace" => "BackSpace",
        "tab" => "Tab",
        "escape" => "Escape",
        "delete" => "Delete",
        "insert" => "Insert",
        "left" => "Left",
        "right" => "Right",
        "up" => "Up",
        "down" => "Down",
        "home" => "Home",
        "end" => "End",
        "pageup" => "Prior",
        "pagedown" => "Next",
        "space" => "space",
        _ => "",
    };
    if !named.is_empty() {
        return Some(named.to_string());
    }
    if let Some(n) = key.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
        if (1..=12).contains(&n) {
            return Some(format!("F{n}"));
        }
    }
    let mut c = key.chars();
    match (c.next(), c.next()) {
        (Some(ch), None) if ch.is_ascii_alphanumeric() => Some(ch.to_string()),
        _ => None,
    }
}

/// Cuts a stream of JPEG pictures into whole pictures.
#[derive(Default)]
pub struct Frames {
    buf: Vec<u8>,
}

impl Frames {
    /// Adds bytes and returns every picture that is now complete.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        loop {
            let Some(start) = find(&self.buf, &[0xff, 0xd8], 0) else {
                // Keep a trailing 0xff: it may start the next picture.
                let keep = usize::from(self.buf.last() == Some(&0xff));
                let n = self.buf.len() - keep;
                self.buf.drain(..n);
                break;
            };
            match jpeg_end(&self.buf[start..]) {
                Some(len) => {
                    out.push(self.buf[start..start + len].to_vec());
                    self.buf.drain(..start + len);
                }
                None => {
                    self.buf.drain(..start);
                    break;
                }
            }
        }
        // Keep only the newest picture: a slow link should skip, not lag.
        if out.len() > 1 {
            out.drain(..out.len() - 1);
        }
        out
    }
}

/// The length of the JPEG at the start of `b`, once it has all arrived.
/// Walks the header segments by their lengths, since table bytes can look
/// like an end marker; only in the picture data is FF D9 always the end.
fn jpeg_end(b: &[u8]) -> Option<usize> {
    let mut i = 2;
    loop {
        if *b.get(i)? != 0xff {
            return scan_resync(b, i);
        }
        let marker = *b.get(i + 1)?;
        match marker {
            0xff => i += 1,
            0xd8 | 0x01 | 0xd0..=0xd7 => i += 2,
            0xd9 => return Some(i + 2),
            _ => {
                let len = u16::from_be_bytes([*b.get(i + 2)?, *b.get(i + 3)?]) as usize;
                i += 2 + len;
                if marker == 0xda {
                    // Picture data: ends at the first FF that isn't padding
                    // (FF 00) or a restart marker.
                    loop {
                        let j = i + b.get(i..)?.iter().position(|&x| x == 0xff)?;
                        let next = *b.get(j + 1)?;
                        match next {
                            0x00 | 0xd0..=0xd7 | 0xff => i = j + 1,
                            0xd9 => return Some(j + 2),
                            _ => {
                                i = j;
                                break;
                            }
                        }
                    }
                }
            }
        }
    }
}

/// A broken header: skip to the next start marker by giving the length up
/// to it, so the bad bytes are dropped.
fn scan_resync(b: &[u8], from: usize) -> Option<usize> {
    find(b, &[0xff, 0xd8], from)
}

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    hay.get(from..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|i| i + from)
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
    fn inputs_are_safe_lines() {
        assert_eq!(Input::Move { x: 3, y: 4 }.line().unwrap(), "mousemove 3 4");
        assert_eq!(Input::Key("ctrl+c".into()).line().unwrap(), "key ctrl+c");
        assert_eq!(Input::Key("x; rm -rf /".into()).line(), None);
        assert_eq!(
            Input::Type("a b$(x)".into()).line().unwrap(),
            "type a b$(x)"
        );
        assert_eq!(Input::Type("a\nb".into()).line(), None);
        assert_eq!(key_name("enter").as_deref(), Some("Return"));
        assert_eq!(key_name("f5").as_deref(), Some("F5"));
        assert_eq!(key_name("q").as_deref(), Some("q"));
        assert_eq!(key_name("é"), None);
    }

    #[test]
    fn splits_pictures() {
        let mut f = Frames::default();
        let a = [0xff, 0xd8, 0xff, 0xda, 0, 2, 1, 0xff, 0, 2, 0xff, 0xd9];
        assert_eq!(f.push(&a[..5]), Vec::<Vec<u8>>::new());
        assert_eq!(f.push(&a[5..]), vec![a.to_vec()]);
        let two = [a, a].concat();
        assert_eq!(f.push(&two).len(), 1, "only the newest is kept");
        assert!(f.push(&[9, 9]).is_empty());
        // A table that happens to hold FF D9 doesn't end the picture.
        let tricky = [
            0xff, 0xd8, 0xff, 0xc4, 0, 4, 0xff, 0xd9, 0xff, 0xda, 0, 2, 5, 0xff, 0xd9,
        ];
        assert_eq!(f.push(&tricky), vec![tricky.to_vec()]);
    }

    #[test]
    fn scripts_quote_paths() {
        let s = session_script(
            "/home/dev/My Apps/it's.exe",
            Screen {
                display: 120,
                width: 1024,
                height: 700,
                fps: 10,
                background: (32, 32, 32),
            },
        );
        assert!(s.contains("D=:120; W=1024; H=700"));
        assert!(s.contains(r#""Background"="32 32 32""#));
        assert!(s.contains(&sh_quote("/home/dev/My Apps/it's.exe")));
        assert!(console_command("/tmp/a b.exe").contains(&sh_quote("/tmp/a b.exe")));
    }
}
