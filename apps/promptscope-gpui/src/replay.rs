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

use gpui::{Context, Div, ParentElement as _, SharedString, Styled as _, div, uniform_list};
use gpui_kit::assets::IconName;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::description_list::{DescriptionItem, DescriptionList};
use gpui_kit::component::group_box::{GroupBox, GroupBoxVariants as _};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::slider::Slider;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use jiff::{Timestamp, tz::TimeZone};

use crate::lanes::{self, Lane, Mark};
use crate::scan::{Digest, Session};
use crate::{AGENTS, Analysis, PromptscopeWindow, Trail, count, took, ui, views};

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
/// Playback speeds the control offers.
const SPEEDS: [f32; 6] = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0];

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

/// Whether the speed control offers this value.
#[cfg(any(test, feature = "devtools"))]
pub fn supports_speed(speed: f32) -> bool {
    SPEEDS.contains(&speed)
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

/// Caches a session's report, dropping others once there are more than `limit`.
pub fn keep_report(
    reports: &mut HashMap<String, ReplayReport>,
    id: String,
    report: ReplayReport,
    selected: Option<&str>,
    limit: usize,
) {
    reports.insert(id.clone(), report);
    while reports.len() > limit {
        let Some(old) = reports
            .keys()
            .find(|key| **key != id && Some(key.as_str()) != selected)
            .cloned()
        else {
            break;
        };
        reports.remove(&old);
    }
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

/// The sessions of one lane.
struct Group {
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

/// What the background measurement found, for every session.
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
fn lanes(window: &PromptscopeWindow, indexes: &[usize]) -> Vec<Group> {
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
        let mut lanes: Vec<Group> = groups
            .iter()
            .take(WORKSPACE_LANES)
            .enumerate()
            .map(|(ix, (cwd, indexes))| Group {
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
            lanes.push(Group {
                label: format!("Other · {}", rest.len()),
                color: AGENTS.len(),
                indexes: rest,
            });
        }
        return lanes;
    }
    let mut lanes: Vec<Group> = AGENTS
        .iter()
        .enumerate()
        .filter_map(|(ix, (id, label))| {
            let indexes: Vec<usize> = indexes
                .iter()
                .copied()
                .filter(|&index| window.sessions[index].source == *id)
                .collect();
            (!indexes.is_empty()).then(|| Group {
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
        lanes.push(Group {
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
            "{} · {} · {} failed",
            ui::plural(report.turns.max(0) as usize, "turn"),
            ui::plural(report.tools, "tool call"),
            report.failed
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

fn replay_controls(window: &PromptscopeWindow, cx: &mut Context<PromptscopeWindow>) -> Div {
    let step = |id: &'static str, icon: IconName, tip: &'static str| {
        Button::new(id).small().ghost().icon(icon).tooltip(tip)
    };
    let playing = window.replay_playing;
    let speed = window.replay_speed;
    let entity = cx.entity();
    h_flex()
        .w_full()
        .flex_wrap()
        .gap_2()
        .child(
            step("replay-back", IconName::SkipBack, "Previous session")
                .on_click(cx.listener(|this, _, _, cx| this.jump_replay_session(-1, cx))),
        )
        .child(
            step(
                "replay-play",
                if playing {
                    IconName::Pause
                } else {
                    IconName::Play
                },
                if playing { "Pause" } else { "Play" },
            )
            .on_click(cx.listener(move |this, _, _, cx| this.set_replay_playing(!playing, cx))),
        )
        .child(
            step("replay-forward", IconName::SkipForward, "Next session")
                .on_click(cx.listener(|this, _, _, cx| this.jump_replay_session(1, cx))),
        )
        .child(
            Button::new("replay-speed")
                .small()
                .outline()
                .label(format!("{speed}×"))
                .dropdown_caret(true)
                .tooltip("Playback speed")
                .dropdown_menu(move |menu, _, _| {
                    SPEEDS.iter().fold(menu, |menu, &next| {
                        let entity = entity.clone();
                        menu.item(
                            PopupMenuItem::new(format!("{next}×"))
                                .checked(next == speed)
                                .on_click(move |_, _, cx| {
                                    entity.update(cx, |this, cx| {
                                        this.replay_speed = next;
                                        cx.notify();
                                    });
                                }),
                        )
                    })
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_48()
                .child(Slider::new(&window.replay_slider).accessibility_label("Replay position")),
        )
}

/// The replay screen.
pub fn view(window: &PromptscopeWindow, cx: &mut Context<PromptscopeWindow>) -> Div {
    let body = v_flex().w_full().gap_3();
    let Some(span) = window.replay_window() else {
        return body.child(views::empty(
            "Nothing to replay",
            "No session with a clock. Rescan, or change the source filter.",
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
    let range_control = TabBar::new("replay-range")
        .segmented()
        .small()
        .selected_index(
            RANGES
                .iter()
                .position(|(id, ..)| *id == window.replay_range.as_ref())
                .unwrap_or(1),
        )
        .children(RANGES.iter().map(|(_, label, _)| Tab::new().label(*label)))
        .on_click(cx.listener(|this, index: &usize, _, cx| {
            this.replay_range = RANGES[*index].0.into();
            this.refresh_replay_window();
            this.replay_at = 0.0;
            this.replay_selected = None;
            this.replay_loading = None;
            this.replay_error.clear();
            this.set_replay_playing(false, cx);
            cx.notify();
        }));
    let group_control = TabBar::new("replay-group")
        .segmented()
        .small()
        .selected_index(usize::from(window.replay_group.as_ref() == "workspace"))
        .child(Tab::new().label("Agent"))
        .child(Tab::new().label("Workspace"))
        .on_click(cx.listener(|this, index: &usize, _, cx| {
            this.replay_group = if *index == 0 { "agent" } else { "workspace" }.into();
            cx.notify();
        }));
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
    let header = h_flex()
        .flex_wrap()
        .gap_3()
        .child(range_control)
        .child(group_control)
        .child(div().font_semibold().child(clock(cursor)));
    let stats = ui::stat_line(
        vec![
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
        ],
        cx,
    );
    let caption = ui::note(
        format!(
            "{}{}",
            at_text,
            if capped {
                format!(
                    " · the timeline draws the newest {TIMELINE_CAP} of {}; the feed keeps every reached session",
                    span.indexes.len()
                )
            } else {
                String::new()
            }
        ),
        cx,
    );

    let page = body
        .child(header)
        .child(stats)
        .child(caption)
        .child(replay_controls(window, cx));
    if span.indexes.is_empty() {
        return page.child(views::empty(
            "No sessions in this window",
            format!("Nothing in the last {label}. Pick a wider range or change the filter."),
        ));
    }

    // Below this the feed goes under the timeline instead of beside it.
    let stacked = window.content_width < 760.;
    let timeline = timeline(window, &ranged, cursor, span.as_ref(), cx);
    let feed = feed(&reached, cx);
    let analysis = analysis_panel(window, cx);
    if stacked {
        page.child(timeline).child(analysis).child(feed)
    } else {
        page.child(
            h_flex()
                .w_full()
                .items_start()
                .gap_3()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_3()
                        .child(timeline)
                        .child(analysis),
                )
                .child(div().w_80().flex_shrink_0().child(feed)),
        )
    }
}

/// The time axis: one lane per agent or workspace, a dot per session, the
/// cursor, and ticks.
fn timeline(
    window: &PromptscopeWindow,
    indexes: &[usize],
    cursor: f64,
    span: &ReplayWindow,
    cx: &mut Context<PromptscopeWindow>,
) -> Div {
    let length = span.span();
    // A narrow page has no room for a label column beside the track, so each
    // label goes on its own line above it.
    let stacked = window.content_width < 600.;
    let muted = cx.theme().muted_foreground.opacity(0.45);
    let mut tracks = Vec::new();
    for group in lanes(window, indexes) {
        let color = ui::series(group.color, cx);
        let marks = place(&group.indexes, &window.sessions, span.start, length)
            .into_iter()
            .map(|(index, share, slot)| {
                let session = &window.sessions[index];
                let reached = session.updated <= cursor;
                Mark {
                    key: index,
                    from: share,
                    to: None,
                    slot,
                    color: if reached { color } else { muted },
                    selected: window
                        .replay_selected
                        .as_deref()
                        .is_some_and(|id| id == session.id),
                    tip: dot_tip(
                        window,
                        session,
                        reached,
                        window.replay_reports.get(&session.id),
                        &window.replay_range,
                    ),
                }
            })
            .collect();
        tracks.push(Lane {
            label: group.label,
            color,
            marks,
        });
    }
    let at = |share: f64| tick(span.start + length * share, &window.replay_range);
    let room = window.content_width - if stacked { 32. } else { 320. + 180. };
    let steps = lanes::axis_steps(room, at(0.).chars().count());
    let axis = (0..=steps)
        .map(|step| at(step as f64 / steps as f64))
        .collect();
    let entity = cx.entity();
    lanes::view(
        "replay",
        tracks,
        Some((((cursor - span.start) / length) as f32).clamp(0.0, 0.998)),
        axis,
        stacked,
        Rc::new(move |index, _, cx| {
            entity.update(cx, |this, cx| {
                if let Some(id) = this.sessions.get(index).map(|session| session.id.clone()) {
                    this.select_replay_session(id, true, cx);
                }
            });
        }),
        cx,
    )
}

/// Everything the cursor has reached, newest first, in a virtual list.
fn feed(reached: &[usize], cx: &mut Context<PromptscopeWindow>) -> Div {
    let count = reached.len();
    let panel = v_flex()
        .w_full()
        .gap_1()
        .child(ui::heading("What is happening"))
        .child(ui::note(format!("{count} reached"), cx));
    if count == 0 {
        return panel.child(ui::note(
            "Nothing yet at this point. Press play or drag the scrubber.",
            cx,
        ));
    }
    let rows: Rc<Vec<usize>> = Rc::new(reached.to_vec());
    let list = uniform_list(
        "replay-feed",
        count,
        cx.processor(
            move |this: &mut PromptscopeWindow, range: std::ops::Range<usize>, _, cx| {
                let muted = cx.theme().muted_foreground;
                range
                    .filter_map(|row| {
                        let &index = rows.get(row)?;
                        let session = this.sessions.get(index)?;
                        let mut brief = vec![workspace_name(&session.cwd)];
                        let digest = digest_brief(this.digests.get(&session.id));
                        if !digest.is_empty() {
                            brief.push(digest);
                        }
                        if let Some(report) = this.replay_reports.get(&session.id) {
                            brief.push(format!(
                                "{} · {}",
                                ui::plural(report.turns.max(0) as usize, "turn"),
                                ui::plural(report.tools, "tool call")
                            ));
                        }
                        let id = session.id.clone();
                        let picked = this.replay_selected.as_deref() == Some(id.as_str());
                        let color = ui::series(agent_group(&session.source), cx);
                        Some(
                            ListItem::new(SharedString::from(format!("replay-feed-{id}")))
                                .w_full()
                                .selected(picked)
                                .accessibility_label(format!(
                                    "{}, {}",
                                    ui::display_title(session).0,
                                    clock(session.updated)
                                ))
                                .child(
                                    v_flex()
                                        .w_full()
                                        .min_w_0()
                                        .child(
                                            h_flex()
                                                .gap_1p5()
                                                .text_xs()
                                                .text_color(muted)
                                                .child(div().size_1p5().rounded_full().bg(color))
                                                .child(agent_label(&session.source).to_string())
                                                .child(div().flex_1())
                                                .child(clock(session.updated)),
                                        )
                                        .child(
                                            div()
                                                .w_full()
                                                .truncate()
                                                .text_sm()
                                                .child(ui::display_title(session).0),
                                        )
                                        .child(
                                            div()
                                                .w_full()
                                                .truncate()
                                                .text_xs()
                                                .text_color(muted)
                                                .child(brief.join(" · ")),
                                        ),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_replay_session(id.clone(), true, cx);
                                })),
                        )
                    })
                    .collect()
            },
        ),
    )
    .w_full()
    .h_64();
    panel.child(list).child(ui::note(
        "Playback adds rows as the cursor moves. Click one to analyze it.",
        cx,
    ))
}

/// The selected session's report, reduced to the figures that fit here.
fn analysis_panel(window: &PromptscopeWindow, cx: &mut Context<PromptscopeWindow>) -> GroupBox {
    let panel = GroupBox::new().fill().title("Session analysis");
    let Some(id) = window.replay_selected.clone() else {
        return panel.child(ui::note(
            "Pick a dot or a feed row. The panel reads promptscope report for that one session; the feed keeps the cheap digest facts.",
            cx,
        ));
    };
    let Some(session) = window
        .sessions
        .iter()
        .find(|session| session.id == id)
        .cloned()
    else {
        return panel.child(ui::note(
            "That session is no longer in the library. Rescan.",
            cx,
        ));
    };
    let close = Button::new("replay-analysis-close")
        .small()
        .ghost()
        .icon(IconName::X)
        .tooltip("Close the analysis panel")
        .on_click(cx.listener(|this, _, _, cx| {
            this.replay_selected = None;
            this.replay_loading = None;
            this.replay_error.clear();
            cx.notify();
        }));
    let (title, _) = ui::display_title(&session);
    let mut panel = panel
        .child(
            h_flex()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_semibold()
                        .child(title),
                )
                .child(close),
        )
        .child(ui::note(
            format!(
                "{} · {}",
                agent_label(&session.source),
                workspace_name(&session.cwd)
            ),
            cx,
        ))
        .child(ui::note(
            format!(
                "Active {} · ~{} tokens in the transcript",
                ui::when(session.updated),
                ui::tokens(session.bytes as i64)
            ),
            cx,
        ));
    let facts = digest_facts(window.digests.get(&session.id));
    if !facts.is_empty() {
        panel = panel.child(ui::stat_line(facts, cx));
    }
    let loading = window.replay_loading.as_deref() == Some(session.id.as_str());
    if loading {
        panel = panel.child(views::loading("Reading promptscope report…", 4));
    } else if let Some(report) = window.replay_reports.get(&session.id) {
        panel = panel.child(report_body(report, cx));
    } else if !window.replay_error.is_empty() {
        panel = panel.child(
            Alert::error("replay-error", window.replay_error.clone())
                .title("Could not read this session"),
        );
    }
    let open_id = session.id.clone();
    panel.child(
        h_flex().child(
            Button::new("replay-open-session")
                .small()
                .primary()
                .label("Open session")
                .on_click(cx.listener(move |this, _, _, cx| this.open(open_id.clone(), cx))),
        ),
    )
}

fn report_body(report: &ReplayReport, cx: &gpui::App) -> Div {
    let count_of = |n: usize, one: &str, many: &str| {
        (
            ui::grouped(n as i64),
            if n == 1 { one } else { many }.to_string(),
        )
    };
    let mut first = vec![
        count_of(report.turns.max(0) as usize, "turn", "turns"),
        count_of(report.events, "event", "events"),
        count_of(report.tools, "tool call", "tool calls"),
        (ui::grouped(report.failed as i64), "failed".to_string()),
    ];
    if report.compactions > 0 {
        first.push(count_of(report.compactions, "compaction", "compactions"));
    }
    let mut body = v_flex().w_full().gap_2().child(ui::stat_line(first, cx));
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
        body = body.child(ui::stat_line(second, cx));
    }
    if !report.transcript.is_empty() {
        body = body
            .child(ui::note("Transcript by kind", cx))
            .child(ui::breakdown(
                "replay-transcript",
                &report.transcript,
                4,
                ui::tokens,
                ui::exact_tokens,
                cx,
            ));
    }
    if !report.heavy.is_empty() {
        body = body.child(ranked(
            "Heaviest tools",
            report
                .heavy
                .iter()
                .map(|(name, bytes)| (name.clone(), ui::tokens(*bytes))),
        ));
    }
    if !report.skills.is_empty() {
        body = body.child(ranked(
            "Skills in the catalog",
            report.skills.iter().map(|(name, bytes, reads)| {
                let value = if *reads > 0 {
                    format!("{} · {} reads", ui::tokens(*bytes), reads)
                } else {
                    ui::tokens(*bytes)
                };
                (name.clone(), value)
            }),
        ));
    }
    if !report.mcp.is_empty() {
        body = body.child(ranked(
            "MCP servers",
            report
                .mcp
                .iter()
                .map(|(name, bytes)| (name.clone(), ui::tokens(*bytes))),
        ));
    }
    if let Some(note) = report.notes.first() {
        body = body.child(ui::tip(
            "replay-analysis-note",
            report.notes.join("\n"),
            ui::note(format!("Note · {}", short(note, 140)), cx),
        ));
    }
    body
}

fn ranked(title: &'static str, rows: impl Iterator<Item = (String, String)>) -> Div {
    v_flex().w_full().gap_1().child(ui::heading(title)).child(
        DescriptionList::horizontal()
            .columns(1)
            .children(rows.map(|(name, value)| DescriptionItem::new(name).value(value))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// formal/window/Window.tla `KeepShown`.
    #[test]
    fn the_report_cache_never_drops_the_new_or_the_shown_session() {
        for round in 0..200 {
            let mut reports = HashMap::new();
            let mut shown: Option<String> = None;
            for step in 0..40 {
                let id = format!("s{round}-{step}");
                keep_report(
                    &mut reports,
                    id.clone(),
                    ReplayReport::default(),
                    shown.as_deref(),
                    3,
                );
                assert!(reports.len() <= 3);
                assert!(reports.contains_key(&id), "the new report was dropped");
                if let Some(shown) = &shown {
                    assert!(reports.contains_key(shown), "the shown report was dropped");
                }
                // Every other step the user moves to the newest one.
                if step % 2 == 0 {
                    shown = Some(id);
                }
            }
        }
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
