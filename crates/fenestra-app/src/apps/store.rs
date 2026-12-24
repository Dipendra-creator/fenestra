//! Store: find, install and remove server software with apt, the way the
//! Microsoft Store installs apps. Installing asks for admin permission.

use std::collections::HashMap;
use std::time::Duration;

use fenestra_core::extras::{PackageDetails, StorePackage};
use gpui::{
    div, prelude::*, px, Animation, AnimationExt, App, Context, Entity, FocusHandle, Focusable,
    FontWeight, Rgba, SharedString, Window,
};

use crate::desktop::{AppCtx, Launch, ToastKind};
use crate::text_input::{InputEvent, TextInput};
use crate::theme::Theme;
use crate::ui::{self, accent_button, button, glyph, io, theme};

/// The shelves on the home page. Every name is an Ubuntu package.
const SHELVES: &[(&str, &str, &[&str])] = &[
    (
        "Web servers",
        "Serve websites and apps",
        &["nginx", "apache2", "caddy", "certbot"],
    ),
    (
        "Databases",
        "Store your app's data",
        &["postgresql", "mariadb-server", "redis-server", "sqlite3"],
    ),
    (
        "Developer tools",
        "Build and run code",
        &[
            "git",
            "nodejs",
            "python3-pip",
            "golang-go",
            "build-essential",
            "docker.io",
        ],
    ),
    (
        "Keep it safe and healthy",
        "Watch and protect the server",
        &[
            "ufw",
            "fail2ban",
            "htop",
            "btop",
            "ncdu",
            "unattended-upgrades",
        ],
    ),
    (
        "Handy tools",
        "Archives, transfers and more",
        &["zip", "unzip", "7zip", "unrar", "rsync", "tmux", "curl"],
    ),
];

/// Friendlier names for well-known packages.
fn display_name(pkg: &str) -> String {
    match pkg {
        "nginx" => "NGINX".into(),
        "apache2" => "Apache HTTP Server".into(),
        "caddy" => "Caddy".into(),
        "certbot" => "Certbot (free HTTPS)".into(),
        "postgresql" => "PostgreSQL".into(),
        "mariadb-server" => "MariaDB".into(),
        "redis-server" => "Redis".into(),
        "sqlite3" => "SQLite".into(),
        "git" => "Git".into(),
        "nodejs" => "Node.js".into(),
        "python3-pip" => "Python pip".into(),
        "golang-go" => "Go".into(),
        "build-essential" => "Build tools (gcc, make)".into(),
        "docker.io" => "Docker".into(),
        "ufw" => "Firewall (ufw)".into(),
        "fail2ban" => "Fail2ban".into(),
        "htop" => "htop".into(),
        "btop" => "btop".into(),
        "ncdu" => "ncdu (disk usage)".into(),
        "unattended-upgrades" => "Automatic updates".into(),
        "7zip" => "7-Zip".into(),
        "unrar" => "UnRAR".into(),
        other => other.to_string(),
    }
}

/// A coloured tile with the package's initials, since packages have no
/// pictures of their own here.
fn badge(pkg: &str, size: f32) -> impl IntoElement {
    const COLORS: [u32; 8] = [
        0x2f6fe4, 0x0f9d8a, 0xd9534f, 0x8e5bd8, 0xe58a1f, 0x1f9bd1, 0xc2418f, 0x4a9d3a,
    ];
    let h = pkg
        .bytes()
        .fold(7u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
    let c = gpui::rgb(COLORS[(h % 8) as usize]);
    let name = display_name(pkg);
    let initials: String = name
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(2)
        .filter_map(|w| w.chars().next())
        .collect::<String>()
        .to_uppercase();
    div()
        .size(px(size))
        .flex_none()
        .rounded(px(size * 0.22))
        .bg(c)
        .flex()
        .items_center()
        .justify_center()
        .text_color(gpui::white())
        .text_size(px(size * 0.38))
        .font_weight(FontWeight::BOLD)
        .child(initials)
}

#[derive(Clone, PartialEq)]
enum View {
    Home,
    Search(String),
    Details(String),
}

pub struct Store {
    ctx: AppCtx,
    view: View,
    back: Vec<View>,
    search: Entity<TextInput>,
    shelves: HashMap<String, StorePackage>,
    results: Vec<StorePackage>,
    details: Option<PackageDetails>,
    loading: bool,
    error: Option<String>,
    /// Packages being installed or removed now.
    busy: HashMap<String, bool>,
    focus: FocusHandle,
    _subs: Vec<gpui::Subscription>,
}

impl Store {
    pub fn new(ctx: AppCtx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search =
            cx.new(|cx| TextInput::new(cx).placeholder("Search for server software, like nginx"));
        let subs = vec![cx.subscribe(&search, |this, input, ev, cx| {
            if let InputEvent::Submit = ev {
                let q = input.read(cx).text().trim().to_string();
                if !q.is_empty() {
                    this.go(View::Search(q), cx);
                }
            }
        })];
        let focus = cx.focus_handle();
        search.focus_handle(cx).focus(window);
        let mut this = Self {
            ctx,
            view: View::Home,
            back: Vec::new(),
            search,
            shelves: HashMap::new(),
            results: Vec::new(),
            details: None,
            loading: false,
            error: None,
            busy: HashMap::new(),
            focus,
            _subs: subs,
        };
        this.load_home(cx);
        this
    }

    fn go(&mut self, v: View, cx: &mut Context<Self>) {
        if v != self.view {
            self.back.push(self.view.clone());
        }
        self.show(v, cx);
    }

    fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(v) = self.back.pop() {
            self.show(v, cx);
        }
    }

    fn show(&mut self, v: View, cx: &mut Context<Self>) {
        self.view = v.clone();
        self.error = None;
        match v {
            View::Home => self.load_home(cx),
            View::Search(q) => self.load_search(q, cx),
            View::Details(p) => self.load_details(p, cx),
        }
        cx.notify();
    }

    fn load_home(&mut self, cx: &mut Context<Self>) {
        let server = self.ctx.server.clone();
        let names: Vec<&'static str> = SHELVES.iter().flat_map(|s| s.2.iter().copied()).collect();
        self.loading = self.shelves.is_empty();
        let fut = io(cx, async move { server.store_packages(&names).await });
        cx.spawn(async move |this, cx| {
            let res = fut.await;
            let _ = this.update(cx, |s, cx| {
                s.loading = false;
                match res {
                    Ok(Ok(list)) => {
                        s.shelves = list.into_iter().map(|p| (p.name.clone(), p)).collect();
                    }
                    Ok(Err(e)) | Err(e) => s.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_search(&mut self, q: String, cx: &mut Context<Self>) {
        let server = self.ctx.server.clone();
        self.loading = true;
        self.results.clear();
        let fut = io(cx, async move { server.search_store(&q).await });
        cx.spawn(async move |this, cx| {
            let res = fut.await;
            let _ = this.update(cx, |s, cx| {
                s.loading = false;
                match res {
                    Ok(Ok(list)) => s.results = list,
                    Ok(Err(e)) | Err(e) => s.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_details(&mut self, pkg: String, cx: &mut Context<Self>) {
        let server = self.ctx.server.clone();
        self.loading = true;
        self.details = None;
        let fut = io(cx, async move { server.package_details(&pkg).await });
        cx.spawn(async move |this, cx| {
            let res = fut.await;
            let _ = this.update(cx, |s, cx| {
                s.loading = false;
                match res {
                    Ok(Ok(d)) => s.details = Some(d),
                    Ok(Err(e)) | Err(e) => s.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn is_installed(&self, pkg: &str) -> bool {
        if let Some(d) = self.details.as_ref().filter(|d| d.name == pkg) {
            return d.installed_version.is_some();
        }
        self.shelves.get(pkg).map(|p| p.installed).unwrap_or(false)
            || self.results.iter().any(|p| p.name == pkg && p.installed)
    }

    fn set_installed(&mut self, pkg: String, install: bool, cx: &mut Context<Self>) {
        if self.busy.contains_key(&pkg) {
            return;
        }
        self.busy.insert(pkg.clone(), install);
        let ctx = self.ctx.clone();
        let server = self.ctx.server.clone();
        let name = display_name(&pkg);
        let reason = format!("{} {}", if install { "Install" } else { "Remove" }, name);
        cx.spawn(async move |this, cx| {
            let res = ui::admin(&ctx, &reason, cx, || {
                let (server, pkg) = (server.clone(), pkg.clone());
                async move { server.set_package_installed(&pkg, install).await }
            })
            .await;
            let _ = this.update(cx, |s, cx| {
                s.busy.remove(&pkg);
                match res {
                    Ok(()) => {
                        ctx.toast(
                            ToastKind::Success,
                            if install {
                                format!("{name} is installed")
                            } else {
                                format!("{name} was removed")
                            },
                            if install {
                                "It's ready to use on the server."
                            } else {
                                "Its settings files stay, in case you install it again."
                            },
                            cx,
                        );
                        if let Some(p) = s.shelves.get_mut(&pkg) {
                            p.installed = install;
                        }
                        for p in s.results.iter_mut().filter(|p| p.name == pkg) {
                            p.installed = install;
                        }
                        if s.details.as_ref().is_some_and(|d| d.name == pkg) {
                            s.load_details(pkg.clone(), cx);
                        }
                    }
                    Err(e) if ui::is_cancelled(&e) => {}
                    Err(e) => ctx.toast(
                        ToastKind::Error,
                        format!(
                            "Couldn't {} {name}",
                            if install { "install" } else { "remove" }
                        ),
                        e.to_string(),
                        cx,
                    ),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn action_button(&self, pkg: &str, t: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let id = SharedString::from(format!("act-{pkg}"));
        if let Some(&install) = self.busy.get(pkg) {
            return div()
                .h(px(32.))
                .px(px(12.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(13.))
                .text_color(t.text_muted)
                .child(spinner(t.accent))
                .child(if install {
                    "Installing…"
                } else {
                    "Removing…"
                })
                .into_any_element();
        }
        let p = pkg.to_string();
        if self.is_installed(pkg) {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(13.))
                .text_color(t.success)
                .child(glyph("check", 14., t.success))
                .child("Installed")
                .into_any_element()
        } else {
            accent_button(id, "Get", t)
                .min_w(px(72.))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.set_installed(p.clone(), true, cx)
                }))
                .into_any_element()
        }
    }

    fn card(&self, p: &StorePackage, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let hover = t.hover;
        let name = p.name.clone();
        div()
            .id(SharedString::from(format!("card-{}", p.name)))
            .w(px(232.))
            .h(px(156.))
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .rounded(px(8.))
            .bg(t.card)
            .border_1()
            .border_color(t.stroke)
            .hover(move |s| s.bg(hover))
            .cursor_pointer()
            .child(
                div().flex().gap(px(12.)).child(badge(&p.name, 44.)).child(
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
                                .child(display_name(&p.name)),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(t.text_muted)
                                .child(p.name.clone()),
                        ),
                ),
            )
            .child(
                div()
                    .flex_1()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(t.text_muted)
                    .line_clamp(2)
                    .child(capitalize(&p.summary)),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .child(self.action_button(&p.name, t, cx)),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.go(View::Details(name.clone()), cx)))
    }

    fn render_home(&self, t: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let mut col = div().flex().flex_col().gap(px(28.)).child(
            div()
                .h(px(170.))
                .rounded(px(10.))
                .p(px(28.))
                .flex()
                .items_center()
                .gap(px(28.))
                .bg(gpui::linear_gradient(
                    120.,
                    gpui::linear_color_stop(gpui::rgb(0x2f62e8), 0.),
                    gpui::linear_color_stop(gpui::rgb(0x7b3fe4), 1.),
                ))
                .text_color(gpui::white())
                .child(ui::icon("store", 96.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px(26.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Server software, one click away"),
                        )
                        .child(
                            div()
                                .text_size(px(14.))
                                .opacity(0.9)
                                .child("Everything here comes from Ubuntu's own package lists and installs with apt."),
                        ),
                ),
        );
        for (title, sub, names) in SHELVES {
            let cards: Vec<_> = names
                .iter()
                .filter_map(|n| self.shelves.get(*n).cloned())
                .collect();
            if cards.is_empty() {
                continue;
            }
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(10.))
                            .child(
                                div()
                                    .text_size(px(18.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(*title),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(t.text_muted)
                                    .child(*sub),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(12.))
                            .children(cards.iter().map(|p| self.card(p, t, cx))),
                    ),
            );
        }
        col.into_any_element()
    }

    fn render_results(&self, q: &str, t: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let hover = t.hover;
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .pb(px(10.))
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("Results for “{q}”")),
            )
            .when(self.results.is_empty() && !self.loading, |d| {
                d.child(
                    div()
                        .text_size(px(14.))
                        .text_color(t.text_muted)
                        .child("Nothing matched. Try a shorter word, like the program's name."),
                )
            })
            .children(self.results.iter().map(|p| {
                let name = p.name.clone();
                div()
                    .id(SharedString::from(format!("res-{}", p.name)))
                    .h(px(64.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .rounded(px(6.))
                    .bg(t.card)
                    .border_1()
                    .border_color(t.stroke)
                    .hover(move |s| s.bg(hover))
                    .cursor_pointer()
                    .child(badge(&p.name, 40.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(p.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(t.text_muted)
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(capitalize(&p.summary)),
                            ),
                    )
                    .child(self.action_button(&p.name, t, cx))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.go(View::Details(name.clone()), cx)),
                    )
            }))
            .into_any_element()
    }

    fn render_details(&self, t: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(d) = &self.details else {
            return div().into_any_element();
        };
        let installed = d.installed_version.is_some();
        let busy = self.busy.contains_key(&d.name);
        let p = d.name.clone();
        let p2 = d.name.clone();
        let fact = |label: &'static str, value: String| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(t.text_muted)
                        .child(label),
                )
                .child(div().text_size(px(14.)).child(value))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(20.))
            .child(
                div()
                    .p(px(24.))
                    .rounded(px(10.))
                    .bg(t.card)
                    .border_1()
                    .border_color(t.stroke)
                    .flex()
                    .gap(px(24.))
                    .child(badge(&d.name, 96.))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(26.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(display_name(&d.name)),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(t.text_muted)
                                    .child(capitalize(&d.summary)),
                            )
                            .child(
                                div()
                                    .pt(px(12.))
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .when(busy, |x| x.child(self.action_button(&d.name, t, cx)))
                                    .when(!busy && !installed, |x| {
                                        x.child(
                                            accent_button("det-get", "Install", t)
                                                .min_w(px(140.))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.set_installed(p.clone(), true, cx)
                                                })),
                                        )
                                    })
                                    .when(!busy && installed, |x| {
                                        x.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.))
                                                .mr(px(8.))
                                                .text_size(px(13.))
                                                .text_color(t.success)
                                                .child(glyph("check", 14., t.success))
                                                .child("Installed"),
                                        )
                                        .child(button("det-term", "Open Terminal", t).on_click(
                                            cx.listener(|this, _, w, cx| {
                                                this.ctx.open(
                                                    Launch::Terminal {
                                                        dir: None,
                                                        command: None,
                                                    },
                                                    w,
                                                    cx,
                                                )
                                            }),
                                        ))
                                        .child(
                                            button("det-remove", "Remove", t).on_click(
                                                cx.listener(move |this, _, _, cx| {
                                                    this.set_installed(p2.clone(), false, cx)
                                                }),
                                            ),
                                        )
                                    }),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(40.))
                    .child(fact(
                        "Version",
                        d.installed_version
                            .clone()
                            .unwrap_or_else(|| d.version.clone()),
                    ))
                    .child(fact(
                        "Size on disk",
                        fenestra_core::parse::human_bytes(d.size_kb * 1024),
                    ))
                    .child(fact(
                        "Category",
                        if d.section.is_empty() {
                            "Other".into()
                        } else {
                            d.section.clone()
                        },
                    ))
                    .when(!d.homepage.is_empty(), |x| {
                        x.child(fact("Website", d.homepage.clone()))
                    }),
            )
            .when(!d.description.is_empty(), |x| {
                x.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(16.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("About"),
                        )
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(t.text_muted)
                                .child(d.description.clone()),
                        ),
                )
            })
            .into_any_element()
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

fn spinner(color: Rgba) -> impl IntoElement {
    div()
        .size(px(14.))
        .rounded_full()
        .border_2()
        .border_color(gpui::Rgba { a: 0.25, ..color })
        .child(
            div()
                .size_full()
                .rounded_full()
                .border_2()
                .border_color(color)
                .with_animation(
                    "spin",
                    Animation::new(Duration::from_millis(900)).repeat(),
                    |d, delta| d.opacity(0.35 + 0.65 * (1. - (delta * 2. - 1.).abs())),
                ),
        )
}

impl Focusable for Store {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Store {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let view = self.view.clone();
        let hover = t.hover;
        let nav = |id: &'static str, g: &'static str, label: &'static str, on: bool| {
            div()
                .id(id)
                .h(px(56.))
                .w(px(64.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(4.))
                .rounded(px(6.))
                .when(on, |d| d.bg(t.selected))
                .hover(move |s| s.bg(hover))
                .child(glyph(g, 18., if on { t.accent } else { t.text }))
                .child(div().text_size(px(10.)).child(label))
        };
        let body = match &view {
            View::Home => self.render_home(&t, cx),
            View::Search(q) => self.render_results(q, &t, cx),
            View::Details(_) => self.render_details(&t, cx),
        };
        div()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .bg(t.layer)
            .child(
                div()
                    .w(px(76.))
                    .flex_none()
                    .h_full()
                    .py(px(8.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.))
                    .bg(t.window)
                    .child(
                        nav("nav-home", "home", "Home", view == View::Home)
                            .on_click(cx.listener(|this, _, _, cx| this.go(View::Home, cx))),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .h(px(56.))
                            .px(px(16.))
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(
                                div()
                                    .id("store-back")
                                    .size(px(32.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(4.))
                                    .hover(move |s| s.bg(hover))
                                    .child(glyph(
                                        "back",
                                        16.,
                                        if self.back.is_empty() {
                                            t.text_disabled
                                        } else {
                                            t.text
                                        },
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| this.go_back(cx))),
                            )
                            .child(div().flex_1())
                            .child(
                                div()
                                    .w(px(460.))
                                    .child(ui::text_box(&self.search, window, cx)),
                            )
                            .child(div().flex_1()),
                    )
                    .child(
                        div()
                            .id("store-body")
                            .flex_1()
                            .overflow_y_scroll()
                            .px(px(28.))
                            .pb(px(28.))
                            .when_some(self.error.clone(), |d, e| {
                                d.child(
                                    div()
                                        .mb(px(12.))
                                        .p(px(12.))
                                        .rounded(px(6.))
                                        .flex()
                                        .gap(px(8.))
                                        .bg(gpui::Rgba {
                                            a: 0.12,
                                            ..t.danger
                                        })
                                        .child(glyph("warning", 16., t.danger))
                                        .child(div().text_size(px(13.)).child(e)),
                                )
                            })
                            .when(self.loading, |d| {
                                d.child(
                                    div()
                                        .py(px(40.))
                                        .flex()
                                        .justify_center()
                                        .gap(px(10.))
                                        .items_center()
                                        .child(spinner(t.accent))
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .text_color(t.text_muted)
                                                .child("Loading…"),
                                        ),
                                )
                            })
                            .child(body),
                    ),
            )
    }
}
