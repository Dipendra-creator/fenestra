# Fenestra architecture

Fenestra has two crates. The split is the point: everything that talks to a server lives in a crate with no UI
code, so more than one front end can use it.

## fenestra-core

| Module | What it does |
| --- | --- |
| `ssh` | One SSH connection (`russh`, pure Rust with `ring`): connect, host-key check, key or password sign-in, `exec`, `exec_admin` (`sudo -n`), SFTP file operations, uploads and downloads, and interactive shells on a pseudo-terminal. |
| `server` | The questions the desktop asks: system info, `/proc` samples, processes, services, disks, addresses, packages, upgrades, logins, power. Each is one command plus a parser. |
| `parse` | Pure functions that turn `ps`, `/proc/*`, `systemctl`, `df`, `ip`, `dpkg-query`, `apt` and `who` output into plain structs. Unit-tested with real samples. |
| `terminal` | The terminal's screen state (`vt100`): feed bytes, resize, scroll back, take a snapshot of cells to draw. |
| `store` | Saved servers, trusted host keys and settings as JSON in the user's config folder. No secrets. |
| `paths`, `quote` | POSIX path helpers, the list of folders that may never be deleted, and shell quoting. |
| `archive` | Archive formats, the commands that list, extract and create them with the server's own tools, parsers for their listings, and the folder tree inside an archive. |
| `extras` | The Recycle Bin (freedesktop Trash), archive actions on a `Server`, and the Store's apt queries. |
| `ai` | The agent behind the Claude app and the assistant: the Messages API through the official `anthropic` crate, eleven tools that run over SSH, an approval step for anything that changes the server, and, for the assistant, desktop tools, a mood note and a hand-off to Claude Code. |
| `voice` | OpenAI speech: Whisper transcription and spoken replies (`gpt-4o-mini-tts`), a tone that follows the person's mood, and text cleanup for speech. |
| `claude_code` | Finds or installs Claude Code on the server and drives `claude -p` in stream-JSON mode over an SSH channel, answering its permission requests. |
| `Engine` | A small Tokio runtime. A front end hands it a future and awaits the answer on its own executor. |

### Host keys

`Session::connect` takes the fingerprint saved for `host:port`, if any.

- None saved and `accept_new_host` is false: the connection stops with `UnknownHost { fingerprint }`. The app shows the fingerprint and connects again with `accept_new_host` only after the person says yes.
- Saved and different: `HostKeyChanged { expected, got }`. The app stops. The person can forget the old key, after which the first-time check runs again.

### Admin commands

`Session::exec_admin` runs as root directly, with `sudo -n` when no password is needed, or with `sudo -S` and the
password on stdin once the person has typed it into the administrator prompt. A wrong or missing password comes back
as a typed error (`SudoPasswordNeeded`, `SudoPasswordWrong`) so the app can ask again. The password lives in memory
only.

### Claude

- The Claude app's `Agent` keeps the conversation and calls the Messages API with adaptive thinking and server-side
  fallbacks. Read-only tools run at once; `run_command`, `write_file` and `service_action` send an `Approve` event
  and wait on a oneshot channel for the person's answer.
- The assistant uses the same `Agent` with `Persona::Assistant`. Its extra tools send `Desktop` events (open apps,
  move and snap windows, change appearance, open Settings pages, notify, run in Terminal) that the desktop carries out
  and answers. `sense_mood` sends a `Mood` event that the panel shows and that sets the voice's tone.
  `ask_claude_code` runs a Claude Code session (below) and turns its steps and permission requests into the same
  tool rows and Allow cards.
- Without an Anthropic key, both apps think through `CodeAgent`: Claude Code on the server with its own sign-in.
  Fenestra checks `claude auth status --json` (only the yes/no) every few seconds until it's signed in. The
  desktop tools go to Claude Code as an in-process MCP server (`--mcp-config` with an `sdk` server); its
  `mcp_message` control requests are answered by `CcSession::mcp`, and tool calls run on the desktop.
- Claude Code runs as `claude -p --input-format stream-json --output-format stream-json --permission-prompt-tool stdio`
  on the server. Each `can_use_tool` control request becomes a card with Allow and Don't allow, and the answer goes
  back as a control response. An API key, when used, is sent as the first line of stdin, never on the command line.

### Voice

`fenestra-app`'s `audio` module records the default microphone with `cpal`, mixes it to mono at about 16 kHz, and
stops when the person pauses. The samples become a WAV in memory and go to OpenAI's transcription endpoint with the
key from the secret store. Replies and approval questions go to the speech endpoint and play through `rodio`. Audio
is never written to disk and never sent to the server.

### Windows programs

`wine` reads an `.exe` file's header (over `od`, as hex) to tell a console program from one with windows, and 64-bit
from 32-bit, and checks the server for Wine, Xvfb, ffmpeg and xdotool. A console program becomes a Terminal command,
so its text is drawn by the app. A program with windows gets one shell script, started with `Session::spawn`: it starts
Xvfb on a free display, runs the program in Wine's virtual desktop there, and streams the screen as JPEG pictures
through ffmpeg on standard output, while it reads input lines (`mousemove`, `mousedown`, `key ctrl+c`, `type …`) on
standard input and hands them to xdotool. Key names are checked before they reach the shell and typed text stays one
quoted argument. When the program ends, or the app closes standard input, the script stops everything it started on
that display. `Frames` cuts the stream into whole pictures by walking JPEG markers, and keeps only the newest when a
slow link falls behind. This is the only place where pixels come from the server; `install_command` is only ever run in
Terminal after the person presses Install.

### Commands

Fenestra builds a handful of commands itself. Every path goes through `sh_quote`, unit names are checked by
`is_unit_name`, PIDs are numbers, signals and service actions come from fixed lists. File reads and writes use SFTP.
Deletes refuse system folders before any command runs.

## fenestra-app

GPUI renders one OS window. Inside it, `Desktop` draws everything Windows 11 would: wallpaper, desktop icons, the
windows (each an `AnyView` with its own bounds and z-order), snap previews, the taskbar, Start, Quick Settings, the
calendar, context menus, content dialogs and toasts.

- Window dragging and resizing use mouse listeners registered on the whole window while a drag is in progress, so
  the pointer can leave the window it is moving.
- Apps get an `AppCtx`: the server, the shared `Monitor` (a sample every two seconds, one minute of history) and a
  handle back to the desktop for opening other apps, titles, menus, dialogs and toasts. Those calls are deferred to
  the end of the current update, so an app can make them while the desktop is busy creating it.
- `Theme` holds the light and dark palettes and the accent color; `AppSettings` is saved through `Store`.
- `assets.rs` bundles Fenestra's own line glyphs (SVG) and color icons and wallpapers (PNG, JPEG).

## A phone app

GPUI runs on macOS, Windows and Linux today, not on iOS or Android. To give phones the same experience:

1. Expose `fenestra-core` through [UniFFI](https://mozilla.github.io/uniffi-rs/): `Engine`, `Session`, `Server`,
   `Terminal` snapshots and the parsed structs map cleanly to Swift and Kotlin.
2. Build the desktop shell natively (SwiftUI, Jetpack Compose) or with a Rust UI that targets phones, reusing the
   same layout: taskbar at the bottom, Start, windows shown one at a time on a phone and side by side on a tablet.
3. Keep host-key checks and the no-secrets-on-disk rule; on phones, keys can live in the Keychain or Keystore.

Nothing in the core needs to change for this; that's why it has no UI code.
