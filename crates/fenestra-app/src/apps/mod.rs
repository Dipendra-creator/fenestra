//! The apps that open in desktop windows.

pub mod claude;
pub mod cleanup;
pub mod containers;
pub mod events;
pub mod exe;
pub mod explorer;
pub mod notepad;
pub mod photos;
pub mod properties;
pub mod remote;
pub mod scheduler;
pub mod settings;
pub mod store;
pub mod taskmgr;
pub mod terminal;
pub mod web;

pub fn bind_keys(cx: &mut gpui::App) {
    notepad::bind_keys(cx);
}
