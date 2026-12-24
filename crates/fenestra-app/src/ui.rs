//! Small building blocks in the Windows 11 style, shared by every app.

use std::future::Future;
use std::sync::Arc;

use gpui::{
    div, img, prelude::*, px, svg, App, BoxShadow, Div, ElementId, Entity, Hsla, Img, Rgba,
    SharedString, Stateful, Svg, Window,
};

use crate::assets;
use crate::text_input::TextInput;
use crate::theme::Theme;

/// The SSH engine, shared by every view.
pub struct Bridge(pub Arc<fenestra_core::Engine>);

impl gpui::Global for Bridge {}

/// Runs `fut` on the SSH engine. Await the result in `cx.spawn`.
pub fn io<T: Send + 'static>(
    cx: &App,
    fut: impl Future<Output = T> + Send + 'static,
) -> impl Future<Output = anyhow::Result<T>> + Send + 'static {
    cx.global::<Bridge>().0.run(fut)
}

/// The person said No on the elevation prompt.
#[derive(Debug, thiserror::Error)]
#[error("Admin permission wasn't given, so nothing changed.")]
pub struct Cancelled;

/// True for errors that need no message, like a cancelled prompt.
pub fn is_cancelled(e: &anyhow::Error) -> bool {
    e.is::<Cancelled>()
}

/// Runs an admin action on the engine. When sudo wants a password, shows the
/// elevation prompt and tries again once a working password is held.
pub async fn admin<T, F, Fut>(
    ctx: &crate::desktop::AppCtx,
    reason: &str,
    cx: &mut gpui::AsyncApp,
    make: F,
) -> anyhow::Result<T>
where
    F: Fn() -> Fut,
    Fut: Future<Output = anyhow::Result<T>> + Send + 'static,
    T: Send + 'static,
{
    let engine = cx.update(|cx| cx.global::<Bridge>().0.clone())?;
    loop {
        let res = engine.run(make()).await.and_then(|r| r);
        match res {
            Err(e) if e.is::<fenestra_core::SudoPasswordNeeded>() => {
                let rx = cx.update(|cx| ctx.elevate(reason.to_string(), cx))?;
                if !rx.await.unwrap_or(false) {
                    return Err(Cancelled.into());
                }
            }
            other => return other,
        }
    }
}

pub fn theme(cx: &App) -> &Theme {
    cx.global::<Theme>()
}

/// A tinted line icon.
pub fn glyph(name: &str, size: f32, color: impl Into<Hsla>) -> Svg {
    svg()
        .path(SharedString::from(format!("icons/{name}.svg")))
        .size(px(size))
        .flex_none()
        .text_color(color.into())
}

/// A colour icon.
pub fn icon(name: &str, size: f32) -> Img {
    img(assets::image(name)).size(px(size)).flex_none()
}

pub fn shadow(t: &Theme, y: f32, blur: f32) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: t.shadow.into(),
        offset: gpui::point(px(0.), px(y)),
        blur_radius: px(blur),
        spread_radius: px(0.),
    }]
}

/// A standard button.
pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    t: &Theme,
) -> Stateful<Div> {
    let hover = t.control_hover;
    let pressed = t.control_pressed;
    div()
        .id(id)
        .h(px(32.))
        .px(px(12.))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .rounded(px(4.))
        .bg(t.control)
        .border_1()
        .border_color(t.control_border)
        .text_size(px(14.))
        .text_color(t.text)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .active(move |s| s.bg(pressed))
        .child(label.into())
}

/// The highlighted button: the one action a dialog or page wants.
pub fn accent_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    t: &Theme,
) -> Stateful<Div> {
    let hover = t.accent_hover;
    div()
        .id(id)
        .h(px(32.))
        .px(px(12.))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .rounded(px(4.))
        .bg(t.accent)
        .text_size(px(14.))
        .text_color(t.on_accent)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(label.into())
}

/// A square button with only a glyph, for toolbars.
pub fn icon_button(id: impl Into<ElementId>, name: &str, t: &Theme) -> Stateful<Div> {
    let hover = t.hover;
    let pressed = t.pressed;
    div()
        .id(id)
        .size(px(32.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .active(move |s| s.bg(pressed))
        .child(glyph(name, 16., t.text))
}

/// A toolbar button with a glyph and a label (File Explorer's command bar).
pub fn tool_button(
    id: impl Into<ElementId>,
    name: &str,
    label: &str,
    t: &Theme,
    enabled: bool,
) -> Stateful<Div> {
    let hover = t.hover;
    let color = if enabled { t.text } else { t.text_disabled };
    let mut d = div()
        .id(id)
        .h(px(32.))
        .px(px(8.))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .rounded(px(4.))
        .text_size(px(13.))
        .text_color(color)
        .child(glyph(name, 16., color));
    if !label.is_empty() {
        d = d.child(label.to_string());
    }
    if enabled {
        d = d.cursor_pointer().hover(move |s| s.bg(hover));
    }
    d
}

/// An on/off switch.
pub fn toggle(on: bool, t: &Theme) -> Div {
    let knob = div()
        .size(px(12.))
        .rounded_full()
        .bg(if on { t.on_accent } else { t.text_muted });
    div()
        .w(px(40.))
        .h(px(20.))
        .flex_none()
        .rounded_full()
        .flex()
        .items_center()
        .px(px(4.))
        .when(on, |d| d.bg(t.accent).justify_end())
        .when(!on, |d| {
            d.border_1().border_color(t.text_muted).justify_start()
        })
        .child(knob)
}

/// A settings card.
pub fn card(t: &Theme) -> Div {
    div()
        .rounded(px(6.))
        .bg(t.card)
        .border_1()
        .border_color(t.card_border)
}

/// A thin progress bar.
pub fn bar(fraction: f32, color: Rgba, t: &Theme) -> Div {
    div()
        .h(px(4.))
        .w_full()
        .rounded_full()
        .bg(t.stroke_strong)
        .child(
            div()
                .h_full()
                .rounded_full()
                .bg(color)
                .w(gpui::relative(fraction.clamp(0.0, 1.0))),
        )
}

/// A text box frame around a [`TextInput`], with the accent underline when focused.
pub fn text_box(input: &Entity<TextInput>, window: &Window, cx: &App) -> Div {
    let t = theme(cx);
    let focused = input.read(cx).is_focused(window);
    div()
        .relative()
        .w_full()
        .min_h(px(32.))
        .px(px(10.))
        .flex()
        .items_center()
        .rounded(px(4.))
        .bg(if focused { t.input_focus } else { t.input })
        .border_1()
        .border_color(t.control_border)
        .text_size(px(14.))
        .child(input.clone())
        .when(focused, |d| {
            d.child(
                div()
                    .absolute()
                    .bottom(px(-1.))
                    .left(px(0.))
                    .right(px(0.))
                    .h(px(2.))
                    .rounded_b(px(4.))
                    .bg(t.accent),
            )
        })
}

pub fn section_title(text: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .text_size(px(14.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(t.text)
        .child(text.into())
}

/// `Dec 24, 2026 10:42 AM` in this computer's time zone.
pub fn format_time(secs: u64) -> String {
    use chrono::TimeZone;
    match chrono::Local.timestamp_opt(secs as i64, 0) {
        chrono::LocalResult::Single(t) => t.format("%-m/%-d/%Y %-I:%M %p").to_string(),
        _ => String::new(),
    }
}

/// Windows shows file sizes in whole KB.
pub fn size_kb(bytes: u64) -> String {
    let kb = bytes.div_ceil(1024);
    let s = kb.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    format!("{out} KB")
}

pub fn rate(bytes_per_sec: f64) -> String {
    let bits = bytes_per_sec * 8.0;
    if bits >= 1e9 {
        format!("{:.1} Gbps", bits / 1e9)
    } else if bits >= 1e6 {
        format!("{:.1} Mbps", bits / 1e6)
    } else if bits >= 1e3 {
        format!("{:.0} Kbps", bits / 1e3)
    } else {
        format!("{bits:.0} bps")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_like_explorer() {
        assert_eq!(size_kb(0), "0 KB");
        assert_eq!(size_kb(1), "1 KB");
        assert_eq!(size_kb(1024 * 1234), "1,234 KB");
        assert_eq!(rate(125_000.0), "1.0 Mbps");
    }
}
