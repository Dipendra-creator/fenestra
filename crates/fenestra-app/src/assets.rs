//! Fenestra's art, all drawn for this app and kept in the binary.
//!
//! Two kinds: line glyphs (SVG, tinted to the text colour, used in toolbars
//! and menus) and colour icons and wallpapers (PNG and JPEG, made by
//! `tools/make_art.py`).

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use gpui::{AssetSource, Image, ImageFormat, Result, SharedString};

const STROKE: &str = r#"fill="none" stroke="black" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round""#;

fn glyph_body(name: &str) -> Option<&'static str> {
    Some(match name {
        "back" => r#"<path d="M15 10H5M9.5 5.5L5 10l4.5 4.5"/>"#,
        "forward" => r#"<path d="M5 10h10M10.5 5.5L15 10l-4.5 4.5"/>"#,
        "up" => r#"<path d="M10 15V5M5.5 9.5L10 5l4.5 4.5"/>"#,
        "refresh" => r#"<path d="M15.5 9.5a5.5 5.5 0 1 1-1.6-3.9"/><path d="M14.5 3v3.2h-3.2"/>"#,
        "chevron-right" => r#"<path d="M8 5l5 5-5 5"/>"#,
        "chevron-left" => r#"<path d="M12 5l-5 5 5 5"/>"#,
        "chevron-down" => r#"<path d="M5 8l5 5 5-5"/>"#,
        "chevron-up" => r#"<path d="M5 12l5-5 5 5"/>"#,
        "plus" => r#"<path d="M10 4v12M4 10h12"/>"#,
        "new-folder" => {
            r#"<path d="M3 6.5A1.5 1.5 0 0 1 4.5 5H8l1.5 1.5h6A1.5 1.5 0 0 1 17 8v6.5a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 3 14.5z"/><path d="M10 9v5M7.5 11.5h5"/>"#
        }
        "new-file" => {
            r#"<path d="M11.5 3H6a1.5 1.5 0 0 0-1.5 1.5v11A1.5 1.5 0 0 0 6 17h8a1.5 1.5 0 0 0 1.5-1.5V7z"/><path d="M11.5 3v4h4M10 10v4.5M7.75 12.25h4.5"/>"#
        }
        "cut" => {
            r#"<circle cx="6" cy="14" r="2.3"/><circle cx="14" cy="14" r="2.3"/><path d="M7.6 12.4L14 3.5M12.4 12.4L6 3.5"/>"#
        }
        "copy" => {
            r#"<rect x="7" y="7" width="9.5" height="9.5" rx="1.6"/><path d="M13 7V5a1.5 1.5 0 0 0-1.5-1.5h-6A1.5 1.5 0 0 0 4 5v6.5A1.5 1.5 0 0 0 5.5 13H7"/>"#
        }
        "paste" => {
            r#"<path d="M7 4H5.5A1.5 1.5 0 0 0 4 5.5v10A1.5 1.5 0 0 0 5.5 17h9a1.5 1.5 0 0 0 1.5-1.5v-10A1.5 1.5 0 0 0 14.5 4H13"/><rect x="7" y="2.5" width="6" height="3" rx="1"/>"#
        }
        "rename" => {
            r#"<path d="M3 13.5V16h2.5L14 7.5 11.5 5z"/><path d="M10.5 6l2.5 2.5M12 16h5"/>"#
        }
        "delete" => {
            r#"<path d="M4 5.5h12M8 5.5V4h4v1.5M5.5 5.5l.8 10a1.5 1.5 0 0 0 1.5 1.4h4.4a1.5 1.5 0 0 0 1.5-1.4l.8-10M8.5 9v5M11.5 9v5"/>"#
        }
        "sort" => r#"<path d="M6 4v12M3.5 13.5L6 16l2.5-2.5M14 16V4M11.5 6.5L14 4l2.5 2.5"/>"#,
        "view" => {
            r#"<rect x="3" y="3.5" width="14" height="13" rx="1.5"/><path d="M3 8h14M8 8v8.5"/>"#
        }
        "details" => {
            r#"<path d="M7 5h10M7 10h10M7 15h10"/><circle cx="3.8" cy="5" r=".6"/><circle cx="3.8" cy="10" r=".6"/><circle cx="3.8" cy="15" r=".6"/>"#
        }
        "tiles" => {
            r#"<rect x="3" y="3" width="6" height="6" rx="1.2"/><rect x="11" y="3" width="6" height="6" rx="1.2"/><rect x="3" y="11" width="6" height="6" rx="1.2"/><rect x="11" y="11" width="6" height="6" rx="1.2"/>"#
        }
        "more" => {
            r#"<circle cx="5" cy="10" r=".9"/><circle cx="10" cy="10" r=".9"/><circle cx="15" cy="10" r=".9"/>"#
        }
        "search" => r#"<circle cx="8.5" cy="8.5" r="5"/><path d="M12.2 12.2L16.5 16.5"/>"#,
        "close" => r#"<path d="M5 5l10 10M15 5L5 15"/>"#,
        "minimize" => r#"<path d="M5 10h10"/>"#,
        "maximize" => r#"<rect x="5" y="5" width="10" height="10" rx="1.5"/>"#,
        "restore" => {
            r#"<rect x="5" y="7" width="8" height="8" rx="1.3"/><path d="M7.5 5h6A1.5 1.5 0 0 1 15 6.5v6"/>"#
        }
        "power" => r#"<path d="M10 3v6.5"/><path d="M6.2 5.6a6 6 0 1 0 7.6 0"/>"#,
        "lock" => {
            r#"<rect x="4.5" y="9" width="11" height="8" rx="1.6"/><path d="M7 9V6.5a3 3 0 0 1 6 0V9"/>"#
        }
        "sign-out" => {
            r#"<path d="M8 4H5.5A1.5 1.5 0 0 0 4 5.5v9A1.5 1.5 0 0 0 5.5 16H8M12 6.5L15.5 10 12 13.5M15.5 10H8"/>"#
        }
        "restart" => r#"<path d="M4.5 10a5.5 5.5 0 1 0 1.6-3.9"/><path d="M5.5 3v3.2h3.2"/>"#,
        "home" => r#"<path d="M3.5 9L10 3.5 16.5 9M5 8v8h3.5v-4.5h3V16H15V8"/>"#,
        "server" => {
            r#"<rect x="3.5" y="3.5" width="13" height="5.5" rx="1.3"/><rect x="3.5" y="11" width="13" height="5.5" rx="1.3"/><path d="M6.5 6.25h.01M6.5 13.75h.01M9.5 6.25h4M9.5 13.75h4"/>"#
        }
        "folder" => {
            r#"<path d="M3 6.5A1.5 1.5 0 0 1 4.5 5H8l1.5 1.5h6A1.5 1.5 0 0 1 17 8v6.5a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 3 14.5z"/>"#
        }
        "drive" => {
            r#"<rect x="3" y="7" width="14" height="7" rx="1.6"/><path d="M5.5 11.5h6M14 11.5h.01"/>"#
        }
        "terminal" => {
            r#"<rect x="3" y="4" width="14" height="12" rx="1.8"/><path d="M6 8l2.5 2L6 12M10 12.5h4"/>"#
        }
        "gauge" => r#"<path d="M4 14a6 6 0 1 1 12 0"/><path d="M10 14l3-4"/>"#,
        "gear" => {
            r#"<circle cx="10" cy="10" r="2.5"/><path d="M10 2.8v2M10 15.2v2M2.8 10h2M15.2 10h2M4.9 4.9l1.4 1.4M13.7 13.7l1.4 1.4M4.9 15.1l1.4-1.4M13.7 6.3l1.4-1.4"/>"#
        }
        "note" => {
            r#"<path d="M5.5 3h9A1.5 1.5 0 0 1 16 4.5v11a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 4 15.5v-11A1.5 1.5 0 0 1 5.5 3zM7 7.5h6M7 10.5h6M7 13.5h3.5"/>"#
        }
        "image" => {
            r#"<rect x="3" y="4" width="14" height="12" rx="1.8"/><circle cx="13" cy="7.5" r="1.2"/><path d="M3.5 14l4-4 3 3 2-2 4 4"/>"#
        }
        "upload" => r#"<path d="M10 13V3.5M6 7.5l4-4 4 4M4 16.5h12"/>"#,
        "download" => r#"<path d="M10 3.5V13M6 9l4 4 4-4M4 16.5h12"/>"#,
        "play" => r#"<path d="M7 4.5v11l8.5-5.5z"/>"#,
        "stop" => r#"<rect x="5.5" y="5.5" width="9" height="9" rx="1.5"/>"#,
        "info" => r#"<circle cx="10" cy="10" r="7"/><path d="M10 9v4.5M10 6.5h.01"/>"#,
        "warning" => r#"<path d="M10 3.5l7 12.5H3z"/><path d="M10 8.5v3.5M10 14.3h.01"/>"#,
        "error" => r#"<circle cx="10" cy="10" r="7"/><path d="M7.5 7.5l5 5M12.5 7.5l-5 5"/>"#,
        "check" => r#"<path d="M4.5 10.5l3.5 3.5 7.5-8"/>"#,
        "network" => {
            r#"<path d="M3 8a10 10 0 0 1 14 0M5.5 10.8a6.5 6.5 0 0 1 9 0M8 13.5a3 3 0 0 1 4 0"/><path d="M10 16h.01"/>"#
        }
        "ethernet" => {
            r#"<rect x="4" y="5" width="12" height="9" rx="1.5"/><path d="M7 14v2.5h6V14M7 8v2M10 8v2M13 8v2"/>"#
        }
        "cpu" => {
            r#"<rect x="5.5" y="5.5" width="9" height="9" rx="1.3"/><rect x="8" y="8" width="4" height="4" rx=".6"/><path d="M8 3v2.5M12 3v2.5M8 14.5V17M12 14.5V17M3 8h2.5M3 12h2.5M14.5 8H17M14.5 12H17"/>"#
        }
        "memory" => {
            r#"<rect x="3" y="6" width="14" height="8" rx="1.3"/><path d="M6 9v2M9 9v2M12 9v2M15 9v2M5 14v2.5M15 14v2.5"/>"#
        }
        "disk" => {
            r#"<ellipse cx="10" cy="5.5" rx="6" ry="2.3"/><path d="M4 5.5v9c0 1.3 2.7 2.3 6 2.3s6-1 6-2.3v-9M4 10c0 1.3 2.7 2.3 6 2.3s6-1 6-2.3"/>"#
        }
        "bell" => r#"<path d="M5 13.5V9a5 5 0 0 1 10 0v4.5l1.5 1.5h-13zM8.5 17h3"/>"#,
        "calendar" => {
            r#"<rect x="3.5" y="4.5" width="13" height="12" rx="1.5"/><path d="M3.5 8.5h13M7 3v3M13 3v3"/>"#
        }
        "person" => r#"<circle cx="10" cy="7" r="3.2"/><path d="M4 16.5a6 6 0 0 1 12 0"/>"#,
        "people" => {
            r#"<circle cx="7.5" cy="7.5" r="2.7"/><path d="M2.8 16a4.7 4.7 0 0 1 9.4 0"/><circle cx="14" cy="8" r="2.2"/><path d="M13.6 12.2A3.8 3.8 0 0 1 17.5 16"/>"#
        }
        "key" => {
            r#"<circle cx="7" cy="12.5" r="3.5"/><path d="M9.5 10L16 3.5M13 6.5l2 2M15 4.5l1.5 1.5"/>"#
        }
        "password" => {
            r#"<rect x="2.5" y="6.5" width="15" height="7" rx="1.6"/><path d="M6 10h.01M10 10h.01M14 10h.01"/>"#
        }
        "arrow-right" => r#"<path d="M4 10h12M11.5 5.5L16 10l-4.5 4.5"/>"#,
        "sun" => {
            r#"<circle cx="10" cy="10" r="3.2"/><path d="M10 2.5v1.8M10 15.7v1.8M2.5 10h1.8M15.7 10h1.8M4.7 4.7l1.3 1.3M14 14l1.3 1.3M4.7 15.3L6 14M14 6l1.3-1.3"/>"#
        }
        "moon" => r#"<path d="M15.5 12.5A6.5 6.5 0 0 1 7.5 4.5a6.5 6.5 0 1 0 8 8z"/>"#,
        "eye" => {
            r#"<path d="M2.5 10s2.7-5 7.5-5 7.5 5 7.5 5-2.7 5-7.5 5-7.5-5-7.5-5z"/><circle cx="10" cy="10" r="2.3"/>"#
        }
        "link" => {
            r#"<path d="M8.5 11.5a3 3 0 0 0 4.2 0l2.6-2.6a3 3 0 0 0-4.2-4.2l-.9.9M11.5 8.5a3 3 0 0 0-4.2 0l-2.6 2.6a3 3 0 0 0 4.2 4.2l.9-.9"/>"#
        }
        "save" => {
            r#"<path d="M4 5.5A1.5 1.5 0 0 1 5.5 4H13l3 3v7.5a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 4 14.5z"/><path d="M7 4v3.5h5V4M7 16v-4.5h6V16"/>"#
        }
        "apps" => {
            r#"<rect x="3" y="3" width="5.5" height="5.5" rx="1.2"/><rect x="11.5" y="3" width="5.5" height="5.5" rx="1.2"/><rect x="3" y="11.5" width="5.5" height="5.5" rx="1.2"/><rect x="11.5" y="11.5" width="5.5" height="5.5" rx="1.2"/>"#
        }
        "shield" => r#"<path d="M10 2.8l6 2.4v4.3c0 3.7-2.6 6.3-6 7.7-3.4-1.4-6-4-6-7.7V5.2z"/>"#,
        "clock" => r#"<circle cx="10" cy="10" r="7"/><path d="M10 6v4l2.8 1.8"/>"#,
        "globe" => {
            r#"<circle cx="10" cy="10" r="7"/><path d="M3 10h14M10 3c2 2 2.8 4.4 2.8 7s-.8 5-2.8 7c-2-2-2.8-4.4-2.8-7S8 5 10 3z"/>"#
        }
        "brush" => {
            r#"<path d="M15.5 3.5l-7 7M8 11c-2 0-3.5 1.3-3.5 3.5 0 .8-.6 1.5-1.5 2 3.5.5 6-1 6-3.5"/><path d="M8.5 10.5l1 1"/>"#
        }
        "box" => {
            r#"<path d="M10 2.8l6.5 3.3v7.8L10 17.2l-6.5-3.3V6.1z"/><path d="M3.5 6.1L10 9.4l6.5-3.3M10 9.4v7.8"/>"#
        }
        "update" => {
            r#"<path d="M15.5 8.5a5.8 5.8 0 0 0-10.4-1.7M4.5 11.5a5.8 5.8 0 0 0 10.4 1.7"/><path d="M4.5 3.5v3.5H8M15.5 16.5V13H12"/>"#
        }
        "menu" => r#"<path d="M3.5 5.5h13M3.5 10h13M3.5 14.5h13"/>"#,
        "panel" => r#"<rect x="3" y="4" width="14" height="12" rx="2"/><path d="M8 4v12"/>"#,
        "star" => {
            r#"<path d="M10 3l2.1 4.4 4.8.6-3.5 3.3.9 4.7L10 13.8 5.7 16l.9-4.7L3.1 8l4.8-.6z"/>"#
        }
        "attach" => {
            r#"<path d="M15.5 9.5l-5.3 5.3a3.5 3.5 0 0 1-5-5l6-6a2.3 2.3 0 0 1 3.3 3.3l-6 6a1.1 1.1 0 0 1-1.6-1.6l5.3-5.3"/>"#
        }
        "zoom-in" => {
            r#"<circle cx="8.5" cy="8.5" r="5"/><path d="M12.2 12.2L16.5 16.5M8.5 6.5v4M6.5 8.5h4"/>"#
        }
        "zoom-out" => {
            r#"<circle cx="8.5" cy="8.5" r="5"/><path d="M12.2 12.2L16.5 16.5M6.5 8.5h4"/>"#
        }
        "wrap" => r#"<path d="M3.5 5h13M3.5 10h11a2.5 2.5 0 0 1 0 5H10M12 13l-2 2 2 2M3.5 15h3"/>"#,
        "list-tree" => {
            r#"<path d="M4 4.5v9a1.5 1.5 0 0 0 1.5 1.5H8M4 8h4"/><rect x="9" y="6" width="7.5" height="4" rx="1"/><rect x="9" y="13" width="7.5" height="4" rx="1"/>"#
        }
        "desktop" => {
            r#"<rect x="3" y="4" width="14" height="9.5" rx="1.5"/><path d="M7.5 16.5h5M10 13.5v3"/>"#
        }
        "dot" => return Some(r#"<circle cx="10" cy="10" r="4" fill="black"/>"#),
        "undo" => r#"<path d="M7.5 6L4 9.5 7.5 13"/><path d="M4 9.5h8a4 4 0 0 1 0 8H9"/>"#,
        "bin" => {
            r#"<path d="M4 5.5h12M8 5.5V4a1 1 0 0 1 1-1h2a1 1 0 0 1 1 1v1.5M5.5 5.5l.8 10.2A1.5 1.5 0 0 0 7.8 17h4.4a1.5 1.5 0 0 0 1.5-1.3l.8-10.2M8.5 8.5v5.5M11.5 8.5v5.5"/>"#
        }
        "extract" => {
            r#"<path d="M3 6.5A1.5 1.5 0 0 1 4.5 5H8l1.5 1.5h6A1.5 1.5 0 0 1 17 8v6.5a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 3 14.5z"/><path d="M10 8.5v5M7.8 11.3L10 13.5l2.2-2.2"/>"#
        }
        "compress" => {
            r#"<path d="M3 6.5A1.5 1.5 0 0 1 4.5 5H8l1.5 1.5h6A1.5 1.5 0 0 1 17 8v6.5a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 3 14.5z"/><path d="M10 7v1.2M10 9.6v1.2M10 12.2v1.3"/>"#
        }
        "spark" => {
            r#"<path d="M10 2.5c.9 4.4 3.1 6.6 7.5 7.5-4.4.9-6.6 3.1-7.5 7.5-.9-4.4-3.1-6.6-7.5-7.5 4.4-.9 6.6-3.1 7.5-7.5z"/>"#
        }
        "sparkle" => {
            r#"<path d="M10 2.5c.8 4.2 2.6 6 6.8 6.8-4.2.8-6 2.6-6.8 6.8-.8-4.2-2.6-6-6.8-6.8 4.2-.8 6-2.6 6.8-6.8z"/><path d="M16 14.5v3M14.5 16h3"/>"#
        }
        "send" => r#"<path d="M3.5 10L16.5 4 13 16.5 9.5 11z"/><path d="M9.5 11l7-7"/>"#,
        "mic" => {
            r#"<rect x="7.5" y="2.5" width="5" height="9.5" rx="2.5"/><path d="M4.5 9.5a5.5 5.5 0 0 0 11 0M10 15v2.5M7 17.5h6"/>"#
        }
        "arrow-up" => r#"<path d="M10 16V4M5 9l5-5 5 5"/>"#,
        "history" => {
            r#"<path d="M3.5 10a6.5 6.5 0 1 0 2-4.7M3.5 3.5v3h3"/><path d="M10 6.5V10l2.5 1.5"/>"#
        }
        "store" => {
            r#"<path d="M4 7h12l-1 9.5a1.5 1.5 0 0 1-1.5 1.3h-7A1.5 1.5 0 0 1 5 16.5z"/><path d="M7.5 9V6a2.5 2.5 0 0 1 5 0v3"/>"#
        }
        "chat" => {
            r#"<path d="M4 5.5A2 2 0 0 1 6 3.5h8a2 2 0 0 1 2 2v6a2 2 0 0 1-2 2H9l-3.5 3v-3H6a2 2 0 0 1-2-2z"/>"#
        }
        "desktop-show" => {
            r#"<rect x="3" y="4" width="14" height="10" rx="1.5"/><path d="M7.5 17h5M10 14v3"/>"#
        }
        "snap" => r#"<rect x="3" y="4" width="14" height="12" rx="1.5"/><path d="M10 4v12"/>"#,
        _ => return None,
    })
}

fn glyph_svg(name: &str) -> Option<String> {
    let body = glyph_body(name)?;
    Some(format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 20 20" {STROKE}>{body}</svg>"#
    ))
}

macro_rules! bundled {
    ($( $name:literal => $file:literal ),* $(,)?) => {
        fn bundled_bytes(name: &str) -> Option<(&'static [u8], ImageFormat)> {
            match name {
                $( $name => Some((include_bytes!($file), format_of($file))), )*
                _ => None,
            }
        }
    };
}

const fn format_of(file: &str) -> ImageFormat {
    let b = file.as_bytes();
    if b[b.len() - 1] == b'g' && b[b.len() - 2] == b'p' && b[b.len() - 3] == b'j' {
        ImageFormat::Jpeg
    } else {
        ImageFormat::Png
    }
}

bundled! {
    "accounts" => "../assets/icons/accounts.png",
    "assistant" => "../assets/icons/assistant.png",
    "claude" => "../assets/icons/claude.png",
    "file-zip" => "../assets/icons/file-zip.png",
    "recycle-empty" => "../assets/icons/recycle-empty.png",
    "recycle-full" => "../assets/icons/recycle-full.png",
    "store" => "../assets/icons/store.png",
    "drive" => "../assets/icons/drive.png",
    "explorer" => "../assets/icons/explorer.png",
    "file-archive" => "../assets/icons/file-archive.png",
    "file-code" => "../assets/icons/file-code.png",
    "file-config" => "../assets/icons/file-config.png",
    "file-image" => "../assets/icons/file-image.png",
    "file-link" => "../assets/icons/file-link.png",
    "file-log" => "../assets/icons/file-log.png",
    "file-script" => "../assets/icons/file-script.png",
    "file-text" => "../assets/icons/file-text.png",
    "file" => "../assets/icons/file.png",
    "folder" => "../assets/icons/folder.png",
    "home" => "../assets/icons/home.png",
    "logo" => "../assets/icons/logo.png",
    "network" => "../assets/icons/network.png",
    "notepad" => "../assets/icons/notepad.png",
    "packages" => "../assets/icons/packages.png",
    "personalize" => "../assets/icons/personalize.png",
    "photos" => "../assets/icons/photos.png",
    "run" => "../assets/icons/run.png",
    "web" => "../assets/icons/web.png",
    "panel" => "../assets/icons/panel.png",
    "events" => "../assets/icons/events.png",
    "scheduler" => "../assets/icons/scheduler.png",
    "containers" => "../assets/icons/containers.png",
    "cleanup" => "../assets/icons/cleanup.png",
    "server" => "../assets/icons/server.png",
    "settings" => "../assets/icons/settings.png",
    "system" => "../assets/icons/system.png",
    "taskmgr" => "../assets/icons/taskmgr.png",
    "terminal" => "../assets/icons/terminal.png",
    "time" => "../assets/icons/time.png",
    "update" => "../assets/icons/update.png",
    "user" => "../assets/icons/user.png",
    "wall:ribbons-dark" => "../assets/wallpapers/ribbons-dark.jpg",
    "wall:ribbons-light" => "../assets/wallpapers/ribbons-light.jpg",
    "wall:dusk" => "../assets/wallpapers/dusk.jpg",
    "thumb:ribbons-dark" => "../assets/wallpapers/ribbons-dark-thumb.jpg",
    "thumb:ribbons-light" => "../assets/wallpapers/ribbons-light-thumb.jpg",
    "thumb:dusk" => "../assets/wallpapers/dusk-thumb.jpg",
    "blur:ribbons-dark" => "../assets/wallpapers/ribbons-dark-blur.jpg",
    "blur:ribbons-light" => "../assets/wallpapers/ribbons-light-blur.jpg",
    "blur:dusk" => "../assets/wallpapers/dusk-blur.jpg",
}

/// A colour icon or wallpaper, decoded once and shared.
pub fn image(name: &str) -> Arc<Image> {
    static CACHE: OnceLock<std::sync::Mutex<HashMap<String, Arc<Image>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let mut map = cache.lock().unwrap();
    if let Some(img) = map.get(name) {
        return img.clone();
    }
    let (bytes, format) = bundled_bytes(name)
        .or_else(|| bundled_bytes("file"))
        .expect("the file icon is bundled");
    let img = Arc::new(Image::from_bytes(format, bytes.to_vec()));
    map.insert(name.to_string(), img.clone());
    img
}

/// The colour icon for a file in File Explorer.
pub fn file_icon(name: &str, is_dir: bool, is_link: bool) -> &'static str {
    if is_dir {
        return "folder";
    }
    if is_link {
        return "file-link";
    }
    use fenestra_core::paths::extension;
    match extension(name).as_deref() {
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "ico") => "file-image",
        Some(
            "zip" | "gz" | "tgz" | "xz" | "bz2" | "zst" | "tar" | "7z" | "rar" | "txz" | "tbz2",
        ) => "file-zip",
        Some("deb" | "rpm" | "jar" | "whl" | "apk") => "file-archive",
        Some("exe" | "msi") => "run",
        Some(
            "conf" | "cfg" | "ini" | "toml" | "yaml" | "yml" | "service" | "env" | "properties",
        ) => "file-config",
        Some("sh" | "bash" | "zsh" | "fish") => "file-script",
        Some("log") => "file-log",
        Some(
            "rs" | "py" | "js" | "ts" | "tsx" | "jsx" | "go" | "c" | "h" | "cpp" | "java" | "rb"
            | "php" | "html" | "css" | "json" | "xml" | "sql" | "lua" | "swift" | "kt" | "dart"
            | "vue",
        ) => "file-code",
        Some("txt" | "md" | "csv" | "rst") => "file-text",
        None if name.starts_with('.') => "file-config",
        _ => "file",
    }
}

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let name = path.trim_start_matches("icons/").trim_end_matches(".svg");
        Ok(glyph_svg(name).map(|s| Cow::Owned(s.into_bytes())))
    }

    fn list(&self, _path: &str) -> Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_is_bundled() {
        for name in [
            "explorer",
            "terminal",
            "taskmgr",
            "settings",
            "notepad",
            "photos",
            "logo",
            "folder",
            "file",
            "wall:ribbons-dark",
            "thumb:dusk",
        ] {
            assert!(bundled_bytes(name).is_some(), "{name}");
        }
        assert!(matches!(
            bundled_bytes("wall:dusk").unwrap().1,
            ImageFormat::Jpeg
        ));
        assert!(matches!(bundled_bytes("logo").unwrap().1, ImageFormat::Png));
    }

    #[test]
    fn glyphs_are_svg() {
        for g in ["back", "close", "search", "power", "dot"] {
            assert!(glyph_svg(g).unwrap().starts_with("<svg"), "{g}");
        }
        assert_eq!(file_icon("nginx.conf", false, false), "file-config");
        assert_eq!(file_icon("x", true, false), "folder");
        assert_eq!(file_icon("deploy.sh", false, false), "file-script");
    }
}
