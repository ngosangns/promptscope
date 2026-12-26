//! The window's pages: library overview, workspace, and session. A selected
//! session is the primary surface (narrow list + wide detail); the workspace
//! overview is one breadcrumb away.

use std::collections::HashMap;

use gpui::{
    AnyElement, App, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Task, WeakEntity, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::breadcrumb::{Breadcrumb, BreadcrumbItem};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::description_list::DescriptionList;
use gpui_kit::component::empty::{Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle};
use gpui_kit::component::input::Input;
use gpui_kit::component::list::{List, ListDelegate, ListItem, ListState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IndexPath, Sizable as _, h_flex, v_flex,
};

use crate::scan::Session;
use crate::{AGENTS, PromptscopeWindow, convo, scan, trail, ui};

/// Narrowest the session list is drawn beside the detail.
pub(crate) const LIST_WIDTH: f32 = 280.;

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
        overview_page(window, cx)
    }
}

/// A page's title bar: what it is, then its actions.
fn page_bar(title: impl IntoElement, cx: &App) -> Div {
    h_flex()
        .w_full()
        .flex_shrink_0()
        .px_4()
        .py_2()
        .gap_2()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_semibold()
                .child(title),
        )
}

/// A spinner with what it waits for, over placeholder rows.
pub(crate) fn loading(label: &'static str, rows: usize) -> Div {
    let mut body = v_flex().w_full().gap_2().p_4().child(
        h_flex()
            .gap_2()
            .child(Spinner::new())
            .child(div().text_sm().child(label)),
    );
    for _ in 0..rows {
        body = body.child(Skeleton::new().h_6().w_full());
    }
    body
}

/// A stock empty state.
pub(crate) fn empty(title: &'static str, text: impl Into<SharedString>) -> Empty {
    Empty::new().header(
        EmptyHeader::new()
            .title(EmptyTitle::new().child(title))
            .description(EmptyDescription::new().child(text.into())),
    )
}

// ----------------------------------------------------------------- overview

/// The page's headline figures: one stock row each, so every row is as wide as
/// the page.
fn stats() -> DescriptionList {
    DescriptionList::vertical().columns(1)
}

/// A figure and what it counts.
fn stat(value: String, caption: impl Into<SharedString>, cx: &App) -> AnyElement {
    v_flex()
        .w_full()
        .min_w_0()
        .child(div().text_2xl().font_semibold().child(value))
        .child(ui::note(caption, cx))
        .into_any_element()
}

/// What the shown sessions' requests carry, and how many of them that covers.
fn standing_stat(window: &PromptscopeWindow, cx: &App) -> AnyElement {
    let total: i64 = window
        .derived
        .standing
        .iter()
        .map(|(_, bytes)| *bytes)
        .sum();
    if total == 0 {
        return stat("\u{2014}".into(), nothing_measured(window), cx);
    }
    let shown = window.shown.len();
    let measured = window.derived.measured;
    let covered = if measured < shown {
        format!(
            "{} of {}",
            ui::grouped(measured as i64),
            ui::plural(shown, "session")
        )
    } else {
        ui::plural(shown, "session")
    };
    let more = if window.measuring && measured < shown {
        ", still measuring"
    } else {
        ""
    };
    stat(
        ui::tokens(total),
        format!("{}, summed over {covered}{more}", ui::exact_tokens(total)),
        cx,
    )
}

/// Why the prompt totals are empty.
fn nothing_measured(window: &PromptscopeWindow) -> &'static str {
    if window.shown.is_empty() {
        "No session matches the filters."
    } else if window.measuring && window.derived.measured < window.shown.len() {
        "Measuring the sessions\u{2026}"
    } else {
        "The agents shown here do not record their standing prompt."
    }
}

fn shown_caption(hide_noise: bool, hide_missing: bool) -> &'static str {
    match (hide_noise, hide_missing) {
        (true, true) => "Hidden: temporary, subagent, and missing workspaces",
        (true, false) => "Hidden: temporary & subagent sessions",
        (false, true) => "Hidden: workspaces that are not on disk",
        (false, false) => "Includes temporary & subagent sessions",
    }
}

fn rescan_button(window: &PromptscopeWindow, cx: &mut Context<PromptscopeWindow>) -> Button {
    Button::new("rescan")
        .small()
        .outline()
        .icon(IconName::RefreshCw)
        .label("Rescan")
        .loading(window.jobs.scanning())
        .on_click(cx.listener(|this, _, _, cx| this.scan(cx)))
}

fn overview_page(window: &PromptscopeWindow, cx: &mut Context<PromptscopeWindow>) -> AnyElement {
    let bar = page_bar("Overview", cx).child(rescan_button(window, cx));
    let content = if window.sessions.is_empty() {
        empty(
            "No sessions on disk yet",
            "Rescan after an agent writes a transcript.",
        )
        .content(EmptyContent::new().child(rescan_button(window, cx)))
        .into_any_element()
    } else {
        let skipped = if window.skipped > 0 {
            format!(
                "{} left out: empty or unreadable",
                ui::plural(window.skipped as usize, "session")
            )
        } else {
            "All readable sessions".to_string()
        };
        let mut body = v_flex().w_full().p_4().gap_3().child(
            stats()
                .item(
                    "Sessions on disk",
                    stat(ui::grouped(window.sessions.len() as i64), skipped, cx),
                    1,
                )
                .item(
                    "Sessions shown",
                    stat(
                        ui::grouped(window.shown.len() as i64),
                        shown_caption(window.hide_noise, window.hide_missing_workspaces),
                        cx,
                    ),
                    1,
                )
                .item("Standing prompt", standing_stat(window, cx), 1),
        );
        let sources = &window.derived.agent_breakdown;
        if !sources.is_empty() {
            body = body
                .child(ui::heading("Sessions by agent"))
                .child(ui::breakdown(
                    "src",
                    sources,
                    8,
                    ui::grouped,
                    |n| ui::plural(n as usize, "session"),
                    cx,
                ));
        }
        if !window.notes.is_empty() {
            body = body
                .child(ui::heading("Scan notes"))
                .child(ui::note(window.notes.clone(), cx));
        }
        body.child(prompt_breakdowns(window, cx)).into_any_element()
    };
    v_flex()
        .size_full()
        .child(bar)
        .child(
            div()
                .id("overview-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&window.overview_scroll)
                .child(content),
        )
        .into_any_element()
}

/// Components, skills, and MCP servers summed over the sessions in view.
fn prompt_breakdowns(window: &PromptscopeWindow, cx: &App) -> Div {
    let mut body = v_flex().w_full().gap_2();
    let standing = &window.derived.standing;
    body = body.child(ui::heading("Prompt components"));
    if standing.is_empty() {
        body = body.child(ui::note(nothing_measured(window), cx));
    } else {
        body = body
            .child(ui::note(
                "What every request carries before the conversation starts. Est. tokens (bytes ÷ 4).",
                cx,
            ))
            .child(ui::breakdown(
                "comp",
                standing,
                8,
                ui::tokens,
                ui::exact_tokens,
                cx,
            ));
    }
    let skills = &window.derived.skills;
    if !skills.is_empty() {
        body = body
            .child(ui::heading("Skills in prompt"))
            .child(ui::note(
                format!(
                    "{} skills. Est. tokens their catalog lines add to every request.",
                    skills.len()
                ),
                cx,
            ))
            .child(ui::breakdown(
                "skill",
                skills,
                8,
                ui::tokens,
                ui::exact_tokens,
                cx,
            ));
    }
    let mcps = &window.derived.mcp;
    if !mcps.is_empty() {
        body = body
            .child(ui::heading("MCP servers in prompt"))
            .child(ui::note(
                format!(
                    "{} servers. Est. tokens their tool catalogs add to every request.",
                    mcps.len()
                ),
                cx,
            ))
            .child(ui::breakdown(
                "mcp",
                mcps,
                8,
                ui::tokens,
                ui::exact_tokens,
                cx,
            ));
    }
    body
}

// ---------------------------------------------------------------- workspace

fn workspace_overview(window: &PromptscopeWindow, cx: &App) -> Div {
    let bytes = window.derived.shown_bytes as i64;
    v_flex()
        .w_full()
        .p_4()
        .gap_3()
        .child(
            stats()
                .item(
                    "Sessions",
                    stat(
                        ui::grouped(window.shown.len() as i64),
                        "Matching the current filters",
                        cx,
                    ),
                    1,
                )
                .item(
                    "Transcript size",
                    stat(ui::tokens(bytes), ui::exact_tokens(bytes), cx),
                    1,
                )
                .item("Standing prompt", standing_stat(window, cx), 1),
        )
        .child(prompt_breakdowns(window, cx))
}

/// The open workspace's path, as the page names it.
pub(crate) fn workspace_title(cwd: &str) -> String {
    if cwd.is_empty() {
        "(no workspace)".into()
    } else {
        ns_ui::display_path(cwd)
    }
}

fn workspace_page(
    window: &PromptscopeWindow,
    counts: &HashMap<String, usize>,
    cx: &mut Context<PromptscopeWindow>,
) -> AnyElement {
    let title = workspace_title(window.workspace.as_deref().unwrap_or(""));
    let bar = page_bar(ui::tip("workspace-path", title.clone(), title.clone()), cx)
        .child(rescan_button(window, cx));
    let overview = div()
        .id("workspace-overview-scroll")
        .size_full()
        .overflow_y_scroll()
        .track_scroll(&window.overview_scroll)
        .child(workspace_overview(window, cx));
    let sessions = session_list(window, counts, cx);
    let body = if window.narrow {
        let showing_overview = window.ws_view.as_ref() == "overview";
        let toggle = TabBar::new("ws-view")
            .segmented()
            .selected_index(usize::from(showing_overview))
            .child(Tab::new().label("Sessions"))
            .child(Tab::new().label("Overview"))
            .on_click(cx.listener(|this, index: &usize, _, cx| {
                this.ws_view = if *index == 0 { "sessions" } else { "overview" }.into();
                cx.notify();
            }));
        v_flex()
            .size_full()
            .child(div().flex_shrink_0().px_3().py_2().child(toggle))
            .child(div().flex_1().min_h_0().child(if showing_overview {
                overview.into_any_element()
            } else {
                sessions
            }))
            .into_any_element()
    } else {
        h_resizable("workspace-split")
            .child(
                resizable_panel()
                    .size(px(window.content_width * 0.45))
                    .size_range(px(LIST_WIDTH)..px(2000.))
                    .child(overview),
            )
            .child(
                resizable_panel()
                    .size_range(px(LIST_WIDTH)..px(2000.))
                    .child(sessions),
            )
            .into_any_element()
    };
    v_flex()
        .size_full()
        .child(bar)
        .child(div().flex_1().min_h_0().child(body))
        .into_any_element()
}

// ------------------------------------------------------------------ session

/// Breadcrumb bar: back, where you are, and the position among the sessions.
fn session_bar(
    window: &PromptscopeWindow,
    session: &Session,
    cx: &mut Context<PromptscopeWindow>,
) -> Div {
    let workspace = scan::short_cwd(&session.cwd);
    let (title, _) = ui::display_title(session);
    let entity = cx.entity();
    let go_overview = entity.clone();
    let crumbs = Breadcrumb::new()
        .id("trail")
        .child(BreadcrumbItem::new("Overview").on_click(move |_, _, cx| {
            go_overview.update(cx, |this, cx| {
                this.go_overview();
                cx.notify();
            });
        }))
        .child(
            BreadcrumbItem::new(ui::clip(&workspace, if window.narrow { 16 } else { 28 }))
                .on_click(move |_, _, cx| {
                    entity.update(cx, |this, cx| {
                        this.back_to_workspace();
                        cx.notify();
                    });
                }),
        )
        .child(BreadcrumbItem::new(ui::clip(
            &title,
            if window.narrow { 16 } else { 32 },
        )));
    let mut bar = h_flex()
        .w_full()
        .flex_shrink_0()
        .px_3()
        .py_2()
        .gap_2()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            Button::new("session-back")
                .small()
                .ghost()
                .icon(IconName::ArrowLeft)
                .tooltip("Back to workspace sessions")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.back_to_workspace();
                    cx.notify();
                })),
        )
        .child(div().flex_1().min_w_0().overflow_hidden().child(crumbs));
    let position = window
        .shown
        .iter()
        .position(|&index| window.sessions[index].id == session.id);
    if let Some(position) = position {
        let total = window.shown.len();
        let step =
            |id: &'static str, icon: IconName, tip: &'static str, delta: isize, off: bool| {
                Button::new(id)
                    .small()
                    .ghost()
                    .icon(icon)
                    .tooltip(tip)
                    .disabled(off)
                    .on_click(cx.listener(move |this, _, _, cx| this.step(delta, cx)))
            };
        bar = bar
            .child(ui::note(
                format!(
                    "{} of {}",
                    ui::grouped(position as i64 + 1),
                    ui::grouped(total as i64)
                ),
                cx,
            ))
            .child(step(
                "session-prev",
                IconName::ChevronUp,
                "Previous session (Up)",
                -1,
                position == 0,
            ))
            .child(step(
                "session-next",
                IconName::ChevronDown,
                "Next session (Down)",
                1,
                position + 1 >= total,
            ));
    }
    bar
}

fn session_page(
    window: &PromptscopeWindow,
    counts: &HashMap<String, usize>,
    cx: &mut Context<PromptscopeWindow>,
) -> AnyElement {
    let Some(session) = selected_session(window) else {
        return empty(
            "Session not found",
            "This session is no longer in the library. Rescan, or pick another.",
        )
        .into_any_element();
    };
    let bar = session_bar(window, &session, cx);
    let detail = session_detail_pane(window, &session, cx);
    let main = if !window.split() {
        detail
    } else {
        let list = session_list(window, counts, cx);
        h_resizable("session-split")
            .child(
                resizable_panel()
                    .size(px(window.list_width()))
                    .size_range(px(LIST_WIDTH)..px(560.))
                    .child(list),
            )
            .child(resizable_panel().child(detail))
            .into_any_element()
    };
    v_flex()
        .size_full()
        .child(bar)
        .child(div().flex_1().min_h_0().min_w_0().child(main))
        .into_any_element()
}

fn session_detail_pane(
    window: &PromptscopeWindow,
    session: &Session,
    cx: &mut Context<PromptscopeWindow>,
) -> AnyElement {
    let mut page = v_flex().w_full().min_w_0().p_4().gap_4();
    page = page.child(convo::header(window, session, cx));
    let loading_report = window.report.starts_with("Reading");
    if !window.report_error.is_empty() {
        page = page.child(report_error(&window.report_error, cx));
    } else if loading_report {
        page = page.child(loading("Reading analysis…", 6));
    } else if window.trajectory.is_empty() {
        page = page
            .child(ui::heading("Conversation"))
            .child(ui::note(
                "This log recorded no events, so there is no conversation or timeline to show. The prompt breakdown below still applies.",
                cx,
            ))
            .child(trail::prompt_section(window, cx));
    } else {
        page = page
            .child(trail::summary(window, cx))
            .child(convo::tab_row("trail-tabs", window, cx))
            .child(trail::panel(window, cx))
            .child(trail::prompt_section(window, cx));
    }
    let scroll = div()
        .id("session-detail-scroll")
        .size_full()
        .overflow_y_scroll()
        .track_scroll(&window.session_detail_scroll)
        .child(page);
    // Past the header the tab bar is pinned to the top of the pane, so a long
    // conversation never leaves it behind.
    let pinned = window.report_error.is_empty()
        && !loading_report
        && !window.trajectory.is_empty()
        && f32::from(window.session_detail_scroll.offset().y) < -170.;
    div()
        .relative()
        .size_full()
        .min_w_0()
        .child(scroll)
        .when(pinned, |pane| {
            pane.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .px_4()
                    .bg(cx.theme().background)
                    .child(convo::tab_row("trail-tabs-pinned", window, cx)),
            )
        })
        .into_any_element()
}

fn report_error(reason: &str, cx: &mut Context<PromptscopeWindow>) -> Div {
    v_flex()
        .w_full()
        .gap_1()
        .child(
            Alert::error("report-error", reason.to_string()).title("Could not read this session"),
        )
        .child(ui::note(
            "The transcript may be missing, still being written, or in a format promptscope does not know. Rescan to try again.",
            cx,
        ))
}

// ------------------------------------------------------------- session list

/// The Kit list's view of the shown sessions. It reads rows from the window
/// only as they are drawn, so a library of thousands costs a screenful.
pub(crate) struct SessionRows {
    pub(crate) window: WeakEntity<PromptscopeWindow>,
    pub(crate) count: usize,
    pub(crate) selected: Option<IndexPath>,
}

impl SessionRows {
    fn session<'a>(&self, row: usize, cx: &'a App) -> Option<&'a Session> {
        let window = self.window.upgrade()?.read(cx);
        window
            .shown
            .get(row)
            .and_then(|&slot| window.sessions.get(slot))
    }
}

impl ListDelegate for SessionRows {
    type Item = ListItem;

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.count
    }

    fn perform_search(
        &mut self,
        _: &str,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> Task<()> {
        Task::ready(())
    }

    fn item_accessibility_label(&self, ix: IndexPath, cx: &App) -> Option<SharedString> {
        let session = self.session(ix.row, cx)?;
        let (title, _) = ui::display_title(session);
        Some(format!("{title}, {}", ui::row_meta(session)).into())
    }

    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let session = self.session(ix.row, cx)?;
        let (title, dim) = ui::display_title(session);
        let meta = ui::row_meta(session);
        let icon = ui::agent_icon(&session.source);
        let muted = cx.theme().muted_foreground;
        Some(
            ListItem::new(ix)
                .selected(self.selected == Some(ix))
                .py_1()
                .child(
                    h_flex().w_full().gap_2().child(icon).child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .w_full()
                                    .truncate()
                                    .text_sm()
                                    .font_medium()
                                    .when(dim, |title| title.text_color(muted))
                                    .child(title),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .truncate()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(meta),
                            ),
                    ),
                ),
        )
    }

    fn set_selected_index(
        &mut self,
        ix: Option<IndexPath>,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) {
        self.selected = ix;
        cx.notify();
    }
}

fn session_list(
    window: &PromptscopeWindow,
    counts: &HashMap<String, usize>,
    cx: &mut Context<PromptscopeWindow>,
) -> AnyElement {
    let matched = window.shown.len();
    v_flex()
        .size_full()
        .min_w_0()
        .min_h_0()
        .child(
            div()
                .flex_shrink_0()
                .px_3()
                .py_2()
                .child(Input::new(&window.query_input).cleanable(true)),
        )
        .child(source_filter(window, counts, cx))
        .child(
            div()
                .flex_shrink_0()
                .px_3()
                .py_1()
                .child(ui::note(ui::plural(matched, "session"), cx)),
        )
        .children(session_notice(window, matched, cx))
        .child(
            div()
                .flex_1()
                .min_h_0()
                .child(List::new(&window.list).p_1()),
        )
        .into_any_element()
}

/// The source filter: every agent with sessions, single choice, from a stock
/// dropdown so no label is ever cut.
fn source_filter(
    window: &PromptscopeWindow,
    counts: &HashMap<String, usize>,
    cx: &mut Context<PromptscopeWindow>,
) -> impl IntoElement {
    let total: usize = counts.values().copied().sum();
    let picked = window.source.clone();
    let mut choices = vec![(None, format!("All agents {}", ui::grouped(total as i64)))];
    for (id, label) in AGENTS {
        let count = counts.get(*id).copied().unwrap_or(0);
        if count > 0 || picked.as_deref() == Some(*id) {
            choices.push((Some(*id), format!("{label} {}", ui::grouped(count as i64))));
        }
    }
    let current = choices
        .iter()
        .find(|(id, _)| *id == picked.as_deref())
        .map_or_else(String::new, |(_, label)| label.clone());
    let entity = cx.entity();
    let mut button = Button::new("source-filter")
        .small()
        .outline()
        .w_full()
        .label(current)
        .dropdown_caret(true);
    if let Some(id) = picked.as_deref() {
        button = button.icon(ui::agent_icon(id));
    }
    div()
        .flex_shrink_0()
        .px_3()
        .child(button.dropdown_menu(move |menu, _, _| {
            choices.iter().fold(
                menu.scrollable(true).max_h(px(360.)),
                |menu, (id, label)| {
                    let entity = entity.clone();
                    let id = *id;
                    menu.item(
                        PopupMenuItem::new(label.clone())
                            .checked(id == picked.as_deref())
                            .on_click(move |_, _, cx| {
                                entity.update(cx, |this, cx| {
                                    this.set_source(id.map(str::to_string));
                                    cx.notify();
                                });
                            }),
                    )
                },
            )
        }))
}

/// Why the list has no rows, or what a search that misses is hiding.
fn session_notice(
    window: &PromptscopeWindow,
    shown: usize,
    cx: &mut Context<PromptscopeWindow>,
) -> Option<Empty> {
    if shown > 0 || (window.jobs.scanning() && window.sessions.is_empty()) {
        return None;
    }
    let query = window.query.trim();
    if window.sessions.is_empty() {
        return Some(empty(
            "No sessions on disk yet",
            "Rescan after an agent writes a transcript.",
        ));
    }
    if !query.is_empty() {
        let notice = empty(
            "No matching session",
            format!(
                "Nothing matches \u{201c}{}\u{201d}. Search covers title, workspace, id, model, and agent.",
                ui::clip(query, 40)
            ),
        );
        return Some(
            notice.content(
                EmptyContent::new().child(
                    Button::new("clear-search")
                        .small()
                        .outline()
                        .label("Clear search")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.query_input
                                .update(cx, |input, cx| input.set_value("", window, cx));
                            this.query.clear();
                            this.refilter();
                            cx.notify();
                        })),
                ),
            ),
        );
    }
    Some(empty(
        "No sessions for this filter",
        if window.hide_missing_workspaces {
            "Change the source or workspace, or show temporary, subagent, or missing workspaces in Settings."
        } else {
            "Change the source or workspace, or show temporary and subagent sessions in Settings."
        },
    ))
}
