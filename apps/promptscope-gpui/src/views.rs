//! The window's pages: library overview, workspace, and session. A selected
//! session is the primary surface (narrow list + wide detail); the workspace
//! overview shrinks to a summary in the breadcrumb bar and is one Back away.

use std::collections::HashMap;

use ely_gpui_component::buttons::{ButtonVariant, IconButton};
use ely_gpui_component::forms::Input;
use ely_gpui_component::layout::{ScrollArea, v_stack};
use ely_gpui_component::navigation::{Breadcrumb, Crumb};
use ely_gpui_component::primitives::{FocusRing, IconName};
use ely_gpui_component::theme::ControlSize;
use gpui::{
    AnyElement, Context, Div, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, ParentElement, Role, SharedString, StatefulInteractiveElement,
    Styled, div, prelude::*, px, uniform_list,
};
use ns_ui::{awareness, icon, icon_tinted, quiet_button, skeleton_list, theme, working_row};

use crate::scan::Session;
use crate::{
    AGENTS, PromptscopeWindow, agent_mark, charts, convo, pane_header, prompt_section, scan, ui,
};

/// Height of a session row: title line plus meta line.
pub(crate) const ROW_HEIGHT: f32 = 48.;

fn selected_session(window: &PromptscopeWindow) -> Option<Session> {
    window
        .selected
        .as_ref()
        .and_then(|id| window.sessions.iter().find(|session| &session.id == id))
        .cloned()
}

/// The pane for the current selection.
pub(crate) fn page(
    window: &PromptscopeWindow,
    counts: &HashMap<String, usize>,
    cx: &mut Context<PromptscopeWindow>,
) -> AnyElement {
    if window.selected.is_some() {
        session_page(window, counts, cx)
    } else if window.workspace.is_some() {
        workspace_page(window, counts, cx)
    } else {
        overview_page(window)
    }
}

// ----------------------------------------------------------------- overview

fn shown_caption(hide_noise: bool, hide_missing: bool) -> &'static str {
    match (hide_noise, hide_missing) {
        (true, true) => "Hidden: temporary, subagent, and missing workspaces",
        (true, false) => "Hidden: temporary & subagent sessions",
        (false, true) => "Hidden: workspaces that are not on disk",
        (false, false) => "Includes temporary & subagent sessions",
    }
}

pub(crate) fn overview_page(window: &PromptscopeWindow) -> AnyElement {
    let mut body = v_stack().w_full().gap_3();
    let standing_total: i64 = window
        .derived
        .standing
        .iter()
        .map(|(_, bytes)| *bytes)
        .sum();
    body = body.child(
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .child(ui::stat_card(
                "kpi-disk",
                "Sessions on disk",
                ui::grouped(window.sessions.len() as i64),
                &if window.skipped > 0 {
                    format!(
                        "{} empty CLI sessions skipped",
                        ui::grouped(window.skipped as i64)
                    )
                } else {
                    "All readable sessions".to_string()
                },
                None,
            ))
            .child(ui::stat_card(
                "kpi-shown",
                "Sessions shown",
                ui::grouped(window.shown.len() as i64),
                shown_caption(window.hide_noise, window.hide_missing_workspaces),
                Some("Change this in Settings → Library.".into()),
            ))
            .child(ui::stat_card(
                "kpi-standing",
                "Standing prompt",
                ui::tokens(standing_total),
                "Est. tokens (bytes ÷ 4), summed over cached sessions",
                Some(ui::exact_tokens(standing_total)),
            )),
    );
    let sources = &window.derived.agent_breakdown;
    if !sources.is_empty() {
        body = body
            .child(ui::heading("Sessions by agent"))
            .child(ui::breakdown("src", sources, 8, ui::grouped, |n| {
                ui::plural(n as usize, "session")
            }));
    }
    if !window.notes.is_empty() {
        body = body
            .child(ui::heading("Scan notes"))
            .child(ui::note(window.notes.clone()));
    }
    body = body.child(prompt_breakdowns(
        window,
        "No prompt data is cached for this filter. Open a session to read its full transcript.",
    ));
    ScrollArea::new("overview-scroll")
        .vertical()
        .track_scroll(&window.overview_scroll)
        .size_full()
        .child(div().p_4().child(body))
        .into_any_element()
}

/// Components, skills, and MCP servers summed over the sessions in view.
fn prompt_breakdowns(window: &PromptscopeWindow, empty: &'static str) -> Div {
    let mut body = v_stack().w_full().gap_2();
    let standing = &window.derived.standing;
    if standing.is_empty() {
        body = body
            .child(ui::heading("Prompt components"))
            .child(awareness(empty));
    } else {
        body = body
            .child(ui::heading("Prompt components"))
            .child(ui::note(
                "What every request carries before the conversation starts. Est. tokens (bytes ÷ 4).",
            ))
            .child(ui::breakdown(
                "comp",
                standing,
                8,
                ui::tokens,
                ui::exact_tokens,
            ));
    }
    let skills = &window.derived.skills;
    if !skills.is_empty() {
        body = body
            .child(ui::heading("Skills in prompt"))
            .child(ui::note(format!(
                "{} skills. Est. tokens their catalog lines add to every request.",
                skills.len()
            )))
            .child(ui::breakdown(
                "skill",
                skills,
                8,
                ui::tokens,
                ui::exact_tokens,
            ));
    }
    let mcps = &window.derived.mcp;
    if !mcps.is_empty() {
        body = body
            .child(ui::heading("MCP servers in prompt"))
            .child(ui::note(format!(
                "{} servers. Est. tokens their tool catalogs add to every request.",
                mcps.len()
            )))
            .child(ui::breakdown("mcp", mcps, 8, ui::tokens, ui::exact_tokens));
    }
    body
}

// ---------------------------------------------------------------- workspace

fn workspace_overview(window: &PromptscopeWindow) -> Div {
    let bytes = window.derived.shown_bytes as i64;
    let mut body = v_stack().w_full().gap_3();
    body = body.child(
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .child(ui::stat_card(
                "kpi-ws-sessions",
                "Sessions",
                ui::grouped(window.shown.len() as i64),
                "Matching the current filters",
                None,
            ))
            .child(ui::stat_card(
                "kpi-ws-bytes",
                "Transcript size",
                ui::tokens(bytes),
                "Est. tokens (bytes ÷ 4)",
                Some(ui::exact_tokens(bytes)),
            )),
    );
    body.child(prompt_breakdowns(
        window,
        "No prompt data is cached for this workspace. Open a session to read its full transcript.",
    ))
}

pub(crate) fn workspace_page(
    window: &PromptscopeWindow,
    counts: &HashMap<String, usize>,
    cx: &mut Context<PromptscopeWindow>,
) -> AnyElement {
    let overview_body = ScrollArea::new("workspace-overview-scroll")
        .vertical()
        .track_scroll(&window.overview_scroll)
        .flex_1()
        .min_h(px(0.))
        .child(div().p_4().child(workspace_overview(window)));
    let overview = div()
        .size_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(pane_header("Overview", None))
        .child(overview_body);
    let sessions = session_list(window, counts, cx);
    if window.narrow {
        let entity = cx.entity().clone();
        let showing_overview = window.ws_view.as_ref() == "overview";
        let toggle = div()
            .flex_shrink_0()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(theme().border)
            .child(ns_ui::segmented(
                "ws-view",
                [
                    ("sessions", "Sessions", "scope"),
                    ("overview", "Overview", "grid"),
                ],
                window.ws_view.as_ref(),
                move |value, _, cx| {
                    let value = value.clone();
                    entity.update(cx, |this, cx| {
                        this.ws_view = value;
                        cx.notify();
                    });
                },
            ));
        return v_stack()
            .size_full()
            .min_h(px(0.))
            .child(toggle)
            .child(div().flex_1().min_h(px(0.)).child(if showing_overview {
                overview.into_any_element()
            } else {
                sessions
            }))
            .into_any_element();
    }
    div()
        .size_full()
        .flex_1()
        .min_h(px(0.))
        .min_w(px(0.))
        .child(ns_ui::fitted_split(
            "workspace-detail-split",
            320.,
            &[0.42, 0.58],
            vec![overview.into_any_element(), sessions.into_any_element()],
        ))
        .into_any_element()
}

// ------------------------------------------------------------------ session

/// Breadcrumb bar: back, where you are, and a one-line workspace summary.
fn session_bar(
    window: &PromptscopeWindow,
    session: &Session,
    cx: &mut Context<PromptscopeWindow>,
) -> Div {
    let palette = theme();
    let workspace = if session.cwd.is_empty() {
        scan::short_cwd("")
    } else {
        scan::short_cwd(&session.cwd)
    };
    let mut crumbs = vec![
        Crumb::new("overview", "Overview").icon(IconName::LayoutGrid),
        Crumb::new("workspace", ui::clip(&workspace, 28)).icon(IconName::Folder),
    ];
    let (title, _) = ui::display_title(session);
    crumbs.push(Crumb::new("session", ui::clip(&title, 24)));
    let entity = cx.entity().clone();
    let crumbs = Breadcrumb::new("trail", crumbs).on_select(move |level, _, _, cx| {
        entity.update(cx, |this, cx| {
            match level {
                0 => this.go_overview(),
                1 => this.back_to_workspace(),
                _ => return,
            }
            cx.notify();
        });
    });
    let back = IconButton::new("session-back", IconName::ArrowLeft)
        .variant(ButtonVariant::Ghost)
        .size(ControlSize::Sm)
        .tooltip("Back to workspace sessions")
        .on_click(cx.listener(|this, _, _, cx| {
            this.back_to_workspace();
            cx.notify();
        }));
    let mut bar = div()
        .h(px(40.))
        .flex_shrink_0()
        .px_3()
        .flex()
        .items_center()
        .gap_2()
        .border_b_1()
        .border_color(palette.border)
        .child(back);
    bar = if window.narrow {
        bar.child(
            div()
                .flex_1()
                .min_w(px(0.))
                .truncate()
                .text_xs()
                .text_color(palette.muted)
                .child(format!("Sessions in {workspace}")),
        )
    } else {
        bar.child(div().flex_1().min_w(px(0.)).overflow_hidden().child(crumbs))
    };
    if !window.narrow {
        let bytes = window.derived.shown_bytes;
        bar = bar.child(
            div()
                .flex_shrink_0()
                .text_xs()
                .text_color(palette.muted)
                .child(format!(
                    "Workspace: {} · {} est. tokens",
                    ui::plural(window.shown.len(), "session"),
                    ui::tokens(bytes as i64)
                )),
        );
    }
    bar
}

pub(crate) fn session_page(
    window: &PromptscopeWindow,
    counts: &HashMap<String, usize>,
    cx: &mut Context<PromptscopeWindow>,
) -> AnyElement {
    let Some(session) = selected_session(window) else {
        return div()
            .p_4()
            .child(awareness(
                "This session is no longer in the library. Rescan, or pick another.",
            ))
            .into_any_element();
    };
    let bar = session_bar(window, &session, cx);
    let detail = session_detail_pane(window, &session, cx);
    let main = if window.narrow {
        detail
    } else {
        let list = session_list(window, counts, cx);
        div()
            .size_full()
            .min_w(px(0.))
            .min_h(px(0.))
            .child(ns_ui::fitted_split(
                "workspace-session-split",
                ns_ui::MIN_PANE,
                &[0.3, 0.7],
                vec![list.into_any_element(), detail.into_any_element()],
            ))
            .into_any_element()
    };
    v_stack()
        .size_full()
        .min_h(px(0.))
        .min_w(px(0.))
        .child(bar)
        .child(div().flex_1().min_h(px(0.)).min_w(px(0.)).child(main))
        .into_any_element()
}

fn session_detail_pane(
    window: &PromptscopeWindow,
    session: &Session,
    cx: &mut Context<PromptscopeWindow>,
) -> AnyElement {
    let position = window
        .shown
        .iter()
        .position(|&index| window.sessions[index].id == session.id);
    let total = window.shown.len();
    let nav = |id: &'static str, glyph: IconName, tip: &'static str, delta: isize, off: bool| {
        IconButton::new(id, glyph)
            .variant(ButtonVariant::Ghost)
            .size(ControlSize::Sm)
            .tooltip(tip)
            .disabled(off)
            .on_click(cx.listener(move |this, _, _, cx| this.step(delta, cx)))
    };
    let mut head = div()
        .h(px(40.))
        .flex_shrink_0()
        .px_3()
        .flex()
        .items_center()
        .gap_2()
        .border_b_1()
        .border_color(theme().border)
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .child(div().w(px(3.)).h(px(16.)).rounded_sm().bg(theme().accent))
        .child("Session")
        .child(div().flex_1());
    if let Some(position) = position {
        head = head
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::NORMAL)
                    .text_color(theme().muted)
                    .child(format!(
                        "{} of {}",
                        ui::grouped(position as i64 + 1),
                        ui::grouped(total as i64)
                    )),
            )
            .child(nav(
                "session-prev",
                IconName::ChevronLeft,
                "Previous session (Up)",
                -1,
                position == 0,
            ))
            .child(nav(
                "session-next",
                IconName::ChevronRight,
                "Next session (Down)",
                1,
                position + 1 >= total,
            ));
    }

    let mut page = v_stack().w_full().min_w(px(0.)).gap_4();
    page = page.child(convo::header(window, session, cx));
    let loading = window.report.starts_with("Reading");
    if !window.report_error.is_empty() {
        page = page.child(report_error(&window.report_error));
    } else if loading {
        page = page
            .child(working_row("report-wait", "Reading analysis…"))
            .child(skeleton_list("report-skeleton", 6));
    } else {
        page = page.child(charts(window, cx));
        page = page.child(prompt_section(window, cx));
    }
    let scroll = ScrollArea::new("session-detail-scroll")
        .vertical()
        .track_scroll(&window.session_detail_scroll)
        .size_full()
        .child(div().p_4().child(page));
    // Past the header the tab bar is pinned to the top of the pane, so a long
    // conversation never leaves it behind.
    let pinned = window.report_error.is_empty()
        && !window.report.starts_with("Reading")
        && !window.trajectory.is_empty()
        && f32::from(window.session_detail_scroll.offset().y) < -170.;
    let body = div()
        .relative()
        .flex_1()
        .min_h(px(0.))
        .child(scroll)
        .children(pinned.then(|| {
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .child(convo::tab_row("trail-tabs-pinned", window, cx))
        }));
    div()
        .size_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(theme().editor)
        .child(head)
        .child(body)
        .into_any_element()
}

fn report_error(reason: &str) -> Div {
    let palette = theme();
    v_stack()
        .w_full()
        .gap_1()
        .p_3()
        .rounded_md()
        .bg(palette.err_bg)
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.err)
                .child("Could not read this session"),
        )
        .child(
            div()
                .text_xs()
                .line_height(px(18.))
                .text_color(palette.text)
                .child(reason.to_string()),
        )
        .child(
            div()
                .text_xs()
                .text_color(palette.muted)
                .child("The transcript may be missing, still being written, or in a format promptscope does not know. Rescan to try again."),
        )
}

// ------------------------------------------------------------- session list

pub(crate) fn session_list(
    window: &PromptscopeWindow,
    counts: &HashMap<String, usize>,
    cx: &mut Context<PromptscopeWindow>,
) -> AnyElement {
    let palette = theme();
    let matched = window.shown.len();
    let query = &window.query_input;
    let entity = cx.entity().clone();
    let focus = window.list_focus.clone();
    let list = uniform_list("sessions", matched, move |range, _, cx| {
        let row_entity = entity.clone();
        let row_focus = focus.clone();
        entity.update(cx, move |this, _| {
            let mut rows = Vec::with_capacity(range.len());
            for index in range {
                let Some(session) = this
                    .shown
                    .get(index)
                    .and_then(|slot| this.sessions.get(*slot))
                else {
                    continue;
                };
                let picked = this.selected.as_deref() == Some(session.id.as_str());
                rows.push(session_row(session, index, picked, &row_focus, &row_entity));
            }
            rows
        })
    })
    .track_scroll(&window.session_list_scroll)
    .flex_1()
    .min_h(px(0.))
    .w_full();
    div()
        .id("session-list-pane")
        .track_focus(&window.list_focus)
        .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
            let delta = match ns_ui::keys::plain_key(&event.keystroke) {
                Some("down") => 1,
                Some("up") => -1,
                _ => return,
            };
            let selected = this.selected.clone();
            this.step(delta, cx);
            if this.selected != selected {
                cx.stop_propagation();
            }
        }))
        .size_full()
        .flex()
        .flex_col()
        .min_w(px(0.))
        .min_h(px(0.))
        .overflow_hidden()
        .child(
            div()
                .h(px(40.))
                .flex_shrink_0()
                .px_3()
                .flex()
                .items_center()
                .gap_2()
                .border_b_1()
                .border_color(palette.border)
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(div().w(px(3.)).h(px(16.)).rounded_sm().bg(palette.accent))
                .child(ui::plural(matched, "session")),
        )
        .child(
            div()
                .flex_shrink_0()
                .px_3()
                .py_2()
                .child(div().w_full().child(Input::new(query))),
        )
        .child(source_chips(window, counts, cx))
        .child(session_notice(window, matched, cx))
        .child(list)
        .into_any_element()
}

/// One row of the virtualized session list. Height is exactly `ROW_HEIGHT`, so
/// `uniform_list` can place rows it has not built.
fn session_row(
    session: &Session,
    index: usize,
    picked_row: bool,
    focus: &FocusHandle,
    entity: &Entity<PromptscopeWindow>,
) -> AnyElement {
    let palette = theme();
    let (title, dim) = ui::display_title(session);
    let meta = ui::row_meta(session);
    let id = session.id.clone();
    let source = session.source.clone();
    let focus = focus.clone();
    let entity = entity.clone();
    div()
        .id(SharedString::from(format!("sess-{index}")))
        .role(Role::ListItem)
        .aria_selected(picked_row)
        .aria_label(SharedString::from(format!("{title}, {meta}")))
        .h(px(ROW_HEIGHT))
        .w_full()
        .px_2()
        .flex()
        .items_center()
        .gap_2()
        .rounded_sm()
        .cursor_pointer()
        .overflow_hidden()
        .border_l_2()
        .border_color(if picked_row {
            gpui::Hsla::from(palette.accent)
        } else {
            gpui::transparent_black()
        })
        .when(picked_row, |row| row.bg(palette.selected))
        .when(!picked_row, |row| {
            row.hover(|style| style.bg(palette.hover))
        })
        .child(icon(agent_mark(&source)))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .child(
                    div()
                        .truncate()
                        .text_sm()
                        .line_height(px(20.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if dim { palette.muted } else { palette.text })
                        .child(title),
                )
                .child(
                    div()
                        .truncate()
                        .text_xs()
                        .line_height(px(16.))
                        .text_color(palette.muted)
                        .child(meta),
                ),
        )
        .on_click(move |_, window, cx| {
            focus.focus(window, cx);
            let id = id.clone();
            entity.update(cx, |this, cx| this.open(id, cx));
        })
        .into_any_element()
}

/// One scrollable row of source chips. Single-select, logo first, then name and count.
fn source_chips(
    window: &PromptscopeWindow,
    counts: &HashMap<String, usize>,
    cx: &mut Context<PromptscopeWindow>,
) -> impl IntoElement + use<> {
    let total: usize = counts.values().copied().sum();
    let selected = window.source.as_deref().unwrap_or("all");
    let entity = cx.entity().clone();
    let mut chips = Vec::new();
    let mut add_chip = |id: &'static str, label: String, count: usize, logo: &'static str| {
        let on = selected == id;
        let source = (id != "all").then(|| id.to_string());
        let entity = entity.clone();
        let palette = theme();
        let foreground = if on {
            palette.accent_ink
        } else {
            palette.muted
        };
        let text = format!("{label} {}", ui::grouped(count as i64));
        chips.push(
            div()
                .id(SharedString::from(format!("source-chip-{id}")))
                .role(Role::RadioButton)
                .aria_selected(on)
                .aria_label(SharedString::from(text.clone()))
                .tab_index(0)
                .focus_ring(cx)
                .cursor_pointer()
                .flex_shrink_0()
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(move |_, _, cx| {
                    let source = source.clone();
                    entity.update(cx, |this, cx| {
                        this.set_source(source);
                        cx.notify();
                    });
                })
                .flex()
                .items_center()
                .gap_2()
                .h(px(30.))
                .px_3()
                .rounded_full()
                .border_1()
                .border_color(if on { palette.accent } else { palette.border })
                .bg(if on { palette.accent } else { palette.panel })
                .text_color(foreground)
                .font_weight(if on {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .child(icon_tinted(logo, foreground))
                .child(div().text_xs().whitespace_nowrap().child(text)),
        );
    };
    add_chip("all", "All".to_string(), total, "scope");
    for (id, label) in AGENTS {
        let count = counts.get(*id).copied().unwrap_or(0);
        if count > 0 || window.source.as_deref() == Some(*id) {
            add_chip(id, (*label).to_string(), count, agent_mark(id));
        }
    }
    div()
        .id("source-chips")
        .flex_shrink_0()
        .px_3()
        .pb_2()
        .flex()
        .gap_2()
        .overflow_x_scroll()
        .border_b_1()
        .border_color(theme().border)
        .children(chips)
}

/// Why the list has no rows, or what a search that misses is hiding.
fn session_notice(
    window: &PromptscopeWindow,
    shown: usize,
    cx: &mut Context<PromptscopeWindow>,
) -> Div {
    if shown > 0 || (window.busy && window.sessions.is_empty()) {
        return div();
    }
    let query = window.query.trim();
    let (text, can_clear) = if window.sessions.is_empty() {
        (
            "No sessions on disk yet. Rescan after an agent writes a transcript.".to_string(),
            false,
        )
    } else if !query.is_empty() {
        (
            format!(
                "No sessions match \u{201c}{}\u{201d}. Search covers title, workspace, id, model, and agent.",
                ui::clip(query, 40)
            ),
            true,
        )
    } else if window.hide_missing_workspaces {
        (
            "No sessions left for this filter. Change the source or workspace, or show temporary, subagent, or missing workspaces in Settings."
                .to_string(),
            false,
        )
    } else {
        (
            "No sessions left for this filter. Change the source or workspace, or show temporary and subagent sessions in Settings."
                .to_string(),
            false,
        )
    };
    let mut notice = v_stack().px_3().py_2().gap_2().child(awareness(text));
    if can_clear {
        notice = notice.child(div().child(quiet_button(
            "clear-search",
            "search",
            "Clear search",
            cx.listener(|this, _, _, cx| {
                this.query_input
                    .update(cx, |input, cx| input.set_text("", cx));
                this.query.clear();
                this.refilter();
                cx.notify();
            }),
        )));
    }
    notice
}
