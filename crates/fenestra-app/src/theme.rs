//! Colours in the Windows 11 style: a light and a dark mode, and an accent
//! colour the person picks in Settings > Personalization.

use gpui::{rgb, rgba, Global, Rgba};
use serde::{Deserialize, Serialize};

/// Accent colours: name, the shade used in light mode, the shade used in dark mode.
pub const ACCENTS: [(&str, u32, u32); 8] = [
    ("Blue", 0x005fb8, 0x60cdff),
    ("Teal", 0x00788a, 0x4fd6c8),
    ("Green", 0x0f7b0f, 0x7ed87a),
    ("Purple", 0x744da9, 0xc8a6ff),
    ("Pink", 0xbf0077, 0xff8ccf),
    ("Red", 0xc42b1c, 0xff99a4),
    ("Orange", 0xc75000, 0xffb36b),
    ("Slate", 0x4a5568, 0xb7c3d4),
];

pub const WALLPAPERS: [(&str, &str); 3] = [
    ("ribbons-dark", "Ribbons at night"),
    ("ribbons-light", "Ribbons by day"),
    ("dusk", "Dusk"),
];

/// What the person chose in Settings. Saved between runs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub dark: bool,
    pub accent: usize,
    pub wallpaper: String,
    pub transparency: bool,
    pub show_hidden: bool,
    pub explorer_icons: bool,
    pub terminal_font_size: f32,
    /// The Claude app's model.
    pub claude_model: Option<String>,
    /// What the assistant is called.
    pub assistant_name: String,
    /// The folder the assistant works in (home when unset).
    pub assistant_dir: Option<String>,
    /// The assistant's speaking voice.
    pub voice: String,
    /// Read the assistant's replies out loud.
    pub speak_replies: bool,
    /// Listen again after each reply, without pressing the mic.
    pub hands_free: bool,
    /// Whisper's language: "" lets it decide, or "hi", "en".
    pub voice_language: String,
    /// Clipboard history (Win+V). Off until turned on, as in Windows.
    pub clipboard_history: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            dark: true,
            accent: 0,
            wallpaper: "ribbons-dark".into(),
            transparency: true,
            show_hidden: false,
            explorer_icons: false,
            terminal_font_size: 14.0,
            claude_model: None,
            assistant_name: "Atlas".into(),
            assistant_dir: None,
            voice: "onyx".into(),
            speak_replies: true,
            hands_free: false,
            voice_language: String::new(),
            clipboard_history: false,
        }
    }
}

impl Global for AppSettings {}

fn a(c: u32, alpha: f32) -> Rgba {
    Rgba { a: alpha, ..rgb(c) }
}

/// Every colour the UI uses. Views read it with `cx.global::<Theme>()`.
#[derive(Clone, Debug)]
pub struct Theme {
    pub dark: bool,
    /// The window background (Mica).
    pub window: Rgba,
    /// The content area inside a window, one step up from `window`.
    pub layer: Rgba,
    pub card: Rgba,
    pub card_border: Rgba,
    pub stroke: Rgba,
    pub stroke_strong: Rgba,
    /// Standard buttons.
    pub control: Rgba,
    pub control_hover: Rgba,
    pub control_pressed: Rgba,
    pub control_border: Rgba,
    pub input: Rgba,
    pub input_focus: Rgba,
    /// Subtle fills for list rows and icon buttons.
    pub hover: Rgba,
    pub pressed: Rgba,
    pub selected: Rgba,
    pub text: Rgba,
    pub text_muted: Rgba,
    pub text_faint: Rgba,
    pub text_disabled: Rgba,
    pub accent: Rgba,
    pub accent_hover: Rgba,
    /// Text on an accent fill.
    pub on_accent: Rgba,
    pub accent_soft: Rgba,
    pub selection: Rgba,
    pub taskbar: Rgba,
    pub start: Rgba,
    pub start_footer: Rgba,
    pub flyout: Rgba,
    pub menu: Rgba,
    pub smoke: Rgba,
    pub shadow: Rgba,
    pub close_hover: Rgba,
    pub success: Rgba,
    pub warning: Rgba,
    pub danger: Rgba,
    pub info: Rgba,
    /// Task Manager's heat map, from cool to hot.
    pub heat: [Rgba; 4],
    // Used by the text editor.
    pub syn_key: Rgba,
    pub syn_string: Rgba,
    pub syn_number: Rgba,
    pub syn_bool: Rgba,
    pub syn_punct: Rgba,
    pub syn_var: Rgba,
}

impl Global for Theme {}

impl Theme {
    pub fn from_settings(s: &AppSettings) -> Self {
        let (_, light_accent, dark_accent) = ACCENTS[s.accent.min(ACCENTS.len() - 1)];
        let mut t = if s.dark {
            Self::dark(dark_accent)
        } else {
            Self::light(light_accent)
        };
        if !s.transparency {
            t.taskbar.a = 1.0;
            t.start.a = 1.0;
            t.flyout.a = 1.0;
            t.menu.a = 1.0;
        }
        t
    }

    fn dark(accent: u32) -> Self {
        let acc = rgb(accent);
        Self {
            dark: true,
            window: rgb(0x202020),
            layer: rgb(0x272727),
            card: rgb(0x2b2b2b),
            card_border: a(0x000000, 0.2),
            stroke: a(0xffffff, 0.08),
            stroke_strong: a(0xffffff, 0.14),
            control: a(0xffffff, 0.06),
            control_hover: a(0xffffff, 0.084),
            control_pressed: a(0xffffff, 0.033),
            control_border: a(0xffffff, 0.093),
            input: a(0xffffff, 0.06),
            input_focus: rgb(0x1f1f1f),
            hover: a(0xffffff, 0.061),
            pressed: a(0xffffff, 0.042),
            selected: a(0xffffff, 0.09),
            text: rgb(0xffffff),
            text_muted: a(0xffffff, 0.786),
            text_faint: a(0xffffff, 0.544),
            text_disabled: a(0xffffff, 0.363),
            accent: acc,
            accent_hover: Rgba { a: 0.9, ..acc },
            on_accent: rgb(0x000000),
            accent_soft: Rgba { a: 0.18, ..acc },
            selection: Rgba { a: 0.35, ..acc },
            taskbar: a(0x1c1c1c, 0.88),
            start: a(0x202020, 0.91),
            start_footer: a(0x1c1c1c, 0.55),
            flyout: a(0x242424, 0.91),
            menu: a(0x2c2c2c, 0.98),
            smoke: a(0x000000, 0.3),
            shadow: a(0x000000, 0.45),
            close_hover: rgb(0xc42b1c),
            success: rgb(0x6ccb5f),
            warning: rgb(0xfce100),
            danger: rgb(0xff99a4),
            info: rgb(0x60cdff),
            heat: [
                a(0xffa000, 0.06),
                a(0xffa000, 0.16),
                a(0xff7a00, 0.30),
                a(0xff4a00, 0.45),
            ],
            syn_key: rgb(0x9cdcfe),
            syn_string: rgb(0xce9178),
            syn_number: rgb(0xb5cea8),
            syn_bool: rgb(0x569cd6),
            syn_punct: rgb(0xa0a0a0),
            syn_var: acc,
        }
    }

    fn light(accent: u32) -> Self {
        let acc = rgb(accent);
        Self {
            dark: false,
            window: rgb(0xf3f3f3),
            layer: rgb(0xf9f9f9),
            card: rgb(0xfbfbfb),
            card_border: a(0x000000, 0.06),
            stroke: a(0x000000, 0.06),
            stroke_strong: a(0x000000, 0.12),
            control: a(0xffffff, 0.7),
            control_hover: a(0xf9f9f9, 0.5),
            control_pressed: a(0xf9f9f9, 0.3),
            control_border: a(0x000000, 0.075),
            input: a(0xffffff, 0.7),
            input_focus: rgb(0xffffff),
            hover: a(0x000000, 0.037),
            pressed: a(0x000000, 0.024),
            selected: a(0x000000, 0.06),
            text: a(0x000000, 0.896),
            text_muted: a(0x000000, 0.606),
            text_faint: a(0x000000, 0.446),
            text_disabled: a(0x000000, 0.361),
            accent: acc,
            accent_hover: Rgba { a: 0.9, ..acc },
            on_accent: rgb(0xffffff),
            accent_soft: Rgba { a: 0.12, ..acc },
            selection: Rgba { a: 0.25, ..acc },
            taskbar: a(0xf3f3f3, 0.86),
            start: a(0xf3f3f3, 0.90),
            start_footer: a(0xe9e9e9, 0.55),
            flyout: a(0xf6f6f6, 0.90),
            menu: a(0xf9f9f9, 0.98),
            smoke: a(0x000000, 0.3),
            shadow: a(0x000000, 0.22),
            close_hover: rgb(0xc42b1c),
            success: rgb(0x0f7b0f),
            warning: rgb(0x9d5d00),
            danger: rgb(0xc42b1c),
            info: rgb(0x005fb8),
            heat: [
                rgba(0xfff4c4ff),
                rgba(0xffe39aff),
                rgba(0xffc46bff),
                rgba(0xff9d4dff),
            ],
            syn_key: rgb(0x0451a5),
            syn_string: rgb(0xa31515),
            syn_number: rgb(0x098658),
            syn_bool: rgb(0x0000ff),
            syn_punct: rgb(0x606060),
            syn_var: acc,
        }
    }

    /// Heat map fill for a share from 0 to 1.
    pub fn heat_for(&self, share: f32) -> Option<Rgba> {
        match share {
            s if s < 0.02 => None,
            s if s < 0.15 => Some(self.heat[0]),
            s if s < 0.40 => Some(self.heat[1]),
            s if s < 0.70 => Some(self.heat[2]),
            _ => Some(self.heat[3]),
        }
    }
}

pub fn ui_font() -> &'static str {
    if cfg!(target_os = "windows") {
        "Segoe UI"
    } else if cfg!(target_os = "macos") {
        ".SystemUIFont"
    } else {
        "Inter"
    }
}
