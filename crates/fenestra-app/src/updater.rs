//! Updating Fenestra from inside the app.
//!
//! Fenestra checks GitHub for a newer release a few seconds after it starts
//! and twice a day after that. When there is one, an update button appears
//! in the taskbar (and on the sign-in screen), and "Check for Updates…" in
//! the Mac app menu opens the same window. Nothing is downloaded until the
//! person presses Update. See `fenestra_core::update` for how the download
//! is checked and swapped in.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use fenestra_core::update::{self, Release};
use gpui::{
    div, prelude::*, px, size, App, Bounds, Context, Entity, FontWeight, Global, TitlebarOptions,
    Window, WindowBounds, WindowHandle, WindowOptions,
};

use crate::theme::ui_font;
use crate::ui::{self, glyph, icon, theme};

#[derive(Clone, Debug)]
pub enum State {
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Downloading {
        release: Release,
        done: u64,
        total: u64,
    },
    Installing(Release),
    Failed {
        release: Option<Release>,
        error: String,
    },
}

pub struct Model {
    pub state: State,
    window: Option<WindowHandle<UpdateWindow>>,
}

impl Model {
    /// A newer release is waiting.
    pub fn available(&self) -> Option<&Release> {
        match &self.state {
            State::Available(r) => Some(r),
            State::Downloading { release, .. } | State::Installing(release) => Some(release),
            State::Failed {
                release: Some(r), ..
            } => Some(r),
            _ => None,
        }
    }

    pub fn check(&mut self, cx: &mut Context<Self>) {
        if matches!(
            self.state,
            State::Checking | State::Downloading { .. } | State::Installing(_)
        ) {
            return;
        }
        self.state = State::Checking;
        cx.notify();
        let fut = ui::io(cx, update::latest());
        cx.spawn(async move |this, cx| {
            let res = fut.await.and_then(|r| r);
            let _ = this.update(cx, |this, cx| {
                this.state = match res {
                    Ok(r) if r.newer_than(update::current()) => State::Available(r),
                    Ok(_) => State::UpToDate,
                    Err(e) => State::Failed {
                        release: None,
                        error: e.to_string(),
                    },
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Downloads, checks and installs the release, then restarts.
    pub fn install(&mut self, cx: &mut Context<Self>) {
        let Some(release) = self.available().cloned() else {
            return;
        };
        let file = match release.files() {
            Ok((f, _)) => f.clone(),
            Err(e) => {
                self.fail(Some(release), e.to_string(), cx);
                return;
            }
        };
        let exe = match std::env::current_exe() {
            Ok(e) => e,
            Err(e) => {
                self.fail(Some(release), e.to_string(), cx);
                return;
            }
        };
        let (place, note) = match update::place_of(&exe) {
            Ok(p) => p,
            Err(e) => {
                self.fail(Some(release), e.to_string(), cx);
                return;
            }
        };
        self.state = State::Downloading {
            release: release.clone(),
            done: 0,
            total: file.size,
        };
        cx.notify();
        let done = Arc::new(AtomicU64::new(0));
        let counter = done.clone();
        let rel = release.clone();
        let fut = ui::io(cx, async move {
            update::fetch_and_install(&rel, &place, note, move |d, _| {
                counter.store(d, Ordering::Relaxed)
            })
            .await
        });
        // Show progress while it downloads.
        let ticker = done.clone();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let keep = this
                .update(cx, |this, cx| {
                    if let State::Downloading { done, total, .. } = &mut this.state {
                        *done = ticker.load(Ordering::Relaxed);
                        if *done >= *total && *total > 0 {
                            let r = match &this.state {
                                State::Downloading { release, .. } => release.clone(),
                                _ => unreachable!(),
                            };
                            this.state = State::Installing(r);
                        }
                        cx.notify();
                        true
                    } else {
                        false
                    }
                })
                .unwrap_or(false);
            if !keep {
                break;
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let res = fut.await.and_then(|r| r);
            let _ = this.update(cx, |this, cx| match res {
                Ok(installed) => {
                    this.state = State::Installing(release.clone());
                    cx.notify();
                    if let Err(e) = update::relaunch_after_exit(&installed, std::process::id()) {
                        this.fail(
                            Some(release),
                            format!(
                                "The new version is installed, but it didn't start: {e}. Open Fenestra again."
                            ),
                            cx,
                        );
                        return;
                    }
                    cx.quit();
                }
                Err(e) => this.fail(Some(release), e.to_string(), cx),
            });
        })
        .detach();
    }

    fn fail(&mut self, release: Option<Release>, error: String, cx: &mut Context<Self>) {
        self.state = State::Failed { release, error };
        cx.notify();
    }
}

pub struct Updater(pub Entity<Model>);

impl Global for Updater {}

pub fn init(cx: &mut App) {
    let exe = std::env::current_exe().ok();
    if let Some(exe) = &exe {
        update::clean_leftovers(exe);
    }
    let model = cx.new(|_| Model {
        state: State::Idle,
        window: None,
    });
    cx.set_global(Updater(model.clone()));
    if std::env::var_os("FENESTRA_NO_UPDATE_CHECK").is_some() {
        return;
    }
    // A first look soon after starting, then twice a day.
    cx.spawn(async move |cx| {
        cx.background_executor().timer(Duration::from_secs(6)).await;
        loop {
            let _ = model.update(cx, |m, cx| m.check(cx));
            cx.background_executor()
                .timer(Duration::from_secs(12 * 60 * 60))
                .await;
        }
    })
    .detach();
}

pub fn model(cx: &App) -> Entity<Model> {
    cx.global::<Updater>().0.clone()
}

/// Opens the update window, or brings it forward, and checks again unless an
/// update is already on its way.
pub fn open_window(cx: &mut App) {
    let model = model(cx);
    if let Some(handle) = model.read(cx).window {
        if handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
        {
            return;
        }
    }
    model.update(cx, |m, cx| {
        if !matches!(m.state, State::Available(_)) {
            m.check(cx)
        }
    });
    let bounds = Bounds::centered(None, size(px(520.), px(400.)), cx);
    let m = model.clone();
    let handle = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Fenestra Update".into()),
                ..Default::default()
            }),
            is_resizable: false,
            app_id: Some("dev.fenestra.app".into()),
            ..Default::default()
        },
        |_, cx| {
            cx.new(|cx| {
                cx.observe(&m, |_, _, cx| cx.notify()).detach();
                UpdateWindow { model: m }
            })
        },
    );
    if let Ok(h) = handle {
        model.update(cx, |m, _| m.window = Some(h));
    }
}

pub struct UpdateWindow {
    model: Entity<Model>,
}

impl Render for UpdateWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let state = self.model.read(cx).state.clone();
        let current = update::version_text(update::current());
        let unsaved = crate::apps::notepad::unsaved_count();
        let (title, body): (String, String) = match &state {
            State::Idle | State::Checking => ("Checking for updates…".into(), String::new()),
            State::UpToDate => (
                "Fenestra is up to date".into(),
                format!("You have version {current}, the newest one."),
            ),
            State::Available(r) => (
                format!("Fenestra {} is available", update::version_text(r.version)),
                format!("You have {current}."),
            ),
            State::Downloading {
                release,
                done,
                total,
            } => (
                format!(
                    "Downloading Fenestra {}…",
                    update::version_text(release.version)
                ),
                format!("{} of {}", ui::size_kb(*done), ui::size_kb(*total)),
            ),
            State::Installing(r) => (
                format!("Installing Fenestra {}…", update::version_text(r.version)),
                "Fenestra will close and open again in a moment.".into(),
            ),
            State::Failed { error, .. } => ("The update didn't work".into(), error.clone()),
        };
        let notes = match &state {
            State::Available(r)
            | State::Failed {
                release: Some(r), ..
            } => notes_text(&r.notes),
            _ => String::new(),
        };
        let progress = match &state {
            State::Downloading { done, total, .. } if *total > 0 => {
                Some((*done as f32 / *total as f32).min(1.))
            }
            State::Installing(_) => Some(1.),
            _ => None,
        };
        let ready = matches!(
            state,
            State::Available(_)
                | State::Failed {
                    release: Some(_),
                    ..
                }
        );
        let page = self.model.read(cx).available().map(|r| r.page.clone());
        let busy = matches!(state, State::Downloading { .. } | State::Installing(_));
        let failed = matches!(state, State::Failed { .. });
        let model = self.model.clone();
        let model2 = self.model.clone();
        div()
            .size_full()
            .font_family(ui_font())
            .text_color(t.text)
            .bg(t.layer)
            .p(px(24.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .child(icon("logo", 44.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(18.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(t.text_muted)
                                    .child(body),
                            ),
                    ),
            )
            .when_some(progress, |d, f| {
                d.child(ui::bar(f, t.accent, &t))
            })
            .when(!notes.is_empty(), |d| {
                d.child(
                    div()
                        .id("update-notes")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .p(px(12.))
                        .rounded(px(6.))
                        .bg(t.card)
                        .border_1()
                        .border_color(t.stroke)
                        .text_size(px(12.))
                        .text_color(t.text_muted)
                        .whitespace_normal()
                        .child(notes),
                )
            })
            .when(ready, |d| {
                let mut warn = String::from(
                    "Fenestra will close and open again. Programs, Terminal sessions and pages that are open on the server will end.",
                );
                if unsaved > 0 {
                    warn.push_str(&format!(
                        " {unsaved} file{} in Notepad {} unsaved changes: save first, or they'll be lost.",
                        if unsaved == 1 { "" } else { "s" },
                        if unsaved == 1 { "has" } else { "have" }
                    ));
                }
                d.child(
                    div()
                        .w_full()
                        .flex()
                        .gap(px(8.))
                        .child(glyph(
                            if unsaved > 0 { "warning" } else { "info" },
                            16.,
                            if unsaved > 0 { t.warning } else { t.text_muted },
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(12.))
                                .text_color(t.text_muted)
                                .child(warn),
                        ),
                )
            })
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .when_some(page, |d, page| {
                        d.child(
                            ui::button("update-page", "See what's new", &t)
                                .on_click(move |_, _, cx| cx.open_url(&page)),
                        )
                    })
                    .when(!ready && !busy, |d| {
                        d.child(
                            ui::button("update-check", "Check again", &t).on_click(
                                move |_, _, cx| model2.update(cx, |m, cx| m.check(cx)),
                            ),
                        )
                    })
                    .when(ready, |d| {
                        d.child(
                            ui::accent_button(
                                "update-go",
                                if failed {
                                    "Try again"
                                } else if unsaved > 0 {
                                    "Update anyway"
                                } else {
                                    "Update and restart"
                                },
                                &t,
                            )
                            .on_click(move |_, _, cx| model.update(cx, |m, cx| m.install(cx))),
                        )
                    })
                    .when(!busy, |d| {
                        d.child(
                            ui::button("update-close", if ready { "Not now" } else { "Close" }, &t)
                                .on_click(|_, window, _| window.remove_window()),
                        )
                    }),
            )
    }
}

/// A release's notes as plain lines, without markdown marks or links.
fn notes_text(notes: &str) -> String {
    notes
        .lines()
        .map(|l| {
            let l = l.trim();
            let l = l.trim_start_matches(['#', '*', '-', ' ']).replace("**", "");
            let l = l.as_str();
            // "text (https://…)" and markdown links keep only their text.
            let mut out = String::new();
            let mut rest = l;
            while let Some(i) = rest.find("](") {
                let (head, tail) = rest.split_at(i);
                out.push_str(&head.replace('[', ""));
                rest = tail.find(')').map_or("", |j| &tail[j + 1..]);
            }
            out.push_str(&rest.replace('[', ""));
            out
        })
        .filter(|l| !l.is_empty() && !l.starts_with("http") && !l.contains("Full Changelog"))
        .take(14)
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_notes() {
        let n = notes_text("## What's Changed\n* Add updates by @x in https://github.com/a/b/pull/1\n\n**Full Changelog**: https://x\n- [Docs](https://y) and more");
        assert_eq!(
            n,
            "What's Changed\nAdd updates by @x in https://github.com/a/b/pull/1\nDocs and more"
        );
    }
}
