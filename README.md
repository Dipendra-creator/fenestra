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
  Taskbar, Start, File Explorer, Terminal, Task Manager, Settings, a Store and Claude, all drawn on your computer.<br>
  The server only runs the commands Fenestra asks for, over one SSH connection. Nothing to install on it.
</p>

<p align="center">
  <a href="#install"><b>Install</b></a> ·
  <a href="#how-it-works"><b>How it works</b></a> ·
  <a href="#the-apps"><b>The apps</b></a> ·
  <a href="#claude-on-your-server"><b>Claude</b></a> ·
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
- **Claude is built in.** Ask the Claude app about your server, or talk to the assistant: it arranges your desktop by voice, notices how you sound, and hands big jobs to Claude Code on the server. Nothing on the server changes until you press Allow.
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

**Updates.** From version 0.7.0, Fenestra tells you when a new version is out and installs it when you press
**Update** (in the taskbar, on the sign-in screen, or in the Mac app menu under **Check for Updates…**). It downloads
from this repository's releases only, checks the file's size and SHA-256 against the release's `SHA256SUMS`, and
swaps it in so a failed update leaves your copy as it was. On a Mac, keep Fenestra.app in a folder you can write to,
like Applications. Releases aren't signed with a key or notarized, so the check proves the file is the one GitHub
serves for that release, not who built it. Set `FENESTRA_NO_UPDATE_CHECK=1` to turn the check off.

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
  <img src="docs/media/apps.svg" alt="The nine apps and what each one asks the server for" width="100%">
</p>

<table>
  <tr>
    <td width="50%"><img src="docs/media/start.jpg" alt="Start with search, pinned apps and recommended files"></td>
    <td width="50%"><img src="docs/media/taskmgr.jpg" alt="Task Manager's Performance page with a live CPU graph and per-core graphs"></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/media/store.jpg" alt="The Store with shelves of web servers and databases, each with a Get button"></td>
    <td width="50%"><img src="docs/media/uac.jpg" alt="An administrator prompt asking for the sudo password before installing ncdu"></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/media/settings-light.jpg" alt="Settings in light mode, on the Personalization page, with wallpapers and accent colors"></td>
    <td width="50%"><img src="docs/media/snap.jpg" alt="A Terminal window snapped to the left half of the screen"></td>
  </tr>
</table>

### The desktop
- Frosted Start menu, taskbar, Quick Settings and calendar, and windows that fade in as they open.
- Hover a window's maximize button for snap layouts, or drag it to an edge. Snap Assist then offers your other windows for the space left. Switch windows with Alt+Page Down.
- Right-click a taskbar button for another window or to close the app; right-click a title bar for the window menu.
- A Recycle Bin on the desktop, your `~/Desktop` files beside it, and a notification center above the calendar.
- When something needs sudo, an administrator prompt asks for the password once. Fenestra keeps it in memory until you sign out.

### File Explorer
- Tabs-style title bar, back, forward, up, breadcrumbs you can click or type a path into, and a search box.
- A command bar like Windows 11's: New, cut, copy, paste, rename, delete, Sort, View and "…" for the rest.
- Details and large-icon views, sort by name, date, type or size, multi-select with Ctrl and Shift, arrow keys to move.
- New folder, new file, cut, copy, paste, rename in place (F2), delete with a confirmation, properties.
- Drag files from your computer onto the window to upload them; download files to your Downloads folder.
- Open in Terminal, open in Notepad, copy path. Hidden files are one switch away.
- **Archives:** open zip, 7z, rar, tar, tar.gz, tar.bz2, tar.xz and tar.zst like folders. Open a file inside, copy items out, or Extract all. Select files and Compress to ZIP, 7z or tar.gz. Fenestra uses the server's own `zip`, `7z`, `unrar` and `tar`, and offers to install one that's missing.
- **Recycle Bin:** Delete moves things to the bin (the same one Ubuntu's desktop uses), Shift+Delete removes them for good. Restore puts them back where they were.

### Terminal
- A real login shell on a pseudo-terminal: full-screen programs like `top`, `vim` and `nano`, and colors, work.
- Copy on select, Ctrl+Shift+C and Ctrl+Shift+V, Shift+PgUp to scroll back, mouse-wheel history.
- The shell resizes with the window. Right-click for bigger or smaller text.

### Task Manager
- **Processes:** name, command, PID, user, CPU and memory with the familiar heat map. End task or force it.
- **Performance:** one minute of CPU, memory, disk and network history, with per-core graphs.
- **Services:** every systemd service with status and startup type. Start, stop, restart, or read its log.
- **Users:** who is signed in and from where.

### Event Viewer
The server's system journal, laid out like Windows' Event Viewer. **Overview** counts critical events, errors and
warnings from the last day and lists the latest errors. **All events**, **System** (the kernel and systemd) and
**Security** (sign-ins and sudo) filter by level and time, search the messages, and follow new events live. Pick any
program or service on the left to see only its events. Reading the journal asks for admin rights once; nothing here
changes the server.

### Task Scheduler
**Your tasks** are your cron jobs. Add one with a name, a command and a schedule (every few minutes, hourly, daily,
weekly, monthly, at startup, or your own cron line), then pause, resume, run it now in Terminal, or delete it. Every
change asks first, and Fenestra only writes your crontab if nobody changed it since it was read. **Server tasks** shows
the server's systemd timers and system cron jobs, without changing them. **History** opens cron's events in Event
Viewer.

### Containers
Every Docker container with its image, status, CPU and memory. Start, stop, restart or remove one (each asks
first; remove only works on a stopped container), read its logs, open a shell inside it in Terminal, or open the page
it serves. When your user can't reach Docker directly, Fenestra asks for the sudo password.

### Disk Cleanup
**Clean up** measures what can go: apt's downloaded packages, the system journal beyond its newest 200 MB, old
rotated logs, unused Docker images and build cache, and your own cache folder. Tick what to remove and Fenestra asks
before deleting. **Folder sizes** shows which folders take the most space, biggest first, and lets you click into
them or open one in File Explorer.

### Settings
- **System:** server name (rename it), Ubuntu version, processor, RAM, kernel, host key.
- **Storage**, **Network & internet**, **Apps** (installed packages), **Accounts**, **Time & language**.
- **Ubuntu Update:** see what can be upgraded and install it in Terminal, so you see every step.
- **Personalization:** light or dark mode, eight accent colors, three wallpapers, transparency.

### Store
Shelves of useful server software (web servers, databases, developer tools, security, handy tools) and search over
everything in Ubuntu's package lists. Get and Remove use apt through the administrator prompt.

### Notepad and Photos
Open config files, edit them and press Ctrl+S to save straight to the server. Line endings and UTF-8 are kept.
File, Edit and View menus as in Windows 11's Notepad, with zoom and Time/Date (F5).
Photos opens pictures that live on the server.

### Windows programs (.exe)
Double-click an `.exe` and Fenestra runs it on the server with [Wine](https://www.winehq.org/).

- **Console programs** open in Terminal, so their text is drawn by Fenestra like any command's.
- **Programs with windows** fill their own Fenestra window, with their title in its title bar. They run on a virtual
  screen on the server (Xvfb), and Fenestra streams just the program's window at your screen's full sharpness and
  sends your clicks, scrolls and keys back with xdotool. The window fits the program, and the program follows when
  you resize or maximize it. This is one of the two places where something is drawn on the server rather than by
  Fenestra, because Windows programs only know how to draw themselves, so it feels slower than the rest of the
  desktop. Closing the window ends the program.
- **Nothing is installed without asking.** If Wine, Xvfb, ffmpeg or xdotool is missing, Fenestra shows what it would
  install (about 800 MB) and runs `apt-get` in Terminal when you press Install, so you see every step and type your
  own password. 32-bit programs also need Wine's 32-bit support, which Fenestra offers to add.
- Many programs work under Wine and many don't; [WineHQ's app database](https://appdb.winehq.org/) is the place to
  check one.

### Web apps and admin panels
The Web apps app finds the sites and panels on your server by itself: nginx's sites, Cloudflare Tunnel's routes,
Docker's published ports, and any other port that answers like a web server. It reads configuration only, never a
tunnel's credentials file or a password.

- **They open inside Fenestra** in a page viewer that runs on the server (WebKit, streamed like a Windows program), so
  it can reach apps that only listen on the server. Sites open at their usual address, so links and sign-ins work as
  in a browser; panels on a local port can use their own self-signed certificate.
- **Sign in once.** The viewer keeps sign-ins (cookies) in a private folder in your home on the server
  (`~/.local/share/fenestra/web`), so the next visit is already signed in, even after restarting Fenestra. It never
  saves or types a password, and nothing on the server's side changes: every app keeps its own login. The last page
  of each app, such as a panel's private address, is remembered in your computer's secret store.
- **Open in your browser** opens the app's public address, or for an app that only listens on the server, forwards
  its port to your computer over the SSH connection, like `ssh -L`. Your browser then keeps its own sign-ins.
- The viewer needs `python3-gi` and WebKitGTK on the server (about 150 MB); Fenestra offers to install them in
  Terminal the same way.

## Claude on your server

<p align="center">
  <img src="docs/media/ai.svg" alt="The Claude app and the assistant talk to the Anthropic API from your computer and run their tools over SSH after you allow them; for big jobs the assistant hands work to Claude Code on the server, which asks you before each step" width="100%">
</p>

<table>
  <tr>
    <td width="50%"><img src="docs/media/claude.jpg" alt="The Claude app with a chats list, a conversation that checked the server and ran an allowed command, and the composer with the model picker"></td>
    <td width="50%"><img src="docs/media/assistant.jpg" alt="The assistant panel on the right after being asked to set up a workspace: Terminal snapped left, a log open in Notepad on the right, and a note that the person sounds under pressure"></td>
  </tr>
</table>

### The Claude app
A chat app laid out like Claude's own: a sidebar with New chat, Chats, Starred and Recents that folds to a rail, a
greeting with topic chips and a large composer, a model picker and a Stop button. Star, rename or delete chats, search
them on the Chats page, and add a file from the server to a message. Chats are kept on your computer for each server,
and Claude Code chats pick up where they left off. Ask about the server you're signed in to. Claude can list, read and
search files, check health, processes, services and logs, and open File Explorer, Terminal or Task Manager for you.
Running a command, writing a file or starting and stopping a service shows you exactly what it wants to do, and waits
for **Allow**.

- **No key needed if Claude Code is signed in on the server.** Sign in to Claude Code once in Fenestra's Terminal (or anywhere on the server) and the Claude app and the assistant use that sign-in by themselves, with no restart. Fenestra only asks Claude Code whether it's signed in; it never reads or copies the login.
- Or use your own Anthropic API key. Create one in the [Claude Console](https://platform.claude.com/), paste it once, and Fenestra keeps it in your computer's secret store (Keychain, Windows Credential Manager or Secret Service) or only in memory if you prefer. The Claude app sends the key from your computer to Anthropic only, never to your server.
- Pick Claude Opus 5.6 (the default), Sonnet 5.6 or Haiku 5.5. Opus 5.6 needs an Anthropic organization with 30-day data retention; under zero data retention, pick Sonnet or Haiku.

### The assistant
Press **Ctrl+Space** or the ring on the taskbar, and a panel opens on the right. Talk to it or type. It's called
**Atlas** until you give it another name in Settings > AI assistant.

- **It runs the desktop.** "Set up my workspace", "put the terminal on the left", "switch to light mode", "open the logs": it opens apps and folders, snaps, maximizes, minimizes and closes windows, changes the theme, accent and wallpaper, opens Settings pages and shows notifications. Windows it snaps stay to the left of the panel.
- **It works on the server.** The same tools as the Claude app, each change waiting for your Allow. For bigger jobs it hands the work to [Claude Code](https://code.claude.com/) on the server and shows each step; anything Claude Code wants to change asks you first.
- **It listens to how you sound.** From what you say, it notices if you seem stressed, tired, rushed or pleased, shows a small note at the top, keeps its answers calmer and shorter when you're under pressure, and speaks in a matching tone.
- **Hindi or English.** It answers in the language you use, mixing them if you do.

Without an Anthropic API key, the assistant thinks through Claude Code on the server, with Claude Code's own
sign-in, and still runs the desktop: Fenestra hands its desktop tools to Claude Code as an in-process tool server.
If Claude Code isn't signed in, the panel opens Terminal for you to sign in once; if it isn't installed, the panel
offers to install it with Anthropic's installer, for your user only.

### Voice
Add an OpenAI API key in Settings > AI assistant, then press the mic or **Ctrl+Shift+Space** and talk.

- OpenAI's Whisper writes down what you say. Language is detected, or set it to Hindi or English in Settings.
- Recording stops by itself when you pause. Replies and approval questions are read out in a voice you pick (Onyx by default); answer "yes" or "no" (or "haan", "nahi") to an approval by voice.
- **Hands-free** listens again after each reply, so you can keep talking.
- The OpenAI key is kept in your computer's secret store and sent only to OpenAI. Audio is never saved and never sent to your server.

## Security

- **Host keys are checked.** The first time you connect, Fenestra shows the server's SHA256 fingerprint and asks before trusting it. If the key ever changes, Fenestra stops instead of connecting.
- **Secrets stay in memory.** Passwords and key passphrases are used for the one connect call and never written to disk. Saved servers keep only the address, port, user and key path.
- **SSH keys first.** Key sign-in is the default; password sign-in is there for servers that need it.
- **Admin tasks ask first.** Fenestra tries `sudo -n`; if sudo wants a password, an administrator prompt asks for it, checks it with `sudo -v`, and keeps it in memory only, never on disk. Root needs no prompt.
- **Claude asks too.** Every command, file write and service change from the Claude app or the assistant waits for your Allow. Your API keys live in your computer's secret store or in memory.
- **Pages and programs stay on the server.** Web apps and Windows programs run on the server's own virtual screen.
  Their pictures come over SSH, sign-ins for web apps stay in a folder only your user can read, and typed text goes
  to the program on standard input, never on a command line.
- **Voice stays on your computer.** The microphone is only on while you talk; audio goes to OpenAI to be written down and is never saved or sent to your server.
- **Careful deletes.** Fenestra refuses to delete `/`, `/etc`, `/usr` and the other folders the system needs, and every delete asks first.
- **No shell tricks.** Paths are quoted before they reach a command, service names are checked, and files move over SFTP.

## Keyboard

| Keys | Does |
| --- | --- |
| Ctrl+Esc | Open or close Start |
| Ctrl+Shift+Esc | Task Manager |
| Ctrl+Alt+T | New Terminal |
| Ctrl+Alt+E | New File Explorer |
| Ctrl+Space | Open or close the assistant |
| Ctrl+Shift+Space | Talk to the assistant |
| Alt+Page Down, Alt+Page Up | Switch windows (Alt+Tab and Ctrl+Alt+Tab too, where your computer doesn't keep them for itself) |
| Alt+F4 (Cmd+W on a Mac) | Close the active window |
| Cmd+Q, Cmd+H, Cmd+M (Mac) | Quit Fenestra, hide it, minimize it |
| Win+Left/Right/Up/Down (or Ctrl+Alt+arrows) | Snap left or right, maximize, restore or minimize |
| Win+D (or Ctrl+Alt+D) | Show the desktop, and press again to bring the windows back |
| Win+E, Win+I (or Ctrl+Alt+I) | File Explorer, Settings |
| Win+V (or Ctrl+Alt+V) | Clipboard history: text you copied, to paste again. Off until you turn it on, kept in memory only |
| F11 | Full screen |
| F2, Delete, Shift+Delete, Ctrl+C/X/V, Ctrl+A | Rename, move to the Recycle Bin, delete for good, copy, cut, paste, select all (File Explorer) |
| Arrows, Home, End, Backspace, Alt+Up | Move through files, go back, go up a folder (File Explorer) |
| Ctrl+S, Ctrl+O, Ctrl+N, F5, Ctrl+Plus/Minus/0 | Save, open, new window, time and date, zoom (Notepad) |
| Ctrl+V (Cmd+V on a Mac) | Paste from your computer into a Windows program or a web app |

Drag a window to the top edge to maximize it, or to the left or right edge to fill that half. Hover the maximize
button for more layouts.

## Build from source

You need Rust (stable) and, on Linux, the usual GPUI libraries:

```bash
sudo apt-get install -y pkg-config clang libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev \
  libxcb1-dev libx11-xcb-dev libvulkan-dev libfontconfig-dev libfreetype-dev libdbus-1-dev libasound2-dev
cargo run --release -p fenestra-app
```

Run the tests, including the ones that sign in to a real SSH server:

```bash
cargo test --workspace
FENESTRA_TEST_HOST=127.0.0.1 FENESTRA_TEST_PORT=22 FENESTRA_TEST_USER=$USER \
  FENESTRA_TEST_KEY=~/.ssh/id_ed25519 cargo test -p fenestra-core --test live_server
```

Add `FENESTRA_TEST_PASSWORD=… FENESTRA_TEST_SUDO=1` to test the administrator prompt with a sudo user, and
`FENESTRA_TEST_FAKE_CLAUDE=1` after copying `tools/fake-claude.py` to the test user's `~/.local/bin/claude` to test
the assistant's protocol without an account. CI runs both.

The icons, wallpapers and README diagrams are made by `tools/make_art.py` and `tools/make_readme_art.py`.

## Project layout

```
crates/fenestra-core   The engine: SSH, SFTP, shells, host keys, parsers, terminal state, archives, the
                       Recycle Bin, apt, Wine, streamed screens, web app discovery, port forwarding, the journal,
                       cron, Docker, disk cleanup, the Claude
                       agent and the Claude Code protocol. No UI code.
crates/fenestra-app    The GPUI desktop: sign-in, windows, taskbar, Start and the apps.
tools/                 Scripts that draw the art, and a Claude Code stand-in for tests.
```

<p align="center">
  <img src="docs/media/architecture.svg" alt="fenestra-app and a future phone app both use fenestra-core" width="100%">
</p>

The engine knows nothing about drawing, so a phone app with the same experience can reuse it. GPUI doesn't run on
phones yet; the plan for that is in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md#a-phone-app).

## Not affiliated with Microsoft

Fenestra looks and feels like Windows 11 on purpose, but it is not made by or connected to Microsoft. It ships no
Microsoft logos, icons or wallpapers; its art is its own. Windows programs you run with Wine are your own. On Windows it uses the system's own UI font. Claude and
Claude Code are Anthropic's; Fenestra talks to them with your own account or key.

## License

[MIT](LICENSE)
