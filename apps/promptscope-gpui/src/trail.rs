//! What an open session's events and prompt look like: the summary line, the
//! filters, the Timeline, Context, Tool time and Events tabs, and the prompt
//! breakdown tables.

use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants as _, Toggle};
use gpui_kit::component::chart::AreaChart;
use gpui_kit::component::description_list::{DescriptionItem, DescriptionList};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};

use crate::lanes::{self, Lane, Mark};
use crate::tables::{self, Cell, Head};
use crate::{Analysis, PromptscopeWindow, Trail, convo, ui};

/// Tabs of the trajectory view: id, label.
pub(crate) const TRAIL_TABS: [(&str, &str); 5] = [
    ("conversation", "Conversation"),
    ("timeline", "Timeline"),
    ("context", "Context"),
    ("tools", "Tool time"),
    ("events", "Events"),
];

/// Tabs of the prompt view: id, label.
pub(crate) const PROMPT_TABS: [(&str, &str); 5] = [
    ("standing", "Standing"),
    ("skills", "Skills"),
    ("mcp", "MCP"),
    ("tools", "Tool cost"),
    ("notes", "Notes"),
];

/// Marks the timeline draws at once. Past this the longest and the failed
/// stay, and zooming in brings the rest back.
const SPAN_CAP: usize = 900;

/// Points on the context chart. A bucket keeps its peak so a spike survives.
const POINTS: usize = 240;

/// The timeline's tracks.
const TRACKS: [&str; 4] = ["Model", "Tools", "Background", "Session"];

/// The track of an event: what the model did, the tool calls it made,
/// background jobs that outlive a call, and what happened to the session.
fn lane(kind: &str) -> usize {
    match kind {
        "user" | "reasoning" | "assistant" => 0,
        "tool" | "subagent" | "approval" => 1,
        "job" => 2,
        _ => 3,
    }
}

/// A tool's name without its argument: `read_file · /a/b` is `read_file`.
fn tool_key(label: &str) -> &str {
    if label.starts_with("mcp · ") {
        return label;
    }
    label.split(" · ").next().unwrap_or(label)
}

/// The name that colors a mark: the same tool keeps the same color.
fn span_name(entry: &Trail) -> &str {
    match entry.kind.as_str() {
        "tool" | "subagent" => tool_key(&entry.label),
        other => other,
    }
}

/// Milliseconds as a person reads them.
pub(crate) fn took(ms: i64) -> String {
    let ms = ms.max(0);
    if ms < 1_000 {
        format!("{ms} ms")
    } else if ms < 60_000 {
        format!("{:.1} s", ms as f64 / 1000.0)
    } else if ms < 3_600_000 {
        format!("{}m {:02}s", ms / 60_000, ms / 1000 % 60)
    } else {
        format!("{}h {:02}m", ms / 3_600_000, ms / 60_000 % 60)
    }
}

/// A count on a chart axis: `850`, `12.4k`.
pub(crate) fn count(value: f64) -> String {
    if value < 1_000.0 {
        format!("{value:.0}")
    } else if value < 1_000_000.0 {
        format!("{:.1}k", value / 1000.0)
    } else {
        let millions = value / 1_000_000.0;
        if (millions - millions.round()).abs() < 0.05 {
            format!("{millions:.0}M")
        } else {
            format!("{millions:.1}M")
        }
    }
}

/// Wall-clock origin of the session: the first event that has a clock.
pub(crate) fn origin(entries: &[Trail]) -> i64 {
    entries
        .iter()
        .filter_map(|entry| entry.at)
        .min()
        .unwrap_or(0)
}

/// Silence longer than this between two events is an idle gap: the user went away.
const IDLE_GAP_MS: i64 = 60_000;

/// What an idle gap shrinks to on the timeline.
const IDLE_KEPT_MS: i64 = 3_000;

/// Each event's place on the timeline, in ms from the first event, with idle
/// gaps shortened so hours of waiting do not flatten the work. Also returns
/// how much time was cut.
fn squeezed(entries: &[Trail], ids: &[usize], start: i64) -> (HashMap<usize, i64>, i64) {
    let mut order: Vec<usize> = ids
        .iter()
        .copied()
        .filter(|&i| entries[i].at.is_some())
        .collect();
    order.sort_by_key(|&i| (entries[i].at.unwrap_or(0), i));
    let mut places = HashMap::new();
    let (mut cut, mut busy_until) = (0_i64, i64::MIN);
    for index in order {
        let at = entries[index].at.unwrap_or(start);
        if busy_until != i64::MIN && at - busy_until > IDLE_GAP_MS {
            cut += at - busy_until - IDLE_KEPT_MS;
        }
        places.insert(index, at - start - cut);
        busy_until = busy_until.max(at + entries[index].duration_ms.unwrap_or(0));
    }
    (places, cut)
}

/// Events in the chosen turn, in log order.
fn scope_ids(window: &PromptscopeWindow) -> Vec<usize> {
    window
        .trajectory
        .iter()
        .enumerate()
        .filter(|(_, entry)| window.trail_turn.is_none_or(|turn| entry.turn == turn))
        .map(|(index, _)| index)
        .collect()
}

/// The scope after the kind toggles and the failures switch.
fn visible_ids(window: &PromptscopeWindow, scope: &[usize]) -> Vec<usize> {
    scope
        .iter()
        .copied()
        .filter(|&index| {
            let entry = &window.trajectory[index];
            !window.trail_hidden.contains(&entry.kind)
                && (!window.trail_failed_only || entry.failed)
        })
        .collect()
}

/// The summary line above the tab bar.
pub(crate) fn summary(window: &PromptscopeWindow, cx: &mut Context<PromptscopeWindow>) -> Div {
    let scope = scope_ids(window);
    let entries: Vec<&Trail> = scope
        .iter()
        .map(|&index| &window.trajectory[index])
        .collect();
    let tools: Vec<&&Trail> = entries
        .iter()
        .filter(|entry| matches!(entry.kind.as_str(), "tool" | "subagent"))
        .collect();
    let timed: Vec<i64> = tools.iter().filter_map(|entry| entry.duration_ms).collect();
    let failed = entries.iter().filter(|entry| entry.failed).count();
    let compactions = entries
        .iter()
        .filter(|entry| entry.kind == "compaction")
        .count();
    let peak = entries
        .iter()
        .filter_map(|entry| entry.tokens)
        .max()
        .unwrap_or(0);
    let turns = window.trajectory.iter().map(|entry| entry.turn).max();
    let mut items = vec![(
        ui::grouped(entries.len() as i64),
        match (turns, window.trail_turn) {
            (Some(turns), None) if turns > 0 => {
                format!("events in {}", ui::plural(turns as usize, "turn"))
            }
            (_, Some(turn)) => format!("events in turn {turn}"),
            _ => "events".to_string(),
        },
    )];
    items.push((
        ui::grouped(tools.len() as i64),
        match timed.iter().max() {
            Some(&slowest) => format!(
                "{} (avg {}, slowest {})",
                ui::noun(tools.len(), "tool call"),
                took(timed.iter().sum::<i64>() / timed.len() as i64),
                took(slowest),
            ),
            None => ui::noun(tools.len(), "tool call"),
        },
    ));
    items.push((ui::grouped(failed as i64), "failed".to_string()));
    if compactions > 0 {
        items.push((
            ui::grouped(compactions as i64),
            if compactions == 1 {
                "compaction"
            } else {
                "compactions"
            }
            .to_string(),
        ));
    }
    if peak > 0 {
        items.push((count(peak as f64), "peak prompt tokens".to_string()));
    }
    ui::stat_line(items, cx)
}

/// The tab's panel, under the filters when they are open.
pub(crate) fn panel(window: &PromptscopeWindow, cx: &mut Context<PromptscopeWindow>) -> Div {
    let scope = scope_ids(window);
    let visible = visible_ids(window, &scope);
    let panel = match window.trail_tab.as_ref() {
        "context" => context_tab(window, &scope, cx),
        "tools" => tools_tab(window, &visible, cx),
        "events" => events_tab(window, &visible, cx),
        "timeline" => timeline_tab(window, &visible, cx),
        _ => convo::conversation(window, &visible, cx).into_any_element(),
    };
    v_flex()
        .w_full()
        .min_w_0()
        .gap_3()
        .when(window.filters_open, |out| {
            out.child(controls(window, visible.len(), cx))
        })
        .child(panel)
}

/// Turn picker, kind toggles, failures switch.
fn controls(window: &PromptscopeWindow, shown: usize, cx: &mut Context<PromptscopeWindow>) -> Div {
    let entries = &window.trajectory;
    let mut turns: Vec<(i64, String)> = Vec::new();
    for entry in entries.iter().filter(|entry| entry.kind == "user") {
        if turns.last().is_none_or(|(turn, _)| *turn != entry.turn) {
            turns.push((
                entry.turn,
                format!(
                    "Turn {} · {}",
                    entry.turn,
                    ui::clip(&ui::plain(&entry.label), 48)
                ),
            ));
        }
    }
    let mut kinds: Vec<(String, usize)> = Vec::new();
    for entry in entries {
        match kinds.iter_mut().find(|(kind, _)| *kind == entry.kind) {
            Some((_, count)) => *count += 1,
            None => kinds.push((entry.kind.clone(), 1)),
        }
    }
    let entity = cx.entity();
    let picked = window.trail_turn;
    let turns = Rc::new(turns);
    let turn_button = Button::new("trail-turn")
        .small()
        .outline()
        .label(picked.map_or("All turns".to_string(), |turn| format!("Turn {turn}")))
        .dropdown_caret(true)
        .dropdown_menu(move |menu, _, _| {
            let choose = |turn: Option<i64>, label: String| {
                let entity = entity.clone();
                PopupMenuItem::new(label)
                    .checked(turn == picked)
                    .on_click(move |_, _, cx| {
                        entity.update(cx, |this, cx| {
                            this.trail_turn = turn;
                            this.trail_range = None;
                            this.trail_selected = None;
                            cx.notify();
                        });
                    })
            };
            turns.iter().fold(
                menu.scrollable(true)
                    .max_h(px(360.))
                    .item(choose(None, "All turns".to_string())),
                |menu, (turn, label)| menu.item(choose(Some(*turn), label.clone())),
            )
        });
    let failures = Switch::new("trail-failed-only")
        .checked(window.trail_failed_only)
        .label("Failures only")
        .on_click(cx.listener(|this, on: &bool, _, cx| {
            this.trail_failed_only = *on;
            this.trail_range = None;
            cx.notify();
        }));
    let toggles = kinds.into_iter().map(|(kind, n)| {
        let shown = !window.trail_hidden.contains(&kind);
        Toggle::new(SharedString::from(format!("kind-{kind}")))
            .label(format!("{} {n}", convo::kind_label(&kind)))
            .checked(shown)
            .small()
            .on_click(cx.listener(move |this, shown: &bool, _, cx| {
                if *shown {
                    this.trail_hidden.remove(&kind);
                } else {
                    this.trail_hidden.insert(kind.clone());
                }
                this.trail_range = None;
                cx.notify();
            }))
    });
    v_flex()
        .w_full()
        .gap_2()
        .child(
            h_flex()
                .flex_wrap()
                .gap_3()
                .child(turn_button)
                .child(failures),
        )
        .child(h_flex().flex_wrap().gap_1().children(toggles))
        .child(ui::note(
            format!(
                "Showing {} of {}. Press a type to hide or show it.",
                ui::grouped(shown as i64),
                ui::plural(entries.len(), "event")
            ),
            cx,
        ))
}

/// Zooms the range around its middle: `factor` below 1 zooms in.
fn zoom(range: (f64, f64), factor: f64, full: (f64, f64)) -> (f64, f64) {
    let middle = (range.0 + range.1) / 2.;
    let half = ((range.1 - range.0) / 2. * factor).max(50.);
    pan((middle - half, middle + half), 0., full)
}

/// Moves the range by `by`, kept inside the whole timeline.
fn pan(range: (f64, f64), by: f64, full: (f64, f64)) -> (f64, f64) {
    let width = (range.1 - range.0).min(full.1 - full.0);
    let from = (range.0 + by).clamp(full.0, full.1 - width);
    (from, from + width)
}

/// Work over time on four tracks. The wheel zooms, a sideways wheel pans, a
/// press on a bar opens its details below.
fn timeline_tab(
    window: &PromptscopeWindow,
    visible: &[usize],
    cx: &mut Context<PromptscopeWindow>,
) -> AnyElement {
    let entries = &window.trajectory;
    let start = origin(entries);
    let timed: Vec<usize> = visible
        .iter()
        .copied()
        .filter(|&index| entries[index].at.is_some())
        .collect();
    if timed.is_empty() {
        return Alert::info(
            "timeline-empty",
            if visible.is_empty() {
                "No event matches the filters."
            } else {
                "This log has no clock, so there is no timeline. The Events tab lists the order."
            },
        )
        .small()
        .into_any_element();
    }
    let (places, cut) = squeezed(entries, &timed, start);
    let offset = |index: usize| places.get(&index).copied().unwrap_or(0);
    let low = timed.iter().map(|&index| offset(index)).min().unwrap_or(0) as f64;
    let high = timed
        .iter()
        .map(|&index| offset(index) + entries[index].duration_ms.unwrap_or(0))
        .max()
        .unwrap_or(0) as f64;
    let pad = ((high - low) * 0.01).max(50.0);
    let full = (low - pad, high + pad);
    let range = window.trail_range.unwrap_or(full);

    let mut candidates: Vec<usize> = timed
        .iter()
        .copied()
        .filter(|&index| {
            let begin = offset(index) as f64;
            let end = begin + entries[index].duration_ms.unwrap_or(0) as f64;
            end >= range.0 && begin <= range.1
        })
        .collect();
    let in_view = candidates.len();
    if in_view > SPAN_CAP {
        candidates.sort_by_key(|&index| {
            std::cmp::Reverse(if entries[index].failed {
                i64::MAX
            } else {
                entries[index].duration_ms.unwrap_or(0)
            })
        });
        candidates.truncate(SPAN_CAP);
        candidates.sort_unstable();
    }
    let width = (range.1 - range.0).max(1.0);
    let share = |ms: f64| ((ms - range.0) / width).clamp(0.0, 1.0) as f32;
    let mut names: Vec<&str> = Vec::new();
    let mut tracks: Vec<Lane> = TRACKS
        .iter()
        .enumerate()
        .map(|(ix, label)| Lane {
            label: label.to_string(),
            color: ui::series(ix, cx),
            marks: Vec::new(),
        })
        .collect();
    for &index in &candidates {
        let entry = &entries[index];
        let begin = offset(index) as f64;
        let name = span_name(entry);
        let hue = names
            .iter()
            .position(|known| *known == name)
            .unwrap_or_else(|| {
                names.push(name);
                names.len() - 1
            });
        let mut tip = format!("{name}\n{}", ui::clip(&entry.label, 120));
        if let Some(ms) = entry.duration_ms {
            tip.push_str(&format!("\n{}", took(ms)));
        }
        tracks[lane(&entry.kind)].marks.push(Mark {
            key: index,
            from: share(begin),
            to: Some(share(begin + entry.duration_ms.unwrap_or(0) as f64)),
            slot: 0,
            color: if entry.failed {
                cx.theme().danger
            } else {
                ui::series(hue, cx)
            },
            selected: window.trail_selected == Some(index),
            tip,
        });
    }
    let room = window.detail_width();
    let stacked = room < 520.;
    let steps = lanes::axis_steps(room - if stacked { 0. } else { 140. }, 8);
    let axis = (0..=steps)
        .map(|step| {
            let at = range.0 + width * step as f64 / steps as f64;
            format!("+{}", took(at.max(0.) as i64))
        })
        .collect();
    let entity = cx.entity();
    let chart = lanes::view(
        "trail",
        tracks,
        None,
        axis,
        stacked,
        Rc::new(move |index, _, cx| {
            entity.update(cx, |this, cx| {
                this.trail_selected = Some(index);
                cx.notify();
            });
        }),
        cx,
    );
    let chart = div()
        .id("trail-timeline")
        .w_full()
        .on_scroll(cx.listener(move |this, event: &gpui::ScrollEvent, _, cx| {
            let delta = event.delta.pixel_delta(px(16.));
            let (x, y) = (f32::from(delta.x) as f64, f32::from(delta.y) as f64);
            let range = this.trail_range.unwrap_or(full);
            this.trail_range = Some(if x.abs() > y.abs() {
                pan(range, -x / 600. * (range.1 - range.0), full)
            } else {
                zoom(range, (-y / 400.).exp(), full)
            });
            cx.stop_propagation();
            cx.notify();
        }))
        .child(chart);

    let step = |id: &'static str, icon: IconName, tip: &'static str| {
        Button::new(id).small().ghost().icon(icon).tooltip(tip)
    };
    let tools = h_flex()
        .gap_1()
        .child(
            step("trail-zoom-in", IconName::ZoomIn, "Zoom in").on_click(cx.listener(
                move |this, _, _, cx| {
                    this.trail_range = Some(zoom(this.trail_range.unwrap_or(full), 0.5, full));
                    cx.notify();
                },
            )),
        )
        .child(
            step("trail-zoom-out", IconName::ZoomOut, "Zoom out").on_click(cx.listener(
                move |this, _, _, cx| {
                    this.trail_range = Some(zoom(this.trail_range.unwrap_or(full), 2.0, full));
                    cx.notify();
                },
            )),
        )
        .child(
            step("trail-earlier", IconName::ChevronLeft, "Earlier").on_click(cx.listener(
                move |this, _, _, cx| {
                    let range = this.trail_range.unwrap_or(full);
                    this.trail_range = Some(pan(range, -(range.1 - range.0) / 2., full));
                    cx.notify();
                },
            )),
        )
        .child(
            step("trail-later", IconName::ChevronRight, "Later").on_click(cx.listener(
                move |this, _, _, cx| {
                    let range = this.trail_range.unwrap_or(full);
                    this.trail_range = Some(pan(range, (range.1 - range.0) / 2., full));
                    cx.notify();
                },
            )),
        )
        .child(
            Button::new("trail-reset-zoom")
                .small()
                .ghost()
                .label("Reset zoom")
                .disabled(window.trail_range.is_none())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.trail_range = None;
                    cx.notify();
                })),
        );
    let mut note = if in_view > SPAN_CAP {
        format!("Showing the {SPAN_CAP} longest of {in_view} events in view. Zoom in for the rest.")
    } else {
        "Wheel zooms · sideways wheel pans · press a bar for details".to_string()
    };
    if cut > 0 {
        note.push_str(&format!(
            " · idle gaps over {} are shortened; {} of waiting left out",
            took(IDLE_GAP_MS),
            took(cut)
        ));
    }
    v_flex()
        .w_full()
        .gap_2()
        .child(ui::note(note, cx))
        .child(tools)
        .child(chart)
        .children(
            window
                .trail_selected
                .and_then(|index| entries.get(index))
                .map(|entry| entry_details(entry, start)),
        )
        .into_any_element()
}

/// One event, in full.
fn entry_details(entry: &Trail, start: i64) -> DescriptionList {
    let mut rows = vec![
        ("Kind", convo::kind_label(&entry.kind).to_string()),
        ("What", entry.label.clone()),
        ("Turn", entry.turn.to_string()),
    ];
    if let Some(at) = entry.at {
        rows.push(("Started", format!("+{}", took(at - start))));
    }
    if let Some(ms) = entry.duration_ms {
        rows.push(("Took", took(ms)));
    }
    if entry.bytes > 0 {
        rows.push(("Size", format!("{} est. tokens", ui::tokens(entry.bytes))));
    }
    if let Some(prompt) = entry.tokens {
        rows.push(("Prompt then", format!("{} tokens", count(prompt as f64))));
    }
    if entry.failed {
        rows.push(("Result", "failed".to_string()));
    }
    DescriptionList::horizontal().columns(1).children(
        rows.into_iter()
            .map(|(label, value)| DescriptionItem::new(label).value(value)),
    )
}

/// How big the prompt was along the session, with each compaction listed.
fn context_tab(
    window: &PromptscopeWindow,
    scope: &[usize],
    cx: &mut Context<PromptscopeWindow>,
) -> AnyElement {
    let entries = &window.trajectory;
    let start = origin(entries);
    let points: Vec<(usize, i64)> = scope
        .iter()
        .filter_map(|&index| entries[index].tokens.map(|tokens| (index, tokens)))
        .collect();
    if points.len() < 3 {
        return Alert::info(
            "context-empty",
            "This log records too few prompt sizes to chart: a chart needs at least three.",
        )
        .small()
        .into_any_element();
    }
    let stride = points.len().div_ceil(POINTS);
    let data: Vec<(String, f64)> = points
        .chunks(stride)
        .enumerate()
        .map(|(bucket, chunk)| {
            let peak = chunk.iter().map(|(_, tokens)| *tokens).max().unwrap_or(0);
            let last = chunk.last().map(|(index, _)| *index).unwrap_or(0);
            let label = match entries[last].at {
                Some(at) => format!("+{}", took(at - start)),
                None => format!("#{bucket}"),
            };
            (label, peak as f64)
        })
        .collect();
    let compactions: Vec<String> = scope
        .iter()
        .map(|&index| &entries[index])
        .filter(|entry| entry.kind == "compaction")
        .map(|entry| match entry.at {
            Some(at) => format!("+{}", took(at - start)),
            None => format!("turn {}", entry.turn),
        })
        .collect();
    let peak = points.iter().map(|(_, tokens)| *tokens).max().unwrap_or(0);
    // As many axis labels as the pane has room for.
    let fit = (window.detail_width() / 90.).max(1.) as usize;
    let margin = data.len().div_ceil(fit).max(1);
    let chart = AreaChart::new(data)
        .id("trail-context")
        .x(|point: &(String, f64)| point.0.clone())
        .y(|point: &(String, f64)| point.1)
        .name("Prompt tokens")
        .tooltip_value(|_: &(String, f64), _, value| count(value).into())
        .stroke(cx.theme().primary)
        .fill(cx.theme().primary.opacity(0.25))
        .linear()
        .tick_margin(margin)
        .y_axis(true)
        .y_tick_format(count)
        .accessibility_label("Prompt tokens along the session");
    v_flex()
        .w_full()
        .gap_2()
        .child(ui::note(
            format!(
                "Prompt tokens the provider recorded per request · peak {}",
                count(peak as f64)
            ),
            cx,
        ))
        .child(div().w_full().h_64().child(chart))
        .when(!compactions.is_empty(), |body| {
            body.child(ui::note(
                format!("Compaction at {}", compactions.join(", ")),
                cx,
            ))
        })
        .into_any_element()
}

/// Where the tool time went: one row per tool.
fn tools_tab(
    window: &PromptscopeWindow,
    visible: &[usize],
    cx: &mut Context<PromptscopeWindow>,
) -> AnyElement {
    #[derive(Default)]
    struct Total {
        calls: i64,
        failed: i64,
        millis: i64,
        slowest: i64,
    }
    let mut totals: Vec<(String, Total)> = Vec::new();
    for &index in visible {
        let entry = &window.trajectory[index];
        let name = match entry.kind.as_str() {
            // A background job is the bash call that started it, so counting both doubles the time.
            "tool" | "subagent" => tool_key(&entry.label).to_string(),
            _ => continue,
        };
        let at = match totals.iter().position(|(known, _)| *known == name) {
            Some(at) => at,
            None => {
                totals.push((name, Total::default()));
                totals.len() - 1
            }
        };
        let total = &mut totals[at].1;
        total.calls += 1;
        total.failed += entry.failed as i64;
        total.millis += entry.duration_ms.unwrap_or(0);
        total.slowest = total.slowest.max(entry.duration_ms.unwrap_or(0));
    }
    if totals.is_empty() {
        return Alert::info("tools-empty", "No tool call matches the filters.")
            .small()
            .into_any_element();
    }
    totals.sort_by_key(|(_, total)| std::cmp::Reverse((total.millis, total.calls)));
    let rows = totals
        .into_iter()
        .map(|(name, total)| {
            let name = if total.failed > 0 {
                format!("{name} · {} failed", total.failed)
            } else {
                name
            };
            vec![
                Cell::text(name),
                Cell::number(total.calls, ui::grouped(total.calls)),
                Cell::number(total.millis, took(total.millis)),
                if total.slowest > 0 {
                    Cell::number(total.slowest, took(total.slowest))
                } else {
                    Cell::number(0, "—")
                },
            ]
        })
        .collect();
    tables::table(
        &window.tables.trail_tools,
        "Tool time",
        vec![
            Head("Tool", None),
            Head("Calls", Some(70)),
            Head("Total", Some(90)),
            Head("Slowest", Some(90)),
        ],
        rows,
        window.detail_width(),
        cx,
    )
    .into_any_element()
}

/// The Events table's columns, the widest of the tables.
pub(crate) const EVENT_HEADS: [Head; 5] = [
    Head("Turn", Some(60)),
    Head("Start", Some(100)),
    Head("Kind", Some(110)),
    Head("Took", Some(80)),
    Head("Message", None),
];

/// Every event. The table sorts on a header and draws only the rows in view,
/// so a long session stays quick.
fn events_tab(
    window: &PromptscopeWindow,
    visible: &[usize],
    cx: &mut Context<PromptscopeWindow>,
) -> AnyElement {
    let entries = &window.trajectory;
    let start = origin(entries);
    if visible.is_empty() {
        return Alert::info("events-empty", "No event matches the filters.")
            .small()
            .into_any_element();
    }
    let rows = visible
        .iter()
        .map(|&index| {
            let entry = &entries[index];
            let kind = convo::kind_label(&entry.kind);
            vec![
                Cell::number(entry.turn, entry.turn.to_string()),
                entry.at.map_or(Cell::number(-1, "—"), |at| {
                    Cell::number(at - start, format!("+{}", took(at - start)))
                }),
                Cell::text(if entry.failed {
                    format!("{kind} failed")
                } else {
                    kind.to_string()
                }),
                entry
                    .duration_ms
                    .map_or(Cell::number(-1, "—"), |ms| Cell::number(ms, took(ms))),
                Cell::text(
                    if matches!(entry.kind.as_str(), "tool" | "subagent" | "job") {
                        entry.label.clone()
                    } else {
                        ui::plain(&entry.label)
                    },
                ),
            ]
        })
        .collect();
    tables::table(
        &window.tables.events,
        "Events",
        EVENT_HEADS.to_vec(),
        rows,
        window.detail_width(),
        cx,
    )
    .into_any_element()
}

// ------------------------------------------------------------------- prompt

/// What the session's prompt is made of, in tables that sort.
pub(crate) fn prompt_section(
    window: &PromptscopeWindow,
    cx: &mut Context<PromptscopeWindow>,
) -> Div {
    let analysis = &window.analysis;
    let body = v_flex().w_full().min_w_0().gap_3().pt_2();
    if analysis.standing.is_empty()
        && analysis.skills.is_empty()
        && analysis.mcp.is_empty()
        && analysis.tools.is_empty()
        && analysis.notes.is_empty()
    {
        return body;
    }
    let total: i64 = analysis.standing.iter().map(|(_, bytes)| *bytes).sum();
    let mut line = Vec::new();
    if total > 0 {
        line.push(format!(
            "Standing prompt: {} est. tokens (bytes ÷ 4) sent with every request",
            ui::tokens(total)
        ));
    }
    match (
        analysis.prompt_tokens.filter(|n| *n > 0),
        analysis.context_window,
    ) {
        (Some(input), Some(size)) => line.push(format!(
            "last request {} of {} tokens ({:.0}% of the window)",
            count(input as f64),
            count(size as f64),
            input as f64 / size as f64 * 100.0
        )),
        (Some(input), None) => line.push(format!("last request {} tokens", count(input as f64))),
        (None, Some(size)) => line.push(format!("{} token window", count(size as f64))),
        (None, None) => {}
    }
    let selected = PROMPT_TABS
        .iter()
        .position(|(id, _)| *id == window.prompt_tab.as_ref())
        .unwrap_or(0);
    let tabs = TabBar::new("prompt-tabs")
        .underline()
        .selected_index(selected)
        .children(PROMPT_TABS.iter().map(|(id, label)| {
            let n = match *id {
                "skills" => analysis.skills.len(),
                "mcp" => analysis.mcp.len(),
                "tools" => analysis.tools.len(),
                "notes" => analysis.notes.len(),
                _ => analysis.standing.len(),
            };
            Tab::new().label(format!("{label} {n}"))
        }))
        .on_click(cx.listener(|this, index: &usize, _, cx| {
            this.prompt_tab = PROMPT_TABS[*index].0.into();
            cx.notify();
        }));
    let panel: AnyElement = match window.prompt_tab.as_ref() {
        "skills" => skills_table(window, cx),
        "mcp" => mcp_table(window, cx),
        "tools" => tool_cost_table(window, cx),
        "notes" => notes_list(analysis).into_any_element(),
        _ => standing_table(window, total, cx),
    };
    body.child(ui::heading("Prompt breakdown"))
        .child(ui::note(line.join(" · "), cx))
        .child(tabs)
        .child(panel)
}

/// An estimate of the tokens in `bytes`, marked as one.
fn estimate(bytes: i64) -> Cell {
    Cell::number(bytes / 4, format!("~{}", ui::grouped(bytes / 4)))
}

fn standing_table(
    window: &PromptscopeWindow,
    total: i64,
    cx: &mut Context<PromptscopeWindow>,
) -> AnyElement {
    let analysis = &window.analysis;
    if analysis.standing.is_empty() {
        return Alert::info("standing-empty", "This log records no standing prompt.")
            .small()
            .into_any_element();
    }
    let rows = analysis
        .standing
        .iter()
        .map(|(label, bytes)| {
            let share = *bytes as f64 / total.max(1) as f64;
            vec![
                Cell::text(label.clone()),
                estimate(*bytes),
                Cell::number((share * 1000.) as i64, format!("{:.1}%", share * 100.)),
            ]
        })
        .collect();
    tables::table(
        &window.tables.standing,
        "Standing prompt",
        vec![
            Head("Part", None),
            Head("Est. tokens", Some(110)),
            Head("Share", Some(80)),
        ],
        rows,
        window.detail_width(),
        cx,
    )
    .into_any_element()
}

fn skills_table(window: &PromptscopeWindow, cx: &mut Context<PromptscopeWindow>) -> AnyElement {
    let analysis = &window.analysis;
    if analysis.skills.is_empty() {
        return Alert::info("skills-empty", "No skill catalog in this log.")
            .small()
            .into_any_element();
    }
    // DSH records no SKILL.md path, so it cannot say what was opened. A log that can
    // gives either a file size or a read count for some skill.
    let tracked = analysis
        .skills
        .iter()
        .any(|skill| skill.disk.is_some() || skill.reads > 0);
    let unread = analysis
        .skills
        .iter()
        .filter(|skill| skill.reads == 0)
        .count();
    let rows = analysis
        .skills
        .iter()
        .map(|skill| {
            let mut cells = vec![Cell::text(skill.name.clone()), estimate(skill.catalog)];
            if tracked {
                cells.push(Cell::number(skill.reads, ui::grouped(skill.reads)));
                cells.push(skill.disk.map_or(Cell::number(-1, "—"), estimate));
            }
            cells
        })
        .collect();
    let mut heads = vec![Head("Skill", None), Head("In prompt", Some(100))];
    if tracked {
        heads.push(Head("Opened", Some(80)));
        heads.push(Head("SKILL.md", Some(100)));
    }
    let caption = if tracked {
        format!(
            "{} listed · {unread} never opened. \"In prompt\" is the catalog line every request carries; \"SKILL.md\" is the whole file. Est. tokens.",
            analysis.skills.len()
        )
    } else {
        format!(
            "{} listed. \"In prompt\" is the catalog line every request carries, in est. tokens. This log does not record which skills were opened.",
            analysis.skills.len()
        )
    };
    v_flex()
        .w_full()
        .gap_2()
        .child(ui::note(caption, cx))
        .child(tables::table(
            &window.tables.skills,
            "Skills",
            heads,
            rows,
            window.detail_width(),
            cx,
        ))
        .into_any_element()
}

fn mcp_table(window: &PromptscopeWindow, cx: &mut Context<PromptscopeWindow>) -> AnyElement {
    let analysis = &window.analysis;
    if analysis.mcp.is_empty() {
        return Alert::info("mcp-empty", "No MCP servers in this log.")
            .small()
            .into_any_element();
    }
    let rows = analysis
        .mcp
        .iter()
        .map(|server| {
            vec![
                Cell::text(server.name.clone()),
                Cell::text(server.status.clone()),
                server
                    .tools
                    .map_or(Cell::number(-1, "—"), |n| Cell::number(n, ui::grouped(n))),
                estimate(server.catalog),
            ]
        })
        .collect();
    tables::table(
        &window.tables.mcp,
        "MCP servers",
        vec![
            Head("Server", None),
            Head("Status", Some(110)),
            Head("Tools", Some(70)),
            Head("In prompt", Some(100)),
        ],
        rows,
        window.detail_width(),
        cx,
    )
    .into_any_element()
}

/// Every tool by what it costs: its schema rides in every request, its results
/// ride in the transcript.
fn tool_cost_table(window: &PromptscopeWindow, cx: &mut Context<PromptscopeWindow>) -> AnyElement {
    let analysis = &window.analysis;
    if analysis.tools.is_empty() {
        return Alert::info("cost-empty", "No tool data in this log.")
            .small()
            .into_any_element();
    }
    let rows = analysis
        .tools
        .iter()
        .map(|tool| {
            vec![
                Cell::text(tool.name.clone()),
                Cell::number(tool.calls, ui::grouped(tool.calls)),
                estimate(tool.schema),
                estimate(tool.results),
            ]
        })
        .collect();
    tables::table(
        &window.tables.tool_cost,
        "Tool cost",
        vec![
            Head("Tool", None),
            Head("Calls", Some(70)),
            Head("Definition", Some(100)),
            Head("Results", Some(100)),
        ],
        rows,
        window.detail_width(),
        cx,
    )
    .into_any_element()
}

fn notes_list(analysis: &Analysis) -> Div {
    let mut list = v_flex().w_full().gap_1();
    for (index, note) in analysis.notes.iter().enumerate() {
        list = list
            .child(Alert::info(SharedString::from(format!("note-{index}")), note.clone()).small());
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_and_pan_stay_inside_the_timeline() {
        let full = (0., 1_000.);
        assert_eq!(zoom(full, 0.5, full), (250., 750.));
        assert_eq!(zoom((250., 750.), 8., full), full);
        assert_eq!(pan((250., 750.), -900., full), (0., 500.));
        assert_eq!(pan((250., 750.), 900., full), (500., 1_000.));
    }

    #[test]
    fn a_tool_is_named_without_its_argument() {
        assert_eq!(tool_key("read_file · /a/b"), "read_file");
        assert_eq!(tool_key("mcp · server"), "mcp · server");
    }
}
