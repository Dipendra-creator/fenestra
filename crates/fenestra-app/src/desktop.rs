//! The desktop: wallpaper, icons, the windows you drag and resize, the
//! taskbar, Start, Quick Settings, the calendar, menus, dialogs and
//! notifications. Everything is drawn here; the server only answers questions.

use std::rc::Rc;
use std::time::{Duration, Instant};

use chrono::{Datelike, Local};
use fenestra_core::Server;
use gpui::{
    actions, canvas, div, ease_out_quint, point, prelude::*, px, size, Animation, AnimationExt,
    AnyView, App, Bounds, Context, CursorStyle, DispatchPhase, Entity, EventEmitter, FocusHandle,
    Focusable, FontWeight, KeyBinding, ModifiersChangedEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, Size, Task, WeakEntity, Window,
};

#[path = "uac.rs"]
mod uac;

use crate::apps::{
    claude, explorer, notepad, photos, properties, settings, store, taskmgr, terminal,
};
use crate::assistant::{Assistant, AssistantEvent};
use crate::monitor::Monitor;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{AppSettings, Theme};
use crate::ui::{self, accent_button, bar, button, glyph, icon, shadow, theme};

pub const TASKBAR: f32 = 48.;
const TITLEBAR: f32 = 32.;
const EDGE: f32 = 6.;

actions!(
    desktop,
    [
        ToggleStart,
        OpenTaskManager,
        CloseActiveWindow,
        OpenTerminal,
        ToggleFullscreen,
        OpenExplorer,
        ToggleAssistant,
        TalkToAssistant,
        SwitchNext,
        SwitchPrev,
        ShowDesktop,
        SnapLeft,
        SnapRight,
        SnapUp,
        SnapDown,
        OpenSettings,
        ShowClipboard
    ]
);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-space", ToggleAssistant, Some("Desktop")),
        KeyBinding::new("ctrl-shift-space", TalkToAssistant, Some("Desktop")),
        KeyBinding::new("alt-tab", SwitchNext, Some("Desktop")),
        KeyBinding::new("alt-shift-tab", SwitchPrev, Some("Desktop")),
        KeyBinding::new("ctrl-alt-tab", SwitchNext, Some("Desktop")),
        // Windows keeps Alt+Tab for itself; Remote Desktop uses these instead.
        KeyBinding::new("alt-pagedown", SwitchNext, Some("Desktop")),
        KeyBinding::new("alt-pageup", SwitchPrev, Some("Desktop")),
    ]);
    cx.bind_keys([
        KeyBinding::new("ctrl-escape", ToggleStart, Some("Desktop")),
        KeyBinding::new("ctrl-shift-escape", OpenTaskManager, Some("Desktop")),
        KeyBinding::new("alt-f4", CloseActiveWindow, Some("Desktop")),
        // On a Mac, Cmd+W closes the window in front inside Fenestra.
        KeyBinding::new("cmd-w", CloseActiveWindow, Some("Desktop")),
        KeyBinding::new("ctrl-alt-t", OpenTerminal, Some("Desktop")),
        KeyBinding::new("ctrl-alt-e", OpenExplorer, Some("Desktop")),
        KeyBinding::new("f11", ToggleFullscreen, Some("Desktop")),
        // Windows' own shortcuts with the Windows key, where the computer
        // passes it through, and with Ctrl+Alt where it doesn't.
        KeyBinding::new("super-e", OpenExplorer, Some("Desktop")),
        KeyBinding::new("super-d", ShowDesktop, Some("Desktop")),
        KeyBinding::new("ctrl-alt-d", ShowDesktop, Some("Desktop")),
        KeyBinding::new("super-i", OpenSettings, Some("Desktop")),
        KeyBinding::new("ctrl-alt-i", OpenSettings, Some("Desktop")),
        KeyBinding::new("super-left", SnapLeft, Some("Desktop")),
        KeyBinding::new("ctrl-alt-left", SnapLeft, Some("Desktop")),
        KeyBinding::new("super-right", SnapRight, Some("Desktop")),
        KeyBinding::new("ctrl-alt-right", SnapRight, Some("Desktop")),
        KeyBinding::new("super-up", SnapUp, Some("Desktop")),
        KeyBinding::new("ctrl-alt-up", SnapUp, Some("Desktop")),
        KeyBinding::new("super-down", SnapDown, Some("Desktop")),
        KeyBinding::new("super-v", ShowClipboard, Some("Desktop")),
        KeyBinding::new("ctrl-alt-v", ShowClipboard, Some("Desktop")),
        KeyBinding::new("ctrl-alt-down", SnapDown, Some("Desktop")),
    ]);
}

/// The apps a desktop window can hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppKind {
    Explorer,
    Terminal,
    TaskManager,
    Settings,
    Notepad,
    Photos,
    Properties,
    Store,
    Claude,
    /// A Windows program, run with Wine.
    Exe,
    /// The server's web apps and admin panels.
    WebApps,
    /// One web app or page, in the page viewer.
    Browser,
    /// The server's system journal.
    Events,
    /// Timed jobs (cron and systemd timers).
    Scheduler,
    /// Docker containers.
    Containers,
    /// Free space and folder sizes.
    Cleanup,
}

impl AppKind {
    pub fn name(self) -> &'static str {
        match self {
            AppKind::Explorer => "File Explorer",
            AppKind::Terminal => "Terminal",
            AppKind::TaskManager => "Task Manager",
            AppKind::Settings => "Settings",
            AppKind::Notepad => "Notepad",
            AppKind::Photos => "Photos",
            AppKind::Properties => "Properties",
            AppKind::Store => "Store",
            AppKind::Claude => "Claude",
            AppKind::Exe => "Windows program",
            AppKind::WebApps => "Web apps",
            AppKind::Browser => "Web page",
            AppKind::Events => "Event Viewer",
            AppKind::Scheduler => "Task Scheduler",
            AppKind::Containers => "Containers",
            AppKind::Cleanup => "Disk Cleanup",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            AppKind::Explorer => "explorer",
            AppKind::Terminal => "terminal",
            AppKind::TaskManager => "taskmgr",
            AppKind::Settings => "settings",
            AppKind::Notepad => "notepad",
            AppKind::Photos => "photos",
            AppKind::Properties => "file",
            AppKind::Store => "store",
            AppKind::Claude => "claude",
            AppKind::Exe => "run",
            AppKind::WebApps => "web",
            AppKind::Browser => "web",
            AppKind::Events => "events",
            AppKind::Scheduler => "scheduler",
            AppKind::Containers => "containers",
            AppKind::Cleanup => "cleanup",
        }
    }

    fn default_size(self) -> Size<Pixels> {
        let (w, h) = match self {
            AppKind::Explorer => (1020., 640.),
            AppKind::Terminal => (900., 560.),
            AppKind::TaskManager => (980., 660.),
            AppKind::Settings => (1080., 720.),
            AppKind::Notepad => (880., 600.),
            AppKind::Photos => (920., 640.),
            AppKind::Properties => (400., 520.),
            AppKind::Store => (1120., 740.),
            AppKind::Claude => (1100., 760.),
            AppKind::Exe => (1060., 770.),
            AppKind::WebApps => (1000., 680.),
            AppKind::Browser => (1200., 800.),
            AppKind::Events => (1120., 720.),
            AppKind::Scheduler => (1080., 680.),
            AppKind::Containers => (1100., 680.),
            AppKind::Cleanup => (980., 680.),
        };
        size(px(w), px(h))
    }

    fn single_instance(self) -> bool {
        matches!(
            self,
            AppKind::TaskManager
                | AppKind::Settings
                | AppKind::Store
                | AppKind::Claude
                | AppKind::WebApps
                | AppKind::Scheduler
                | AppKind::Containers
                | AppKind::Cleanup
        )
    }

    /// Explorer, Terminal and Notepad draw a tab in their title bar.
    fn tabbed(self) -> bool {
        matches!(
            self,
            AppKind::Explorer | AppKind::Terminal | AppKind::Notepad
        )
    }

    /// In Start and search, but not pinned to the taskbar.
    pub const MORE: [AppKind; 4] = [
        AppKind::Events,
        AppKind::Scheduler,
        AppKind::Containers,
        AppKind::Cleanup,
    ];

    pub const PINNED: [AppKind; 8] = [
        AppKind::Explorer,
        AppKind::Terminal,
        AppKind::TaskManager,
        AppKind::Claude,
        AppKind::WebApps,
        AppKind::Store,
        AppKind::Settings,
        AppKind::Notepad,
    ];
}

/// What to open.
#[derive(Clone, Debug)]
pub enum Launch {
    Explorer(Option<String>),
    Terminal {
        dir: Option<String>,
        command: Option<String>,
    },
    TaskManager(Option<taskmgr::Page>),
    Settings(Option<settings::Page>),
    Notepad(Option<String>),
    NotepadText {
        title: String,
        text: String,
    },
    Photos(String),
    Properties(String),
    Store,
    Claude,
    Exe(String),
    WebApps,
    Web(crate::apps::web::WebTarget),
    /// Event Viewer, showing one program's events when given.
    Events(Option<String>),
    Scheduler,
    Containers,
    Cleanup,
}

impl Launch {
    pub fn kind(&self) -> AppKind {
        match self {
            Launch::Explorer(_) => AppKind::Explorer,
            Launch::Terminal { .. } => AppKind::Terminal,
            Launch::TaskManager(_) => AppKind::TaskManager,
            Launch::Settings(_) => AppKind::Settings,
            Launch::Notepad(_) | Launch::NotepadText { .. } => AppKind::Notepad,
            Launch::Photos(_) => AppKind::Photos,
            Launch::Properties(_) => AppKind::Properties,
            Launch::Store => AppKind::Store,
            Launch::Claude => AppKind::Claude,
            Launch::Exe(_) => AppKind::Exe,
            Launch::WebApps => AppKind::WebApps,
            Launch::Web(_) => AppKind::Browser,
            Launch::Events(_) => AppKind::Events,
            Launch::Scheduler => AppKind::Scheduler,
            Launch::Containers => AppKind::Containers,
            Launch::Cleanup => AppKind::Cleanup,
        }
    }

    pub fn of(kind: AppKind) -> Launch {
        match kind {
            AppKind::Explorer => Launch::Explorer(None),
            AppKind::Terminal => Launch::Terminal {
                dir: None,
                command: None,
            },
            AppKind::TaskManager => Launch::TaskManager(None),
            AppKind::Settings => Launch::Settings(None),
            AppKind::Notepad => Launch::Notepad(None),
            AppKind::Photos => Launch::Explorer(None),
            AppKind::Properties => Launch::Explorer(None),
            AppKind::Store => Launch::Store,
            AppKind::Claude => Launch::Claude,
            AppKind::Exe => Launch::Explorer(None),
            AppKind::WebApps | AppKind::Browser => Launch::WebApps,
            AppKind::Events => Launch::Events(None),
            AppKind::Scheduler => Launch::Scheduler,
            AppKind::Containers => Launch::Containers,
            AppKind::Cleanup => Launch::Cleanup,
        }
    }
}

/// What every app gets when it opens.
#[derive(Clone)]
pub struct AppCtx {
    pub desktop: WeakEntity<Desktop>,
    pub server: Server,
    pub monitor: Entity<Monitor>,
    pub tools: fenestra_core::extras::ToolCache,
    pub win_id: usize,
}

impl AppCtx {
    // Apps often call these while the desktop itself is busy (for example
    // while it is creating the app), so each one runs right after the
    // current update instead of inside it.

    pub fn open(&self, launch: Launch, window: &mut Window, cx: &mut App) {
        let d = self.desktop.clone();
        window.defer(cx, move |window, cx| {
            let _ = d.update(cx, |d, cx| d.open(launch, window, cx));
        });
    }

    /// Carries out something the assistant asked the desktop to do, and
    /// sends back a line saying what happened.
    pub fn desktop_command(
        &self,
        command: fenestra_core::ai::DesktopCommand,
        reply: fenestra_core::ai::oneshot::Sender<String>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let d = self.desktop.clone();
        window.defer(cx, move |window, cx| {
            let out = d
                .update(cx, |d, cx| d.run_command(command, window, cx))
                .unwrap_or_else(|_| "The desktop is closed.".into());
            let _ = reply.send(out);
        });
    }

    pub fn set_title(&self, title: impl Into<SharedString>, cx: &mut App) {
        let (title, id, d) = (title.into(), self.win_id, self.desktop.clone());
        cx.defer(move |cx| {
            let _ = d.update(cx, |d, cx| d.set_title(id, title, cx));
        });
    }

    /// Makes the window's inside this size, if it isn't maximized or
    /// snapped. For programs that pick their own size.
    pub fn fit(&self, inside: Size<Pixels>, cx: &mut App) {
        let (id, d) = (self.win_id, self.desktop.clone());
        cx.defer(move |cx| {
            let _ = d.update(cx, |d, cx| d.fit(id, inside, cx));
        });
    }

    #[allow(dead_code)]
    pub fn close(&self, cx: &mut App) {
        let (id, d) = (self.win_id, self.desktop.clone());
        cx.defer(move |cx| {
            let _ = d.update(cx, |d, cx| d.close(id, cx));
        });
    }

    pub fn toast(
        &self,
        kind: ToastKind,
        title: impl Into<SharedString>,
        body: impl Into<SharedString>,
        cx: &mut App,
    ) {
        let (title, body, d) = (title.into(), body.into(), self.desktop.clone());
        cx.defer(move |cx| {
            let _ = d.update(cx, |d, cx| d.toast(kind, title, body, cx));
        });
    }

    pub fn menu(&self, pos: Point<Pixels>, items: Vec<MenuItem>, cx: &mut App) {
        let d = self.desktop.clone();
        cx.defer(move |cx| {
            let _ = d.update(cx, |d, cx| d.show_menu(pos, items, cx));
        });
    }

    /// Shows a dialog without a text box when no window is at hand.
    pub fn dialog_app(&self, dialog: Dialog, cx: &mut App) {
        let d = self.desktop.clone();
        cx.defer(move |cx| {
            let _ = d.update(cx, |d, cx| {
                d.menu = None;
                d.dialog = Some(dialog);
                cx.notify();
            });
        });
    }

    pub fn dialog(&self, dialog: Dialog, window: &mut Window, cx: &mut App) {
        let d = self.desktop.clone();
        window.defer(cx, move |window, cx| {
            let _ = d.update(cx, |d, cx| d.show_dialog(dialog, window, cx));
        });
    }

    /// Asks for the sudo password (the elevation prompt). The answer is true
    /// once a working password is held for this connection.
    pub fn elevate(
        &self,
        reason: impl Into<SharedString>,
        cx: &mut App,
    ) -> futures::channel::oneshot::Receiver<bool> {
        let (tx, rx) = futures::channel::oneshot::channel();
        let (reason, d) = (reason.into(), self.desktop.clone());
        cx.defer(move |cx| {
            let _ = d.update(cx, |d, cx| d.ask_elevation(reason, tx, cx));
        });
        rx
    }

    /// Something went into or out of the Recycle Bin; the desktop icon may
    /// need to change.
    pub fn bin_changed(&self, cx: &mut App) {
        let d = self.desktop.clone();
        cx.defer(move |cx| {
            let _ = d.update(cx, |d, cx| d.refresh_bin(cx));
        });
    }

    pub fn add_recent(&self, path: String, cx: &mut App) {
        let d = self.desktop.clone();
        cx.defer(move |cx| {
            let _ = d.update(cx, |d, _| {
                d.recent.retain(|p| p != &path);
                d.recent.insert(0, path);
                d.recent.truncate(8);
            });
        });
    }
}

type Action = Rc<dyn Fn(&mut Window, &mut App)>;

/// One line of a right-click menu. A label of `-` is a separator.
#[derive(Clone)]
pub struct MenuItem {
    pub label: SharedString,
    pub icon: Option<&'static str>,
    pub shortcut: Option<SharedString>,
    pub danger: bool,
    pub enabled: bool,
    pub action: Option<Action>,
}

impl MenuItem {
    pub fn new(
        label: impl Into<SharedString>,
        icon: &'static str,
        action: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            icon: Some(icon),
            shortcut: None,
            danger: false,
            enabled: true,
            action: Some(Rc::new(action)),
        }
    }

    pub fn separator() -> Self {
        Self {
            label: "-".into(),
            icon: None,
            shortcut: None,
            danger: false,
            enabled: false,
            action: None,
        }
    }

    pub fn shortcut(mut self, s: &str) -> Self {
        self.shortcut = Some(s.to_string().into());
        self
    }

    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    pub fn enabled(mut self, on: bool) -> Self {
        self.enabled = on;
        self
    }
}

struct Menu {
    pos: Point<Pixels>,
    items: Vec<MenuItem>,
}

type DialogOk = Rc<dyn Fn(Option<String>, &mut Window, &mut App)>;

/// A Windows 11 content dialog.
pub struct Dialog {
    pub title: SharedString,
    pub body: SharedString,
    pub mono_body: bool,
    pub input: Option<Entity<TextInput>>,
    pub primary: SharedString,
    pub cancel: Option<SharedString>,
    pub danger: bool,
    pub on_ok: DialogOk,
}

impl Dialog {
    pub fn confirm(
        title: impl Into<SharedString>,
        body: impl Into<SharedString>,
        primary: impl Into<SharedString>,
        on_ok: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            title: title.into(),
            body: body.into(),
            mono_body: false,
            input: None,
            primary: primary.into(),
            cancel: Some("Cancel".into()),
            danger: false,
            on_ok: Rc::new(move |_, w, cx| on_ok(w, cx)),
        }
    }

    #[allow(dead_code)]
    pub fn notice(title: impl Into<SharedString>, body: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            body: body.into(),
            mono_body: false,
            input: None,
            primary: "OK".into(),
            cancel: None,
            danger: false,
            on_ok: Rc::new(|_, _, _| {}),
        }
    }

    /// Asks for one line of text.
    pub fn prompt(
        title: impl Into<SharedString>,
        body: impl Into<SharedString>,
        initial: &str,
        primary: impl Into<SharedString>,
        cx: &mut App,
        on_ok: impl Fn(String, &mut Window, &mut App) + 'static,
    ) -> Self {
        let initial = initial.to_string();
        let input = cx.new(|cx| TextInput::new(cx).with_text(initial));
        Self {
            title: title.into(),
            body: body.into(),
            mono_body: false,
            input: Some(input),
            primary: primary.into(),
            cancel: Some("Cancel".into()),
            danger: false,
            on_ok: Rc::new(move |text, w, cx| on_ok(text.unwrap_or_default(), w, cx)),
        }
    }

    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    #[allow(dead_code)]
    pub fn mono(mut self) -> Self {
        self.mono_body = true;
        self
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Error,
}

#[derive(Clone)]
struct Notice {
    kind: ToastKind,
    title: SharedString,
    body: SharedString,
    at: chrono::DateTime<Local>,
}

struct Toast {
    id: usize,
    kind: ToastKind,
    title: SharedString,
    body: SharedString,
}

struct Win {
    id: usize,
    kind: AppKind,
    title: SharedString,
    view: AnyView,
    focus: FocusHandle,
    bounds: Bounds<Pixels>,
    restore: Option<Bounds<Pixels>>,
    minimized: bool,
    maximized: bool,
    /// A move, open, close or minimize on its way.
    anim: Option<Anim>,
}

#[derive(Clone, Copy)]
enum SnapDir {
    Left,
    Right,
    Up,
    Down,
}

/// What happens when a window's animation ends.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AnimEnd {
    Nothing,
    Close,
    Minimize,
}

/// A window gliding from one place, size and opacity to another, like
/// Windows 11 does when windows open, close, minimize, maximize and snap.
#[derive(Clone, Copy)]
struct Anim {
    from: Bounds<Pixels>,
    to: Bounds<Pixels>,
    from_alpha: f32,
    to_alpha: f32,
    start: Instant,
    dur: Duration,
    end: AnimEnd,
}

impl Anim {
    fn new(from: Bounds<Pixels>, to: Bounds<Pixels>, ms: u64) -> Anim {
        Anim {
            from,
            to,
            from_alpha: 1.,
            to_alpha: 1.,
            start: Instant::now(),
            dur: Duration::from_millis(ms),
            end: AnimEnd::Nothing,
        }
    }

    fn fade(mut self, from: f32, to: f32) -> Anim {
        self.from_alpha = from;
        self.to_alpha = to;
        self
    }

    fn then(mut self, end: AnimEnd) -> Anim {
        self.end = end;
        self
    }

    fn progress(&self) -> f32 {
        (self.start.elapsed().as_secs_f32() / self.dur.as_secs_f32()).clamp(0., 1.)
    }

    fn done(&self) -> bool {
        self.progress() >= 1.
    }

    /// Where the window is drawn now, and how opaque.
    fn now(&self) -> (Bounds<Pixels>, f32) {
        // Ease out, like Windows' decelerate curve.
        let t = 1. - (1. - self.progress()).powi(3);
        let l = |a: Pixels, b: Pixels| a + (b - a) * t;
        let b = Bounds::new(
            point(
                l(self.from.origin.x, self.to.origin.x),
                l(self.from.origin.y, self.to.origin.y),
            ),
            size(
                l(self.from.size.width, self.to.size.width),
                l(self.from.size.height, self.to.size.height),
            ),
        );
        (b, self.from_alpha + (self.to_alpha - self.from_alpha) * t)
    }
}

/// The rectangle between two corners, whichever way it was dragged.
fn band_rect(a: Point<Pixels>, b: Point<Pixels>) -> Bounds<Pixels> {
    let (x0, x1) = if a.x < b.x { (a.x, b.x) } else { (b.x, a.x) };
    let (y0, y1) = if a.y < b.y { (a.y, b.y) } else { (b.y, a.y) };
    Bounds::new(point(x0, y0), size(x1 - x0, y1 - y0))
}

/// `b` shrunk around its centre by `f` (0.95 is 95%).
fn scaled(b: Bounds<Pixels>, f: f32) -> Bounds<Pixels> {
    let sz = size(b.size.width * f, b.size.height * f);
    Bounds::new(
        point(
            b.origin.x + (b.size.width - sz.width) / 2.,
            b.origin.y + (b.size.height - sz.height) / 2.,
        ),
        sz,
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Edge {
    N,
    S,
    E,
    W,
    NE,
    NW,
    SE,
    SW,
}

#[derive(Clone, Copy)]
enum Drag {
    Move {
        id: usize,
        grab: Point<Pixels>,
    },
    Resize {
        id: usize,
        edge: Edge,
        start: Point<Pixels>,
        bounds: Bounds<Pixels>,
    },
    /// A selection rectangle drawn on the bare desktop.
    Band {
        start: Point<Pixels>,
        end: Point<Pixels>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Flyout {
    None,
    Start,
    Quick,
    Calendar,
    Power,
    Clipboard,
}

pub enum DesktopEvent {
    SignOut,
}

impl EventEmitter<DesktopEvent> for Desktop {}

pub struct Desktop {
    pub server: Server,
    pub monitor: Entity<Monitor>,
    windows: Vec<Win>,
    next_id: usize,
    drag: Option<Drag>,
    snap: Option<Bounds<Pixels>>,
    viewport: Size<Pixels>,
    flyout: Flyout,
    /// Counts openings, so each opening of Start, a flyout or a menu
    /// plays its animation again.
    opened: usize,
    /// Start shows "All apps" instead of Pinned.
    start_all: bool,
    /// Months forward (or back) from this one in the calendar flyout.
    cal_offset: i32,
    start_search: Entity<TextInput>,
    menu: Option<Menu>,
    dialog: Option<Dialog>,
    toasts: Vec<Toast>,
    uac: Option<uac::Uac>,
    pub tools: fenestra_core::extras::ToolCache,
    bin_full: bool,
    /// What's in ~/Desktop on the server, shown as desktop icons.
    desk_files: Vec<fenestra_core::Entry>,
    /// Notifications shown so far, newest first, for the notification center.
    notices: Vec<Notice>,
    unseen: usize,
    /// Text copied lately, newest first, kept in memory only (Win+V).
    clips: Vec<String>,
    last_clip: Option<String>,
    /// What had the keyboard before clipboard history opened.
    clip_return: Option<FocusHandle>,
    /// Alt+Tab: the window picked so far, as a place in most-recent order.
    switcher: Option<usize>,
    /// The window whose snap layouts are showing, and whether the pointer is
    /// on its maximize button and on the layouts.
    snap_menu: Option<(usize, bool, bool)>,
    /// After a window snaps to one side: the space left over, offered to
    /// the other windows, like Windows 11's Snap Assist.
    snap_assist: Option<(usize, Bounds<Pixels>)>,
    /// Windows that Show desktop minimized, to bring back on a second press.
    shown_desktop: Vec<usize>,
    /// The assistant's panel, once opened, and whether it shows.
    assistant: Option<Entity<Assistant>>,
    assistant_open: bool,
    selected_icon: Option<usize>,
    /// Icons caught by the selection rectangle.
    band_icons: Vec<usize>,
    /// Where each desktop icon was last drawn, for the selection rectangle.
    icon_bounds: Rc<std::cell::RefCell<Vec<Bounds<Pixels>>>>,
    pub recent: Vec<String>,
    focus: FocusHandle,
    _subs: Vec<gpui::Subscription>,
    _tasks: Vec<Task<()>>,
}

const DESKTOP_ICONS: [(&str, &str); 5] = [
    ("This Server", "server"),
    ("Recycle Bin", "recycle-empty"),
    ("Home", "home"),
    ("Terminal", "terminal"),
    ("Settings", "settings"),
];

impl Desktop {
    pub fn new(server: Server, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let monitor = cx.new(|cx| Monitor::new(server.clone(), cx));
        let start_search =
            cx.new(|cx| TextInput::new(cx).placeholder("Search for apps, folders and commands"));
        let subs = vec![
            cx.observe(&monitor, |_, _, cx| cx.notify()),
            cx.observe(&crate::updater::model(cx), |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &start_search,
                window,
                |this, input, ev, window, cx| match ev {
                    InputEvent::Changed => cx.notify(),
                    InputEvent::Submit => {
                        let q = input.read(cx).text().to_string();
                        if let Some(first) = this.start_results(&q).into_iter().next() {
                            this.flyout = Flyout::None;
                            this.open(first.1, window, cx);
                        }
                    }
                    // Esc in Start's search box closes Start, as in Windows.
                    InputEvent::Blur => {
                        if matches!(this.flyout, Flyout::Start | Flyout::Power) {
                            this.flyout = Flyout::None;
                            this.focus.focus(window);
                            cx.notify();
                        }
                    }
                    _ => {}
                },
            ),
        ];
        window.set_window_title(&format!(
            "Fenestra — {}@{}",
            server.info.user, server.info.hostname
        ));
        let focus = cx.focus_handle();
        focus.focus(window);
        // Keep the desktop's own icons current: the bin and ~/Desktop.
        let poll = cx.spawn(async move |this, cx| loop {
            let ok = this
                .update(cx, |d, cx| {
                    if d.drag.is_none() {
                        d.refresh_bin(cx);
                        d.load_desktop(cx);
                    }
                })
                .is_ok();
            if !ok {
                break;
            }
            cx.background_executor()
                .timer(Duration::from_secs(15))
                .await;
        });
        // Clipboard history: notice new text on the clipboard once a second.
        let clip_watch = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let ok = this
                .update(cx, |d, cx| {
                    if !cx.global::<AppSettings>().clipboard_history {
                        return;
                    }
                    if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                        d.note_clip(text, cx);
                    }
                })
                .is_ok();
            if !ok {
                break;
            }
        });
        Self {
            server,
            monitor,
            windows: Vec::new(),
            next_id: 1,
            drag: None,
            snap: None,
            viewport: window.viewport_size(),
            flyout: Flyout::None,
            opened: 0,
            start_all: false,
            cal_offset: 0,
            start_search,
            menu: None,
            dialog: None,
            toasts: Vec::new(),
            uac: None,
            tools: Default::default(),
            bin_full: false,
            desk_files: Vec::new(),
            notices: Vec::new(),
            unseen: 0,
            clips: Vec::new(),
            last_clip: None,
            clip_return: None,
            switcher: None,
            snap_menu: None,
            snap_assist: None,
            shown_desktop: Vec::new(),
            assistant: None,
            assistant_open: false,
            selected_icon: None,
            band_icons: Vec::new(),
            icon_bounds: Default::default(),
            recent: Vec::new(),
            focus,
            _subs: subs,
            _tasks: vec![poll, clip_watch],
        }
    }

    /// The blurred wallpaper under a panel at `origin`, for a frosted look.
    /// Put it first inside a `relative().overflow_hidden()` panel and lay the
    /// panel's tint over it.
    /// `left` is the panel's left edge and `bottom` its gap above the screen's
    /// bottom edge.
    fn frost(&self, left: Pixels, bottom: Pixels, tint: gpui::Rgba, cx: &App) -> impl IntoElement {
        let wallpaper = cx.global::<AppSettings>().wallpaper.clone();
        let on = cx.global::<AppSettings>().transparency;
        div()
            .absolute()
            .left(-left)
            .bottom(-bottom)
            .w(self.viewport.width)
            .h(self.viewport.height)
            .when(on, |d| {
                d.child(
                    gpui::img(crate::assets::image(&format!("blur:{wallpaper}")))
                        .size_full()
                        .object_fit(gpui::ObjectFit::Cover),
                )
                // The tint goes over the blur, like Windows' acrylic.
                .child(div().absolute().top_0().left_0().size_full().bg(tint))
            })
    }

    fn note_clip(&mut self, text: String, cx: &mut Context<Self>) {
        if self.last_clip.as_deref() == Some(text.as_str()) {
            return;
        }
        self.last_clip = Some(text.clone());
        if text.trim().is_empty() || text.len() > 100_000 {
            return;
        }
        self.clips.retain(|c| c != &text);
        self.clips.insert(0, text);
        self.clips.truncate(25);
        if self.flyout == Flyout::Clipboard {
            cx.notify();
        }
    }

    fn show_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.flyout == Flyout::Clipboard {
            self.close_clipboard(window, cx);
            return;
        }
        if cx.global::<AppSettings>().clipboard_history {
            if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                self.note_clip(text, cx);
            }
        }
        self.clip_return = window.focused(cx);
        self.toggle_flyout(Flyout::Clipboard, window, cx);
        self.focus.focus(window);
    }

    fn close_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flyout = Flyout::None;
        if let Some(f) = self.clip_return.take() {
            f.focus(window);
        }
        cx.notify();
    }

    /// Puts an item back on the clipboard and pastes it where the keyboard was.
    fn paste_clip(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.clips.get(i).cloned() else {
            return;
        };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
        self.last_clip = Some(text.clone());
        self.clips.remove(i);
        self.clips.insert(0, text);
        let had_focus = self.clip_return.is_some();
        self.close_clipboard(window, cx);
        if had_focus {
            cx.defer_in(window, |_, window, cx| {
                window.dispatch_action(Box::new(crate::text_input::Paste), cx);
            });
        }
    }

    fn render_clipboard(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let hover = t.hover;
        let mut list = div()
            .id("clip-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(8.))
            .flex()
            .flex_col()
            .gap(px(6.));
        let on = cx.global::<AppSettings>().clipboard_history;
        if !on {
            list = list.child(
                div()
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .items_start()
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Clipboard history is off"),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(t.text_muted)
                            .child("Turn it on to keep the last 25 things you copy, here and in other apps on this computer, while Fenestra is open. Nothing is saved to disk or sent to the server."),
                    )
                    .child(
                        ui::accent_button("clip-on", "Turn on", t).on_click(cx.listener(
                            |this, _, _, cx| {
                                crate::app::update_settings(cx, |s| s.clipboard_history = true);
                                if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                                    this.last_clip = None;
                                    this.note_clip(text, cx);
                                }
                                cx.notify();
                            },
                        )),
                    ),
            );
        } else if self.clips.is_empty() {
            list =
                list.child(
                    div()
                        .p(px(16.))
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child("Nothing here yet"),
                        )
                        .child(div().text_size(px(12.)).text_color(t.text_muted).child(
                            "Text you copy shows up here, so you can paste it again later.",
                        )),
                );
        }
        for (i, c) in self.clips.iter().enumerate() {
            let shown: String = {
                let mut lines = c.lines().filter(|l| !l.trim().is_empty());
                let mut out = lines.next().unwrap_or("").trim().to_string();
                if let Some(second) = lines.next() {
                    out.push('\n');
                    out.push_str(second.trim());
                }
                if out.chars().count() > 160 {
                    out = out.chars().take(160).collect::<String>() + "…";
                }
                out
            };
            list = list.child(
                div()
                    .id(("clip", i))
                    .p(px(12.))
                    .flex()
                    .gap(px(8.))
                    .items_start()
                    .rounded(px(6.))
                    .bg(t.card)
                    .border_1()
                    .border_color(t.card_border)
                    .hover(move |s| s.bg(hover))
                    .cursor_pointer()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(13.))
                            .max_h(px(44.))
                            .overflow_hidden()
                            .child(shown),
                    )
                    .child(
                        div()
                            .id(("clip-del", i))
                            .size(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .hover(move |s| s.bg(hover))
                            .child(glyph("delete", 13., t.text_muted))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if i < this.clips.len() {
                                    this.clips.remove(i);
                                }
                                cx.notify();
                            })),
                    )
                    .on_click(cx.listener(move |this, _, w, cx| this.paste_clip(i, w, cx))),
            );
        }
        div()
            .id("clipboard")
            .absolute()
            .right(px(12.))
            .bottom(px(TASKBAR + 12.))
            .w(px(360.))
            .h(px(460.))
            .flex()
            .flex_col()
            .rounded(px(8.))
            .overflow_hidden()
            .bg(t.flyout)
            .border_1()
            .border_color(t.stroke_strong)
            .shadow(shadow(t, 16., 40.))
            .occlude()
            .child(self.frost(
                self.viewport.width - px(372.),
                px(TASKBAR + 12.),
                t.flyout,
                cx,
            ))
            .child(
                div()
                    .relative()
                    .px(px(16.))
                    .pt(px(14.))
                    .pb(px(6.))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(14.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Clipboard"),
                    )
                    .when(on, |d| {
                        d.child(
                            ui::tool_button("clip-off", "close", "Turn off", t, true).on_click(
                                cx.listener(|this, _, _, cx| {
                                    crate::app::update_settings(cx, |s| {
                                        s.clipboard_history = false
                                    });
                                    this.clips.clear();
                                    cx.notify();
                                }),
                            ),
                        )
                    })
                    .when(!self.clips.is_empty(), |d| {
                        d.child(
                            ui::tool_button("clip-clear", "delete", "Clear all", t, true).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.clips.clear();
                                    cx.notify();
                                }),
                            ),
                        )
                    }),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(list),
            )
            .child(
                div()
                    .relative()
                    .px(px(16.))
                    .py(px(10.))
                    .text_size(px(11.))
                    .text_color(t.text_muted)
                    .child("Kept only while Fenestra is open. Pick one to paste it."),
            )
    }

    /// Checks whether the Recycle Bin has anything in it, for its icon.
    pub fn refresh_bin(&mut self, cx: &mut Context<Self>) {
        let server = self.server.clone();
        let fut = ui::io(cx, async move { server.trash_has_items().await });
        cx.spawn(async move |this, cx| {
            if let Ok(full) = fut.await {
                let _ = this.update(cx, |d, cx| {
                    if d.bin_full != full {
                        d.bin_full = full;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    /// Where windows go: the screen above the taskbar, left of the
    /// assistant's panel when it is open.
    fn area(&self) -> Bounds<Pixels> {
        let panel = if self.assistant_open {
            px(crate::assistant::WIDTH)
        } else {
            px(0.)
        };
        Bounds::new(
            point(px(0.), px(0.)),
            size(
                self.viewport.width - panel,
                self.viewport.height - px(TASKBAR),
            ),
        )
    }

    /// An app context for the desktop's own admin actions.
    fn app_ctx_plain(&self, desktop: WeakEntity<Desktop>) -> AppCtx {
        AppCtx {
            desktop,
            server: self.server.clone(),
            monitor: self.monitor.clone(),
            tools: self.tools.clone(),
            win_id: 0,
        }
    }

    fn app_ctx(&self, id: usize, cx: &mut Context<Self>) -> AppCtx {
        AppCtx {
            desktop: cx.entity().downgrade(),
            server: self.server.clone(),
            monitor: self.monitor.clone(),
            tools: self.tools.clone(),
            win_id: id,
        }
    }

    pub fn open(&mut self, launch: Launch, window: &mut Window, cx: &mut Context<Self>) {
        let kind = launch.kind();
        self.flyout = Flyout::None;
        self.menu = None;
        if kind.single_instance() {
            if let Some(w) = self.windows.iter().find(|w| w.kind == kind) {
                let id = w.id;
                self.activate(id, window, cx);
                return;
            }
        }
        let id = self.next_id;
        self.next_id += 1;
        let app = self.app_ctx(id, cx);
        let (view, focus, title): (AnyView, FocusHandle, SharedString) = match launch {
            Launch::Explorer(path) => {
                let e = cx.new(|cx| explorer::Explorer::new(app, path, window, cx));
                let f = e.focus_handle(cx);
                (e.into(), f, "File Explorer".into())
            }
            Launch::Terminal { dir, command } => {
                let e = cx.new(|cx| terminal::TerminalApp::new(app, dir, command, window, cx));
                let f = e.focus_handle(cx);
                (
                    e.into(),
                    f,
                    format!("{}@{}", self.server.info.user, self.server.info.hostname).into(),
                )
            }
            Launch::TaskManager(page) => {
                let e = cx.new(|cx| taskmgr::TaskManager::new(app, page, window, cx));
                let f = e.focus_handle(cx);
                (e.into(), f, "Task Manager".into())
            }
            Launch::Settings(page) => {
                let e = cx.new(|cx| settings::SettingsApp::new(app, page, window, cx));
                let f = e.focus_handle(cx);
                (e.into(), f, "Settings".into())
            }
            Launch::Notepad(path) => {
                let e = cx.new(|cx| notepad::Notepad::new(app, path, None, window, cx));
                let f = e.focus_handle(cx);
                (e.into(), f, "Untitled".into())
            }
            Launch::NotepadText { title, text } => {
                let e = cx.new(|cx| {
                    notepad::Notepad::new(app, None, Some((title.clone(), text)), window, cx)
                });
                let f = e.focus_handle(cx);
                (e.into(), f, title.into())
            }
            Launch::Photos(path) => {
                let e = cx.new(|cx| photos::Photos::new(app, path, window, cx));
                let f = e.focus_handle(cx);
                (e.into(), f, "Photos".into())
            }
            Launch::Properties(path) => {
                let e = cx.new(|cx| properties::Properties::new(app, path, window, cx));
                let f = e.focus_handle(cx);
                (e.into(), f, "Properties".into())
            }
            Launch::Store => {
                let e = cx.new(|cx| store::Store::new(app, window, cx));
                let f = e.focus_handle(cx);
                (e.into(), f, "Store".into())
            }
            Launch::Claude => {
                let e = cx.new(|cx| claude::ClaudeApp::new(app, window, cx));
                let f = e.focus_handle(cx);
                (e.into(), f, "Claude".into())
            }
            Launch::Exe(path) => {
                let title = fenestra_core::paths::file_name(&path).to_string();
                let e = cx.new(|cx| crate::apps::exe::ExeApp::new(app, path, window, cx));
                let f = e.focus_handle(cx);
                (e.into(), f, title.into())
            }
            Launch::WebApps => {
                let e = cx.new(|cx| crate::apps::web::WebApps::new(app, window, cx));
                let f = e.focus_handle(cx);
                (e.into(), f, "Web apps".into())
            }
            Launch::Web(target) => {
                let title = target.name.clone();
                let e = cx.new(|cx| crate::apps::web::Browser::new(app, target, window, cx));
                let f = e.focus_handle(cx);
                (e.into(), f, title.into())
            }
            Launch::Events(source) => {
                let e = cx.new(|cx| crate::apps::events::EventViewer::new(app, source, window, cx));
                let f = e.focus_handle(cx);
                (e.into(), f, "Event Viewer".into())
            }
            Launch::Scheduler => {
                let e = cx.new(|cx| crate::apps::scheduler::Scheduler::new(app, window, cx));
                let f = e.focus_handle(cx);
                (e.into(), f, "Task Scheduler".into())
            }
            Launch::Containers => {
                let e = cx.new(|cx| crate::apps::containers::Containers::new(app, window, cx));
                let f = e.focus_handle(cx);
                (e.into(), f, "Containers".into())
            }
            Launch::Cleanup => {
                let e = cx.new(|cx| crate::apps::cleanup::Cleanup::new(app, window, cx));
                let f = e.focus_handle(cx);
                (e.into(), f, "Disk Cleanup".into())
            }
        };
        let area = self.area();
        let mut sz = kind.default_size();
        sz.width = sz.width.min(area.size.width - px(40.));
        sz.height = sz.height.min(area.size.height - px(40.));
        let cascade = px(((self.windows.len() % 6) * 28) as f32);
        let origin = point(
            ((area.size.width - sz.width) / 2. + cascade - px(70.)).max(px(0.)),
            ((area.size.height - sz.height) / 2. + cascade - px(40.)).max(px(0.)),
        );
        let bounds = Bounds::new(origin, sz);
        self.windows.push(Win {
            id,
            kind,
            title,
            view,
            focus: focus.clone(),
            bounds,
            restore: None,
            minimized: false,
            maximized: false,
            anim: Some(Anim::new(scaled(bounds, 0.92), bounds, 220).fade(0., 1.)),
        });
        focus.focus(window);
        cx.notify();
    }

    fn fit(&mut self, id: usize, inside: Size<Pixels>, cx: &mut Context<Self>) {
        let area = self.area();
        if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
            if w.maximized || w.minimized {
                return;
            }
            let width = inside.width.max(px(360.)).min(area.size.width);
            let height = (inside.height + px(TITLEBAR))
                .max(px(240.))
                .min(area.size.height);
            let mut b = w.bounds;
            // Keep it centred where it was.
            b.origin.x += (b.size.width - width) / 2.;
            b.origin.y += (b.size.height - height) / 2.;
            b.origin.x = b.origin.x.max(px(0.)).min(area.size.width - width);
            b.origin.y = b.origin.y.max(px(0.)).min(area.size.height - height);
            b.size = size(width, height);
            w.bounds = b;
            cx.notify();
        }
    }

    pub fn set_title(&mut self, id: usize, title: SharedString, cx: &mut Context<Self>) {
        if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
            w.title = title;
            cx.notify();
        }
    }

    pub fn close(&mut self, id: usize, cx: &mut Context<Self>) {
        if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
            if w.minimized {
                self.windows.retain(|w| w.id != id);
            } else {
                let from = w.anim.map(|a| a.now().0).unwrap_or(w.bounds);
                w.anim = Some(
                    Anim::new(from, scaled(w.bounds, 0.94), 140)
                        .fade(1., 0.)
                        .then(AnimEnd::Close),
                );
            }
        }
        cx.notify();
    }

    /// Whether a window is on its way out (closing or minimizing).
    fn leaving(w: &Win) -> bool {
        matches!(w.anim, Some(a) if a.end != AnimEnd::Nothing)
    }

    /// Where a kind's button sits on the taskbar, for minimize and restore.
    fn taskbar_slot(&self, kind: AppKind) -> Bounds<Pixels> {
        let mut kinds: Vec<AppKind> = AppKind::PINNED.to_vec();
        for w in &self.windows {
            if !kinds.contains(&w.kind) {
                kinds.push(w.kind);
            }
        }
        let i = kinds.iter().position(|k| *k == kind).unwrap_or(0) + 3;
        let n = kinds.len() + 3;
        let total = px(n as f32 * 44. - 4.);
        let x = (self.viewport.width - total) / 2. + px(i as f32 * 44.);
        Bounds::new(
            point(x, self.viewport.height - px(TASKBAR - 4.)),
            size(px(40.), px(40.)),
        )
    }

    /// A window's bounds shrunk toward its taskbar button.
    fn toward_taskbar(&self, w: &Win) -> Bounds<Pixels> {
        let slot = self.taskbar_slot(w.kind);
        let sz = size(w.bounds.size.width * 0.5, w.bounds.size.height * 0.5);
        Bounds::new(
            point(
                slot.origin.x + px(20.) - sz.width / 2.,
                self.viewport.height - px(TASKBAR) - sz.height * 0.6,
            ),
            sz,
        )
    }

    /// Glides a window to new bounds.
    fn glide(w: &mut Win, to: Bounds<Pixels>) {
        let from = w.anim.map(|a| a.now().0).unwrap_or(w.bounds);
        w.bounds = to;
        if from != to {
            w.anim = Some(Anim::new(from, to, 200));
        }
    }

    fn active_id(&self) -> Option<usize> {
        self.windows
            .iter()
            .rev()
            .find(|w| !w.minimized && !Self::leaving(w))
            .map(|w| w.id)
    }

    fn activate(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.windows.iter().position(|w| w.id == id) {
            let from = self.toward_taskbar(&self.windows[i]);
            let mut w = self.windows.remove(i);
            if w.minimized || matches!(w.anim, Some(a) if a.end == AnimEnd::Minimize) {
                let start = w.anim.map(|a| a.now().0).unwrap_or(from);
                let alpha = w.anim.map(|a| a.now().1).unwrap_or(0.);
                w.anim = Some(Anim::new(start, w.bounds, 220).fade(alpha, 1.));
            }
            w.minimized = false;
            w.focus.focus(window);
            self.windows.push(w);
            cx.notify();
        }
    }

    fn minimize(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let target = self
            .windows
            .iter()
            .find(|w| w.id == id)
            .map(|w| self.toward_taskbar(w));
        if let (Some(w), Some(to)) = (self.windows.iter_mut().find(|w| w.id == id), target) {
            if !w.minimized {
                let from = w.anim.map(|a| a.now().0).unwrap_or(w.bounds);
                w.anim = Some(
                    Anim::new(from, to, 200)
                        .fade(1., 0.)
                        .then(AnimEnd::Minimize),
                );
            }
        }
        if let Some(next) = self.active_id() {
            if let Some(w) = self.windows.iter().find(|w| w.id == next) {
                w.focus.focus(window);
            }
        } else {
            self.focus.focus(window);
        }
        cx.notify();
    }

    fn toggle_maximize(&mut self, id: usize, cx: &mut Context<Self>) {
        let area = self.area();
        if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
            if w.maximized {
                w.maximized = false;
                if let Some(r) = w.restore.take() {
                    Self::glide(w, r);
                }
            } else {
                w.restore = Some(w.bounds);
                w.maximized = true;
                Self::glide(w, area);
            }
            cx.notify();
        }
    }

    pub fn toast(
        &mut self,
        kind: ToastKind,
        title: SharedString,
        body: SharedString,
        cx: &mut Context<Self>,
    ) {
        let id = self.next_id;
        self.next_id += 1;
        self.notices.insert(
            0,
            Notice {
                kind,
                title: title.clone(),
                body: body.clone(),
                at: Local::now(),
            },
        );
        self.notices.truncate(30);
        if self.flyout != Flyout::Calendar {
            self.unseen += 1;
        }
        self.toasts.push(Toast {
            id,
            kind,
            title,
            body,
        });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(6)).await;
            let _ = this.update(cx, |d, cx| {
                d.toasts.retain(|t| t.id != id);
                cx.notify();
            });
        });
        self._tasks.push(task);
        if self._tasks.len() > 32 {
            self._tasks.drain(1..17);
        }
        cx.notify();
    }

    pub fn show_menu(&mut self, pos: Point<Pixels>, items: Vec<MenuItem>, cx: &mut Context<Self>) {
        self.flyout = Flyout::None;
        self.opened += 1;
        self.menu = Some(Menu { pos, items });
        cx.notify();
    }

    pub fn show_dialog(&mut self, dialog: Dialog, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        if let Some(input) = &dialog.input {
            input.update(cx, |i, cx| i.select_all_text(cx));
            input.focus_handle(cx).focus(window);
            let sub = cx.subscribe_in(input, window, |this, _, ev, window, cx| {
                if let InputEvent::Submit = ev {
                    this.dialog_ok(window, cx);
                }
            });
            self._subs.push(sub);
        }
        self.dialog = Some(dialog);
        cx.notify();
    }

    fn dialog_ok(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(d) = self.dialog.take() {
            let text = d.input.as_ref().map(|i| i.read(cx).text().to_string());
            (d.on_ok)(text, window, cx);
            cx.notify();
        }
    }

    // ----- dragging windows -----

    fn begin_move(
        &mut self,
        id: usize,
        e: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate(id, window, cx);
        if e.click_count == 2 {
            self.toggle_maximize(id, cx);
            return;
        }
        if let Some(w) = self.windows.iter().find(|w| w.id == id) {
            self.drag = Some(Drag::Move {
                id,
                grab: e.position - w.bounds.origin,
            });
        }
    }

    fn begin_resize(
        &mut self,
        id: usize,
        edge: Edge,
        e: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate(id, window, cx);
        if let Some(w) = self.windows.iter().find(|w| w.id == id) {
            if !w.maximized {
                self.drag = Some(Drag::Resize {
                    id,
                    edge,
                    start: e.position,
                    bounds: w.bounds,
                });
            }
        }
    }

    fn drag_to(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = self.drag else { return };
        let area = self.area();
        match drag {
            Drag::Band { start, .. } => {
                self.drag = Some(Drag::Band { start, end: pos });
                let r = band_rect(start, pos);
                self.band_icons = self
                    .icon_bounds
                    .borrow()
                    .iter()
                    .enumerate()
                    .filter(|(_, b)| b.intersects(&r))
                    .map(|(i, _)| i)
                    .collect();
                self.selected_icon = self.band_icons.first().copied();
            }
            Drag::Move { id, mut grab } => {
                let Some(w) = self.windows.iter_mut().find(|w| w.id == id) else {
                    return;
                };
                if w.maximized {
                    // Pull a maximized window back to its normal size under the mouse.
                    let r = w.restore.take().unwrap_or(w.bounds);
                    let ratio = (grab.x / w.bounds.size.width).clamp(0.0, 1.0);
                    w.maximized = false;
                    w.bounds = r;
                    grab = point(r.size.width * ratio, grab.y);
                    self.drag = Some(Drag::Move { id, grab });
                }
                let mut o = pos - grab;
                o.y = o.y.max(px(0.)).min(area.size.height - px(TITLEBAR));
                o.x =
                    o.x.max(-w.bounds.size.width + px(80.))
                        .min(area.size.width - px(80.));
                w.bounds.origin = o;
                self.snap = snap_target(pos, area);
            }
            Drag::Resize {
                id,
                edge,
                start,
                bounds,
            } => {
                let Some(w) = self.windows.iter_mut().find(|w| w.id == id) else {
                    return;
                };
                let d = pos - start;
                let min = size(px(360.), px(240.));
                let mut b = bounds;
                if matches!(edge, Edge::E | Edge::NE | Edge::SE) {
                    b.size.width = (bounds.size.width + d.x).max(min.width);
                }
                if matches!(edge, Edge::S | Edge::SE | Edge::SW) {
                    b.size.height = (bounds.size.height + d.y).max(min.height);
                }
                if matches!(edge, Edge::W | Edge::NW | Edge::SW) {
                    let wdt = (bounds.size.width - d.x).max(min.width);
                    b.origin.x = bounds.origin.x + bounds.size.width - wdt;
                    b.size.width = wdt;
                }
                if matches!(edge, Edge::N | Edge::NE | Edge::NW) {
                    let h = (bounds.size.height - d.y).max(min.height);
                    b.origin.y = (bounds.origin.y + bounds.size.height - h).max(px(0.));
                    b.size.height = bounds.origin.y + bounds.size.height - b.origin.y;
                }
                w.bounds = b;
            }
        }
        cx.notify();
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        if let (Some(Drag::Move { id, .. }), Some(snap)) = (self.drag, self.snap) {
            let area = self.area();
            if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
                w.restore = Some(w.bounds);
                if snap == area {
                    w.maximized = true;
                }
                Self::glide(w, snap);
            }
            self.offer_snap_assist(id, snap);
        }
        self.drag = None;
        self.snap = None;
        cx.notify();
    }

    // ----- taskbar and Start -----

    /// Right-click on a taskbar button: open another window, or close
    /// the app's windows, like Windows 11's jump list.
    fn jump_list(&mut self, kind: AppKind, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        let open: Vec<usize> = self
            .windows
            .iter()
            .filter(|w| w.kind == kind && !Self::leaving(w))
            .map(|w| w.id)
            .collect();
        let m = me.clone();
        let mut items = vec![MenuItem::new(
            kind.name(),
            kind.icon(),
            move |window, cx| {
                let _ = m.update(cx, |d, cx| d.open(Launch::of(kind), window, cx));
            },
        )];
        if !open.is_empty() {
            items.push(MenuItem::separator());
            let label = if open.len() == 1 {
                "Close window".to_string()
            } else {
                format!("Close all {} windows", open.len())
            };
            items.push(MenuItem::new(label, "close", move |_, cx| {
                let _ = me.update(cx, |d, cx| {
                    for id in &open {
                        d.close(*id, cx);
                    }
                });
            }));
        }
        // Above the taskbar, as Windows shows it.
        let height = items.len() as f32 * 34. + 20.;
        let at = point(
            pos.x - px(20.),
            self.viewport.height - px(TASKBAR) - px(height) - px(4.),
        );
        self.show_menu(at, items, cx);
    }

    /// Right-click on a title bar: Windows' own window menu.
    fn system_menu(&mut self, id: usize, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(w) = self.windows.iter().find(|w| w.id == id) else {
            return;
        };
        let maximized = w.maximized;
        let me = cx.entity().downgrade();
        let (m1, m2, m3, m4) = (me.clone(), me.clone(), me.clone(), me);
        let items = vec![
            MenuItem::new("Restore", "restore", move |_, cx| {
                let _ = m1.update(cx, |d, cx| d.toggle_maximize(id, cx));
            })
            .enabled(maximized),
            MenuItem::new("Minimize", "minimize", move |window, cx| {
                let _ = m2.update(cx, |d, cx| d.minimize(id, window, cx));
            }),
            MenuItem::new("Maximize", "maximize", move |_, cx| {
                let _ = m3.update(cx, |d, cx| d.toggle_maximize(id, cx));
            })
            .enabled(!maximized),
            MenuItem::separator(),
            MenuItem::new("Close", "close", move |_, cx| {
                let _ = m4.update(cx, |d, cx| d.close(id, cx));
            })
            .shortcut("Alt+F4"),
        ];
        self.show_menu(pos, items, cx);
    }

    fn taskbar_click(&mut self, kind: AppKind, window: &mut Window, cx: &mut Context<Self>) {
        self.flyout = Flyout::None;
        let ids: Vec<usize> = self
            .windows
            .iter()
            .filter(|w| w.kind == kind)
            .map(|w| w.id)
            .collect();
        match ids.as_slice() {
            [] => self.open(Launch::of(kind), window, cx),
            _ => {
                let active = self.active_id();
                let top = *ids.last().unwrap();
                if active == Some(top) {
                    self.minimize(top, window, cx);
                } else {
                    // Bring every window of the app up, newest last.
                    for id in ids {
                        self.activate(id, window, cx);
                    }
                }
            }
        }
    }

    fn toggle_flyout(&mut self, f: Flyout, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.flyout = if self.flyout == f { Flyout::None } else { f };
        self.opened += 1;
        self.start_all = false;
        self.cal_offset = 0;
        if self.flyout == Flyout::Calendar {
            self.unseen = 0;
        }
        if self.flyout == Flyout::Start {
            self.start_search.update(cx, |i, cx| i.set_text("", cx));
            self.start_search.focus_handle(cx).focus(window);
        }
        cx.notify();
    }

    fn start_results(&self, q: &str) -> Vec<(SharedString, Launch, &'static str)> {
        let q = q.trim();
        if q.is_empty() {
            return Vec::new();
        }
        let lower = q.to_lowercase();
        // Apps whose name matches come before apps found by another word.
        let kinds = || AppKind::PINNED.iter().chain(AppKind::MORE.iter());
        let by_name = |k: &&AppKind| {
            let name = k.name().to_lowercase();
            name.contains(&lower) || lower.contains(&name)
        };
        let mut out: Vec<(SharedString, Launch, &'static str)> = kinds()
            .filter(by_name)
            .chain(kinds().filter(|k| !by_name(k) && alias_match(**k, &lower)))
            .map(|k| (k.name().into(), Launch::of(*k), k.icon()))
            .collect();
        if q.starts_with('/') || q.starts_with('~') {
            let path = if let Some(rest) = q.strip_prefix('~') {
                format!("{}{}", self.server.home, rest)
            } else {
                q.to_string()
            };
            out.push((
                format!("Open {path}").into(),
                Launch::Explorer(Some(path)),
                "explorer",
            ));
        }
        out.push((
            format!("Run \"{q}\" in Terminal").into(),
            Launch::Terminal {
                dir: None,
                command: Some(q.to_string()),
            },
            "run",
        ));
        out
    }

    fn sign_out(&mut self, cx: &mut Context<Self>) {
        cx.emit(DesktopEvent::SignOut);
    }

    fn power(&mut self, what: fenestra_core::Power, window: &mut Window, cx: &mut Context<Self>) {
        let verb = match what {
            fenestra_core::Power::Restart => "Restart",
            fenestra_core::Power::ShutDown => "Shut down",
        };
        let host = self.server.info.hostname.clone();
        let server = self.server.clone();
        let this = cx.entity().downgrade();
        let dialog = Dialog::confirm(
            format!("{verb} {host}?"),
            match what {
                fenestra_core::Power::Restart => "The server restarts now. Everything running on it stops for a minute or two, and Fenestra signs you out.",
                fenestra_core::Power::ShutDown => "The server turns off now. Websites and apps on it stop, and you'll need your hosting panel to turn it back on.",
            },
            verb,
            move |_, cx| {
                let s = server.clone();
                let this = this.clone();
                let Some(ctx) = this.upgrade().map(|d| d.read(cx).app_ctx_plain(this.clone())) else {
                    return;
                };
                cx.spawn(async move |cx| {
                    let res = ui::admin(&ctx, verb, cx, || {
                        let s = s.clone();
                        async move { s.power(what).await }
                    })
                    .await;
                    let _ = this.update(cx, |d, cx| match res {
                        Ok(()) => cx.emit(DesktopEvent::SignOut),
                        Err(e) if ui::is_cancelled(&e) => {}
                        Err(e) => d.toast(ToastKind::Error, "That didn't work".into(), e.to_string().into(), cx),
                    });
                })
                .detach();
            },
        )
        .danger();
        self.show_dialog(dialog, window, cx);
    }

    fn desktop_menu(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let home = self.server.home.clone();
        let (t1, t2, t3, t4) = (this.clone(), this.clone(), this.clone(), this.clone());
        let items = vec![
            MenuItem::new("Refresh", "refresh", move |_, cx| {
                let _ = t1.update(cx, |d, cx| {
                    d.load_desktop(cx);
                    d.refresh_bin(cx);
                });
            }),
            MenuItem::separator(),
            MenuItem::new("New folder", "new-folder", {
                let t = this.clone();
                move |w, cx| {
                    let _ = t.update(cx, |d, cx| d.new_on_desktop(true, w, cx));
                }
            }),
            MenuItem::new("New text document", "new-file", {
                let t = this.clone();
                move |w, cx| {
                    let _ = t.update(cx, |d, cx| d.new_on_desktop(false, w, cx));
                }
            }),
            MenuItem::separator(),
            MenuItem::new("Open Terminal", "terminal", move |w, cx| {
                let home = home.clone();
                let _ = t2.update(cx, |d, cx| {
                    d.open(
                        Launch::Terminal {
                            dir: Some(home),
                            command: None,
                        },
                        w,
                        cx,
                    )
                });
            }),
            MenuItem::new("Open File Explorer", "folder", move |w, cx| {
                let _ = t3.update(cx, |d, cx| d.open(Launch::Explorer(None), w, cx));
            }),
            MenuItem::separator(),
            MenuItem::new("Personalize", "brush", move |w, cx| {
                let _ = t4.update(cx, |d, cx| {
                    d.open(
                        Launch::Settings(Some(settings::Page::Personalization)),
                        w,
                        cx,
                    )
                });
            }),
        ];
        self.show_menu(pos, items, cx);
    }

    fn desktop_dir(&self) -> String {
        fenestra_core::paths::join(&self.server.home, "Desktop")
    }

    /// Reads ~/Desktop on the server for the desktop's file icons.
    pub fn load_desktop(&mut self, cx: &mut Context<Self>) {
        let session = self.server.session.clone();
        let dir = self.desktop_dir();
        let fut = ui::io(cx, async move { session.list_dir(&dir).await });
        cx.spawn(async move |this, cx| {
            let list = match fut.await {
                Ok(Ok(v)) => v,
                _ => Vec::new(),
            };
            let _ = this.update(cx, |d, cx| {
                let mut list: Vec<_> = list.into_iter().filter(|e| !e.is_hidden()).collect();
                fenestra_core::paths::sort_entries(&mut list);
                let same = list.len() == d.desk_files.len()
                    && list
                        .iter()
                        .zip(&d.desk_files)
                        .all(|(a, b)| a.path == b.path && a.kind == b.kind);
                if !same {
                    d.desk_files = list;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn open_desktop_icon(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let n = DESKTOP_ICONS.len();
        if i >= n {
            if let Some(e) = self.desk_files.get(i - n).cloned() {
                let launch = if e.is_dir() {
                    Launch::Explorer(Some(e.path.clone()))
                } else if fenestra_core::archive::Format::detect(&e.name).is_some() {
                    Launch::Explorer(Some(explorer::zip_path(&e.path, "")))
                } else if fenestra_core::paths::is_image(&e.name) {
                    Launch::Photos(e.path.clone())
                } else {
                    Launch::Notepad(Some(e.path.clone()))
                };
                self.open(launch, window, cx);
            }
            return;
        }
        let launch = match i {
            0 => Launch::Explorer(Some("/".into())),
            1 => Launch::Explorer(Some(explorer::RECYCLE.into())),
            2 => Launch::Explorer(None),
            3 => Launch::Terminal {
                dir: None,
                command: None,
            },
            _ => Launch::Settings(None),
        };
        self.open(launch, window, cx);
    }

    fn desktop_icon_menu(&mut self, i: usize, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let n = DESKTOP_ICONS.len();
        let t1 = this.clone();
        let mut items = vec![MenuItem::new("Open", "folder", move |w, cx| {
            let _ = t1.update(cx, |d, cx| d.open_desktop_icon(i, w, cx));
        })];
        if i == 1 {
            let t2 = this.clone();
            let ctx = self.app_ctx_plain(this.clone());
            items.push(MenuItem::separator());
            items.push(
                MenuItem::new("Empty Recycle Bin", "bin", move |_, cx| {
                    let (t2, ctx, ctx2) = (t2.clone(), ctx.clone(), ctx.clone());
                    let d = Dialog::confirm(
                        "Empty the Recycle Bin?",
                        "Everything in it is deleted for good.",
                        "Empty Recycle Bin",
                        move |_, cx| {
                            let server = ctx.server.clone();
                            let fut =
                                ui::io(cx, async move { server.delete_from_trash(&[]).await });
                            let t2 = t2.clone();
                            cx.spawn(async move |cx| {
                                let res = fut.await;
                                let _ = t2.update(cx, |d, cx| {
                                    if let Ok(Err(e)) | Err(e) = res {
                                        d.toast(
                                            ToastKind::Error,
                                            "Couldn't empty it".into(),
                                            e.to_string().into(),
                                            cx,
                                        );
                                    }
                                    d.refresh_bin(cx);
                                });
                            })
                            .detach();
                        },
                    )
                    .danger();
                    ctx2.dialog_app(d, cx);
                })
                .enabled(self.bin_full)
                .danger(),
            );
        } else if i >= n {
            if let Some(e) = self.desk_files.get(i - n).cloned() {
                let (t3, t4) = (this.clone(), this.clone());
                let path = e.path.clone();
                let p2 = e.path.clone();
                items.push(MenuItem::separator());
                items.push(MenuItem::new("Delete", "bin", move |_, cx| {
                    let p = path.clone();
                    let _ = t3.update(cx, |d, cx| {
                        let server = d.server.clone();
                        let fut = ui::io(cx, async move { server.trash(&[p]).await });
                        cx.spawn(async move |this, cx| {
                            let res = fut.await;
                            let _ = this.update(cx, |d, cx| {
                                if let Ok(Err(e)) | Err(e) = res {
                                    d.toast(
                                        ToastKind::Error,
                                        "Couldn't delete it".into(),
                                        e.to_string().into(),
                                        cx,
                                    );
                                }
                                d.refresh_bin(cx);
                                d.load_desktop(cx);
                            });
                        })
                        .detach();
                    });
                }));
                items.push(MenuItem::new("Properties", "info", move |w, cx| {
                    let p = p2.clone();
                    let _ = t4.update(cx, |d, cx| d.open(Launch::Properties(p), w, cx));
                }));
            }
        }
        self.show_menu(pos, items, cx);
    }

    /// New folder or text document on the desktop (in ~/Desktop).
    fn new_on_desktop(&mut self, folder: bool, window: &mut Window, cx: &mut Context<Self>) {
        let dir = self.desktop_dir();
        let this = cx.entity().downgrade();
        let (title, initial) = if folder {
            ("New folder", "New folder")
        } else {
            ("New text document", "New text document.txt")
        };
        let d = Dialog::prompt(
            title,
            "It goes on your desktop (the Desktop folder in your home).",
            initial,
            "Create",
            cx,
            move |name, _, cx| {
                let name = name.trim().to_string();
                if name.is_empty() || name.contains('/') {
                    return;
                }
                let Some(d) = this.upgrade() else { return };
                let session = d.read(cx).server.session.clone();
                let dir = dir.clone();
                let fut = ui::io(cx, async move {
                    session
                        .exec(&format!(
                            "mkdir -p {}",
                            fenestra_core::quote::sh_quote(&dir)
                        ))
                        .await?;
                    let p = fenestra_core::paths::join(&dir, &name);
                    if session.exists(&p).await? {
                        anyhow::bail!("Something called {name} is already on the desktop.");
                    }
                    if folder {
                        session.mkdir(&p).await
                    } else {
                        session.write_file(&p, b"").await
                    }
                });
                let this = this.clone();
                cx.spawn(async move |cx| {
                    let res = fut.await;
                    let _ = this.update(cx, |d, cx| {
                        if let Ok(Err(e)) | Err(e) = res {
                            d.toast(
                                ToastKind::Error,
                                "Couldn't create it".into(),
                                e.to_string().into(),
                                cx,
                            );
                        }
                        d.load_desktop(cx);
                    });
                })
                .detach();
            },
        );
        self.show_dialog(d, window, cx);
    }

    // ----- the assistant -----

    /// Opens the assistant if needed and starts or stops listening.
    pub fn talk_to_assistant(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.assistant_open {
            self.toggle_assistant(window, cx);
        }
        if let Some(a) = self.assistant.clone() {
            a.update(cx, |a, cx| a.toggle_listen(cx));
        }
    }

    /// Finds a window by part of its title, or the active one.
    fn find_window(&self, part: &str) -> Option<usize> {
        let part = part.trim().to_lowercase();
        if part.is_empty() || part == "active" || part == "this" {
            return self.active_id();
        }
        self.windows
            .iter()
            .rev()
            .find(|w| {
                w.title.to_lowercase().contains(&part)
                    || w.kind.name().to_lowercase().contains(&part)
            })
            .map(|w| w.id)
    }

    pub fn run_command(
        &mut self,
        command: fenestra_core::ai::DesktopCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> String {
        use fenestra_core::ai::DesktopCommand as C;
        match command {
            C::OpenApp { app, path } => {
                let launch = match app.as_str() {
                    "explorer" => Launch::Explorer(path),
                    "notepad" => Launch::Notepad(path),
                    "terminal" => Launch::Terminal {
                        dir: path,
                        command: None,
                    },
                    "taskmanager" => Launch::TaskManager(None),
                    "settings" => Launch::Settings(None),
                    "store" => Launch::Store,
                    "claude" => Launch::Claude,
                    other => return format!("There's no app called {other}."),
                };
                let name = launch.kind().name();
                self.open(launch, window, cx);
                format!("Opened {name}.")
            }
            C::ListWindows => {
                if self.windows.is_empty() {
                    return "No windows are open.".into();
                }
                let active = self.active_id();
                self.windows
                    .iter()
                    .rev()
                    .map(|w| {
                        let mut line = format!("{} ({})", w.title, w.kind.name());
                        if Some(w.id) == active {
                            line.push_str(", active");
                        }
                        if w.minimized {
                            line.push_str(", minimized");
                        }
                        if w.maximized {
                            line.push_str(", maximized");
                        }
                        line
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
            C::Window {
                action,
                window: part,
            } => {
                let Some(id) = self.find_window(&part) else {
                    return if part.is_empty() {
                        "No window is open.".into()
                    } else {
                        format!("No open window matches \"{part}\".")
                    };
                };
                let title = self
                    .windows
                    .iter()
                    .find(|w| w.id == id)
                    .map(|w| w.title.to_string())
                    .unwrap_or_default();
                let area = self.area();
                let (hw, hh) = (area.size.width / 2., area.size.height / 2.);
                let zone = |x: Pixels, y: Pixels, w: Pixels, h: Pixels| {
                    Bounds::new(point(x, y), size(w, h))
                };
                match action.as_str() {
                    "close" => self.close(id, cx),
                    "focus" | "restore" => {
                        if action == "restore" {
                            if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
                                if w.maximized {
                                    w.maximized = false;
                                    if let Some(r) = w.restore.take() {
                                        w.bounds = r;
                                    }
                                }
                            }
                        }
                        self.activate(id, window, cx)
                    }
                    "minimize" => self.minimize(id, window, cx),
                    "maximize" => {
                        self.activate(id, window, cx);
                        if !self.windows.iter().any(|w| w.id == id && w.maximized) {
                            self.toggle_maximize(id, cx);
                        }
                    }
                    "snap_left" => self.snap_to(id, zone(px(0.), px(0.), hw, area.size.height), cx),
                    "snap_right" => self.snap_to(id, zone(hw, px(0.), hw, area.size.height), cx),
                    "snap_top_left" => self.snap_to(id, zone(px(0.), px(0.), hw, hh), cx),
                    "snap_top_right" => self.snap_to(id, zone(hw, px(0.), hw, hh), cx),
                    "snap_bottom_left" => self.snap_to(id, zone(px(0.), hh, hw, hh), cx),
                    "snap_bottom_right" => self.snap_to(id, zone(hw, hh, hw, hh), cx),
                    other => return format!("Unknown window action {other}."),
                }
                if action.starts_with("snap") {
                    self.activate(id, window, cx);
                }
                format!("{} {title}.", action.replace('_', " "))
            }
            C::ShowDesktop => {
                for w in &mut self.windows {
                    w.minimized = true;
                }
                self.focus.focus(window);
                cx.notify();
                "Showing the desktop.".into()
            }
            C::Appearance {
                dark,
                accent,
                wallpaper,
                transparency,
            } => {
                let accent_i = accent.as_deref().and_then(|a| {
                    crate::theme::ACCENTS
                        .iter()
                        .position(|(n, _, _)| n.eq_ignore_ascii_case(a))
                });
                let wall =
                    wallpaper.filter(|w| crate::theme::WALLPAPERS.iter().any(|(id, _)| id == w));
                crate::app::update_settings(cx, |s| {
                    if let Some(d) = dark {
                        s.dark = d;
                    }
                    if let Some(i) = accent_i {
                        s.accent = i;
                    }
                    if let Some(w) = wall.clone() {
                        s.wallpaper = w;
                    }
                    if let Some(t) = transparency {
                        s.transparency = t;
                    }
                });
                cx.notify();
                "Changed the look.".into()
            }
            C::OpenPanel { panel } => {
                let f = match panel.as_str() {
                    "start" => Flyout::Start,
                    "quick_settings" => Flyout::Quick,
                    _ => Flyout::Calendar,
                };
                self.flyout = Flyout::None;
                self.toggle_flyout(f, window, cx);
                format!("Opened {}.", panel.replace('_', " "))
            }
            C::Notify { title, body } => {
                self.toast(ToastKind::Info, title.into(), body.into(), cx);
                "Shown.".into()
            }
            C::RunInTerminal { command } => {
                self.open(
                    Launch::Terminal {
                        dir: None,
                        command: Some(command),
                    },
                    window,
                    cx,
                );
                "Started it in a new Terminal window.".into()
            }
        }
    }

    pub fn toggle_assistant(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flyout = Flyout::None;
        self.menu = None;
        if self.assistant.is_none() {
            let app = self.app_ctx(0, cx);
            let a = cx.new(|cx| Assistant::new(app, window, cx));
            let sub = cx.subscribe(&a, |this, _, ev, cx| match ev {
                AssistantEvent::Close => {
                    this.assistant_open = false;
                    cx.notify();
                }
            });
            self._subs.push(sub);
            self.assistant = Some(a);
            self.assistant_open = true;
        } else {
            self.assistant_open = !self.assistant_open;
        }
        if self.assistant_open {
            if let Some(a) = self.assistant.clone() {
                let input = a.read(cx).input();
                input.focus_handle(cx).focus(window);
            }
        } else {
            self.focus.focus(window);
        }
        cx.notify();
    }

    // ----- Alt+Tab -----

    /// Windows from most to least recently used.
    fn recent_windows(&self) -> Vec<usize> {
        self.windows.iter().rev().map(|w| w.id).collect()
    }

    fn switch(&mut self, step: isize, cx: &mut Context<Self>) {
        let n = self.windows.len();
        if n == 0 {
            return;
        }
        let cur = self.switcher.unwrap_or(0) as isize;
        let next = if self.switcher.is_none() {
            if step > 0 {
                1.min(n as isize - 1)
            } else {
                n as isize - 1
            }
        } else {
            (cur + step).rem_euclid(n as isize)
        };
        self.switcher = Some(next as usize);
        self.flyout = Flyout::None;
        self.menu = None;
        cx.notify();
    }

    fn finish_switch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.switcher.take() {
            if let Some(id) = self.recent_windows().get(i).copied() {
                self.activate(id, window, cx);
            }
            cx.notify();
        }
    }

    // ----- snap layouts -----

    fn snap_to(&mut self, id: usize, zone: Bounds<Pixels>, cx: &mut Context<Self>) {
        if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
            if w.restore.is_none() {
                w.restore = Some(w.bounds);
            }
            w.maximized = false;
            Self::glide(w, zone);
        }
        self.snap_menu = None;
        self.offer_snap_assist(id, zone);
        cx.notify();
    }

    /// When a window takes a full-height column, offers the rest of the
    /// screen to the other open windows.
    fn offer_snap_assist(&mut self, id: usize, zone: Bounds<Pixels>) {
        let a = self.area();
        let close = |x: Pixels, y: Pixels| (x - y).abs() < px(2.);
        self.snap_assist = None;
        if !close(zone.size.height, a.size.height) || zone.size.width >= a.size.width - px(2.) {
            return;
        }
        let others = self.windows.iter().any(|w| w.id != id && !Self::leaving(w));
        if !others {
            return;
        }
        let rest = if close(zone.origin.x, a.origin.x) {
            Bounds::new(
                point(zone.origin.x + zone.size.width, a.origin.y),
                size(a.size.width - zone.size.width, a.size.height),
            )
        } else {
            Bounds::new(a.origin, size(zone.origin.x - a.origin.x, a.size.height))
        };
        if rest.size.width > px(200.) {
            self.snap_assist = Some((id, rest));
        }
    }

    fn assist_pick(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((_, zone)) = self.snap_assist.take() {
            if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
                if w.restore.is_none() {
                    w.restore = Some(w.bounds);
                }
                w.maximized = false;
                if w.minimized {
                    w.bounds = zone;
                }
                Self::glide(w, zone);
            }
            self.activate(id, window, cx);
        }
        cx.notify();
    }

    fn render_snap_assist(
        &self,
        snapped: usize,
        zone: Bounds<Pixels>,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let hover_border = t.accent;
        let cards = self
            .windows
            .iter()
            .rev()
            .filter(|w| w.id != snapped && !Self::leaving(w))
            .map(|w| {
                let id = w.id;
                div()
                    .id(("assist", id))
                    .w(px(200.))
                    .h(px(140.))
                    .flex()
                    .flex_col()
                    .rounded(px(8.))
                    .overflow_hidden()
                    .bg(t.layer)
                    .border_2()
                    .border_color(t.stroke)
                    .hover(move |s| s.border_color(hover_border))
                    .cursor_pointer()
                    .child(
                        div()
                            .h(px(32.))
                            .px(px(10.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .bg(t.window)
                            .text_size(px(12.))
                            .text_color(t.text)
                            .child(icon(w.kind.icon(), 16.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(w.title.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(w.kind.icon(), 48.)),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.assist_pick(id, window, cx)
                    }))
            });
        div()
            .id("snap-assist")
            .absolute()
            .left(zone.origin.x)
            .top(zone.origin.y)
            .w(zone.size.width)
            .h(zone.size.height)
            .p(px(24.))
            .flex()
            .flex_wrap()
            .content_start()
            .justify_center()
            .gap(px(16.))
            .bg(gpui::Rgba {
                a: 0.82,
                ..t.window
            })
            .occlude()
            .on_click(cx.listener(|this, _, _, cx| {
                this.snap_assist = None;
                cx.notify();
            }))
            .children(cards)
    }

    /// Show desktop: minimizes everything, and a second press brings the
    /// same windows back, as Windows does.
    fn show_desktop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hidden: Vec<usize> = self
            .shown_desktop
            .iter()
            .copied()
            .filter(|id| self.windows.iter().any(|w| w.id == *id && w.minimized))
            .collect();
        let any_open = self
            .windows
            .iter()
            .any(|w| !w.minimized && !Self::leaving(w));
        if !any_open && !hidden.is_empty() {
            for id in hidden {
                self.activate(id, window, cx);
            }
            self.shown_desktop.clear();
        } else {
            let ids: Vec<usize> = self
                .windows
                .iter()
                .filter(|w| !w.minimized && !Self::leaving(w))
                .map(|w| w.id)
                .collect();
            for id in &ids {
                self.minimize(*id, window, cx);
            }
            self.shown_desktop = ids;
        }
    }

    /// Windows key + arrows: snap to a half, maximize, restore or minimize.
    fn snap_key(&mut self, dir: SnapDir, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.active_id() else { return };
        let a = self.area();
        let half = size(a.size.width / 2., a.size.height);
        let Some(w) = self.windows.iter().find(|w| w.id == id) else {
            return;
        };
        let snapped = w.bounds.size.height == a.size.height && w.bounds.size.width == half.width;
        match dir {
            SnapDir::Left => self.snap_to(id, Bounds::new(a.origin, half), cx),
            SnapDir::Right => self.snap_to(
                id,
                Bounds::new(point(a.origin.x + half.width, a.origin.y), half),
                cx,
            ),
            SnapDir::Up => {
                if !w.maximized {
                    self.toggle_maximize(id, cx);
                }
            }
            SnapDir::Down => {
                if w.maximized {
                    self.toggle_maximize(id, cx);
                } else if snapped && w.restore.is_some() {
                    if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
                        if let Some(r) = w.restore.take() {
                            Self::glide(w, r);
                        }
                    }
                    cx.notify();
                } else {
                    self.minimize(id, window, cx);
                }
            }
        }
    }

    fn snap_hover(
        &mut self,
        id: usize,
        on_button: Option<bool>,
        on_menu: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        let (mut b, mut m) = match self.snap_menu {
            Some((w, b, m)) if w == id => (b, m),
            _ => (false, false),
        };
        if let Some(x) = on_button {
            b = x;
        }
        if let Some(x) = on_menu {
            m = x;
        }
        self.snap_menu = if b || m { Some((id, b, m)) } else { None };
        cx.notify();
    }

    fn close_overlays(&mut self, cx: &mut Context<Self>) {
        if self.snap_assist.take().is_some() {
            cx.notify();
        }
        if self.flyout != Flyout::None || self.menu.is_some() {
            self.flyout = Flyout::None;
            self.menu = None;
            cx.notify();
        }
    }
}

fn alias_match(kind: AppKind, q: &str) -> bool {
    let words: &[&str] = match kind {
        AppKind::Explorer => &["files", "folder", "explorer", "sftp"],
        AppKind::Terminal => &["shell", "bash", "cmd", "console", "ssh", "powershell"],
        AppKind::TaskManager => &[
            "process",
            "kill",
            "cpu",
            "memory",
            "services",
            "systemctl",
            "top",
        ],
        AppKind::Settings => &[
            "control", "update", "network", "theme", "about", "disk", "storage",
        ],
        AppKind::Notepad => &["text", "edit", "editor"],
        AppKind::Store => &["install", "apt", "package", "software", "app store"],
        AppKind::Claude => &["ai", "chat", "assistant", "ask", "help"],
        AppKind::WebApps => &[
            "web",
            "site",
            "website",
            "admin",
            "panel",
            "dashboard",
            "browser",
            "url",
            "nginx",
        ],
        AppKind::Events => &[
            "events",
            "logs",
            "journal",
            "journalctl",
            "syslog",
            "errors",
            "event viewer",
        ],
        AppKind::Scheduler => &[
            "cron",
            "crontab",
            "schedule",
            "timer",
            "jobs",
            "task scheduler",
        ],
        AppKind::Containers => &["docker", "container", "compose", "images"],
        AppKind::Cleanup => &[
            "disk",
            "space",
            "storage",
            "clean",
            "du",
            "free space",
            "folder size",
        ],
        _ => &[],
    };
    words.iter().any(|w| w.starts_with(q) || q.starts_with(w))
}

fn snap_target(pos: Point<Pixels>, area: Bounds<Pixels>) -> Option<Bounds<Pixels>> {
    let half = area.size.width / 2.;
    if pos.y <= px(2.) {
        Some(area)
    } else if pos.x <= px(2.) {
        Some(Bounds::new(area.origin, size(half, area.size.height)))
    } else if pos.x >= area.size.width - px(3.) {
        Some(Bounds::new(
            point(half, px(0.)),
            size(half, area.size.height),
        ))
    } else {
        None
    }
}

// ----- drawing -----

impl Render for Desktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Finish animations that have run their course.
        let mut closed = Vec::new();
        let mut moving = false;
        for w in &mut self.windows {
            if let Some(a) = w.anim {
                if a.done() {
                    match a.end {
                        AnimEnd::Close => closed.push(w.id),
                        AnimEnd::Minimize => w.minimized = true,
                        AnimEnd::Nothing => {}
                    }
                    w.anim = None;
                } else {
                    moving = true;
                }
            }
        }
        if !closed.is_empty() {
            self.windows.retain(|w| !closed.contains(&w.id));
        }
        if moving {
            window.request_animation_frame();
        }
        let vp = window.viewport_size();
        if vp != self.viewport {
            let old = self.area();
            self.viewport = vp;
            let area = self.area();
            for w in &mut self.windows {
                if w.maximized || w.bounds == old {
                    w.bounds = area;
                }
            }
        }
        let t = theme(cx).clone();
        let wallpaper = cx.global::<AppSettings>().wallpaper.clone();

        let mut root = div()
            .id("desktop")
            .key_context("Desktop")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape"
                    && (this.menu.is_some()
                        || this.flyout != Flyout::None
                        || this.snap_assist.is_some())
                {
                    this.menu = None;
                    this.flyout = Flyout::None;
                    this.snap_assist = None;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(gpui::rgb(0x101828))
            .text_color(t.text)
            .on_action(
                cx.listener(|this, _: &ToggleStart, w, cx| {
                    this.toggle_flyout(Flyout::Start, w, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &OpenTaskManager, w, cx| {
                this.open(Launch::TaskManager(None), w, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenTerminal, w, cx| {
                this.open(
                    Launch::Terminal {
                        dir: None,
                        command: None,
                    },
                    w,
                    cx,
                )
            }))
            .on_action(
                cx.listener(|this, _: &OpenExplorer, w, cx| {
                    this.open(Launch::Explorer(None), w, cx)
                }),
            )
            .on_action(cx.listener(|_, _: &ToggleFullscreen, w, _| w.toggle_fullscreen()))
            .on_action(cx.listener(|this, _: &ToggleAssistant, w, cx| this.toggle_assistant(w, cx)))
            .on_action(
                cx.listener(|this, _: &TalkToAssistant, w, cx| this.talk_to_assistant(w, cx)),
            )
            .on_action(cx.listener(|this, _: &ShowDesktop, w, cx| this.show_desktop(w, cx)))
            .on_action(cx.listener(|this, _: &ShowClipboard, w, cx| this.show_clipboard(w, cx)))
            .on_action(cx.listener(|this, _: &SnapLeft, w, cx| this.snap_key(SnapDir::Left, w, cx)))
            .on_action(
                cx.listener(|this, _: &SnapRight, w, cx| this.snap_key(SnapDir::Right, w, cx)),
            )
            .on_action(cx.listener(|this, _: &SnapUp, w, cx| this.snap_key(SnapDir::Up, w, cx)))
            .on_action(cx.listener(|this, _: &SnapDown, w, cx| this.snap_key(SnapDir::Down, w, cx)))
            .on_action(
                cx.listener(|this, _: &OpenSettings, w, cx| {
                    this.open(Launch::Settings(None), w, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &SwitchNext, _, cx| this.switch(1, cx)))
            .on_action(cx.listener(|this, _: &SwitchPrev, _, cx| this.switch(-1, cx)))
            .on_modifiers_changed(cx.listener(|this, e: &ModifiersChangedEvent, w, cx| {
                if this.switcher.is_some() && !e.modifiers.alt && !e.modifiers.control {
                    this.finish_switch(w, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CloseActiveWindow, _, cx| {
                if let Some(id) = this.active_id() {
                    this.close(id, cx);
                }
            }))
            .child(
                gpui::img(crate::assets::image(&format!("wall:{wallpaper}")))
                    .absolute()
                    .size_full()
                    .object_fit(gpui::ObjectFit::Cover),
            )
            // The bare desktop: clicks here close menus; right-click opens the desktop menu.
            .child(
                div()
                    .id("desktop-bg")
                    .absolute()
                    .size_full()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, e: &MouseDownEvent, window, cx| {
                            this.selected_icon = None;
                            this.band_icons.clear();
                            this.close_overlays(cx);
                            this.focus.focus(window);
                            this.drag = Some(Drag::Band {
                                start: e.position,
                                end: e.position,
                            });
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, e: &MouseDownEvent, _, cx| {
                            this.desktop_menu(e.position, cx);
                        }),
                    ),
            )
            .child(self.render_icons(&t, cx));
        if let Some(Drag::Band { start, end }) = self.drag {
            let r = band_rect(start, end);
            root = root.child(
                div()
                    .absolute()
                    .left(r.origin.x)
                    .top(r.origin.y)
                    .w(r.size.width)
                    .h(r.size.height)
                    .bg(gpui::Rgba {
                        a: 0.25,
                        ..t.accent
                    })
                    .border_1()
                    .border_color(gpui::Rgba { a: 0.8, ..t.accent }),
            );
        }

        for w in self.windows.iter().filter(|w| !w.minimized) {
            root = root.child(self.render_window(w, &t, cx));
        }
        if let Some(snap) = self.snap {
            root = root.child(
                div()
                    .absolute()
                    .left(snap.origin.x + px(6.))
                    .top(snap.origin.y + px(6.))
                    .w(snap.size.width - px(12.))
                    .h(snap.size.height - px(12.))
                    .rounded(px(8.))
                    .bg(gpui::Rgba {
                        a: 0.18,
                        ..t.accent
                    })
                    .border_1()
                    .border_color(gpui::Rgba { a: 0.5, ..t.accent }),
            );
        }
        if self.flyout != Flyout::None {
            root = root.child(
                div()
                    .id("flyout-catcher")
                    .absolute()
                    .size_full()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.close_overlays(cx)),
                    ),
            );
        }
        if self.assistant_open {
            if let Some(a) = &self.assistant {
                root = root.child(
                    div()
                        .absolute()
                        .top_0()
                        .right_0()
                        .w(px(crate::assistant::WIDTH))
                        .h(self.viewport.height - px(TASKBAR))
                        .shadow(shadow(&t, 0., 40.))
                        .occlude()
                        .child(a.clone()),
                );
            }
        }
        root = root.child(self.render_taskbar(&t, window, cx));
        // Start and the flyouts rise from the taskbar as they fade in.
        let rise = |el: gpui::Div, key: &'static str, gen: usize| {
            el.with_animation(
                (key, gen),
                Animation::new(Duration::from_millis(240)).with_easing(ease_out_quint()),
                |el, d| {
                    let off = px(36. * (1. - d));
                    el.opacity(d).top(off).bottom(-off)
                },
            )
        };
        let layer = || div().absolute().left_0().right_0().top_0().bottom_0();
        let gen = self.opened;
        root = match self.flyout {
            Flyout::Start => root.child(rise(
                layer().child(self.render_start(&t, window, cx)),
                "start-rise",
                gen,
            )),
            Flyout::Power => root
                .child(layer().child(self.render_start(&t, window, cx)))
                .child(self.render_power(&t, cx)),
            Flyout::Quick => root.child(rise(
                layer().child(self.render_quick(&t, cx)),
                "quick-rise",
                gen,
            )),
            Flyout::Calendar => root.child(rise(
                layer()
                    .child(self.render_calendar(&t, cx))
                    .child(self.render_notices(&t, cx)),
                "cal-rise",
                gen,
            )),
            Flyout::Clipboard => root.child(rise(
                layer().child(self.render_clipboard(&t, cx)),
                "clip-rise",
                gen,
            )),
            Flyout::None => root,
        };
        if let Some(menu) = &self.menu {
            root = root.child(
                div()
                    .id("menu-catcher")
                    .absolute()
                    .size_full()
                    .on_any_mouse_down(cx.listener(|this, _, _, cx| {
                        this.menu = None;
                        cx.notify();
                    })),
            );
            root = root.child(
                layer()
                    .child(self.render_menu(menu, &t, cx))
                    .with_animation(
                        ("menu-in", gen),
                        Animation::new(Duration::from_millis(150)).with_easing(ease_out_quint()),
                        |el, d| {
                            let off = px(-8. * (1. - d));
                            el.opacity(d).top(off).bottom(-off)
                        },
                    ),
            );
        }
        if let Some((snapped, zone)) = self.snap_assist {
            root = root.child(self.render_snap_assist(snapped, zone, &t, cx));
        }
        if !self.toasts.is_empty() {
            root = root.child(self.render_toasts(&t, cx));
        }
        if let Some(d) = &self.dialog {
            root = root.child(self.render_dialog(d, &t, window, cx));
        }
        if self.switcher.is_some() {
            root = root.child(self.render_switcher(&t, cx));
        }
        if self.uac.is_some() {
            root = root.child(self.render_uac(&t, window, cx));
        }
        if self.drag.is_some() {
            let this = cx.entity().downgrade();
            root = root.child(
                canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        let a = this.clone();
                        window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                            if phase == DispatchPhase::Bubble {
                                let _ = a.update(cx, |d, cx| d.drag_to(e.position, cx));
                            }
                        });
                        let b = this.clone();
                        // Capture, so a button that keeps the release to
                        // itself can't leave a drag running.
                        window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                            if phase == DispatchPhase::Capture {
                                let _ = b.update(cx, |d, cx| d.end_drag(cx));
                            }
                        });
                    },
                )
                .absolute()
                .size_full(),
            );
        }
        root
    }
}

impl Desktop {
    fn render_icons(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let sel = t.accent_soft;
        let hover = gpui::Rgba {
            a: 0.12,
            ..gpui::rgb(0xffffff)
        };
        let mut all: Vec<(String, &'static str)> = DESKTOP_ICONS
            .iter()
            .enumerate()
            .map(|(i, (n, ic))| {
                let ic: &'static str = if i == 1 && self.bin_full {
                    "recycle-full"
                } else {
                    ic
                };
                (n.to_string(), ic)
            })
            .collect();
        for e in &self.desk_files {
            let ic = if fenestra_core::archive::Format::detect(&e.name).is_some() && !e.is_dir() {
                "file-zip"
            } else {
                crate::assets::file_icon(
                    &e.name,
                    e.is_dir(),
                    e.kind == fenestra_core::EntryKind::Link,
                )
            };
            all.push((e.name.clone(), ic));
        }
        div()
            .absolute()
            .top(px(8.))
            .left(px(8.))
            .h(self.viewport.height - px(TASKBAR + 16.))
            .flex()
            .flex_col()
            .flex_wrap()
            .content_start()
            .gap(px(4.))
            .children(all.into_iter().enumerate().map(|(i, (name, ic))| {
                let selected = self.selected_icon == Some(i) || self.band_icons.contains(&i);
                let rec = self.icon_bounds.clone();
                div()
                    .id(("desk-icon", i))
                    .relative()
                    .child(
                        canvas(
                            move |b, _, _| {
                                let mut v = rec.borrow_mut();
                                if v.len() <= i {
                                    v.resize(i + 1, Bounds::default());
                                }
                                v[i] = b;
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .w(px(78.))
                    .py(px(6.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(gpui::Rgba { a: 0., ..t.accent })
                    .when(selected, |d| {
                        d.bg(sel).border_color(gpui::Rgba { a: 0.4, ..t.accent })
                    })
                    .hover(move |s| s.bg(hover))
                    .child(icon(ic, 40.))
                    .child(
                        // White text with a soft dark copy behind it, so it reads on any wallpaper.
                        div()
                            .relative()
                            .w_full()
                            .px(px(2.))
                            .text_size(px(12.))
                            .text_center()
                            .max_h(px(34.))
                            .overflow_hidden()
                            .child(
                                div()
                                    .absolute()
                                    .top(px(1.))
                                    .left(px(3.))
                                    .right(px(1.))
                                    .text_color(gpui::rgba(0x000000aa))
                                    .child(name.clone()),
                            )
                            .child(div().relative().text_color(gpui::rgb(0xffffff)).child(name)),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.close_overlays(cx);
                            this.selected_icon = Some(i);
                            this.band_icons.clear();
                            if e.click_count >= 2 {
                                this.open_desktop_icon(i, window, cx);
                            }
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.selected_icon = Some(i);
                            this.desktop_icon_menu(i, e.position, cx);
                        }),
                    )
            }))
    }

    fn render_switcher(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let pick = self.switcher.unwrap_or(0);
        let ids = self.recent_windows();
        let hover = t.hover;
        div()
            .absolute()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("switcher")
                    .max_w(self.viewport.width - px(80.))
                    .p(px(16.))
                    .flex()
                    .flex_wrap()
                    .justify_center()
                    .gap(px(12.))
                    .rounded(px(10.))
                    .bg(gpui::Rgba {
                        a: 0.98,
                        ..t.flyout
                    })
                    .border_1()
                    .border_color(t.stroke_strong)
                    .shadow(shadow(t, 16., 48.))
                    .occlude()
                    .children(ids.into_iter().enumerate().filter_map(|(i, id)| {
                        let w = self.windows.iter().find(|w| w.id == id)?;
                        let chosen = i == pick;
                        Some(
                            div()
                                .id(("switch", i))
                                .w(px(200.))
                                .h(px(132.))
                                .p(px(10.))
                                .flex()
                                .flex_col()
                                .gap(px(8.))
                                .rounded(px(8.))
                                .border_2()
                                .border_color(if chosen {
                                    t.accent
                                } else {
                                    gpui::Rgba { a: 0., ..t.accent }
                                })
                                .hover(move |s| s.bg(hover))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(icon(w.kind.icon(), 16.))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .text_size(px(12.))
                                                .child(w.title.clone()),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .rounded(px(6.))
                                        .bg(t.layer)
                                        .border_1()
                                        .border_color(t.stroke)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(icon(w.kind.icon(), 44.)),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.switcher = None;
                                    this.activate(id, window, cx);
                                })),
                        )
                    })),
            )
    }

    fn render_snap_menu(&self, id: usize, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let a = self.area();
        let (x0, y0, w, h) = (a.origin.x, a.origin.y, a.size.width, a.size.height);
        let zone = |fx: f32, fy: f32, fw: f32, fh: f32| {
            Bounds::new(point(x0 + w * fx, y0 + h * fy), size(w * fw, h * fh))
        };
        // Each layout: its zones as fractions of the screen.
        let layouts: Vec<Vec<(f32, f32, f32, f32)>> = vec![
            vec![(0., 0., 0.5, 1.), (0.5, 0., 0.5, 1.)],
            vec![(0., 0., 0.66, 1.), (0.66, 0., 0.34, 1.)],
            vec![(0., 0., 0.5, 1.), (0.5, 0., 0.5, 0.5), (0.5, 0.5, 0.5, 0.5)],
            vec![
                (0., 0., 0.5, 0.5),
                (0.5, 0., 0.5, 0.5),
                (0., 0.5, 0.5, 0.5),
                (0.5, 0.5, 0.5, 0.5),
            ],
        ];
        let accent = t.accent;
        let tile = t.control;
        let mut panel = div()
            .id(("snap-menu", id))
            .absolute()
            .top(px(TITLEBAR + 2.))
            .right(px(50.))
            .p(px(10.))
            .flex()
            .gap(px(10.))
            .rounded(px(8.))
            .bg(t.menu)
            .border_1()
            .border_color(t.stroke_strong)
            .shadow(shadow(t, 8., 24.))
            .occlude()
            .on_hover(
                cx.listener(move |this, h: &bool, _, cx| this.snap_hover(id, None, Some(*h), cx)),
            );
        for (li, l) in layouts.into_iter().enumerate() {
            let mut box_ = div().relative().w(px(64.)).h(px(44.));
            for (zi, (fx, fy, fw, fh)) in l.into_iter().enumerate() {
                let z = zone(fx, fy, fw, fh);
                box_ = box_.child(
                    div()
                        .id(("snap-zone", li * 10 + zi))
                        .absolute()
                        .left(px(64. * fx + 1.))
                        .top(px(44. * fy + 1.))
                        .w(px(64. * fw - 2.))
                        .h(px(44. * fh - 2.))
                        .rounded(px(3.))
                        .bg(tile)
                        .border_1()
                        .border_color(t.control_border)
                        .hover(move |s| s.bg(accent))
                        .on_click(cx.listener(move |this, _, _, cx| this.snap_to(id, z, cx))),
                );
            }
            panel = panel.child(box_);
        }
        panel
    }

    fn render_window(&self, w: &Win, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let id = w.id;
        let active = self.active_id() == Some(id);
        let (b, alpha) = w.anim.map(|a| a.now()).unwrap_or((w.bounds, 1.));
        let radius = if w.maximized && w.anim.is_none() {
            px(0.)
        } else {
            px(8.)
        };
        let title_color = if active { t.text } else { t.text_faint };
        let hover = t.hover;
        let close_hover = t.close_hover;

        let caption = |name: &'static str, glyph_name: &'static str, close: bool| {
            let base = div()
                .id(SharedString::from(format!("cap-{name}-{id}")))
                .w(px(46.))
                .h(px(TITLEBAR))
                .flex()
                .items_center()
                .justify_center()
                .text_color(title_color)
                .child(glyph(glyph_name, 14., title_color));
            if close {
                base.hover(move |s| s.bg(close_hover).text_color(gpui::white()))
            } else {
                base.hover(move |s| s.bg(hover))
            }
        };

        let mut title_area = div()
            .id(("drag", id))
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .gap(px(8.))
            .pl(px(12.))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.system_menu(id, e.position, cx)
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                    this.begin_move(id, e, window, cx);
                }),
            );
        if w.kind.tabbed() {
            let kind = w.kind;
            title_area = title_area
                .pl(px(8.))
                .items_end()
                .child(
                    div()
                        .h(px(TITLEBAR - 4.))
                        .max_w(px(260.))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .rounded_t(px(6.))
                        .bg(if active { t.layer } else { t.window })
                        .border_1()
                        .border_b_0()
                        .border_color(t.stroke)
                        .child(icon(w.kind.icon(), 16.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(12.))
                                .text_color(title_color)
                                .child(w.title.clone()),
                        ),
                )
                .child(
                    div()
                        .id(("new-tab", id))
                        .mb(px(2.))
                        .size(px(26.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .hover(move |s| s.bg(hover))
                        .child(glyph("plus", 14., title_color))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open(Launch::of(kind), window, cx)
                        })),
                );
        } else {
            title_area = title_area.child(icon(w.kind.icon(), 16.)).child(
                div()
                    .text_size(px(12.))
                    .text_color(title_color)
                    .child(w.title.clone()),
            );
        }

        // Apps with their own colour carry it into the title bar, as Claude's
        // app does on Windows.
        let bar_bg: gpui::Hsla = match w.kind {
            AppKind::Claude => crate::apps::claude::titlebar(t.dark).into(),
            _ => t.window.into(),
        };
        let titlebar =
            div()
                .h(px(TITLEBAR))
                .flex_none()
                .flex()
                .bg(bar_bg)
                .child(title_area)
                .child(caption("min", "minimize", false).on_click(
                    cx.listener(move |this, _, window, cx| this.minimize(id, window, cx)),
                ))
                .child(
                    caption(
                        "max",
                        if w.maximized { "restore" } else { "maximize" },
                        false,
                    )
                    .on_hover(cx.listener(move |this, h: &bool, _, cx| {
                        this.snap_hover(id, Some(*h), None, cx)
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.snap_menu = None;
                        this.toggle_maximize(id, cx)
                    })),
                )
                .child(
                    caption("close", "close", true)
                        .on_click(cx.listener(move |this, _, _, cx| this.close(id, cx))),
                );

        let mut frame = div()
            .id(("win", id))
            .absolute()
            .left(b.origin.x)
            .top(b.origin.y)
            .w(b.size.width)
            .h(b.size.height)
            .flex()
            .flex_col()
            .rounded(radius)
            .overflow_hidden()
            .bg(t.window)
            .border_1()
            .border_color(if active { t.stroke_strong } else { t.stroke })
            .when(!w.maximized, |d| {
                d.shadow(shadow(
                    t,
                    if active { 16. } else { 6. },
                    if active { 32. } else { 14. },
                ))
            })
            .occlude()
            .on_any_mouse_down(cx.listener(move |this, _, window, cx| {
                if this.active_id() != Some(id) {
                    this.activate(id, window, cx);
                }
                this.close_overlays(cx);
            }))
            .child(titlebar)
            .child(div().flex_1().min_h_0().bg(t.layer).child(w.view.clone()));

        if !w.maximized {
            let handle = |edge: Edge, cursor: CursorStyle| {
                let d = div()
                    .id(SharedString::from(format!("edge-{id}-{}", edge as u8)))
                    .absolute()
                    .cursor(cursor)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.begin_resize(id, edge, e, window, cx);
                        }),
                    );
                match edge {
                    Edge::N => d.top_0().left(px(EDGE)).right(px(EDGE)).h(px(4.)),
                    Edge::S => d.bottom_0().left(px(EDGE)).right(px(EDGE)).h(px(EDGE)),
                    Edge::W => d.left_0().top(px(EDGE)).bottom(px(EDGE)).w(px(EDGE)),
                    Edge::E => d.right_0().top(px(EDGE)).bottom(px(EDGE)).w(px(EDGE)),
                    Edge::NW => d.top_0().left_0().size(px(EDGE * 1.5)),
                    Edge::NE => d.top_0().right_0().size(px(EDGE * 1.5)),
                    Edge::SW => d.bottom_0().left_0().size(px(EDGE * 1.5)),
                    Edge::SE => d.bottom_0().right_0().size(px(EDGE * 1.5)),
                }
            };
            frame = frame
                .child(handle(Edge::N, CursorStyle::ResizeUpDown))
                .child(handle(Edge::S, CursorStyle::ResizeUpDown))
                .child(handle(Edge::W, CursorStyle::ResizeLeftRight))
                .child(handle(Edge::E, CursorStyle::ResizeLeftRight))
                .child(handle(Edge::NW, CursorStyle::ResizeUpLeftDownRight))
                .child(handle(Edge::SE, CursorStyle::ResizeUpLeftDownRight))
                .child(handle(Edge::NE, CursorStyle::ResizeUpRightDownLeft))
                .child(handle(Edge::SW, CursorStyle::ResizeUpRightDownLeft));
        }
        if matches!(self.snap_menu, Some((sid, _, _)) if sid == id) && !w.maximized {
            frame = frame.child(self.render_snap_menu(id, t, cx));
        }
        frame.opacity(alpha)
    }

    fn render_taskbar(
        &self,
        t: &Theme,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active_kind = self
            .active_id()
            .and_then(|id| self.windows.iter().find(|w| w.id == id))
            .map(|w| w.kind);
        let mut kinds: Vec<AppKind> = AppKind::PINNED.to_vec();
        for w in &self.windows {
            if !kinds.contains(&w.kind) {
                kinds.push(w.kind);
            }
        }
        let hover = t.hover;
        let tb_button = |id: SharedString| {
            div()
                .id(id)
                .size(px(40.))
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .hover(move |s| s.bg(hover))
        };

        let mut center = div().flex().items_center().gap(px(4.)).child(
            tb_button("tb-start".into())
                .when(matches!(self.flyout, Flyout::Start | Flyout::Power), |d| {
                    d.bg(t.hover)
                })
                .child(icon("logo", 24.))
                .on_click(cx.listener(|this, _, w, cx| this.toggle_flyout(Flyout::Start, w, cx))),
        );
        center = center.child(
            tb_button("tb-search".into())
                .child(glyph("search", 20., t.text))
                .on_click(cx.listener(|this, _, w, cx| this.toggle_flyout(Flyout::Start, w, cx))),
        );
        center = center.child(
            tb_button("tb-assistant".into())
                .when(self.assistant_open, |d| d.bg(t.hover))
                .child(icon("assistant", 24.))
                .on_click(cx.listener(|this, _, w, cx| this.toggle_assistant(w, cx))),
        );
        for kind in kinds {
            let running = self.windows.iter().any(|w| w.kind == kind);
            let active = active_kind == Some(kind);
            let pill = div()
                .absolute()
                .bottom(px(2.))
                .h(px(3.))
                .w(px(if active { 16. } else { 6. }))
                .left(px(if active { 12. } else { 17. }))
                .rounded_full()
                .bg(if active { t.accent } else { t.text_faint });
            center = center.child(
                tb_button(SharedString::from(format!("tb-{}", kind.name())))
                    .when(active, |d| d.bg(t.hover))
                    .child(icon(kind.icon(), 24.))
                    .when(running, |d| d.child(pill))
                    .on_click(cx.listener(move |this, _, w, cx| this.taskbar_click(kind, w, cx)))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.jump_list(kind, e.position, cx)
                        }),
                    ),
            );
        }

        let now = Local::now();
        let m = self.monitor.read(cx);
        let cpu = m.rates.cpu;
        let online = m.error.is_none() && !self.server.session.is_closed();
        let update_ready = crate::updater::model(cx).read(cx).available().is_some();
        let tray = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .pr(px(4.))
            .when(update_ready, |d| {
                d.child(
                    div()
                        .id("tb-update")
                        .h(px(40.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .rounded(px(4.))
                        .hover(move |s| s.bg(hover))
                        .child(glyph("update", 16., t.accent))
                        .child(div().text_size(px(12.)).child("Update"))
                        .on_click(|_, _, cx| crate::updater::open_window(cx)),
                )
            })
            .child(
                div()
                    .id("tb-quick")
                    .h(px(40.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .rounded(px(4.))
                    .hover(move |s| s.bg(hover))
                    .when(self.flyout == Flyout::Quick, |d| d.bg(t.hover))
                    .child(glyph(
                        if online { "network" } else { "error" },
                        16.,
                        if online { t.text } else { t.danger },
                    ))
                    .child(glyph("cpu", 16., t.text))
                    .child(div().text_size(px(12.)).child(format!("{cpu:.0}%")))
                    .on_click(
                        cx.listener(|this, _, w, cx| this.toggle_flyout(Flyout::Quick, w, cx)),
                    ),
            )
            .child(
                div()
                    .id("tb-clock")
                    .h(px(40.))
                    .px(px(8.))
                    .flex()
                    .flex_col()
                    .items_end()
                    .justify_center()
                    .rounded(px(4.))
                    .hover(move |s| s.bg(hover))
                    .when(self.flyout == Flyout::Calendar, |d| d.bg(t.hover))
                    .text_size(px(12.))
                    .child(now.format("%-I:%M %p").to_string())
                    .child(now.format("%-m/%-d/%Y").to_string())
                    .on_click(
                        cx.listener(|this, _, w, cx| this.toggle_flyout(Flyout::Calendar, w, cx)),
                    ),
            )
            .child(
                div()
                    .id("tb-bell")
                    .h(px(40.))
                    .px(px(8.))
                    .relative()
                    .flex()
                    .items_center()
                    .rounded(px(4.))
                    .hover(move |s| s.bg(hover))
                    .child(glyph(
                        "bell",
                        16.,
                        if self.unseen > 0 {
                            t.text
                        } else {
                            t.text_muted
                        },
                    ))
                    .when(self.unseen > 0, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top(px(6.))
                                .right(px(3.))
                                .min_w(px(14.))
                                .h(px(14.))
                                .px(px(3.))
                                .rounded_full()
                                .bg(t.accent)
                                .text_color(t.on_accent)
                                .text_size(px(9.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(self.unseen.min(9).to_string()),
                        )
                    })
                    .on_click(
                        cx.listener(|this, _, w, cx| this.toggle_flyout(Flyout::Calendar, w, cx)),
                    ),
            )
            .child(
                // The thin strip at the far right: show the desktop.
                div()
                    .id("tb-show-desktop")
                    .w(px(6.))
                    .h(px(40.))
                    .border_l_1()
                    .border_color(t.stroke_strong)
                    .on_click(cx.listener(|this, _, window, cx| this.show_desktop(window, cx))),
            );

        div()
            .id("taskbar")
            .absolute()
            .bottom_0()
            .left_0()
            .w_full()
            .h(px(TASKBAR))
            .overflow_hidden()
            .occlude()
            .bg(t.taskbar)
            .border_t_1()
            .border_color(t.stroke)
            .flex()
            .items_center()
            .child(self.frost(px(0.), px(0.), t.taskbar, cx))
            .child(div().flex_1())
            .child(center)
            .child(div().flex_1().flex().justify_end().child(tray))
    }

    fn render_start(
        &self,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let w = px(640.).min(self.viewport.width - px(24.));
        let h = px(700.).min(self.viewport.height - px(TASKBAR + 24.));
        let left = (self.viewport.width - w) / 2.;
        let q = self.start_search.read(cx).text().to_string();
        let hover = t.hover;

        let search = div()
            .mx(px(32.))
            .mt(px(28.))
            .h(px(36.))
            .px(px(14.))
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded_full()
            .bg(t.input_focus)
            .border_1()
            .border_color(t.control_border)
            .relative()
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left(px(14.))
                    .right(px(14.))
                    .h(px(2.))
                    .rounded_full()
                    .bg(t.accent),
            )
            .child(glyph("search", 16., t.text_muted))
            .child(div().flex_1().child(self.start_search.clone()));

        let body = if q.trim().is_empty() {
            let pinned: Vec<(SharedString, &'static str, Launch)> = vec![
                ("File Explorer".into(), "explorer", Launch::Explorer(None)),
                (
                    "Terminal".into(),
                    "terminal",
                    Launch::Terminal {
                        dir: None,
                        command: None,
                    },
                ),
                ("Task Manager".into(), "taskmgr", Launch::TaskManager(None)),
                ("Claude".into(), "claude", Launch::Claude),
                ("Store".into(), "store", Launch::Store),
                ("Settings".into(), "settings", Launch::Settings(None)),
                ("Notepad".into(), "notepad", Launch::Notepad(None)),
                ("Event Viewer".into(), "events", Launch::Events(None)),
                ("Task Scheduler".into(), "scheduler", Launch::Scheduler),
                ("Containers".into(), "containers", Launch::Containers),
                ("Disk Cleanup".into(), "cleanup", Launch::Cleanup),
                (
                    "This Server".into(),
                    "server",
                    Launch::Explorer(Some("/".into())),
                ),
                ("Logs".into(), "file-log", Launch::Events(None)),
                (
                    "Services".into(),
                    "system",
                    Launch::TaskManager(Some(taskmgr::Page::Services)),
                ),
                (
                    "Updates".into(),
                    "update",
                    Launch::Settings(Some(settings::Page::Update)),
                ),
                (
                    "Storage".into(),
                    "drive",
                    Launch::Settings(Some(settings::Page::Storage)),
                ),
                (
                    "Network".into(),
                    "network",
                    Launch::Settings(Some(settings::Page::Network)),
                ),
                (
                    "Personalize".into(),
                    "personalize",
                    Launch::Settings(Some(settings::Page::Personalization)),
                ),
            ];
            let pill = |id: &'static str, label: &'static str, back: bool| {
                div()
                    .id(id)
                    .h(px(24.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded(px(4.))
                    .bg(t.control)
                    .border_1()
                    .border_color(t.control_border)
                    .text_size(px(12.))
                    .hover(move |s| s.bg(hover))
                    .when(back, |d| d.child(glyph("chevron-left", 10., t.text)))
                    .child(label)
                    .when(!back, |d| d.child(glyph("chevron-right", 10., t.text)))
            };
            if self.start_all {
                // Every app, A to Z, with a letter over each group.
                let mut all = pinned.clone();
                all.sort_by_key(|a| a.0.to_lowercase());
                let mut list = div()
                    .id("all-apps")
                    .flex_1()
                    .overflow_y_scroll()
                    .px(px(40.))
                    .pb(px(12.))
                    .flex()
                    .flex_col();
                let mut last = ' ';
                for (i, (name, ic, launch)) in all.into_iter().enumerate() {
                    let letter = name.chars().next().unwrap_or(' ').to_ascii_uppercase();
                    if letter != last {
                        last = letter;
                        list = list.child(
                            div()
                                .h(px(32.))
                                .px(px(12.))
                                .flex()
                                .items_center()
                                .text_size(px(12.))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(letter.to_string()),
                        );
                    }
                    list = list.child(
                        div()
                            .id(("all", i))
                            .h(px(40.))
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .gap(px(14.))
                            .rounded(px(4.))
                            .hover(move |s| s.bg(hover))
                            .child(icon(ic, 24.))
                            .child(div().text_size(px(13.)).child(name))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open(launch.clone(), window, cx)
                            })),
                    );
                }
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .pt(px(24.))
                    .child(
                        div()
                            .px(px(52.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(ui::section_title("All", t))
                            .child(pill("start-back", "Back", true).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.start_all = false;
                                    cx.notify();
                                },
                            ))),
                    )
                    .child(list)
            } else {
                let grid = div().flex().flex_wrap().px(px(24.)).children(
                    pinned
                        .into_iter()
                        .enumerate()
                        .map(|(i, (name, ic, launch))| {
                            div()
                                .id(("pin", i))
                                .w(px(96.))
                                .h(px(84.))
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap(px(8.))
                                .rounded(px(4.))
                                .hover(move |s| s.bg(hover))
                                .child(icon(ic, 32.))
                                .child(div().text_size(px(12.)).text_center().child(name))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open(launch.clone(), window, cx)
                                }))
                        }),
                );
                let recent: Vec<String> = self.recent.clone();
                let rec = if recent.is_empty() {
                    div()
                        .px(px(40.))
                        .text_size(px(12.))
                        .text_color(t.text_muted)
                        .child("Files you open in Notepad and Photos show up here.")
                } else {
                    div().flex().flex_wrap().px(px(24.)).children(
                        recent.into_iter().enumerate().map(|(i, path)| {
                            let name = fenestra_core::paths::file_name(&path).to_string();
                            let dir = fenestra_core::paths::parent(&path).unwrap_or_default();
                            let image = fenestra_core::paths::is_image(&name);
                            let p2 = path.clone();
                            div()
                                .id(("recent", i))
                                .w(px(288.))
                                .h(px(52.))
                                .px(px(12.))
                                .flex()
                                .items_center()
                                .gap(px(12.))
                                .rounded(px(4.))
                                .hover(move |s| s.bg(hover))
                                .child(icon(crate::assets::file_icon(&name, false, false), 32.))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .min_w_0()
                                        .child(div().text_size(px(12.)).child(name))
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .text_color(t.text_muted)
                                                .child(dir),
                                        ),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let launch = if image {
                                        Launch::Photos(p2.clone())
                                    } else {
                                        Launch::Notepad(Some(p2.clone()))
                                    };
                                    this.open(launch, window, cx)
                                }))
                        }),
                    )
                };
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .pt(px(24.))
                    .child(
                        div()
                            .px(px(52.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(ui::section_title("Pinned", t))
                            .child(pill("start-all", "All", false).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.start_all = true;
                                    cx.notify();
                                },
                            ))),
                    )
                    .child(grid)
                    .child(
                        div()
                            .px(px(52.))
                            .pt(px(16.))
                            .child(ui::section_title("Recommended", t)),
                    )
                    .child(rec)
            }
        } else {
            let results = self.start_results(&q);
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(2.))
                .p(px(24.))
                .child(div().pb(px(8.)).child(ui::section_title("Best match", t)))
                .children(
                    results
                        .into_iter()
                        .enumerate()
                        .map(|(i, (label, launch, ic))| {
                            div()
                                .id(("result", i))
                                .h(px(44.))
                                .px(px(12.))
                                .flex()
                                .items_center()
                                .gap(px(12.))
                                .rounded(px(4.))
                                .when(i == 0, |d| d.bg(t.selected))
                                .hover(move |s| s.bg(hover))
                                .child(icon(ic, 24.))
                                .child(div().text_size(px(14.)).child(label))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open(launch.clone(), window, cx)
                                }))
                        }),
                )
        };

        let user = format!("{}@{}", self.server.info.user, self.server.info.hostname);
        let footer = div()
            .h(px(64.))
            .px(px(52.))
            .flex()
            .items_center()
            .justify_between()
            .bg(t.start_footer)
            .border_t_1()
            .border_color(t.stroke)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(icon("user", 32.))
                    .child(div().text_size(px(12.)).child(user)),
            )
            .child(
                ui::icon_button("power-btn", "power", t).on_click(cx.listener(|this, _, _, cx| {
                    this.flyout = if this.flyout == Flyout::Power {
                        Flyout::Start
                    } else {
                        Flyout::Power
                    };
                    cx.notify();
                })),
            );

        let _ = window;
        div()
            .id("start")
            .absolute()
            .left(left)
            .bottom(px(TASKBAR + 12.))
            .w(w)
            .h(h)
            .flex()
            .flex_col()
            .rounded(px(8.))
            .overflow_hidden()
            .bg(t.start)
            .border_1()
            .border_color(t.stroke_strong)
            .shadow(shadow(t, 16., 40.))
            .occlude()
            .child(self.frost(left, px(TASKBAR + 12.), t.start, cx))
            .child(search)
            .child(body)
            .child(footer)
    }

    fn render_power(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let w = px(640.).min(self.viewport.width - px(24.));
        let left = (self.viewport.width - w) / 2. + w - px(52. + 200.);
        let hover = t.hover;
        let item = |id: &'static str, g: &'static str, label: &'static str| {
            div()
                .id(id)
                .h(px(36.))
                .px(px(12.))
                .flex()
                .items_center()
                .gap(px(12.))
                .rounded(px(4.))
                .hover(move |s| s.bg(hover))
                .text_size(px(14.))
                .child(glyph(g, 16., t.text))
                .child(label)
        };
        div()
            .absolute()
            .left(left)
            .bottom(px(TASKBAR + 12. + 56.))
            .w(px(220.))
            .p(px(4.))
            .rounded(px(8.))
            .bg(t.menu)
            .border_1()
            .border_color(t.stroke_strong)
            .shadow(shadow(t, 8., 24.))
            .occlude()
            .child(
                item("pw-out", "sign-out", "Sign out")
                    .on_click(cx.listener(|this, _, _, cx| this.sign_out(cx))),
            )
            .child(
                item("pw-restart", "restart", "Restart server").on_click(cx.listener(
                    |this, _, w, cx| {
                        this.flyout = Flyout::None;
                        this.power(fenestra_core::Power::Restart, w, cx)
                    },
                )),
            )
            .child(
                item("pw-off", "power", "Shut down server").on_click(cx.listener(
                    |this, _, w, cx| {
                        this.flyout = Flyout::None;
                        this.power(fenestra_core::Power::ShutDown, w, cx)
                    },
                )),
            )
    }

    fn render_quick(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let s = cx.global::<AppSettings>().clone();
        let m = self.monitor.read(cx);
        let (used, total) = m.mem_used();
        let cpu = m.rates.cpu;
        let tile = |id: &'static str, g: &'static str, label: &'static str, on: bool| {
            div()
                .id(id)
                .w(px(104.))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .w_full()
                        .h(px(48.))
                        .rounded(px(4.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(on, |d| d.bg(t.accent))
                        .when(!on, |d| {
                            d.bg(t.control).border_1().border_color(t.control_border)
                        })
                        .child(glyph(g, 18., if on { t.on_accent } else { t.text })),
                )
                .child(div().text_size(px(12.)).child(label))
        };
        let stat = |g: &'static str, label: String, value: String, frac: f32| {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(glyph(g, 16., t.text))
                        .child(div().flex_1().text_size(px(13.)).child(label))
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(t.text_muted)
                                .child(value),
                        ),
                )
                .child(bar(frac, t.accent, t))
        };
        let uptime = fenestra_core::parse::human_uptime(m.uptime());
        let (rx, tx) = (m.rates.net_rx, m.rates.net_tx);
        div()
            .id("quick")
            .absolute()
            .right(px(12.))
            .bottom(px(TASKBAR + 12.))
            .w(px(360.))
            .flex()
            .flex_col()
            .rounded(px(8.))
            .overflow_hidden()
            .bg(t.flyout)
            .border_1()
            .border_color(t.stroke_strong)
            .shadow(shadow(t, 16., 40.))
            .occlude()
            .child(self.frost(
                self.viewport.width - px(372.),
                px(TASKBAR + 12.),
                t.flyout,
                cx,
            ))
            .child(
                div()
                    .p(px(20.))
                    .flex()
                    .flex_col()
                    .gap(px(20.))
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .child(tile("q-dark", "moon", "Dark mode", s.dark).on_click(
                                cx.listener(|_, _, _, cx| {
                                    crate::app::update_settings(cx, |s| s.dark = !s.dark);
                                }),
                            ))
                            .child(
                                tile("q-trans", "eye", "Transparency", s.transparency).on_click(
                                    cx.listener(|_, _, _, cx| {
                                        crate::app::update_settings(cx, |s| {
                                            s.transparency = !s.transparency
                                        });
                                    }),
                                ),
                            )
                            .child(
                                tile("q-hidden", "folder", "Hidden files", s.show_hidden).on_click(
                                    cx.listener(|_, _, _, cx| {
                                        crate::app::update_settings(cx, |s| {
                                            s.show_hidden = !s.show_hidden
                                        });
                                    }),
                                ),
                            ),
                    )
                    .child(stat("cpu", "CPU".into(), format!("{cpu:.0}%"), cpu / 100.))
                    .child(stat(
                        "memory",
                        "Memory".into(),
                        format!(
                            "{} of {}",
                            fenestra_core::parse::human_bytes(used),
                            fenestra_core::parse::human_bytes(total)
                        ),
                        if total > 0 {
                            used as f32 / total as f32
                        } else {
                            0.
                        },
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .text_size(px(13.))
                            .child(glyph("ethernet", 16., t.text))
                            .child(div().flex_1().child("Network"))
                            .child(div().text_color(t.text_muted).child(format!(
                                "↓ {}  ↑ {}",
                                ui::rate(rx),
                                ui::rate(tx)
                            ))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .text_size(px(13.))
                            .child(glyph("clock", 16., t.text))
                            .child(div().flex_1().child("Up time"))
                            .child(div().text_color(t.text_muted).child(uptime)),
                    ),
            )
            .child(
                div()
                    .h(px(48.))
                    .px(px(16.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .bg(t.start_footer)
                    .border_t_1()
                    .border_color(t.stroke)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(12.))
                            .child(glyph("server", 16., t.text))
                            .child(format!(
                                "{} · {}",
                                self.server.info.hostname,
                                self.server.session.host()
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .child(ui::icon_button("q-tm", "gauge", t).on_click(cx.listener(
                                |this, _, w, cx| {
                                    this.open(
                                        Launch::TaskManager(Some(taskmgr::Page::Performance)),
                                        w,
                                        cx,
                                    )
                                },
                            )))
                            .child(ui::icon_button("q-set", "gear", t).on_click(cx.listener(
                                |this, _, w, cx| this.open(Launch::Settings(None), w, cx),
                            ))),
                    ),
            )
    }

    /// The notification center, above the calendar.
    fn render_notices(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let hover = t.hover;
        let list = self.notices.iter().take(6).enumerate().map(|(i, n)| {
            let (g, c) = match n.kind {
                ToastKind::Success => ("check", t.success),
                ToastKind::Error => ("error", t.danger),
                ToastKind::Info => ("info", t.accent),
            };
            div()
                .id(("notice", i))
                .p(px(12.))
                .flex()
                .gap(px(10.))
                .rounded(px(6.))
                .bg(t.layer)
                .border_1()
                .border_color(t.stroke)
                .hover(move |s| s.bg(hover))
                .child(glyph(g, 16., c).mt(px(2.)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .child(n.title.clone()),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .text_size(px(11.))
                                        .text_color(t.text_muted)
                                        .child(n.at.format("%-I:%M %p").to_string()),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(t.text_muted)
                                .max_h(px(48.))
                                .overflow_hidden()
                                .child(n.body.clone()),
                        ),
                )
        });
        div()
            .id("notices")
            .absolute()
            .right(px(12.))
            .bottom(px(TASKBAR + 12. + 470.))
            .w(px(334.))
            .max_h(self.viewport.height - px(TASKBAR + 12. + 470. + 12.))
            .overflow_y_scroll()
            .rounded(px(8.))
            .bg(gpui::Rgba {
                a: 0.98,
                ..t.flyout
            })
            .border_1()
            .border_color(t.stroke_strong)
            .shadow(shadow(t, 16., 40.))
            .occlude()
            .child(
                div()
                    .px(px(16.))
                    .py(px(12.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Notifications"),
                    )
                    .when(!self.notices.is_empty(), |d| {
                        d.child(
                            div()
                                .id("clear-notices")
                                .px(px(8.))
                                .py(px(2.))
                                .rounded(px(4.))
                                .text_size(px(12.))
                                .hover(move |s| s.bg(hover))
                                .child("Clear all")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.notices.clear();
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .px(px(12.))
                    .pb(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .when(self.notices.is_empty(), |d| {
                        d.child(
                            div()
                                .py(px(18.))
                                .text_center()
                                .text_size(px(13.))
                                .text_color(t.text_muted)
                                .child("No new notifications"),
                        )
                    })
                    .children(list),
            )
    }

    fn render_calendar(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Local::now();
        // The month on show, which the arrows move.
        let idx = now.year() * 12 + now.month0() as i32 + self.cal_offset;
        let (y, m) = (idx.div_euclid(12), idx.rem_euclid(12) as u32 + 1);
        let first = chrono::NaiveDate::from_ymd_opt(y, m, 1).unwrap();
        let lead = first.weekday().num_days_from_sunday() as i64;
        // Six full weeks, with the days of the months around it shown faint,
        // as Windows does.
        let cells: Vec<(u32, bool)> = (0..42i64)
            .map(|i| {
                let d = first + chrono::Duration::days(i - lead);
                (d.day(), d.month() == m)
            })
            .collect();
        let today = if self.cal_offset == 0 {
            Some(now.day())
        } else {
            None
        };
        let hover = t.hover;
        let arrow = |id: &'static str, g: &'static str, step: i32| {
            div()
                .id(id)
                .size(px(32.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .hover(move |s| s.bg(hover))
                .child(glyph(g, 14., t.text))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.cal_offset += step;
                    cx.notify();
                }))
        };
        div()
            .id("calendar")
            .absolute()
            .right(px(12.))
            .bottom(px(TASKBAR + 12.))
            .w(px(334.))
            .rounded(px(8.))
            .overflow_hidden()
            .bg(t.flyout)
            .border_1()
            .border_color(t.stroke_strong)
            .shadow(shadow(t, 16., 40.))
            .occlude()
            .child(self.frost(
                self.viewport.width - px(346.),
                px(TASKBAR + 12.),
                t.flyout,
                cx,
            ))
            .child(
                div()
                    .px(px(16.))
                    .py(px(14.))
                    .border_b_1()
                    .border_color(t.stroke)
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(now.format("%A, %B %-d").to_string()),
            )
            .child(
                div()
                    .p(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .pl(px(6.))
                            .pb(px(8.))
                            .flex()
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(first.format("%B %Y").to_string()),
                            )
                            .child(arrow("cal-up", "chevron-up", -1))
                            .child(arrow("cal-down", "chevron-down", 1)),
                    )
                    .child(div().flex().children(
                        ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"].iter().map(|d| {
                            div()
                                .w(px(44.))
                                .h(px(32.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(12.))
                                .child(*d)
                        }),
                    ))
                    .children((0..6).map(|row| {
                        div().flex().children((0..7).map(|col| {
                            let (day, inside) = cells[row * 7 + col];
                            let is_today = inside && Some(day) == today;
                            div()
                                .w(px(44.))
                                .h(px(40.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    div()
                                        .size(px(36.))
                                        .rounded_full()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(14.))
                                        .when(!inside, |d| d.text_color(t.text_faint))
                                        .when(is_today, |d| d.bg(t.accent).text_color(t.on_accent))
                                        .child(day.to_string()),
                                )
                        }))
                    })),
            )
            .child(
                div()
                    .px(px(16.))
                    .py(px(12.))
                    .border_t_1()
                    .border_color(t.stroke)
                    .text_size(px(12.))
                    .text_color(t.text_muted)
                    .child(format!(
                        "Server time zone: {}",
                        if self.server.info.timezone.is_empty() {
                            "unknown"
                        } else {
                            &self.server.info.timezone
                        }
                    )),
            )
    }

    fn render_menu(&self, menu: &Menu, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let hover = t.hover;
        let height: f32 = menu
            .items
            .iter()
            .map(|i| if i.label.as_ref() == "-" { 9. } else { 34. })
            .sum::<f32>()
            + 10.;
        let width = px(248.);
        let mut x = menu.pos.x;
        let mut y = menu.pos.y;
        if x + width > self.viewport.width {
            x = (self.viewport.width - width - px(4.)).max(px(0.));
        }
        let floor = self.viewport.height - px(TASKBAR);
        if y + px(height) > floor {
            // Open upward when there's room, otherwise sit on the taskbar.
            y = if y - px(height) >= px(0.) {
                y - px(height)
            } else {
                (floor - px(height) - px(4.)).max(px(0.))
            };
        }
        div()
            .id("menu")
            .absolute()
            .left(x)
            .top(y)
            .w(width)
            .p(px(4.))
            .rounded(px(8.))
            .bg(t.menu)
            .border_1()
            .border_color(t.stroke_strong)
            .shadow(shadow(t, 8., 24.))
            .occlude()
            .children(menu.items.iter().enumerate().map(|(i, item)| {
                if item.label.as_ref() == "-" {
                    return div().id(("menu-sep", i)).my(px(4.)).h(px(1.)).bg(t.stroke);
                }
                let color = if !item.enabled {
                    t.text_disabled
                } else if item.danger {
                    t.danger
                } else {
                    t.text
                };
                let action = item.action.clone();
                let enabled = item.enabled;
                div()
                    .id(("menu-item", i))
                    .h(px(34.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .rounded(px(4.))
                    .text_size(px(14.))
                    .text_color(color)
                    .when(enabled, |d| d.hover(move |s| s.bg(hover)))
                    .child(match item.icon {
                        Some(g) if !g.is_empty() => glyph(g, 16., color).into_any_element(),
                        _ => div().w(px(16.)).flex_none().into_any_element(),
                    })
                    .child(div().flex_1().child(item.label.clone()))
                    .when_some(item.shortcut.clone(), |d, s| {
                        d.child(div().text_size(px(12.)).text_color(t.text_faint).child(s))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if !enabled {
                            return;
                        }
                        this.menu = None;
                        cx.notify();
                        if let Some(a) = &action {
                            let a = a.clone();
                            window.defer(cx, move |window, cx| a(window, cx));
                        }
                    }))
            }))
    }

    fn render_toasts(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .absolute()
            .right(px(12.))
            .bottom(px(TASKBAR + 12.))
            .w(px(364.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(self.toasts.iter().map(|toast| {
                let id = toast.id;
                let (g, color) = match toast.kind {
                    ToastKind::Info => ("info", t.info),
                    ToastKind::Success => ("check", t.success),
                    ToastKind::Error => ("error", t.danger),
                };
                div()
                    .id(("toast", id))
                    .p(px(16.))
                    .flex()
                    .gap(px(12.))
                    .rounded(px(8.))
                    .bg(t.flyout)
                    .border_1()
                    .border_color(t.stroke_strong)
                    .shadow(shadow(t, 8., 24.))
                    .occlude()
                    .child(glyph(g, 20., color))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(toast.title.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(t.text_muted)
                                    .child(toast.body.clone()),
                            ),
                    )
                    .child(
                        ui::icon_button(("toast-x", id), "close", t)
                            .size(px(24.))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toasts.retain(|t| t.id != id);
                                cx.notify();
                            })),
                    )
            }))
    }

    fn render_dialog(
        &self,
        d: &Dialog,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let primary = if d.danger {
            div()
                .id("dlg-ok")
                .h(px(32.))
                .px(px(16.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .bg(t.close_hover)
                .text_color(gpui::white())
                .text_size(px(14.))
                .cursor_pointer()
                .child(d.primary.clone())
        } else {
            accent_button("dlg-ok", d.primary.clone(), t)
        };
        let body = div()
            .text_size(px(14.))
            .text_color(t.text_muted)
            .when(d.mono_body, |b| {
                b.font_family(crate::text_input::mono_font_family())
                    .text_size(px(12.))
            })
            .child(d.body.clone());
        div()
            .id("dialog-smoke")
            .absolute()
            .size_full()
            .bg(t.smoke)
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .w(px(460.))
                    .rounded(px(8.))
                    .overflow_hidden()
                    .bg(t.window)
                    .border_1()
                    .border_color(t.stroke_strong)
                    .shadow(shadow(t, 32., 64.))
                    .child(
                        div()
                            .p(px(24.))
                            .flex()
                            .flex_col()
                            .gap(px(12.))
                            .bg(t.layer)
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(d.title.clone()),
                            )
                            .child(body)
                            .when_some(d.input.as_ref(), |b, input| {
                                b.child(ui::text_box(input, window, cx))
                            }),
                    )
                    .child(
                        div()
                            .p(px(24.))
                            .flex()
                            .gap(px(8.))
                            .justify_end()
                            .border_t_1()
                            .border_color(t.stroke)
                            .child(
                                primary
                                    .min_w(px(120.))
                                    .on_click(cx.listener(|this, _, w, cx| this.dialog_ok(w, cx))),
                            )
                            .when_some(d.cancel.clone(), |b, c| {
                                b.child(button("dlg-cancel", c, t).min_w(px(120.)).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.dialog = None;
                                        cx.notify();
                                    }),
                                ))
                            }),
                    ),
            )
    }
}

impl gpui::Focusable for Desktop {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
