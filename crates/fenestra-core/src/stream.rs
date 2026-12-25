//! A program's screen on the server, shown in the app as pictures.
//!
//! Windows programs and web pages only know how to draw themselves, so they
//! run on a virtual screen on the server (Xvfb). One shell script starts the
//! screen and the program, keeps the program's main window in the top left
//! corner, and streams just that window as JPEG pictures on standard output.
//! It reads one input command a line on standard input, and reports the
//! window's size and title (and a page's address) on standard error as
//! lines that start with `@fen `. When the program ends, or the app stops
//! listening, everything it started stops.
//!
//! This is the one place where something is drawn on the server rather
//! than by the app.

use crate::quote::sh_quote;

/// What runs on the screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Program {
    /// A Windows program, with Wine.
    Wine { exe: String },
    /// A web page, in Fenestra's page viewer.
    Page { url: String },
}

/// The screen's starting size and speed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    pub display: u32,
    /// The size the program should start at, in screen pixels.
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Screen pixels per app point: 2 on a Retina display, so text is drawn
    /// at full sharpness and shown at its real size.
    pub scale: f32,
}

/// The largest window the screen can hold.
pub const MAX: (u32, u32) = (3840, 2400);

/// A display number that's unlikely to be taken.
pub fn pick_display() -> u32 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    100 + nanos % 400
}

/// Where the page viewer keeps sign-ins, in the user's home on the server.
pub const WEB_DATA: &str = "$HOME/.local/share/fenestra/web";

const VIEWER: &str = include_str!("web_viewer.py");

/// Finds a Python that has the page viewer's libraries.
const FIND_PYTHON: &str = "PY=; for p in /usr/bin/python3 /usr/bin/python3.13 /usr/bin/python3.12 /usr/bin/python3.11 /usr/bin/python3.10; do \
  [ -x $p ] && $p -c \"import gi; gi.require_version('WebKit2', '4.1')\" 2>/dev/null && PY=$p && break; done";

/// One command that says whether the page viewer can run, as `viewer yes|no`.
pub fn viewer_probe() -> String {
    format!(
        "{FIND_PYTHON}; for t in Xvfb ffmpeg xdotool; do command -v $t >/dev/null 2>&1 || PY=; done; \
         if [ -n \"$PY\" ]; then echo 'viewer yes'; else echo 'viewer no'; fi"
    )
}

/// What to run in Terminal, with sudo, to install the page viewer.
pub fn viewer_install_command() -> &'static str {
    "sudo apt-get update && sudo DEBIAN_FRONTEND=noninteractive apt-get install -y xvfb ffmpeg xdotool python3-gi gir1.2-webkit2-4.1"
}

/// The shell script for one program. See the module notes.
pub fn session_script(program: &Program, s: Screen) -> String {
    let iscale = (s.scale.round() as u32).clamp(1, 3);
    let (w, h) = (s.width.clamp(64, MAX.0), s.height.clamp(64, MAX.1));
    let launch = match program {
        Program::Wine { exe } => {
            let dir = crate::paths::parent(exe).unwrap_or_else(|| "/".into());
            let dpi = 96 * iscale;
            format!(
                r#"export {env}
cd {dir} || exit 1
# Wine draws at the screen's sharpness.
printf 'REGEDIT4\n\n[HKEY_CURRENT_USER\\Control Panel\\Desktop]\n"LogPixels"=dword:%08x\n\n[HKEY_CURRENT_CONFIG\\Software\\Fonts]\n"LogPixels"=dword:%08x\n' {dpi} {dpi} > "$T/dpi.reg"
wine regedit /S "$T/dpi.reg" >/dev/null 2>&1
wine {exe} >/dev/null 2>&1 &
AP=$!"#,
                env = crate::wine::WINE_ENV,
                dir = sh_quote(&dir),
                exe = sh_quote(exe),
            )
        }
        Program::Page { url } => format!(
            r#"{FIND_PYTHON}
[ -z "$PY" ] && {{ echo "@fen error The page viewer isn't installed on the server." >&2; exit 1; }}
cat > "$T/web.py" <<'FENESTRA_VIEWER'
{VIEWER}FENESTRA_VIEWER
mkfifo -m 600 "$T/cmd"
GDK_SCALE={iscale} "$PY" -I "$T/web.py" {url} $((W / {iscale})) $((H / {iscale})) "{data}" "$T/cmd" 2>&1 >/dev/null | grep --line-buffered '^@fen ' >&2 &
AP=$!"#,
            url = sh_quote(url),
            data = WEB_DATA,
        ),
    };
    let script = r#"D=:@D@; W=@W@; H=@H@; FPS=@FPS@
T=$(mktemp -d); chmod 700 "$T"
export DISPLAY=$D
cleanup() {
  trap - EXIT INT TERM HUP
  for p in /proc/[0-9]*; do
    pid=${p#/proc/}
    [ "$pid" = "$$" ] && continue
    c=$(cat $p/comm 2>/dev/null)
    [ "$c" = wineserver ] && continue
    { tr '\0' '\n' < $p/environ; } 2>/dev/null | grep -qx "DISPLAY=$D" && kill $pid 2>/dev/null
  done
  kill $WP $XP 2>/dev/null
  rm -rf "$T"
  exit 0
}
trap cleanup EXIT INT TERM HUP
Xvfb $D -screen 0 @SW@x@SH@x24 -nolisten tcp >/dev/null 2>&1 &
XP=$!
for i in $(seq 50); do xdotool getdisplaygeometry >/dev/null 2>&1 && break; sleep 0.1; done
@LAUNCH@
# Keeps the main window at the top left, brings dialogs into it, streams it,
# and says when its size or title changes.
(
  main=; size=; name=; idle=0; FP=; seen=
  while kill -0 $$ 2>/dev/null; do
    ids=
    for i in $(xdotool search --onlyvisible --maxdepth 1 --name '' 2>/dev/null); do
      # Leave out the screen-sized window that Xvfb itself keeps.
      eval "$(xdotool getwindowgeometry --shell $i)"
      [ "$WIDTH" -ge @SW@ ] && [ "$HEIGHT" -ge @SH@ ] && continue
      ids="$ids $i"
    done
    if [ -z "$ids" ]; then
      if ! kill -0 $AP 2>/dev/null; then idle=$((idle + 1)); [ $idle -ge 8 ] && kill $$; fi
      sleep 0.25; continue
    fi
    idle=0
    case " $(echo $ids) " in *" $main "*) ;; *) main= ;; esac
    if [ -z "$main" ]; then
      best=0
      for i in $ids; do
        eval "$(xdotool getwindowgeometry --shell $i)"
        a=$((WIDTH * HEIGHT)); [ $a -gt $best ] && best=$a && main=$i
      done
      [ $best -lt 2500 ] && { main=; sleep 0.25; continue; }
      echo $main > "$T/main"
    fi
    eval "$(xdotool getwindowgeometry --shell $main)" || { main=; continue; }
    [ "$X $Y" != "0 0" ] && xdotool windowmove $main 0 0
    MW=$WIDTH; MH=$HEIGHT
    for i in $ids; do
      [ "$i" = "$main" ] && continue
      eval "$(xdotool getwindowgeometry --shell $i)"
      # Dialogs open in the middle; menus that would hang over an edge
      # move in, since only the main window is streamed.
      nx=$X; ny=$Y
      # A new dialog (it has a title, unlike a menu) opens in the middle.
      fresh=; case "$seen" in *" $i "*) ;; *) seen="$seen $i "; [ $WIDTH -ge 200 ] && [ $HEIGHT -ge 100 ] && [ -n "$(xdotool getwindowname $i 2>/dev/null)" ] && fresh=1 ;; esac
      if [ $X -lt 0 ] || [ $Y -lt 0 ] || [ $X -ge $MW ] || [ $Y -ge $MH ] || [ -n "$fresh" ]; then
        nx=$(( (MW - WIDTH) / 2 )); ny=$(( (MH - HEIGHT) / 2 ))
      fi
      [ $((nx + WIDTH)) -gt $MW ] && nx=$((MW - WIDTH))
      [ $((ny + HEIGHT)) -gt $MH ] && ny=$((MH - HEIGHT))
      [ $nx -lt 0 ] && nx=0; [ $ny -lt 0 ] && ny=0
      [ "$nx $ny" != "$X $Y" ] && xdotool windowmove $i $nx $ny
    done
    w=$((MW / 2 * 2)); h=$((MH / 2 * 2))
    if [ "$w $h" != "$size" ] && [ $w -ge 16 ] && [ $h -ge 16 ]; then
      size="$w $h"
      echo "@fen size $w $h" >&2
      [ -n "$FP" ] && kill $FP 2>/dev/null
      ffmpeg -loglevel error -nostdin -f x11grab -draw_mouse 0 -framerate $FPS -video_size ${w}x${h} -i $D+0,0         -flush_packets 1 -f image2pipe -c:v mjpeg -q:v 4 - &
      FP=$!
    fi
    n=$(xdotool getwindowname $main 2>/dev/null)
    [ "$n" != "$name" ] && name=$n && printf '@fen title %s\n' "$n" >&2
    sleep 0.25
  done
) &
WP=$!
while IFS= read -r line; do
  case "$line" in
    "type "*) printf '%s' "${line#type }" | xdotool type --delay 0 --file - ;;
    "size "*) m=$(cat "$T/main" 2>/dev/null); [ -n "$m" ] && xdotool windowsize $m ${line#size } ;;
    "nav "*|back|forward|reload|stop|"zoom "*) [ -p "$T/cmd" ] && printf '%s\n' "$line" > "$T/cmd" ;;
    "mousemove "*|"mousedown "*|"mouseup "*|"click "*|"key "*) xdotool $line ;;
  esac >/dev/null 2>&1
done
"#;
    script
        .replace("@D@", &s.display.to_string())
        .replace("@W@", &w.to_string())
        .replace("@H@", &h.to_string())
        .replace("@FPS@", &s.fps.clamp(1, 30).to_string())
        .replace("@SW@", &MAX.0.to_string())
        .replace("@SH@", &MAX.1.to_string())
        .replace("@LAUNCH@", &launch)
}

/// Something the script reported about the program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Meta {
    /// The main window's size, in screen pixels.
    Size(u32, u32),
    Title(String),
    /// The page's address.
    Url(String),
    /// How far a page has loaded, 0 to 100.
    Progress(u8),
    /// The page tried to download a file, which the viewer doesn't do.
    Download(String),
    Error(String),
}

/// Sorts what the script writes on standard error into reports and other
/// text, a line at a time.
#[derive(Default)]
pub struct MetaLines {
    buf: String,
}

impl MetaLines {
    pub fn push(&mut self, bytes: &[u8]) -> (Vec<Meta>, String) {
        self.buf.push_str(&String::from_utf8_lossy(bytes));
        let mut metas = Vec::new();
        let mut other = String::new();
        while let Some(i) = self.buf.find('\n') {
            let line: String = self.buf.drain(..=i).collect();
            let line = line.trim_end();
            match parse_meta(line) {
                Some(m) => metas.push(m),
                None if !line.is_empty() => {
                    other.push_str(line);
                    other.push('\n');
                }
                None => {}
            }
        }
        (metas, other)
    }
}

fn parse_meta(line: &str) -> Option<Meta> {
    let rest = line.strip_prefix("@fen ")?;
    let (kind, arg) = rest.split_once(' ').unwrap_or((rest, ""));
    let text = || {
        arg.chars()
            .filter(|c| !c.is_control())
            .take(500)
            .collect::<String>()
    };
    Some(match kind {
        "size" => {
            let mut it = arg.split_whitespace().filter_map(|n| n.parse::<u32>().ok());
            Meta::Size(it.next()?, it.next()?)
        }
        "title" => Meta::Title(text()),
        "url" => Meta::Url(text()),
        "progress" => Meta::Progress(arg.trim().parse::<u8>().ok()?.min(100)),
        "download" => Meta::Download(text()),
        "error" => Meta::Error(text()),
        _ => return None,
    })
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
    /// Asks the main window to take this size, in screen pixels.
    Resize {
        width: u32,
        height: u32,
    },
    /// Page viewer only.
    Go(String),
    Back,
    Forward,
    Reload,
    Stop,
}

impl Input {
    /// The line the session script reads. The script runs only the commands
    /// it knows, key names are checked, typed text never reaches the
    /// command line, and an address is one line of plain characters.
    pub fn line(&self) -> Option<String> {
        Some(match self {
            Input::Move { x, y } => format!("mousemove {x} {y}"),
            Input::Down { button } => format!("mousedown {}", button.clamp(&1, &3)),
            Input::Up { button } => format!("mouseup {}", button.clamp(&1, &3)),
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
                if t.is_empty() || t.chars().any(|c| c == '\n' || c == '\r') {
                    return None;
                }
                format!("type {t}")
            }
            Input::Resize { width, height } => format!(
                "size {} {}",
                width.clamp(&64, &MAX.0),
                height.clamp(&64, &MAX.1)
            ),
            Input::Go(url) => {
                if url.is_empty() || url.chars().any(|c| c.is_control()) {
                    return None;
                }
                format!("nav {url}")
            }
            Input::Back => "back".into(),
            Input::Forward => "forward".into(),
            Input::Reload => "reload".into(),
            Input::Stop => "stop".into(),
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
            // A new start: this picture was cut short. Drop it.
            0xd8 => return Some(i),
            0x01 | 0xd0..=0xd7 => i += 2,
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
                            0xd8 => return Some(j),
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
        assert_eq!(
            Input::Resize {
                width: 9999,
                height: 10
            }
            .line()
            .unwrap(),
            "size 3840 64"
        );
        assert_eq!(Input::Go("http://a/\nb".into()).line(), None);
        assert_eq!(
            Input::Go("http://a/b?c=1".into()).line().unwrap(),
            "nav http://a/b?c=1"
        );
        assert_eq!(key_name("enter").as_deref(), Some("Return"));
        assert_eq!(key_name("f5").as_deref(), Some("F5"));
        assert_eq!(key_name("q").as_deref(), Some("q"));
        assert_eq!(key_name("é"), None);
    }

    #[test]
    fn reads_reports() {
        let mut m = MetaLines::default();
        let (a, other) = m.push(b"@fen size 800 600\nwarning: x\n@fen tit");
        assert_eq!(a, vec![Meta::Size(800, 600)]);
        assert_eq!(other, "warning: x\n");
        let (b, _) = m.push(b"le Hello \x07world\n@fen progress 250\n@fen nope\n");
        assert_eq!(
            b,
            vec![Meta::Title("Hello world".into()), Meta::Progress(100)]
        );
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
        // A picture cut short when the stream restarts at a new size.
        let cut = [&a[..8], &a[..]].concat();
        assert_eq!(f.push(&cut), vec![a.to_vec()]);
    }

    #[test]
    fn scripts_quote_what_they_run() {
        let screen = Screen {
            display: 120,
            width: 1024,
            height: 700,
            fps: 12,
            scale: 2.0,
        };
        let s = session_script(
            &Program::Wine {
                exe: "/home/dev/My Apps/it's.exe".into(),
            },
            screen,
        );
        assert!(s.contains("D=:120; W=1024; H=700; FPS=12"));
        assert!(s.contains(&sh_quote("/home/dev/My Apps/it's.exe")));
        assert!(s.contains("dword:%08x\\n' 192 192"));
        let p = session_script(
            &Program::Page {
                url: "http://x/'a".into(),
            },
            screen,
        );
        assert!(p.contains(&sh_quote("http://x/'a")));
        assert!(p.contains("GDK_SCALE=2"));
        assert!(p.contains("FENESTRA_VIEWER\nmkfifo"));
        assert!(!p.contains("@LAUNCH@"));
    }
}
