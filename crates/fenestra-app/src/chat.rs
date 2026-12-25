//! What the Claude app and the assistant share: the items of a conversation
//! and how to draw them, including a small Markdown reader for replies.

use std::time::Duration;

use gpui::{
    div, prelude::*, px, Animation, AnimationExt, Context, Div, FontWeight, HighlightStyle, Rgba,
    SharedString, StyledText,
};

use crate::ui::glyph;

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ToolState {
    Running,
    Done,
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AskState {
    Waiting,
    Allowed,
    Denied,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub enum ChatItem {
    User(String),
    Reply(String),
    Tool {
        id: String,
        title: String,
        state: ToolState,
        output: String,
        open: bool,
    },
    Ask {
        key: usize,
        title: String,
        detail: String,
        state: AskState,
    },
    Note {
        error: bool,
        text: String,
    },
}

impl ChatItem {
    /// Adds streamed text to the last reply, or starts one.
    pub fn push_text(items: &mut Vec<ChatItem>, text: &str) {
        if let Some(ChatItem::Reply(r)) = items.last_mut() {
            r.push_str(text);
        } else {
            items.push(ChatItem::Reply(text.to_string()));
        }
    }

    pub fn finish_tool(items: &mut [ChatItem], tool_id: &str, ok: bool, out: String) {
        for it in items.iter_mut().rev() {
            if let ChatItem::Tool {
                id, state, output, ..
            } = it
            {
                if id == tool_id {
                    *state = if ok {
                        ToolState::Done
                    } else {
                        ToolState::Failed
                    };
                    *output = out;
                    return;
                }
            }
        }
    }
}

/// Colours for the two looks: a normal window, and the assistant's HUD.
#[derive(Clone, Copy)]
pub struct Palette {
    pub text: Rgba,
    pub muted: Rgba,
    pub accent: Rgba,
    pub user_bg: Rgba,
    pub user_text: Rgba,
    pub card: Rgba,
    pub card_border: Rgba,
    pub code_bg: Rgba,
    pub success: Rgba,
    pub danger: Rgba,
    /// Text size of messages.
    pub size: f32,
    /// Font for Claude's replies, if not the app's own.
    pub reply_font: Option<&'static str>,
}

/// A serif that reads like a book on each system.
pub fn serif() -> &'static str {
    if cfg!(target_os = "macos") {
        "New York"
    } else if cfg!(target_os = "windows") {
        "Georgia"
    } else {
        "DejaVu Serif"
    }
}

impl Palette {
    pub fn hud() -> Self {
        Self {
            text: gpui::rgb(0xe6fbff),
            muted: gpui::rgb(0x7fb6c4),
            accent: gpui::rgb(0x38d9f5),
            user_bg: gpui::rgba(0x38d9f533),
            user_text: gpui::rgb(0xe6fbff),
            card: gpui::rgba(0x0b1a2499),
            card_border: gpui::rgba(0x38d9f555),
            code_bg: gpui::rgba(0x02080ccc),
            success: gpui::rgb(0x5ef0a8),
            danger: gpui::rgb(0xff7a8a),
            size: 14.,
            reply_font: None,
        }
    }

    /// The Claude app's warm, quiet colours.
    pub fn claude(dark: bool) -> Self {
        if dark {
            Self {
                text: gpui::rgb(0xf5f4ee),
                muted: gpui::rgb(0xa6a39a),
                accent: gpui::rgb(0xd97757),
                user_bg: gpui::rgb(0x141413),
                user_text: gpui::rgb(0xf5f4ee),
                card: gpui::rgb(0x30302e),
                card_border: gpui::rgb(0x3e3e3a),
                code_bg: gpui::rgb(0x1f1e1d),
                success: gpui::rgb(0x7ccf8c),
                danger: gpui::rgb(0xf08c7c),
                size: 16.,
                reply_font: Some(serif()),
            }
        } else {
            Self {
                text: gpui::rgb(0x29261b),
                muted: gpui::rgb(0x73726c),
                accent: gpui::rgb(0xc6613f),
                user_bg: gpui::rgb(0xf0eee6),
                user_text: gpui::rgb(0x29261b),
                card: gpui::rgb(0xffffff),
                card_border: gpui::rgb(0xe3e1d7),
                code_bg: gpui::rgb(0xf5f4ed),
                success: gpui::rgb(0x2f7d47),
                danger: gpui::rgb(0xb3382c),
                size: 16.,
                reply_font: Some(serif()),
            }
        }
    }
}

/// A small Markdown reader: headings, lists, code blocks, **bold** and
/// `code`. Enough for chat replies.
pub fn markdown(text: &str, p: Palette, mono: &'static str) -> Div {
    let mut col = div().flex().flex_col().gap(px(6.));
    let mut in_code = false;
    let mut code = String::new();
    for line in text.split('\n') {
        if line.trim_start().starts_with("```") {
            if in_code {
                col = col.child(
                    div()
                        .p(px(10.))
                        .rounded(px(6.))
                        .bg(p.code_bg)
                        .font_family(mono)
                        .text_size(px(12.))
                        .child(code.trim_end().to_string()),
                );
                code.clear();
            }
            in_code = !in_code;
            continue;
        }
        if in_code {
            code.push_str(line);
            code.push('\n');
            continue;
        }
        let trimmed = line.trim_start();
        if trimmed.is_empty() {
            continue;
        }
        let (body, heading, bullet) = if let Some(h) = trimmed.strip_prefix("### ") {
            (h, 15., None)
        } else if let Some(h) = trimmed.strip_prefix("## ") {
            (h, 16., None)
        } else if let Some(h) = trimmed.strip_prefix("# ") {
            (h, 18., None)
        } else if let Some(b) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            (b, 0., Some("•".to_string()))
        } else if let Some((n, rest)) = trimmed.split_once(". ") {
            if !n.is_empty() && n.len() <= 3 && n.chars().all(|c| c.is_ascii_digit()) {
                (rest, 0., Some(format!("{n}.")))
            } else {
                (trimmed, 0., None)
            }
        } else {
            (trimmed, 0., None)
        };
        let styled = inline(body, p, mono);
        let row = match bullet {
            Some(b) => div()
                .flex()
                .gap(px(8.))
                .pl(px(4.))
                .child(div().flex_none().text_color(p.muted).child(b))
                .child(div().flex_1().min_w_0().child(styled)),
            None if heading > 0. => div()
                .pt(px(4.))
                .text_size(px(heading))
                .font_weight(FontWeight::SEMIBOLD)
                .child(styled),
            None => div().child(styled),
        };
        col = col.child(row);
    }
    if in_code && !code.is_empty() {
        col = col.child(
            div()
                .p(px(10.))
                .rounded(px(6.))
                .bg(p.code_bg)
                .font_family(mono)
                .text_size(px(12.))
                .child(code.trim_end().to_string()),
        );
    }
    col
}

/// **bold** and `code` inside one line.
fn inline(s: &str, p: Palette, _mono: &'static str) -> StyledText {
    let mut out = String::new();
    let mut hl: Vec<(std::ops::Range<usize>, HighlightStyle)> = Vec::new();
    let mut rest = s;
    while !rest.is_empty() {
        let bold = rest.find("**");
        let code = rest.find('`');
        let next = match (bold, code) {
            (Some(b), Some(c)) => Some(if b < c { (b, "**") } else { (c, "`") }),
            (Some(b), None) => Some((b, "**")),
            (None, Some(c)) => Some((c, "`")),
            (None, None) => None,
        };
        let Some((i, mark)) = next else {
            out.push_str(rest);
            break;
        };
        let after = &rest[i + mark.len()..];
        let Some(j) = after.find(mark) else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..i]);
        let start = out.len();
        out.push_str(&after[..j]);
        let style = if mark == "**" {
            HighlightStyle {
                font_weight: Some(FontWeight::BOLD),
                ..Default::default()
            }
        } else {
            HighlightStyle {
                color: Some(p.accent.into()),
                background_color: Some(p.code_bg.into()),
                ..Default::default()
            }
        };
        hl.push((start..out.len(), style));
        rest = &after[j + mark.len()..];
    }
    StyledText::new(SharedString::from(out)).with_highlights(hl)
}

/// Claude's spark, turning and breathing while Claude works on a reply.
pub fn thinking_spark(color: Rgba, size: f32) -> impl IntoElement {
    glyph("spark", size, color).with_animation(
        "spark",
        Animation::new(Duration::from_millis(2400)).repeat(),
        move |g, delta| {
            let turn = delta * std::f32::consts::TAU;
            g.with_transformation(gpui::Transformation::rotate(gpui::radians(turn)))
                .opacity(0.65 + 0.35 * (turn * 2.0).cos().abs())
        },
    )
}

/// Three dots that pulse while Claude is working.
pub fn thinking_dots(color: Rgba) -> impl IntoElement {
    div().flex().gap(px(5.)).children((0..3).map(move |i| {
        div().size(px(6.)).rounded_full().bg(color).with_animation(
            ("think", i as u32),
            Animation::new(Duration::from_millis(1100)).repeat(),
            move |d, delta| {
                let phase = (delta * 3.0 - i as f32 * 0.5).rem_euclid(3.0);
                d.opacity(if phase < 1.0 {
                    0.3 + 0.7 * (1.0 - (phase - 0.5).abs() * 2.0)
                } else {
                    0.3
                })
            },
        )
    }))
}

/// Draws a conversation. `on_answer(key, allow)` answers an approval card;
/// `on_toggle(index)` opens or closes a tool's output.
pub fn transcript<V: 'static>(
    items: &[ChatItem],
    p: Palette,
    mono: &'static str,
    cx: &mut Context<V>,
    on_answer: fn(&mut V, usize, bool, &mut Context<V>),
    on_toggle: fn(&mut V, usize, &mut Context<V>),
) -> Div {
    let mut col = div().flex().flex_col().gap(px(12.));
    for (i, it) in items.iter().enumerate() {
        let el =
            match it {
                ChatItem::User(t) => div().flex().justify_end().child(
                    div()
                        .max_w(px(520.))
                        .px(px(14.))
                        .py(px(9.))
                        .rounded(px(14.))
                        .bg(p.user_bg)
                        .text_color(p.user_text)
                        .text_size(px(p.size))
                        .line_height(px(p.size * 1.5))
                        .child(t.clone()),
                ),
                ChatItem::Reply(t) => div()
                    .text_size(px(p.size))
                    .line_height(px(p.size * 1.6))
                    .text_color(p.text)
                    .when_some(p.reply_font, |d, f| d.font_family(f))
                    .child(markdown(t, p, mono)),
                ChatItem::Tool {
                    title,
                    state,
                    output,
                    open,
                    ..
                } => {
                    let (g, c) = match state {
                        ToolState::Running => ("refresh", p.accent),
                        ToolState::Done => ("check", p.success),
                        ToolState::Failed => ("error", p.danger),
                    };
                    let show = *open && !output.is_empty();
                    div()
                        .flex()
                        .flex_col()
                        .rounded(px(8.))
                        .bg(p.card)
                        .border_1()
                        .border_color(p.card_border)
                        .child(
                            div()
                                .id(("tool", i))
                                .px(px(12.))
                                .py(px(8.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .cursor_pointer()
                                .child(glyph(g, 14., c))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(13.))
                                        .text_color(p.text)
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .child(title.clone()),
                                )
                                .when(*state == ToolState::Running, |d| {
                                    d.child(thinking_dots(p.accent))
                                })
                                .when(*state != ToolState::Running && !output.is_empty(), |d| {
                                    d.child(glyph(
                                        if *open { "chevron-up" } else { "chevron-down" },
                                        12.,
                                        p.muted,
                                    ))
                                })
                                .on_click(cx.listener(move |v, _, _, cx| on_toggle(v, i, cx))),
                        )
                        .when(show, |d| {
                            d.child(
                                div()
                                    .mx(px(10.))
                                    .mb(px(10.))
                                    .p(px(10.))
                                    .max_h(px(260.))
                                    .overflow_hidden()
                                    .rounded(px(6.))
                                    .bg(p.code_bg)
                                    .font_family(mono)
                                    .text_size(px(11.))
                                    .text_color(p.muted)
                                    .child(output.clone()),
                            )
                        })
                }
                ChatItem::Ask {
                    key,
                    title,
                    detail,
                    state,
                } => {
                    let key = *key;
                    let waiting = *state == AskState::Waiting;
                    if !waiting {
                        // Once answered, an approval shrinks to one quiet
                        // line, as tool steps do in Claude's app.
                        let (g, c, word) = if *state == AskState::Allowed {
                            ("check", p.success, "Allowed")
                        } else {
                            ("close", p.muted, "Not allowed")
                        };
                        col = col.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_size(px(12.))
                                .text_color(p.muted)
                                .child(glyph(g, 12., c))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .child(format!("{word}: {title}")),
                                ),
                        );
                        continue;
                    }
                    div()
                        .p(px(14.))
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .rounded(px(8.))
                        .bg(p.card)
                        .border_1()
                        .border_color(if waiting { p.accent } else { p.card_border })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(glyph("shield", 16., p.accent))
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text)
                                        .child(if waiting { "Allow this?" } else { "Asked to:" }),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(p.text)
                                .child(title.clone()),
                        )
                        .when(
                            !detail.is_empty()
                                && !(title.contains(detail.as_str()) && !detail.contains('\n')),
                            |d| {
                                d.child(
                                    div()
                                        .p(px(10.))
                                        .max_h(px(200.))
                                        .overflow_hidden()
                                        .rounded(px(6.))
                                        .bg(p.code_bg)
                                        .font_family(mono)
                                        .text_size(px(12.))
                                        .text_color(p.text)
                                        .child(detail.clone()),
                                )
                            },
                        )
                        .child(match state {
                            AskState::Waiting => div()
                                .flex()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .id(("allow", key))
                                        .h(px(30.))
                                        .px(px(16.))
                                        .flex()
                                        .items_center()
                                        .rounded(px(4.))
                                        .bg(p.accent)
                                        .text_color(gpui::rgb(0x041016))
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .cursor_pointer()
                                        .child("Allow")
                                        .on_click(cx.listener(move |v, _, _, cx| {
                                            on_answer(v, key, true, cx)
                                        })),
                                )
                                .child(
                                    div()
                                        .id(("deny", key))
                                        .h(px(30.))
                                        .px(px(16.))
                                        .flex()
                                        .items_center()
                                        .rounded(px(4.))
                                        .border_1()
                                        .border_color(p.card_border)
                                        .text_color(p.text)
                                        .text_size(px(13.))
                                        .cursor_pointer()
                                        .child("Don't allow")
                                        .on_click(cx.listener(move |v, _, _, cx| {
                                            on_answer(v, key, false, cx)
                                        })),
                                ),
                            AskState::Allowed => div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .text_size(px(12.))
                                .text_color(p.success)
                                .child(glyph("check", 12., p.success))
                                .child("Allowed"),
                            AskState::Denied => div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .text_size(px(12.))
                                .text_color(p.muted)
                                .child(glyph("close", 12., p.muted))
                                .child("Not allowed"),
                        })
                }
                ChatItem::Note { error, text } => div()
                    .flex()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .text_color(if *error { p.danger } else { p.muted })
                    .child(glyph(
                        if *error { "warning" } else { "info" },
                        14.,
                        if *error { p.danger } else { p.muted },
                    ))
                    .child(div().flex_1().child(text.clone())),
            };
        col = col.child(el);
    }
    col
}
