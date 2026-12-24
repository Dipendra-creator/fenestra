//! Samples the server every two seconds and keeps a minute of history, for
//! the taskbar, Quick Settings and Task Manager's graphs.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use fenestra_core::parse::{self, Rates, Sample};
use fenestra_core::Server;
use gpui::{Context, Task};

use crate::ui::io;

pub const HISTORY: usize = 60;
pub const INTERVAL: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct Monitor {
    pub last: Option<Sample>,
    pub rates: Rates,
    pub cpu: VecDeque<f32>,
    pub cores: Vec<VecDeque<f32>>,
    /// Memory in use, 0..=100.
    pub mem: VecDeque<f32>,
    pub net_rx: VecDeque<f64>,
    pub net_tx: VecDeque<f64>,
    pub disk_read: VecDeque<f64>,
    pub disk_write: VecDeque<f64>,
    pub error: Option<String>,
    at: Option<Instant>,
    _task: Option<Task<()>>,
}

fn push<T>(q: &mut VecDeque<T>, v: T) {
    if q.len() == HISTORY {
        q.pop_front();
    }
    q.push_back(v);
}

impl Monitor {
    pub fn new(server: Server, cx: &mut Context<Self>) -> Self {
        let task = cx.spawn(async move |this, cx| loop {
            let s = server.clone();
            let got = match cx.update(|cx| io(cx, async move { s.sample().await })) {
                Ok(f) => f.await,
                Err(_) => break,
            };
            let alive = this
                .update(cx, |m, cx| {
                    match got {
                        Ok(Ok(sample)) => m.record(sample),
                        Ok(Err(e)) => m.error = Some(e.to_string()),
                        Err(e) => m.error = Some(e.to_string()),
                    }
                    cx.notify();
                })
                .is_ok();
            if !alive {
                break;
            }
            cx.background_executor().timer(INTERVAL).await;
        });
        Self {
            _task: Some(task),
            ..Default::default()
        }
    }

    fn record(&mut self, sample: Sample) {
        let now = Instant::now();
        if let (Some(prev), Some(at)) = (&self.last, self.at) {
            let secs = now.duration_since(at).as_secs_f64();
            self.rates = parse::rates(prev, &sample, secs);
            push(&mut self.cpu, self.rates.cpu);
            if self.cores.len() != self.rates.cores.len() {
                self.cores = vec![VecDeque::new(); self.rates.cores.len()];
            }
            for (q, v) in self.cores.iter_mut().zip(&self.rates.cores) {
                push(q, *v);
            }
            push(&mut self.net_rx, self.rates.net_rx);
            push(&mut self.net_tx, self.rates.net_tx);
            push(&mut self.disk_read, self.rates.disk_read);
            push(&mut self.disk_write, self.rates.disk_write);
        }
        push(&mut self.mem, mem_pct(&sample));
        self.last = Some(sample);
        self.at = Some(now);
        self.error = None;
    }

    pub fn mem_used(&self) -> (u64, u64) {
        match &self.last {
            Some(s) => (s.mem_total.saturating_sub(s.mem_available), s.mem_total),
            None => (0, 0),
        }
    }

    pub fn uptime(&self) -> u64 {
        self.last.as_ref().map(|s| s.uptime as u64).unwrap_or(0)
    }
}

fn mem_pct(s: &Sample) -> f32 {
    if s.mem_total == 0 {
        0.0
    } else {
        (s.mem_total.saturating_sub(s.mem_available) as f64 / s.mem_total as f64 * 100.0) as f32
    }
}
