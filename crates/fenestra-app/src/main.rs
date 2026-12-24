//! Fenestra: your Ubuntu server as a Windows 11-style desktop, drawn on
//! this computer with GPUI. The server only runs commands over SSH.

mod app;
mod apps;
mod assets;
mod assistant;
mod audio;
mod chat;
mod code_login;
mod desktop;
mod monitor;
mod secrets;
mod signin;
mod text_input;
mod theme;
mod ui;

use std::sync::Arc;

use gpui::{
    prelude::*, px, size, App, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions,
};

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let engine = Arc::new(fenestra_core::Engine::new().expect("couldn't start the network engine"));

    Application::new()
        .with_assets(assets::Assets)
        .run(move |cx: &mut App| {
            cx.set_global(ui::Bridge(engine.clone()));
            app::init(cx);
            text_input::bind_keys(cx);
            desktop::bind_keys(cx);
            apps::bind_keys(cx);

            let bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Fenestra".into()),
                        ..Default::default()
                    }),
                    window_min_size: Some(size(px(960.), px(620.))),
                    app_id: Some("dev.fenestra.app".into()),
                    ..Default::default()
                },
                |window, cx| cx.new(|cx| app::Fenestra::new(window, cx)),
            )
            .expect("couldn't open the window");
            cx.on_window_closed(|cx| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            cx.activate(true);
        });
}
