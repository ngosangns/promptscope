//! Replay: the filtered library on a time axis. Lanes group sessions by agent
//! or workspace, a cursor plays the window back, and a feed lists every
//! session the cursor has reached. Picking a dot or a row moves the clock and
//! reads that one session's report into the analysis panel.
//!
//! The library keeps one clock per session (when it last changed), so a dot
//! marks when a session was last active, not each turn inside it. That is
//! enough for a time axis; the report fills in turns, tools, and cost.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use ely_gpui_component::buttons::{ButtonVariant, IconButton, SegmentedControl};
use ely_gpui_component::layout::v_stack;
use ely_gpui_component::lists::VirtualList;
use ely_gpui_component::media::{MediaControls, PlaybackSpeedControl, Scrubber};
use ely_gpui_component::primitives::{IconName, Tooltip};
use ely_gpui_component::theme::ControlSize;
use gpui::{
    AnyElement, App, Context, Div, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::*, px, relative,
};
use jiff::{Timestamp, tz::TimeZone};
use ns_ui::{awareness, button, section_label, skeleton_list, theme, working_row};

use crate::scan::{Digest, Session};
use crate::{AGENTS, Analysis, PromptscopeWindow, Trail, count, took, ui};

/// Real seconds one pass over the window takes at 1×.
const PASS_SECS: f64 = 60.0;
/// Milliseconds between playback steps.
pub const TICK_MS: u64 = 100;
/// High-water mark: rows built per lane before the timeline is capped.
const TIMELINE_CAP: usize = 600;
/// Lanes shown when grouped by workspace. The rest fold into one row.
const WORKSPACE_LANES: usize = 8;
/// Session dots within a lane may occupy this many sub-rows before they
/// overlap again.
const SUB_ROWS: usize = 3;
/// One lane's height. Three dot slots fit inside it.
const LANE_HEIGHT: f32 = 30.0;
/// Width of the lane name column.
const LANE_LABEL_W: f32 = 132.0;
/// Height of a lane's label when it sits above its track.
const LANE_LABEL_H: f32 = 20.0;
/// Probe slot of the timeline's track column.
const AXIS_SLOT: &str = "promptscope-replay-axis";
/// Height of the scrolling feed.
const FEED_H: f32 = 250.0;

/// The windows the range control offers: `(value, label, seconds)`.
pub const RANGES: [(&str, &str, f64); 3] = [
    ("6h", "6 h", 6.0 * 3600.0),
    ("24h", "24 h", 24.0 * 3600.0),
    ("7d", "7 d", 7.0 * 86_400.0),
];

/// The span of a range value, 24 h when the value is unknown.
pub fn range_secs(value: &str) -> f64 {
    RANGES
        .iter()
        .find(|(id, ..)| *id == value)
        .map_or(24.0 * 3600.0, |(.., secs)| *secs)
}

/// Whether the speed control offers this value. It panics on anything else.
#[cfg(any(test, feature = "devtools"))]
pub fn supports_speed(speed: f32) -> bool {
    ely_gpui_component::media::SPEEDS.contains(&speed)
}

fn range_label(value: &str) -> &'static str {
    RANGES
        .iter()
        .find(|(id, ..)| *id == value)
        .map_or("24 h", |(_, label, _)| *label)
}

/// The slice of the library a replay covers.
pub struct ReplayWindow {
    pub start: f64,
    pub end: f64,
    /// Indexes into `sessions`, newest first, within `[start, end]`.
    pub indexes: Vec<usize>,
}

impl ReplayWindow {
    pub fn span(&self) -> f64 {
        (self.end - self.start).max(1.0)
    }

    /// The sessions in `shown` that fall in `range`, ending at the newest one.
    /// `None` when no session has a clock.
    pub fn of(sessions: &[Session], shown: &[usize], range: &str) -> Option<ReplayWindow> {
        let end = shown
            .iter()
            .map(|&index| sessions[index].updated)
            .filter(|updated| *updated > 0.0)
            .fold(f64::NEG_INFINITY, f64::max);
        if !end.is_finite() {
            return None;
        }
        let start = end - range_secs(range);
        let indexes = shown
            .iter()
            .copied()
            .filter(|&index| sessions[index].updated >= start)
            .collect();
        Some(ReplayWindow {
            start,
            end,
            indexes,
        })
    }
}

impl PromptscopeWindow {
    /// The sessions that pass the filters and fall in the chosen range, ending
    /// at the newest one. Cached until `shown` or the range moves.
    pub fn replay_window(&self) -> Option<Rc<ReplayWindow>> {
        self.derived.replay_window.clone()
    }

    /// Starts or stops playback. A new tick number cancels the previous loop.
    pub fn set_replay_playing(&mut self, on: bool, cx: &mut Context<Self>) {
        self.replay_tick += 1;
        self.replay_playing = on;
        if on {
            let span = self.replay_window().map_or(1.0, |window| window.span());
            if self.replay_at >= span {
                self.replay_at = 0.0;
            }
            let tick = self.replay_tick;
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(TICK_MS))
                        .await;
                    let going = this
                        .update(cx, |this, cx| {
                            if this.replay_tick != tick || !this.replay_playing {
                                return false;
                            }
                            let span = this.replay_window().map_or(1.0, |window| window.span());
                            let step = span / PASS_SECS
                                * (TICK_MS as f64 / 1000.0)
                                * f64::from(this.replay_speed);
                            this.replay_at = (this.replay_at + step).min(span);
                            if this.replay_at >= span {
                                this.replay_playing = false;
                            }
                            cx.notify();
                            this.replay_playing
                        })
                        .unwrap_or(false);
                    if !going {
                        break;
                    }
                }
            })
            .detach();
        }
        cx.notify();
    }
}

/// One parsed report, reduced to what the Replay panel shows.
#[derive(Clone, Default)]
pub struct ReplayReport {
    pub turns: i64,
    pub events: usize,
    pub tools: usize,
    pub failed: usize,
    pub compactions: usize,
    /// First to last timestamped event.
    pub span_ms: i64,
    /// Sum of the recorded tool durations.
    pub tool_ms: i64,
    pub transcript: Vec<(String, i64)>,
    pub standing_bytes: i64,
    /// The costliest tools, by definition plus result bytes.
    pub heavy: Vec<(String, i64)>,
    /// `(name, catalog bytes, reads)`, costliest first.
    pub skills: Vec<(String, i64, i64)>,
    pub mcp: Vec<(String, i64)>,
    pub notes: Vec<String>,
    pub prompt_tokens: Option<i64>,
    pub context_percent: Option<f64>,
}

impl ReplayReport {
    pub fn from_report(trail: &[Trail], analysis: &Analysis) -> Self {
        let tools: Vec<&Trail> = trail
            .iter()
            .filter(|entry| matches!(entry.kind.as_str(), "tool" | "subagent"))
            .collect();
        let timed: Vec<i64> = trail.iter().filter_map(|entry| entry.duration_ms).collect();
        let stamps: Vec<i64> = trail.iter().filter_map(|entry| entry.at).collect();
        let span_ms = match (stamps.iter().min(), stamps.iter().max()) {
            (Some(first), Some(last)) => last - first,
            _ => 0,
        };
        let mut heavy: Vec<(String, i64)> = analysis
            .tools
            .iter()
            .map(|tool| (tool.name.clone(), tool.schema + tool.results))
            .filter(|(_, bytes)| *bytes > 0)
            .collect();
        heavy.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
        heavy.truncate(5);
        let mut skills: Vec<(String, i64, i64)> = analysis
            .skills
            .iter()
            .filter(|skill| skill.catalog > 0)
            .map(|skill| (skill.name.clone(), skill.catalog, skill.reads))
            .collect();
        skills.sort_by(|left, right| {
            right
                .1
                .cmp(&left.1)
                .then_with(|| right.2.cmp(&left.2))
                .then_with(|| left.0.cmp(&right.0))
        });
        skills.truncate(5);
        let mut mcp: Vec<(String, i64)> = analysis
            .mcp
            .iter()
            .filter(|server| server.catalog > 0)
            .map(|server| (server.name.clone(), server.catalog))
            .collect();
        mcp.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
        mcp.truncate(5);
        Self {
            turns: trail.iter().map(|entry| entry.turn).max().unwrap_or(0),
            events: trail.len(),
            tools: tools.len(),
            failed: trail.iter().filter(|entry| entry.failed).count(),
            compactions: trail
                .iter()
                .filter(|entry| entry.kind == "compaction")
                .count(),
            span_ms,
            tool_ms: timed.iter().sum(),
            transcript: analysis.transcript.clone(),
            standing_bytes: analysis.standing.iter().map(|(_, bytes)| *bytes).sum(),
            heavy,
            skills,
            mcp,
            notes: analysis.notes.clone(),
            prompt_tokens: analysis.prompt_tokens,
            context_percent: analysis.context_percent,
        }
    }
}

/// A lane on the time axis.
struct Lane {
    label: String,
    color: usize,
    /// Indexes into `sessions`, newest first.
    indexes: Vec<usize>,
}

fn agent_label(source: &str) -> &str {
    AGENTS
        .iter()
        .find(|(id, _)| *id == source)
        .map_or(source, |(_, label)| *label)
}

fn agent_group(source: &str) -> usize {
    AGENTS
        .iter()
        .position(|(id, _)| *id == source)
        .unwrap_or(AGENTS.len())
}

fn stamp(seconds: f64) -> Timestamp {
    Timestamp::from_second(seconds as i64).unwrap_or(Timestamp::UNIX_EPOCH)
}

/// `Oct 15 16:36`, in the local zone.
fn clock(seconds: f64) -> String {
    stamp(seconds)
        .to_zoned(TimeZone::system())
        .strftime("%b %d %H:%M")
        .to_string()
}

/// A clock on the axis: the hour for a short window, the day for a long one.
/// How many gaps the time axis is cut into: as many of 4, 2 or 1 as leave the
/// labels, `chars` long each, apart.
fn axis_steps(width: Option<f32>, chars: usize) -> usize {
    let label = chars as f32 * 7.5 + 12.;
    let Some(width) = width else { return 1 };
    [4, 2]
        .into_iter()
        .find(|steps| (*steps as f32 + 1.) * label <= width)
        .unwrap_or(1)
}

fn tick(seconds: f64, range: &str) -> String {
    let format = if range == "6h" {
        "%H:%M"
    } else {
        "%b %d %H:%M"
    };
    stamp(seconds)
        .to_zoned(TimeZone::system())
        .strftime(format)
        .to_string()
}

fn short(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let head: String = text.chars().take(max.saturating_sub(1)).collect();
        format!("{head}…")
    }
}

fn workspace_name(cwd: &str) -> String {
    if cwd.is_empty() {
        "(no workspace)".to_string()
    } else {
        crate::scan::short_cwd(cwd)
    }
}

/// A span as a person reads it, with days for a long-lived session.
fn span_text(ms: i64) -> String {
    let ms = ms.max(0);
    if ms >= 86_400_000 {
        let days = ms / 86_400_000;
        let hours = ms % 86_400_000 / 3_600_000;
        format!("{days}d {hours}h")
    } else {
        took(ms)
    }
}

/// Cheap facts the digest cache already holds, for every session.
fn digest_facts(digest: Option<&Digest>) -> Vec<(String, String)> {
    let Some(digest) = digest else {
        return Vec::new();
    };
    let standing: i64 = digest.standing.iter().map(|slice| slice.bytes).sum();
    let mut items = Vec::new();
    if standing > 0 {
        items.push((format!("~{}", ui::tokens(standing)), "standing".to_string()));
    }
    if let Some(percent) = digest.context_percent {
        items.push((format!("{percent:.0}%"), "context".to_string()));
    }
    if !digest.skills.is_empty() {
        items.push((digest.skills.len().to_string(), "skills".to_string()));
    }
    if !digest.mcp.is_empty() {
        items.push((digest.mcp.len().to_string(), "MCP".to_string()));
    }
    items
}

fn digest_brief(digest: Option<&Digest>) -> String {
    digest_facts(digest)
        .into_iter()
        .map(|(value, label)| format!("{value} {label}"))
        .collect::<Vec<String>>()
        .join(" · ")
}

/// Lanes for the time axis, derived from the sessions actually in the window.
fn lanes(window: &PromptscopeWindow, indexes: &[usize]) -> Vec<Lane> {
    if window.replay_group.as_ref() == "workspace" {
        let mut groups: HashMap<&str, Vec<usize>> = HashMap::new();
        for &index in indexes {
            groups
                .entry(window.sessions[index].cwd.as_str())
                .or_default()
                .push(index);
        }
        let mut groups: Vec<(&str, Vec<usize>)> = groups.into_iter().collect();
        groups.sort_by(|left, right| {
            right
                .1
                .len()
                .cmp(&left.1.len())
                .then_with(|| left.0.cmp(right.0))
        });
        let mut lanes: Vec<Lane> = groups
            .iter()
            .take(WORKSPACE_LANES)
            .enumerate()
            .map(|(ix, (cwd, indexes))| Lane {
                label: format!("{} · {}", workspace_name(cwd), indexes.len()),
                color: ix,
                indexes: indexes.clone(),
            })
            .collect();
        let rest: Vec<usize> = groups
            .iter()
            .skip(WORKSPACE_LANES)
            .flat_map(|(_, indexes)| indexes.iter().copied())
            .collect();
        if !rest.is_empty() {
            lanes.push(Lane {
                label: format!("Other · {}", rest.len()),
                color: AGENTS.len(),
                indexes: rest,
            });
        }
        return lanes;
    }
    let mut lanes: Vec<Lane> = AGENTS
        .iter()
        .enumerate()
        .filter_map(|(ix, (id, label))| {
            let indexes: Vec<usize> = indexes
                .iter()
                .copied()
                .filter(|&index| window.sessions[index].source == *id)
                .collect();
            (!indexes.is_empty()).then(|| Lane {
                label: format!("{} · {}", label, indexes.len()),
                color: ix,
                indexes,
            })
        })
        .collect();
    let other: Vec<usize> = indexes
        .iter()
        .copied()
        .filter(|&index| {
            !AGENTS
                .iter()
                .any(|(id, _)| *id == window.sessions[index].source)
        })
        .collect();
    if !other.is_empty() {
        lanes.push(Lane {
            label: format!("Other · {}", other.len()),
            color: AGENTS.len(),
            indexes: other,
        });
    }
    lanes
}

/// Places each session in a lane: a fraction across the track and one of
/// three vertical slots so near-simultaneous dots do not sit on top of one
/// another.
fn place(
    indexes: &[usize],
    sessions: &[Session],
    start: f64,
    span: f64,
) -> Vec<(usize, f32, usize)> {
    let mut sorted: Vec<usize> = indexes.to_vec();
    sorted.sort_by(|left, right| sessions[*left].updated.total_cmp(&sessions[*right].updated));
    let mut last = [f64::NEG_INFINITY; SUB_ROWS];
    sorted
        .into_iter()
        .map(|index| {
            let fraction = ((sessions[index].updated - start) / span).clamp(0.0, 1.0);
            let slot = (0..SUB_ROWS)
                .find(|&slot| fraction - last[slot] > 0.008)
                .unwrap_or_else(|| {
                    (0..SUB_ROWS)
                        .min_by(|left, right| last[*left].total_cmp(&last[*right]))
                        .unwrap_or(0)
                });
            last[slot] = fraction;
            (index, fraction as f32, slot)
        })
        .collect()
}

fn dot_tip(
    window: &PromptscopeWindow,
    session: &Session,
    reached: bool,
    report: Option<&ReplayReport>,
    range: &str,
) -> String {
    let mut lines = vec![
        format!(
            "{} · {}",
            agent_label(&session.source),
            ui::display_title(session).0
        ),
        format!(
            "{} · {}",
            workspace_name(&session.cwd),
            tick(session.updated, range)
        ),
        format!("~{} tokens", ui::tokens(session.bytes as i64)),
    ];
    if let Some(text) = window
        .digests
        .get(&session.id)
        .map(|digest| digest_brief(Some(digest)))
        .filter(|text| !text.is_empty())
    {
        lines.push(text);
    }
    if let Some(report) = report {
        lines.push(format!(
            "{} turns · {} tool calls · {} failed",
            report.turns, report.tools, report.failed
        ));
    }
    lines.push(
        if reached {
            "Click to analyze and move the clock here."
        } else {
            "Later than the cursor. Click to jump and analyze."
        }
        .to_string(),
    );
    lines.join("\n")
}

/// The replay screen.
pub fn view(window: &PromptscopeWindow, cx: &mut Context<PromptscopeWindow>) -> Div {
    let theme = theme();
    let body = v_stack().w_full().flex_1().min_h(px(0.)).gap_3();
    let Some(span) = window.replay_window() else {
        return body.child(awareness(
            "No session with a clock to replay. Rescan, or change the source filter.",
        ));
    };
    let length = span.span();
    let at = window.replay_at.clamp(0.0, length);
    let cursor = span.start + at;
    let reached: Vec<usize> = span
        .indexes
        .iter()
        .copied()
        .filter(|&index| window.sessions[index].updated <= cursor)
        .collect();
    let ranged: Vec<usize> = span.indexes.iter().take(TIMELINE_CAP).copied().collect();
    let capped = span.indexes.len() > TIMELINE_CAP;
    let label = range_label(&window.replay_range);

    // Header: the range, the grouping, the clock, and what the cursor has met.
    let range_entity = cx.entity().clone();
    let group_entity = cx.entity().clone();
    let range_control = RANGES
        .iter()
        .fold(
            SegmentedControl::new("replay-range", window.replay_range.clone())
                .size(ControlSize::Sm),
            |control, (id, label, _)| control.segment(*id, *label, None),
        )
        .on_change(move |value, _, cx| {
            let value = value.clone();
            range_entity.update(cx, |this, cx| {
                this.replay_range = value;
                this.refresh_replay_window();
                this.replay_at = 0.0;
                this.replay_selected = None;
                this.replay_loading = None;
                this.replay_error.clear();
                this.set_replay_playing(false, cx);
                cx.notify();
            });
        });
    let group_control = SegmentedControl::new("replay-group", window.replay_group.clone())
        .size(ControlSize::Sm)
        .segment("agent", "Agent", None)
        .segment("workspace", "Workspace", None)
        .on_change(move |value, _, cx| {
            let value = value.clone();
            group_entity.update(cx, |this, cx| {
                this.replay_group = value;
                cx.notify();
            });
        });
    let agents: HashSet<&str> = reached
        .iter()
        .map(|&index| window.sessions[index].source.as_str())
        .collect();
    let workspaces: HashSet<&str> = reached
        .iter()
        .map(|&index| window.sessions[index].cwd.as_str())
        .collect();
    let reached_bytes: i64 = reached
        .iter()
        .map(|&index| window.sessions[index].bytes as i64)
        .sum();
    let at_text = if at <= 0.0 {
        format!("At the start of the {label} window")
    } else if at >= length {
        format!("At the end of the {label} window")
    } else {
        format!("{} into the {label} window", took((at * 1000.0) as i64))
    };
    let header = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_3()
        .child(range_control)
        .child(group_control)
        .child(
            div()
                .text_sm()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(clock(cursor)),
        );
    let stats = ui::stat_line(vec![
        (
            format!("{} / {}", reached.len(), span.indexes.len()),
            "sessions reached".to_string(),
        ),
        (
            format!("~{}", ui::tokens(reached_bytes)),
            "tokens".to_string(),
        ),
        (agents.len().to_string(), "agents".to_string()),
        (workspaces.len().to_string(), "workspaces".to_string()),
    ]);
    let caption = awareness(format!(
        "{}{}",
        at_text,
        if capped {
            format!(
                " · the timeline draws the newest {TIMELINE_CAP}; the feed keeps every reached session"
            )
        } else {
            String::new()
        }
    ));

    // Transport. Back and Forward move by session, not by a slice of the window.
    let (play, back, forward, seek, speed) = (
        cx.entity().clone(),
        cx.entity().clone(),
        cx.entity().clone(),
        cx.entity().clone(),
        cx.entity().clone(),
    );
    let controls = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_3()
        .child(
            MediaControls::new("replay-controls", window.replay_playing)
                .on_play(move |on, _, cx| {
                    play.update(cx, |this, cx| this.set_replay_playing(on, cx));
                })
                .on_back(move |_, cx| {
                    back.update(cx, |this, cx| this.jump_replay_session(-1, cx));
                })
                .on_forward(move |_, cx| {
                    forward.update(cx, |this, cx| this.jump_replay_session(1, cx));
                }),
        )
        .child(
            PlaybackSpeedControl::new("replay-speed", window.replay_speed).on_change(
                move |next, _, cx| {
                    speed.update(cx, |this, cx| {
                        this.replay_speed = next;
                        cx.notify();
                    });
                },
            ),
        )
        .child(
            div().flex_1().min_w(px(200.)).child(
                Scrubber::new(
                    "replay-scrubber",
                    Duration::from_secs_f64(length),
                    Duration::from_secs_f64(at),
                )
                .on_seek(move |time, _, cx| {
                    seek.update(cx, |this, cx| {
                        this.set_replay_playing(false, cx);
                        this.replay_at = time.as_secs_f64();
                        cx.notify();
                    });
                }),
            ),
        );

    let page = body
        .child(header)
        .child(stats)
        .child(caption)
        .child(controls);
    if span.indexes.is_empty() {
        return page.child(awareness(format!(
            "No sessions in the last {label}. Pick a wider range or change the filter."
        )));
    }

    let timeline = timeline(window, &ranged, cursor, span.as_ref(), cx);
    let feed = feed(window, &reached, cx);
    let analysis = analysis_panel(window, cx);
    let panes = if window.narrow {
        v_stack()
            .w_full()
            .gap_3()
            .child(timeline)
            .child(analysis)
            .child(feed)
    } else {
        let left = v_stack()
            .flex_1()
            .min_w(px(0.))
            .gap_3()
            .child(timeline)
            .child(analysis);
        let rail = v_stack().w(px(360.)).flex_shrink_0().child(feed);
        v_stack()
            .w_full()
            .flex()
            .flex_row()
            .items_start()
            .gap_3()
            .child(left)
            .child(rail)
    };
    page.child(panes).children(capped.then(|| {
        awareness(format!(
            "The timeline shows the {TIMELINE_CAP} newest of {} sessions in this window. The feed still lists every session the cursor has reached.",
            span.indexes.len()
        ))
    }))
}

/// The time axis: a label column, one track per lane, a cursor, and ticks.
fn timeline(
    window: &PromptscopeWindow,
    indexes: &[usize],
    cursor: f64,
    span: &ReplayWindow,
    cx: &mut Context<PromptscopeWindow>,
) -> Div {
    let palette = theme();
    let length = span.span();
    // A narrow page has no room for a label column beside the track, so each
    // label goes on its own line above it.
    let stacked = window.narrow;
    let cursor_share = (((cursor - span.start) / length) as f32).clamp(0.0, 0.998);
    let lanes = lanes(window, indexes);
    let mut labels = v_stack().w(px(LANE_LABEL_W)).flex_shrink_0();
    let mut tracks = v_stack().w_full().min_w(px(0.)).relative();
    for (lane_ix, lane) in lanes.iter().enumerate() {
        let label = div()
            .h(px(if stacked { LANE_LABEL_H } else { LANE_HEIGHT }))
            .px_1()
            .flex()
            .items_center()
            .gap_1p5()
            .text_xs()
            .child(
                div()
                    .size(px(6.))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(ui::series(lane.color)),
            )
            .child(
                div()
                    .id(SharedString::from(format!("replay-lane-{lane_ix}")))
                    .min_w(px(0.))
                    .truncate()
                    .text_color(palette.muted)
                    .tooltip(Tooltip::text(lane.label.clone()))
                    .child(lane.label.clone()),
            );
        if stacked {
            tracks = tracks.child(label);
        } else {
            labels = labels.child(label);
        }
        let mut track = div()
            .relative()
            .w_full()
            .h(px(LANE_HEIGHT))
            .border_b_1()
            .border_color(palette.border.opacity(0.35));
        for share in [0.25_f32, 0.5, 0.75] {
            track = track.child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(relative(share))
                    .w(px(1.))
                    .bg(palette.border.opacity(0.22)),
            );
        }
        for (index, share, slot) in place(&lane.indexes, &window.sessions, span.start, length) {
            let session = &window.sessions[index];
            let reached = session.updated <= cursor;
            let selected = window
                .replay_selected
                .as_deref()
                .is_some_and(|id| id == session.id);
            let id = session.id.clone();
            let entity = cx.entity().clone();
            let tip = dot_tip(
                window,
                session,
                reached,
                window.replay_reports.get(&session.id),
                &window.replay_range,
            );
            let size = if selected { 10. } else { 7. };
            let share = share.min(0.998);
            let mut dot = div()
                .id(SharedString::from(format!("replay-dot-{id}")))
                .absolute()
                .left(relative(share))
                // The later the session, the more of the dot sits left of its
                // time, so the newest one stays inside the track.
                .ml(px(-size * share))
                .top(px(4.0 + slot as f32 * 8.0))
                .size(px(size))
                .rounded_full()
                .cursor_pointer()
                .tooltip(Tooltip::text(tip))
                .bg(if reached {
                    ui::series(lane.color)
                } else {
                    palette.muted.opacity(0.45)
                })
                .on_click(move |_, _, cx| {
                    entity.update(cx, |this, cx| {
                        this.select_replay_session(id.clone(), true, cx);
                    });
                });
            if selected {
                dot = dot.border_1().border_color(palette.text);
            }
            track = track.child(dot);
        }
        tracks = tracks.child(track);
    }
    tracks = tracks.child(
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(relative(cursor_share))
            .w(px(1.))
            .bg(palette.accent.opacity(0.9)),
    );
    let at = |share: f64| tick(span.start + length * share, &window.replay_range);
    let steps = axis_steps(ns_ui::probed_width(AXIS_SLOT), at(0.).chars().count());
    let times: Vec<String> = (0..=steps)
        .map(|step| at(step as f64 / steps as f64))
        .collect();
    let axis = div()
        .flex()
        .justify_between()
        .pt_1()
        .text_xs()
        .text_color(palette.muted)
        .children(times.into_iter().map(|time| div().flex_none().child(time)));
    let track_col = v_stack()
        .relative()
        .flex_1()
        .min_w(px(0.))
        .child(ns_ui::width_probe(AXIS_SLOT))
        .child(tracks)
        .child(axis);
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_start()
        .gap_3()
        .children((!stacked).then_some(labels))
        .child(track_col)
}

/// One feed row, flattened so the virtual list does not borrow the window.
#[derive(Clone)]
struct FeedRow {
    id: String,
    title: String,
    source: String,
    brief: String,
    at: String,
    color: usize,
    selected: bool,
}

/// Everything the cursor has reached, newest first, in a virtual list.
fn feed(window: &PromptscopeWindow, reached: &[usize], cx: &mut Context<PromptscopeWindow>) -> Div {
    let palette = theme();
    let selected = window.replay_selected.clone();
    let rows: Vec<FeedRow> = reached
        .iter()
        .map(|&index| {
            let session = &window.sessions[index];
            let mut brief = vec![workspace_name(&session.cwd)];
            let digest = digest_brief(window.digests.get(&session.id));
            if !digest.is_empty() {
                brief.push(digest);
            }
            if let Some(report) = window.replay_reports.get(&session.id) {
                brief.push(format!(
                    "{} · {}",
                    ui::plural(report.turns.max(0) as usize, "turn"),
                    ui::plural(report.tools, "tool call")
                ));
            }
            FeedRow {
                id: session.id.clone(),
                title: short(&ui::display_title(session).0, 64),
                source: agent_label(&session.source).to_string(),
                brief: brief.join(" · "),
                at: clock(session.updated),
                color: agent_group(&session.source),
                selected: selected.as_deref() == Some(session.id.as_str()),
            }
        })
        .collect();
    let count = rows.len();
    let mut panel = v_stack().w_full().flex_shrink_0().gap_1().child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .child(section_label("What is happening"))
            .child(
                div()
                    .text_xs()
                    .text_color(palette.muted)
                    .child(format!("{count} reached")),
            ),
    );
    if rows.is_empty() {
        return panel
            .child(awareness(
                "Nothing yet at this point. Press play or drag the scrubber.",
            ))
            .child(awareness(
                "Every row here is a session the cursor has reached; pick one to read its report.",
            ));
    }
    let rows = Rc::new(rows);
    let entity = cx.entity().clone();
    let row = move |ix: usize, _: &mut Window, _cx: &mut App| -> AnyElement {
        let data = rows[ix].clone();
        let palette = theme();
        let picked = data.selected;
        let click_id = data.id.clone();
        let open_entity = entity.clone();
        let tip = format!(
            "Analyze this session and move the clock to {}\n{}",
            data.at, data.brief
        );
        div()
            .id(SharedString::from(format!("replay-feed-{}", data.id)))
            .w_full()
            .px_2()
            .py_1p5()
            .rounded_md()
            .flex()
            .flex_col()
            .gap_0p5()
            .cursor_pointer()
            .when(picked, |row| row.bg(palette.selected))
            .hover(|style| style.bg(palette.hover))
            .tooltip(Tooltip::text(tip))
            .on_click(move |_, _, cx| {
                open_entity.update(cx, |this, cx| {
                    this.select_replay_session(click_id.clone(), true, cx);
                });
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .text_xs()
                    .text_color(palette.muted)
                    .child(
                        div()
                            .size(px(6.))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(ui::series(data.color)),
                    )
                    .child(data.source)
                    .child(div().flex_1())
                    .child(data.at),
            )
            .child(
                div()
                    .text_sm()
                    .truncate()
                    .text_color(palette.text)
                    .child(data.title),
            )
            .child(
                div()
                    .text_xs()
                    .truncate()
                    .text_color(palette.muted)
                    .child(data.brief),
            )
            .into_any_element()
    };
    panel = panel.child(
        VirtualList::new("replay-feed", count, row)
            .w_full()
            .h(px(FEED_H)),
    );
    panel.child(awareness(
        "Playback adds rows as the cursor moves. Click one to analyze it.",
    ))
}

/// The selected session's report, reduced to the figures that fit here.
fn analysis_panel(window: &PromptscopeWindow, cx: &mut Context<PromptscopeWindow>) -> Div {
    let palette = theme();
    let mut panel = v_stack()
        .w_full()
        .p_3()
        .gap_2()
        .rounded_lg()
        .bg(palette.panel)
        .border_1()
        .border_color(palette.border);
    let Some(id) = window.replay_selected.clone() else {
        return panel
            .child(section_label("Session analysis"))
            .child(awareness(
                "Pick a dot or a feed row. The panel reads promptscope report for that one session; the feed keeps the cheap digest facts.",
            ));
    };
    let Some(session) = window
        .sessions
        .iter()
        .find(|session| session.id == id)
        .cloned()
    else {
        return panel
            .child(section_label("Session analysis"))
            .child(awareness(
                "That session is no longer in the library. Rescan.",
            ));
    };
    let close = IconButton::new("replay-analysis-close", IconName::X)
        .variant(ButtonVariant::Ghost)
        .size(ControlSize::Sm)
        .tooltip("Close the analysis panel")
        .on_click(cx.listener(|this, _, _, cx| {
            this.replay_selected = None;
            this.replay_loading = None;
            this.replay_error.clear();
            cx.notify();
        }));
    panel = panel.child(
        div()
            .flex()
            .items_center()
            .child(section_label("Session analysis"))
            .child(div().flex_1())
            .child(close),
    );
    let (title, dim) = ui::display_title(&session);
    let mut title_row = div()
        .text_sm()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(palette.text)
        .child(short(&title, 52));
    if dim {
        title_row = title_row.text_color(palette.muted);
    }
    panel = panel
        .child(title_row)
        .child(div().text_xs().text_color(palette.muted).child(format!(
            "{} · {}",
            agent_label(&session.source),
            workspace_name(&session.cwd)
        )))
        .child(div().text_xs().text_color(palette.muted).child(format!(
            "Active {} · ~{} tokens in the transcript",
            ui::when(session.updated),
            ui::tokens(session.bytes as i64)
        )));
    let facts = digest_facts(window.digests.get(&session.id));
    if !facts.is_empty() {
        panel = panel.child(ui::stat_line(facts));
    }
    let loading = window.replay_loading.as_deref() == Some(session.id.as_str());
    if loading {
        panel = panel
            .child(working_row(
                "replay-analysis-wait",
                "Reading promptscope report…",
            ))
            .child(skeleton_list("replay-analysis-skeleton", 4));
    } else if let Some(report) = window.replay_reports.get(&session.id) {
        panel = panel.child(report_body(report));
    } else if !window.replay_error.is_empty() {
        panel = panel.child(awareness(format!(
            "Could not read this session: {}",
            window.replay_error
        )));
    }
    let open_id = session.id.clone();
    panel.child(div().flex().pt_1().child(button(
        "replay-open-session",
        "reveal",
        "Open session",
        cx.listener(move |this, _, _, cx| this.open(open_id.clone(), cx)),
    )))
}

fn report_body(report: &ReplayReport) -> Div {
    let palette = theme();
    let mut body = v_stack().w_full().gap_2();
    let mut first = vec![
        (
            ui::grouped(report.turns),
            if report.turns == 1 { "turn" } else { "turns" }.to_string(),
        ),
        (
            ui::grouped(report.events as i64),
            if report.events == 1 {
                "event"
            } else {
                "events"
            }
            .to_string(),
        ),
        (
            ui::grouped(report.tools as i64),
            if report.tools == 1 {
                "tool call"
            } else {
                "tool calls"
            }
            .to_string(),
        ),
        (ui::grouped(report.failed as i64), "failed".to_string()),
    ];
    if report.compactions > 0 {
        first.push((
            ui::grouped(report.compactions as i64),
            if report.compactions == 1 {
                "compaction"
            } else {
                "compactions"
            }
            .to_string(),
        ));
    }
    body = body.child(ui::stat_line(first));
    let mut second = Vec::new();
    if report.span_ms > 0 {
        second.push((span_text(report.span_ms), "active span".to_string()));
    }
    if report.tool_ms > 0 {
        second.push((took(report.tool_ms), "tool time".to_string()));
    }
    if let Some(tokens) = report.prompt_tokens {
        second.push((count(tokens as f64), "prompt tokens".to_string()));
    }
    if report.standing_bytes > 0 {
        second.push((ui::tokens(report.standing_bytes), "standing".to_string()));
    }
    if let Some(percent) = report.context_percent {
        second.push((format!("{percent:.0}%"), "context".to_string()));
    }
    if !second.is_empty() {
        body = body.child(ui::stat_line(second));
    }
    if !report.transcript.is_empty() {
        body = body
            .child(
                div()
                    .text_xs()
                    .text_color(palette.muted)
                    .child("Transcript by kind"),
            )
            .child(ui::breakdown(
                "replay-transcript",
                &report.transcript,
                4,
                ui::tokens,
                ui::exact_tokens,
            ));
    }
    if !report.heavy.is_empty() {
        body = body.child(ranked(
            "Heaviest tools",
            &report
                .heavy
                .iter()
                .map(|(name, bytes)| (name.clone(), ui::tokens(*bytes)))
                .collect::<Vec<_>>(),
        ));
    }
    if !report.skills.is_empty() {
        body = body.child(ranked(
            "Skills in the catalog",
            &report
                .skills
                .iter()
                .map(|(name, bytes, reads)| {
                    let value = if *reads > 0 {
                        format!("{} · {} reads", ui::tokens(*bytes), reads)
                    } else {
                        ui::tokens(*bytes)
                    };
                    (name.clone(), value)
                })
                .collect::<Vec<_>>(),
        ));
    }
    if !report.mcp.is_empty() {
        body = body.child(ranked(
            "MCP servers",
            &report
                .mcp
                .iter()
                .map(|(name, bytes)| (name.clone(), ui::tokens(*bytes)))
                .collect::<Vec<_>>(),
        ));
    }
    if let Some(note) = report.notes.first() {
        body = body.child(
            div()
                .id("replay-analysis-note")
                .text_xs()
                .text_color(palette.muted)
                .tooltip(Tooltip::text(report.notes.join("\n")))
                .child(format!("Note · {}", short(note, 140))),
        );
    }
    body
}

fn ranked(title: &str, rows: &[(String, String)]) -> Div {
    let palette = theme();
    let mut body = v_stack().w_full().gap_1();
    body = body.child(
        div()
            .text_xs()
            .text_color(palette.muted)
            .child(title.to_string()),
    );
    for (name, value) in rows {
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_xs()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_color(palette.text)
                        .child(name.clone()),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(palette.muted)
                        .child(value.clone()),
                ),
        );
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_axis_never_draws_more_labels_than_fit() {
        // "Dec 24 09:00" is 12 characters, the 6-hour range's "09:00" is 5.
        for chars in [5, 12] {
            let label = chars as f32 * 7.5;
            let mut last = 0;
            for width in 230..1600 {
                let steps = axis_steps(Some(width as f32), chars);
                assert!(
                    (steps + 1) as f32 * label <= width as f32,
                    "{chars} at {width}"
                );
                assert!(steps >= last, "a wider axis keeps its labels");
                last = steps;
            }
            assert_eq!(last, 4);
        }
        assert_eq!(axis_steps(None, 12), 1);
    }

    #[test]
    fn ranges_map_to_seconds_and_labels() {
        assert_eq!(range_secs("6h"), 21_600.0);
        assert_eq!(range_secs("7d"), 604_800.0);
        assert_eq!(range_secs("nope"), 86_400.0);
        assert_eq!(range_label("6h"), "6 h");
        assert_eq!(range_label("nope"), "24 h");
    }

    #[test]
    fn near_simultaneous_sessions_take_different_slots() {
        let sessions: Vec<Session> = (0..4)
            .map(|index| Session {
                id: format!("dsh:{index}"),
                source: "dsh".into(),
                title: "t".into(),
                cwd: "/tmp".into(),
                model: String::new(),
                agent: String::new(),
                locator: String::new(),
                updated: 100.0 + index as f64 * 0.001,
                bytes: 1,
                noise: false,
                fingerprint: String::new(),
                search_key: String::new(),
            })
            .collect();
        let placed = place(&[0, 1, 2, 3], &sessions, 100.0, 1.0);
        assert_eq!(placed.len(), 4);
        let slots: Vec<usize> = placed.iter().map(|(_, _, slot)| *slot).collect();
        assert_eq!(slots[..3], [0, 1, 2]);
        assert_eq!(slots[3], 0);
        assert!(placed[0].1 < placed[3].1);
    }

    #[test]
    fn only_the_speeds_the_control_offers_are_accepted() {
        assert!(supports_speed(1.0));
        assert!(!supports_speed(8.0));
    }

    #[test]
    fn span_text_switches_to_days() {
        assert_eq!(span_text(1_500), "1.5 s");
        assert_eq!(span_text(90 * 60_000), "1h 30m");
        assert_eq!(span_text(2 * 86_400_000 + 3 * 3_600_000), "2d 3h");
    }

    #[test]
    fn a_report_summary_reads_turns_tools_and_cost() {
        let mut analysis = Analysis::default();
        analysis.tools.push(crate::ToolRow {
            name: "Bash".into(),
            calls: 3,
            schema: 100,
            results: 900,
        });
        analysis.tools.push(crate::ToolRow {
            name: "Read".into(),
            calls: 2,
            schema: 50,
            results: 10,
        });
        analysis.transcript.push(("user".into(), 100));
        analysis.context_percent = Some(38.0);
        analysis.prompt_tokens = Some(48_000);
        let trail = vec![
            Trail {
                at: Some(1_000),
                turn: 1,
                kind: "user".into(),
                label: String::new(),
                bytes: 10,
                duration_ms: None,
                failed: false,
                tokens: None,
            },
            Trail {
                at: Some(4_000),
                turn: 2,
                kind: "tool".into(),
                label: "Bash".into(),
                bytes: 10,
                duration_ms: Some(2_000),
                failed: true,
                tokens: None,
            },
        ];
        let report = ReplayReport::from_report(&trail, &analysis);
        assert_eq!(report.turns, 2);
        assert_eq!(report.events, 2);
        assert_eq!(report.tools, 1);
        assert_eq!(report.failed, 1);
        assert_eq!(report.span_ms, 3_000);
        assert_eq!(report.tool_ms, 2_000);
        assert_eq!(report.transcript, vec![("user".to_string(), 100)]);
        assert_eq!(report.heavy[0], ("Bash".to_string(), 1_000));
        assert_eq!(report.context_percent, Some(38.0));
        assert_eq!(report.prompt_tokens, Some(48_000));
    }
}
