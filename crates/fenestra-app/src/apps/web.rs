//! Web apps: the sites and admin panels on the server, and a window to use
//! each one in.
//!
//! The list comes from the server itself (nginx, Cloudflare Tunnel, Docker
//! and open ports; see `fenestra_core::webapps`). A page opens in the page
//! viewer on the server, streamed here like a Windows program, so it can
//! reach apps that only listen on the server. The viewer keeps sign-ins in
//! a private folder in the user's home there, so after one sign-in the next
//! visit is already in. It never stores or types a password.
//!
//! "Open in your browser" opens the public address, or for an app with
//! none, forwards its port over the SSH connection to this computer.

use std::collections::HashMap;
use std::sync::Mutex;

use fenestra_core::ssh::Forward;
use fenestra_core::stream::{self, Input, Program};
use fenestra_core::webapps::{self, WebApp};
use gpui::{
    div, prelude::*, px, App, Context, Entity, FocusHandle, Focusable, FontWeight, MouseButton,
    SharedString, Window,
};

use super::remote::{RemoteScreen, ScreenEvent, ScreenState};
use crate::desktop::{AppCtx, Launch, MenuItem, ToastKind};
use crate::text_input::{InputEvent, TextInput};
use crate::theme::Theme;
use crate::ui::{self, glyph, icon, theme};

/// What a page window opens.
#[derive(Clone, Debug)]
pub struct WebTarget {
    /// For remembering the last page; empty for an address typed by hand.
    pub id: String,
    pub name: String,
    pub url: String,
    pub public: Option<String>,
    pub local: Option<(String, u16)>,
    pub panel: bool,
}

impl From<&WebApp> for WebTarget {
    fn from(a: &WebApp) -> Self {
        Self {
            id: a.id.clone(),
            name: a.name.clone(),
            url: a.url.clone(),
            public: a.public.clone(),
            local: a.local.clone(),
            panel: a.panel,
        }
    }
}

impl WebTarget {
    /// An address the person typed: a page on the server unless it names
    /// another host.
    pub fn typed(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.is_empty() || text.chars().any(char::is_control) {
            return None;
        }
        let url = normalize(text);
        let local = local_of(&url);
        Some(Self {
            id: String::new(),
            name: url
                .split("://")
                .nth(1)
                .unwrap_or(&url)
                .trim_end_matches('/')
                .to_string(),
            public: local.is_none().then(|| url.clone()),
            local,
            url,
            panel: false,
        })
    }
}

/// "example.com" → "https://example.com/", ":8080" or "8080" → a port on
/// the server.
fn normalize(text: &str) -> String {
    if text.contains("://") {
        return text.to_string();
    }
    let port = text.trim_start_matches(':');
    if port.chars().all(|c| c.is_ascii_digit()) && !port.is_empty() {
        return format!("http://127.0.0.1:{port}/");
    }
    if text.starts_with("localhost") || text.starts_with("127.") {
        return format!("http://{text}");
    }
    format!("https://{text}")
}

fn local_of(url: &str) -> Option<(String, u16)> {
    let rest = url.split_once("://")?.1;
    let host_port = rest.split(['/', '?', '#']).next()?;
    let (host, port) = host_port.rsplit_once(':').unwrap_or((host_port, ""));
    if !matches!(host, "127.0.0.1" | "localhost") {
        return None;
    }
    let port = port
        .parse()
        .unwrap_or(if url.starts_with("https") { 443 } else { 80 });
    Some(("127.0.0.1".into(), port))
}

/// The path and query of an address, for carrying a page over to a
/// forwarded port.
fn path_of(url: &str) -> &str {
    url.split_once("://")
        .and_then(|(_, rest)| rest.find('/').map(|i| &rest[i..]))
        .unwrap_or("/")
}

/// Ports forwarded to this computer, kept while Fenestra runs so a browser
/// tab keeps working after its window closes.
static FORWARDS: Mutex<Option<HashMap<String, Forward>>> = Mutex::new(None);

/// Opens an app in the person's own browser: its public address, or its
/// port on the server forwarded over SSH.
pub fn open_outside(ctx: &AppCtx, target: &WebTarget, current: Option<&str>, cx: &mut App) {
    let current = current.filter(|c| webapps::same_site(c, &target.url));
    if let Some(public) = &target.public {
        let url = match current {
            Some(c) if webapps::same_site(c, public) => c.to_string(),
            _ => public.clone(),
        };
        cx.open_url(&url);
        return;
    }
    let Some((host, port)) = target.local.clone() else {
        ctx.toast(
            ToastKind::Error,
            "Can't open this one outside",
            "It has no address that this computer can reach.",
            cx,
        );
        return;
    };
    let key = format!(
        "{}@{}:{}>{}:{}",
        ctx.server.session.user(),
        ctx.server.session.host(),
        ctx.server.session.port(),
        host,
        port
    );
    let https = target.url.starts_with("https");
    let path = current.map(path_of).unwrap_or("/").to_string();
    let open = move |local: u16, cx: &mut App| {
        let scheme = if https { "https" } else { "http" };
        cx.open_url(&format!("{scheme}://127.0.0.1:{local}{path}"));
    };
    if let Some(local) = FORWARDS
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|m| m.get(&key))
        .map(|f| f.port)
    {
        open(local, cx);
        return;
    }
    let session = ctx.server.session.clone();
    let fut = ui::io(cx, async move { session.forward(&host, port).await });
    let ctx = ctx.clone();
    cx.spawn(async move |cx| match fut.await.and_then(|r| r) {
        Ok(fwd) => {
            let local = fwd.port;
            FORWARDS
                .lock()
                .unwrap()
                .get_or_insert_with(HashMap::new)
                .insert(key, fwd);
            let _ = cx.update(|cx| open(local, cx));
        }
        Err(e) => {
            let _ =
                cx.update(|cx| ctx.toast(ToastKind::Error, "Couldn't reach it", e.to_string(), cx));
        }
    })
    .detach();
}

/// The last page of each app, kept in the system's secret store since a
/// panel's address can be private.
fn pages_account(ctx: &AppCtx) -> String {
    format!(
        "web-pages:{}@{}:{}",
        ctx.server.session.user(),
        ctx.server.session.host(),
        ctx.server.session.port()
    )
}

static PAGES: Mutex<Option<HashMap<String, HashMap<String, String>>>> = Mutex::new(None);

fn last_page(ctx: &AppCtx, id: &str) -> Option<String> {
    let account = pages_account(ctx);
    let mut all = PAGES.lock().unwrap();
    let all = all.get_or_insert_with(HashMap::new);
    let pages = all.entry(account.clone()).or_insert_with(|| {
        crate::secrets::get_named(&account)
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    });
    pages.get(id).cloned()
}

fn remember_page(ctx: &AppCtx, id: &str, url: &str, cx: &App) {
    let account = pages_account(ctx);
    let json = {
        let mut all = PAGES.lock().unwrap();
        let pages = all
            .get_or_insert_with(HashMap::new)
            .entry(account.clone())
            .or_default();
        if pages.get(id).map(String::as_str) == Some(url) {
            return;
        }
        pages.insert(id.to_string(), url.to_string());
        serde_json::to_string(pages).unwrap_or_default()
    };
    cx.background_executor()
        .spawn(async move {
            crate::secrets::set_named(&account, &json);
        })
        .detach();
}

// ---------------------------------------------------------------------------
// The list of apps.

enum Load {
    Loading,
    Ready(Vec<WebApp>),
    Failed(String),
}

pub struct WebApps {
    ctx: AppCtx,
    load: Load,
    viewer: Option<bool>,
    address: Entity<TextInput>,
    window: gpui::AnyWindowHandle,
    focus: FocusHandle,
}

impl WebApps {
    pub fn new(ctx: AppCtx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let address =
            cx.new(|cx| TextInput::new(cx).placeholder("Open an address or a port, like :8080"));
        cx.subscribe(&address, |this, _, ev, cx| {
            if matches!(ev, InputEvent::Submit) {
                this.open_typed(cx);
            }
        })
        .detach();
        let mut this = Self {
            ctx,
            load: Load::Loading,
            viewer: None,
            address,
            window: window.window_handle(),
            focus: cx.focus_handle(),
        };
        this.refresh(cx);
        this
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.load = Load::Loading;
        cx.notify();
        let session = self.ctx.server.session.clone();
        let fut = ui::io(cx, async move {
            let found = session.exec(&webapps::discover_command()).await?;
            let found = webapps::parse_found(&found.stdout);
            let asks = webapps::asks(&found);
            let answers = session.exec(&webapps::probe_command(&asks)).await?;
            let viewer = session.exec(&stream::viewer_probe()).await?;
            anyhow::Ok((
                webapps::build(&found, &webapps::parse_answers(&answers.stdout)),
                viewer.stdout.contains("viewer yes"),
            ))
        });
        cx.spawn(async move |this, cx| {
            let res = fut.await.and_then(|r| r);
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok((apps, viewer)) => {
                        this.load = Load::Ready(apps);
                        this.viewer = Some(viewer);
                    }
                    Err(e) => this.load = Load::Failed(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open(&self, target: WebTarget, window: &mut Window, cx: &mut App) {
        self.ctx.open(Launch::Web(target), window, cx);
    }

    fn open_typed(&mut self, cx: &mut Context<Self>) {
        let text = self.address.read(cx).text().to_string();
        let Some(target) = WebTarget::typed(&text) else {
            return;
        };
        let (ctx, handle) = (self.ctx.clone(), self.window);
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| {
                ctx.open(Launch::Web(target), window, cx)
            });
        });
    }

    fn tile(&self, app: &WebApp, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let hover = t.hover;
        let target = WebTarget::from(app);
        let menu_target = target.clone();
        let ctx = self.ctx.clone();
        div()
            .id(SharedString::from(format!("webapp-{}", app.id)))
            .w(px(272.))
            .h(px(76.))
            .px(px(14.))
            .flex()
            .items_center()
            .gap(px(12.))
            .rounded(px(8.))
            .bg(t.card)
            .border_1()
            .border_color(t.stroke)
            .hover(move |s| s.bg(hover))
            .cursor_pointer()
            .child(icon(if app.panel { "panel" } else { "web" }, 36.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(app.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(t.text_muted)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(app.detail.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(t.text_faint)
                            .child(app.source.label()),
                    ),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.open(target.clone(), window, cx)))
            .on_mouse_down(MouseButton::Right, move |e, _, cx| {
                cx.stop_propagation();
                let (a, b, c) = (
                    menu_target.clone(),
                    menu_target.clone(),
                    menu_target.clone(),
                );
                let (ctx1, ctx2) = (ctx.clone(), ctx.clone());
                ctx.menu(
                    e.position,
                    vec![
                        MenuItem::new("Open", "globe", move |window, cx| {
                            ctx1.open(Launch::Web(a.clone()), window, cx)
                        }),
                        MenuItem::new("Open in your browser", "link", move |_, cx| {
                            open_outside(&ctx2, &b, None, cx)
                        }),
                        MenuItem::new("Copy address", "copy", move |_, cx| {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                c.public.clone().unwrap_or(c.url.clone()),
                            ))
                        }),
                    ],
                    cx,
                );
            })
    }

    fn section(
        &self,
        title: &str,
        apps: &[&WebApp],
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("{title} ({})", apps.len())),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(10.))
                    .children(apps.iter().map(|a| self.tile(a, t, cx).into_any_element())),
            )
    }
}

impl Focusable for WebApps {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for WebApps {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let host = self.ctx.server.info.hostname.clone();
        let header = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(24.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Web apps"),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(t.text_muted)
                            .child(format!(
                                "Sites and admin panels on {host}. They open here, already signed in after the first time."
                            )),
                    ),
            )
            .child(
                ui::button("web-refresh", "Refresh", &t)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            );
        let address = div()
            .flex()
            .gap(px(8.))
            .items_center()
            .child(
                div()
                    .flex_1()
                    .child(ui::text_box(&self.address, window, cx)),
            )
            .child(
                ui::accent_button("web-go", "Open", &t)
                    .on_click(cx.listener(|this, _, _, cx| this.open_typed(cx))),
            );
        let banner = (self.viewer == Some(false)).then(|| {
            div()
                .p(px(14.))
                .rounded(px(8.))
                .bg(t.card)
                .border_1()
                .border_color(t.stroke)
                .flex()
                .items_center()
                .gap(px(12.))
                .child(glyph("info", 20., t.accent))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(13.))
                        .child("To open these inside Fenestra, the server needs Fenestra's page viewer (about 150 MB, installed with your admin password). Until then, each one opens in your own browser."),
                )
                .child(ui::accent_button("web-install", "Install in Terminal", &t).on_click(
                    cx.listener(|this, _, window, cx| {
                        this.ctx.open(
                            Launch::Terminal {
                                dir: None,
                                command: Some(stream::viewer_install_command().to_string()),
                            },
                            window,
                            cx,
                        );
                    }),
                ))
        });
        let body: gpui::AnyElement = match &self.load {
            Load::Loading => div()
                .py(px(40.))
                .text_color(t.text_muted)
                .child("Looking for web apps on the server…")
                .into_any_element(),
            Load::Failed(e) => div()
                .py(px(40.))
                .text_color(t.text_muted)
                .child(format!("Couldn't look: {e}"))
                .into_any_element(),
            Load::Ready(apps) if apps.is_empty() => div()
                .py(px(40.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(div().text_size(px(16.)).child("No web apps found"))
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(t.text_muted)
                        .child("Fenestra looked at nginx's sites, Cloudflare Tunnel's routes, Docker's ports and every port that answers like a web server. You can still open an address above."),
                )
                .into_any_element(),
            Load::Ready(apps) => {
                let panels: Vec<&WebApp> = apps.iter().filter(|a| a.panel).collect();
                let rest: Vec<&WebApp> = apps.iter().filter(|a| !a.panel).collect();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(22.))
                    .when(!panels.is_empty(), |d| {
                        d.child(self.section("Admin panels", &panels, &t, cx))
                    })
                    .when(!rest.is_empty(), |d| {
                        d.child(self.section("Web apps", &rest, &t, cx))
                    })
                    .into_any_element()
            }
        };
        div()
            .id("webapps")
            .track_focus(&self.focus)
            .size_full()
            .bg(t.layer)
            .overflow_y_scroll()
            .child(
                div()
                    .p(px(24.))
                    .flex()
                    .flex_col()
                    .gap(px(18.))
                    .child(header)
                    .child(address)
                    .children(banner)
                    .child(body),
            )
    }
}

// ---------------------------------------------------------------------------
// One app, in the page viewer.

enum Page {
    Checking,
    Missing,
    Screen(Entity<RemoteScreen>),
    Failed(String),
}

pub struct Browser {
    ctx: AppCtx,
    target: WebTarget,
    page: Page,
    address: Entity<TextInput>,
    url: String,
    progress: u8,
    window: gpui::AnyWindowHandle,
    focus: FocusHandle,
}

impl Browser {
    pub fn new(
        ctx: AppCtx,
        target: WebTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let start = (!target.id.is_empty())
            .then(|| last_page(&ctx, &target.id))
            .flatten()
            .filter(|u| webapps::same_site(u, &target.url))
            .unwrap_or_else(|| target.url.clone());
        let address = cx.new(|cx| TextInput::new(cx).with_text(start.clone()));
        cx.subscribe(&address, |this, _, ev, cx| {
            if matches!(ev, InputEvent::Submit) {
                let text = this.address.read(cx).text().to_string();
                if let Some(t) = WebTarget::typed(&text) {
                    this.go(Input::Go(t.url), cx);
                }
            }
        })
        .detach();
        let mut this = Self {
            ctx,
            target,
            page: Page::Checking,
            address,
            url: start,
            progress: 0,
            window: window.window_handle(),
            focus: cx.focus_handle(),
        };
        this.check(cx);
        this
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        self.page = Page::Checking;
        cx.notify();
        let session = self.ctx.server.session.clone();
        let fut = ui::io(
            cx,
            async move { session.exec(&stream::viewer_probe()).await },
        );
        cx.spawn(async move |this, cx| {
            let res = fut.await.and_then(|r| r);
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(out) if out.stdout.contains("viewer yes") => this.start(cx),
                    Ok(_) => this.page = Page::Missing,
                    Err(e) => this.page = Page::Failed(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let session = self.ctx.server.session.clone();
        let program = Program::Page {
            url: self.url.clone(),
        };
        let Ok(screen) = self.window.update(cx, |_, window, cx| {
            cx.new(|cx| RemoteScreen::new(session, program, true, window, cx))
        }) else {
            return;
        };
        cx.subscribe(&screen, |this, _, ev, cx| {
            match ev {
                ScreenEvent::Title(t) if !t.is_empty() => this.ctx.set_title(t.clone(), cx),
                ScreenEvent::Url(u) if !u.is_empty() => {
                    this.url = u.clone();
                    if !this.target.id.is_empty() && webapps::same_site(u, &this.target.url) {
                        remember_page(&this.ctx, &this.target.id, u, cx);
                    }
                    let focused = this
                        .window
                        .update(cx, |_, window, cx| this.address.read(cx).is_focused(window))
                        .unwrap_or(false);
                    if !focused {
                        let u = u.clone();
                        this.address.update(cx, |a, cx| a.set_text(u, cx));
                    }
                }
                ScreenEvent::Progress(p) => this.progress = *p,
                ScreenEvent::Download => this.ctx.toast(
                    ToastKind::Info,
                    "Downloads open in your browser",
                    "The page viewer doesn't save files. Use Open in your browser to download it.",
                    cx,
                ),
                _ => {}
            }
            cx.notify();
        })
        .detach();
        let focus = screen.focus_handle(cx);
        let _ = self.window.update(cx, |_, window, _| focus.focus(window));
        self.page = Page::Screen(screen);
    }

    fn go(&mut self, input: Input, cx: &mut Context<Self>) {
        if let Page::Screen(s) = &self.page {
            let s = s.clone();
            s.read(cx).send(input);
            let focus = s.focus_handle(cx);
            let _ = self.window.update(cx, |_, window, _| focus.focus(window));
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        match &self.page {
            Page::Screen(s) if s.read(cx).running() => self.go(Input::Reload, cx),
            Page::Screen(s) => {
                let s = s.clone();
                s.update(cx, |s, cx| s.restart(cx));
            }
            _ => self.check(cx),
        }
    }
}

impl Focusable for Browser {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.page {
            Page::Screen(s) => s.focus_handle(cx),
            _ => self.focus.clone(),
        }
    }
}

impl Render for Browser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let loading = self.progress > 0 && self.progress < 100;
        let toolbar = div()
            .h(px(44.))
            .px(px(8.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .child(
                ui::icon_button("web-back", "back", &t)
                    .on_click(cx.listener(|this, _, _, cx| this.go(Input::Back, cx))),
            )
            .child(
                ui::icon_button("web-forward", "forward", &t)
                    .on_click(cx.listener(|this, _, _, cx| this.go(Input::Forward, cx))),
            )
            .child(
                ui::icon_button("web-reload", if loading { "close" } else { "refresh" }, &t)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if loading {
                            this.go(Input::Stop, cx)
                        } else {
                            this.reload(cx)
                        }
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .mx(px(4.))
                    .child(ui::text_box(&self.address, window, cx)),
            )
            .child(
                ui::icon_button("web-outside", "link", &t).on_click(cx.listener(
                    |this, _, _, cx| {
                        let url = this.url.clone();
                        open_outside(&this.ctx, &this.target, Some(&url), cx);
                    },
                )),
            );
        let bar = div().h(px(2.)).w_full().flex_none().when(loading, |d| {
            d.child(
                div()
                    .h_full()
                    .w(gpui::relative(self.progress as f32 / 100.))
                    .bg(t.accent),
            )
        });
        let message = |g: &'static str, title: String, body: String| {
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.))
                .p(px(32.))
                .child(glyph(g, 40., t.text_muted))
                .child(div().text_size(px(18.)).child(title))
                .child(
                    div()
                        .max_w(px(560.))
                        .text_size(px(13.))
                        .text_color(t.text_muted)
                        .text_center()
                        .child(body),
                )
        };
        let name = self.target.name.clone();
        let mark = if self.target.panel { "gauge" } else { "globe" };
        let body: gpui::AnyElement = match &self.page {
            Page::Checking => message(mark, format!("Opening {name}…"), String::new())
                .into_any_element(),
            Page::Failed(e) => message("error", "Couldn't open it".into(), e.clone())
                .into_any_element(),
            Page::Missing => message(
                "globe",
                format!("Open {name} inside Fenestra?"),
                "Pages open in a viewer that runs on your server, so they reach apps that only listen there, and stay signed in after your first sign-in. The viewer isn't on this server yet: installing it uses about 150 MB and your admin password. It draws pages on the server and sends them here as pictures, like a Windows program.".into(),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(ui::accent_button("web-install", "Install in Terminal", &t).on_click(
                        cx.listener(|this, _, window, cx| {
                            this.ctx.open(
                                Launch::Terminal {
                                    dir: None,
                                    command: Some(stream::viewer_install_command().to_string()),
                                },
                                window,
                                cx,
                            );
                        }),
                    ))
                    .child(
                        ui::button("web-outside-2", "Open in your browser", &t).on_click(
                            cx.listener(|this, _, _, cx| {
                                open_outside(&this.ctx, &this.target, None, cx)
                            }),
                        ),
                    )
                    .child(
                        ui::button("web-check", "Check again", &t)
                            .on_click(cx.listener(|this, _, _, cx| this.check(cx))),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(t.text_muted)
                    .child(stream::viewer_install_command()),
            )
            .into_any_element(),
            Page::Screen(screen) => {
                let state = screen.read(cx).state.clone();
                let overlay = match state {
                    ScreenState::Waiting | ScreenState::Starting => Some(
                        message(mark, format!("Opening {name}…"), String::new())
                            .into_any_element(),
                    ),
                    ScreenState::Ended => Some(
                        message(
                            "info",
                            "The page viewer closed".into(),
                            "Reload to open the page again.".into(),
                        )
                        .child(
                            ui::button("web-again", "Reload", &t)
                                .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                        )
                        .into_any_element(),
                    ),
                    ScreenState::Failed(e) => Some(
                        message("error", "Couldn't open it".into(), e).into_any_element(),
                    ),
                    ScreenState::Running => None,
                };
                div()
                    .size_full()
                    .relative()
                    .child(screen.clone())
                    .when_some(overlay, |d, o| {
                        d.child(div().absolute().inset_0().bg(t.layer).child(o))
                    })
                    .into_any_element()
            }
        };
        div()
            .id("browser")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(t.layer)
            .child(toolbar)
            .child(bar)
            .child(div().flex_1().min_h_0().child(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_addresses() {
        let t = WebTarget::typed(":8080").unwrap();
        assert_eq!(t.url, "http://127.0.0.1:8080/");
        assert_eq!(t.local, Some(("127.0.0.1".into(), 8080)));
        assert_eq!(t.public, None);
        let t = WebTarget::typed("example.com/x").unwrap();
        assert_eq!(t.url, "https://example.com/x");
        assert_eq!(t.local, None);
        assert!(WebTarget::typed("a\nb").is_none());
        assert_eq!(path_of("https://a.test/b/c?d=1"), "/b/c?d=1");
        assert_eq!(path_of("https://a.test"), "/");
        assert_eq!(
            local_of("https://localhost/x"),
            Some(("127.0.0.1".into(), 443))
        );
    }
}
