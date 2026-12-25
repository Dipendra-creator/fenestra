//! Task Scheduler: timed jobs on the server.
//!
//! "Your tasks" are the signed-in user's cron jobs: Fenestra can add,
//! pause, resume, run and delete them, and asks before each change.
//! "Server tasks" are the server's own systemd timers and system cron
//! files, shown but not changed.

use fenestra_core::schedule::{self, Job, SystemTask, When, DAYS};
use gpui::{
    div, prelude::*, px, App, Context, Entity, FocusHandle, Focusable, FontWeight, SharedString,
    Window,
};

use crate::desktop::{AppCtx, Dialog, Launch, ToastKind};
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::ui::{self, glyph, theme};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Mine,
    Server,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Minutes,
    Hourly,
    Daily,
    Weekly,
    Monthly,
    Startup,
    Custom,
}

enum Load {
    Loading,
    Ready,
    NoCron,
    Failed(String),
}

struct Form {
    name: Entity<TextInput>,
    command: Entity<TextInput>,
    kind: Kind,
    /// "02:30", minutes for Every N minutes, or a day of the month.
    time: Entity<TextInput>,
    minutes: Entity<TextInput>,
    day_of_month: Entity<TextInput>,
    custom: Entity<TextInput>,
    weekday: u32,
}

pub struct Scheduler {
    ctx: AppCtx,
    page: Page,
    crontab: String,
    jobs: Vec<Job>,
    system: Vec<SystemTask>,
    selected: Option<usize>,
    load: Load,
    form: Option<Form>,
    busy: bool,
    focus: FocusHandle,
}

fn parse_clock(s: &str) -> Option<(u32, u32)> {
    let s = s.trim().to_lowercase();
    let (s, pm, am) = if let Some(r) = s.strip_suffix("pm") {
        (r.trim().to_string(), true, false)
    } else if let Some(r) = s.strip_suffix("am") {
        (r.trim().to_string(), false, true)
    } else {
        (s, false, false)
    };
    let (h, m) = match s.split_once(':') {
        Some((h, m)) => (h.trim().parse::<u32>().ok()?, m.trim().parse::<u32>().ok()?),
        None => (s.trim().parse::<u32>().ok()?, 0),
    };
    let h = match (h, pm, am) {
        (12, false, true) => 0,
        (h, true, false) if h < 12 => h + 12,
        (h, _, _) => h,
    };
    (h < 24 && m < 60).then_some((h, m))
}

impl Form {
    fn new(cx: &mut Context<Scheduler>) -> Self {
        Self {
            name: cx.new(|cx| TextInput::new(cx).placeholder("Name, like Nightly backup")),
            command: cx
                .new(|cx| TextInput::new(cx).placeholder("Command, like /home/me/backup.sh")),
            kind: Kind::Daily,
            time: cx.new(|cx| TextInput::new(cx).with_text("02:00".to_string())),
            minutes: cx.new(|cx| TextInput::new(cx).with_text("15".to_string())),
            day_of_month: cx.new(|cx| TextInput::new(cx).with_text("1".to_string())),
            custom: cx.new(|cx| TextInput::new(cx).placeholder("*/10 9-17 * * 1-5")),
            weekday: 1,
        }
    }

    /// The schedule as filled in, or why it can't be used.
    fn when(&self, cx: &App) -> Result<When, String> {
        let clock = || {
            parse_clock(self.time.read(cx).text())
                .ok_or_else(|| "Type a time like 02:30 or 6:15 PM.".to_string())
        };
        let w = match self.kind {
            Kind::Minutes => {
                let n: u32 = self
                    .minutes
                    .read(cx)
                    .text()
                    .trim()
                    .parse()
                    .map_err(|_| "Type how many minutes, from 1 to 59.".to_string())?;
                if !(1..=59).contains(&n) {
                    return Err("Type how many minutes, from 1 to 59.".into());
                }
                When::EveryMinutes(n)
            }
            Kind::Hourly => {
                let (_, m) = clock()?;
                When::Hourly { minute: m }
            }
            Kind::Daily => {
                let (h, m) = clock()?;
                When::Daily { hour: h, minute: m }
            }
            Kind::Weekly => {
                let (h, m) = clock()?;
                When::Weekly {
                    day: self.weekday,
                    hour: h,
                    minute: m,
                }
            }
            Kind::Monthly => {
                let (h, m) = clock()?;
                let d: u32 = self
                    .day_of_month
                    .read(cx)
                    .text()
                    .trim()
                    .parse()
                    .map_err(|_| "Type a day of the month, from 1 to 28.".to_string())?;
                if !(1..=28).contains(&d) {
                    return Err("Type a day of the month, from 1 to 28.".into());
                }
                When::Monthly {
                    day: d,
                    hour: h,
                    minute: m,
                }
            }
            Kind::Startup => When::Startup,
            Kind::Custom => When::Custom(self.custom.read(cx).text().trim().to_string()),
        };
        if w.valid() {
            Ok(w)
        } else {
            Err("That schedule isn't one cron understands.".into())
        }
    }
}

impl Scheduler {
    pub fn new(ctx: AppCtx, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            ctx,
            page: Page::Mine,
            crontab: String::new(),
            jobs: Vec::new(),
            system: Vec::new(),
            selected: None,
            load: Load::Loading,
            form: None,
            busy: false,
            focus: cx.focus_handle(),
        };
        this.reload(cx);
        this
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let session = self.ctx.server.session.clone();
        let fut = ui::io(cx, async move {
            let mine = session.exec(schedule::read_command()).await?;
            let system = session.exec(schedule::system_command()).await?;
            anyhow::Ok((mine.stdout, schedule::parse_system(&system.stdout)))
        });
        cx.spawn(async move |this, cx| {
            let res = fut.await.and_then(|r| r);
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok((mine, system)) => {
                        this.system = system;
                        if mine.trim() == "nocron" {
                            this.load = Load::NoCron;
                        } else {
                            this.jobs = schedule::parse_crontab(&mine);
                            this.crontab = mine;
                            this.load = Load::Ready;
                        }
                        if let Some(l) = this.selected {
                            if !this.jobs.iter().any(|j| j.line == l) {
                                this.selected = None;
                            }
                        }
                    }
                    Err(e) => this.load = Load::Failed(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Writes a new crontab if the server's copy is still the one read.
    fn write(&mut self, new: String, done: &'static str, cx: &mut Context<Self>) {
        let session = self.ctx.server.session.clone();
        let fp = schedule::fingerprint(&self.crontab);
        let ctx = self.ctx.clone();
        self.busy = true;
        cx.notify();
        let fut = ui::io(cx, async move {
            session
                .exec_input(&schedule::write_command(&fp), new.as_bytes())
                .await
        });
        cx.spawn(async move |this, cx| {
            let res = fut.await.and_then(|r| r);
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match res {
                    Ok(out) if out.stdout.contains("changed") => ctx.toast(
                        ToastKind::Error,
                        "The schedule changed on the server",
                        "Someone else changed it since it was read. It's been read again, so try once more.",
                        cx,
                    ),
                    Ok(out) if !out.ok() => ctx.toast(
                        ToastKind::Error,
                        "That didn't work",
                        out.stderr.trim().to_string(),
                        cx,
                    ),
                    Ok(_) => ctx.toast(ToastKind::Success, done, "", cx),
                    Err(e) => ctx.toast(ToastKind::Error, "That didn't work", e.to_string(), cx),
                }
                this.reload(cx);
            });
        })
        .detach();
    }

    fn selected_job(&self) -> Option<Job> {
        let l = self.selected?;
        self.jobs.iter().find(|j| j.line == l).cloned()
    }

    fn confirm(
        &self,
        title: String,
        body: String,
        (primary, danger): (&str, bool),
        window: &mut Window,
        cx: &mut Context<Self>,
        act: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) {
        let this = cx.entity().downgrade();
        let act = std::rc::Rc::new(act);
        let mut d = Dialog::confirm(title, body, primary.to_string(), move |_, cx| {
            let act = act.clone();
            let _ = this.update(cx, |t, cx| act(t, cx));
        });
        if danger {
            d = d.danger();
        }
        self.ctx.dialog(d, window, cx);
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.form else { return };
        let name = form.name.read(cx).text().trim().to_string();
        let command = form.command.read(cx).text().trim().to_string();
        let when = match form.when(cx) {
            Ok(w) => w,
            Err(e) => {
                self.ctx
                    .toast(ToastKind::Error, "Check the schedule", e, cx);
                return;
            }
        };
        let new = match schedule::add(&self.crontab, &name, &when, &command) {
            Ok(n) => n,
            Err(e) => {
                self.ctx
                    .toast(ToastKind::Error, "Check the task", e.to_string(), cx);
                return;
            }
        };
        let body = format!(
            "{}, the server will run:\n{}\n\nIt runs as {}, without a window. Its output isn't kept.",
            when.describe(),
            command,
            self.ctx.server.info.user
        );
        self.confirm(
            format!("Add \"{name}\"?"),
            body,
            ("Add task", false),
            window,
            cx,
            move |t, cx| {
                t.form = None;
                t.write(new.clone(), "Task added", cx)
            },
        );
    }

    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(job) = self.selected_job() else {
            return;
        };
        let enable = !job.enabled;
        let new = match schedule::set_enabled(&self.crontab, job.line, enable) {
            Ok(n) => n,
            Err(e) => {
                self.ctx
                    .toast(ToastKind::Error, "That didn't work", e.to_string(), cx);
                return;
            }
        };
        let (title, body, primary) = if enable {
            (
                format!("Resume \"{}\"?", job.name),
                format!("It runs again {}.", job.when.describe().to_lowercase()),
                "Resume",
            )
        } else {
            (
                format!("Pause \"{}\"?", job.name),
                "It stops running until you resume it. Its schedule is kept.".to_string(),
                "Pause",
            )
        };
        self.confirm(title, body, (primary, false), window, cx, move |t, cx| {
            t.write(
                new.clone(),
                if enable {
                    "Task resumed"
                } else {
                    "Task paused"
                },
                cx,
            )
        });
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(job) = self.selected_job() else {
            return;
        };
        let new = match schedule::remove(&self.crontab, job.line) {
            Ok(n) => n,
            Err(e) => {
                self.ctx
                    .toast(ToastKind::Error, "That didn't work", e.to_string(), cx);
                return;
            }
        };
        self.confirm(
            format!("Delete \"{}\"?", job.name),
            format!(
                "It won't run again. This removes this line from your schedule:\n{}",
                job.command
            ),
            ("Delete", true),
            window,
            cx,
            move |t, cx| {
                t.selected = None;
                t.write(new.clone(), "Task deleted", cx)
            },
        );
    }

    fn run_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(job) = self.selected_job() else {
            return;
        };
        let ctx = self.ctx.clone();
        let cmd = job.command.clone();
        let handle = window.window_handle();
        self.confirm(
            format!("Run \"{}\" now?", job.name),
            format!("It opens in Terminal so you can watch it:\n{}", job.command),
            ("Run", false),
            window,
            cx,
            move |_, cx| {
                let (ctx, cmd) = (ctx.clone(), cmd.clone());
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        ctx.open(
                            Launch::Terminal {
                                dir: None,
                                command: Some(cmd),
                            },
                            window,
                            cx,
                        )
                    });
                });
            },
        );
    }

    fn rail(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let hover = t.hover;
        let pages = [
            (Page::Mine, "clock", "Your tasks"),
            (Page::Server, "server", "Server tasks"),
        ];
        div()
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
                    .h(px(36.))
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
                                .top(px(10.))
                                .w(px(3.))
                                .h(px(16.))
                                .rounded_full()
                                .bg(t.accent),
                        )
                    })
                    .child(glyph(g, 16., t.text))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.page = p;
                        cx.notify();
                    }))
            }))
    }

    fn form_view(
        &self,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let form = self.form.as_ref().expect("form");
        let kinds = [
            (Kind::Minutes, "Every few minutes"),
            (Kind::Hourly, "Every hour"),
            (Kind::Daily, "Every day"),
            (Kind::Weekly, "Every week"),
            (Kind::Monthly, "Every month"),
            (Kind::Startup, "When the server starts"),
            (Kind::Custom, "Custom"),
        ];
        let label = |s: &str| {
            div()
                .w(px(110.))
                .flex_none()
                .text_size(px(13.))
                .text_color(t.text_muted)
                .child(s.to_string())
        };
        let row = |l: &str, el: gpui::AnyElement| {
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(label(l))
                .child(div().flex_1().min_w_0().child(el))
        };
        let mut chips = div().flex().flex_wrap().gap(px(6.));
        for (k, name) in kinds {
            chips = chips.child(
                chip(
                    SharedString::from(format!("ts-k-{name}")),
                    name,
                    form.kind == k,
                    t,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(f) = &mut this.form {
                        f.kind = k;
                    }
                    cx.notify();
                })),
            );
        }
        let small =
            |input: &Entity<TextInput>| div().w(px(110.)).child(ui::text_box(input, window, cx));
        let detail: Option<gpui::AnyElement> = match form.kind {
            Kind::Minutes => Some(
                row(
                    "Every",
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(small(&form.minutes))
                        .child(div().text_size(px(13.)).child("minutes"))
                        .into_any_element(),
                )
                .into_any_element(),
            ),
            Kind::Hourly | Kind::Daily => Some(
                row(
                    if form.kind == Kind::Hourly {
                        "Minute past"
                    } else {
                        "At"
                    },
                    small(&form.time).into_any_element(),
                )
                .into_any_element(),
            ),
            Kind::Weekly => {
                let mut days = div().flex().flex_wrap().gap(px(6.));
                for (i, d) in DAYS.iter().enumerate() {
                    let i = i as u32;
                    days = days.child(
                        chip(
                            SharedString::from(format!("ts-d-{d}")),
                            &d[..3],
                            form.weekday == i,
                            t,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(f) = &mut this.form {
                                f.weekday = i;
                            }
                            cx.notify();
                        })),
                    );
                }
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .child(row("On", days.into_any_element()))
                        .child(row("At", small(&form.time).into_any_element()))
                        .into_any_element(),
                )
            }
            Kind::Monthly => Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(row("On day", small(&form.day_of_month).into_any_element()))
                    .child(row("At", small(&form.time).into_any_element()))
                    .into_any_element(),
            ),
            Kind::Startup => None,
            Kind::Custom => Some(
                row(
                    "Cron schedule",
                    ui::text_box(&form.custom, window, cx).into_any_element(),
                )
                .into_any_element(),
            ),
        };
        let preview = match form.when(cx) {
            Ok(w) => w.describe(),
            Err(e) => e,
        };
        ui::card(t)
            .p(px(18.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(ui::section_title("New task", t))
            .child(row(
                "Name",
                ui::text_box(&form.name, window, cx).into_any_element(),
            ))
            .child(row(
                "Command",
                ui::text_box(&form.command, window, cx).into_any_element(),
            ))
            .child(row("Repeat", chips.into_any_element()))
            .children(detail)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(glyph("clock", 14., t.text_muted))
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(t.text_muted)
                            .child(preview),
                    ),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(ui::button("ts-cancel", "Cancel", t).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.form = None;
                            cx.notify();
                        },
                    )))
                    .child(
                        ui::accent_button("ts-create", "Add task", t)
                            .on_click(cx.listener(|this, _, w, cx| this.create(w, cx))),
                    ),
            )
    }

    fn mine(&self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        match &self.load {
            Load::Loading => {
                return div()
                    .p(px(24.))
                    .text_size(px(13.))
                    .text_color(t.text_muted)
                    .child("Reading the schedule…")
                    .into_any_element()
            }
            Load::Failed(e) => {
                return div()
                    .p(px(24.))
                    .text_size(px(13.))
                    .child(e.clone())
                    .into_any_element()
            }
            Load::NoCron => {
                let ctx = self.ctx.clone();
                return div()
                    .p(px(24.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .items_start()
                    .child(
                        div().text_size(px(14.)).child(
                            "This server doesn't have cron, the program that runs timed tasks.",
                        ),
                    )
                    .child(
                        ui::accent_button("ts-install", "Install cron in Terminal", t).on_click(
                            move |_, window, cx| {
                                ctx.open(
                                    Launch::Terminal {
                                        dir: None,
                                        command: Some("sudo apt-get install -y cron".into()),
                                    },
                                    window,
                                    cx,
                                )
                            },
                        ),
                    )
                    .into_any_element();
            }
            Load::Ready => {}
        }
        let sel = self.selected_job();
        let on = sel.is_some() && !self.busy;
        let pause_label = match &sel {
            Some(j) if !j.enabled => "Resume",
            _ => "Pause",
        };
        let ctx = self.ctx.clone();
        let actions = div()
            .flex()
            .flex_wrap()
            .gap(px(4.))
            .child(
                ui::tool_button("ts-new", "plus", "New task", t, !self.busy).on_click(cx.listener(
                    |this, _, window, cx| {
                        if this.form.is_none() {
                            let f = Form::new(cx);
                            window.focus(&f.name.focus_handle(cx));
                            this.form = Some(f);
                        }
                        cx.notify();
                    },
                )),
            )
            .child(
                ui::tool_button("ts-run", "play", "Run now", t, on)
                    .on_click(cx.listener(|this, _, w, cx| this.run_now(w, cx))),
            )
            .child(
                ui::tool_button(
                    "ts-pause",
                    if pause_label == "Pause" {
                        "stop"
                    } else {
                        "play"
                    },
                    pause_label,
                    t,
                    on,
                )
                .on_click(cx.listener(|this, _, w, cx| this.toggle(w, cx))),
            )
            .child(
                ui::tool_button("ts-del", "delete", "Delete", t, on)
                    .on_click(cx.listener(|this, _, w, cx| this.delete(w, cx))),
            )
            .child(
                ui::tool_button("ts-history", "history", "History", t, true).on_click(
                    move |_, window, cx| ctx.open(Launch::Events(Some("CRON".into())), window, cx),
                ),
            )
            .child(
                ui::tool_button("ts-refresh", "refresh", "Refresh", t, true)
                    .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
            );
        let head = div()
            .h(px(30.))
            .px(px(18.))
            .flex()
            .items_center()
            .text_size(px(12.))
            .text_color(t.text_muted)
            .border_b_1()
            .border_color(t.stroke)
            .child(div().w(px(200.)).child("Name"))
            .child(div().w(px(240.)).child("Schedule"))
            .child(div().w(px(90.)).child("Status"))
            .child(div().flex_1().child("Command"));
        let hover = t.hover;
        let mut rows = div().flex().flex_col().px(px(8.));
        if self.jobs.is_empty() {
            rows = rows.child(
                div()
                    .p(px(16.))
                    .text_size(px(13.))
                    .text_color(t.text_muted)
                    .child("No timed tasks yet. Press New task to add one."),
            );
        }
        for (i, j) in self.jobs.iter().enumerate() {
            let line = j.line;
            let selected = self.selected == Some(line);
            rows = rows.child(
                div()
                    .id(("ts-row", i))
                    .h(px(30.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .text_size(px(13.))
                    .rounded(px(4.))
                    .when(selected, |d| d.bg(t.accent_soft))
                    .hover(move |s| s.bg(hover))
                    .child(
                        div()
                            .w(px(200.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .overflow_hidden()
                            .child(glyph(
                                "clock",
                                14.,
                                if j.enabled { t.accent } else { t.text_muted },
                            ))
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(j.name.clone()),
                            ),
                    )
                    .child(
                        div()
                            .w(px(240.))
                            .pr(px(8.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(j.when.describe()),
                    )
                    .child(
                        div()
                            .w(px(90.))
                            .text_color(if j.enabled { t.success } else { t.text_muted })
                            .child(if j.enabled { "Ready" } else { "Paused" }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_family("monospace")
                            .text_size(px(12.))
                            .text_color(t.text_muted)
                            .child(j.command.clone()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = Some(line);
                        cx.notify();
                    })),
            );
        }
        div()
            .id("ts-mine")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(div().px(px(14.)).child(actions))
            .when(self.form.is_some(), |d| {
                d.child(div().px(px(18.)).child(self.form_view(t, window, cx)))
            })
            .child(head)
            .child(rows)
            .into_any_element()
    }

    fn server(&self, t: &Theme) -> gpui::AnyElement {
        let fmt = |us: Option<u64>| {
            us.map(|u| ui::format_time(u / 1_000_000))
                .unwrap_or_else(|| "—".into())
        };
        let head = div()
            .h(px(30.))
            .px(px(18.))
            .flex()
            .items_center()
            .text_size(px(12.))
            .text_color(t.text_muted)
            .border_b_1()
            .border_color(t.stroke)
            .child(div().w(px(200.)).child("Name"))
            .child(div().w(px(200.)).child("When"))
            .child(div().w(px(150.)).child("Next run"))
            .child(div().w(px(150.)).child("Last run"))
            .child(div().flex_1().child("Runs"));
        let mut rows = div().flex().flex_col().px(px(8.));
        if self.system.is_empty() {
            rows = rows.child(
                div()
                    .p(px(16.))
                    .text_size(px(13.))
                    .text_color(t.text_muted)
                    .child("The server has no timed jobs of its own that Fenestra can see."),
            );
        }
        for s in &self.system {
            rows = rows.child(
                div()
                    .h(px(30.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .text_size(px(13.))
                    .child(
                        div()
                            .w(px(200.))
                            .pr(px(8.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(s.name.clone()),
                    )
                    .child(
                        div()
                            .w(px(200.))
                            .pr(px(8.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(s.when.clone()),
                    )
                    .child(
                        div()
                            .w(px(150.))
                            .text_color(t.text_muted)
                            .child(fmt(s.next)),
                    )
                    .child(
                        div()
                            .w(px(150.))
                            .text_color(t.text_muted)
                            .child(fmt(s.last)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_family("monospace")
                            .text_size(px(12.))
                            .text_color(t.text_muted)
                            .child(s.runs.clone()),
                    ),
            );
        }
        div()
            .id("ts-server")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(20.))
                    .pb(px(10.))
                    .text_size(px(13.))
                    .text_color(t.text_muted)
                    .child("Jobs the server runs for itself. Fenestra shows them but doesn't change them."),
            )
            .child(head)
            .child(rows)
            .into_any_element()
    }
}

fn chip(id: SharedString, label: &str, on: bool, t: &Theme) -> gpui::Stateful<gpui::Div> {
    let hover = t.control_hover;
    div()
        .id(id)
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

impl Focusable for Scheduler {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Scheduler {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let (title, body) = match self.page {
            Page::Mine => ("Your tasks", self.mine(&t, window, cx)),
            Page::Server => ("Server tasks", self.server(&t)),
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
                    .gap(px(8.))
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

#[cfg(test)]
mod tests {
    use super::parse_clock;

    #[test]
    fn reads_times() {
        assert_eq!(parse_clock("02:30"), Some((2, 30)));
        assert_eq!(parse_clock("6:15 PM"), Some((18, 15)));
        assert_eq!(parse_clock("12am"), Some((0, 0)));
        assert_eq!(parse_clock("12:05 pm"), Some((12, 5)));
        assert_eq!(parse_clock("7"), Some((7, 0)));
        assert_eq!(parse_clock("25:00"), None);
        assert_eq!(parse_clock("x"), None);
    }
}
