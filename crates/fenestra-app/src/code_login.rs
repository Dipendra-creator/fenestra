//! Claude Code on the server, for the Claude app and the assistant: is it
//! there, is it signed in. Both apps use it so the person never needs an API
//! key once Claude Code is signed in on the server. Fenestra only asks Claude
//! Code yes or no (`claude auth status`); it never reads the login itself.

use std::time::Duration;

use fenestra_core::claude_code::{self, Auth, Status};
use gpui::{AnyWindowHandle, Context};

use crate::desktop::{AppCtx, Launch};
use crate::ui;

/// How often to look again while Claude Code isn't ready, so a sign-in in
/// Terminal is noticed without a restart.
const POLL: Duration = Duration::from_secs(4);

#[derive(Clone, Debug, PartialEq)]
pub enum CodeState {
    Checking,
    /// Installed and signed in (or too old to say, in which case it's tried).
    Ready {
        path: String,
    },
    SignedOut {
        path: String,
    },
    Missing,
    Installing,
    Failed(String),
}

impl CodeState {
    pub fn from(res: anyhow::Result<anyhow::Result<Status>>) -> CodeState {
        match res {
            Ok(Ok(Status::Missing)) => CodeState::Missing,
            Ok(Ok(Status::Installed { found, auth })) => match auth {
                Auth::SignedOut => CodeState::SignedOut { path: found.path },
                Auth::SignedIn | Auth::Unknown => CodeState::Ready { path: found.path },
            },
            Ok(Err(e)) | Err(e) => CodeState::Failed(e.to_string()),
        }
    }

    pub fn ready(&self) -> Option<&str> {
        match self {
            CodeState::Ready { path } => Some(path),
            _ => None,
        }
    }

    pub fn path(&self) -> Option<&str> {
        match self {
            CodeState::Ready { path } | CodeState::SignedOut { path } => Some(path),
            _ => None,
        }
    }

    /// Worth looking again on a timer.
    fn waiting(&self) -> bool {
        matches!(
            self,
            CodeState::SignedOut { .. } | CodeState::Missing | CodeState::Failed(_)
        )
    }

    /// One plain line on where things stand.
    pub fn line(&self, host: &str) -> String {
        match self {
            CodeState::Checking => format!("Looking for Claude Code on {host}…"),
            CodeState::Ready { .. } => {
                format!("Using Claude Code on {host}, with its own sign-in.")
            }
            CodeState::SignedOut { .. } => format!(
                "Claude Code is on {host} but isn't signed in. Sign in once in Terminal and this \
                 notices by itself."
            ),
            CodeState::Missing => format!("Claude Code isn't installed on {host} yet."),
            CodeState::Installing => "Installing Claude Code for your user…".into(),
            CodeState::Failed(e) => format!("Couldn't check Claude Code: {e}"),
        }
    }
}

/// Something that shows the Claude Code state.
pub trait HasCode: 'static + Sized {
    fn code(&mut self) -> &mut CodeState;
    /// Whether to keep looking right now (for example, only without a key).
    fn wants_code(&self) -> bool;
    /// Called after the state changes.
    fn code_changed(&mut self, cx: &mut Context<Self>);
}

/// Looks once now.
pub fn check<T: HasCode>(ctx: &AppCtx, cx: &mut Context<T>) {
    let session = ctx.server.session.clone();
    let fut = ui::io(cx, async move { claude_code::status(&session).await });
    cx.spawn(async move |this, cx| {
        let res = fut.await;
        let _ = this.update(cx, |a, cx| {
            let new = CodeState::from(res);
            if *a.code() != CodeState::Installing && *a.code() != new {
                *a.code() = new;
                a.code_changed(cx);
            }
            cx.notify();
        });
    })
    .detach();
}

/// Looks now and then every few seconds while Claude Code isn't ready, for
/// as long as the view lives.
pub fn watch<T: HasCode>(ctx: &AppCtx, cx: &mut Context<T>) {
    check(ctx, cx);
    let ctx = ctx.clone();
    cx.spawn(async move |this, cx| loop {
        cx.background_executor().timer(POLL).await;
        let go = match this.update(cx, |a, _| a.wants_code() && a.code().waiting()) {
            Ok(go) => go,
            Err(_) => break,
        };
        if go {
            let _ = this.update(cx, |_, cx| check(&ctx, cx));
        }
    })
    .detach();
}

/// Opens Terminal running Claude Code, where the person signs in once.
pub fn sign_in(ctx: &AppCtx, window: AnyWindowHandle, path: &str, cx: &mut gpui::App) {
    let cmd = fenestra_core::quote::sh_quote(path);
    let ctx = ctx.clone();
    let _ = window.update(cx, |_, window, cx| {
        ctx.open(
            Launch::Terminal {
                dir: None,
                command: Some(cmd),
            },
            window,
            cx,
        )
    });
}

/// Installs Claude Code with Anthropic's installer, for the signed-in user.
pub fn install<T: HasCode>(ctx: &AppCtx, cx: &mut Context<T>) {
    let session = ctx.server.session.clone();
    let fut = ui::io(cx, async move { claude_code::install(&session).await });
    let ctx2 = ctx.clone();
    cx.spawn(async move |this, cx| {
        let res = fut.await;
        let _ = this.update(cx, |a, cx| {
            match res {
                Ok(Ok(())) => {
                    *a.code() = CodeState::Checking;
                    check(&ctx2, cx);
                }
                Ok(Err(e)) | Err(e) => {
                    *a.code() = CodeState::Failed(format!("The installer stopped: {e}"));
                }
            }
            a.code_changed(cx);
            cx.notify();
        });
    })
    .detach();
}
