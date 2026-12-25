# Changelog

## 0.9.0

- **Containers:** see every Docker container with its image, status, CPU, memory and ports. Start, stop, restart or remove one, each after a confirm (remove only takes a stopped container), read its logs, open a shell inside it in Terminal, or open the page it serves in a Fenestra window. Fenestra asks for the sudo password when your user can't reach Docker directly.
- **Disk Cleanup:** measures apt's downloaded packages, the system journal beyond its newest 200 MB, old rotated logs, unused Docker images and build cache, and your cache folder, and removes what you tick after asking. Folder sizes shows the biggest folders first, so you can click down to what fills the disk.
- Start search lists apps whose name matches before apps found by another word, so "disk" finds Disk Cleanup first.

## 0.8.0

- **Event Viewer:** the server's logs in one place, like Windows' Event Viewer. An overview counts critical events, errors and warnings from the last day and lists the latest errors. Filter by level, time, log (System or Security) and program, search the messages, follow new events live, and open a service in Task Manager from its event.
- **Task Scheduler:** add timed jobs with a name, a command and a schedule (every few minutes, hourly, daily, weekly, monthly, at startup or a cron line), then pause, resume, run now or delete them. Each change asks first and won't overwrite a schedule someone else changed meanwhile. The server's own timers and cron jobs are listed too, and History opens cron's events.
- **Clipboard history (Win+V or Ctrl+Alt+V):** the last 25 pieces of text you copied, to paste again into any Fenestra window, Terminal and Windows programs included. It's off until you turn it on, and kept only in memory.
- Start's Logs link opens Event Viewer, and Start search finds both new apps by words like "logs", "journal", "cron" or "schedule".

## 0.7.0

- Updates inside the app: Fenestra checks GitHub for a newer version when it starts and twice a day. When there is one, an Update button appears in the taskbar and on the sign-in screen, and Check for Updates… is in the Mac app menu. Nothing downloads until you press Update. Fenestra then downloads the new version from GitHub, checks its size and SHA-256 checksum, puts it in place of the old one and opens again. If anything goes wrong, the old version stays as it was.
- On a Mac, Cmd+Q now quits. Fenestra had no menu bar of its own, so the shortcut did nothing. There's now a Fenestra menu (Check for Updates…, Hide, Hide Others, Show All, Quit), an Edit menu and a Window menu (Minimize, Zoom), with Cmd+Q, Cmd+H, Cmd+Option+H and Cmd+M. They work even while Terminal, a web app or a Windows program has the keyboard. Cmd+W closes the window in front inside Fenestra.
- Quitting asks first when Notepad has unsaved changes, and the update window says so too.
- Releases now include SHA256SUMS and this changelog's notes.

## 0.6.0

- Web apps: a new app that finds the sites and admin panels on your server by itself, from nginx's sites, Cloudflare Tunnel's routes, Docker's published ports and every port that answers like a web server. Admin panels are listed first.
- Each one opens inside Fenestra in a page viewer that runs on the server, so it reaches apps that only listen there. After you sign in once, the viewer keeps that sign-in in a private folder in your home on the server, so the next visit (even after restarting Fenestra) is already signed in. It never stores or types a password. The last page of each app, such as a panel's own address, is remembered in your computer's secret store.
- Open in your browser: opens an app's public address, or forwards its port over the SSH connection when it only listens on the server.
- Windows programs now fill their own Fenestra window: no Wine desktop or taskbar, the program's title in the title bar, the window sized to the program, and the program resizing with the window. They are streamed at your screen's full sharpness (Retina included), at 15 pictures a second, and dialogs open in the middle. Ctrl+V (Cmd+V on a Mac) pastes from your computer into programs and pages.
- Typed text no longer shows up in the server's process list, and the screen script accepts only the input commands it knows.

## 0.5.0

- Windows programs: open an `.exe` in File Explorer and Fenestra runs it with Wine on the server. Console programs run in Terminal, drawn by Fenestra like any command. Programs with windows run on a screen on the server, and Fenestra shows that screen as pictures and sends your clicks and keys back; this is the one place where something is drawn on the server, because Windows programs only draw themselves. If Wine isn't there, Fenestra says what it would install and installs it in Terminal only when you press Install. 32-bit programs need Wine's 32-bit support, which Fenestra offers to add.
- Claude app laid out like Claude's own: a sidebar with New chat, Chats, Starred and Recents that folds to a narrow rail; a greeting with topic chips that open ready questions; a Stop button while Claude works; Star, Rename and Delete for each chat; a Chats page with search; adding a server file to a message; a model menu. Chats are kept on your computer per server, and Claude Code chats carry on where they left off. Approved steps shrink to one quiet line. The Claude window's title bar matches the app.
- File Explorer's command bar is laid out like Windows 11's: New, the clipboard icons, Sort, View, and the rest under "…". Arrow keys, Home and End move through files, Backspace goes back and Alt+Up goes up. `.exe` files show as Applications.
- Notepad has File, Edit and View menus: new window, open a path, save, reload, close; undo, cut, copy, paste, select all, Time/Date (F5); zoom in and out (Ctrl+Plus, Ctrl+Minus, Ctrl+0) and the status bar.
- Snap Assist: after you snap a window to one side, your other windows are offered for the other side.
- Windows key shortcuts, or Ctrl+Alt where your computer keeps the Windows key: arrows snap, maximize, restore and minimize; D shows the desktop and brings it back; E opens File Explorer; I opens Settings.
- Right-click a taskbar button to open another window or close the app's windows; right-click a title bar for Restore, Minimize, Maximize and Close.
- Settings folds its menu to icons when its window is narrow.
- Fixes: clicking the taskbar no longer starts a selection box on the desktop; menus in Explorer and Notepad open under their buttons.

## 0.4.0

- Windows-style motion: windows grow in when they open, shrink away when they close, fly to the taskbar when minimized and back when restored, and glide when maximized or snapped. Start, quick settings, the calendar and right-click menus rise and fade in.
- Start, the taskbar and the flyouts use Windows' grey frosted glass. Start has an All apps list (A to Z), and Esc closes Start, flyouts and menus.
- The calendar moves between months and shows the days of the months around it.
- Drag on the desktop to draw a selection box over icons.
- Claude app: replies in a book-style font, Copy and Retry under Claude's answer, and a button to fold the chats list away.
- Fixes: a tall right-click menu near the bottom of the screen now sits above the taskbar instead of jumping to the top; desktop icon labels no longer double up.

## 0.3.1

- The Claude app and the assistant now use Claude Code's own sign-in on the server, so no API key is needed. Sign in once in Terminal and both notice it by themselves, with no restart. An API key still works if you prefer one.
- Through Claude Code, the assistant still controls the desktop: Fenestra offers its desktop tools to Claude Code as an in-process tool server. Every change still waits for your Allow.
- Both apps say plainly when Claude Code is missing or signed out, with one button to install it or sign in.

## 0.3.0

- Voice: talk to the assistant with the mic or Ctrl+Shift+Space. OpenAI's Whisper writes down what you say (Hindi, English or detected) and replies are read out in a voice you pick. Answer approvals by voice. Hands-free mode listens again after each reply. Your OpenAI key stays in the system's secret store; audio is never saved or sent to the server.
- Assistant: with an Anthropic key it runs the whole desktop (opens apps and folders, snaps and arranges windows, changes the theme, accent and wallpaper, opens Settings pages) and works on the server with the same tools as the Claude app. It notices how you sound and adjusts its tone, and hands big jobs to Claude Code. Without a key it still talks to Claude Code directly.
- Claude app redesigned: a chats list, a greeting, a large composer with the model picker, suggestions and a warmer look. Several chats at once.
- Windows snapped or maximized while the assistant is open stay to its left.
- File Explorer hides the Type, Date and Size columns as its window gets narrow, so names stay readable.
- The Mac app asks for microphone access the first time you talk to the assistant.

## 0.2.0

- Claude app: chat with Claude about your server with your own API key, kept in the system's secret store. It reads files, logs and health on its own, and runs commands, writes files and changes services only after you Allow. Opus 5.6, Sonnet 5.6 or Haiku 5.5.
- Assistant (Ctrl+Space): a panel that runs Claude Code on the server over SSH and asks you before each step. Installs Claude Code for your user if it's missing. Name it in Settings (Atlas by default).
- Archives in File Explorer: browse zip, 7z, rar and tar files like folders, open or copy items out, Extract all, Compress to ZIP, 7z or tar.gz, and install a missing tool.
- Recycle Bin, shared with Ubuntu's desktop: Delete moves there, Shift+Delete removes for good, Restore puts things back.
- Store: shelves of server software and search over Ubuntu's package lists, with Get and Remove.
- Administrator prompt for sudo, with the password kept in memory only. Services, updates, renaming, power and End task use it.
- Desktop: frosted Start, taskbar and flyouts; window open animations; snap layouts on the maximize button; a window switcher (Alt+Page Down); a notification center; your ~/Desktop files on the desktop; New folder and New text document.
- File Explorer: friendlier navigation pane (This server, readable drive names).
- Settings: install updates in the app; AI assistant page.

## 0.1.0

First version.

- Sign-in screen with saved servers, SSH key or password, and host-key checks.
- Windows 11-style desktop: windows you drag, resize, snap and maximize; taskbar; Start with search; Quick Settings; calendar; menus; dialogs; notifications; light and dark mode; accent colors; wallpapers.
- File Explorer, Terminal, Task Manager (processes, performance, services, users), Settings, Notepad, Photos, Properties.
