//! Settings: the server's system details, storage, network, installed apps,
//! accounts, time and updates, plus how Fenestra looks.

use fenestra_core::parse::{human_bytes, human_uptime, Address, Disk, Login, Package, Upgrade};
use gpui::{
    div, prelude::*, px, App, Context, Entity, FocusHandle, Focusable, FontWeight, SharedString,
    Window,
};

use crate::desktop::{AppCtx, Dialog, Launch, ToastKind};
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{AppSettings, Theme, ACCENTS, WALLPAPERS};
use crate::ui::{self, bar, button, card, glyph, icon, io, theme, toggle};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    System,
    Storage,
    Network,
    Personalization,
    Apps,
    Accounts,
    Time,
    Update,
    Ai,
}

impl Page {
    const ALL: [Page; 9] = [
        Page::System,
        Page::Storage,
        Page::Network,
        Page::Personalization,
        Page::Apps,
        Page::Accounts,
        Page::Time,
        Page::Update,
        Page::Ai,
    ];

    fn name(self) -> &'static str {
        match self {
            Page::System => "System",
            Page::Storage => "Storage",
            Page::Network => "Network & internet",
            Page::Personalization => "Personalization",
            Page::Apps => "Apps",
            Page::Accounts => "Accounts",
            Page::Time => "Time & language",
            Page::Update => "Ubuntu Update",
            Page::Ai => "AI assistant",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Page::System => "system",
            Page::Storage => "drive",
            Page::Network => "network",
            Page::Personalization => "personalize",
            Page::Apps => "packages",
            Page::Accounts => "accounts",
            Page::Time => "time",
            Page::Update => "update",
            Page::Ai => "assistant",
        }
    }
}

pub struct SettingsApp {
    ctx: AppCtx,
    page: Page,
    disks: Option<Vec<Disk>>,
    addresses: Option<Vec<Address>>,
    packages: Option<Vec<Package>>,
    upgrades: Option<Vec<Upgrade>>,
    installing: bool,
    logins: Option<Vec<Login>>,
    clock: Option<String>,
    checking: bool,
    find: Entity<TextInput>,
    app_search: Entity<TextInput>,
    ai_name: Entity<TextInput>,
    ai_dir: Entity<TextInput>,
    openai_key: Entity<TextInput>,
    openai_note: Option<String>,
    /// How wide the window was last drawn: narrow windows fold the
    /// navigation to icons, as Windows 11's Settings does.
    width: std::rc::Rc<std::cell::Cell<f32>>,
    focus: FocusHandle,
    _subs: Vec<gpui::Subscription>,
}

impl SettingsApp {
    pub fn new(
        ctx: AppCtx,
        page: Option<Page>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let find = cx.new(|cx| TextInput::new(cx).placeholder("Find a setting"));
        let app_search = cx.new(|cx| TextInput::new(cx).placeholder("Search installed apps"));
        let (name_now, dir_now) = {
            let s = cx.global::<crate::theme::AppSettings>();
            (
                s.assistant_name.clone(),
                s.assistant_dir.clone().unwrap_or_default(),
            )
        };
        let ai_name = cx.new(|cx| {
            let mut i = TextInput::new(cx).placeholder("Atlas");
            i.set_text(name_now, cx);
            i
        });
        let home = ctx.server.home.clone();
        let ai_dir = cx.new(|cx| {
            let mut i = TextInput::new(cx).placeholder(home);
            i.set_text(dir_now, cx);
            i
        });
        let openai_key = cx.new(|cx| TextInput::new(cx).placeholder("sk-…").password());
        let subs = vec![
            cx.subscribe(&openai_key, |this: &mut Self, _, ev, cx| {
                if let InputEvent::Submit = ev {
                    this.save_openai_key(cx);
                }
            }),
            cx.subscribe(&ai_name, |_, input, ev, cx| {
                if let InputEvent::Changed | InputEvent::Submit = ev {
                    let n: String = input.read(cx).text().trim().chars().take(24).collect();
                    crate::app::update_settings(cx, |s| s.assistant_name = n);
                }
            }),
            cx.subscribe(&ai_dir, |_, input, ev, cx| {
                if let InputEvent::Changed | InputEvent::Submit = ev {
                    let d = input.read(cx).text().trim().to_string();
                    crate::app::update_settings(cx, |s| {
                        s.assistant_dir = d.starts_with('/').then_some(d)
                    });
                }
            }),
            cx.subscribe(&find, |this: &mut Self, input, ev, cx| {
                if let InputEvent::Submit | InputEvent::Changed = ev {
                    let q = input.read(cx).text().to_lowercase();
                    if let Some(p) = Page::ALL
                        .iter()
                        .find(|p| !q.is_empty() && p.name().to_lowercase().contains(&q))
                    {
                        this.go(*p, cx);
                    }
                }
            }),
            cx.subscribe(&app_search, |_, _, _, cx| cx.notify()),
            cx.observe(&ctx.monitor, |_, _, cx| cx.notify()),
        ];
        let mut this = Self {
            ctx,
            page: Page::System,
            disks: None,
            addresses: None,
            packages: None,
            upgrades: None,
            installing: false,
            logins: None,
            clock: None,
            checking: false,
            find,
            app_search,
            ai_name,
            ai_dir,
            openai_key,
            openai_note: None,
            width: Default::default(),
            focus: cx.focus_handle(),
            _subs: subs,
        };
        this.go(page.unwrap_or(Page::System), cx);
        this
    }

    fn go(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        let s = self.ctx.server.clone();
        match page {
            Page::System | Page::Storage if self.disks.is_none() => {
                let fut = io(cx, async move { s.disks().await });
                cx.spawn(async move |this, cx| {
                    if let Ok(Ok(v)) = fut.await {
                        let _ = this.update(cx, |t, cx| {
                            t.disks = Some(v);
                            cx.notify();
                        });
                    }
                })
                .detach();
            }
            Page::Network if self.addresses.is_none() => {
                let fut = io(cx, async move { s.addresses().await });
                cx.spawn(async move |this, cx| {
                    if let Ok(Ok(v)) = fut.await {
                        let _ = this.update(cx, |t, cx| {
                            t.addresses = Some(v);
                            cx.notify();
                        });
                    }
                })
                .detach();
            }
            Page::Apps if self.packages.is_none() => {
                let fut = io(cx, async move { s.packages().await });
                cx.spawn(async move |this, cx| {
                    if let Ok(Ok(v)) = fut.await {
                        let _ = this.update(cx, |t, cx| {
                            t.packages = Some(v);
                            cx.notify();
                        });
                    }
                })
                .detach();
            }
            Page::Accounts if self.logins.is_none() => {
                let fut = io(cx, async move { s.logins().await });
                cx.spawn(async move |this, cx| {
                    if let Ok(Ok(v)) = fut.await {
                        let _ = this.update(cx, |t, cx| {
                            t.logins = Some(v);
                            cx.notify();
                        });
                    }
                })
                .detach();
            }
            Page::Time => {
                let fut = io(cx, async move { s.clock().await });
                cx.spawn(async move |this, cx| {
                    if let Ok(Ok(v)) = fut.await {
                        let _ = this.update(cx, |t, cx| {
                            t.clock = Some(v);
                            cx.notify();
                        });
                    }
                })
                .detach();
            }
            Page::Update if self.upgrades.is_none() => self.check_updates(false, cx),
            _ => {}
        }
        cx.notify();
    }

    fn check_updates(&mut self, refresh: bool, cx: &mut Context<Self>) {
        self.checking = true;
        let s = self.ctx.server.clone();
        let ctx = self.ctx.clone();
        cx.spawn(async move |this, cx| {
            let mut note = None;
            if refresh {
                let r = ui::admin(&ctx, "Download the latest package lists", cx, || {
                    let s = s.clone();
                    async move { s.refresh_package_lists().await }
                })
                .await;
                if let Err(e) = r {
                    note = Some(e.to_string());
                }
            }
            let s2 = s.clone();
            let list = cx
                .update(|cx| io(cx, async move { s2.upgrades().await }))
                .ok();
            let list = match list {
                Some(f) => f.await.ok().and_then(|r| r.ok()),
                None => None,
            };
            let _ = this.update(cx, |t, cx| {
                t.checking = false;
                if let Some(v) = list {
                    t.upgrades = Some(v);
                }
                if let Some(n) = note {
                    ctx.toast(
                        ToastKind::Info,
                        "Showed the last list Ubuntu downloaded",
                        n,
                        cx,
                    );
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn install_updates(&mut self, cx: &mut Context<Self>) {
        let s = self.ctx.server.clone();
        let ctx = self.ctx.clone();
        self.installing = true;
        cx.spawn(async move |this, cx| {
            let res = ui::admin(&ctx, "Install all available updates", cx, || {
                let s = s.clone();
                async move { s.upgrade_all().await }
            })
            .await;
            let _ = this.update(cx, |t, cx| {
                t.installing = false;
                match res {
                    Ok(()) => {
                        ctx.toast(
                            ToastKind::Success,
                            "Updates installed",
                            "The server is up to date.",
                            cx,
                        );
                        t.check_updates(false, cx);
                    }
                    Err(e) if ui::is_cancelled(&e) => {}
                    Err(e) => {
                        ctx.toast(ToastKind::Error, "Updates didn't finish", e.to_string(), cx)
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn rename_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let server = self.ctx.server.clone();
        let ctx = self.ctx.clone();
        let d = Dialog::prompt(
            "Rename this server",
            "The new name shows after the next restart in some places. Use letters, numbers and dashes.",
            &self.ctx.server.info.hostname,
            "Rename",
            cx,
            move |name, _, cx| {
                let s = server.clone();
                let ctx = ctx.clone();
                cx.spawn(async move |cx| {
                    let res = ui::admin(&ctx, "Rename this server", cx, || {
                        let (s, name) = (s.clone(), name.clone());
                        async move { s.set_hostname(&name).await }
                    })
                    .await;
                    let _ = cx.update(|cx| match res {
                        Ok(()) => ctx.toast(ToastKind::Success, "Server renamed", "Sign out and back in to see the new name everywhere.", cx),
                        Err(e) if ui::is_cancelled(&e) => {}
                        Err(e) => ctx.toast(ToastKind::Error, "Couldn't rename it", e.to_string(), cx),
                    });
                })
                .detach();
            },
        );
        self.ctx.dialog(d, window, cx);
    }
}

impl Focusable for SettingsApp {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SettingsApp {
    fn save_openai_key(&mut self, cx: &mut Context<Self>) {
        let key = self.openai_key.read(cx).text().trim().to_string();
        if !key.starts_with("sk-") || key.len() < 20 {
            self.openai_note =
                Some("That doesn't look like an OpenAI API key. It starts with sk-.".into());
            cx.notify();
            return;
        }
        let saved = crate::secrets::set(crate::secrets::Key::OpenAi, &key, true);
        self.openai_note = (!saved).then(|| {
            "This computer's secret store couldn't keep the key, so it's kept only until Fenestra closes."
                .to_string()
        });
        self.openai_key.update(cx, |i, cx| i.set_text("", cx));
        cx.notify();
    }

    fn ai(&self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let key = crate::secrets::api_key();
        let field = |title: &'static str,
                     sub: &'static str,
                     input: &Entity<TextInput>,
                     window: &mut Window,
                     cx: &mut Context<Self>| {
            card(t)
                .px(px(16.))
                .py(px(12.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(div().text_size(px(14.)).child(title))
                .child(div().text_size(px(12.)).text_color(t.text_muted).child(sub))
                .child(div().w(px(360.)).child(ui::text_box(input, window, cx)))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(ui::section_title("Assistant", t))
            .child(field(
                "Name",
                "What the assistant on the taskbar is called. Press Ctrl+Space to open it.",
                &self.ai_name,
                window,
                cx,
            ))
            .child(field(
                "Working folder",
                "Where Claude Code starts on the server. Leave empty for your home folder.",
                &self.ai_dir,
                window,
                cx,
            ))
            .child(div().pt(px(16.)).child(ui::section_title("Voice", t)))
            .child(self.voice_settings(t, window, cx))
            .child(div().pt(px(16.)).child(ui::section_title("Claude app", t)))
            .child(
                row(
                    t,
                    "shield",
                    match &key {
                        Some(k) => format!("API key {} on this computer", crate::secrets::masked(k)),
                        None => "No API key yet".to_string(),
                    },
                    "Kept on this computer. The Claude app sends it only to Anthropic. The assistant passes it to the server only if you choose \"Use your API key\" there.",
                )
                .when(key.is_some(), |d| {
                    d.child(
                        button("ai-forget", "Forget key", t).on_click(cx.listener(|_, _, _, cx| {
                            crate::secrets::forget_api_key();
                            cx.notify();
                        })),
                    )
                })
                .when(key.is_none(), |d| {
                    let ctx = self.ctx.clone();
                    d.child(button("ai-open", "Open Claude", t).on_click(move |_, window, cx| {
                        ctx.open(crate::desktop::Launch::Claude, window, cx)
                    }))
                }),
            )
    }
}

impl SettingsApp {
    fn voice_settings(
        &self,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        use crate::secrets::{self, Key};
        let s = cx.global::<AppSettings>().clone();
        let key = secrets::get(Key::OpenAi);
        let lang = match s.voice_language.as_str() {
            "hi" => "Hindi",
            "en" => "English",
            _ => "Detect",
        };
        let voice = if s.voice.is_empty() {
            fenestra_core::voice::DEFAULT_VOICE.to_string()
        } else {
            s.voice.clone()
        };
        let switch_row =
            |id: &'static str,
             title: &'static str,
             sub: &'static str,
             on: bool,
             f: fn(&mut AppSettings)| {
                row(t, "dot", title, sub).child(
                    div().id(id).cursor_pointer().child(toggle(on, t)).on_click(
                        cx.listener(move |_, _, _, cx| crate::app::update_settings(cx, f)),
                    ),
                )
            };
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(match &key {
                Some(k) => row(
                    t,
                    "mic",
                    format!("OpenAI key {} for Whisper and the voice", secrets::masked(k)),
                    "What you say goes from this computer to OpenAI to be written down, and replies come back as speech. Nothing is saved, and none of it goes to your server.",
                )
                .child(button("openai-forget", "Forget key", t).on_click(cx.listener(|_, _, _, cx| {
                    crate::secrets::forget(crate::secrets::Key::OpenAi);
                    cx.notify();
                })))
                .into_any_element(),
                None => card(t)
                    .px(px(16.))
                    .py(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(div().text_size(px(14.)).child("OpenAI API key, to talk to the assistant"))
                    .child(div().text_size(px(12.)).text_color(t.text_muted).child(
                        "Whisper writes down what you say, and OpenAI's voice reads replies out loud. The key is kept in this computer's secret store and sent only to OpenAI. Audio is never saved and never sent to your server.",
                    ))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(div().w(px(360.)).child(ui::text_box(&self.openai_key, window, cx)))
                            .child(button("openai-save", "Save", t).on_click(cx.listener(|this, _, _, cx| this.save_openai_key(cx)))),
                    )
                    .when_some(self.openai_note.clone(), |d, n| {
                        d.child(div().text_size(px(12.)).text_color(t.warning).child(n))
                    })
                    .into_any_element(),
            })
            .child(switch_row("voice-speak", "Speak replies", "Read the assistant's answers out loud.", s.speak_replies, |s| s.speak_replies = !s.speak_replies))
            .child(switch_row("voice-hands", "Hands-free", "After each reply, listen again without pressing the mic.", s.hands_free, |s| s.hands_free = !s.hands_free))
            .child(
                row(t, "person", "Voice", "How the assistant sounds. It adjusts its tone to how you seem to feel.").child(
                    button("voice-pick", SharedString::from(capitalize(&voice)), t).on_click(cx.listener(|_, _, _, cx| {
                        crate::app::update_settings(cx, |s| {
                            let all = fenestra_core::voice::VOICES;
                            let i = all.iter().position(|v| *v == s.voice).unwrap_or(0);
                            s.voice = all[(i + 1) % all.len()].to_string();
                        })
                    })),
                ),
            )
            .child(
                row(t, "globe", "Language you speak", "Whisper can detect it, or you can pick one for better accuracy.").child(
                    button("voice-lang", lang, t).on_click(cx.listener(|_, _, _, cx| {
                        crate::app::update_settings(cx, |s| {
                            s.voice_language = match s.voice_language.as_str() {
                                "" => "hi".into(),
                                "hi" => "en".into(),
                                _ => String::new(),
                            }
                        })
                    })),
                ),
            )
            .child(row(t, "info", "Shortcuts", "Ctrl+Space opens the assistant. Ctrl+Shift+Space opens it and starts listening.").into_any_element())
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

fn row(
    t: &Theme,
    g: &str,
    title: impl Into<SharedString>,
    sub: impl Into<SharedString>,
) -> gpui::Div {
    card(t)
        .min_h(px(68.))
        .px(px(16.))
        .py(px(10.))
        .flex()
        .items_center()
        .gap(px(16.))
        .child(glyph(g, 20., t.text))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().text_size(px(14.)).child(title.into()))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(t.text_muted)
                        .child(sub.into()),
                ),
        )
}

impl Render for SettingsApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let hover = t.hover;
        let info = self.ctx.server.info.clone();
        let narrow = self.width.get() > 0. && self.width.get() < 900.;
        let nav = div()
            .w(px(if narrow { 64. } else { 300. }))
            .flex_none()
            .px(px(16.))
            .py(px(8.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .py(px(12.))
                    .child(icon("user", if narrow { 32. } else { 64. }))
                    .when(!narrow, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_size(px(16.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(info.user.clone()),
                                )
                                .child(div().text_size(px(12.)).text_color(t.text_muted).child(
                                    format!(
                                        "{} · {}",
                                        info.hostname,
                                        self.ctx.server.session.host()
                                    ),
                                )),
                        )
                    }),
            )
            .when(!narrow, |d| {
                d.child(
                    div()
                        .w(px(268.))
                        .pb(px(8.))
                        .child(ui::text_box(&self.find, window, cx)),
                )
            })
            .children(Page::ALL.iter().map(|p| {
                let p = *p;
                let active = self.page == p;
                div()
                    .id(p.name())
                    .h(px(38.))
                    .px(px(12.))
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .rounded(px(4.))
                    .text_size(px(14.))
                    .when(active, |d| d.bg(t.selected))
                    .hover(move |s| s.bg(hover))
                    .when(active, |d| {
                        d.child(
                            div()
                                .absolute()
                                .left_0()
                                .top(px(11.))
                                .w(px(3.))
                                .h(px(16.))
                                .rounded_full()
                                .bg(t.accent),
                        )
                    })
                    .child(icon(p.icon(), 18.))
                    .when(!narrow, |d| d.child(p.name()))
                    .on_click(cx.listener(move |this, _, _, cx| this.go(p, cx)))
            }));

        let content = match self.page {
            Page::System => self.system(&t, cx).into_any_element(),
            Page::Storage => self.storage(&t).into_any_element(),
            Page::Network => self.network(&t, cx).into_any_element(),
            Page::Personalization => self.personalization(&t, cx).into_any_element(),
            Page::Apps => self.apps(&t, window, cx).into_any_element(),
            Page::Accounts => self.accounts(&t).into_any_element(),
            Page::Time => self.time(&t).into_any_element(),
            Page::Update => self.update(&t, cx).into_any_element(),
            Page::Ai => self.ai(&t, window, cx).into_any_element(),
        };

        let width = self.width.clone();
        let me = cx.entity().downgrade();
        div()
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .flex()
            .bg(t.window)
            .child(
                gpui::canvas(
                    move |b, _, cx| {
                        let w = f32::from(b.size.width);
                        let was_narrow = width.get() > 0. && width.get() < 900.;
                        width.set(w);
                        if was_narrow != (w < 900.) {
                            let me = me.clone();
                            cx.defer(move |cx| {
                                let _ = me.update(cx, |_, cx| cx.notify());
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(nav)
            .child(
                div()
                    .id("settings-page")
                    .flex_1()
                    .min_w_0()
                    .overflow_y_scroll()
                    .px(px(36.))
                    .py(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .pb(px(20.))
                            .text_size(px(28.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.page.name()),
                    )
                    .child(content),
            )
    }
}

impl SettingsApp {
    fn system(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let info = &self.ctx.server.info;
        let m = self.ctx.monitor.read(cx);
        let root_disk = self
            .disks
            .as_ref()
            .and_then(|d| d.iter().find(|d| d.mount == "/"))
            .cloned();
        let spec = |label: &str, value: String| {
            div()
                .flex()
                .py(px(4.))
                .text_size(px(14.))
                .gap(px(12.))
                .child(
                    div()
                        .w(px(150.))
                        .flex_none()
                        .text_color(t.text_muted)
                        .child(label.to_string()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(value),
                )
        };
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                card(t)
                    .p(px(20.))
                    .flex()
                    .items_center()
                    .gap(px(20.))
                    .child(icon("server", 80.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(info.hostname.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .text_color(t.text_muted)
                                    .child(format!("{} {}", info.os_name, info.os_version)),
                            ),
                    )
                    .child(
                        ui::button("rename-server", "Rename", t)
                            .on_click(cx.listener(|this, _, w, cx| this.rename_server(w, cx))),
                    ),
            )
            .when_some(root_disk, |d, disk| {
                d.child(
                    row(
                        t,
                        "disk",
                        "Storage",
                        format!(
                            "{} used of {}",
                            human_bytes(disk.used),
                            human_bytes(disk.size)
                        ),
                    )
                    .child(div().w(px(200.)).child(bar(
                        disk.used as f32 / disk.size.max(1) as f32,
                        t.accent,
                        t,
                    ))),
                )
            })
            .child(row(t, "clock", "Up time", human_uptime(m.uptime())))
            .child(
                card(t)
                    .mt(px(16.))
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .pb(px(8.))
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Device specifications"),
                    )
                    .child(spec("Server name", info.hostname.clone()))
                    .child(spec(
                        "Processor",
                        format!("{} ({} cores)", info.cpu_model, info.cpu_count),
                    ))
                    .child(spec("Installed RAM", human_bytes(info.mem_total)))
                    .child(spec("System type", info.arch.clone()))
                    .child(spec("Kernel", info.kernel.clone()))
                    .child(spec(
                        "Address",
                        format!(
                            "{}:{}",
                            self.ctx.server.session.host(),
                            self.ctx.server.session.port()
                        ),
                    ))
                    .child(spec(
                        "Host key",
                        self.ctx.server.session.fingerprint().to_string(),
                    )),
            )
    }

    fn storage(&self, t: &Theme) -> impl IntoElement {
        let Some(disks) = &self.disks else {
            return div().text_color(t.text_muted).child("Reading disks…");
        };
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .children(disks.iter().map(|d| {
                let frac = d.used as f32 / d.size.max(1) as f32;
                let color = if frac > 0.9 { t.danger } else { t.accent };
                card(t)
                    .p(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .child(icon("drive", 40.))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex()
                                    .justify_between()
                                    .text_size(px(14.))
                                    .child(format!("{}  ({}, {})", d.mount, d.device, d.fs_type))
                                    .child(div().text_color(t.text_muted).child(format!(
                                        "{} free of {}",
                                        human_bytes(d.available),
                                        human_bytes(d.size)
                                    ))),
                            )
                            .child(bar(frac, color, t)),
                    )
            }))
    }

    fn network(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.ctx.monitor.read(cx);
        let mut d =
            div().flex().flex_col().gap(px(4.)).child(
                card(t)
                    .p(px(20.))
                    .flex()
                    .items_center()
                    .gap(px(20.))
                    .child(icon("network", 64.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Connected"),
                            )
                            .child(div().text_size(px(14.)).text_color(t.text_muted).child(
                                format!(
                                    "Receiving {}, sending {}",
                                    ui::rate(m.rates.net_rx),
                                    ui::rate(m.rates.net_tx)
                                ),
                            )),
                    ),
            );
        match &self.addresses {
            None => d = d.child(div().text_color(t.text_muted).child("Reading addresses…")),
            Some(list) => {
                for a in list.iter().filter(|a| a.iface != "lo") {
                    d = d.child(row(
                        t,
                        "ethernet",
                        a.address.clone(),
                        format!("{} · {}", a.iface, a.family),
                    ));
                }
            }
        }
        d
    }

    fn personalization(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let s = cx.global::<AppSettings>().clone();
        let hover = t.hover;
        let wallpapers =
            div()
                .flex()
                .gap(px(12.))
                .children(WALLPAPERS.iter().map(|(key, name)| {
                    let k = key.to_string();
                    let active = s.wallpaper == *key;
                    div()
                        .id(*key)
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .p(px(3.))
                                .rounded(px(8.))
                                .border_2()
                                .border_color(if active {
                                    t.accent
                                } else {
                                    gpui::rgba(0x00000000)
                                })
                                .child(
                                    ui::icon(&format!("thumb:{key}"), 0.)
                                        .w(px(176.))
                                        .h(px(99.))
                                        .rounded(px(5.)),
                                ),
                        )
                        .child(div().text_size(px(12.)).text_center().child(*name))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            let k = k.clone();
                            crate::app::update_settings(cx, move |s| s.wallpaper = k);
                        }))
                }));
        let accents = div()
            .flex()
            .gap(px(8.))
            .children(ACCENTS.iter().enumerate().map(|(i, (name, light, dark))| {
                let c = gpui::rgb(if s.dark { *dark } else { *light });
                let active = s.accent == i;
                div()
                    .id(*name)
                    .size(px(40.))
                    .rounded(px(6.))
                    .bg(c)
                    .border_2()
                    .border_color(if active {
                        t.text
                    } else {
                        gpui::rgba(0x00000000)
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(active, |d| {
                        d.child(glyph(
                            "check",
                            18.,
                            if s.dark {
                                gpui::rgb(0x000000)
                            } else {
                                gpui::rgb(0xffffff)
                            },
                        ))
                    })
                    .on_click(cx.listener(move |_, _, _, cx| {
                        crate::app::update_settings(cx, move |s| s.accent = i)
                    }))
            }));
        let switch_row = |id: &'static str,
                          g: &str,
                          title: &str,
                          sub: &str,
                          on: bool,
                          f: fn(&mut AppSettings)| {
            row(t, g, title.to_string(), sub.to_string())
                .id(id)
                .hover(move |s| s.bg(hover))
                .child(toggle(on, t))
                .on_click(cx.listener(move |_, _, _, cx| crate::app::update_settings(cx, f)))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                card(t)
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(ui::section_title("Background", t))
                    .child(wallpapers),
            )
            .child(switch_row(
                "dark",
                "moon",
                "Dark mode",
                "Change the colors that appear in Fenestra",
                s.dark,
                |s| s.dark = !s.dark,
            ))
            .child(
                card(t)
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(ui::section_title("Accent color", t))
                    .child(accents),
            )
            .child(switch_row(
                "transp",
                "eye",
                "Transparency effects",
                "Let the wallpaper show through the taskbar and menus",
                s.transparency,
                |s| s.transparency = !s.transparency,
            ))
            .child(switch_row(
                "hidden",
                "folder",
                "Show hidden files",
                "Show files that start with a dot in File Explorer",
                s.show_hidden,
                |s| s.show_hidden = !s.show_hidden,
            ))
    }

    fn apps(&self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(list) = &self.packages else {
            return div()
                .text_color(t.text_muted)
                .child("Reading installed apps…");
        };
        let q = self.app_search.read(cx).text().to_lowercase();
        let shown: Vec<&Package> = list
            .iter()
            .filter(|p| {
                q.is_empty() || p.name.contains(&q) || p.summary.to_lowercase().contains(&q)
            })
            .take(300)
            .collect();
        let total: u64 = list.iter().map(|p| p.size).sum();
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .pb(px(8.))
                    .child(
                        div()
                            .w(px(320.))
                            .child(ui::text_box(&self.app_search, window, cx)),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(t.text_muted)
                            .child(format!("{} packages, {}", list.len(), human_bytes(total))),
                    ),
            )
            .children(shown.into_iter().map(|p| {
                card(t)
                    .px(px(16.))
                    .py(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .child(icon("packages", 28.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(14.)).child(p.name.clone()))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(t.text_muted)
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(p.summary.clone()),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(t.text_muted)
                            .child(format!("{}  ·  {}", p.version, human_bytes(p.size))),
                    )
            }))
    }

    fn accounts(&self, t: &Theme) -> impl IntoElement {
        let info = &self.ctx.server.info;
        let mut d = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                card(t)
                    .p(px(20.))
                    .flex()
                    .items_center()
                    .gap(px(20.))
                    .child(icon("user", 72.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(info.user.clone()),
                            )
                            .child(div().text_size(px(14.)).text_color(t.text_muted).child(
                                if info.is_root {
                                    "Administrator (root)"
                                } else {
                                    "Standard user. Admin tasks use sudo."
                                },
                            )),
                    ),
            )
            .child(
                div()
                    .pt(px(16.))
                    .pb(px(4.))
                    .child(ui::section_title("Signed in now", t)),
            );
        match &self.logins {
            None => d = d.child(div().text_color(t.text_muted).child("Reading…")),
            Some(l) if l.is_empty() => {
                d = d.child(
                    div()
                        .text_size(px(13.))
                        .text_color(t.text_muted)
                        .child("No terminal sessions right now."),
                )
            }
            Some(l) => {
                for login in l {
                    d = d.child(row(
                        t,
                        "person",
                        format!("{} on {}", login.user, login.tty),
                        format!("Since {}  ·  {}", login.since, login.from),
                    ));
                }
            }
        }
        d
    }

    fn time(&self, t: &Theme) -> impl IntoElement {
        let info = &self.ctx.server.info;
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(row(
                t,
                "clock",
                "Server time",
                self.clock.clone().unwrap_or_else(|| "Reading…".into()),
            ))
            .child(row(
                t,
                "globe",
                "Server time zone",
                if info.timezone.is_empty() {
                    "Unknown".to_string()
                } else {
                    info.timezone.clone()
                },
            ))
            .child(row(
                t,
                "desktop",
                "This computer's time",
                chrono::Local::now()
                    .format("%A, %B %-d, %Y %H:%M:%S")
                    .to_string(),
            ))
    }

    fn update(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let n = self.upgrades.as_ref().map(|u| u.len()).unwrap_or(0);
        let headline = if self.checking {
            "Checking for updates…".to_string()
        } else if self.upgrades.is_none() {
            "Updates haven't been checked yet".to_string()
        } else if n == 0 {
            "You're up to date".to_string()
        } else {
            format!("{n} updates are available")
        };
        let cmd = if self.ctx.server.is_root() {
            "apt-get update && apt-get upgrade"
        } else {
            "sudo apt-get update && sudo apt-get upgrade"
        };
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                card(t)
                    .p(px(20.))
                    .flex()
                    .items_center()
                    .gap(px(20.))
                    .child(icon("update", 64.))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child(headline))
                            .child(div().text_size(px(13.)).text_color(t.text_muted).child(if self.installing {
                                "Installing updates. This can take a few minutes; you can keep working."
                            } else {
                                "Install all runs apt on the server. Watch in Terminal shows every step instead."
                            })),
                    )
                    .child(ui::button("check", "Check for updates", t).on_click(cx.listener(|this, _, _, cx| this.check_updates(true, cx))))
                    .when(n > 0 && !self.installing, |d| {
                        d.child(ui::button("install-term", "Watch in Terminal", t).on_click(cx.listener(move |this, _, w, cx| {
                            this.ctx.open(Launch::Terminal { dir: None, command: Some(cmd.to_string()) }, w, cx)
                        })))
                        .child(ui::accent_button("install", "Install all", t).on_click(cx.listener(|this, _, _, cx| this.install_updates(cx))))
                    }),
            )
            .children(self.upgrades.iter().flatten().take(200).map(|u| {
                row(t, "box", u.name.clone(), format!("{}  →  {}", u.old_version, u.new_version))
            }))
    }
}
