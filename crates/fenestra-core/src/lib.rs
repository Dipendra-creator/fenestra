//! Fenestra's engine. It knows how to talk to an Ubuntu server over SSH and
//! nothing about drawing, so the desktop app and a future phone app can share it.
//!
//! All network work runs on one [`Engine`] (a small Tokio runtime). A front end
//! hands it a future with [`Engine::run`] and awaits the answer on its own
//! executor, so the UI thread never blocks.

pub mod ai;
pub mod archive;
pub mod claude_code;
pub mod cleanup;
pub mod containers;
pub mod events;
pub mod extras;
pub mod parse;
pub mod paths;
pub mod quote;
pub mod schedule;
pub mod server;
pub mod ssh;
pub mod store;
pub mod stream;
pub mod terminal;
pub mod update;
pub mod voice;
pub mod webapps;
pub mod wine;

use std::future::Future;

pub use server::{Power, Server, ServiceAction};
pub use ssh::{
    Auth, ConnectError, ConnectOptions, Entry, EntryKind, ProcessEvent, Session, Shell, ShellEvent,
    Spawned, SudoPasswordNeeded, SudoPasswordWrong,
};
pub use store::{AuthKind, Profile, Store};

/// Owns the async runtime that all SSH work runs on.
pub struct Engine {
    rt: tokio::runtime::Runtime,
}

impl Engine {
    pub fn new() -> std::io::Result<Self> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("fenestra-ssh")
            .enable_all()
            .build()?;
        Ok(Self { rt })
    }

    /// Starts `fut` on the engine and returns a future for its result that
    /// any executor can await.
    pub fn run<F, T>(&self, fut: F) -> impl Future<Output = anyhow::Result<T>> + Send + 'static
    where
        F: Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.rt.spawn(async move {
            let _ = tx.send(fut.await);
        });
        async move {
            rx.await
                .map_err(|_| anyhow::anyhow!("the background task stopped"))
        }
    }

    /// Runs `fut` and waits for it here. For tests and command-line tools.
    pub fn block_on<F: Future>(&self, fut: F) -> F::Output {
        self.rt.block_on(fut)
    }

    pub fn handle(&self) -> tokio::runtime::Handle {
        self.rt.handle().clone()
    }
}
