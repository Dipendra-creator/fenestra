//! Event Viewer: the server's system journal, like Windows' Event Viewer.
//!
//! Reading every program's log usually needs admin rights, so the first
//! read asks for them the same way Task Manager does. Nothing here changes
//! the server.

use std::time::Duration;

use fenestra_core::events::{self, Event, Log, Query, Summary};
use gpui::{
    div, prelude::*, px, App, ClipboardItem, Context, Entity, FocusHandle, Focusable, FontWeight,
    Rgba, SharedString, Task, Window,
};

use crate::desktop::{AppCtx, Launch};
use crate::text_input::{InputEvent, TextInput};
use crate::theme::Theme;
use crate::ui::{self, glyph, theme};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    Overview,
    Log(Log),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
    Errors,
    Warnings,
    Information,
    All,
}

impl Level {
    fn max_priority(self) -> u8 {
        match self {
            Level::Errors => 3,
            Level::Warnings => 4,
            Level::Information => 6,
            Level::All => 7,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Span {
    Hour,
    Day,
    Week,
    Ever,
}

impl Span {
    fn secs(self) -> Option<u64> {
        match self {
            Span::Hour => Some(3600),
            Span::Day => Some(86_400),
            Span::Week => Some(7 * 86_400),
            Span::Ever => None,
        }
    }
}

enum Load {
    Loading,
    Ready,
    Failed(String),
    NeedsAdmin,
}

pub struct EventViewer {
    ctx: AppCtx,
    view: View,
    level: Level,
    span: Span,
    source: Option<String>,
    search: Entity<TextInput>,
    summary: Option<Summary>,
    events: Vec<Event>,
    /// The last few errors, for the overview.
    recent: Vec<Event>,
    selected: Option<String>,
    load: Load,
    live: bool,
    generation: usize,
    _live: Option<Task<()>>,
    focus: FocusHandle,
}

impl EventViewer {
    pub fn new(
        ctx: AppCtx,
        source: Option<String>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| TextInput::new(cx).placeholder("Search messages"));
        cx.subscribe(&search, |this, _, ev, cx| {
            if matches!(ev, InputEvent::Submit) {
                this.reload(cx);
            }
        })
        .detach();
        let mut this = Self {
            ctx,
            view: if source.is_some() {
                View::Log(Log::All)
            } else {
                View::Overview
            },
            level: Level::Information,
            span: if source.is_some() {
                Span::Week
            } else {
                Span::Day
            },
            source,
            search,
            summary: None,
            events: Vec::new(),
            recent: Vec::new(),
            selected: None,
            load: Load::Loading,
            live: false,
            generation: 0,
            _live: None,
            focus: cx.focus_handle(),
        };
        this.reload(cx);
        this
    }

    fn query(&self, cx: &App) -> Query {
        let text = self.search.read(cx).text().trim().to_string();
        Query {
            log: match self.view {
                View::Log(l) => l,
                View::Overview => Log::All,
            },
            max_priority: self.level.max_priority(),
            since_secs: self.span.secs(),
            source: self.source.clone(),
            text: (!text.is_empty()).then_some(text),
            limit: 500,
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        if !matches!(self.load, Load::Ready) {
            self.load = Load::Loading;
        }
        cx.notify();
        let overview = self.view == View::Overview;
        let q = if overview {
            Query {
                max_priority: 3,
                limit: 50,
                ..Query::default()
            }
        } else {
            self.query(cx)
        };
        let ctx = self.ctx.clone();
        let server = self.ctx.server.clone();
        cx.spawn(async move |this, cx| {
            let res = ui::admin(&ctx, "Read the server's event logs", cx, || {
                let (server, q) = (server.clone(), q.clone());
                async move {
                    let root = server.is_root();
                    let summary = server
                        .session
                        .exec_admin(&events::summary_command(), root)
                        .await?;
                    let list = server
                        .session
                        .exec_admin(&events::command(&q), root)
                        .await?;
                    anyhow::Ok((
                        events::parse_summary(&summary.stdout),
                        events::parse(&list.stdout),
                        events::problem(&list.stdout),
                    ))
                }
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                match res {
                    Ok((summary, list, problem)) => {
                        if !summary.has_journal && list.is_empty() {
                            this.load = Load::Failed(problem.unwrap_or_else(|| {
                                "This server doesn't keep a system journal, so there are no events to show. Its older text logs are in /var/log.".into()
                            }));
                        } else {
                            this.load = Load::Ready;
                        }
                        this.summary = Some(summary);
                        if overview {
                            this.recent = list;
                        } else {
                            this.events = list;
                            if let Some(sel) = &this.selected {
                                if !this.events.iter().any(|e| &e.cursor == sel) {
                                    this.selected = None;
                                }
                            }
                        }
                    }
                    Err(e) if ui::is_cancelled(&e) => this.load = Load::NeedsAdmin,
                    Err(e) => this.load = Load::Failed(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_view(&mut self, view: View, cx: &mut Context<Self>) {
        self.view = view;
        self.selected = None;
        self.reload(cx);
    }

    fn set_live(&mut self, on: bool, cx: &mut Context<Self>) {
        self.live = on;
        self._live = on.then(|| {
            cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                let Ok(go) = this.update(cx, |t, cx| {
                    if t.live && matches!(t.view, View::Log(_)) {
                        t.reload(cx);
                    }
                    t.live
                }) else {
                    break;
                };
                if !go {
                    break;
                }
            })
        });
        if on {
            self.reload(cx);
        }
        cx.notify();
    }

    fn show_source(&mut self, source: Option<String>, cx: &mut Context<Self>) {
        self.source = source;
        if self.view == View::Overview {
            self.view = View::Log(Log::All);
            if self.span == Span::Day {
                self.span = Span::Week;
            }
        }
        self.selected = None;
        self.reload(cx);
    }

    fn level_color(t: &Theme, p: u8) -> Rgba {
        match p {
            0..=3 => t.danger,
            4 => t.warning,
            _ => t.info,
        }
    }

    fn level_glyph(p: u8) -> &'static str {
        match p {
            0..=3 => "error",
            4 => "warning",
            _ => "info",
        }
    }

    fn time_text(e: &Event) -> String {
        use chrono::TimeZone;
        match chrono::Local.timestamp_opt(e.secs() as i64, 0) {
            chrono::LocalResult::Single(t) => t.format("%-m/%-d/%Y %-I:%M:%S %p").to_string(),
            _ => String::new(),
        }
    }

    fn rail(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let hover = t.hover;
        let views = [
            (View::Overview, "gauge", "Overview"),
            (View::Log(Log::All), "list-tree", "All events"),
            (View::Log(Log::System), "server", "System"),
            (View::Log(Log::Security), "shield", "Security"),
        ];
        let item = |id: SharedString, active: bool, g: &'static str, label: SharedString| {
            div()
                .id(id)
                .h(px(34.))
                .px(px(12.))
                .relative()
                .flex()
                .items_center()
                .gap(px(12.))
                .rounded(px(4.))
                .text_size(px(13.))
                .when(active, |d| d.bg(t.selected))
                .hover(move |s| s.bg(hover))
                .when(active, |d| {
                    d.child(
                        div()
                            .absolute()
                            .left(px(0.))
                            .top(px(9.))
                            .w(px(3.))
                            .h(px(16.))
                            .rounded_full()
                            .bg(t.accent),
                    )
                })
                .child(glyph(g, 16., t.text))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(label),
                )
        };
        let mut rail = div()
            .w(px(210.))
            .flex_none()
            .p(px(6.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .bg(t.window)
            .children(views.into_iter().map(|(v, g, label)| {
                let active = self.view == v && (self.source.is_none() || v == View::Overview);
                item(label.into(), active, g, label.into()).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.source = None;
                        this.set_view(v, cx)
                    },
                ))
            }));
        let sources = self
            .summary
            .as_ref()
            .map(|s| s.sources.clone())
            .unwrap_or_default();
        if !sources.is_empty() {
            rail = rail.child(
                div()
                    .px(px(12.))
                    .pt(px(14.))
                    .pb(px(4.))
                    .text_size(px(12.))
                    .text_color(t.text_muted)
                    .child("Programs and services"),
            );
            let mut list = div()
                .id("ev-sources")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(2.));
            for (i, s) in sources.into_iter().enumerate() {
                let active = self.source.as_deref() == Some(s.as_str());
                let name = s.clone();
                list = list.child(
                    item(
                        SharedString::from(format!("ev-src-{i}")),
                        active,
                        "note",
                        s.into(),
                    )
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.show_source(Some(name.clone()), cx)),
                    ),
                );
            }
            rail = rail.child(list);
        }
        rail
    }

    fn chip(
        id: impl Into<SharedString>,
        label: &str,
        on: bool,
        t: &Theme,
    ) -> gpui::Stateful<gpui::Div> {
        let hover = t.control_hover;
        div()
            .id(gpui::ElementId::Name(id.into()))
            .h(px(28.))
            .px(px(10.))
            .flex()
            .items_center()
            .rounded(px(14.))
            .text_size(px(12.))
            .border_1()
            .when(on, |d| {
                d.bg(t.accent)
                    .text_color(t.on_accent)
                    .border_color(t.accent)
            })
            .when(!on, |d| {
                d.bg(t.control)
                    .border_color(t.control_border)
                    .hover(move |s| s.bg(hover))
            })
            .child(label.to_string())
    }

    fn overview(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.summary.clone().unwrap_or_default();
        let tile = |id: &'static str, g: &'static str, color: Rgba, n: u64, label: &str| {
            ui::card(t)
                .id(id)
                .flex_1()
                .p(px(16.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .cursor_pointer()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(glyph(g, 18., color))
                        .child(div().text_size(px(13.)).child(label.to_string())),
                )
                .child(
                    div()
                        .text_size(px(28.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(n.to_string()),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(t.text_muted)
                        .child("in the last 24 hours"),
                )
        };
        let tiles = div()
            .flex()
            .gap(px(12.))
            .child(
                tile("ev-t-crit", "error", t.danger, s.critical, "Critical").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.level = Level::Errors;
                        this.span = Span::Day;
                        this.set_view(View::Log(Log::All), cx)
                    },
                )),
            )
            .child(
                tile("ev-t-err", "error", t.danger, s.errors, "Errors").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.level = Level::Errors;
                        this.span = Span::Day;
                        this.set_view(View::Log(Log::All), cx)
                    },
                )),
            )
            .child(
                tile("ev-t-warn", "warning", t.warning, s.warnings, "Warnings").on_click(
                    cx.listener(|this, _, _, cx| {
                        this.level = Level::Warnings;
                        this.span = Span::Day;
                        this.set_view(View::Log(Log::All), cx)
                    }),
                ),
            );
        let recent: Vec<Event> = self.recent.iter().take(12).cloned().collect();
        let hover = t.hover;
        let mut list = div().flex().flex_col();
        if recent.is_empty() {
            list = list.child(
                div()
                    .p(px(14.))
                    .text_size(px(13.))
                    .text_color(t.text_muted)
                    .child("No errors in the last 24 hours."),
            );
        }
        for (i, e) in recent.into_iter().enumerate() {
            let cursor = e.cursor.clone();
            let src = e.source.clone();
            list = list.child(
                div()
                    .id(("ev-recent", i))
                    .px(px(14.))
                    .py(px(8.))
                    .flex()
                    .gap(px(10.))
                    .items_start()
                    .rounded(px(4.))
                    .hover(move |s| s.bg(hover))
                    .child(glyph(
                        Self::level_glyph(e.priority),
                        16.,
                        Self::level_color(t, e.priority),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(first_line(&e.message)),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(t.text_muted)
                                    .child(format!("{} · {}", e.source, Self::time_text(&e))),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.level = Level::Errors;
                        this.selected = Some(cursor.clone());
                        this.show_source(Some(src.clone()), cx);
                    })),
            );
        }
        div()
            .id("ev-overview")
            .flex_1()
            .overflow_y_scroll()
            .p(px(20.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(tiles)
            .child(ui::section_title("Recent errors", t))
            .child(ui::card(t).p(px(4.)).child(list))
    }

    fn table(&self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let levels = [
            (Level::Errors, "Errors"),
            (Level::Warnings, "Warnings and errors"),
            (Level::Information, "Information"),
            (Level::All, "Everything"),
        ];
        let spans = [
            (Span::Hour, "Last hour"),
            (Span::Day, "Last 24 hours"),
            (Span::Week, "Last 7 days"),
            (Span::Ever, "Any time"),
        ];
        let mut filters = div().flex().flex_wrap().gap(px(6.)).items_center();
        for (l, label) in levels {
            filters = filters.child(
                Self::chip(format!("ev-l-{label}"), label, self.level == l, t).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.level = l;
                        this.reload(cx)
                    }),
                ),
            );
        }
        filters = filters.child(div().w(px(10.)));
        for (s, label) in spans {
            filters = filters.child(
                Self::chip(format!("ev-s-{label}"), label, self.span == s, t).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.span = s;
                        this.reload(cx)
                    }),
                ),
            );
        }
        let head = div()
            .h(px(30.))
            .px(px(18.))
            .flex()
            .items_center()
            .text_size(px(12.))
            .text_color(t.text_muted)
            .border_b_1()
            .border_color(t.stroke)
            .child(div().w(px(120.)).child("Level"))
            .child(div().w(px(180.)).child("Date and time"))
            .child(div().w(px(150.)).child("Source"))
            .child(div().flex_1().child("Message"));
        let hover = t.hover;
        let mut rows = div()
            .id("ev-rows")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(8.));
        if self.events.is_empty() && matches!(self.load, Load::Ready) {
            rows = rows.child(
                div()
                    .p(px(16.))
                    .text_size(px(13.))
                    .text_color(t.text_muted)
                    .child("No events match. Try a longer time or a lower level."),
            );
        }
        for (i, e) in self.events.iter().enumerate() {
            let sel = self.selected.as_deref() == Some(e.cursor.as_str());
            let cursor = e.cursor.clone();
            let color = Self::level_color(t, e.priority);
            rows = rows.child(
                div()
                    .id(("ev-row", i))
                    .h(px(28.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .text_size(px(13.))
                    .rounded(px(4.))
                    .when(sel, |d| d.bg(t.accent_soft))
                    .hover(move |s| s.bg(hover))
                    .child(
                        div()
                            .w(px(120.))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(glyph(Self::level_glyph(e.priority), 14., color))
                            .child(events::level_name(e.priority)),
                    )
                    .child(
                        div()
                            .w(px(180.))
                            .text_color(t.text_muted)
                            .child(Self::time_text(e)),
                    )
                    .child(
                        div()
                            .w(px(150.))
                            .pr(px(8.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(e.source.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(first_line(&e.message)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = Some(cursor.clone());
                        cx.notify();
                    })),
            );
        }
        let search = div()
            .w(px(260.))
            .child(ui::text_box(&self.search, window, cx));
        let mut bar = div()
            .px(px(18.))
            .py(px(10.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(search)
                    .child(
                        ui::tool_button("ev-refresh", "refresh", "Refresh", t, true)
                            .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                    )
                    .child(
                        div()
                            .id("ev-live")
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(13.))
                            .cursor_pointer()
                            .child(ui::toggle(self.live, t))
                            .child("Live")
                            .on_click(cx.listener(|this, _, _, cx| {
                                let on = !this.live;
                                this.set_live(on, cx)
                            })),
                    ),
            )
            .child(filters);
        if let Some(src) = &self.source {
            bar = bar.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .text_color(t.text_muted)
                    .child(format!("Only {src}"))
                    .child(
                        ui::tool_button("ev-clear-src", "close", "Show all programs", t, true)
                            .on_click(cx.listener(|this, _, _, cx| this.show_source(None, cx))),
                    ),
            );
        }
        let detail = self
            .selected
            .as_ref()
            .and_then(|c| self.events.iter().find(|e| &e.cursor == c))
            .cloned()
            .map(|e| self.detail(&e, t, cx).into_any_element());
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(bar)
            .child(head)
            .child(rows)
            .children(detail)
    }

    fn detail(&self, e: &Event, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let field = |label: &str, value: String| {
            div()
                .flex()
                .gap(px(6.))
                .text_size(px(12.))
                .child(div().text_color(t.text_muted).child(label.to_string()))
                .child(value)
        };
        let copy_text = format!(
            "{} {} {}[{}]: {}",
            Self::time_text(e),
            events::level_name(e.priority),
            e.source,
            e.pid.map(|p| p.to_string()).unwrap_or_default(),
            e.message
        );
        let source = e.source.clone();
        let unit = e
            .unit
            .clone()
            .filter(|u| u.ends_with(".service") && !u.starts_with("session-"));
        let ctx = self.ctx.clone();
        let mut actions = div()
            .flex()
            .gap(px(6.))
            .child(
                ui::tool_button("ev-copy", "copy", "Copy", t, true).on_click(cx.listener(
                    move |_, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()))
                    },
                )),
            )
            .child(
                ui::tool_button("ev-only", "search", "Only this program", t, true).on_click(
                    cx.listener(move |this, _, _, cx| this.show_source(Some(source.clone()), cx)),
                ),
            );
        if unit.is_some() {
            actions = actions.child(
                ui::tool_button("ev-svc", "list-tree", "Open in Services", t, true).on_click(
                    move |_, window, cx| {
                        ctx.open(
                            Launch::TaskManager(Some(crate::apps::taskmgr::Page::Services)),
                            window,
                            cx,
                        )
                    },
                ),
            );
        }
        div()
            .h(px(210.))
            .flex_none()
            .border_t_1()
            .border_color(t.stroke)
            .bg(t.layer)
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(glyph(
                        Self::level_glyph(e.priority),
                        16.,
                        Self::level_color(t, e.priority),
                    ))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!(
                                "{} from {}",
                                events::level_name(e.priority),
                                e.source
                            )),
                    )
                    .child(div().flex_1())
                    .child(actions),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(18.))
                    .child(field("Logged", Self::time_text(e)))
                    .children(e.unit.clone().map(|u| field("Unit", u)))
                    .children(e.pid.map(|p| field("Process", p.to_string())))
                    .when(!e.host.is_empty(), |d| {
                        d.child(field("Computer", e.host.clone()))
                    }),
            )
            .child(
                div()
                    .id("ev-msg")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .rounded(px(4.))
                    .bg(t.card)
                    .border_1()
                    .border_color(t.card_border)
                    .p(px(10.))
                    .font_family("monospace")
                    .text_size(px(12.))
                    .child(e.message.clone()),
            )
    }
}

fn first_line(s: &str) -> String {
    let l = s.lines().next().unwrap_or("");
    if l.chars().count() > 300 {
        l.chars().take(300).collect::<String>() + "…"
    } else {
        l.to_string()
    }
}

impl Focusable for EventViewer {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for EventViewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let title = match (self.view, &self.source) {
            (_, Some(s)) => s.clone(),
            (View::Overview, _) => "Overview".into(),
            (View::Log(Log::All), _) => "All events".into(),
            (View::Log(Log::System), _) => "System".into(),
            (View::Log(Log::Security), _) => "Security".into(),
        };
        let body = match &self.load {
            Load::Loading => div()
                .flex_1()
                .p(px(24.))
                .text_size(px(13.))
                .text_color(t.text_muted)
                .child("Reading the server's events…")
                .into_any_element(),
            Load::NeedsAdmin => div()
                .flex_1()
                .p(px(24.))
                .flex()
                .flex_col()
                .gap(px(12.))
                .items_start()
                .child(
                    div()
                        .text_size(px(14.))
                        .child("Reading the server's events needs admin rights."),
                )
                .child(
                    ui::accent_button("ev-retry", "Try again", &t)
                        .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                )
                .into_any_element(),
            Load::Failed(msg) => div()
                .flex_1()
                .p(px(24.))
                .flex()
                .flex_col()
                .gap(px(12.))
                .items_start()
                .child(div().text_size(px(14.)).child(msg.clone()))
                .child(ui::button("ev-varlog", "Open /var/log", &t).on_click({
                    let ctx = self.ctx.clone();
                    move |_, window, cx| {
                        ctx.open(Launch::Explorer(Some("/var/log".into())), window, cx)
                    }
                }))
                .into_any_element(),
            Load::Ready => match self.view {
                View::Overview => self.overview(&t, cx).into_any_element(),
                View::Log(_) => self.table(&t, window, cx).into_any_element(),
            },
        };
        div()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .bg(t.window)
            .text_color(t.text)
            .child(self.rail(&t, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .bg(t.layer)
                    .rounded_tl(px(8.))
                    .child(
                        div()
                            .px(px(20.))
                            .pt(px(16.))
                            .text_size(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(body),
            )
    }
}
