//! Task Manager: processes, live performance graphs, services and users.

use std::collections::VecDeque;
use std::time::Duration;

use fenestra_core::parse::{human_bytes, human_uptime, Login, Process, Service};
use fenestra_core::ServiceAction;
use gpui::{
    canvas, div, fill, point, prelude::*, px, App, Bounds, Context, Entity, FocusHandle, Focusable,
    FontWeight, MouseButton, MouseDownEvent, PathBuilder, Pixels, Rgba, SharedString, Task, Window,
};

use crate::desktop::{AppCtx, Dialog, Launch, MenuItem, ToastKind};
use crate::monitor::{Monitor, HISTORY};
use crate::text_input::{InputEvent, TextInput};
use crate::theme::Theme;
use crate::ui::{self, glyph, io, theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Processes,
    Performance,
    Users,
    Services,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Graph {
    Cpu,
    Memory,
    Disk,
    Network,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Col {
    Name,
    Pid,
    User,
    Cpu,
    Mem,
}

pub struct TaskManager {
    ctx: AppCtx,
    page: Page,
    graph: Graph,
    procs: Vec<Process>,
    services: Vec<Service>,
    logins: Vec<Login>,
    selected_pid: Option<u32>,
    selected_unit: Option<String>,
    search: Entity<TextInput>,
    sort: (Col, bool),
    busy: Option<String>,
    focus: FocusHandle,
    _subs: Vec<gpui::Subscription>,
    _poll: Option<Task<()>>,
}

impl TaskManager {
    pub fn new(
        ctx: AppCtx,
        page: Option<Page>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search =
            cx.new(|cx| TextInput::new(cx).placeholder("Type a name, user or PID to search"));
        let subs = vec![
            cx.subscribe(&search, |_, _, ev, cx| {
                if let InputEvent::Changed = ev {
                    cx.notify();
                }
            }),
            cx.observe(&ctx.monitor, |_, _, cx| cx.notify()),
        ];
        let mut this = Self {
            ctx,
            page: page.unwrap_or(Page::Processes),
            graph: Graph::Cpu,
            procs: Vec::new(),
            services: Vec::new(),
            logins: Vec::new(),
            selected_pid: None,
            selected_unit: None,
            search,
            sort: (Col::Cpu, false),
            busy: None,
            focus: cx.focus_handle(),
            _subs: subs,
            _poll: None,
        };
        this.start_polling(cx);
        this
    }

    fn start_polling(&mut self, cx: &mut Context<Self>) {
        let server = self.ctx.server.clone();
        self._poll = Some(cx.spawn(async move |this, cx| loop {
            let Ok(page) = this.update(cx, |t, _| t.page) else {
                break;
            };
            let s = server.clone();
            match page {
                Page::Processes => {
                    if let Ok(f) = cx.update(|cx| io(cx, async move { s.processes().await })) {
                        if let Ok(Ok(p)) = f.await {
                            let _ = this.update(cx, |t, cx| {
                                t.procs = p;
                                cx.notify();
                            });
                        }
                    }
                }
                Page::Services => {
                    if let Ok(f) = cx.update(|cx| io(cx, async move { s.services().await })) {
                        if let Ok(Ok(v)) = f.await {
                            let _ = this.update(cx, |t, cx| {
                                t.services = v;
                                cx.notify();
                            });
                        }
                    }
                }
                Page::Users => {
                    if let Ok(f) = cx.update(|cx| io(cx, async move { s.logins().await })) {
                        if let Ok(Ok(v)) = f.await {
                            let _ = this.update(cx, |t, cx| {
                                t.logins = v;
                                cx.notify();
                            });
                        }
                    }
                }
                Page::Performance => {}
            }
            let wait = if page == Page::Services { 6 } else { 3 };
            cx.background_executor()
                .timer(Duration::from_secs(wait))
                .await;
        }));
    }

    fn set_page(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.page != page {
            self.page = page;
            self.start_polling(cx);
            cx.notify();
        }
    }

    fn end_process(&mut self, force: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pid) = self.selected_pid else { return };
        let name = self
            .procs
            .iter()
            .find(|p| p.pid == pid)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        let server = self.ctx.server.clone();
        let ctx = self.ctx.clone();
        let this = cx.entity().downgrade();
        let d = Dialog::confirm(
            format!("End {name} ({pid})?"),
            if force {
                "Forcing it to stop can lose work it hasn't saved."
            } else {
                "Fenestra asks it to stop. If it doesn't, use End task (force)."
            },
            if force {
                "End task (force)"
            } else {
                "End task"
            },
            move |_, cx| {
                let s = server.clone();
                let ctx = ctx.clone();
                let this = this.clone();
                let reason = format!("End {name} (process {pid})");
                cx.spawn(async move |cx| {
                    let res = ui::admin(&ctx, &reason, cx, || {
                        let s = s.clone();
                        async move { s.end_process(pid, force).await }
                    })
                    .await;
                    let _ = this.update(cx, |t, cx| {
                        match res {
                            Ok(()) => t.procs.retain(|p| p.pid != pid),
                            Err(e) if ui::is_cancelled(&e) => {}
                            Err(e) => {
                                ctx.toast(ToastKind::Error, "Couldn't end it", e.to_string(), cx)
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            },
        )
        .danger();
        self.ctx.dialog(d, window, cx);
    }

    fn service(&mut self, action: ServiceAction, cx: &mut Context<Self>) {
        let Some(unit) = self.selected_unit.clone() else {
            return;
        };
        let server = self.ctx.server.clone();
        let ctx = self.ctx.clone();
        self.busy = Some(format!("{} {}…", capitalize(action.verb()), unit));
        let u2 = unit.clone();
        let reason = format!("{} the {} service", capitalize(action.verb()), unit);
        cx.spawn(async move |this, cx| {
            let res = ui::admin(&ctx, &reason, cx, || {
                let (server, u2) = (server.clone(), u2.clone());
                async move { server.service_action(&u2, action).await }
            })
            .await;
            let _ = this.update(cx, |t, cx| {
                t.busy = None;
                match res {
                    Ok(()) => {
                        ctx.toast(
                            ToastKind::Success,
                            format!("{} {}", capitalize(action.verb()), unit),
                            "Done.",
                            cx,
                        );
                        t.start_polling(cx);
                    }
                    Err(e) if ui::is_cancelled(&e) => {}
                    Err(e) => ctx.toast(ToastKind::Error, "That didn't work", e.to_string(), cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn service_log(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(unit) = self.selected_unit.clone() else {
            return;
        };
        let server = self.ctx.server.clone();
        let u2 = unit.clone();
        let fut = io(cx, async move { server.service_log(&u2, 300).await });
        let ctx = self.ctx.clone();
        let handle = window.window_handle();
        cx.spawn(async move |_, cx| {
            let res = fut.await;
            let _ = handle.update(cx, |_, window, cx| match res {
                Ok(Ok(text)) => ctx.open(
                    Launch::NotepadText {
                        title: format!("{unit} log"),
                        text,
                    },
                    window,
                    cx,
                ),
                Ok(Err(e)) | Err(e) => {
                    ctx.toast(ToastKind::Error, "Couldn't read the log", e.to_string(), cx)
                }
            });
        })
        .detach();
    }

    fn filtered(&self, cx: &App) -> Vec<Process> {
        let q = self.search.read(cx).text().to_lowercase();
        let mut v: Vec<Process> = self
            .procs
            .iter()
            .filter(|p| {
                q.is_empty()
                    || p.name.to_lowercase().contains(&q)
                    || p.user.to_lowercase().contains(&q)
                    || p.pid.to_string() == q
                    || p.command.to_lowercase().contains(&q)
            })
            .cloned()
            .collect();
        let (col, asc) = self.sort;
        v.sort_by(|a, b| {
            let o = match col {
                Col::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                Col::Pid => a.pid.cmp(&b.pid),
                Col::User => a.user.cmp(&b.user),
                Col::Cpu => a
                    .cpu
                    .partial_cmp(&b.cpu)
                    .unwrap_or(std::cmp::Ordering::Equal),
                Col::Mem => a.rss.cmp(&b.rss),
            };
            if asc {
                o
            } else {
                o.reverse()
            }
        });
        v
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

impl Focusable for TaskManager {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// A line graph with a filled area, like Task Manager's.
fn graph(values: Vec<f32>, max: f32, color: Rgba, grid: Rgba, h: f32) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window, _| {
            // Grid lines.
            for i in 1..10 {
                let x = bounds.origin.x + bounds.size.width * (i as f32 / 10.);
                window.paint_quad(fill(
                    Bounds::new(
                        point(x, bounds.origin.y),
                        gpui::size(px(1.), bounds.size.height),
                    ),
                    grid,
                ));
            }
            for i in 1..5 {
                let y = bounds.origin.y + bounds.size.height * (i as f32 / 5.);
                window.paint_quad(fill(
                    Bounds::new(
                        point(bounds.origin.x, y),
                        gpui::size(bounds.size.width, px(1.)),
                    ),
                    grid,
                ));
            }
            if values.len() < 2 {
                return;
            }
            let step = bounds.size.width / (HISTORY as f32 - 1.);
            let start = HISTORY - values.len();
            let pt = |i: usize, v: f32| {
                let x = bounds.origin.x + step * (start + i) as f32;
                let y = bounds.origin.y + bounds.size.height * (1. - (v / max).clamp(0., 1.));
                point(x, y)
            };
            let mut area = PathBuilder::fill();
            area.move_to(point(pt(0, 0.).x, bounds.origin.y + bounds.size.height));
            for (i, v) in values.iter().enumerate() {
                area.line_to(pt(i, *v));
            }
            area.line_to(point(
                pt(values.len() - 1, 0.).x,
                bounds.origin.y + bounds.size.height,
            ));
            area.close();
            if let Ok(p) = area.build() {
                window.paint_path(p, Rgba { a: 0.18, ..color });
            }
            let mut line = PathBuilder::stroke(px(1.5));
            line.move_to(pt(0, values[0]));
            for (i, v) in values.iter().enumerate().skip(1) {
                line.line_to(pt(i, *v));
            }
            if let Ok(p) = line.build() {
                window.paint_path(p, color);
            }
        },
    )
    .w_full()
    .h(px(h))
}

/// A graph in the Performance list: which, its name, its reading, its points, its scale, its colour.
type GraphItem<'a> = (Graph, &'a str, String, Vec<f32>, f32, Rgba);

fn to_f32(q: &VecDeque<f64>) -> Vec<f32> {
    q.iter().map(|v| *v as f32).collect()
}

fn peak(q: &VecDeque<f64>) -> f32 {
    let m = q.iter().cloned().fold(0.0f64, f64::max) as f32;
    // Round the scale up so the graph has headroom.
    let mut scale = 1024.0f32 * 16.;
    while scale < m * 1.2 {
        scale *= 2.;
    }
    scale
}

impl Render for TaskManager {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let hover = t.hover;
        let pages = [
            (Page::Processes, "apps", "Processes"),
            (Page::Performance, "gauge", "Performance"),
            (Page::Users, "people", "Users"),
            (Page::Services, "list-tree", "Services"),
        ];
        let rail = div()
            .w(px(200.))
            .flex_none()
            .p(px(6.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .bg(t.window)
            .children(pages.into_iter().map(|(p, g, label)| {
                let active = self.page == p;
                div()
                    .id(label)
                    .h(px(38.))
                    .px(px(12.))
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .rounded(px(4.))
                    .text_size(px(14.))
                    .when(active, |d| d.bg(t.selected))
                    .hover(move |s| s.bg(hover))
                    .when(active, |d| {
                        d.child(
                            div()
                                .absolute()
                                .left(px(0.))
                                .top(px(11.))
                                .w(px(3.))
                                .h(px(16.))
                                .rounded_full()
                                .bg(t.accent),
                        )
                    })
                    .child(glyph(g, 18., t.text))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_page(p, cx)))
            }));

        let title = match self.page {
            Page::Processes => "Processes",
            Page::Performance => "Performance",
            Page::Users => "Users",
            Page::Services => "Services",
        };
        let mut actions = div().flex().gap(px(6.));
        match self.page {
            Page::Processes => {
                let on = self.selected_pid.is_some();
                actions = actions
                    .child(
                        ui::tool_button("tm-end", "close", "End task", &t, on)
                            .on_click(cx.listener(|this, _, w, cx| this.end_process(false, w, cx))),
                    )
                    .child(
                        ui::tool_button("tm-kill", "error", "Force", &t, on)
                            .on_click(cx.listener(|this, _, w, cx| this.end_process(true, w, cx))),
                    );
            }
            Page::Services => {
                let on = self.selected_unit.is_some();
                actions = actions
                    .child(
                        ui::tool_button("sv-start", "play", "Start", &t, on).on_click(
                            cx.listener(|this, _, _, cx| this.service(ServiceAction::Start, cx)),
                        ),
                    )
                    .child(ui::tool_button("sv-stop", "stop", "Stop", &t, on).on_click(
                        cx.listener(|this, _, _, cx| this.service(ServiceAction::Stop, cx)),
                    ))
                    .child(
                        ui::tool_button("sv-restart", "restart", "Restart", &t, on).on_click(
                            cx.listener(|this, _, _, cx| this.service(ServiceAction::Restart, cx)),
                        ),
                    )
                    .child(
                        ui::tool_button("sv-log", "note", "Log", &t, on)
                            .on_click(cx.listener(|this, _, w, cx| this.service_log(w, cx))),
                    );
            }
            _ => {}
        }

        let header = div()
            .h(px(52.))
            .px(px(20.))
            .flex()
            .items_center()
            .gap(px(16.))
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(div().flex_1())
            .when_some(self.busy.clone(), |d, b| {
                d.child(div().text_size(px(12.)).text_color(t.text_muted).child(b))
            })
            .child(actions);

        let body = match self.page {
            Page::Processes => self.render_processes(&t, cx).into_any_element(),
            Page::Performance => self.render_performance(&t, cx).into_any_element(),
            Page::Services => self.render_services(&t, cx).into_any_element(),
            Page::Users => self.render_users(&t).into_any_element(),
        };

        div()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(t.window)
            .child(
                div()
                    .h(px(44.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .w(px(420.))
                            .child(ui::text_box(&self.search, window, cx)),
                    ),
            )
            .child(
                div().flex_1().min_h_0().flex().child(rail).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .bg(t.layer)
                        .rounded_tl(px(8.))
                        .border_t_1()
                        .border_l_1()
                        .border_color(t.stroke)
                        .child(header)
                        .child(body),
                ),
            )
    }
}

impl TaskManager {
    fn render_processes(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.ctx.monitor.read(cx);
        let cpu_total = m.rates.cpu;
        let (used, total) = m.mem_used();
        let mem_pct = if total > 0 {
            used as f32 / total as f32 * 100.
        } else {
            0.
        };
        let rows = self.filtered(cx);
        let hover = t.hover;
        let col = |id: &'static str,
                   label: String,
                   sub: &'static str,
                   c: Col,
                   w: Option<f32>,
                   right: bool| {
            let arrow = (self.sort.0 == c).then_some(if self.sort.1 {
                "chevron-up"
            } else {
                "chevron-down"
            });
            let mut d = div()
                .id(id)
                .px(px(10.))
                .py(px(4.))
                .flex()
                .flex_col()
                .when(right, |d| d.items_end())
                .border_r_1()
                .border_color(t.stroke)
                .hover(move |s| s.bg(hover))
                .child(div().text_size(px(16.)).child(label))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .text_size(px(12.))
                        .text_color(t.text_muted)
                        .child(sub)
                        .when_some(arrow, |d, a| d.child(glyph(a, 10., t.text_muted))),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.sort = if this.sort.0 == c {
                        (c, !this.sort.1)
                    } else {
                        (c, matches!(c, Col::Name | Col::User | Col::Pid))
                    };
                    cx.notify();
                }));
            d = match w {
                Some(w) => d.w(px(w)).flex_none(),
                None => d.flex_1().min_w_0(),
            };
            d
        };
        let head = div()
            .flex()
            .px(px(8.))
            .border_b_1()
            .border_color(t.stroke)
            .child(col("p-name", String::new(), "Name", Col::Name, None, false))
            .child(col(
                "p-pid",
                String::new(),
                "PID",
                Col::Pid,
                Some(80.),
                true,
            ))
            .child(col(
                "p-user",
                String::new(),
                "User",
                Col::User,
                Some(110.),
                false,
            ))
            .child(col(
                "p-cpu",
                format!("{cpu_total:.0}%"),
                "CPU",
                Col::Cpu,
                Some(90.),
                true,
            ))
            .child(col(
                "p-mem",
                format!("{mem_pct:.0}%"),
                "Memory",
                Col::Mem,
                Some(110.),
                true,
            ));
        let cores = m.rates.cores.len().max(1) as f32;
        let list = div()
            .id("procs")
            .flex_1()
            .overflow_y_scroll()
            .px(px(8.))
            .children(rows.into_iter().enumerate().map(|(i, p)| {
                let sel = self.selected_pid == Some(p.pid);
                let pid = p.pid;
                let cpu_share = p.cpu / 100. / cores;
                let mem_share = if total > 0 {
                    p.rss as f32 / total as f32
                } else {
                    0.
                };
                let cell = |w: f32, text: String, heat: Option<Rgba>| {
                    div()
                        .w(px(w))
                        .h_full()
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .justify_end()
                        .when_some(heat, |d, h| d.bg(h))
                        .child(text)
                };
                div()
                    .id(("proc", i))
                    .h(px(30.))
                    .flex()
                    .items_center()
                    .text_size(px(13.))
                    .when(sel, |d| d.bg(t.accent_soft))
                    .hover(move |s| s.bg(hover))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px(px(10.))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(glyph(
                                if p.name.starts_with('[') {
                                    "cpu"
                                } else {
                                    "apps"
                                },
                                14.,
                                t.text_muted,
                            ))
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(p.name.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_color(t.text_faint)
                                    .text_size(px(12.))
                                    .child(p.command.clone()),
                            ),
                    )
                    .child(cell(80., p.pid.to_string(), None))
                    .child(
                        div()
                            .w(px(110.))
                            .px(px(10.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(p.user.clone()),
                    )
                    .child(cell(
                        90.,
                        format!("{:.1}%", p.cpu / cores),
                        t.heat_for(cpu_share),
                    ))
                    .child(cell(110., human_bytes(p.rss), t.heat_for(mem_share * 4.)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.selected_pid = Some(pid);
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            this.selected_pid = Some(pid);
                            let (a, b) = (cx.entity().downgrade(), cx.entity().downgrade());
                            let items = vec![
                                MenuItem::new("End task", "close", move |w, cx| {
                                    let _ = a.update(cx, |t, cx| t.end_process(false, w, cx));
                                }),
                                MenuItem::new("End task (force)", "error", move |w, cx| {
                                    let _ = b.update(cx, |t, cx| t.end_process(true, w, cx));
                                })
                                .danger(),
                            ];
                            this.ctx.menu(e.position, items, cx);
                            cx.notify();
                        }),
                    )
            }));
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(head)
            .child(list)
    }

    fn render_performance(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let m: &Monitor = self.ctx.monitor.read(cx);
        let (used, total) = m.mem_used();
        let info = &self.ctx.server.info;
        let hover = t.hover;
        let cpu_color = t.accent;
        let mem_color = gpui::rgb(0xb07cff);
        let disk_color = gpui::rgb(0x5fcf80);
        let net_color = gpui::rgb(0xe8a25c);
        let items: [GraphItem; 4] = [
            (
                Graph::Cpu,
                "CPU",
                format!("{:.0}%", m.rates.cpu),
                m.cpu.iter().cloned().collect(),
                100.,
                cpu_color,
            ),
            (
                Graph::Memory,
                "Memory",
                format!(
                    "{}/{} ({:.0}%)",
                    human_bytes(used),
                    human_bytes(total),
                    m.mem.back().cloned().unwrap_or(0.)
                ),
                m.mem.iter().cloned().collect(),
                100.,
                mem_color,
            ),
            (
                Graph::Disk,
                "Disk",
                format!(
                    "R {}/s  W {}/s",
                    human_bytes(m.rates.disk_read as u64),
                    human_bytes(m.rates.disk_write as u64)
                ),
                to_f32(&m.disk_write),
                peak(&m.disk_write),
                disk_color,
            ),
            (
                Graph::Network,
                "Ethernet",
                format!(
                    "S: {}  R: {}",
                    ui::rate(m.rates.net_tx),
                    ui::rate(m.rates.net_rx)
                ),
                to_f32(&m.net_rx),
                peak(&m.net_rx),
                net_color,
            ),
        ];
        let list = div()
            .w(px(260.))
            .flex_none()
            .p(px(8.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .children(items.iter().map(|(g, name, value, vals, max, color)| {
                let g = *g;
                let active = self.graph == g;
                div()
                    .id(*name)
                    .p(px(8.))
                    .flex()
                    .gap(px(10.))
                    .rounded(px(4.))
                    .when(active, |d| d.bg(t.selected))
                    .hover(move |s| s.bg(hover))
                    .child(
                        div()
                            .w(px(70.))
                            .h(px(44.))
                            .border_1()
                            .border_color(*color)
                            .child(graph(
                                vals.clone(),
                                *max,
                                *color,
                                gpui::rgba(0x00000000),
                                42.,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(div().text_size(px(14.)).child(name.to_string()))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(t.text_muted)
                                    .child(value.clone()),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.graph = g;
                        cx.notify();
                    }))
            }));

        let (gname, gsub, vals, max, color) = {
            let it = items.iter().find(|i| i.0 == self.graph).unwrap();
            let sub = match self.graph {
                Graph::Cpu => info.cpu_model.clone(),
                Graph::Memory => human_bytes(total),
                Graph::Disk => "All disks".into(),
                Graph::Network => "All network adapters".into(),
            };
            (it.1.to_string(), sub, it.3.clone(), it.4, it.5)
        };
        let stat = |label: &str, value: String| {
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(t.text_muted)
                        .child(label.to_string()),
                )
                .child(div().text_size(px(18.)).child(value))
        };
        let last = m.last.clone().unwrap_or_default();
        let stats = match self.graph {
            Graph::Cpu => vec![
                stat("Utilization", format!("{:.0}%", m.rates.cpu)),
                stat(
                    "Load average",
                    format!(
                        "{:.2} {:.2} {:.2}",
                        last.load[0], last.load[1], last.load[2]
                    ),
                ),
                stat("Running now", last.procs_running.to_string()),
                stat("Up time", human_uptime(m.uptime())),
                stat("Cores", info.cpu_count.to_string()),
            ],
            Graph::Memory => vec![
                stat("In use", human_bytes(used)),
                stat("Available", human_bytes(last.mem_available)),
                stat(
                    "Swap",
                    format!(
                        "{} of {}",
                        human_bytes(last.swap_total.saturating_sub(last.swap_free)),
                        human_bytes(last.swap_total)
                    ),
                ),
            ],
            Graph::Disk => vec![
                stat(
                    "Read speed",
                    format!("{}/s", human_bytes(m.rates.disk_read as u64)),
                ),
                stat(
                    "Write speed",
                    format!("{}/s", human_bytes(m.rates.disk_write as u64)),
                ),
            ],
            Graph::Network => vec![
                stat("Send", ui::rate(m.rates.net_tx)),
                stat("Receive", ui::rate(m.rates.net_rx)),
            ],
        };
        let cores: Vec<Vec<f32>> = m
            .cores
            .iter()
            .map(|q| q.iter().cloned().collect())
            .collect();
        let detail =
            div()
                .flex_1()
                .min_w_0()
                .id("perf-detail")
                .overflow_y_scroll()
                .p(px(20.))
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(
                    div()
                        .flex()
                        .items_end()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(28.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(gname),
                        )
                        .child(
                            div()
                                .text_size(px(14.))
                                .text_color(t.text_muted)
                                .child(gsub),
                        ),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(t.text_muted)
                        .child("60 seconds"),
                )
                .child(
                    div()
                        .border_1()
                        .border_color(color)
                        .child(graph(vals, max, color, t.stroke, 220.)),
                )
                .child(
                    div()
                        .pt(px(4.))
                        .flex()
                        .flex_wrap()
                        .gap(px(32.))
                        .children(stats),
                )
                .when(
                    self.graph == Graph::Cpu && cores.len() > 1 && cores.len() <= 16,
                    |d| {
                        let d = d.child(
                            div()
                                .pt(px(8.))
                                .text_size(px(12.))
                                .text_color(t.text_muted)
                                .child("Each core"),
                        );
                        d.child(div().flex().flex_wrap().gap(px(6.)).children(
                            cores.into_iter().map(|c| {
                                div()
                                    .w(px(120.))
                                    .border_1()
                                    .border_color(Rgba { a: 0.6, ..color })
                                    .child(graph(c, 100., color, t.stroke, 60.))
                            }),
                        ))
                    },
                );
        div().flex_1().min_h_0().flex().child(list).child(detail)
    }

    fn render_services(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let q = self.search.read(cx).text().to_lowercase();
        let hover = t.hover;
        let rows: Vec<&Service> = self
            .services
            .iter()
            .filter(|s| {
                q.is_empty()
                    || s.unit.to_lowercase().contains(&q)
                    || s.description.to_lowercase().contains(&q)
            })
            .collect();
        if self.services.is_empty() {
            return div()
                .flex_1()
                .p(px(24.))
                .text_size(px(14.))
                .text_color(t.text_muted)
                .child("No services to show yet. If the server doesn't use systemd, there are none to list.")
                .into_any_element();
        }
        let head = div()
            .h(px(32.))
            .px(px(18.))
            .flex()
            .items_center()
            .text_size(px(12.))
            .text_color(t.text_muted)
            .border_b_1()
            .border_color(t.stroke)
            .child(div().w(px(240.)).child("Name"))
            .child(div().flex_1().child("Description"))
            .child(div().w(px(110.)).child("Status"))
            .child(div().w(px(100.)).child("Startup"));
        let list = div()
            .id("svc")
            .flex_1()
            .overflow_y_scroll()
            .px(px(8.))
            .children(rows.into_iter().enumerate().map(|(i, s)| {
                let sel = self.selected_unit.as_deref() == Some(&s.unit);
                let unit = s.unit.clone();
                let (status, color) = match (s.active.as_str(), s.sub.as_str()) {
                    ("active", "running") => ("Running", t.success),
                    ("active", _) => ("Active", t.text),
                    ("failed", _) => ("Failed", t.danger),
                    _ => ("Stopped", t.text_muted),
                };
                div()
                    .id(("svc-row", i))
                    .h(px(30.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .text_size(px(13.))
                    .when(sel, |d| d.bg(t.accent_soft))
                    .hover(move |s| s.bg(hover))
                    .child(
                        div()
                            .w(px(240.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(s.unit.trim_end_matches(".service").to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_color(t.text_muted)
                            .child(s.description.clone()),
                    )
                    .child(div().w(px(110.)).text_color(color).child(status))
                    .child(
                        div()
                            .w(px(100.))
                            .text_color(t.text_muted)
                            .child(s.enabled.clone()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected_unit = Some(unit.clone());
                        cx.notify();
                    }))
            }));
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(head)
            .child(list)
            .into_any_element()
    }

    fn render_users(&self, t: &Theme) -> impl IntoElement {
        div()
            .flex_1()
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .h(px(30.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .text_size(px(12.))
                    .text_color(t.text_muted)
                    .child(div().w(px(160.)).child("User"))
                    .child(div().w(px(120.)).child("Terminal"))
                    .child(div().w(px(180.)).child("Signed in"))
                    .child(div().flex_1().child("From")),
            )
            .children(self.logins.iter().map(|l| {
                div()
                    .h(px(30.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .text_size(px(13.))
                    .child(
                        div()
                            .w(px(160.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(glyph("person", 14., t.text))
                            .child(l.user.clone()),
                    )
                    .child(div().w(px(120.)).child(l.tty.clone()))
                    .child(div().w(px(180.)).child(l.since.clone()))
                    .child(
                        div()
                            .flex_1()
                            .text_color(t.text_muted)
                            .child(l.from.clone()),
                    )
            }))
            .when(self.logins.is_empty(), |d| {
                d.child(
                    div()
                        .text_size(px(13.))
                        .text_color(t.text_muted)
                        .child("No one else is signed in with a terminal."),
                )
            })
    }
}

#[allow(dead_code)]
fn _s(_: SharedString) {}
