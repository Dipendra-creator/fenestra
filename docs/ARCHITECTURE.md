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
| `ai` | The Claude app's agent: the Messages API through the official `anthropic` crate, eleven tools that run over SSH, and an approval step for anything that changes the server. |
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
- The assistant starts `claude -p --input-format stream-json --output-format stream-json --permission-prompt-tool stdio`
  on the server. Each `can_use_tool` control request becomes a card with Allow and Don't allow, and the answer goes
  back as a control response. An API key, when used, is sent as the first line of stdin, never on the command line.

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
