//! The lock screen and sign-in screen. Saved servers sit in the bottom-left
//! corner like accounts; the middle asks for the server, user and key or
//! password. Secrets stay in memory only for the connect call.

use std::time::Duration;

use chrono::Local;
use fenestra_core::store::{default_keys, AuthKind, Profile};
use fenestra_core::{Auth, ConnectError, ConnectOptions, Server, Session};
use gpui::{
    div, prelude::*, px, App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    KeyDownEvent, MouseButton, SharedString, Task, Window,
};

use crate::app::StoreGlobal;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{AppSettings, Theme};
use crate::ui::{self, glyph, icon, io};

pub enum SignInEvent {
    Connected(Server),
}

impl EventEmitter<SignInEvent> for SignIn {}

#[derive(Clone, PartialEq)]
enum Stage {
    Lock,
    Form,
    Connecting(SharedString),
    Trust { fingerprint: String },
}

pub struct SignIn {
    stage: Stage,
    profiles: Vec<Profile>,
    /// None means "Other server".
    selected: Option<usize>,
    host: Entity<TextInput>,
    port: Entity<TextInput>,
    user: Entity<TextInput>,
    key_path: Entity<TextInput>,
    secret: Entity<TextInput>,
    auth: AuthKind,
    remember: bool,
    error: Option<String>,
    changed_key: Option<(String, u16)>,
    focus: FocusHandle,
    _subs: Vec<gpui::Subscription>,
    _task: Option<Task<()>>,
}

impl SignIn {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&crate::updater::model(cx), |_, _, cx| cx.notify())
            .detach();
        let profiles = cx.global::<StoreGlobal>().0.profiles();
        let key_default = default_keys()
            .first()
            .map(|p| p.display().to_string())
            .unwrap_or_else(dirs_home_key);
        let host = cx.new(|cx| TextInput::new(cx).placeholder("Server address, like 203.0.113.10"));
        let port = cx.new(|cx| TextInput::new(cx).with_text("22"));
        let user = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("User name")
                .with_text("root")
        });
        let key_path = cx.new(|cx| TextInput::new(cx).with_text(key_default));
        let secret = cx.new(|cx| {
            TextInput::new(cx)
                .password()
                .placeholder("Key passphrase (if it has one)")
        });
        let mut subs = Vec::new();
        for input in [&host, &port, &user, &key_path, &secret] {
            subs.push(cx.subscribe_in(input, window, |this, _, ev, window, cx| {
                if let InputEvent::Submit = ev {
                    this.connect(false, window, cx);
                }
            }));
        }
        let focus = cx.focus_handle();
        focus.focus(window);
        let mut this = Self {
            stage: Stage::Lock,
            selected: if profiles.is_empty() { None } else { Some(0) },
            profiles,
            host,
            port,
            user,
            key_path,
            secret,
            auth: AuthKind::Key,
            remember: true,
            error: None,
            changed_key: None,
            focus,
            _subs: subs,
            _task: None,
        };
        let sel = this.selected;
        this.select(sel, cx);
        // Keep the lock screen clock ticking.
        this._task = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_secs(15))
                .await;
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                break;
            }
        }));
        this
    }

    fn select(&mut self, i: Option<usize>, cx: &mut Context<Self>) {
        self.selected = i;
        self.error = None;
        self.changed_key = None;
        if let Some(p) = i.and_then(|i| self.profiles.get(i)).cloned() {
            self.host.update(cx, |t, cx| t.set_text(p.host.clone(), cx));
            self.port
                .update(cx, |t, cx| t.set_text(p.port.to_string(), cx));
            self.user.update(cx, |t, cx| t.set_text(p.user.clone(), cx));
            if !p.key_path.is_empty() {
                self.key_path
                    .update(cx, |t, cx| t.set_text(p.key_path.clone(), cx));
            }
            self.set_auth(p.auth, cx);
        } else {
            self.host.update(cx, |t, cx| t.set_text("", cx));
            self.port.update(cx, |t, cx| t.set_text("22", cx));
        }
        cx.notify();
    }

    fn set_auth(&mut self, kind: AuthKind, cx: &mut Context<Self>) {
        self.auth = kind;
        let placeholder = match kind {
            AuthKind::Key => "Key passphrase (if it has one)",
            AuthKind::Password => "Password",
        };
        self.secret.update(cx, |t, cx| {
            t.set_text("", cx);
            t.set_placeholder(placeholder, cx);
        });
        cx.notify();
    }

    fn unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.stage == Stage::Lock {
            self.stage = Stage::Form;
            let target = if self.host.read(cx).text().is_empty() {
                &self.host
            } else {
                &self.secret
            };
            let handle = target.focus_handle(cx);
            // After this click has finished moving focus.
            window.defer(cx, move |window, _| handle.focus(window));
            cx.notify();
        }
    }

    fn connect(&mut self, accept_new: bool, window: &mut Window, cx: &mut Context<Self>) {
        let host = self.host.read(cx).text().trim().to_string();
        let user = self.user.read(cx).text().trim().to_string();
        let port: u16 = self.port.read(cx).text().trim().parse().unwrap_or(22);
        let secret = self.secret.read(cx).text().to_string();
        if host.is_empty() || user.is_empty() {
            self.error = Some("Type the server address and a user name.".into());
            cx.notify();
            return;
        }
        let key_path = self.key_path.read(cx).text().trim().to_string();
        let auth = match self.auth {
            AuthKind::Key => Auth::KeyFile {
                path: expand_home(&key_path).into(),
                passphrase: (!secret.is_empty()).then(|| secret.clone()),
            },
            AuthKind::Password => {
                if secret.is_empty() {
                    self.error = Some("Type the password.".into());
                    cx.notify();
                    return;
                }
                Auth::Password(secret.clone())
            }
        };
        let store = cx.global::<StoreGlobal>().0.clone();
        let mut opts = ConnectOptions::new(host.clone(), port, user.clone(), auth);
        opts.known_fingerprint = store.known_host(&host, port);
        opts.accept_new_host = accept_new;
        self.error = None;
        self.changed_key = None;
        self.stage = Stage::Connecting("Connecting".into());
        cx.notify();

        let profile = Profile {
            name: host.clone(),
            host: host.clone(),
            port,
            user: user.clone(),
            auth: self.auth,
            key_path: if self.auth == AuthKind::Key {
                key_path
            } else {
                String::new()
            },
            last_used: now(),
        };
        let remember = self.remember;
        let fut = io(cx, async move {
            let session = Session::connect(opts).await?;
            let server = Server::open(session)
                .await
                .map_err(|e| ConnectError::Other(e.to_string()))?;
            Ok::<_, ConnectError>(server)
        });
        let _ = window;
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = fut.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(server)) => {
                        let fp = server.session.fingerprint().to_string();
                        let _ = store.trust_host(&host, port, &fp);
                        if remember {
                            let _ = store.save_profile(profile.clone());
                        }
                        this.stage = Stage::Connecting("Welcome".into());
                        cx.emit(SignInEvent::Connected(server));
                    }
                    Ok(Err(ConnectError::UnknownHost { fingerprint })) => {
                        this.stage = Stage::Trust { fingerprint };
                    }
                    Ok(Err(e @ ConnectError::HostKeyChanged { .. })) => {
                        this.stage = Stage::Form;
                        this.error = Some(e.to_string());
                        this.changed_key = Some((host.clone(), port));
                    }
                    Ok(Err(e)) => {
                        this.stage = Stage::Form;
                        this.error = Some(e.to_string());
                    }
                    Err(e) => {
                        this.stage = Stage::Form;
                        this.error = Some(e.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn forget(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some(p) = self.profiles.get(i).cloned() {
            let _ = cx.global::<StoreGlobal>().0.remove_profile(&p.id());
            self.profiles.remove(i);
            let next = if self.profiles.is_empty() {
                None
            } else {
                Some(0)
            };
            self.select(next, cx);
        }
    }
}

fn dirs_home_key() -> String {
    "~/.ssh/id_ed25519".into()
}

fn expand_home(p: &str) -> String {
    if let Some(rest) = p.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
            return format!("{}/{}", home.to_string_lossy(), rest);
        }
    }
    p.to_string()
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl Render for SignIn {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.global::<Theme>().clone();
        let wallpaper = cx.global::<AppSettings>().wallpaper.clone();
        let white = gpui::rgb(0xffffff);
        let now = Local::now();

        let mut root = div()
            .id("signin")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .overflow_hidden()
            .text_color(white)
            .on_key_down(cx.listener(|this, _: &KeyDownEvent, window, cx| this.unlock(window, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.unlock(window, cx)),
            )
            .child(
                gpui::img(crate::assets::image(&format!("wall:{wallpaper}")))
                    .absolute()
                    .size_full()
                    .object_fit(gpui::ObjectFit::Cover),
            );

        if self.stage == Stage::Lock {
            return root
                .child(div().absolute().size_full().bg(gpui::rgba(0x00000033)))
                .child(
                    div()
                        .absolute()
                        .top(px(110.))
                        .w_full()
                        .flex()
                        .flex_col()
                        .items_center()
                        .child(
                            div()
                                .text_size(px(96.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(now.format("%-I:%M").to_string()),
                        )
                        .child(
                            div()
                                .text_size(px(24.))
                                .child(now.format("%A, %B %-d").to_string()),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .bottom(px(40.))
                        .w_full()
                        .flex()
                        .justify_center()
                        .text_size(px(13.))
                        .text_color(gpui::rgba(0xffffffcc))
                        .child("Click or press any key to sign in to a server"),
                );
        }

        root = root.child(div().absolute().size_full().bg(gpui::rgba(0x0000005c)));
        let center = div()
            .absolute()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(16.));

        let name: SharedString = match self.selected.and_then(|i| self.profiles.get(i)) {
            Some(p) => format!("{}@{}", p.user, p.host).into(),
            None => "Other server".into(),
        };

        let body = match &self.stage {
            Stage::Connecting(msg) => div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(18.))
                .child(icon("user", 192.))
                .child(
                    div()
                        .text_size(px(28.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name),
                )
                .child(spinner_dots(&t))
                .child(div().text_size(px(20.)).child(msg.clone())),
            Stage::Trust { fingerprint } => {
                let fp = fingerprint.clone();
                div()
                    .w(px(460.))
                    .p(px(24.))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .rounded(px(8.))
                    .bg(t.window)
                    .text_color(t.text)
                    .border_1()
                    .border_color(t.stroke_strong)
                    .child(div().flex().items_center().gap(px(10.)).child(glyph("shield", 22., t.accent)).child(
                        div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child("Trust this server?"),
                    ))
                    .child(div().text_size(px(14.)).text_color(t.text_muted).child(
                        "This is the first time Fenestra is connecting to this server. If you set it up yourself, its key should match the one below (run ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub on the server to see it).",
                    ))
                    .child(
                        div()
                            .p(px(10.))
                            .rounded(px(4.))
                            .bg(t.card)
                            .font_family(crate::text_input::mono_font_family())
                            .text_size(px(12.))
                            .child(fp),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .justify_end()
                            .child(ui::accent_button("trust-yes", "Trust and connect", &t).on_click(cx.listener(|this, _, w, cx| this.connect(true, w, cx))))
                            .child(ui::button("trust-no", "Cancel", &t).on_click(cx.listener(|this, _, _, cx| {
                                this.stage = Stage::Form;
                                cx.notify();
                            }))),
                    )
            }
            _ => self.render_form(name, &t, window, cx),
        };

        root = root.child(center.child(body));

        // Saved servers, bottom-left, like other accounts.
        let hover = gpui::rgba(0xffffff1f);
        let mut list = div()
            .absolute()
            .left(px(24.))
            .bottom(px(24.))
            .flex()
            .flex_col()
            .gap(px(2.));
        for (i, p) in self.profiles.iter().enumerate() {
            let sel = self.selected == Some(i);
            list = list.child(
                div()
                    .id(("profile", i))
                    .w(px(260.))
                    .h(px(52.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .rounded(px(4.))
                    .when(sel, |d| d.bg(gpui::rgba(0xffffff2e)))
                    .hover(move |s| s.bg(hover))
                    .child(icon("server", 32.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(14.)).child(p.host.clone()))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(gpui::rgba(0xffffffb3))
                                    .child(format!("{} · port {}", p.user, p.port)),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.stage = Stage::Form;
                        this.select(Some(i), cx)
                    })),
            );
        }
        list = list.child(
            div()
                .id("profile-other")
                .w(px(260.))
                .h(px(52.))
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(12.))
                .rounded(px(4.))
                .when(self.selected.is_none(), |d| d.bg(gpui::rgba(0xffffff2e)))
                .hover(move |s| s.bg(hover))
                .child(icon("user", 32.))
                .child(div().text_size(px(14.)).child("Other server"))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.stage = Stage::Form;
                    this.select(None, cx);
                    this.host.focus_handle(cx).focus(window);
                })),
        );
        root = root.child(list);

        root.child(
            div()
                .absolute()
                .right(px(24.))
                .bottom(px(24.))
                .flex()
                .gap(px(8.))
                .when(
                    crate::updater::model(cx).read(cx).available().is_some(),
                    |d| {
                        d.child(
                            div()
                                .id("signin-update")
                                .h(px(40.))
                                .px(px(12.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .rounded(px(4.))
                                .hover(move |s| s.bg(hover))
                                .text_color(white)
                                .child(glyph("update", 18., white))
                                .child("Update available")
                                .on_click(|_, _, cx: &mut App| crate::updater::open_window(cx)),
                        )
                    },
                )
                .child(
                    div()
                        .id("quit")
                        .size(px(40.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .hover(move |s| s.bg(hover))
                        .child(glyph("power", 20., white))
                        .on_click(|_, _, cx: &mut App| cx.quit()),
                ),
        )
    }
}

impl SignIn {
    fn render_form(
        &self,
        name: SharedString,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let other = self.selected.is_none();
        let field = |input: &Entity<TextInput>, window: &Window, cx: &App| {
            div()
                .w(px(300.))
                .text_color(t.text)
                .child(ui::text_box(input, window, cx))
        };
        let mut form = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(12.))
            .child(icon(if other { "user" } else { "server" }, 192.))
            .child(
                div()
                    .text_size(px(28.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .pb(px(8.))
                    .child(name),
            );

        if other {
            form = form.child(field(&self.host, window, cx)).child(
                div()
                    .w(px(300.))
                    .flex()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .text_color(t.text)
                            .child(ui::text_box(&self.user, window, cx)),
                    )
                    .child(
                        div()
                            .w(px(80.))
                            .text_color(t.text)
                            .child(ui::text_box(&self.port, window, cx)),
                    ),
            );
        }
        if self.auth == AuthKind::Key {
            form = form.child(field(&self.key_path, window, cx));
        }
        let go = div()
            .id("go")
            .size(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .bg(t.accent)
            .child(glyph("arrow-right", 16., t.on_accent))
            .on_click(cx.listener(|this, _, w, cx| this.connect(false, w, cx)));
        form = form.child(
            div()
                .w(px(300.))
                .relative()
                .text_color(t.text)
                .child(ui::text_box(&self.secret, window, cx).pr(px(40.)))
                .child(div().absolute().right(px(3.)).top(px(2.)).child(go)),
        );

        if let Some(err) = &self.error {
            form = form.child(
                div()
                    .w(px(320.))
                    .text_size(px(13.))
                    .text_center()
                    .text_color(gpui::rgb(0xffd0d0))
                    .child(err.clone()),
            );
        }
        if let Some((host, port)) = self.changed_key.clone() {
            form = form.child(
                div()
                    .id("forget-key")
                    .text_size(px(12.))
                    .underline()
                    .cursor_pointer()
                    .child("I rebuilt this server. Forget its old key.")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let _ = cx.global::<StoreGlobal>().0.forget_host(&host, port);
                        this.changed_key = None;
                        this.error =
                            Some("Old key forgotten. Connect again to check the new one.".into());
                        cx.notify();
                    })),
            );
        }

        let hover = gpui::rgba(0xffffff1f);
        let option = |id: &'static str, g: &'static str, on: bool| {
            div()
                .id(id)
                .size(px(44.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .border_1()
                .border_color(if on {
                    gpui::rgba(0xffffffcc)
                } else {
                    gpui::rgba(0xffffff00)
                })
                .hover(move |s| s.bg(hover))
                .child(glyph(g, 22., gpui::rgb(0xffffff)))
        };
        form = form
            .child(div().pt(px(6.)).text_size(px(13.)).child("Sign-in options"))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        option("opt-key", "key", self.auth == AuthKind::Key).on_click(
                            cx.listener(|this, _, _, cx| this.set_auth(AuthKind::Key, cx)),
                        ),
                    )
                    .child(
                        option("opt-pw", "password", self.auth == AuthKind::Password).on_click(
                            cx.listener(|this, _, _, cx| this.set_auth(AuthKind::Password, cx)),
                        ),
                    ),
            )
            .child(
                div()
                    .id("remember")
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(13.))
                    .cursor_pointer()
                    .child(
                        div()
                            .size(px(18.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .border_1()
                            .border_color(gpui::rgba(0xffffffcc))
                            .when(self.remember, |d| {
                                d.bg(t.accent).child(glyph("check", 14., t.on_accent))
                            }),
                    )
                    .child("Remember this server (never the password)")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.remember = !this.remember;
                        cx.notify();
                    })),
            );
        if let Some(i) = self.selected {
            form = form.child(
                div()
                    .id("forget-profile")
                    .text_size(px(12.))
                    .text_color(gpui::rgba(0xffffffb3))
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .child("Remove this server from the list")
                    .on_click(cx.listener(move |this, _, _, cx| this.forget(i, cx))),
            );
        }
        form
    }
}

/// The five dots Windows shows while it signs in, here as a gentle pulse.
fn spinner_dots(_t: &Theme) -> impl IntoElement {
    use gpui::{Animation, AnimationExt};
    div().flex().gap(px(8.)).children((0..5).map(|i| {
        div()
            .size(px(6.))
            .rounded_full()
            .bg(gpui::rgb(0xffffff))
            .with_animation(
                ("dot", i as u32),
                Animation::new(Duration::from_millis(1400)).repeat(),
                move |d, delta| {
                    let phase = (delta * 5.0 - i as f32 * 0.6).rem_euclid(5.0);
                    let alpha = if phase < 1.0 {
                        0.35 + 0.65 * (1.0 - (phase - 0.5).abs() * 2.0)
                    } else {
                        0.35
                    };
                    d.opacity(alpha)
                },
            )
    }))
}
