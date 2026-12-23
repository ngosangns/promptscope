//! The session page's own pieces: the header (identity, facts, actions, a
//! collapsed Details block) and the Conversation tab, which reads the
//! trajectory as turns of role-labelled events instead of a table.

use ely_gpui_component::buttons::{Button, ButtonVariant};
use ely_gpui_component::data_display::Gauge;
use ely_gpui_component::layout::v_stack;
use ely_gpui_component::primitives::{FocusRing, Icon, IconName, Severity, Tooltip};
use ely_gpui_component::theme::{ControlSize, IconSize};
use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, Rgba,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::*, px, rgb,
};
use ns_ui::{IconTone, Tone, awareness, chip, icon_button, icon_tinted, theme};

use crate::{
    AGENTS, PromptscopeWindow, TRAIL_TABS, Trail, agent_mark, origin, scan::Session, took, ui,
};

/// Events drawn per open turn before "Show more". A turn can hold hundreds.
const TURN_ROWS: usize = 120;

/// Probe slot of the trajectory's tab bar.
const TAB_SLOT: &str = "promptscope-trail-tabs";

/// What a kind of event is called on screen.
pub(crate) fn kind_label(kind: &str) -> &'static str {
    match kind {
        "user" => "User",
        "assistant" => "Assistant",
        "reasoning" => "Reasoning",
        "tool" => "Tool call",
        "subagent" => "Subagent",
        "job" => "Background job",
        "approval" => "Approval",
        "compaction" => "Compaction",
        "retry" => "Retry",
        "error" => "Error",
        "notice" => "Notice",
        _ => "Event",
    }
}

/// Role label and its color. Restrained: one hue per role, red only for failures.
fn role(entry: &Trail) -> (&'static str, Rgba) {
    let palette = theme();
    if entry.failed {
        return (
            match entry.kind.as_str() {
                "tool" | "subagent" | "job" => "Tool error",
                _ => "Error",
            },
            palette.err,
        );
    }
    let color = match entry.kind.as_str() {
        "user" | "approval" => palette.accent,
        "assistant" => palette.ok,
        "tool" | "subagent" => rgb(0x7ec8ff),
        "job" | "compaction" | "retry" => palette.warn,
        "error" => palette.err,
        _ => palette.muted,
    };
    (kind_label(&entry.kind), color)
}

/// `read · /a/b` is a tool and what it was given. An MCP name keeps its prefix.
fn split_tool(label: &str) -> (&str, Option<&str>) {
    if label.starts_with("mcp · ") {
        return (label, None);
    }
    match label.split_once(" · ") {
        Some((name, rest)) => (name, Some(rest)),
        None => (label, None),
    }
}

/// Whether a log label says nothing beyond its kind (`reasoning`).
fn bare(entry: &Trail) -> bool {
    let label = entry.label.trim();
    label.is_empty() || label.eq_ignore_ascii_case(&entry.kind)
}

/// Consecutive events of one kind that read as one row. Reasoning steps that
/// follow each other fold together; everything else stands alone.
fn grouped_rows(entries: &[Trail], ids: &[usize]) -> Vec<Vec<usize>> {
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for &index in ids {
        let kind = entries[index].kind.as_str();
        match groups.last_mut() {
            Some(last) if kind == "reasoning" && entries[last[0]].kind == "reasoning" => {
                last.push(index)
            }
            _ => groups.push(vec![index]),
        }
    }
    groups
}

fn event_row(entries: &[Trail], group: &[usize], start: i64, narrow: bool) -> impl IntoElement {
    let palette = theme();
    let index = group[0];
    let entry = &entries[index];
    let (name, color) = role(entry);
    let reasoning = entry.kind == "reasoning";
    let name = if group.len() > 1 {
        format!("{name} ×{}", group.len())
    } else {
        name.to_string()
    };
    let tool = matches!(entry.kind.as_str(), "tool" | "subagent" | "job");
    let quiet = matches!(entry.kind.as_str(), "reasoning" | "notice");
    let text = if reasoning && group.len() == 1 && !bare(entry) {
        ui::plain(&entry.label)
    } else if reasoning || entry.label.is_empty() {
        String::new()
    } else if tool {
        entry.label.clone()
    } else {
        ui::plain(&entry.label)
    };
    let body = if tool {
        let (tool_name, rest) = split_tool(&text);
        let mut line = div().flex().flex_wrap().gap_x_2().child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text)
                .child(tool_name.to_string()),
        );
        if let Some(rest) = rest {
            line = line.child(div().text_color(palette.muted).child(rest.to_string()));
        }
        line
    } else {
        div()
            .text_color(if quiet { palette.muted } else { palette.text })
            .child(text.clone())
    };
    let sum_ms: Option<i64> = group
        .iter()
        .filter_map(|&at| entries[at].duration_ms)
        .reduce(|a, b| a + b);
    let sum_bytes: i64 = group.iter().map(|&at| entries[at].bytes).sum();
    let mut meta = Vec::new();
    if let Some(at) = entry.at {
        meta.push(format!("+{}", took(at - start)));
    }
    if let Some(ms) = sum_ms {
        meta.push(took(ms));
    }
    if sum_bytes > 0 {
        meta.push(format!("{} tokens", ui::tokens(sum_bytes)));
    }
    let label = div()
        .when(!narrow, |label| label.w(px(104.)))
        .flex_shrink_0()
        .text_xs()
        .line_height(px(20.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .child(name);
    let facts = div()
        .when(!narrow, |facts| facts.w(px(200.)).text_right())
        .flex_shrink_0()
        .whitespace_nowrap()
        .text_xs()
        .line_height(px(20.))
        .text_color(palette.muted)
        .child(meta.join(" · "));
    let has_text = !text.is_empty() || !reasoning;
    let text = div()
        .when(!narrow, |text| {
            text.flex_1().min_w(px(200.)).max_w(px(720.))
        })
        .when(narrow, |text| text.w_full())
        .text_sm()
        .line_height(px(20.))
        .child(body);
    let row = div()
        .id(SharedString::from(format!("ev-{index}")))
        .w_full()
        .py_1()
        .pl_3()
        .pr_2()
        .border_l_2()
        .border_color(color.opacity(0.55))
        .when(entry.failed, |row| row.bg(palette.err_bg))
        .when(reasoning, |row| row.opacity(0.8));
    if narrow {
        // Role and timing share a line; the text gets the full width below.
        row.flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .justify_between()
                    .gap_2()
                    .child(label)
                    .child(facts),
            )
            .children(has_text.then_some(text))
    } else {
        row.flex()
            .flex_wrap()
            .items_start()
            .gap_x_3()
            .child(label)
            .child(if has_text {
                text.into_any_element()
            } else {
                div().flex_1().into_any_element()
            })
            .child(facts)
    }
}

/// The trajectory as turns. A turn names its prompt and folds its events.
pub(crate) fn conversation(
    window: &PromptscopeWindow,
    visible: &[usize],
    cx: &mut Context<PromptscopeWindow>,
) -> Div {
    let palette = theme();
    let entries = &window.trajectory;
    let start = origin(entries);
    let body = v_stack().w_full().gap_2();
    if visible.is_empty() {
        return body.child(awareness("No event matches the filters."));
    }
    let mut turns: Vec<(i64, Vec<usize>)> = Vec::new();
    for &index in visible {
        let turn = entries[index].turn;
        match turns.last_mut() {
            Some((last, ids)) if *last == turn => ids.push(index),
            _ => turns.push((turn, vec![index])),
        }
    }
    let all: Vec<i64> = turns.iter().map(|(turn, _)| *turn).collect();
    let all_open = all.iter().all(|turn| window.trail_open.contains(turn));
    let toolbar = div()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .truncate()
                .child(awareness(format!(
                    "{} · {}",
                    ui::plural(visible.len(), "event"),
                    ui::plural(turns.len(), "turn")
                ))),
        )
        .child(
            div().flex_shrink_0().child(
                Button::new(
                    "convo-fold",
                    if all_open {
                        "Collapse all"
                    } else {
                        "Expand all"
                    },
                )
                .variant(ButtonVariant::Secondary)
                .size(ControlSize::Sm)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if all_open {
                        this.trail_open.clear();
                    } else {
                        this.trail_open = all.iter().copied().collect();
                    }
                    cx.notify();
                })),
            ),
        );
    let mut list = v_stack().w_full().gap_2();
    for (turn, ids) in &turns {
        let turn = *turn;
        let open = window.trail_open.contains(&turn);
        // The turn header shows the prompt, so its own User row is left out.
        let prompt_at = ids
            .iter()
            .copied()
            .find(|&index| entries[index].kind == "user");
        let prompt = entries
            .iter()
            .find(|entry| entry.turn == turn && entry.kind == "user")
            .map(|entry| ui::plain(&entry.label))
            .filter(|text| !text.is_empty());
        let tools = ids
            .iter()
            .filter(|&&index| matches!(entries[index].kind.as_str(), "tool" | "subagent"))
            .count();
        let failed = ids.iter().filter(|&&index| entries[index].failed).count();
        let clocks: Vec<i64> = ids.iter().filter_map(|&index| entries[index].at).collect();
        let mut facts = vec![
            ui::plural(ids.len(), "event"),
            ui::plural(tools, "tool call"),
        ];
        if failed > 0 {
            facts.push(format!("{failed} failed"));
        }
        if let (Some(first), Some(last)) = (clocks.iter().min(), clocks.iter().max())
            && last > first
        {
            facts.push(took(last - first));
        }
        let heading = if turn == 0 {
            "Before the first prompt".to_string()
        } else {
            format!("Turn {turn}")
        };
        let mut prompt_line = div()
            .w_full()
            .text_sm()
            .line_height(px(20.))
            .max_w(px(720.))
            .text_color(palette.text)
            .child(prompt.clone().unwrap_or_else(|| "(no prompt text)".into()));
        if !open {
            prompt_line = prompt_line.line_clamp(2).text_ellipsis();
        }
        let header = div()
            .id(SharedString::from(format!("turn-{turn}")))
            .w_full()
            .flex()
            .items_start()
            .gap_2()
            .px_2()
            .py_2()
            .rounded_md()
            .cursor_pointer()
            .bg(palette.panel)
            .hover(|style| style.bg(palette.hover))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.trail_open.remove(&turn) {
                    this.trail_open.insert(turn);
                }
                cx.notify();
            }))
            .child(
                div().pt(px(2.)).child(
                    Icon::new(if open {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .size(IconSize::Xs)
                    .color(palette.muted),
                ),
            )
            .child(
                v_stack()
                    .flex_1()
                    .min_w(px(0.))
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_baseline()
                            .gap_x_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.accent)
                                    .child(heading),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(palette.muted)
                                    .child(facts.join(" · ")),
                            ),
                    )
                    .child(prompt_line),
            );
        let mut block = v_stack().w_full().gap_1().child(header);
        if open {
            let rest: Vec<usize> = ids
                .iter()
                .copied()
                .filter(|&index| prompt.is_none() || Some(index) != prompt_at)
                .collect();
            let groups = grouped_rows(entries, &rest);
            let full = window.trail_full.contains(&turn) || groups.len() <= TURN_ROWS;
            let drawn = if full { groups.len() } else { TURN_ROWS };
            let mut rows = v_stack().w_full().ml_3();
            for group in groups.iter().take(drawn) {
                rows = rows.child(event_row(entries, group, start, window.narrow));
            }
            block = block.child(rows);
            if !full {
                block = block.child(
                    div().pl_3().child(
                        Button::new(
                            SharedString::from(format!("turn-more-{turn}")),
                            format!("Show {} more rows", groups.len() - drawn),
                        )
                        .variant(ButtonVariant::Secondary)
                        .size(ControlSize::Sm)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.trail_full.insert(turn);
                            cx.notify();
                        })),
                    ),
                );
            }
        }
        list = list.child(block);
    }
    body.child(toolbar).child(list)
}

/// Room the whole tab bar takes at one side padding.
fn tabs_need(padding: f32) -> f32 {
    TRAIL_TABS
        .iter()
        .map(|(_, label)| 2. * padding + 7.0 * label.chars().count() as f32)
        .sum()
}

/// The trajectory's tab bar: pinned above the scrolling page, and ends with the
/// filter toggle. When its own column cannot show every tab it becomes one
/// select, so no view hides behind a sideways scroll.
pub(crate) fn tab_row(
    id: &'static str,
    window: &PromptscopeWindow,
    cx: &mut Context<PromptscopeWindow>,
) -> Div {
    let palette = theme();
    let room = ns_ui::probed_width(TAB_SLOT);
    let picker = room.is_some_and(|room| room < tabs_need(8.)).then(|| {
        let entity = cx.entity().clone();
        ns_ui::select(
            "trail-tab-select",
            TRAIL_TABS
                .iter()
                .map(|(value, label)| ns_ui::SelectOption::new(*value, *label)),
            Some(window.trail_tab.as_ref()),
            "View",
            move |value, _, cx| {
                let value = value.clone();
                entity.update(cx, |this, cx| {
                    this.trail_tab = value;
                    cx.notify();
                });
            },
        )
        .into_any_element()
    });
    let snug = room.is_some_and(|room| room < tabs_need(12.));
    let tabs = TRAIL_TABS.iter().map(|(value, label)| {
        let on = window.trail_tab.as_ref() == *value;
        let value = SharedString::from(*value);
        div()
            .id(SharedString::from(format!("{id}-{value}")))
            .role(gpui::Role::Tab)
            .aria_selected(on)
            .tab_index(0)
            .flex_shrink_0()
            .h(px(36.))
            .when(snug, |tab| tab.px_2())
            .when(!snug, |tab| tab.px_3())
            .flex()
            .items_center()
            .whitespace_nowrap()
            .text_sm()
            .cursor_pointer()
            .border_b_2()
            .border_color(if on {
                gpui::Hsla::from(palette.accent)
            } else {
                gpui::transparent_black()
            })
            .text_color(if on { palette.text } else { palette.muted })
            .font_weight(if on {
                FontWeight::MEDIUM
            } else {
                FontWeight::NORMAL
            })
            .when(!on, |tab| tab.hover(|style| style.text_color(theme().text)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.trail_tab = value.clone();
                cx.notify();
            }))
            .child(*label)
    });
    let hidden = window.trail_hidden.len()
        + usize::from(window.trail_failed_only)
        + usize::from(window.trail_turn.is_some());
    let open = window.filters_open;
    let filter = div()
        .id("trail-filter-toggle")
        .role(gpui::Role::Button)
        .aria_label(SharedString::from(if open {
            "Hide filters"
        } else {
            "Show filters"
        }))
        .tab_index(0)
        .focus_ring(cx)
        .flex_shrink_0()
        .h(px(28.))
        .px_2()
        .flex()
        .items_center()
        .gap_1()
        .rounded_md()
        .border_1()
        .border_color(if open || hidden > 0 {
            gpui::Hsla::from(palette.accent)
        } else {
            gpui::Hsla::from(palette.border)
        })
        .text_xs()
        .text_color(if hidden > 0 {
            palette.accent
        } else {
            palette.text
        })
        .cursor_pointer()
        .hover(|style| style.bg(theme().hover))
        .tooltip(Tooltip::text("Filter by turn, event type, or failures"))
        .on_click(cx.listener(|this, _, _, cx| {
            this.filters_open = !this.filters_open;
            cx.notify();
        }))
        .child(
            Icon::new(IconName::SlidersHorizontal)
                .size(IconSize::Xs)
                .color(if hidden > 0 {
                    palette.accent
                } else {
                    palette.text
                }),
        )
        .children((!window.narrow).then_some("Filter"))
        .children((hidden > 0).then(|| format!("{hidden}")));
    div()
        .flex_shrink_0()
        .px_4()
        .flex()
        .items_center()
        .gap_2()
        .border_b_1()
        .border_color(palette.border)
        .bg(palette.editor)
        .child(
            div()
                .relative()
                .flex_1()
                .min_w(px(0.))
                .min_h(px(36.))
                .flex()
                .items_center()
                .overflow_hidden()
                .child(ns_ui::width_probe(TAB_SLOT))
                .map(|bar| match picker {
                    Some(picker) => bar.child(picker),
                    None => bar.children(tabs),
                }),
        )
        .child(filter)
}

fn pill(id: &'static str, label: String, tip: Option<String>) -> AnyElement {
    let palette = theme();
    let element = div()
        .id(id)
        .h(px(24.))
        .px_2()
        .flex()
        .items_center()
        .gap_1()
        .rounded_md()
        .bg(palette.raised)
        .text_xs()
        .text_color(palette.text)
        .child(label);
    match tip {
        Some(tip) => element.tooltip(Tooltip::text(tip)).into_any_element(),
        None => element.into_any_element(),
    }
}

/// One line of the Details block: a label, a middle-truncated value with its
/// full text in a tooltip, and copy / reveal controls.
fn detail_row(
    id: &'static str,
    label: &'static str,
    value: String,
    reveal: Option<String>,
    cx: &mut Context<PromptscopeWindow>,
) -> Div {
    let palette = theme();
    let (copy_value, copy_label) = (value.clone(), label.to_lowercase());
    let mut row = div()
        .w_full()
        .min_h(px(28.))
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .w(px(96.))
                .flex_shrink_0()
                .text_xs()
                .text_color(palette.muted)
                .child(label),
        )
        .child(
            div()
                .id(id)
                .flex_1()
                .min_w(px(0.))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis_middle()
                .text_xs()
                .text_color(palette.text)
                .tooltip(Tooltip::text(value.clone()))
                .child(value),
        )
        .child(icon_button(
            SharedString::from(format!("{id}-copy")),
            "copy",
            format!("Copy {copy_label}"),
            IconTone::Quiet,
            cx.listener(move |this, _, _, cx| {
                if ns_ui::copy_text(&copy_value) {
                    this.notice(Severity::Success, "Copied.", cx);
                } else {
                    this.notice(Severity::Warning, "Could not copy.", cx);
                }
            }),
        ));
    if let Some(path) = reveal {
        row = row.child(icon_button(
            SharedString::from(format!("{id}-reveal")),
            "reveal",
            "Reveal in Finder",
            IconTone::Quiet,
            move |_, _, _| ns_ui::reveal(&path),
        ));
    }
    row
}

/// Session identity first: title, facts, actions. Paths sit in a Details
/// disclosure so they never push the conversation down.
pub(crate) fn header(
    window: &PromptscopeWindow,
    session: &Session,
    cx: &mut Context<PromptscopeWindow>,
) -> Div {
    let palette = theme();
    let (mut title, mut dim) = ui::display_title(session);
    if dim
        && let Some(prompt) = window
            .trajectory
            .iter()
            .find(|entry| entry.kind == "user" && !entry.label.is_empty())
    {
        title = ui::clip(&prompt.label, 140);
        dim = false;
    }
    let source = AGENTS
        .iter()
        .find(|(id, _)| *id == session.source)
        .map_or(session.source.as_str(), |(_, label)| *label);
    let mut facts: Vec<AnyElement> = vec![
        div()
            .h(px(24.))
            .px_2()
            .flex()
            .items_center()
            .gap_1()
            .rounded_md()
            .bg(palette.raised)
            .text_xs()
            .text_color(palette.text)
            .child(icon_tinted(agent_mark(&session.source), palette.text))
            .child(source.to_string())
            .into_any_element(),
    ];
    if !session.model.is_empty() {
        facts.push(pill(
            "fact-model",
            ui::short_model(&session.model).to_string(),
            Some(session.model.clone()),
        ));
    }
    facts.push(pill(
        "fact-when",
        format!("Active {}", ui::ago(session.updated)),
        Some(ui::when(session.updated)),
    ));
    let bytes = session.bytes as i64;
    facts.push(pill(
        "fact-size",
        format!("{} tokens", ui::tokens(bytes)),
        Some(ui::exact_tokens(bytes)),
    ));
    if let Some(turns) = window
        .trajectory
        .iter()
        .map(|entry| entry.turn)
        .max()
        .filter(|turns| *turns > 0)
    {
        facts.push(pill("fact-turns", ui::plural(turns as usize, "turn"), None));
    }
    if session.noise {
        facts.push(
            div()
                .id("fact-noise")
                .tooltip(Tooltip::text(
                    "Temporary and subagent sessions are hidden from the list unless you show them in Settings.",
                ))
                .child(chip("Temporary or subagent", Tone::Warn))
                .into_any_element(),
        );
    }

    let open = window.details_open;
    let mut details = v_stack().w_full();
    if open {
        let mut rows = v_stack()
            .w_full()
            .p_2()
            .rounded_md()
            .bg(palette.panel)
            .child(detail_row(
                "d-workspace",
                "Workspace",
                if session.cwd.is_empty() {
                    "(no workspace)".to_string()
                } else {
                    session.cwd.clone()
                },
                (!session.cwd.is_empty()).then(|| session.cwd.clone()),
                cx,
            ))
            .child(detail_row(
                "d-path",
                "Transcript",
                session.locator.clone(),
                Some(session.locator.clone()),
                cx,
            ))
            .child(detail_row(
                "d-id",
                "Session id",
                session.id.clone(),
                None,
                cx,
            ));
        rows = rows.child(
            div()
                .pl(px(104.))
                .pt_1()
                .text_xs()
                .text_color(palette.muted)
                .child(format!(
                    "{} bytes · {} tokens estimated at 4 bytes each",
                    ui::grouped(bytes),
                    ui::grouped(bytes / 4)
                )),
        );
        details = details.child(rows);
    }

    let toggle = div()
        .id("details-toggle")
        .flex()
        .items_center()
        .gap_1()
        .h(px(28.))
        .cursor_pointer()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(palette.muted)
        .hover(|style| style.text_color(theme().text))
        .on_click(cx.listener(|this, _, _, cx| {
            this.details_open = !this.details_open;
            cx.notify();
        }))
        .child(
            Icon::new(if open {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .size(IconSize::Xs)
            .color(palette.muted),
        )
        .child("Details");
    let mut head = v_stack()
        .w_full()
        .gap_3()
        .child(
            div()
                .max_w(px(760.))
                .text_size(px(16.))
                .line_height(px(22.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if dim { palette.muted } else { palette.text })
                .line_clamp(3)
                .child(title),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .children(facts)
                .child(div().flex_1())
                .child(icon_button(
                    "reveal",
                    "reveal",
                    "Reveal transcript in Finder",
                    IconTone::Quiet,
                    cx.listener(|this, _, _, cx| {
                        if let Some(path) = this
                            .selected
                            .as_ref()
                            .and_then(|id| this.sessions.iter().find(|session| &session.id == id))
                            .map(|session| session.locator.clone())
                        {
                            ns_ui::reveal(&path);
                        } else {
                            this.notice(Severity::Warning, "Select a session.", cx);
                        }
                    }),
                ))
                .child(icon_button(
                    "copy",
                    "copy",
                    "Copy analysis",
                    IconTone::Quiet,
                    cx.listener(|this, _, _, cx| {
                        if this.report.is_empty() || this.report.starts_with("Reading") {
                            this.notice(Severity::Warning, "No analysis yet.", cx);
                        } else if ns_ui::copy_text(&this.report) {
                            this.notice(Severity::Success, "Analysis copied.", cx);
                        } else {
                            this.notice(Severity::Warning, "Could not copy the analysis.", cx);
                        }
                    }),
                ))
                .child(toggle),
        );
    if let Some(percent) = window
        .digests
        .get(&session.id)
        .and_then(|digest| digest.context_percent)
    {
        head = head.child(
            div().max_w(px(420.)).child(
                Gauge::new("gauge-context", "Context used", percent, 0.0, 100.0)
                    .suffix("%")
                    .thresholds(0.7, 0.9),
            ),
        );
    }
    head.child(details)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tab_bar_fits_beside_the_filter_in_a_wide_page() {
        // At the default window the session pane is about 500 wide.
        assert!(tabs_need(8.) < 440.);
        // The smallest window leaves about 270, which is the select's job.
        assert!(tabs_need(8.) > 270.);
    }
}
