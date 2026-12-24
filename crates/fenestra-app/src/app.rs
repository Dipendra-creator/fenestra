//! The top of the app: the sign-in screen until a server is connected, then
//! the desktop. Signing out goes back to the sign-in screen.

use fenestra_core::{Server, Store};
use gpui::{div, prelude::*, App, Context, Entity, Global, Window};

use crate::desktop::{Desktop, DesktopEvent};
use crate::signin::{SignIn, SignInEvent};
use crate::theme::{ui_font, AppSettings, Theme};

pub struct StoreGlobal(pub Store);

impl Global for StoreGlobal {}

pub fn init(cx: &mut App) {
    let store = Store::open_default();
    let settings: AppSettings = store.settings();
    cx.set_global(Theme::from_settings(&settings));
    cx.set_global(settings);
    cx.set_global(StoreGlobal(store));
}

/// Changes a setting, saves it and redraws every window.
pub fn update_settings(cx: &mut App, f: impl FnOnce(&mut AppSettings)) {
    let mut s = cx.global::<AppSettings>().clone();
    f(&mut s);
    cx.set_global(Theme::from_settings(&s));
    let _ = cx.global::<StoreGlobal>().0.save_settings(&s);
    cx.set_global(s);
    cx.refresh_windows();
}

enum Screen {
    SignIn(Entity<SignIn>),
    Desktop(Entity<Desktop>),
}

pub struct Fenestra {
    screen: Screen,
    _sub: Option<gpui::Subscription>,
}

impl Fenestra {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            screen: Screen::SignIn(cx.new(|cx| SignIn::new(window, cx))),
            _sub: None,
        };
        this.watch_sign_in(window, cx);
        this
    }

    fn watch_sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Screen::SignIn(s) = &self.screen {
            self._sub = Some(cx.subscribe_in(
                s,
                window,
                |this, _, ev: &SignInEvent, window, cx| match ev {
                    SignInEvent::Connected(server) => this.show_desktop(server.clone(), window, cx),
                },
            ));
        }
    }

    fn show_desktop(&mut self, server: Server, window: &mut Window, cx: &mut Context<Self>) {
        let desktop = cx.new(|cx| Desktop::new(server, window, cx));
        self._sub = Some(cx.subscribe_in(
            &desktop,
            window,
            |this, d, ev: &DesktopEvent, window, cx| match ev {
                DesktopEvent::SignOut => {
                    let session = d.read(cx).server.session.clone();
                    // Say goodbye to the server in the background.
                    cx.background_spawn(crate::ui::io(
                        cx,
                        async move { session.disconnect().await },
                    ))
                    .detach();
                    this.screen = Screen::SignIn(cx.new(|cx| SignIn::new(window, cx)));
                    this.watch_sign_in(window, cx);
                    window.set_window_title("Fenestra");
                    cx.notify();
                }
            },
        ));
        self.screen = Screen::Desktop(desktop);
        cx.notify();
    }
}

impl Render for Fenestra {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.global::<Theme>();
        let root = div().size_full().font_family(ui_font()).text_color(t.text);
        match &self.screen {
            Screen::SignIn(s) => root.child(s.clone()),
            Screen::Desktop(d) => root.child(d.clone()),
        }
    }
}
