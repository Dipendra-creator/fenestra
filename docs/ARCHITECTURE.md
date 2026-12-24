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
| `Engine` | A small Tokio runtime. A front end hands it a future and awaits the answer on its own executor. |

### Host keys

`Session::connect` takes the fingerprint saved for `host:port`, if any.

- None saved and `accept_new_host` is false: the connection stops with `UnknownHost { fingerprint }`. The app shows the fingerprint and connects again with `accept_new_host` only after the person says yes.
- Saved and different: `HostKeyChanged { expected, got }`. The app stops. The person can forget the old key, after which the first-time check runs again.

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
