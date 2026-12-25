//! The apps that open in desktop windows.

pub mod claude;
pub mod exe;
pub mod explorer;
pub mod notepad;
pub mod photos;
pub mod properties;
pub mod settings;
pub mod store;
pub mod taskmgr;
pub mod terminal;

pub fn bind_keys(cx: &mut gpui::App) {
    notepad::bind_keys(cx);
}
