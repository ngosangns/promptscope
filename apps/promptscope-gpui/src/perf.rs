//! Dev-socket `perf`: forced draws over the loaded library. Devtools only.
//!
//! Each frame applies one scenario step, then calls `window.draw` directly, so
//! a hidden or covered window (no display link) is still measured. `frame_ms`
//! is the step plus the whole draw (render, layout, prepaint, paint).
//! `render_us` is the time inside `render()` only.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Context};
use serde_json::{Value, json};

use crate::PromptscopeWindow;

pub(crate) const SCENARIOS: &[&str] = &[
    "idle-overview",
    "workspace-open",
    "scroll-sessions",
    "search-typing",
    "select-session",
];

#[derive(Default)]
struct Probe {
    recording: bool,
    renders: u64,
    render_us: Vec<u64>,
}

thread_local! {
    static PROBE: RefCell<Probe> = RefCell::new(Probe::default());
}

/// Held for the length of `render()`.
pub(crate) struct Clock(Instant);

impl Drop for Clock {
    fn drop(&mut self) {
        let micros = u64::try_from(self.0.elapsed().as_micros()).unwrap_or(u64::MAX);
        PROBE.with(|probe| {
            let mut probe = probe.borrow_mut();
            probe.renders += 1;
            if probe.recording {
                probe.render_us.push(micros);
            }
        });
    }
}

pub(crate) fn clock() -> Clock {
    Clock(Instant::now())
}

fn renders() -> u64 {
    PROBE.with(|probe| probe.borrow().renders)
}

fn record(on: bool) -> Vec<u64> {
    PROBE.with(|probe| {
        let mut probe = probe.borrow_mut();
        probe.recording = on;
        std::mem::take(&mut probe.render_us)
    })
}

fn median(values: &mut [f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

fn p95(values: &mut [f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(f64::total_cmp);
    values[((values.len() as f64 * 0.95) as usize).min(values.len() - 1)]
}

fn round(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

/// Workspaces with the most sessions first.
fn big_workspaces(window: &PromptscopeWindow) -> Vec<String> {
    let mut counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for session in &window.sessions {
        if window.hide_noise && session.noise {
            continue;
        }
        if window
            .hidden_cwds()
            .is_some_and(|gone| gone.contains(&session.cwd))
        {
            continue;
        }
        *counts.entry(session.cwd.as_str()).or_insert(0) += 1;
    }
    let mut rows: Vec<(&str, usize)> = counts.into_iter().collect();
    rows.sort_by(|left, right| right.1.cmp(&left.1).then(left.0.cmp(right.0)));
    rows.into_iter().map(|(cwd, _)| cwd.to_string()).collect()
}

fn set_workspace(window: &mut PromptscopeWindow, cwd: Option<String>) {
    window.workspace = cwd;
    window.selected = None;
    window.ws_view = "sessions".into();
    window.report.clear();
    window.clear_trail();
    window.refilter();
}

/// One scenario step before the frame `frame` is drawn.
fn step(window: &mut PromptscopeWindow, name: &str, frame: usize, big: &[String]) {
    match name {
        "idle-overview" => {
            if frame == 0 {
                set_workspace(window, None);
            }
        }
        "workspace-open" => {
            let cwd = big.get(frame % big.len().max(1)).cloned();
            set_workspace(window, cwd);
        }
        "scroll-sessions" => {
            if frame == 0 {
                set_workspace(window, big.first().cloned());
            }
            window.perf_scroll_list(frame as f32 * 480.0);
        }
        "search-typing" => {
            const WORD: &str = "session";
            if frame == 0 {
                set_workspace(window, None);
            }
            let cut = frame % (WORD.len() + 1);
            window.query = WORD[..cut].to_string();
            window.refilter();
        }
        "select-session" => {
            if frame == 0 {
                window.query.clear();
                set_workspace(window, big.first().cloned());
            }
            if let Some(&index) = window.shown.get(frame) {
                window.selected = Some(window.sessions[index].id.clone());
                window.report = "done".into();
                window.clear_trail();
            }
        }
        _ => {}
    }
}

/// Starts a run in the background and returns where the report goes.
pub(crate) fn start(
    window: &mut PromptscopeWindow,
    label: &str,
    frames: usize,
    cx: &mut Context<PromptscopeWindow>,
) -> Result<Value, String> {
    let Some(handle) = cx.windows().into_iter().next() else {
        return Err("no window".into());
    };
    if window.sessions.is_empty() {
        return Err("the library is not loaded yet".into());
    }
    let path = std::env::temp_dir().join(format!("promptscope-perf-{label}.json"));
    let label = label.to_string();
    let out = path.clone();
    cx.spawn(async move |this, cx| {
        let idle_from = renders();
        let idle_started = Instant::now();
        cx.background_executor().timer(Duration::from_secs(3)).await;
        let idle_renders = renders() - idle_from;
        let idle_ms = idle_started.elapsed().as_millis() as f64;
        let big = this
            .update(cx, |this, _| big_workspaces(this))
            .unwrap_or_default();
        let (sessions, workspaces) = this
            .update(cx, |this, _| (this.sessions.len(), big.len()))
            .unwrap_or((0, 0));
        let largest = this
            .update(cx, |this, _| {
                big.first().map_or(0, |cwd| {
                    this.sessions
                        .iter()
                        .filter(|session| {
                            &session.cwd == cwd
                                && !(this.hide_noise && session.noise)
                                && !this
                                    .hidden_cwds()
                                    .is_some_and(|gone| gone.contains(&session.cwd))
                        })
                        .count()
                })
            })
            .unwrap_or(0);
        let mut results = Vec::new();
        for name in SCENARIOS {
            let mut frame_ms = Vec::new();
            record(true);
            let started = Instant::now();
            for frame in 0..frames {
                let at = Instant::now();
                this.update(cx, |this, _| step(this, name, frame, &big))
                    .ok();
                cx.update(|app| {
                    let _ = app.update_window(handle, |_, window, cx| {
                        window.draw(cx).clear(cx);
                    });
                });
                frame_ms.push(at.elapsed().as_secs_f64() * 1000.0);
                cx.background_executor()
                    .timer(Duration::from_millis(1))
                    .await;
            }
            let elapsed = started.elapsed().as_secs_f64() * 1000.0;
            let mut render_us: Vec<f64> = record(false).into_iter().map(|us| us as f64).collect();
            let total: f64 = frame_ms.iter().sum();
            results.push(json!({
                "name": name,
                "frames": frames,
                "elapsed_ms": round(elapsed),
                "fps": round(frames as f64 * 1000.0 / total.max(0.001)),
                "frame_ms_median": round(median(&mut frame_ms.clone())),
                "frame_ms_p95": round(p95(&mut frame_ms)),
                "render_us_median": round(median(&mut render_us)),
            }));
        }
        this.update(cx, |this, cx| {
            set_workspace(this, None);
            this.query.clear();
            this.refilter();
            cx.notify();
        })
        .ok();
        let report = json!({
            "label": label,
            "profile": if cfg!(debug_assertions) { "dev" } else { "release" },
            "sessions": sessions,
            "workspaces": workspaces,
            "largest_workspace_sessions": largest,
            "idle": {
                "ms": idle_ms,
                "renders": idle_renders,
                "renders_per_s": round(idle_renders as f64 * 1000.0 / idle_ms.max(1.0)),
            },
            "scenarios": results,
        });
        if let Some(parent) = out.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(
            &out,
            serde_json::to_string_pretty(&report).unwrap_or_default(),
        );
    })
    .detach();
    Ok(json!({"started": true, "path": path.display().to_string(), "frames": frames}))
}
