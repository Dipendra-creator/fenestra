//! The desktop: wallpaper, icons, the windows you drag and resize, the
//! taskbar, Start, Quick Settings, the calendar, menus, dialogs and
//! notifications. Everything is drawn here; the server only answers questions.

use std::rc::Rc;
use std::time::Duration;

use chrono::{Datelike, Local};
use fenestra_core::Server;
use gpui::{
    actions, canvas, div, point, prelude::*, px, size, AnyView, App, Bounds, Context, CursorStyle,
    DispatchPhase, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, KeyBinding,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, Size,
    Task, WeakEntity, Window,
};

use crate::apps::{explorer, notepad, photos, properties, settings, taskmgr, terminal};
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
        OpenExplorer
    ]
);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-escape", ToggleStart, Some("Desktop")),
        KeyBinding::new("ctrl-shift-escape", OpenTaskManager, Some("Desktop")),
        KeyBinding::new("alt-f4", CloseActiveWindow, Some("Desktop")),
        KeyBinding::new("ctrl-alt-t", OpenTerminal, Some("Desktop")),
        KeyBinding::new("ctrl-alt-e", OpenExplorer, Some("Desktop")),
        KeyBinding::new("f11", ToggleFullscreen, Some("Desktop")),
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
        };
        size(px(w), px(h))
    }

    fn single_instance(self) -> bool {
        matches!(self, AppKind::TaskManager | AppKind::Settings)
    }

    /// Explorer, Terminal and Notepad draw a tab in their title bar.
    fn tabbed(self) -> bool {
        matches!(
            self,
            AppKind::Explorer | AppKind::Terminal | AppKind::Notepad
        )
    }

    pub const PINNED: [AppKind; 5] = [
        AppKind::Explorer,
        AppKind::Terminal,
        AppKind::TaskManager,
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
        }
    }
}

/// What every app gets when it opens.
#[derive(Clone)]
pub struct AppCtx {
    pub desktop: WeakEntity<Desktop>,
    pub server: Server,
    pub monitor: Entity<Monitor>,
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

    pub fn set_title(&self, title: impl Into<SharedString>, cx: &mut App) {
        let (title, id, d) = (title.into(), self.win_id, self.desktop.clone());
        cx.defer(move |cx| {
            let _ = d.update(cx, |d, cx| d.set_title(id, title, cx));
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

    pub fn dialog(&self, dialog: Dialog, window: &mut Window, cx: &mut App) {
        let d = self.desktop.clone();
        window.defer(cx, move |window, cx| {
            let _ = d.update(cx, |d, cx| d.show_dialog(dialog, window, cx));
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
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Flyout {
    None,
    Start,
    Quick,
    Calendar,
    Power,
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
    start_search: Entity<TextInput>,
    menu: Option<Menu>,
    dialog: Option<Dialog>,
    toasts: Vec<Toast>,
    selected_icon: Option<usize>,
    pub recent: Vec<String>,
    focus: FocusHandle,
    _subs: Vec<gpui::Subscription>,
    _tasks: Vec<Task<()>>,
}

const DESKTOP_ICONS: [(&str, &str); 4] = [
    ("This Server", "server"),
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
        Self {
            server,
            monitor,
            windows: Vec::new(),
            next_id: 1,
            drag: None,
            snap: None,
            viewport: window.viewport_size(),
            flyout: Flyout::None,
            start_search,
            menu: None,
            dialog: None,
            toasts: Vec::new(),
            selected_icon: None,
            recent: Vec::new(),
            focus,
            _subs: subs,
            _tasks: Vec::new(),
        }
    }

    fn area(&self) -> Bounds<Pixels> {
        Bounds::new(
            point(px(0.), px(0.)),
            size(self.viewport.width, self.viewport.height - px(TASKBAR)),
        )
    }

    fn app_ctx(&self, id: usize, cx: &mut Context<Self>) -> AppCtx {
        AppCtx {
            desktop: cx.entity().downgrade(),
            server: self.server.clone(),
            monitor: self.monitor.clone(),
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
        self.windows.push(Win {
            id,
            kind,
            title,
            view,
            focus: focus.clone(),
            bounds: Bounds::new(origin, sz),
            restore: None,
            minimized: false,
            maximized: false,
        });
        focus.focus(window);
        cx.notify();
    }

    pub fn set_title(&mut self, id: usize, title: SharedString, cx: &mut Context<Self>) {
        if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
            w.title = title;
            cx.notify();
        }
    }

    pub fn close(&mut self, id: usize, cx: &mut Context<Self>) {
        self.windows.retain(|w| w.id != id);
        cx.notify();
    }

    fn active_id(&self) -> Option<usize> {
        self.windows
            .iter()
            .rev()
            .find(|w| !w.minimized)
            .map(|w| w.id)
    }

    fn activate(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.windows.iter().position(|w| w.id == id) {
            let mut w = self.windows.remove(i);
            w.minimized = false;
            w.focus.focus(window);
            self.windows.push(w);
            cx.notify();
        }
    }

    fn minimize(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
            w.minimized = true;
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
                    w.bounds = r;
                }
            } else {
                w.restore = Some(w.bounds);
                w.maximized = true;
                w.bounds = area;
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
            self._tasks.drain(..16);
        }
        cx.notify();
    }

    pub fn show_menu(&mut self, pos: Point<Pixels>, items: Vec<MenuItem>, cx: &mut Context<Self>) {
        self.flyout = Flyout::None;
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
                w.bounds = snap;
            }
        }
        self.drag = None;
        self.snap = None;
        cx.notify();
    }

    // ----- taskbar and Start -----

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
        let mut out: Vec<(SharedString, Launch, &'static str)> = AppKind::PINNED
            .iter()
            .filter(|k| k.name().to_lowercase().contains(&lower) || alias_match(**k, &lower))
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
                let fut = ui::io(cx, async move { s.power(what).await });
                cx.spawn(async move |cx| {
                    let res = fut.await;
                    let _ = this.update(cx, |d, cx| match res {
                        Ok(Ok(())) => cx.emit(DesktopEvent::SignOut),
                        Ok(Err(e)) | Err(e) => d.toast(ToastKind::Error, "That didn't work".into(), e.to_string().into(), cx),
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
                let _ = t1.update(cx, |_, cx| cx.notify());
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

    fn open_desktop_icon(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let launch = match i {
            0 => Launch::Explorer(Some("/".into())),
            1 => Launch::Explorer(None),
            2 => Launch::Terminal {
                dir: None,
                command: None,
            },
            _ => Launch::Settings(None),
        };
        self.open(launch, window, cx);
    }

    fn close_overlays(&mut self, cx: &mut Context<Self>) {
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

        let mut root =
            div()
                .id("desktop")
                .key_context("Desktop")
                .track_focus(&self.focus)
                .size_full()
                .relative()
                .overflow_hidden()
                .bg(gpui::rgb(0x101828))
                .text_color(t.text)
                .on_action(cx.listener(|this, _: &ToggleStart, w, cx| {
                    this.toggle_flyout(Flyout::Start, w, cx)
                }))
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
                .on_action(cx.listener(|this, _: &OpenExplorer, w, cx| {
                    this.open(Launch::Explorer(None), w, cx)
                }))
                .on_action(cx.listener(|_, _: &ToggleFullscreen, w, _| w.toggle_fullscreen()))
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
                            cx.listener(|this, _, window, cx| {
                                this.selected_icon = None;
                                this.close_overlays(cx);
                                this.focus.focus(window);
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
        root = root.child(self.render_taskbar(&t, window, cx));
        root = match self.flyout {
            Flyout::Start => root.child(self.render_start(&t, window, cx)),
            Flyout::Power => root
                .child(self.render_start(&t, window, cx))
                .child(self.render_power(&t, cx)),
            Flyout::Quick => root.child(self.render_quick(&t, cx)),
            Flyout::Calendar => root.child(self.render_calendar(&t)),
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
            root = root.child(self.render_menu(menu, &t, cx));
        }
        if !self.toasts.is_empty() {
            root = root.child(self.render_toasts(&t, cx));
        }
        if let Some(d) = &self.dialog {
            root = root.child(self.render_dialog(d, &t, window, cx));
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
                        window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                            if phase == DispatchPhase::Bubble {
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
        div()
            .absolute()
            .top(px(8.))
            .left(px(8.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .children(DESKTOP_ICONS.iter().enumerate().map(|(i, (name, ic))| {
                let selected = self.selected_icon == Some(i);
                div()
                    .id(("desk-icon", i))
                    .w(px(78.))
                    .py(px(6.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.))
                    .rounded(px(4.))
                    .when(selected, |d| {
                        d.bg(sel)
                            .border_1()
                            .border_color(gpui::Rgba { a: 0.4, ..t.accent })
                    })
                    .hover(move |s| s.bg(hover))
                    .child(icon(ic, 40.))
                    .child(
                        // White text with a soft dark copy behind it, so it reads on any wallpaper.
                        div()
                            .relative()
                            .text_size(px(12.))
                            .text_center()
                            .child(
                                div()
                                    .absolute()
                                    .top(px(1.))
                                    .left(px(1.))
                                    .w_full()
                                    .text_color(gpui::rgba(0x000000aa))
                                    .child(name.to_string()),
                            )
                            .child(
                                div()
                                    .relative()
                                    .text_color(gpui::rgb(0xffffff))
                                    .child(name.to_string()),
                            ),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.close_overlays(cx);
                            this.selected_icon = Some(i);
                            if e.click_count >= 2 {
                                this.open_desktop_icon(i, window, cx);
                            }
                            cx.notify();
                        }),
                    )
            }))
    }

    fn render_window(&self, w: &Win, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let id = w.id;
        let active = self.active_id() == Some(id);
        let b = w.bounds;
        let radius = if w.maximized { px(0.) } else { px(8.) };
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

        let titlebar =
            div()
                .h(px(TITLEBAR))
                .flex_none()
                .flex()
                .bg(t.window)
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
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_maximize(id, cx))),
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
        frame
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
                    .on_click(cx.listener(move |this, _, w, cx| this.taskbar_click(kind, w, cx))),
            );
        }

        let now = Local::now();
        let m = self.monitor.read(cx);
        let cpu = m.rates.cpu;
        let online = m.error.is_none() && !self.server.session.is_closed();
        let tray = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .pr(px(4.))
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
            .child(glyph("bell", 16., t.text_muted).mx(px(6.)))
            .child(
                // The thin strip at the far right: show the desktop.
                div()
                    .id("tb-show-desktop")
                    .w(px(6.))
                    .h(px(40.))
                    .border_l_1()
                    .border_color(t.stroke_strong)
                    .on_click(cx.listener(|this, _, window, cx| {
                        let ids: Vec<usize> = this.windows.iter().map(|w| w.id).collect();
                        for id in ids {
                            this.minimize(id, window, cx);
                        }
                    })),
            );

        div()
            .absolute()
            .bottom_0()
            .left_0()
            .w_full()
            .h(px(TASKBAR))
            .bg(t.taskbar)
            .border_t_1()
            .border_color(t.stroke)
            .flex()
            .items_center()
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

        let body =
            if q.trim().is_empty() {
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
                    ("Settings".into(), "settings", Launch::Settings(None)),
                    ("Notepad".into(), "notepad", Launch::Notepad(None)),
                    (
                        "This Server".into(),
                        "server",
                        Launch::Explorer(Some("/".into())),
                    ),
                    (
                        "Logs".into(),
                        "file-log",
                        Launch::Explorer(Some("/var/log".into())),
                    ),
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
                            .justify_between()
                            .child(ui::section_title("Pinned", t)),
                    )
                    .child(grid)
                    .child(
                        div()
                            .px(px(52.))
                            .pt(px(16.))
                            .child(ui::section_title("Recommended", t)),
                    )
                    .child(rec)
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

    fn render_calendar(&self, t: &Theme) -> impl IntoElement {
        let now = Local::now();
        let first = now.with_day(1).unwrap();
        let lead = first.weekday().num_days_from_sunday() as i64;
        let days_in_month = {
            let (y, m) = (now.year(), now.month());
            let next = if m == 12 {
                chrono::NaiveDate::from_ymd_opt(y + 1, 1, 1)
            } else {
                chrono::NaiveDate::from_ymd_opt(y, m + 1, 1)
            };
            (next.unwrap() - chrono::NaiveDate::from_ymd_opt(y, m, 1).unwrap()).num_days()
        };
        let mut cells = Vec::new();
        for i in 0..42i64 {
            let day = i - lead + 1;
            cells.push(if day >= 1 && day <= days_in_month {
                Some(day as u32)
            } else {
                None
            });
        }
        let today = now.day();
        div()
            .absolute()
            .right(px(12.))
            .bottom(px(TASKBAR + 12.))
            .w(px(334.))
            .rounded(px(8.))
            .bg(t.flyout)
            .border_1()
            .border_color(t.stroke_strong)
            .shadow(shadow(t, 16., 40.))
            .occlude()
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
                            .px(px(6.))
                            .pb(px(8.))
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(now.format("%B %Y").to_string()),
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
                            let c = cells[row * 7 + col];
                            let is_today = c == Some(today);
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
                                        .when(is_today, |d| d.bg(t.accent).text_color(t.on_accent))
                                        .child(c.map(|d| d.to_string()).unwrap_or_default()),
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
        if y + px(height) > self.viewport.height - px(TASKBAR) {
            y = (y - px(height)).max(px(0.));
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
                        Some(g) => glyph(g, 16., color).into_any_element(),
                        None => div().w(px(16.)).into_any_element(),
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
