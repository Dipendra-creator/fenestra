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
mod updater;

use std::sync::Arc;

use gpui::{
    actions, prelude::*, px, size, App, Application, Bounds, KeyBinding, Menu, MenuItem, OsAction,
    PromptLevel, SystemMenuType, TitlebarOptions, WindowBounds, WindowOptions,
};

actions!(
    fenestra,
    [
        Quit,
        CheckForUpdates,
        Hide,
        HideOthers,
        ShowAll,
        Minimize,
        Zoom
    ]
);

/// Quits, after asking when Notepad has unsaved changes.
fn quit(cx: &mut App) {
    let unsaved = apps::notepad::unsaved_count();
    let window = cx.active_window().or_else(|| cx.windows().first().copied());
    let (true, Some(window)) = (unsaved > 0, window) else {
        cx.quit();
        return;
    };
    let detail = format!(
        "{unsaved} file{} in Notepad {} unsaved changes. If you quit, they're lost.",
        if unsaved == 1 { "" } else { "s" },
        if unsaved == 1 { "has" } else { "have" }
    );
    let _ = window.update(cx, |_, window, cx| {
        let answer = window.prompt(
            PromptLevel::Warning,
            "Quit Fenestra?",
            Some(&detail),
            &["Quit", "Cancel"],
            cx,
        );
        cx.spawn(async move |cx| {
            if answer.await == Ok(0) {
                let _ = cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
}

/// The Mac menu bar, and the shortcuts every Mac app has. Without these,
/// Cmd+Q did nothing: GPUI gives an app no menu or Quit of its own.
fn menus_and_keys(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| quit(cx));
    cx.on_action(|_: &CheckForUpdates, cx| updater::open_window(cx));
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &Minimize, cx| {
        if let Some(w) = cx.active_window() {
            let _ = w.update(cx, |_, window, _| window.minimize_window());
        }
    });
    cx.on_action(|_: &Zoom, cx| {
        if let Some(w) = cx.active_window() {
            let _ = w.update(cx, |_, window, _| window.zoom_window());
        }
    });
    if cfg!(target_os = "macos") {
        cx.bind_keys([
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-h", Hide, None),
            KeyBinding::new("alt-cmd-h", HideOthers, None),
            KeyBinding::new("cmd-m", Minimize, None),
        ]);
    }
    cx.set_menus(vec![
        Menu {
            name: "Fenestra".into(),
            items: vec![
                MenuItem::action("Check for Updates…", CheckForUpdates),
                MenuItem::separator(),
                MenuItem::os_submenu("Services", SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action("Hide Fenestra", Hide),
                MenuItem::action("Hide Others", HideOthers),
                MenuItem::action("Show All", ShowAll),
                MenuItem::separator(),
                MenuItem::action("Quit Fenestra", Quit),
            ],
        },
        Menu {
            name: "Edit".into(),
            items: vec![
                MenuItem::os_action("Undo", text_input::Undo, OsAction::Undo),
                MenuItem::os_action("Redo", text_input::Redo, OsAction::Redo),
                MenuItem::separator(),
                MenuItem::os_action("Cut", text_input::Cut, OsAction::Cut),
                MenuItem::os_action("Copy", text_input::Copy, OsAction::Copy),
                MenuItem::os_action("Paste", text_input::Paste, OsAction::Paste),
                MenuItem::os_action("Select All", text_input::SelectAll, OsAction::SelectAll),
            ],
        },
        Menu {
            name: "Window".into(),
            items: vec![
                MenuItem::action("Minimize", Minimize),
                MenuItem::action("Zoom", Zoom),
            ],
        },
    ]);
}

/// Command-line helpers, used by the release checks. Returns true when one
/// ran and the app shouldn't open.
fn command_line(engine: &fenestra_core::Engine) -> bool {
    use fenestra_core::update;
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--version") => {
            println!("Fenestra {}", update::version_text(update::current()));
            true
        }
        Some("--check-update") => {
            match engine.block_on(update::latest()) {
                Ok(r) => println!(
                    "latest {} newer {} file {:?}",
                    update::version_text(r.version),
                    r.newer_than(update::current()),
                    r.files()
                        .map(|(f, _)| f.name.clone())
                        .map_err(|e| e.to_string())
                ),
                Err(e) => {
                    eprintln!("{e:#}");
                    std::process::exit(1);
                }
            }
            true
        }
        // --update-now: does what the Update button does, without the window
        // and without starting the new copy.
        Some("--update-now") => {
            let run = || -> anyhow::Result<String> {
                let r = engine.block_on(update::latest())?;
                if !r.newer_than(update::current()) {
                    return Ok(format!("up to date ({})", update::version_text(r.version)));
                }
                let (place, note) = update::place_of(&std::env::current_exe()?)?;
                let done =
                    engine.block_on(update::fetch_and_install(&r, &place, note, |_, _| {}))?;
                Ok(format!(
                    "installed {} at {}",
                    update::version_text(r.version),
                    done.launch.display()
                ))
            };
            match run() {
                Ok(s) => println!("{s}"),
                Err(e) => {
                    eprintln!("{e:#}");
                    std::process::exit(1);
                }
            }
            true
        }
        // --apply-update <release file> <SHA256SUMS>: checks and installs a
        // release file over this copy, without starting it.
        Some("--apply-update") if args.len() == 3 => {
            let run = || -> anyhow::Result<std::path::PathBuf> {
                let archive = std::path::Path::new(&args[1]);
                let name = archive
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                let asset = update::Asset {
                    name,
                    url: String::new(),
                    size: std::fs::metadata(archive)?.len(),
                };
                update::verify(archive, &asset, &std::fs::read_to_string(&args[2])?)?;
                let (place, note) = update::place_of(&std::env::current_exe()?)?;
                Ok(update::install(archive, &place, note)?.launch)
            };
            match run() {
                Ok(p) => println!("installed {}", p.display()),
                Err(e) => {
                    eprintln!("{e:#}");
                    std::process::exit(1);
                }
            }
            true
        }
        _ => false,
    }
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let engine = Arc::new(fenestra_core::Engine::new().expect("couldn't start the network engine"));
    if command_line(&engine) {
        return;
    }
    // --quit-after <seconds>: quits through the same path as Cmd+Q, for the
    // release checks.
    let quit_after = std::env::args()
        .skip_while(|a| a != "--quit-after")
        .nth(1)
        .and_then(|s| s.parse::<u64>().ok());

    Application::new()
        .with_assets(assets::Assets)
        .run(move |cx: &mut App| {
            cx.set_global(ui::Bridge(engine.clone()));
            app::init(cx);
            text_input::bind_keys(cx);
            desktop::bind_keys(cx);
            apps::bind_keys(cx);
            menus_and_keys(cx);
            updater::init(cx);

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
            if let Some(secs) = quit_after {
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(secs))
                        .await;
                    let _ = cx.update(|cx| cx.dispatch_action(&Quit));
                })
                .detach();
            }
        });
}
