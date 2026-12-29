//! The session page's own pieces: the header (identity, facts, actions, a
//! collapsed Details block), the trajectory's tab bar, and the Conversation
//! tab, which reads the trajectory as turns of role-labelled events.

use gpui::{
    App, Context, Div, IntoElement, ParentElement as _, SharedString, Styled as _, div,
    prelude::FluentBuilder as _,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::accordion::Accordion;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::collapsible::Collapsible;
use gpui_kit::component::description_list::{DescriptionItem, DescriptionList};
use gpui_kit::component::message::{Message, MessageContent, MessageHeader};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};

use crate::scan::Session;
use crate::trail::TRAIL_TABS;
use crate::{AGENTS, PromptscopeWindow, Trail, origin, took, ui};

/// Events drawn per open turn before "Show more". A turn can hold hundreds.
const TURN_ROWS: usize = 120;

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

/// The role of an event, as a tag: one variant per role, red only for failures.
fn role(entry: &Trail, repeated: usize, cx: &App) -> Tag {
    let name = if entry.failed {
        match entry.kind.as_str() {
            "tool" | "subagent" | "job" => "Tool error",
            _ => "Error",
        }
    } else {
        kind_label(&entry.kind)
    };
    let tag = if entry.failed {
        ns_ui::soft_tag(ns_ui::Tone::Err, cx)
    } else {
        match entry.kind.as_str() {
            "user" | "approval" | "tool" | "subagent" => ns_ui::soft_tag(ns_ui::Tone::Accent, cx),
            "assistant" => ns_ui::soft_tag(ns_ui::Tone::Ok, cx),
            "job" | "compaction" | "retry" => ns_ui::soft_tag(ns_ui::Tone::Warn, cx),
            "error" => ns_ui::soft_tag(ns_ui::Tone::Err, cx),
            _ => Tag::secondary(),
        }
    };
    tag.small().child(if repeated > 1 {
        format!("{name} ×{repeated}")
    } else {
        name.to_string()
    })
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

fn event_row(entries: &[Trail], group: &[usize], start: i64, cx: &gpui::App) -> impl IntoElement {
    let theme = cx.theme();
    let entry = &entries[group[0]];
    let reasoning = entry.kind == "reasoning";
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
    let header = MessageHeader::new().child(
        h_flex()
            .w_full()
            .flex_wrap()
            .gap_2()
            .child(role(entry, group.len(), cx))
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(meta.join(" · ")),
            ),
    );
    let message = Message::new().header(header);
    if text.is_empty() {
        return message;
    }
    let body = if tool {
        let (tool_name, rest) = split_tool(&text);
        v_flex()
            .w_full()
            .min_w_0()
            .child(div().font_semibold().child(tool_name.to_string()))
            .children(rest.map(|rest| {
                div()
                    .w_full()
                    .text_color(theme.muted_foreground)
                    .child(rest.to_string())
            }))
    } else {
        v_flex()
            .w_full()
            .min_w_0()
            .when(quiet, |body| body.text_color(theme.muted_foreground))
            .child(text)
    };
    message.content(MessageContent::new().child(body))
}

/// The trajectory as turns. A turn names its prompt and folds its events.
pub(crate) fn conversation(
    window: &PromptscopeWindow,
    visible: &[usize],
    cx: &mut Context<PromptscopeWindow>,
) -> Div {
    let entries = &window.trajectory;
    let start = origin(entries);
    let body = v_flex().w_full().gap_2();
    if visible.is_empty() {
        return body.child(ui::note("No event matches the filters.", cx));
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
    let order = all.clone();
    let toolbar = h_flex()
        .gap_2()
        .child(div().flex_1().min_w_0().child(ui::note(
            format!(
                "{} · {}",
                ui::plural(visible.len(), "event"),
                ui::plural(turns.len(), "turn")
            ),
            cx,
        )))
        .child(
            Button::new("convo-fold")
                .label(if all_open {
                    "Collapse all"
                } else {
                    "Expand all"
                })
                .small()
                .outline()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if all_open {
                        this.trail_open.clear();
                    } else {
                        this.trail_open = all.iter().copied().collect();
                    }
                    cx.notify();
                })),
        );
    let entity = cx.entity();
    let mut list = Accordion::new("convo-turns")
        .multiple(true)
        .on_toggle_click(move |open, _, cx| {
            entity.update(cx, |this, cx| {
                this.trail_open = open
                    .iter()
                    .filter_map(|&at| order.get(at).copied())
                    .collect();
                cx.notify();
            });
        });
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
        let title = v_flex()
            .w_full()
            .min_w_0()
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x_2()
                    .child(div().font_semibold().child(heading))
                    .child(ui::note(facts.join(" · "), cx)),
            )
            .child(
                div()
                    .w_full()
                    .text_sm()
                    .when(!open, |line| line.line_clamp(2).text_ellipsis())
                    .child(prompt.clone().unwrap_or_else(|| "(no prompt text)".into())),
            );
        let mut block = v_flex().w_full().gap_2();
        if open {
            let rest: Vec<usize> = ids
                .iter()
                .copied()
                .filter(|&index| prompt.is_none() || Some(index) != prompt_at)
                .collect();
            let groups = grouped_rows(entries, &rest);
            let full = window.trail_full.contains(&turn) || groups.len() <= TURN_ROWS;
            let drawn = if full { groups.len() } else { TURN_ROWS };
            for group in groups.iter().take(drawn) {
                block = block.child(event_row(entries, group, start, cx));
            }
            if !full {
                block = block.child(
                    div().child(
                        Button::new(SharedString::from(format!("turn-more-{turn}")))
                            .label(format!("Show {} more rows", groups.len() - drawn))
                            .small()
                            .outline()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.trail_full.insert(turn);
                                cx.notify();
                            })),
                    ),
                );
            }
        }
        list = list.item(|item| item.title(title).open(open).child(block));
    }
    body.child(toolbar).child(list)
}

/// The trajectory's tab bar, ending with the filter toggle. The one-pane
/// breakpoint keeps the pane wide enough for every tab.
pub(crate) fn tab_row(
    id: &'static str,
    window: &PromptscopeWindow,
    cx: &mut Context<PromptscopeWindow>,
) -> TabBar {
    let selected = TRAIL_TABS
        .iter()
        .position(|(value, _)| *value == window.trail_tab.as_ref())
        .unwrap_or(0);
    let hidden = window.trail_hidden.len()
        + usize::from(window.trail_failed_only)
        + usize::from(window.trail_turn.is_some());
    let mut filter = Button::new(SharedString::from(format!("{id}-filter")))
        .small()
        .ghost()
        .icon(IconName::SlidersHorizontal)
        .tooltip("Filter by turn, event type, or failures")
        .accessibility_label(if window.filters_open {
            "Hide filters"
        } else {
            "Show filters"
        })
        .toggled(window.filters_open)
        .on_click(cx.listener(|this, _, _, cx| {
            this.filters_open = !this.filters_open;
            cx.notify();
        }));
    if hidden > 0 {
        filter = filter.label(hidden.to_string());
    }
    TabBar::new(id)
        .underline()
        .selected_index(selected)
        .children(TRAIL_TABS.iter().map(|(_, label)| Tab::new().label(*label)))
        .suffix(filter)
        .on_click(cx.listener(|this, index: &usize, _, cx| {
            this.trail_tab = TRAIL_TABS[*index].0.into();
            cx.notify();
        }))
}

/// One line of the Details block: the value, with copy and reveal buttons.
fn detail(
    id: &'static str,
    label: &'static str,
    value: String,
    reveal: Option<String>,
    cx: &mut Context<PromptscopeWindow>,
) -> DescriptionItem {
    let entity = cx.entity();
    let mut row =
        h_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .child(div().flex_1().min_w_0().truncate().child(ui::tip(
                id,
                value.clone(),
                value.clone(),
            )))
            .child(
                Clipboard::new(SharedString::from(format!("{id}-copy")))
                    .value(value)
                    .accessibility_label(format!("Copy {}", label.to_lowercase()))
                    .on_copied(move |_, _, cx| {
                        entity.update(cx, |this, cx| this.notice_success("Copied.", cx));
                    }),
            );
    if let Some(path) = reveal {
        row = row.child(
            Button::new(SharedString::from(format!("{id}-reveal")))
                .small()
                .ghost()
                .icon(IconName::FolderSearch)
                .tooltip("Reveal in Finder")
                .on_click(move |_, _, _| ns_ui::reveal(&path)),
        );
    }
    DescriptionItem::new(label).value(row.into_any_element())
}

/// Session identity first: title, facts, actions. Paths sit in a Details
/// disclosure so they never push the conversation down.
pub(crate) fn header(
    window: &PromptscopeWindow,
    session: &Session,
    cx: &mut Context<PromptscopeWindow>,
) -> Div {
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
    let fact = |text: String| Tag::secondary().child(text).into_any_element();
    let mut facts = vec![
        Tag::secondary()
            .child(
                h_flex()
                    .gap_1()
                    .child(ui::agent_icon(&session.source).xsmall())
                    .child(source.to_string()),
            )
            .into_any_element(),
    ];
    if !session.model.is_empty() {
        facts.push(
            ui::tip(
                "fact-model",
                session.model.clone(),
                fact(ui::short_model(&session.model).to_string()),
            )
            .into_any_element(),
        );
    }
    facts.push(
        ui::tip(
            "fact-when",
            ui::when(session.updated),
            fact(format!("Active {}", ui::ago(session.updated))),
        )
        .into_any_element(),
    );
    let bytes = session.bytes as i64;
    facts.push(
        ui::tip(
            "fact-size",
            ui::exact_tokens(bytes),
            fact(format!("{} tokens", ui::tokens(bytes))),
        )
        .into_any_element(),
    );
    if let Some(turns) = window
        .trajectory
        .iter()
        .map(|entry| entry.turn)
        .max()
        .filter(|turns| *turns > 0)
    {
        facts.push(fact(ui::plural(turns as usize, "turn")));
    }
    if session.noise {
        facts.push(
            ui::tip(
                "fact-noise",
                "Temporary and subagent sessions are hidden from the list unless you show them in Settings.",
                ns_ui::soft_tag(ns_ui::Tone::Warn, cx).child("Temporary or subagent"),
            )
            .into_any_element(),
        );
    }

    let open = window.details_open;
    // Finder only sees this Mac.
    let here = window.machine.is_none();
    let actions = h_flex()
        .gap_1()
        .when(here, |row| {
            row.child(
                Button::new("reveal")
                    .small()
                    .ghost()
                    .icon(IconName::FolderSearch)
                    .tooltip("Reveal transcript in Finder")
                    .on_click({
                        let path = session.locator.clone();
                        move |_, _, _| ns_ui::reveal(&path)
                    }),
            )
        })
        .child(
            Button::new("copy")
                .small()
                .ghost()
                .icon(IconName::Copy)
                .tooltip("Copy analysis")
                .on_click(cx.listener(|this, _, _, cx| this.copy_analysis(cx))),
        )
        .child(
            Button::new("details-toggle")
                .small()
                .ghost()
                .label("Details")
                .icon(Icon::new(if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                }))
                .aria_expanded(open)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.details_open = !this.details_open;
                    cx.notify();
                })),
        );
    let mut details = Collapsible::new().open(open).child(
        h_flex()
            .w_full()
            .flex_wrap()
            .gap_2()
            .children(facts)
            .child(div().flex_1())
            .child(actions),
    );
    if open {
        let workspace = if session.cwd.is_empty() {
            "(no workspace)".to_string()
        } else {
            session.cwd.clone()
        };
        let rows = DescriptionList::horizontal()
            .columns(1)
            .child(detail(
                "d-workspace",
                "Workspace",
                workspace,
                (here && !session.cwd.is_empty()).then(|| session.cwd.clone()),
                cx,
            ))
            .child(detail(
                "d-path",
                "Transcript",
                session.locator.clone(),
                here.then(|| session.locator.clone()),
                cx,
            ))
            .child(detail("d-id", "Session id", session.id.clone(), None, cx));
        details = details.content(v_flex().w_full().pt_2().gap_1().child(rows).child(ui::note(
            format!(
                "{} bytes · {} tokens estimated at 4 bytes each",
                ui::grouped(bytes),
                ui::grouped(bytes / 4)
            ),
            cx,
        )));
    }

    let mut head = v_flex().w_full().gap_3().child(
        div()
            .w_full()
            .text_lg()
            .font_semibold()
            .when(dim, |title| title.text_color(cx.theme().muted_foreground))
            .line_clamp(3)
            .child(title),
    );
    if let Some(percent) = window
        .digests
        .get(&session.id)
        .and_then(|digest| digest.context_percent)
    {
        let percent = percent as f32;
        let color = if percent >= 90. {
            cx.theme().danger
        } else if percent >= 70. {
            cx.theme().warning
        } else {
            cx.theme().primary
        };
        head = head.child(
            v_flex()
                .max_w_96()
                .gap_1()
                .child(ui::note(format!("Context used {percent:.0}%"), cx))
                .child(
                    Progress::new("gauge-context")
                        .value(percent)
                        .color(color)
                        .accessibility_label("Context used"),
                ),
        );
    }
    head.child(details)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(kind: &str, label: &str) -> Trail {
        Trail {
            at: None,
            turn: 1,
            kind: kind.into(),
            label: label.into(),
            bytes: 0,
            duration_ms: None,
            failed: false,
            tokens: None,
        }
    }

    #[test]
    fn reasoning_steps_fold_and_everything_else_stands_alone() {
        let entries = [
            entry("reasoning", "a"),
            entry("reasoning", "b"),
            entry("tool", "read · /a"),
            entry("tool", "read · /b"),
        ];
        assert_eq!(
            grouped_rows(&entries, &[0, 1, 2, 3]),
            vec![vec![0, 1], vec![2], vec![3]]
        );
        assert_eq!(split_tool("read · /a"), ("read", Some("/a")));
    }
}
