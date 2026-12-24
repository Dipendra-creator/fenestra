<p align="center">
  <img src="docs/media/banner.svg" alt="Fenestra: your Ubuntu server as a Windows 11-style desktop, drawn on your computer with GPUI" width="100%">
</p>

<p align="center">
  <a href="https://github.com/Dipendra-creator/fenestra/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/Dipendra-creator/fenestra?style=flat-square&color=60cdff&label=release"></a>
  <a href="https://github.com/Dipendra-creator/fenestra/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/Dipendra-creator/fenestra/ci.yml?branch=main&style=flat-square&label=CI"></a>
  <img alt="Platforms" src="https://img.shields.io/badge/platforms-macOS%20%C2%B7%20Windows%20%C2%B7%20Linux-555?style=flat-square">
  <img alt="Built with Rust" src="https://img.shields.io/badge/built%20with-Rust%20%2B%20GPUI-dea584?style=flat-square">
  <a href="LICENSE"><img alt="MIT license" src="https://img.shields.io/badge/license-MIT-blue?style=flat-square"></a>
</p>

<p align="center">
  <b>Connect to any Ubuntu server and use it like a Windows 11 PC.</b><br>
  Taskbar, Start, File Explorer, Terminal, Task Manager, Settings and Notepad, all drawn on your computer.<br>
  The server only runs the commands Fenestra asks for, over one SSH connection. Nothing to install on it.
</p>

<p align="center">
  <a href="#install"><b>Install</b></a> ·
  <a href="#how-it-works"><b>How it works</b></a> ·
  <a href="#the-apps"><b>The apps</b></a> ·
  <a href="#security"><b>Security</b></a> ·
  <a href="#keyboard"><b>Keyboard</b></a> ·
  <a href="#build-from-source"><b>Build</b></a> ·
  <a href="docs/ARCHITECTURE.md"><b>Architecture</b></a>
</p>

<p align="center">
  <img src="docs/media/desktop.jpg" alt="The Fenestra desktop: File Explorer showing a home folder, Task Manager listing the server's processes, and the taskbar with Start, search and pinned apps" width="100%">
</p>

---

## Why Fenestra?

A server is a computer, but most people only ever see it through a black terminal window. Web panels help, but
they run on the server, take its memory, open a port to the internet and still feel like a web page.

Fenestra turns that around:

- **It feels like Windows 11.** A real desktop: windows you drag, resize, snap to the sides and maximize, a centered taskbar, Start with search, Quick Settings, a calendar, right-click menus and notifications. Icons and wallpapers are Fenestra's own.
- **Your computer does the drawing.** Every pixel is rendered locally by [GPUI](https://gpui.rs), the GPU-accelerated UI framework behind the Zed editor, like [Ricochet](https://github.com/Dipendra-creator/ricochet), [Dockyard](https://github.com/Dipendra-creator/dockyard) and [RetroHub](https://github.com/Dipendra-creator/retrohub).
- **The server just answers.** File lists come over SFTP, Task Manager reads `ps` and `/proc`, Terminal is a normal SSH shell. No agent, no panel, no open ports beyond SSH.

## Install

Download the build for your computer from the [latest release](https://github.com/Dipendra-creator/fenestra/releases/latest):

| Computer | File |
| --- | --- |
| Mac with Apple silicon (M1 and later) | `Fenestra-macos-arm64.zip` |
| Mac with Intel | `Fenestra-macos-x64.zip` |
| Windows 10 or 11 | `Fenestra-windows-x64.zip` |
| Linux (x64) | `Fenestra-linux-x64.tar.gz` |

On a Mac, unzip it and move **Fenestra.app** to Applications. The app is signed ad hoc, not notarized, so the first
time, right-click it and choose **Open**.

Then sign in to your server with the same user and SSH key you use with `ssh`.

<table>
  <tr>
    <td width="50%"><img src="docs/media/lock.jpg" alt="The lock screen with a large clock over the wallpaper"></td>
    <td width="50%"><img src="docs/media/signin.jpg" alt="The sign-in screen with a saved server in the corner and fields for the key and passphrase"></td>
  </tr>
</table>

## How it works

<p align="center">
  <img src="docs/media/how-it-works.svg" alt="Fenestra on your computer sends small requests over SSH, like listing /var/log or reading processes, and the server sends back only the answers" width="100%">
</p>

<p align="center">
  <img src="docs/media/sign-in.svg" alt="Four steps: pick a server, check its host key, sign in with an SSH key, and the desktop opens" width="100%">
</p>

## The apps

<p align="center">
  <img src="docs/media/apps.svg" alt="The six apps and what each one asks the server for" width="100%">
</p>

<table>
  <tr>
    <td width="50%"><img src="docs/media/start.jpg" alt="Start with search, pinned apps and recommended files"></td>
    <td width="50%"><img src="docs/media/taskmgr.jpg" alt="Task Manager's Performance page with a live CPU graph and per-core graphs"></td>
  </tr>
  <tr>
    <td colspan="2"><img src="docs/media/settings-light.jpg" alt="Settings in light mode, on the Personalization page, with wallpapers and accent colors"></td>
  </tr>
</table>

### File Explorer
- Tabs-style title bar, back, forward, up, breadcrumbs you can click or type a path into, and a search box.
- Details and large-icon views, sort by name, date, type or size, multi-select with Ctrl and Shift.
- New folder, new file, cut, copy, paste, rename in place (F2), delete with a confirmation, properties.
- Drag files from your computer onto the window to upload them; download files to your Downloads folder.
- Open in Terminal, open in Notepad, copy path. Hidden files are one switch away.

### Terminal
- A real login shell on a pseudo-terminal: full-screen programs like `top`, `vim` and `nano`, and colors, work.
- Copy on select, Ctrl+Shift+C and Ctrl+Shift+V, Shift+PgUp to scroll back, mouse-wheel history.
- The shell resizes with the window. Right-click for bigger or smaller text.

### Task Manager
- **Processes:** name, command, PID, user, CPU and memory with the familiar heat map. End task or force it.
- **Performance:** one minute of CPU, memory, disk and network history, with per-core graphs.
- **Services:** every systemd service with status and startup type. Start, stop, restart, or read its log.
- **Users:** who is signed in and from where.

### Settings
- **System:** server name (rename it), Ubuntu version, processor, RAM, kernel, host key.
- **Storage**, **Network & internet**, **Apps** (installed packages), **Accounts**, **Time & language**.
- **Ubuntu Update:** see what can be upgraded and install it in Terminal, so you see every step.
- **Personalization:** light or dark mode, eight accent colors, three wallpapers, transparency.

### Notepad and Photos
Open config files, edit them and press Ctrl+S to save straight to the server. Line endings and UTF-8 are kept.
Photos opens pictures that live on the server.

## Security

- **Host keys are checked.** The first time you connect, Fenestra shows the server's SHA256 fingerprint and asks before trusting it. If the key ever changes, Fenestra stops instead of connecting.
- **Secrets stay in memory.** Passwords and key passphrases are used for the one connect call and never written to disk. Saved servers keep only the address, port, user and key path.
- **SSH keys first.** Key sign-in is the default; password sign-in is there for servers that need it.
- **Admin tasks use `sudo -n`.** If sudo needs a password, Fenestra says so instead of waiting, and you can run the command in Terminal.
- **Careful deletes.** Fenestra refuses to delete `/`, `/etc`, `/usr` and the other folders the system needs, and every delete asks first.
- **No shell tricks.** Paths are quoted before they reach a command, service names are checked, and files move over SFTP.

## Keyboard

| Keys | Does |
| --- | --- |
| Ctrl+Esc | Open or close Start |
| Ctrl+Shift+Esc | Task Manager |
| Ctrl+Alt+T | New Terminal |
| Ctrl+Alt+E | New File Explorer |
| Alt+F4 | Close the active window |
| F11 | Full screen |
| F2, Delete, Ctrl+C/X/V, Ctrl+A, Backspace | Rename, delete, copy, cut, paste, select all, go up (File Explorer) |
| Ctrl+S | Save (Notepad) |

Drag a window to the top edge to maximize it, or to the left or right edge to fill that half.

## Build from source

You need Rust (stable) and, on Linux, the usual GPUI libraries:

```bash
sudo apt-get install -y pkg-config clang libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev \
  libxcb1-dev libx11-xcb-dev libvulkan-dev libfontconfig-dev libfreetype-dev
cargo run --release -p fenestra-app
```

Run the tests, including the ones that sign in to a real SSH server:

```bash
cargo test --workspace
FENESTRA_TEST_HOST=127.0.0.1 FENESTRA_TEST_PORT=22 FENESTRA_TEST_USER=$USER \
  FENESTRA_TEST_KEY=~/.ssh/id_ed25519 cargo test -p fenestra-core --test live_server
```

The icons, wallpapers and README diagrams are made by `tools/make_art.py` and `tools/make_readme_art.py`.

## Project layout

```
crates/fenestra-core   The engine: SSH, SFTP, shells, host keys, parsers, terminal state. No UI code.
crates/fenestra-app    The GPUI desktop: sign-in, windows, taskbar, Start and the apps.
tools/                 Scripts that draw the art.
```

<p align="center">
  <img src="docs/media/architecture.svg" alt="fenestra-app and a future phone app both use fenestra-core" width="100%">
</p>

The engine knows nothing about drawing, so a phone app with the same experience can reuse it. GPUI doesn't run on
phones yet; the plan for that is in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md#a-phone-app).

## Not affiliated with Microsoft

Fenestra looks and feels like Windows 11 on purpose, but it is not made by or connected to Microsoft. It ships no
Microsoft logos, icons or wallpapers; its art is its own. On Windows it uses the system's own UI font.

## License

[MIT](LICENSE)
