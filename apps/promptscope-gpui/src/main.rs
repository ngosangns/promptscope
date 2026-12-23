//! Promptscope's window. The library index, filters, tax cache, reveal, and
//! copy live here. `promptscope report` still writes the per-session analysis.

#[cfg(test)]
mod bench;
mod convo;
mod live;
mod panel;
#[cfg(feature = "devtools")]
mod perf;
mod replay;
mod scan;
mod settings;
mod tray;
mod ui;
mod views;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{
    Context, Entity, FocusHandle, IntoElement, PromptButton, PromptLevel, Render, ScrollHandle,
    ScrollStrategy, SharedString, Subscription, UniformListScrollHandle, Window, div, prelude::*,
    px,
};
use std::rc::Rc;

use ely_gpui_component::charts::{AreaChart, Series};
use ely_gpui_component::data_display::{DescriptionList, Tone};
use ely_gpui_component::debug::{Span, TimelineProfiler};
use ely_gpui_component::feedback::{ToastViewport, Toaster};
use ely_gpui_component::forms::{Choice, InputEvent, Select, Switch, TextInput};
use ely_gpui_component::layout::{ScrollArea, h_stack, v_stack};
use ely_gpui_component::lists::ListItem;
use ely_gpui_component::navigation::Tabs;
use ely_gpui_component::primitives::{Severity, Tooltip};
use ely_gpui_component::tables::{Cell, Column, DataTable, Row};
use ely_gpui_component::theme::Density;
use ns_ui::{
    awareness, button, chrome_full_height, icon, loading_pane, nav_row, notify, quiet_button,
    section_label, settings_rail, side_column, text_block, theme, working_row,
};
use scan::{Digest, Library, STANDING_LABELS, Session};
use serde_json::Value;
#[cfg(feature = "devtools")]
use serde_json::json;

use crate::live::{LiveCenter, LiveTarget, WindowMemory};

pub(crate) const AGENTS: &[(&str, &str)] = &[
    ("grok", "Grok"),
    ("kiro-ide", "Kiro"),
    ("kiro-cli", "Kiro CLI"),
    ("omp", "OMP"),
    ("pi", "Pi"),
    ("devin", "Devin"),
    ("dsh", "DSH"),
    ("claude-code", "Claude Code"),
    ("codex", "Codex"),
    ("cursor", "Cursor"),
    ("qoder-cli", "Qoder CLI"),
    ("qoder-ide", "Qoder IDE"),
];

/// The digest cache keyed by session id, plus each session's resolved slot so
/// the tax passes never re-hash the ids. `slots` is parallel to the session
/// list and is built once, when the library loads.
#[derive(Default)]
pub(crate) struct Digests {
    list: Vec<Digest>,
    by_id: HashMap<String, u32>,
    slots: Vec<Option<u32>>,
}

impl Digests {
    pub(crate) fn new(by_id: HashMap<String, Digest>, sessions: &[Session]) -> Self {
        let mut list = Vec::with_capacity(by_id.len());
        let mut index: HashMap<String, u32> = HashMap::with_capacity(by_id.len());
        for (id, digest) in by_id {
            index.insert(id, list.len() as u32);
            list.push(digest);
        }
        let slots = sessions
            .iter()
            .map(|session| index.get(&session.id).copied())
            .collect();
        Self {
            list,
            by_id: index,
            slots,
        }
    }

    pub(crate) fn get(&self, id: &str) -> Option<&Digest> {
        let slot = *self.by_id.get(id)?;
        self.list.get(slot as usize)
    }

    /// The digest of the session sitting at `index` in the session list.
    #[inline]
    pub(crate) fn digest_of(&self, index: usize) -> Option<&Digest> {
        let slot = self.slots.get(index).copied().flatten()?;
        self.list.get(slot as usize)
    }

    pub(crate) fn len(&self) -> usize {
        self.list.len()
    }
}

/// Everything the library and the current filters imply, rebuilt only when an
/// input moves. Render and the views only read it.
#[derive(Default)]
struct Derived {
    /// Counts for the source chips; they ignore the search and source filters.
    source_counts: HashMap<String, usize>,
    workspaces: Vec<WorkspaceRow>,
    /// `(label, count)` in `AGENTS` order, for the overview breakdown.
    agent_breakdown: Vec<(String, i64)>,
    standing: Vec<(String, i64)>,
    /// `(name, bytes)`, costliest first.
    skills: Vec<(String, i64)>,
    mcp: Vec<(String, i64)>,
    shown_bytes: u64,
    replay_window: Option<Rc<replay::ReplayWindow>>,
    /// Inputs the library-side fields were built from.
    library_key: String,
    /// The `shown` the shown-side fields were built from; refilter skips the
    /// tax passes while the filter still yields the same rows.
    shown_key: Vec<usize>,
}

impl Derived {
    fn refresh_library(
        &mut self,
        sessions: &[Session],
        workspace: Option<&str>,
        hide_noise: bool,
        missing: Option<&HashSet<String>>,
        since: f64,
        key: String,
    ) {
        let agent_slots: HashMap<&str, usize> = AGENTS
            .iter()
            .enumerate()
            .map(|(at, (id, _))| (*id, at))
            .collect();
        let mut sources: HashMap<&str, usize> = HashMap::new();
        let mut agents = [0_usize; AGENTS.len()];
        let mut cwds: HashMap<&str, usize> = HashMap::new();
        for session in sessions {
            if !in_library(session, hide_noise, missing, since) {
                continue;
            }
            *cwds.entry(session.cwd.as_str()).or_insert(0) += 1;
            if let Some(at) = agent_slots.get(session.source.as_str()) {
                agents[*at] += 1;
            }
            if workspace.is_none_or(|scope| scope == session.cwd) {
                *sources.entry(session.source.as_str()).or_insert(0) += 1;
            }
        }
        self.source_counts = sources
            .into_iter()
            .map(|(source, count)| (source.to_string(), count))
            .collect();
        self.agent_breakdown = AGENTS
            .iter()
            .zip(agents)
            .filter(|&((_, _), count)| count > 0)
            .map(|((_, label), count)| (label.to_string(), count as i64))
            .collect();
        self.workspaces = workspace_rows_from(cwds);
        self.library_key = key;
    }

    fn refresh_shown(
        &mut self,
        sessions: &[Session],
        digests: &Digests,
        shown: &[usize],
        range: &str,
    ) {
        let taxes = tax_all_of(digests, shown);
        self.standing = taxes.standing;
        self.skills = taxes
            .skills
            .into_iter()
            .map(|(name, _, bytes)| (name, bytes))
            .collect();
        self.mcp = taxes
            .mcp
            .into_iter()
            .map(|(name, _, bytes)| (name, bytes))
            .collect();
        self.shown_bytes = shown_bytes(sessions, shown);
        self.shown_key = shown.to_vec();
        self.replay_window = replay::ReplayWindow::of(sessions, shown, range).map(Rc::new);
    }

    /// Cold build of every cached aggregate, as after a library load or a
    /// filter that changes both the sidebar and the shown rows.
    #[cfg(test)]
    fn compute(
        sessions: &[Session],
        digests: &Digests,
        shown: &[usize],
        workspace: Option<&str>,
        hide_noise: bool,
        missing: Option<&HashSet<String>>,
        range: &str,
    ) -> Self {
        let mut derived = Self::default();
        derived.refresh_library(sessions, workspace, hide_noise, missing, 0.0, String::new());
        derived.refresh_shown(sessions, digests, shown, range);
        derived
    }
}

struct PromptscopeWindow {
    sessions: Vec<Session>,
    digests: Digests,
    skipped: u32,
    notes: String,
    query: String,
    /// Ely's text input owns the caret, selection, and undo history; the
    /// subscription mirrors its value into `query`, which the filter reads.
    query_input: Entity<TextInput>,
    _query_sub: Subscription,
    source: Option<String>,
    workspace: Option<String>,
    hide_noise: bool,
    /// From `AppSettings`. Missing folders leave the sidebar and the list.
    hide_missing_workspaces: bool,
    /// Recorded folders that were gone at the last scan. Probed off the UI
    /// thread, so filtering never touches the disk.
    missing: HashSet<String>,
    /// The sidebar's time filter: an id from `TIME_RANGES`.
    time_range: SharedString,
    selected: Option<String>,
    report: String,
    trajectory: Vec<Trail>,
    busy: bool,
    status: String,
    toaster: Entity<Toaster>,
    generation: u64,
    update_text: String,
    update_ready: bool,
    settings_open: bool,
    /// The Replay screen is up instead of the overview, a workspace, or a session.
    replay_open: bool,
    replay_range: SharedString,
    /// Seconds from the window's start to the cursor.
    replay_at: f64,
    replay_playing: bool,
    replay_speed: f32,
    /// Bumped on every play or pause so an older playback loop stops.
    replay_tick: u64,
    /// Lanes are grouped by agent or by workspace.
    replay_group: SharedString,
    /// The session whose analysis the Replay panel shows.
    replay_selected: Option<String>,
    /// The session whose report is in flight, when one is.
    replay_loading: Option<String>,
    /// Why the selected session's report could not be read.
    replay_error: String,
    /// Per-session summaries parsed from reports, kept for the Replay panel.
    replay_reports: HashMap<String, replay::ReplayReport>,
    overview_scroll: ScrollHandle,
    session_list_scroll: UniformListScrollHandle,
    session_detail_scroll: ScrollHandle,
    sidebar_scroll: ScrollHandle,
    /// The workspace row the sidebar last scrolled to.
    sidebar_at: Option<String>,
    /// Keyboard focus for the session list, so Up and Down move the selection.
    list_focus: FocusHandle,
    /// The editor area is too narrow for list and detail side by side.
    narrow: bool,
    /// Which workspace pane shows when `narrow`: `sessions` or `overview`.
    ws_view: SharedString,
    /// The session header's Details block is open.
    details_open: bool,
    /// The trajectory's filter panel is open.
    filters_open: bool,
    /// Turns unfolded on the Conversation tab, and turns showing every event.
    trail_open: HashSet<i64>,
    trail_full: HashSet<i64>,
    /// Why `promptscope report` could not be read, when it could not.
    report_error: String,
    /// the timeline's zoom (ms from the first event) and the event picked on it.
    trail_tab: SharedString,
    trail_turn: Option<i64>,
    trail_hidden: HashSet<String>,
    trail_failed_only: bool,
    trail_range: Option<(f64, f64)>,
    trail_selected: Option<usize>,
    /// The prompt breakdown of the open session, and its tab.
    analysis: Analysis,
    prompt_tab: SharedString,
    /// Indexes into `sessions` that pass the current filters, newest first.
    /// Rebuilt when the library or a filter changes, never on a plain repaint.
    shown: Vec<usize>,
    /// Filter inputs the cached `shown` was built from.
    filter_key: String,
    /// Bumped for every query change so only the latest debounce fires.
    query_job: u64,
    /// Per-frame aggregates, rebuilt by `refilter` and library loads.
    derived: Derived,
    /// The tray, the watcher, and the panel; this outlives the window.
    live: Entity<LiveCenter>,
    /// Filters, selection, and the pane to restore when the tray reopens the window.
    memory: Rc<RefCell<WindowMemory>>,
}

/// Quiet period after a keystroke before the list refilters.
const QUERY_DEBOUNCE_MS: u64 = 130;

/// Reports kept for the Replay analysis panel. Older ones are read again.
const REPLAY_REPORT_CACHE: usize = 32;

impl PromptscopeWindow {
    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        live: Entity<LiveCenter>,
        memory: Rc<RefCell<WindowMemory>>,
    ) -> Self {
        let saved = memory.borrow().clone();
        let query_input =
            cx.new(|cx| TextInput::new(window, cx).placeholder("Search title, path, id…"));
        if !saved.query.is_empty() {
            let text = saved.query.clone();
            query_input.update(cx, |input, cx| input.set_text(text, cx));
        }
        let _query_sub = cx.subscribe_in(
            &query_input,
            window,
            |this, _, event: &InputEvent, _, cx| match event {
                InputEvent::Changed => {
                    let text = this.query_input.read(cx).text().to_string();
                    if text != this.query {
                        this.query = text;
                        this.schedule_refilter(cx);
                        cx.notify();
                    }
                }
                // Enter, or a dev command, applies the search at once.
                InputEvent::Submit => {
                    this.query = this.query_input.read(cx).text().to_string();
                    this.refilter();
                    cx.notify();
                }
                _ => {}
            },
        );
        let mut window_state = Self {
            sessions: Vec::new(),
            digests: Digests::default(),
            skipped: 0,
            notes: String::new(),
            query: saved.query.clone(),
            query_input,
            _query_sub,
            source: saved.source.clone(),
            workspace: saved.workspace.clone(),
            hide_noise: saved.hide_noise,
            hide_missing_workspaces: live.read(cx).hide_missing_workspaces(),
            missing: HashSet::new(),
            time_range: saved.time_range.clone().into(),
            selected: None,
            report: String::new(),
            trajectory: Vec::new(),
            busy: true,
            status: "Scanning".into(),
            toaster: cx.new(|_| Toaster::default()),
            generation: 0,
            update_text: String::new(),
            update_ready: false,
            settings_open: saved.settings_open,
            replay_open: false,
            replay_range: "24h".into(),
            replay_at: 0.0,
            replay_playing: false,
            replay_speed: 1.0,
            replay_tick: 0,
            replay_group: "agent".into(),
            replay_selected: None,
            replay_loading: None,
            replay_error: String::new(),
            replay_reports: HashMap::new(),
            overview_scroll: ScrollHandle::new(),
            session_list_scroll: UniformListScrollHandle::new(),
            session_detail_scroll: ScrollHandle::new(),
            sidebar_scroll: ScrollHandle::new(),
            sidebar_at: None,
            list_focus: cx.focus_handle(),
            narrow: false,
            ws_view: saved.ws_view.clone().into(),
            details_open: false,
            filters_open: false,
            trail_open: HashSet::new(),
            trail_full: HashSet::new(),
            report_error: String::new(),
            trail_tab: "conversation".into(),
            trail_turn: None,
            trail_hidden: HashSet::new(),
            trail_failed_only: false,
            trail_range: None,
            trail_selected: None,
            analysis: Analysis::default(),
            prompt_tab: "standing".into(),
            shown: Vec::new(),
            filter_key: String::new(),
            query_job: 0,
            derived: Derived::default(),
            live: live.clone(),
            memory,
        };
        window_state.install_close_hooks(window, cx);
        // Deferred: the live center may be mid-update while it builds this window.
        let owner = live.clone();
        let handle = window.window_handle();
        cx.defer_in(window, move |_, _, cx| {
            owner.update(cx, |live, cx| live.attach_main(handle, cx));
        });
        window_state.scan(cx);
        window_state
    }

    /// Remembers the filters and the session for the tray to restore.
    fn remember(&mut self) {
        let mut memory = self.memory.borrow_mut();
        memory.workspace = self.workspace.clone();
        memory.source = self.source.clone();
        memory.query = self.query.clone();
        memory.hide_noise = self.hide_noise;
        memory.time_range = self.time_range.to_string();
        memory.ws_view = self.ws_view.to_string();
        memory.selected = self.selected.clone();
        memory.settings_open = self.settings_open;
        memory.live = None;
    }

    /// Closing the window leaves the watcher and the status item running.
    /// Cmd+W is intercepted before ns-ui's hide handler; both paths remember
    /// the view first, so the tray reopens where the user left off.
    fn install_close_hooks(&self, window: &mut Window, cx: &mut Context<Self>) {
        let live = self.live.clone();
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            let _ = this.update(cx, |view, _| view.remember());
            if live.read(cx).close_to_tray() {
                live.update(cx, |live, cx| live.hide_main(cx));
            }
            true
        });

        let live = self.live.clone();
        let this = cx.weak_entity();
        let window_id = window.window_handle().window_id();
        gpui::App::on_action(cx, move |_: &ns_ui::keys::CloseWindow, cx| {
            if !live.read(cx).close_to_tray() {
                return;
            }
            let Some(active) = cx.active_window() else {
                return;
            };
            if active.window_id() != window_id {
                return;
            }
            cx.stop_propagation();
            let _ = this.update(cx, |view, _| view.remember());
            live.update(cx, |live, cx| live.hide_main(cx));
            let _ = active.update(cx, |_, window, _| window.remove_window());
        });
    }

    /// Opens a session the tray picked, adding it when the library scan has
    /// not seen the provider yet.
    pub(crate) fn open_live(&mut self, target: &LiveTarget, cx: &mut Context<Self>) {
        if !self.sessions.iter().any(|session| session.id == target.id) {
            self.sessions.push(session_from_target(target));
            self.digests.slots.push(None);
        }
        self.settings_open = false;
        self.open(target.id.clone(), cx);
    }

    pub(crate) fn show_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_open = true;
        cx.notify();
    }

    /// Forgets the trajectory and every filter that belonged to it.
    fn clear_trail(&mut self) {
        self.trajectory.clear();
        self.trail_turn = None;
        self.trail_hidden.clear();
        self.trail_failed_only = false;
        self.trail_range = None;
        self.trail_selected = None;
        self.trail_open.clear();
        self.trail_full.clear();
        self.report_error.clear();
        self.analysis = Analysis::default();
    }

    /// Back to the library overview: no workspace, no session.
    fn go_overview(&mut self) {
        self.workspace = None;
        self.selected = None;
        self.report.clear();
        self.clear_trail();
        self.refilter();
    }

    /// Back from a session to its workspace's session list.
    fn back_to_workspace(&mut self) {
        if let Some(session) = self
            .selected
            .as_ref()
            .and_then(|id| self.sessions.iter().find(|session| &session.id == id))
        {
            self.workspace = Some(session.cwd.clone());
        }
        self.selected = None;
        self.ws_view = "sessions".into();
        self.report.clear();
        self.clear_trail();
        self.refilter();
    }

    /// Opens the session `delta` rows from the selected one in the shown list,
    /// and scrolls the list so its row is in view.
    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(at) = self.selected.as_ref().and_then(|id| {
            self.shown
                .iter()
                .position(|&index| &self.sessions[index].id == id)
        }) else {
            return;
        };
        let next = at as isize + delta;
        if next < 0 || next as usize >= self.shown.len() {
            return;
        }
        let next = next as usize;
        let id = self.sessions[self.shown[next]].id.clone();
        self.scroll_to_row(next, false);
        self.open(id, cx);
    }

    /// Scrolls the session list so row `row` of `shown` is in view. `top`
    /// puts it near the top, for a list that was just switched to another
    /// workspace; otherwise the list moves only as far as it must.
    fn scroll_to_row(&mut self, row: usize, top: bool) {
        self.session_list_scroll.scroll_to_item(
            row,
            if top {
                ScrollStrategy::Top
            } else {
                ScrollStrategy::Nearest
            },
        );
    }

    /// Scrolls the session list to `y` points, as a wheel would. Perf runs only.
    #[cfg(feature = "devtools")]
    fn perf_scroll_list(&mut self, y: f32) {
        self.session_list_scroll
            .0
            .borrow()
            .base_handle
            .set_offset(gpui::point(px(0.), px(-y)));
    }

    /// Makes the list show the session's own workspace, with its row in view.
    fn follow_session(&mut self, session: &Session, cx: &mut Context<Self>) {
        let moved = self.workspace.as_deref() != Some(session.cwd.as_str());
        let hidden_by_source = self
            .source
            .as_ref()
            .is_some_and(|source| source != &session.source);
        if moved {
            self.workspace = Some(session.cwd.clone());
        }
        if hidden_by_source {
            self.source = None;
        }
        if moved || hidden_by_source {
            self.refilter();
        }
        // A search that hides the session would leave no row to highlight.
        if !self.query.trim().is_empty()
            && !self
                .shown
                .iter()
                .any(|&index| self.sessions[index].id == session.id)
        {
            self.query_input
                .update(cx, |input, cx| input.set_text("", cx));
            self.query.clear();
            self.refilter();
        }
        if let Some(row) = self
            .shown
            .iter()
            .position(|&index| self.sessions[index].id == session.id)
        {
            self.scroll_to_row(row, moved || hidden_by_source);
        }
    }

    /// Leaves the Replay screen and stops its playback.
    fn leave_replay(&mut self, cx: &mut Context<Self>) {
        if self.replay_open {
            self.replay_open = false;
            self.set_replay_playing(false, cx);
        }
    }

    /// Shows a session's analysis in Replay. `focus_cursor` also moves the
    /// replay clock to it, which is what a click on a dot or row does.
    fn select_replay_session(&mut self, id: String, focus_cursor: bool, cx: &mut Context<Self>) {
        let Some(session) = self
            .sessions
            .iter()
            .find(|session| session.id == id)
            .cloned()
        else {
            return;
        };
        if focus_cursor {
            self.set_replay_playing(false, cx);
            if let Some(window) = self.replay_window() {
                self.replay_at = (session.updated - window.start).clamp(0.0, window.span());
            }
        }
        self.replay_selected = Some(id.clone());
        self.replay_error.clear();
        if self.replay_reports.contains_key(&id) {
            self.replay_loading = None;
            cx.notify();
            return;
        }
        self.replay_loading = Some(id.clone());
        let generation = self.generation;
        let report_id = id;
        let locator = session.locator;
        let spawn_id = report_id.clone();
        cx.spawn(async move |this, cx| {
            let raw = cx
                .background_spawn(async move {
                    ns_ui::tool_output(
                        "promptscope",
                        &["report".into(), spawn_id, locator, "--json".into()],
                    )
                })
                .await;
            let (trail, analysis) = crate::parse_report(&raw);
            let failure = crate::report_failure(&raw, &trail);
            let report = replay::ReplayReport::from_report(&trail, &analysis);
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                if failure.is_empty() {
                    this.replay_reports.insert(report_id.clone(), report);
                    while this.replay_reports.len() > REPLAY_REPORT_CACHE {
                        let Some(old) = this.replay_reports.keys().next().cloned() else {
                            break;
                        };
                        this.replay_reports.remove(&old);
                    }
                }
                if this.replay_selected.as_deref() == Some(report_id.as_str()) {
                    this.replay_loading = None;
                    this.replay_error = failure;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Stops playback and moves the cursor to the previous or next session.
    fn jump_replay_session(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.set_replay_playing(false, cx);
        let Some(window) = self.replay_window() else {
            cx.notify();
            return;
        };
        let length = window.span();
        let cursor = window.start + self.replay_at.clamp(0.0, length);
        let mut times: Vec<(f64, usize)> = window
            .indexes
            .iter()
            .map(|&index| (self.sessions[index].updated, index))
            .collect();
        times.sort_by(|left, right| left.0.total_cmp(&right.0));
        let picked = if delta < 0 {
            times
                .iter()
                .rev()
                .find(|(at, _)| *at < cursor - 0.5)
                .copied()
        } else {
            times.iter().find(|(at, _)| *at > cursor + 0.5).copied()
        };
        match picked {
            Some((at, index)) => {
                self.replay_at = (at - window.start).clamp(0.0, length);
                let id = self.sessions[index].id.clone();
                self.select_replay_session(id, false, cx);
            }
            None => {
                self.replay_at = if delta < 0 { 0.0 } else { length };
                cx.notify();
            }
        }
    }

    fn notice(&mut self, severity: Severity, text: &str, cx: &mut Context<Self>) {
        notify(&self.toaster, severity, text, cx);
    }

    fn scan(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        self.busy = true;
        self.report.clear();
        self.clear_trail();
        self.selected = None;
        self.replay_selected = None;
        self.replay_loading = None;
        self.replay_error.clear();
        self.replay_reports.clear();
        self.status = "Scanning".into();
        cx.notify();
        let home = ns_ui::home_dir();
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_spawn(async move {
                    let library = scan::scan(&home);
                    let digests = scan::load_digests(&home);
                    let missing = missing_cwds(&library.sessions);
                    (library, digests, missing)
                })
                .await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.missing = loaded.2;
                apply_library(this, loaded.0, loaded.1, cx);
                let found = this.sessions.len();
                if found == 0 {
                    this.notice(Severity::Warning, "No sessions found on disk.", cx);
                } else {
                    let skipped = this.skipped;
                    let text = if skipped > 0 {
                        format!("Scanned {found} sessions\n{skipped} could not be read")
                    } else {
                        format!("Scanned {found} sessions")
                    };
                    this.notice(Severity::Success, &text, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Queues a refilter after the search input goes quiet. A newer keystroke
    /// bumps the job and the older timer does nothing.
    fn schedule_refilter(&mut self, cx: &mut Context<Self>) {
        self.query_job = self.query_job.wrapping_add(1);
        let job = self.query_job;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(QUERY_DEBOUNCE_MS))
                .await;
            this.update(cx, |this, cx| {
                if this.query_job != job {
                    return;
                }
                this.refilter();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Inputs the library-side cache (sidebar, chips, overview counts) follows.
    fn library_key(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}",
            self.generation,
            self.hide_noise as u8,
            self.hide_missing_workspaces as u8,
            self.workspace.as_deref().unwrap_or(""),
            self.time_range
        )
    }

    /// The folders the library hides right now, when the setting is on.
    fn hidden_cwds(&self) -> Option<&HashSet<String>> {
        self.hide_missing_workspaces.then_some(&self.missing)
    }

    /// The open workspace and session cannot stay on a folder the library has
    /// just hidden. A session the user opens afterwards, from the tray for
    /// one, stays open the way a hidden temporary session does.
    fn release_hidden_place(&mut self) {
        let Some(gone) = self.hidden_cwds() else {
            return;
        };
        let drop_workspace = self
            .workspace
            .as_deref()
            .is_some_and(|cwd| gone.contains(cwd));
        let drop_selected = self.selected.as_ref().is_some_and(|id| {
            self.sessions
                .iter()
                .any(|session| &session.id == id && gone.contains(&session.cwd))
        });
        if drop_workspace {
            self.workspace = None;
        }
        if drop_selected {
            self.selected = None;
            self.report.clear();
            self.clear_trail();
        }
    }

    /// Rebuilds `shown` and every aggregate derived from it. This is the
    /// immediate path; it also cancels a pending keystroke debounce.
    fn refilter(&mut self) {
        self.query_job = self.query_job.wrapping_add(1);
        let key = format!(
            "{}|{}|{}|{}|{}|{}",
            self.query.trim().to_lowercase(),
            self.source.as_deref().unwrap_or(""),
            self.workspace.as_deref().unwrap_or(""),
            self.hide_noise as u8,
            self.hide_missing_workspaces as u8,
            self.time_range
        );
        if key == self.filter_key {
            return;
        }
        self.filter_key = key;
        let since = since_of(&self.time_range, now_secs());
        self.shown = filter_sessions(
            &self.sessions,
            &self.query,
            self.source.as_deref(),
            self.workspace.as_deref(),
            self.hide_noise,
            self.hide_missing_workspaces.then_some(&self.missing),
            since,
        );
        let library_key = self.library_key();
        if library_key != self.derived.library_key {
            self.derived.refresh_library(
                &self.sessions,
                self.workspace.as_deref(),
                self.hide_noise,
                self.hide_missing_workspaces.then_some(&self.missing),
                since,
                library_key,
            );
        }
        if self.shown != self.derived.shown_key {
            self.derived.refresh_shown(
                &self.sessions,
                &self.digests,
                &self.shown,
                &self.replay_range,
            );
        }
    }

    /// Rebuilds the cached Replay window after the range control moves.
    fn refresh_replay_window(&mut self) {
        self.derived.replay_window =
            replay::ReplayWindow::of(&self.sessions, &self.shown, &self.replay_range).map(Rc::new);
    }

    fn open(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(session) = self
            .sessions
            .iter()
            .find(|session| session.id == id)
            .cloned()
        else {
            return;
        };
        self.leave_replay(cx);
        ns_ui::show_detail();
        self.follow_session(&session, cx);
        self.selected = Some(id.clone());
        self.clear_trail();
        self.session_detail_scroll
            .set_offset(gpui::point(px(0.), px(0.)));
        self.report = "Reading analysis…".into();
        cx.notify();
        let generation = self.generation;
        let session_id = session.id.clone();
        let report_id = session.id;
        let locator = session.locator;
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_spawn(async move {
                    let text = ns_ui::tool_output(
                        "promptscope",
                        &["report".into(), report_id.clone(), locator.clone()],
                    );
                    let trajectory = ns_ui::tool_output(
                        "promptscope",
                        &["report".into(), report_id, locator, "--json".into()],
                    );
                    let parsed = parse_report(&trajectory);
                    let failure = report_failure(&trajectory, &parsed.0);
                    (text, parsed, failure)
                })
                .await;
            this.update(cx, |this, cx| {
                if this.generation != generation || this.selected.as_ref() != Some(&session_id) {
                    return;
                }
                this.report = loaded.0;
                if this.report.trim().is_empty() {
                    this.notice(Severity::Warning, "The analysis came back empty.", cx);
                }
                let (trail, analysis) = loaded.1;
                this.report_error = loaded.2;
                // A short session opens its first turn so the page is not a wall of folded rows.
                let first = trail.iter().map(|entry| entry.turn).min();
                let turns = trail.iter().map(|entry| entry.turn).max().unwrap_or(0);
                if let Some(first) = first
                    && turns <= 3
                {
                    this.trail_open.insert(first);
                }
                this.trajectory = trail;
                this.analysis = analysis;
                this.busy = false;
                this.status = "Ready".into();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn check_update(&mut self, cx: &mut Context<Self>) {
        self.busy = true;
        self.status = "Checking for updates".into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let text = cx
                .background_spawn(async {
                    ns_ui::tool_output(
                        "promptscope",
                        &["update".into(), "--check".into(), "--json".into()],
                    )
                })
                .await;
            this.update(cx, |this, cx| {
                this.busy = false;
                this.finish_update(&text, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Shows what an update check or install reported, as status text and a toast.
    fn finish_update(&mut self, raw: &str, cx: &mut Context<Self>) {
        let report = ns_ui::parse_update("promptscope", raw);
        self.status = report.text.clone();
        self.update_text = report.text.clone();
        self.update_ready = report.available;
        let severity = if report.available {
            Severity::Info
        } else if report.latest.is_empty() {
            Severity::Warning
        } else {
            Severity::Success
        };
        self.notice(severity, &report.text, cx);
        cx.notify();
    }

    fn install_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let detail = self.update_text.clone();
        let receiver = window.prompt(
            PromptLevel::Info,
            "Install the new promptscope?",
            Some(&detail),
            &[PromptButton::ok("Install"), PromptButton::cancel("Cancel")],
            cx,
        );
        cx.spawn(async move |this, cx| {
            let answer = receiver.await;
            if answer != Ok(0) {
                return;
            }
            this.update(cx, |this, cx| {
                this.busy = true;
                this.status = "Installing".into();
                cx.notify();
            })
            .ok();
            let text = cx
                .background_spawn(async {
                    ns_ui::tool_output("promptscope", &["update".into(), "--json".into()])
                })
                .await;
            this.update(cx, |this, cx| {
                this.busy = false;
                this.finish_update(&text, cx);
            })
            .ok();
        })
        .detach();
    }

    fn set_source(&mut self, source: Option<String>) {
        let mismatch = self.selected.as_ref().is_some_and(|id| {
            self.sessions.iter().any(|session| {
                &session.id == id
                    && source
                        .as_ref()
                        .is_some_and(|picked| picked != &session.source)
            })
        });
        self.source = source;
        if mismatch {
            self.selected = None;
            self.report.clear();
        }
        self.refilter();
    }

    /// Limits the sidebar, the chips, and the list to recent sessions.
    fn set_time_range(&mut self, range: SharedString) {
        self.time_range = range;
        self.refilter();
    }
}

fn apply_library(
    window: &mut PromptscopeWindow,
    library: Library,
    digests: HashMap<String, Digest>,
    cx: &mut Context<PromptscopeWindow>,
) {
    window.skipped = library.skipped;
    window.notes = library.notes.join("\n");
    window.sessions = library.sessions;
    // The tray can ask for a session this library has not listed yet; a live
    // row is added once and the next rescan replaces the list.
    let resume = {
        let mut memory = window.memory.borrow_mut();
        let target = memory.live.take();
        if let Some(target) = target {
            if !window
                .sessions
                .iter()
                .any(|session| session.id == target.id)
            {
                window.sessions.push(session_from_target(&target));
            }
            window.workspace = None;
            Some(target.id)
        } else {
            // Taken, not cloned: only the first load after a reopen restores it.
            memory
                .selected
                .take()
                .filter(|id| window.sessions.iter().any(|session| &session.id == id))
        }
    };
    scan::prepare_search_keys(&mut window.sessions);
    window.digests = Digests::new(digests, &window.sessions);
    window.selected = resume.clone();
    if window
        .replay_selected
        .as_ref()
        .is_some_and(|id| !window.sessions.iter().any(|session| &session.id == id))
    {
        window.replay_selected = None;
        window.replay_loading = None;
        window.replay_error.clear();
    }
    window.busy = false;
    window.status = "Ready".into();
    window.filter_key.clear();
    // A fresh library invalidates every cached aggregate, the shown list
    // included: the digests behind the tax tables may have changed too.
    window.derived = Derived::default();
    // A session to resume names its own place; otherwise a restored workspace
    // that is now hidden is dropped.
    if resume.is_none() {
        window.release_hidden_place();
    }
    window.refilter();
    if let Some(id) = resume {
        window.open(id, cx);
    }
}

/// A live row the library scan has not seen yet, such as a provider the
/// window does not scan. A later rescan keeps it only if the scanner agrees.
fn session_from_target(target: &LiveTarget) -> Session {
    let mut session = Session {
        id: target.id.clone(),
        source: target.source.clone(),
        title: target.title.clone(),
        cwd: target.cwd.clone(),
        model: target.model.clone(),
        agent: target.agent.clone(),
        locator: target.locator.clone(),
        updated: target.updated_at_ms.max(0) as f64 / 1_000.,
        bytes: target.transcript_bytes,
        noise: false,
        fingerprint: String::new(),
        search_key: String::new(),
    };
    session.search_key = session.build_search_key();
    session
}

impl Render for PromptscopeWindow {
    fn render(&mut self, _window: &mut gpui::Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(feature = "devtools")]
        let _clock = perf::clock();
        let counts = &self.derived.source_counts;
        let workspaces = &self.derived.workspaces;
        // Overview and Replay stay put; only the workspace list scrolls.
        let pinned = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .w_full()
            .py_1()
            .border_b_1()
            .border_color(theme().border)
            .child(nav_row(
                "overview",
                "Overview",
                "grid",
                !self.replay_open && self.workspace.is_none() && self.selected.is_none(),
                None,
                cx.listener(|this, _, _, cx| {
                    this.leave_replay(cx);
                    this.go_overview();
                    cx.notify();
                }),
            ))
            .child(nav_row(
                "replay",
                "Replay",
                "history",
                self.replay_open,
                None,
                cx.listener(|this, _, _, cx| {
                    this.replay_open = true;
                    this.workspace = None;
                    this.selected = None;
                    this.report.clear();
                    this.clear_trail();
                    this.refilter();
                    this.replay_at = 0.0;
                    cx.notify();
                }),
            ));
        let mut workspace_list = div().flex().flex_col().pb_1();
        // The list is capped, so a workspace past the cap that the user is in
        // (for example through an opened session) is added after the rest.
        let active = (!self.replay_open)
            .then(|| self.workspace.clone())
            .flatten();
        let mut listed: Vec<&WorkspaceRow> = workspaces.iter().take(40).collect();
        if let Some(extra) = active
            .as_ref()
            .and_then(|cwd| workspaces.iter().skip(40).find(|row| &row.cwd == cwd))
        {
            listed.push(extra);
        }
        // Keep the active workspace's row in view when it changes.
        if active != self.sidebar_at {
            if let Some(row) = active
                .as_ref()
                .and_then(|cwd| listed.iter().position(|row| &row.cwd == cwd))
            {
                // The scroll content starts with rows of 36px. Overview, Replay,
                // and the Workspace heading sit outside this scroll.
                let top = row as f32 * 36.0;
                let view = f32::from(self.sidebar_scroll.bounds().size.height);
                let seen = -f32::from(self.sidebar_scroll.offset().y);
                if view <= 0.0 || top < seen || top + 36.0 > seen + view {
                    let target = (top - (view.max(300.0) - 36.0) / 2.0).max(0.0);
                    self.sidebar_scroll
                        .set_offset(gpui::point(px(0.), px(-target)));
                }
            }
            self.sidebar_at = active;
        }
        for (index, row) in listed.into_iter().enumerate() {
            let picked = !self.replay_open && self.workspace.as_ref() == Some(&row.cwd);
            workspace_list = workspace_list.child(workspace_row(index, row, picked, cx));
        }
        let time_entity = cx.entity().clone();
        let time_filter = div()
            .flex_shrink_0()
            .w_full()
            .pb_2()
            .border_b_1()
            .border_color(theme().border)
            .child(section_label("Time"))
            .child(
                div().px_3().child(
                    Select::new(
                        "time-range",
                        TIME_RANGES
                            .iter()
                            .map(|(id, label, _)| Choice::new(*id, *label)),
                    )
                    .selected(self.time_range.clone())
                    .on_change(move |value, _, cx| {
                        let value = value.clone();
                        time_entity.update(cx, |this, cx| {
                            this.set_time_range(value);
                            cx.notify();
                        });
                    }),
                ),
            );
        let sidebar = div()
            .flex()
            .flex_col()
            .size_full()
            .min_h(px(0.))
            .child(pinned)
            .child(time_filter)
            .child(
                div()
                    .flex_shrink_0()
                    .w_full()
                    .child(section_label("Workspace")),
            )
            .child(
                ScrollArea::new("sidebar-scroll")
                    .vertical()
                    .track_scroll(&self.sidebar_scroll)
                    .w_full()
                    .flex_1()
                    .min_h(px(0.))
                    .child(workspace_list),
            );

        self.narrow = ns_ui::body_width() < NARROW_BELOW;
        let title = editor_title(self);
        let on_session = !self.replay_open && self.selected.is_some();
        let mut body = div()
            .size_full()
            .flex_1()
            .min_h(px(0.))
            .min_w(px(0.))
            .flex()
            .flex_col();
        if !self.replay_open && !on_session {
            body = body.child(
                div()
                    .flex_shrink_0()
                    .px_4()
                    .py_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .border_b_1()
                    .border_color(theme().border)
                    .child(button(
                        "rescan",
                        "refresh",
                        "Rescan",
                        cx.listener(|this, _, _, cx| this.scan(cx)),
                    ))
                    .children(
                        (self.busy && !self.sessions.is_empty())
                            .then(|| working_row("rescan-wait", "Rescanning…")),
                    ),
            );
        }
        if self.busy && self.sessions.is_empty() && !self.replay_open {
            body = body.child(loading_pane("scan-wait", "Scanning library…"));
        } else if self.replay_open {
            body = body.child(
                div()
                    .id("replay-scroll")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .p_4()
                    .child(replay::view(self, cx)),
            );
        } else {
            body = body.child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .min_w(px(0.))
                    .child(views::page(self, counts, cx)),
            );
        }
        let matched = self.shown.len();
        let meta = format!(
            "{} on disk · {} shown · cache {}",
            self.sessions.len(),
            matched,
            self.digests.len()
        );
        let settings = self.settings_open.then(|| {
            side_column("Settings", promptscope_settings(self, cx))
                .w(px(360.))
                .into_any_element()
        });
        let toasts = ToastViewport::new("promptscope-toasts", &self.toaster);
        let chrome = chrome_full_height(
            sidebar,
            title,
            body,
            settings,
            Some(
                settings_rail(
                    "rail-rescan",
                    "refresh",
                    false,
                    "Rescan",
                    cx.listener(|this, _, _, cx| this.scan(cx)),
                    self.settings_open,
                    if self.settings_open {
                        "Close settings"
                    } else {
                        "Open settings"
                    },
                    cx.listener(|this, _, _, cx| {
                        this.settings_open = !this.settings_open;
                        cx.notify();
                    }),
                )
                .into_any_element(),
            ),
            self.status.clone(),
            self.busy,
            meta,
            None,
        );
        div().size_full().child(chrome).child(toasts)
    }
}

/// Rebuilds the `shown` index for the given filters, newest first. Pure over
/// its inputs so the headless perf bench can time it without a window.
fn filter_sessions(
    sessions: &[Session],
    query: &str,
    source: Option<&str>,
    workspace: Option<&str>,
    hide_noise: bool,
    missing: Option<&HashSet<String>>,
    since: f64,
) -> Vec<usize> {
    let needle = query.trim().to_lowercase();
    let mut indexes: Vec<usize> = sessions
        .iter()
        .enumerate()
        .filter(|(_, session)| {
            keeps_session(
                session, &needle, source, workspace, hide_noise, missing, since,
            )
        })
        .map(|(index, _)| index)
        .collect();
    indexes.sort_by(|&left, &right| sessions[right].updated.total_cmp(&sessions[left].updated));
    indexes
}

/// The time filter's choices: `(id, label, seconds back from now)`. `all` is 0.
pub(crate) const TIME_RANGES: [(&str, &str, f64); 8] = [
    ("all", "All time", 0.0),
    ("1h", "Last hour", 3_600.0),
    ("6h", "Last 6 hours", 6.0 * 3_600.0),
    ("24h", "Last 24 hours", 24.0 * 3_600.0),
    ("3d", "Last 3 days", 3.0 * 86_400.0),
    ("1w", "Last week", 7.0 * 86_400.0),
    ("2w", "Last 2 weeks", 14.0 * 86_400.0),
    ("30d", "Last 30 days", 30.0 * 86_400.0),
];

/// The oldest `updated` second the range keeps. 0 keeps everything, also for
/// an id nobody knows.
pub(crate) fn since_of(range: &str, now: f64) -> f64 {
    TIME_RANGES
        .iter()
        .find(|(id, ..)| *id == range)
        .map_or(0.0, |(.., secs)| if *secs > 0.0 { now - secs } else { 0.0 })
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |elapsed| elapsed.as_secs_f64())
}

/// Whether a recorded folder is certainly gone. The empty cwd is the
/// "(no workspace)" bucket, a relative path names no folder we can check, and
/// an error such as a denied permission is not proof of absence.
fn workspace_missing(cwd: &str) -> bool {
    let path = std::path::Path::new(cwd);
    path.is_absolute() && matches!(path.try_exists(), Ok(false))
}

/// The folders sessions recorded that are gone from disk, one existence check
/// per folder. A Cursor cwd is guessed from an encoded folder name (`a-b` reads
/// back as `a/b`), so it is never evidence that a folder is gone.
fn missing_cwds(sessions: &[Session]) -> HashSet<String> {
    let mut seen = HashSet::new();
    let mut missing = HashSet::new();
    for session in sessions {
        let cwd = session.cwd.as_str();
        if session.source == "cursor" || !seen.insert(cwd) {
            continue;
        }
        if workspace_missing(cwd) {
            missing.insert(cwd.to_string());
        }
    }
    missing
}

/// The standing library gate: noise, a missing folder, and the time cutoff.
/// Search, source, and the open workspace apply after this.
fn in_library(
    session: &Session,
    hide_noise: bool,
    missing: Option<&HashSet<String>>,
    since: f64,
) -> bool {
    if hide_noise && session.noise {
        return false;
    }
    if missing.is_some_and(|gone| gone.contains(&session.cwd)) {
        return false;
    }
    session.updated >= since
}

fn keeps_session(
    session: &Session,
    needle: &str,
    source: Option<&str>,
    workspace: Option<&str>,
    hide_noise: bool,
    missing: Option<&HashSet<String>>,
    since: f64,
) -> bool {
    if !in_library(session, hide_noise, missing, since) {
        return false;
    }
    if source.is_some_and(|source| source != session.source) {
        return false;
    }
    if workspace.is_some_and(|cwd| cwd != session.cwd) {
        return false;
    }
    if needle.is_empty() {
        return true;
    }
    session.search_key.contains(needle)
}

pub(crate) struct Trail {
    pub(crate) at: Option<i64>,
    pub(crate) turn: i64,
    pub(crate) kind: String,
    pub(crate) label: String,
    pub(crate) bytes: i64,
    pub(crate) duration_ms: Option<i64>,
    pub(crate) failed: bool,
    pub(crate) tokens: Option<i64>,
}

/// What `promptscope report … --json` says besides the events: the standing
/// prompt, what it spends on skills and MCP, and what each tool costs.
#[derive(Default)]
struct Analysis {
    standing: Vec<(String, i64)>,
    transcript: Vec<(String, i64)>,
    skills: Vec<SkillRow>,
    mcp: Vec<McpRow>,
    tools: Vec<ToolRow>,
    notes: Vec<String>,
    context_percent: Option<f64>,
    context_window: Option<i64>,
    prompt_tokens: Option<i64>,
}

struct SkillRow {
    name: String,
    catalog: i64,
    disk: Option<i64>,
    reads: i64,
}

struct McpRow {
    name: String,
    status: String,
    tools: Option<i64>,
    catalog: i64,
}

struct ToolRow {
    name: String,
    calls: i64,
    schema: i64,
    results: i64,
}

/// Why a report could not be read, or empty when it could. A report whose
/// JSON does not parse carries the tool's own message, which says why.
pub(crate) fn report_failure(raw: &str, trail: &[Trail]) -> String {
    match serde_json::from_str::<Value>(raw) {
        Ok(_) => String::new(),
        Err(_) if trail.is_empty() => {
            let reason = raw.trim();
            if reason.is_empty() {
                "promptscope returned nothing for this session.".to_string()
            } else {
                ui::clip(reason, 400)
            }
        }
        Err(_) => String::new(),
    }
}

pub(crate) fn parse_report(text: &str) -> (Vec<Trail>, Analysis) {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return (Vec::new(), Analysis::default());
    };
    (trail_from(&value), analysis_from(&value))
}

fn analysis_from(value: &Value) -> Analysis {
    let list = |key: &str| -> Vec<Value> {
        value
            .get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let int = |item: &Value, key: &str| item.get(key).and_then(Value::as_i64).unwrap_or(0);
    let name = |item: &Value, key: &str| {
        item.get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    Analysis {
        standing: list("standing")
            .iter()
            .map(|item| {
                (
                    scan::slice_label(&name(item, "kind")).to_string(),
                    int(item, "bytes"),
                )
            })
            .filter(|(_, bytes)| *bytes > 0)
            .collect(),
        transcript: list("transcript")
            .iter()
            .map(|item| {
                (
                    scan::slice_label(&name(item, "kind")).to_string(),
                    int(item, "bytes"),
                )
            })
            .filter(|(_, bytes)| *bytes > 0)
            .collect(),
        skills: list("skills")
            .iter()
            .map(|item| SkillRow {
                name: name(item, "name"),
                catalog: int(item, "catalogBytes"),
                disk: item.get("diskBytes").and_then(Value::as_i64),
                reads: int(item, "readCount"),
            })
            .collect(),
        mcp: list("mcp")
            .iter()
            .map(|item| McpRow {
                name: name(item, "name"),
                status: name(item, "status"),
                tools: item.get("toolCount").and_then(Value::as_i64),
                catalog: int(item, "catalogBytes"),
            })
            .collect(),
        tools: list("tools")
            .iter()
            .map(|item| ToolRow {
                name: name(item, "name"),
                calls: int(item, "calls"),
                schema: int(item, "definitionBytes"),
                results: int(item, "resultBytes"),
            })
            .collect(),
        notes: list("notes")
            .iter()
            .filter_map(|item| item.as_str().map(str::to_string))
            .collect(),
        context_percent: value.get("contextPercent").and_then(Value::as_f64),
        context_window: value.get("contextWindow").and_then(Value::as_i64),
        prompt_tokens: value.get("promptTokens").and_then(Value::as_i64),
    }
}

fn trail_from(value: &Value) -> Vec<Trail> {
    let Some(entries) = value.get("entries").and_then(|item| item.as_array()) else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|entry| {
            Some(Trail {
                at: entry.get("at").and_then(|item| item.as_i64()),
                turn: entry
                    .get("turn")
                    .and_then(|item| item.as_i64())
                    .unwrap_or(0),
                kind: entry
                    .get("kind")
                    .and_then(|item| item.as_str())?
                    .to_string(),
                label: entry
                    .get("label")
                    .and_then(|item| item.as_str())
                    .unwrap_or("")
                    .to_string(),
                bytes: entry
                    .get("bytes")
                    .and_then(|item| item.as_i64())
                    .unwrap_or(0),
                duration_ms: entry.get("durationMs").and_then(|item| item.as_i64()),
                failed: entry
                    .get("failed")
                    .and_then(|item| item.as_bool())
                    .unwrap_or(false),
                tokens: entry.get("tokens").and_then(|item| item.as_i64()),
            })
        })
        .collect()
}

// ---------------------------------------------------------------- trajectory

/// Tabs of the trajectory view: id, label.
pub(crate) const TRAIL_TABS: [(&str, &str); 5] = [
    ("conversation", "Conversation"),
    ("timeline", "Timeline"),
    ("context", "Context"),
    ("tools", "Tool time"),
    ("events", "Events"),
];

/// Spans the profiler draws at once. Past this the longest and the failed
/// stay, and zooming in brings the rest back.
const SPAN_CAP: usize = 900;

/// Points on the context chart. A bucket keeps its peak so a spike survives.
const POINTS: usize = 240;

fn kind_tone(kind: &str) -> Tone {
    match kind {
        "user" => Tone::Accent,
        "assistant" => Tone::Success,
        "tool" | "job" => Tone::Warning,
        "subagent" => Tone::Info,
        "compaction" | "error" | "retry" => Tone::Danger,
        "approval" => Tone::Accent,
        _ => Tone::Neutral,
    }
}

/// The profiler's track for an event: what the model did, the tool calls it
/// made, background jobs that outlive a call, and what happened to the session.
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

/// The name that colors a span: the same tool keeps the same color.
fn span_name(entry: &Trail) -> String {
    match entry.kind.as_str() {
        "tool" | "subagent" => tool_key(&entry.label).to_string(),
        other => other.to_string(),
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

/// The scope after the kind chips and the failures switch.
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

/// The trajectory view: a one-line summary, the tab bar with its filter
/// toggle, the filters when open, then the tab's panel.
fn charts(window: &PromptscopeWindow, cx: &mut Context<PromptscopeWindow>) -> gpui::Div {
    let entries = &window.trajectory;
    let body = v_stack().w_full().gap_2();
    if entries.is_empty() {
        return body
            .child(ui::heading("Conversation"))
            .child(awareness(
                "This log recorded no events, so there is no conversation or timeline to show. The prompt breakdown below still applies.",
            ));
    }
    let scope = scope_ids(window);
    let visible = visible_ids(window, &scope);
    let panel = match window.trail_tab.as_ref() {
        "context" => context_tab(window, &scope),
        "tools" => tools_tab(window, &visible),
        "events" => events_tab(window, &visible),
        "timeline" => timeline_tab(window, &visible, cx),
        _ => convo::conversation(window, &visible, cx),
    };
    let mut out = v_stack()
        .w_full()
        .min_w_0()
        .gap_3()
        .child(summary(window, &scope))
        .child(convo::tab_row("trail-tabs", window, cx));
    if window.filters_open {
        out = out.child(controls(window, visible.len(), cx));
    }
    body.child(out.child(panel))
}

/// How the session went, on one line.
fn summary(window: &PromptscopeWindow, scope: &[usize]) -> gpui::Div {
    let entries: Vec<&Trail> = scope
        .iter()
        .map(|&index| &window.trajectory[index])
        .collect();
    let tools: Vec<&&Trail> = entries
        .iter()
        .filter(|entry| matches!(entry.kind.as_str(), "tool" | "subagent"))
        .collect();
    let timed: Vec<i64> = tools.iter().filter_map(|entry| entry.duration_ms).collect();
    let slowest = tools
        .iter()
        .filter(|entry| entry.duration_ms.is_some())
        .max_by_key(|entry| entry.duration_ms.unwrap_or(0));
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
        match (timed.is_empty(), slowest) {
            (false, Some(entry)) => format!(
                "tool calls (avg {}, slowest {})",
                took(timed.iter().sum::<i64>() / timed.len() as i64),
                took(entry.duration_ms.unwrap_or(0)),
            ),
            _ => "tool calls".to_string(),
        },
    ));
    items.push((ui::grouped(failed as i64), "failed".to_string()));
    if compactions > 0 {
        items.push((ui::grouped(compactions as i64), "compactions".to_string()));
    }
    if peak > 0 {
        items.push((count(peak as f64), "peak prompt tokens".to_string()));
    }
    ui::stat_line(items)
}

/// Turn picker, kind toggles, failures switch.
fn controls(
    window: &PromptscopeWindow,
    shown: usize,
    cx: &mut Context<PromptscopeWindow>,
) -> gpui::Div {
    let palette = theme();
    let entries = &window.trajectory;
    let mut turns: Vec<(i64, String)> = Vec::new();
    for entry in entries.iter().filter(|entry| entry.kind == "user") {
        if turns.last().is_none_or(|(turn, _)| *turn != entry.turn) {
            turns.push((entry.turn, entry.label.clone()));
        }
    }
    let mut choices = vec![Choice::new("all", "All turns")];
    choices.extend(turns.iter().map(|(turn, label)| {
        Choice::new(
            turn.to_string(),
            format!("Turn {turn} · {}", ui::clip(&ui::plain(label), 48)),
        )
    }));

    let mut kinds: Vec<(String, usize)> = Vec::new();
    for entry in entries {
        match kinds.iter_mut().find(|(kind, _)| *kind == entry.kind) {
            Some((_, count)) => *count += 1,
            None => kinds.push((entry.kind.clone(), 1)),
        }
    }
    let (turn_entity, switch_entity) = (cx.entity().clone(), cx.entity().clone());
    let toggles = kinds.iter().map(|(kind, n)| {
        let off = window.trail_hidden.contains(kind);
        let kind = kind.clone();
        div()
            .id(SharedString::from(format!("kind-{kind}")))
            .role(gpui::Role::Switch)
            .aria_label(SharedString::from(format!(
                "{} events, {}",
                convo::kind_label(&kind),
                if off { "hidden" } else { "shown" }
            )))
            .h(px(24.))
            .px_2()
            .flex()
            .items_center()
            .gap_1()
            .rounded_md()
            .border_1()
            .border_color(if off {
                gpui::transparent_black()
            } else {
                gpui::Hsla::from(palette.border)
            })
            .text_xs()
            .text_color(if off { palette.muted } else { palette.text })
            .when(off, |chip| chip.opacity(0.6))
            .cursor_pointer()
            .hover(|style| style.bg(theme().hover))
            .on_click({
                let kind = kind.clone();
                cx.listener(move |this, _, _, cx| {
                    if !this.trail_hidden.remove(&kind) {
                        this.trail_hidden.insert(kind.clone());
                    }
                    this.trail_range = None;
                    cx.notify();
                })
            })
            .child(format!("{} {n}", convo::kind_label(&kind)))
    });
    v_stack()
        .w_full()
        .gap_2()
        .p_2()
        .rounded_md()
        .bg(palette.panel)
        .child(
            h_stack()
                .flex_wrap()
                .items_center()
                .gap_3()
                .child(
                    Select::new("trail-turn", choices)
                        .selected(
                            window
                                .trail_turn
                                .map_or("all".to_string(), |turn| turn.to_string()),
                        )
                        .on_change(move |value, _, cx| {
                            let turn = value.parse::<i64>().ok();
                            turn_entity.update(cx, |this, cx| {
                                this.trail_turn = turn;
                                this.trail_range = None;
                                this.trail_selected = None;
                                cx.notify();
                            });
                        }),
                )
                .child(
                    Switch::new("trail-failed-only", window.trail_failed_only)
                        .label("Failures only")
                        .on_change(move |on, _, cx| {
                            switch_entity.update(cx, |this, cx| {
                                this.trail_failed_only = on;
                                this.trail_range = None;
                                cx.notify();
                            });
                        }),
                ),
        )
        .child(div().flex().flex_wrap().gap_1().children(toggles))
        .child(ui::note(format!(
            "Showing {} of {}. Press a type to hide or show it.",
            ui::grouped(shown as i64),
            ui::plural(entries.len(), "event")
        )))
}

/// Work over time on three tracks. The wheel zooms, a sideways wheel pans, a
/// press on a bar opens its details below.
fn timeline_tab(
    window: &PromptscopeWindow,
    visible: &[usize],
    cx: &mut Context<PromptscopeWindow>,
) -> gpui::Div {
    let entries = &window.trajectory;
    let start = origin(entries);
    let timed: Vec<usize> = visible
        .iter()
        .copied()
        .filter(|&index| entries[index].at.is_some())
        .collect();
    let body = v_stack().w_full().gap_2();
    if timed.is_empty() {
        return body.child(awareness(if visible.is_empty() {
            "No event matches the filters."
        } else {
            "This log has no clock, so there is no timeline. The Events tab lists the order."
        }));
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
    let range = window.trail_range.unwrap_or((low - pad, high + pad));
    let narrow = ((range.1 - range.0) / 600.0).max(1.0);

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
    let spans: Vec<Span> = candidates
        .iter()
        .map(|&index| {
            let entry = &entries[index];
            let begin = offset(index) as f64;
            Span {
                track: lane(&entry.kind),
                name: span_name(entry).into(),
                start: begin,
                end: begin + (entry.duration_ms.unwrap_or(0) as f64).max(narrow),
            }
        })
        .collect();
    let picked = window
        .trail_selected
        .and_then(|selected| candidates.iter().position(|&index| index == selected));

    let (range_entity, pick_entity) = (cx.entity().clone(), cx.entity().clone());
    let map = candidates.clone();
    let mut profiler = TimelineProfiler::new(
        "trail-profiler",
        ["Model", "Tools", "Background", "Session"],
        Rc::new(spans),
        range,
    )
    .on_range(move |next, _, cx| {
        range_entity.update(cx, |this, cx| {
            this.trail_range = Some(next);
            cx.notify();
        });
    })
    .on_select(move |ix, _, cx| {
        let entry = map.get(ix).copied();
        pick_entity.update(cx, |this, cx| {
            this.trail_selected = entry;
            cx.notify();
        });
    });
    if let Some(picked) = picked {
        profiler = profiler.selected(picked);
    }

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
    let mut hint = div()
        .w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(div().flex_1().min_w(px(220.)).child(awareness(note)));
    if window.trail_range.is_some() {
        let entity = cx.entity().clone();
        hint = hint.child(quiet_button(
            "trail-reset-zoom",
            "refresh",
            "Reset zoom",
            move |_, _, cx| {
                entity.update(cx, |this, cx| {
                    this.trail_range = None;
                    cx.notify();
                });
            },
        ));
    }
    let mut out = body.child(hint).child(profiler);
    if let Some(entry) = window.trail_selected.and_then(|index| entries.get(index)) {
        out = out.child(entry_details(entry, start));
    }
    out
}

/// One event, in full.
fn entry_details(entry: &Trail, start: i64) -> impl IntoElement {
    let mut list = DescriptionList::new()
        .text("Kind", convo::kind_label(&entry.kind))
        .text("What", entry.label.clone())
        .text("Turn", entry.turn.to_string());
    if let Some(at) = entry.at {
        list = list.text("Started", format!("+{}", took(at - start)));
    }
    if let Some(ms) = entry.duration_ms {
        list = list.text("Took", took(ms));
    }
    if entry.bytes > 0 {
        list = list.text("Size", format!("{} est. tokens", ui::tokens(entry.bytes)));
    }
    if let Some(prompt) = entry.tokens {
        list = list.text("Prompt then", format!("{} tokens", count(prompt as f64)));
    }
    if entry.failed {
        list = list.text("Result", "failed");
    }
    list.lined()
}

/// How big the prompt was along the session, with each compaction marked.
fn context_tab(window: &PromptscopeWindow, scope: &[usize]) -> gpui::Div {
    let entries = &window.trajectory;
    let start = origin(entries);
    let points: Vec<(usize, i64)> = scope
        .iter()
        .filter_map(|&index| entries[index].tokens.map(|tokens| (index, tokens)))
        .collect();
    let body = v_stack().w_full().gap_2();
    if points.len() < 3 {
        return body.child(awareness(
            "This log records too few prompt sizes to chart. Grok, Pi, OMP, Devin and DSH record them.",
        ));
    }
    let stride = points.len().div_ceil(POINTS);
    let mut labels: Vec<String> = Vec::new();
    let mut values: Vec<f64> = Vec::new();
    for (bucket, chunk) in points.chunks(stride).enumerate() {
        let peak = chunk.iter().map(|(_, tokens)| *tokens).max().unwrap_or(0);
        let last = chunk.last().map(|(index, _)| *index).unwrap_or(0);
        labels.push(match entries[last].at {
            Some(at) => format!("+{}", took(at - start)),
            None => format!("#{bucket}"),
        });
        values.push(peak as f64);
    }
    let mut chart = AreaChart::new("trail-context", labels.clone())
        .series(Series::new("Prompt tokens", values))
        .format(count)
        .zoom()
        .w_full();
    let mut noted = HashSet::new();
    for &index in scope {
        if entries[index].kind != "compaction" {
            continue;
        }
        let at = points.partition_point(|(point, _)| *point < index);
        let bucket = (at / stride).min(labels.len() - 1);
        if noted.insert(bucket) {
            chart = chart.note(bucket, "compaction");
        }
    }
    let peak = points.iter().map(|(_, tokens)| *tokens).max().unwrap_or(0);
    body.child(awareness(format!(
        "Prompt tokens the provider recorded per request · peak {} · drag to zoom",
        count(peak as f64)
    )))
    .child(chart)
}

/// Where the tool time went: one row per tool.
fn tools_tab(window: &PromptscopeWindow, visible: &[usize]) -> gpui::Div {
    #[derive(Default)]
    struct Total {
        calls: i64,
        failed: i64,
        millis: i64,
        slowest: i64,
        bytes: i64,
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
        total.bytes += entry.bytes;
    }
    let body = v_stack().w_full().gap_2();
    if totals.is_empty() {
        return body.child(awareness("No tool call matches the filters."));
    }
    totals.sort_by_key(|(_, total)| std::cmp::Reverse((total.millis, total.calls)));
    let rows: Vec<Row> = totals
        .iter()
        .map(|(name, total)| {
            let label = if total.failed > 0 {
                format!("{name} · {} failed", total.failed)
            } else {
                name.clone()
            };
            Row::new(
                format!("tool-{name}"),
                [
                    Cell::Text(label.into()),
                    Cell::Number(total.calls as f64),
                    Cell::Duration((total.millis / 1000) as u64),
                    if total.slowest > 0 {
                        Cell::Number(total.slowest as f64)
                    } else {
                        Cell::Empty
                    },
                ],
            )
        })
        .collect();
    let columns = [
        Column::new("tool", "Tool"),
        narrow(Column::new("calls", "Calls").end(), 4.0),
        narrow(Column::new("total", "Total").end(), 5.5),
        narrow(Column::new("slowest", "Slowest (ms)").end(), 6.5),
    ];
    body.child(
        div().w_full().child(
            DataTable::new("trail-tools-table", columns)
                .rows(rows)
                .density(Density::Compact),
        ),
    )
}

/// Every event, grouped by turn. Ely's table sorts on a header, folds a turn on
/// a press, and draws only the rows in view, so a long session stays quick.
fn events_tab(window: &PromptscopeWindow, visible: &[usize]) -> gpui::Div {
    let entries = &window.trajectory;
    let start = origin(entries);
    let body = v_stack().w_full().gap_2();
    if visible.is_empty() {
        return body.child(awareness("No event matches the filters."));
    }
    let rows: Vec<Row> = visible
        .iter()
        .map(|&index| {
            let entry = &entries[index];
            Row::new(
                format!("ev-{index}"),
                [
                    Cell::Text(format!("Turn {}", entry.turn).into()),
                    entry.at.map_or(Cell::Empty, |at| {
                        Cell::Duration(((at - start).max(0) / 1000) as u64)
                    }),
                    Cell::Tag(
                        entry.kind.to_uppercase().into(),
                        if entry.failed {
                            Tone::Danger
                        } else {
                            kind_tone(&entry.kind)
                        },
                    ),
                    entry
                        .duration_ms
                        .map_or(Cell::Empty, |ms| Cell::Number(ms as f64)),
                    Cell::Text(
                        if matches!(entry.kind.as_str(), "tool" | "subagent" | "job") {
                            entry.label.clone()
                        } else {
                            ui::plain(&entry.label)
                        }
                        .into(),
                    ),
                ],
            )
        })
        .collect();
    // The turn column is the group key and is hidden: each group names its turn.
    let columns = [
        Column::new("turn", "Turn").unsorted(),
        narrow(Column::new("start", "Start").end(), 3.75),
        narrow(Column::new("kind", "Kind"), 6.5),
        narrow(Column::new("time", "ms").end(), 4.5),
        Column::new("message", "Message"),
    ];
    body.child(
        div().h(px(480.)).w_full().child(
            DataTable::new("ledger", columns)
                .rows(rows)
                .hidden(["turn"])
                .group_by("turn")
                .virtualized()
                .density(Density::Compact)
                .size_full(),
        ),
    )
}

// ------------------------------------------------------------------- prompt

/// Tabs of the prompt view: id, label.
const PROMPT_TABS: [(&str, &str); 5] = [
    ("standing", "Standing"),
    ("skills", "Skills"),
    ("mcp", "MCP"),
    ("tools", "Tool cost"),
    ("notes", "Notes"),
];

/// Pane width under which list and detail take turns: the workspace page's two
/// 320 panes and the divider between them.
const NARROW_BELOW: f32 = 648.;

/// Whether the page is too narrow for every fixed column beside a name.
fn tight() -> bool {
    ns_ui::body_width() < 640.
}

/// A number or tag column: fixed, so the name column beside it takes the rest.
fn narrow(column: Column, rems: f32) -> Column {
    column.width(gpui::rems(rems))
}

fn tone_of_status(status: &str) -> Tone {
    match status {
        "connected" | "listed" => Tone::Success,
        "schema" => Tone::Info,
        "auth" => Tone::Warning,
        "failed" => Tone::Danger,
        _ => Tone::Neutral,
    }
}

/// What the session's prompt is made of, in tables that sort.
fn prompt_section(window: &PromptscopeWindow, cx: &mut Context<PromptscopeWindow>) -> gpui::Div {
    let analysis = &window.analysis;
    let body = v_stack().w_full().min_w_0().gap_3().pt_2();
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
    let entity = cx.entity().clone();
    let panel = match window.prompt_tab.as_ref() {
        "skills" => skills_table(analysis),
        "mcp" => mcp_table(analysis),
        "tools" => tool_cost_table(analysis),
        "notes" => notes_list(analysis),
        _ => standing_table(analysis, total),
    };
    let tabs = Tabs::new(
        "prompt-tabs",
        PROMPT_TABS.iter().map(|(id, label)| {
            let n = match *id {
                "skills" => analysis.skills.len(),
                "mcp" => analysis.mcp.len(),
                "tools" => analysis.tools.len(),
                "notes" => analysis.notes.len(),
                _ => analysis.standing.len(),
            };
            Choice::new(*id, format!("{label} {n}"))
        }),
        window.prompt_tab.clone(),
    )
    .panel(panel)
    .on_change(move |value, _, cx| {
        let value = value.clone();
        entity.update(cx, |this, cx| {
            this.prompt_tab = value;
            cx.notify();
        });
    });
    body.child(ui::heading("Prompt breakdown"))
        .child(ui::note(line.join(" · ")))
        .child(tabs)
}

fn standing_table(analysis: &Analysis, total: i64) -> gpui::Div {
    let body = v_stack().w_full().gap_2();
    if analysis.standing.is_empty() {
        return body.child(awareness("This log records no standing prompt."));
    }
    let rows: Vec<Row> = analysis
        .standing
        .iter()
        .enumerate()
        .map(|(index, (label, bytes))| {
            Row::new(
                format!("stand-{index}"),
                [
                    Cell::Text(label.clone().into()),
                    Cell::Number((bytes / 4) as f64),
                    Cell::Progress(*bytes as f32 / total.max(1) as f32),
                ],
            )
        })
        .collect();
    let columns = [
        Column::new("part", "Part"),
        narrow(Column::new("tokens", "Est. tokens").end().prefix("~"), 6.0),
        narrow(
            Column::new("share", "Share"),
            if tight() { 5.0 } else { 12.0 },
        ),
    ];
    body.child(
        div().w_full().child(
            DataTable::new("prompt-standing", columns)
                .rows(rows)
                .density(Density::Compact),
        ),
    )
}

fn skills_table(analysis: &Analysis) -> gpui::Div {
    let body = v_stack().w_full().gap_2();
    if analysis.skills.is_empty() {
        return body.child(awareness("No skill catalog in this log."));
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
    let rows: Vec<Row> = analysis
        .skills
        .iter()
        .enumerate()
        .map(|(index, skill)| {
            let mut cells = vec![
                Cell::Text(skill.name.clone().into()),
                Cell::Number((skill.catalog / 4) as f64),
            ];
            if tracked {
                cells.push(Cell::Number(skill.reads as f64));
                if !tight() {
                    cells.push(skill.disk.map_or(Cell::Text("—".into()), |bytes| {
                        Cell::Number((bytes / 4) as f64)
                    }));
                }
            }
            Row::new(format!("skill-{index}"), cells)
        })
        .collect();
    let mut columns = vec![
        Column::new("skill", "Skill"),
        narrow(
            Column::new("catalog", "Est. tokens in prompt")
                .end()
                .prefix("~"),
            6.0,
        ),
    ];
    if tracked {
        columns.push(narrow(Column::new("reads", "Opened").end(), 5.0));
        if !tight() {
            columns.push(narrow(
                Column::new("disk", "SKILL.md size").end().prefix("~"),
                5.0,
            ));
        }
    }
    let caption = if tracked {
        format!(
            "{} listed · {unread} never opened. \"In prompt\" is the catalog line every request carries; \"File\" is the whole SKILL.md.",
            analysis.skills.len()
        )
    } else {
        format!(
            "{} listed. \"In prompt\" is the catalog line every request carries. This log does not record which skills were opened.",
            analysis.skills.len()
        )
    };
    body.child(awareness(caption)).child(
        div().w_full().child(
            DataTable::new("prompt-skills", columns)
                .rows(rows)
                .density(Density::Compact),
        ),
    )
}

fn mcp_table(analysis: &Analysis) -> gpui::Div {
    let body = v_stack().w_full().gap_2();
    if analysis.mcp.is_empty() {
        return body.child(awareness("No MCP servers in this log."));
    }
    let rows: Vec<Row> = analysis
        .mcp
        .iter()
        .enumerate()
        .map(|(index, server)| {
            Row::new(
                format!("mcp-{index}"),
                if tight() {
                    vec![
                        Cell::Text(server.name.clone().into()),
                        Cell::Tag(server.status.clone().into(), tone_of_status(&server.status)),
                        Cell::Number((server.catalog / 4) as f64),
                    ]
                } else {
                    vec![
                        Cell::Text(server.name.clone().into()),
                        Cell::Tag(server.status.clone().into(), tone_of_status(&server.status)),
                        server.tools.map_or(Cell::Empty, |n| Cell::Number(n as f64)),
                        Cell::Number((server.catalog / 4) as f64),
                    ]
                },
            )
        })
        .collect();
    let mut columns = vec![
        Column::new("server", "Server"),
        narrow(Column::new("status", "Status"), 6.5),
    ];
    if !tight() {
        columns.push(narrow(Column::new("tools", "Tools").end(), 5.0));
    }
    columns.push(narrow(
        Column::new("catalog", "Est. tokens in prompt")
            .end()
            .prefix("~"),
        6.5,
    ));
    body.child(
        div().w_full().child(
            DataTable::new("prompt-mcp", columns)
                .rows(rows)
                .density(Density::Compact),
        ),
    )
}

/// Every tool by what it costs: its schema rides in every request, its results
/// ride in the transcript.
fn tool_cost_table(analysis: &Analysis) -> gpui::Div {
    let body = v_stack().w_full().gap_2();
    if analysis.tools.is_empty() {
        return body.child(awareness("No tool data in this log."));
    }
    let rows: Vec<Row> = analysis
        .tools
        .iter()
        .enumerate()
        .map(|(index, tool)| {
            Row::new(
                format!("cost-{index}"),
                if tight() {
                    vec![
                        Cell::Text(tool.name.clone().into()),
                        Cell::Number((tool.schema / 4) as f64),
                        Cell::Number((tool.results / 4) as f64),
                    ]
                } else {
                    vec![
                        Cell::Text(tool.name.clone().into()),
                        Cell::Number(tool.calls as f64),
                        Cell::Number((tool.schema / 4) as f64),
                        Cell::Number((tool.results / 4) as f64),
                    ]
                },
            )
        })
        .collect();
    let mut columns = vec![Column::new("tool", "Tool")];
    if !tight() {
        columns.push(narrow(Column::new("calls", "Calls").end(), 5.0));
    }
    let (schema, results) = if tight() { (4.5, 4.5) } else { (6.0, 6.5) };
    columns.push(narrow(
        Column::new("schema", "Definition").end().prefix("~"),
        schema,
    ));
    columns.push(narrow(
        Column::new("results", "Results (est. tokens)")
            .end()
            .prefix("~"),
        results,
    ));
    body.child(
        div().w_full().child(
            DataTable::new("prompt-tools", columns)
                .rows(rows)
                .density(Density::Compact),
        ),
    )
}

fn notes_list(analysis: &Analysis) -> gpui::Div {
    analysis
        .notes
        .iter()
        .fold(v_stack().w_full().gap_1(), |list, note| {
            list.child(awareness(note.clone()))
        })
}

pub(crate) fn pane_header(title: &str, detail: Option<String>) -> gpui::Div {
    let mut header = div()
        .h(px(40.))
        .px_3()
        .flex()
        .items_center()
        .gap_2()
        .border_b_1()
        .border_color(theme().border)
        .text_sm()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(div().w(px(3.)).h(px(16.)).rounded_sm().bg(theme().accent))
        .child(title.to_string());
    if let Some(detail) = detail {
        header = header
            .child(div().flex_1())
            .child(div().text_color(theme().muted).child(detail));
    }
    header
}

/// Sums the standing prompt slices across the shown sessions, costliest
/// first. Totals are indexed by `STANDING_LABELS` slot, so no pass hashes a
/// label or allocates until the rows are built. `Derived::refresh_shown`
/// folds this into `tax_all_of`'s single loop.
#[cfg(test)]
pub(crate) fn standing_tax_of(digests: &Digests, shown: &[usize]) -> Vec<(String, i64)> {
    let mut totals = [0_i64; STANDING_LABELS.len()];
    for &index in shown {
        let Some(digest) = digests.digest_of(index) else {
            continue;
        };
        for slice in &digest.standing {
            if slice.bytes <= 0 {
                continue;
            }
            totals[scan::standing_slot(&slice.kind)] += slice.bytes;
        }
    }
    costliest_first(
        STANDING_LABELS
            .iter()
            .zip(totals)
            .filter(|&(_, bytes)| bytes > 0)
            .map(|(label, bytes)| ((*label).to_string(), bytes))
            .collect(),
    )
}

/// `(name, session count, bytes)`, costliest first.
pub(crate) type TaxRow = (String, usize, i64);

/// The standing, skill, and MCP tables in one pass over the shown sessions.
pub(crate) struct TaxTables {
    pub(crate) standing: Vec<(String, i64)>,
    pub(crate) skills: Vec<TaxRow>,
    pub(crate) mcp: Vec<TaxRow>,
}

pub(crate) fn tax_all_of(digests: &Digests, shown: &[usize]) -> TaxTables {
    let mut skills: HashMap<&str, (usize, i64)> = HashMap::new();
    let mut mcp: HashMap<&str, (usize, i64)> = HashMap::new();
    let mut totals = [0_i64; STANDING_LABELS.len()];
    for &index in shown {
        let Some(digest) = digests.digest_of(index) else {
            continue;
        };
        for slice in &digest.standing {
            if slice.bytes <= 0 {
                continue;
            }
            totals[scan::standing_slot(&slice.kind)] += slice.bytes;
        }
        for item in &digest.skills {
            if item.bytes <= 0 {
                continue;
            }
            let slot = skills.entry(item.name.as_str()).or_insert((0, 0));
            slot.0 += 1;
            slot.1 += item.bytes;
        }
        for item in &digest.mcp {
            let slot = mcp.entry(item.name.as_str()).or_insert((0, 0));
            slot.0 += 1;
            slot.1 += item.bytes;
        }
    }
    TaxTables {
        standing: costliest_first(
            STANDING_LABELS
                .iter()
                .zip(totals)
                .filter(|&(_, bytes)| bytes > 0)
                .map(|(label, bytes)| ((*label).to_string(), bytes))
                .collect(),
        ),
        skills: costliest_first_triples(named_rows(skills)),
        mcp: costliest_first_triples(named_rows(mcp)),
    }
}

/// Clones a name only once per distinct row, at the end.
fn named_rows(rows: HashMap<&str, (usize, i64)>) -> Vec<TaxRow> {
    rows.into_iter()
        .map(|(name, (sessions, bytes))| (name.to_string(), sessions, bytes))
        .collect()
}

fn costliest_first(mut rows: Vec<(String, i64)>) -> Vec<(String, i64)> {
    rows.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
    rows
}

fn costliest_first_triples(mut rows: Vec<TaxRow>) -> Vec<TaxRow> {
    rows.sort_by(|left, right| right.2.cmp(&left.2).then_with(|| left.0.cmp(&right.0)));
    rows
}

/// One tax table on its own, as the bench and the equivalence tests read it.
#[cfg(test)]
pub(crate) fn tax_of(digests: &Digests, shown: &[usize], skills: bool) -> Vec<TaxRow> {
    let mut rows: HashMap<&str, (usize, i64)> = HashMap::new();
    for &index in shown {
        let Some(digest) = digests.digest_of(index) else {
            continue;
        };
        let items = if skills { &digest.skills } else { &digest.mcp };
        for item in items {
            if skills && item.bytes <= 0 {
                continue;
            }
            let slot = rows.entry(item.name.as_str()).or_insert((0, 0));
            slot.0 += 1;
            slot.1 += item.bytes;
        }
    }
    costliest_first_triples(named_rows(rows))
}

fn promptscope_settings(
    window: &PromptscopeWindow,
    cx: &mut Context<PromptscopeWindow>,
) -> gpui::Div {
    let mut body = div().flex().flex_col().gap_2();
    body = body.child(section_label("Update"));
    if window.update_text.is_empty() && !window.busy {
        body = body.child(awareness("Check whether promptscope is up to date."));
    }
    if window.busy {
        let label = if window.status.contains("Install") {
            "Installing update…"
        } else if window.status.contains("Check") {
            "Checking for updates…"
        } else {
            "Working…"
        };
        body = body.child(working_row("settings-wait", label));
    }
    if !window.update_text.is_empty() {
        body = body.child(text_block(&window.update_text));
    }
    body = body.child(update_control(window, cx));
    body = body.child(section_label("Library"));
    body = body.child(awareness(
        "Temporary and subagent sessions are sessions under /tmp and nested sessions. Hide them from the list.",
    ));
    let hide = window.hide_noise;
    body = body.child(quiet_button(
        "noise",
        if hide { "eye" } else { "eye-off" },
        if hide {
            "Show temporary and subagent"
        } else {
            "Hide temporary and subagent"
        },
        cx.listener(|this, _, _, cx| {
            this.hide_noise = !this.hide_noise;
            this.refilter();
            cx.notify();
        }),
    ));
    body = body.child(awareness(
        "Hide workspace folders that are no longer on disk. Sessions with no folder stay listed.",
    ));
    let hide_missing = window.hide_missing_workspaces;
    let live = window.live.clone();
    body = body.child(
        div()
            .id("missing-workspaces-tip")
            .tooltip(Tooltip::text(
                "Hide workspace folders that are no longer on disk. Sessions with no folder stay listed.",
            ))
            .child(quiet_button(
                "missing-workspaces",
                if hide_missing { "eye" } else { "eye-off" },
                if hide_missing {
                    "Show missing workspaces"
                } else {
                    "Hide missing workspaces"
                },
                cx.listener(move |this, _, _, cx| {
                    this.hide_missing_workspaces = !this.hide_missing_workspaces;
                    let on = this.hide_missing_workspaces;
                    live.update(cx, |live, cx| live.set_hide_missing_workspaces(on, cx));
                    this.release_hidden_place();
                    this.refilter();
                    cx.notify();
                }),
            )),
    );
    body = body.child(section_label("Window"));
    body = body.child(awareness(
        "With close to tray on, the red button and Cmd+W put the window away and the menu bar keeps watching sessions. Cmd+Q still quits.",
    ));
    let close_to_tray = window.live.read(cx).close_to_tray();
    let live = window.live.clone();
    body = body.child(quiet_button(
        "close-to-tray",
        if close_to_tray { "eye-off" } else { "eye" },
        if close_to_tray {
            "Close to tray: on"
        } else {
            "Close to tray: off"
        },
        cx.listener(move |_, _, _, cx| {
            live.update(cx, |live, cx| live.set_close_to_tray(!close_to_tray, cx));
        }),
    ));
    body
}

/// When a new version exists the button becomes Install and asks first.
fn update_control(
    window: &PromptscopeWindow,
    cx: &mut Context<PromptscopeWindow>,
) -> gpui::AnyElement {
    if window.update_ready {
        button(
            "install-update",
            "download",
            "Install update",
            cx.listener(|this, _, window, cx| this.install_update(window, cx)),
        )
        .into_any_element()
    } else {
        quiet_button(
            "check-update",
            "download",
            "Check for updates",
            cx.listener(|this, _, _, cx| this.check_update(cx)),
        )
        .into_any_element()
    }
}

/// Mark drawn before a session's title. One per source id in `AGENTS`;
/// anything the scanner hasn't named yet falls back to the scope glyph.
pub(crate) fn agent_mark(source: &str) -> &'static str {
    match source {
        "grok" => "agent-grok",
        "kiro-ide" => "agent-kiro",
        "kiro-cli" => "agent-kiro-cli",
        "omp" => "agent-omp",
        "pi" => "agent-pi",
        "devin" => "agent-devin",
        "dsh" => "agent-dsh",
        "qoder-cli" | "qoder-ide" => "agent-qoder",
        _ => "scope",
    }
}

/// Session counts for the source chips, one pass of their own as the bench
/// reads it. `Derived::refresh_library` folds these into its single loop.
#[cfg(test)]
pub(crate) fn source_counts_of(
    sessions: &[Session],
    workspace: Option<&str>,
    hide_noise: bool,
) -> HashMap<String, usize> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for session in sessions {
        if hide_noise && session.noise {
            continue;
        }
        if workspace.is_some_and(|workspace| workspace != session.cwd) {
            continue;
        }
        *counts.entry(session.source.as_str()).or_insert(0) += 1;
    }
    counts
        .into_iter()
        .map(|(source, count)| (source.to_string(), count))
        .collect()
}

/// Per-agent session counts for the overview breakdown, in `AGENTS` order.
#[cfg(test)]
pub(crate) fn agent_counts(
    sessions: &[Session],
    hide_noise: bool,
) -> Vec<(&'static str, &'static str, usize)> {
    let agent_slots: HashMap<&str, usize> = AGENTS
        .iter()
        .enumerate()
        .map(|(at, (id, _))| (*id, at))
        .collect();
    let mut counts = [0_usize; AGENTS.len()];
    for session in sessions {
        if hide_noise && session.noise {
            continue;
        }
        if let Some(at) = agent_slots.get(session.source.as_str()) {
            counts[*at] += 1;
        }
    }
    AGENTS
        .iter()
        .zip(counts)
        .filter_map(|((id, label), count)| (count > 0).then_some((*id, *label, count)))
        .collect()
}

/// Bytes of the transcripts in the current filter.
pub(crate) fn shown_bytes(sessions: &[Session], shown: &[usize]) -> u64 {
    shown
        .iter()
        .filter_map(|index| sessions.get(*index))
        .map(|session| session.bytes)
        .sum()
}

/// The window header names where you are, never the session: the session title
/// is the page's own heading. A session shows its workspace path.
fn editor_title(window: &PromptscopeWindow) -> String {
    if window.replay_open {
        return "Replay".into();
    }
    let cwd = window
        .selected
        .as_ref()
        .and_then(|id| window.sessions.iter().find(|session| &session.id == id))
        .map(|session| session.cwd.clone())
        .or_else(|| window.workspace.clone());
    match cwd {
        Some(cwd) if cwd.is_empty() => "(no workspace)".into(),
        Some(cwd) => ns_ui::display_path(&cwd),
        None => "Promptscope".into(),
    }
}

/// One sidebar workspace row: the folder name, a dim parent hint where names
/// collide, the session count, and the full path for the tooltip.
#[derive(PartialEq, Debug)]
pub(crate) struct WorkspaceRow {
    cwd: String,
    name: String,
    hint: String,
    count: usize,
    /// Lowercased exactly once, so sorting never allocates.
    sort_name: String,
    sort_hint: String,
}

/// One sidebar-count pass of its own, as the bench reads it.
/// `Derived::refresh_library` folds this into its single loop.
#[cfg(test)]
pub(crate) fn workspace_rows_of(sessions: &[Session], hide_noise: bool) -> Vec<WorkspaceRow> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for session in sessions {
        if hide_noise && session.noise {
            continue;
        }
        *counts.entry(session.cwd.as_str()).or_insert(0) += 1;
    }
    workspace_rows_from(counts)
}

fn workspace_rows_from(counts: HashMap<&str, usize>) -> Vec<WorkspaceRow> {
    let paths: Vec<String> = counts.keys().map(|cwd| (*cwd).to_string()).collect();
    let labels = ui::workspace_labels(&paths);
    let mut rows: Vec<WorkspaceRow> = paths
        .into_iter()
        .zip(labels)
        .map(|(cwd, (name, hint))| WorkspaceRow {
            count: counts[cwd.as_str()],
            sort_name: name.to_lowercase(),
            sort_hint: hint.to_lowercase(),
            cwd,
            name,
            hint,
        })
        .collect();
    rows.sort_by(|left, right| {
        left.sort_name
            .cmp(&right.sort_name)
            .then_with(|| left.sort_hint.cmp(&right.sort_hint))
            .then_with(|| left.cwd.cmp(&right.cwd))
    });
    rows
}

/// A sidebar row for a workspace. The name leads, the parent hint is dim, the
/// count sits at the right edge, and the tooltip carries the full path.
fn workspace_row(
    index: usize,
    row: &WorkspaceRow,
    picked: bool,
    cx: &mut Context<PromptscopeWindow>,
) -> impl IntoElement {
    let palette = theme();
    let cwd = row.cwd.clone();
    let full = if cwd.is_empty() {
        "No workspace recorded".to_string()
    } else {
        ns_ui::display_path(&cwd)
    };
    let title = div()
        .min_w(px(0.))
        .flex()
        .overflow_hidden()
        .whitespace_nowrap()
        .child(
            div()
                .flex_shrink_0()
                .text_color(palette.muted)
                .child(row.hint.clone()),
        )
        .child(div().min_w(px(0.)).truncate().child(row.name.clone()));
    let item = ListItem::new(
        SharedString::from(format!("cwd-{index}")),
        format!("{}{}", row.hint, row.name),
    )
    .leading(icon("folder"))
    .editor(title)
    .trailing(
        div()
            .text_color(palette.muted)
            .child(ui::grouped(row.count as i64)),
    )
    .selected(picked)
    .on_click(cx.listener(move |this, _, _, cx| {
        ns_ui::show_detail();
        this.leave_replay(cx);
        this.workspace = Some(cwd.clone());
        this.selected = None;
        this.ws_view = "sessions".into();
        this.report.clear();
        this.clear_trail();
        this.refilter();
        cx.notify();
    }));
    div()
        .id(SharedString::from(format!("cwd-tip-{index}")))
        .w_full()
        .h(px(36.))
        .flex()
        .items_center()
        .tooltip(Tooltip::text(full))
        .child(div().flex_1().min_w(px(0.)).child(item))
}

fn main() {
    ns_ui::use_tint(ns_ui::Tint::Promptscope);
    #[cfg(feature = "devtools")]
    ns_ui::open_dev_prepared("Promptscope", LiveCenter::start, |window, cx, live| {
        let memory = live.read(cx).memory();
        PromptscopeWindow::new(window, cx, live, memory)
    });
    #[cfg(not(feature = "devtools"))]
    ns_ui::open_prepared("Promptscope", LiveCenter::start, |window, cx, live| {
        let memory = live.read(cx).memory();
        PromptscopeWindow::new(window, cx, live, memory)
    });
}

/// Names `dev` handles. `spec()` lists these, and the match fallthrough checks them.
#[cfg(feature = "devtools")]
const DEV_COMMANDS: &[&str] = &[
    "state",
    "sessions",
    "filter",
    "workspace",
    "replay",
    "overview",
    "open",
    "detail",
    "step",
    "trail",
    "perf",
    "live",
    "settings",
    "popover",
    "panel-shot",
    "tray",
];

#[cfg(feature = "devtools")]
struct PromptDevState<'a> {
    busy: bool,
    sessions: usize,
    shown: usize,
    selected: Option<&'a str>,
    status: &'a str,
    screen: &'a str,
    tray: Value,
    live: Value,
}

/// Replay covers the window. An open session is next. A workspace uses its
/// pane, and everything else is the library overview.
#[cfg(feature = "devtools")]
fn prompt_screen(replay: bool, selected: bool, workspace: bool, ws_view: &str) -> &'static str {
    if replay {
        "replay"
    } else if selected {
        "session"
    } else if workspace {
        if ws_view == "overview" {
            "overview"
        } else {
            "workspace"
        }
    } else {
        "overview"
    }
}

#[cfg(feature = "devtools")]
fn prompt_state_value(state: &PromptDevState<'_>) -> Value {
    let selection = state.selected.map(|id| json!({"id": id}));
    json!({
        "busy": state.busy,
        "sessions": state.sessions,
        "shown": state.shown,
        "selected": state.selected,
        "status": state.status,
        "screen": state.screen,
        "selection": selection,
        "tray": state.tray,
        "live": state.live,
    })
}

/// What the tray and the watcher hold, for `ns-dev promptscope state`.
#[cfg(feature = "devtools")]
fn live_state_value(live: &LiveCenter) -> Value {
    let (working, waiting, warning) = live.counts();
    let snapshot = live.snapshot();
    let sessions: Vec<Value> = live
        .rows()
        .into_iter()
        .map(|session| {
            json!({
                "id": session.id,
                "source": session.source,
                "title": session.title,
                "state": session.state.label(),
                "idleMs": session.idle_ms,
            })
        })
        .collect();
    json!({
        "status": live.status().label(),
        "needsUpdate": live.needs_update(),
        "sequence": snapshot.map(|snapshot| snapshot.sequence),
        "at": snapshot.map(|snapshot| snapshot.at),
        "counts": {"working": working, "waiting": waiting, "warning": warning},
        "sessions": sessions,
    })
}

#[cfg(feature = "devtools")]
fn tray_state_value(cx: &gpui::App, live: &LiveCenter) -> Value {
    let (installed, working, warning, popover_open, main_open) = live.tray_summary(cx);
    json!({
        "installed": installed,
        "working": working,
        "anyError": warning,
        "popoverOpen": popover_open,
        "mainWindowOpen": main_open,
    })
}

#[cfg(feature = "devtools")]
fn prompt_state_schema() -> Value {
    ns_ui::state_schema(
        json!({
            "sessions": {"type": "integer", "minimum": 0},
            "shown": {"type": "integer", "minimum": 0},
            "selected": {"type": ["string", "null"]},
            "status": {"type": "string"},
            "tray": {"type": "object"},
            "live": {"type": "object"}
        }),
        &["sessions", "shown", "selected", "status"],
    )
}

#[cfg(feature = "devtools")]
fn dev_commands() -> Vec<ns_ui::DevCommand> {
    vec![
        ns_ui::DevCommand::new("state", "Read the window.", false),
        ns_ui::DevCommand::new(
            "sessions",
            "List sessions the current filters would show.",
            false,
        )
        .arg(
            "source",
            "string",
            false,
            "Source id, such as dsh. Omit for every source.",
        )
        .arg(
            "query",
            "string",
            false,
            "Case-insensitive match on id, title, or path.",
        )
        .arg(
            "limit",
            "integer",
            false,
            "How many rows to return. Default 10.",
        ),
        ns_ui::DevCommand::new("filter", "Set the source chip.", true).arg(
            "source",
            "string",
            false,
            "Source id, or null for every source.",
        ),
        ns_ui::DevCommand::new("workspace", "Open one workspace.", true).arg(
            "path",
            "string",
            true,
            "Workspace path.",
        ),
        ns_ui::DevCommand::new(
            "replay",
            "Open Replay, place its cursor, and select a session for analysis.",
            true,
        )
        .arg("range", "string", false, "\"6h\", \"24h\", or \"7d\".")
        .arg("at", "number", false, "Share of the window, from 0 to 1.")
        .arg("speed", "number", false, "Playback speed.")
        .arg("play", "boolean", false, "Start playback. Default false.")
        .arg("group", "string", false, "\"agent\" or \"workspace\".")
        .arg("select", "string", false, "Session id to analyze."),
        ns_ui::DevCommand::new(
            "overview",
            "Leave Replay and show the library overview.",
            true,
        ),
        ns_ui::DevCommand::new("open", "Open one session.", true)
            .arg(
                "id",
                "string",
                false,
                "Session id. Use this or source plus index.",
            )
            .arg(
                "source",
                "string",
                false,
                "Source id when picking by index.",
            )
            .arg(
                "index",
                "integer",
                false,
                "Index within that source. Default 0.",
            ),
        ns_ui::DevCommand::new("detail", "Scroll the session detail pane.", true).arg(
            "y",
            "number",
            false,
            "Points from the top. Default 0.",
        ),
        ns_ui::DevCommand::new("step", "Move to the next or previous session.", true).arg(
            "delta",
            "integer",
            false,
            "How many rows to move. Default 1. Negative steps backward.",
        ),
        ns_ui::DevCommand::new(
            "trail",
            "Set the open session's prompt and trail filters.",
            true,
        )
        .arg(
            "promptTab",
            "string",
            false,
            "standing, skills, mcp, tools, or notes.",
        )
        .arg(
            "tab",
            "string",
            false,
            "conversation, timeline, context, tools, or events.",
        )
        .arg(
            "turn",
            "integer",
            false,
            "Turn to show. Clears the zoom range.",
        )
        .arg(
            "failedOnly",
            "boolean",
            false,
            "When true, the trail shows failed events only.",
        )
        .arg(
            "hide",
            "string",
            false,
            "JSON array of kinds to hide, such as \"tool\".",
        )
        .arg(
            "range",
            "number",
            false,
            "JSON array of two numbers, the zoom window in milliseconds.",
        )
        .arg("select", "integer", false, "Index of the event to select."),
        ns_ui::DevCommand::new(
            "perf",
            "Time forced draws over the loaded library; writes promptscope-perf-<label>.json in the temp dir.",
            true,
        )
        .arg("label", "string", false, "Report name. Default run.")
        .arg("frames", "integer", false, "Frames per scenario. Default 40."),
        ns_ui::DevCommand::new(
            "live",
            "Read the watcher status and the live sessions the tray would show.",
            false,
        ),
        ns_ui::DevCommand::new("settings", "Open or close the settings column.", true).arg(
            "open",
            "boolean",
            false,
            "Default true.",
        ),
        ns_ui::DevCommand::new("popover", "Open or close the tray popover.", true).arg(
            "open",
            "boolean",
            false,
            "True opens the popover. Default true.",
        ),
        ns_ui::DevCommand::new(
            "panel-shot",
            "Draw the open popover to a PNG without raising it.",
            false,
        )
        .arg(
            "path",
            "string",
            true,
            "File path to write. Parent directories must exist.",
        ),
        ns_ui::DevCommand::new(
            "tray",
            "Read the status item, the popover, and the main window.",
            false,
        ),
    ]
}

/// A listed command with no match arm is a bug. Anything else is unknown.
#[cfg(feature = "devtools")]
fn reject_unknown(command: &str) -> String {
    if DEV_COMMANDS.contains(&command) {
        format!("command \"{command}\" is listed but has no handler")
    } else {
        ns_ui::unknown_command(command)
    }
}

/// Commands for the dev control channel. They set the same state a press would,
/// then `cx.notify()`, so the next frame is what a person would see after that press.
#[cfg(feature = "devtools")]
impl ns_ui::DevControl for PromptscopeWindow {
    fn spec() -> ns_ui::DevSpec {
        ns_ui::DevSpec {
            commands: dev_commands(),
            state_schema: prompt_state_schema(),
        }
    }

    fn dev(
        &mut self,
        command: &str,
        args: &Value,
        cx: &mut Context<Self>,
    ) -> Result<Value, String> {
        use serde_json::json;
        let text = |key: &str| args.get(key).and_then(Value::as_str);
        match command {
            // {"cmd":"state"}: where the window is.
            "state" => {
                let screen = prompt_screen(
                    self.replay_open,
                    self.selected.is_some(),
                    self.workspace.is_some(),
                    self.ws_view.as_ref(),
                );
                let (tray, live) = {
                    let live = self.live.read(cx);
                    (tray_state_value(cx, live), live_state_value(live))
                };
                Ok(prompt_state_value(&PromptDevState {
                    busy: self.busy,
                    sessions: self.sessions.len(),
                    shown: self.shown.len(),
                    selected: self.selected.as_deref(),
                    status: self.status.as_str(),
                    screen,
                    tray,
                    live,
                }))
            }
            // {"cmd":"sessions","source":"dsh","limit":10}: what a filter would list.
            "sessions" => {
                let source = text("source");
                let needle = text("query").unwrap_or("").to_lowercase();
                let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(10) as usize;
                let rows: Vec<Value> = self
                    .sessions
                    .iter()
                    .filter(|s| source.is_none_or(|src| s.source == src))
                    .filter(|s| {
                        needle.is_empty()
                            || s.id.to_lowercase().contains(&needle)
                            || s.title.to_lowercase().contains(&needle)
                            || s.cwd.to_lowercase().contains(&needle)
                    })
                    .take(limit)
                    .map(|s| json!({"id": s.id, "source": s.source, "title": s.title, "bytes": s.bytes}))
                    .collect();
                Ok(json!(rows))
            }
            // {"cmd":"filter","source":"dsh"} or {"source":null} for all.
            "filter" => {
                self.set_source(text("source").map(str::to_string));
                cx.notify();
                Ok(json!({"shown": self.shown.len()}))
            }
            // {"cmd":"workspace","path":"/path/to/workspace"}.
            "workspace" => {
                let path = text("path").ok_or("path is required")?.to_string();
                self.leave_replay(cx);
                ns_ui::show_detail();
                self.workspace = Some(path);
                self.selected = None;
                self.report.clear();
                self.clear_trail();
                self.refilter();
                cx.notify();
                Ok(json!({"workspace": self.workspace}))
            }
            // {"cmd":"replay","range":"24h","at":0.5,"group":"workspace","select":"dsh:…"}:
            // at is a share of the window; select does not move the cursor.
            "replay" => {
                self.replay_open = true;
                self.workspace = None;
                self.selected = None;
                self.report.clear();
                self.clear_trail();
                self.refilter();
                if let Some(range) = text("range") {
                    if !replay::RANGES.iter().any(|(id, ..)| *id == range) {
                        return Err(format!("range is one of 6h, 24h, 7d, not {range}"));
                    }
                    self.replay_range = range.to_string().into();
                    self.refresh_replay_window();
                }
                if let Some(group) = text("group") {
                    if group != "agent" && group != "workspace" {
                        return Err(format!("group is agent or workspace, not {group}"));
                    }
                    self.replay_group = group.to_string().into();
                }
                if let Some(share) = args.get("at").and_then(Value::as_f64) {
                    let span = self.replay_window().map_or(1.0, |window| window.span());
                    self.replay_at = share.clamp(0.0, 1.0) * span;
                }
                if let Some(speed) = args.get("speed").and_then(Value::as_f64) {
                    let speed = speed as f32;
                    if !replay::supports_speed(speed) {
                        return Err(format!(
                            "speed is one of 0.5, 0.75, 1, 1.25, 1.5, 2, not {speed}"
                        ));
                    }
                    self.replay_speed = speed;
                }
                if let Some(id) = text("select") {
                    if !self.sessions.iter().any(|session| session.id == id) {
                        return Err(format!("no session with id {id}"));
                    }
                    self.select_replay_session(id.to_string(), false, cx);
                }
                let play = args.get("play").and_then(Value::as_bool).unwrap_or(false);
                self.set_replay_playing(play, cx);
                Ok(json!({
                    "replay": true,
                    "at": self.replay_at,
                    "playing": self.replay_playing,
                    "group": self.replay_group,
                    "selected": self.replay_selected,
                }))
            }
            "settings" => {
                self.settings_open = args
                    .get("open")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(true);
                cx.notify();
                Ok(serde_json::json!({ "open": self.settings_open }))
            }
            "overview" => {
                self.leave_replay(cx);
                ns_ui::show_detail();
                self.workspace = None;
                self.selected = None;
                self.report.clear();
                self.clear_trail();
                self.refilter();
                cx.notify();
                Ok(json!("overview"))
            }
            // {"cmd":"open","id":"dsh:…"} or {"cmd":"open","source":"dsh","index":0}.
            "open" => {
                let id = match (text("id"), text("source")) {
                    (Some(id), _) => id.to_string(),
                    (None, source) => {
                        let index = args.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                        self.sessions
                            .iter()
                            .filter(|s| source.is_none_or(|src| s.source == src))
                            .nth(index)
                            .map(|s| s.id.clone())
                            .ok_or("no session matches")?
                    }
                };
                if !self.sessions.iter().any(|s| s.id == id) {
                    return Err(format!("no session {id}"));
                }
                self.open(id.clone(), cx);
                Ok(json!(id))
            }
            // {"cmd":"detail","y":600}: scroll the session detail pane to y points from its top.
            "detail" => {
                let y = args.get("y").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                self.session_detail_scroll
                    .set_offset(gpui::point(px(0.), px(-y)));
                cx.notify();
                Ok(json!({"y": y, "max": f32::from(self.session_detail_scroll.max_offset().y)}))
            }
            // {"cmd":"step","delta":1}: the next (or previous) session in the list, as Down or Up does.
            "step" => {
                let delta = args.get("delta").and_then(Value::as_i64).unwrap_or(1);
                self.step(delta as isize, cx);
                Ok(json!({"selected": self.selected}))
            }
            // {"cmd":"trail","tab":"events","turn":3,"failedOnly":true,"hide":["tool"]}
            "trail" => {
                if let Some(tab) = text("promptTab") {
                    if !PROMPT_TABS.iter().any(|(id, _)| *id == tab) {
                        return Err(format!(
                            "promptTab is one of standing, skills, mcp, tools, notes, not {tab}"
                        ));
                    }
                    self.prompt_tab = tab.to_string().into();
                }
                if let Some(tab) = text("tab") {
                    if !TRAIL_TABS.iter().any(|(id, _)| *id == tab) {
                        return Err(format!(
                            "tab is one of conversation, timeline, context, tools, events, not {tab}"
                        ));
                    }
                    self.trail_tab = tab.to_string().into();
                }
                if args.get("turn").is_some() {
                    self.trail_turn = args.get("turn").and_then(Value::as_i64);
                    self.trail_range = None;
                    self.trail_selected = None;
                }
                if let Some(on) = args.get("failedOnly").and_then(Value::as_bool) {
                    self.trail_failed_only = on;
                    self.trail_range = None;
                }
                if let Some(list) = args.get("hide").and_then(Value::as_array) {
                    self.trail_hidden = list
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect();
                    self.trail_range = None;
                }
                if let Some(range) = args.get("range").and_then(Value::as_array)
                    && let [from, to] =
                        range.iter().filter_map(Value::as_f64).collect::<Vec<_>>()[..]
                {
                    self.trail_range = Some((from, to));
                }
                if let Some(index) = args.get("select").and_then(Value::as_u64) {
                    self.trail_selected = Some(index as usize);
                }
                cx.notify();
                Ok(json!({
                    "tab": self.trail_tab.to_string(),
                    "events": self.trajectory.len(),
                    "prompt": {
                        "tab": self.prompt_tab.to_string(),
                        "standing": self.analysis.standing.len(),
                        "skills": self.analysis.skills.len(),
                        "mcp": self.analysis.mcp.len(),
                        "tools": self.analysis.tools.len(),
                        "notes": self.analysis.notes.len(),
                    },
                }))
            }
            // {"cmd":"perf","label":"before","frames":40}
            "perf" => {
                let label = text("label").unwrap_or("run").to_string();
                let frames = args.get("frames").and_then(Value::as_u64).unwrap_or(40) as usize;
                perf::start(self, &label, frames.clamp(1, 1000), cx)
            }
            // {"cmd":"live"}: the watcher and the rows the tray would show.
            "live" => Ok(live_state_value(self.live.read(cx))),
            // {"cmd":"popover","open":true}: show or hide the tray popover. The
            // dev channel never activates the app; a real tray click does. The
            // panel opens on the next effect cycle, so this reports the request.
            "popover" => {
                let want = args.get("open").and_then(Value::as_bool).unwrap_or(true);
                if want {
                    self.live.update(cx, |live, cx| live.show_panel(false, cx));
                } else {
                    self.live.update(cx, |live, cx| live.close_panel(cx));
                }
                Ok(json!({"open": want}))
            }
            // {"cmd":"panel-shot","path":"/tmp/p.png"}: the popover is its own window.
            "panel-shot" => {
                let path = text("path").ok_or("path is required")?;
                let handle = {
                    let live = self.live.read(cx);
                    live.panel_window(cx)
                };
                let handle = handle.ok_or("the popover is not open")?;
                ns_ui::capture_window(cx, handle, std::path::Path::new(path))
            }
            // {"cmd":"tray"}
            "tray" => {
                let live = self.live.read(cx);
                Ok(tray_state_value(cx, live))
            }
            other => Err(reject_unknown(other)),
        }
    }
}

#[cfg(all(test, feature = "devtools"))]
mod dev_contract_tests {
    use super::{
        DEV_COMMANDS, PromptDevState, PromptscopeWindow, prompt_screen, prompt_state_value,
        reject_unknown,
    };
    use ns_ui::DevControl;

    #[test]
    fn spec_names_match_the_command_list() {
        let spec = PromptscopeWindow::spec();
        let names: Vec<&str> = spec
            .commands
            .iter()
            .map(|command| command.name.as_str())
            .collect();
        assert_eq!(names, DEV_COMMANDS);
    }

    #[test]
    fn an_unlisted_command_points_at_help() {
        assert_eq!(reject_unknown("nope"), ns_ui::unknown_command("nope"));
        assert!(reject_unknown("state").contains("listed"));
    }

    #[test]
    fn argument_kinds_are_protocol_kinds() {
        for command in PromptscopeWindow::spec().commands {
            for arg in command.args {
                assert!(
                    ns_ui::ARG_KINDS.contains(&arg.kind.as_str()),
                    "{} {}",
                    command.name,
                    arg.kind
                );
            }
        }
    }

    #[test]
    fn state_schema_requires_the_contract_keys() {
        let schema = PromptscopeWindow::spec().state_schema;
        assert_eq!(
            schema["$schema"],
            "https://json-schema.org/draft/2020-12/schema"
        );
        assert_eq!(schema["type"], "object");
        let required = schema["required"].as_array().expect("required");
        for key in ["protocol", "app", "screen", "selection", "busy"] {
            assert!(required.iter().any(|item| item == key), "{key}");
        }
    }

    #[test]
    fn screen_follows_replay_then_the_open_session_then_the_workspace() {
        assert_eq!(prompt_screen(true, true, true, "sessions"), "replay");
        assert_eq!(prompt_screen(false, true, true, "sessions"), "session");
        assert_eq!(prompt_screen(false, false, true, "sessions"), "workspace");
        assert_eq!(prompt_screen(false, false, true, "overview"), "overview");
        assert_eq!(prompt_screen(false, false, false, "sessions"), "overview");
    }

    #[test]
    fn a_fixture_state_keeps_old_keys_and_the_contract() {
        let stamped = ns_ui::stamp_state(
            prompt_state_value(&PromptDevState {
                busy: true,
                sessions: 8,
                shown: 3,
                selected: Some("dsh:one"),
                status: "Ready",
                screen: "session",
                tray: serde_json::json!({"installed": true}),
                live: serde_json::json!({"status": "live"}),
            }),
            "promptscope",
        );
        assert_eq!(stamped["busy"], true);
        assert_eq!(stamped["sessions"], 8);
        assert_eq!(stamped["shown"], 3);
        assert_eq!(stamped["selected"], "dsh:one");
        assert_eq!(stamped["status"], "Ready");
        assert_eq!(stamped["screen"], "session");
        assert_eq!(stamped["selection"]["id"], "dsh:one");
        assert_eq!(stamped["tray"]["installed"], true);
        assert_eq!(stamped["live"]["status"], "live");
        assert_eq!(stamped["protocol"], 1);
        assert_eq!(stamped["app"], "promptscope");

        let empty = ns_ui::stamp_state(
            prompt_state_value(&PromptDevState {
                busy: false,
                sessions: 0,
                shown: 0,
                selected: None,
                status: "Scanning",
                screen: "overview",
                tray: serde_json::json!({}),
                live: serde_json::json!({}),
            }),
            "promptscope",
        );
        assert!(empty["selected"].is_null());
        assert!(empty["selection"].is_null());
        assert_eq!(empty["screen"], "overview");
        assert_eq!(empty["busy"], false);
    }
}

#[cfg(test)]
mod tax_equivalence {
    //! The single-pass GN-103 aggregations must reproduce the original
    //! per-id lookups exactly: same rows, order, numbers, labels.

    use super::{
        Derived, Digest, Digests, HashMap, Session, agent_counts, source_counts_of,
        standing_tax_of, tax_all_of, tax_of, workspace_rows_of,
    };
    use crate::bench::synthetic_library;
    use crate::scan::{Named, STANDING_LABELS, Slice, slice_label, standing_slot};

    /// The original aggregation, keyed by session id with one `String`
    /// allocation per label, kept as the reference.
    fn legacy_standing(
        sessions: &[Session],
        digests: &HashMap<String, Digest>,
        shown: &[usize],
    ) -> Vec<(String, i64)> {
        let mut rows: HashMap<String, i64> = HashMap::new();
        for index in shown {
            let Some(session) = sessions.get(*index) else {
                continue;
            };
            let Some(digest) = digests.get(&session.id) else {
                continue;
            };
            for slice in &digest.standing {
                if slice.bytes <= 0 {
                    continue;
                }
                *rows
                    .entry(slice_label(&slice.kind).to_string())
                    .or_insert(0) += slice.bytes;
            }
        }
        let mut out: Vec<(String, i64)> = rows.into_iter().collect();
        out.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
        out
    }

    /// The original per-name aggregation, cloning every name it meets.
    fn legacy_tax(
        sessions: &[Session],
        digests: &HashMap<String, Digest>,
        shown: &[usize],
        skills: bool,
    ) -> Vec<(String, usize, i64)> {
        let mut rows: HashMap<String, (usize, i64)> = HashMap::new();
        for index in shown {
            let Some(session) = sessions.get(*index) else {
                continue;
            };
            let Some(digest) = digests.get(&session.id) else {
                continue;
            };
            let items = if skills { &digest.skills } else { &digest.mcp };
            for item in items {
                if skills && item.bytes <= 0 {
                    continue;
                }
                let slot = rows.entry(item.name.clone()).or_insert((0, 0));
                slot.0 += 1;
                slot.1 += item.bytes;
            }
        }
        let mut out: Vec<(String, usize, i64)> = rows
            .into_iter()
            .map(|(name, (sessions, bytes))| (name, sessions, bytes))
            .collect();
        out.sort_by(|left, right| right.2.cmp(&left.2).then_with(|| left.0.cmp(&right.0)));
        out
    }

    /// The synthetic library plus hand-built sessions for the edges the
    /// generator never makes: zero- and negative-byte entries, unknown
    /// standing kinds, a source outside `AGENTS`, sessions without digests.
    fn edge_library() -> (Vec<Session>, HashMap<String, Digest>) {
        let (mut sessions, mut digests) = synthetic_library(2_000);
        let mut push = |id: &str, source: &str, cwd: &str, noise: bool, digest: Option<Digest>| {
            sessions.push(Session {
                id: id.to_string(),
                source: source.to_string(),
                title: format!("edge {id}"),
                cwd: cwd.to_string(),
                model: String::new(),
                agent: String::new(),
                locator: String::new(),
                updated: 1_792_886_400.0,
                bytes: 1_000,
                noise,
                fingerprint: String::new(),
                search_key: String::new(),
            });
            if let Some(digest) = digest {
                digests.insert(id.to_string(), digest);
            }
        };
        push(
            "edge:zero-mcp",
            "unknown-agent",
            "",
            false,
            Some(Digest {
                skills: vec![Named {
                    name: "codebase-map".into(),
                    bytes: 0,
                    detail: String::new(),
                }],
                mcp: vec![
                    Named {
                        name: "filesystem".into(),
                        bytes: 0,
                        detail: String::new(),
                    },
                    Named {
                        name: "github".into(),
                        bytes: 500,
                        detail: String::new(),
                    },
                ],
                standing: vec![
                    Slice {
                        kind: "system".into(),
                        bytes: 100,
                    },
                    Slice {
                        kind: "wat".into(),
                        bytes: 300,
                    },
                    Slice {
                        kind: "user".into(),
                        bytes: -5,
                    },
                    Slice {
                        kind: "mcp".into(),
                        bytes: 0,
                    },
                ],
                context_percent: None,
            }),
        );
        push("edge:no-digest", "codex", "/edge/x", false, None);
        push(
            "edge:noisy",
            "grok",
            "/edge/x",
            true,
            Some(Digest {
                skills: vec![Named {
                    name: "gitbutler".into(),
                    bytes: 42,
                    detail: String::new(),
                }],
                mcp: Vec::new(),
                standing: Vec::new(),
                context_percent: None,
            }),
        );
        for id in ["edge:dup-a", "edge:dup-b"] {
            push(
                id,
                "pi",
                "/edge/dup",
                false,
                Some(Digest {
                    skills: vec![Named {
                        name: "rust-gpui".into(),
                        bytes: 7,
                        detail: String::new(),
                    }],
                    mcp: vec![Named {
                        name: "postgres".into(),
                        bytes: 10,
                        detail: String::new(),
                    }],
                    standing: vec![Slice {
                        kind: "steering".into(),
                        bytes: 11,
                    }],
                    context_percent: None,
                }),
            );
        }
        (sessions, digests)
    }

    fn shown_variants(sessions: &[Session]) -> Vec<Vec<usize>> {
        let all: Vec<usize> = (0..sessions.len()).collect();
        vec![
            all.clone(),
            (0..sessions.len()).step_by(3).collect(),
            super::filter_sessions(sessions, "gpu", None, None, true, None, 0.0),
            [all, vec![sessions.len(), sessions.len() + 9]].concat(),
            Vec::new(),
        ]
    }

    #[test]
    fn the_shown_side_aggregates_match_the_legacy_ones() {
        let (sessions, map) = edge_library();
        let digests = Digests::new(map.clone(), &sessions);
        for shown in &shown_variants(&sessions) {
            assert_eq!(
                standing_tax_of(&digests, shown),
                legacy_standing(&sessions, &map, shown),
                "standing"
            );
            assert_eq!(
                tax_of(&digests, shown, true),
                legacy_tax(&sessions, &map, shown, true),
                "skills"
            );
            assert_eq!(
                tax_of(&digests, shown, false),
                legacy_tax(&sessions, &map, shown, false),
                "mcp"
            );
            let taxes = tax_all_of(&digests, shown);
            assert_eq!(
                taxes.standing,
                legacy_standing(&sessions, &map, shown),
                "tax_all standing"
            );
            assert_eq!(
                taxes.skills,
                legacy_tax(&sessions, &map, shown, true),
                "tax_all skills"
            );
            assert_eq!(
                taxes.mcp,
                legacy_tax(&sessions, &map, shown, false),
                "tax_all mcp"
            );
        }
    }

    #[test]
    fn the_digest_index_resolves_like_the_map() {
        let (sessions, map) = edge_library();
        let digests = Digests::new(map.clone(), &sessions);
        for (index, session) in sessions.iter().enumerate() {
            assert_eq!(digests.get(&session.id), map.get(&session.id));
            assert_eq!(digests.digest_of(index), map.get(&session.id));
        }
        assert_eq!(digests.get("edge:missing"), None);
    }

    #[test]
    fn the_library_counts_match_the_separate_passes() {
        let (sessions, _map) = edge_library();
        let some_cwd = sessions
            .iter()
            .find(|session| !session.cwd.is_empty())
            .map(|session| session.cwd.clone())
            .unwrap();
        let scopes = [
            None,
            Some(String::new()),
            Some(some_cwd),
            Some("/nonexistent".to_string()),
        ];
        for workspace in &scopes {
            let workspace = workspace.as_deref();
            for hide_noise in [true, false] {
                let mut derived = Derived::default();
                derived.refresh_library(&sessions, workspace, hide_noise, None, 0.0, String::new());
                assert_eq!(
                    derived.source_counts,
                    source_counts_of(&sessions, workspace, hide_noise)
                );
                assert_eq!(
                    derived.agent_breakdown,
                    agent_counts(&sessions, hide_noise)
                        .into_iter()
                        .map(|(_, label, count)| (label.to_string(), count as i64))
                        .collect::<Vec<_>>()
                );
                assert_eq!(derived.workspaces, workspace_rows_of(&sessions, hide_noise));
            }
        }
    }

    /// The label table behind the indexed standing totals stays in sync with
    /// `slice_label`, including the `Other` fallback.
    #[test]
    fn the_standing_label_table_covers_slice_label() {
        for kind in [
            "system",
            "skills",
            "mcp",
            "rules",
            "toolDefs",
            "user",
            "assistant",
            "toolResult",
            "reasoning",
            "steering",
            "wat",
            "",
        ] {
            let slot = standing_slot(kind);
            assert!(slot < STANDING_LABELS.len());
            assert_eq!(STANDING_LABELS[slot], slice_label(kind));
        }
        assert_eq!(
            slice_label("wat"),
            "Other",
            "unknown kinds merge into Other"
        );
    }
}

#[cfg(test)]
mod time_filter {
    use super::{Session, filter_sessions, since_of};

    fn session(id: &str, updated: f64) -> Session {
        Session {
            id: id.into(),
            source: "omp".into(),
            title: id.into(),
            cwd: "/work".into(),
            model: String::new(),
            agent: String::new(),
            locator: String::new(),
            updated,
            bytes: 0,
            noise: false,
            fingerprint: String::new(),
            search_key: id.into(),
        }
    }

    #[test]
    fn range_keeps_only_sessions_newer_than_the_cutoff() {
        let now = 1_000_000.0;
        let sessions = [
            session("fresh", now - 60.0),
            session("edge", now - 3_600.0),
            session("old", now - 3_601.0),
        ];
        let kept = |range: &str| {
            filter_sessions(&sessions, "", None, None, true, None, since_of(range, now))
        };
        assert_eq!(kept("1h"), vec![0, 1]);
        assert_eq!(kept("all"), vec![0, 1, 2]);
        // An id nobody knows must not hide the library.
        assert_eq!(kept("bogus"), vec![0, 1, 2]);
    }
}

#[cfg(test)]
mod missing_workspaces {
    use std::collections::HashSet;
    use std::fs;
    use std::path::PathBuf;

    use super::{Derived, Session, filter_sessions, missing_cwds};

    fn session(id: &str, source: &str, cwd: &str, updated: f64) -> Session {
        Session {
            id: id.into(),
            source: source.into(),
            title: id.into(),
            cwd: cwd.into(),
            model: String::new(),
            agent: String::new(),
            locator: String::new(),
            updated,
            bytes: 0,
            noise: false,
            fingerprint: String::new(),
            search_key: String::new(),
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("promptscope-ws-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn hiding_missing_workspaces_drops_only_folders_gone_from_disk() {
        let root = scratch("hide");
        let live = root.join("live");
        fs::create_dir_all(&live).unwrap();
        let live_cwd = live.to_string_lossy().into_owned();
        let gone_cwd = root.join("gone").to_string_lossy().into_owned();
        let sessions = [
            session("live", "omp", &live_cwd, 30.0),
            session("gone", "omp", &gone_cwd, 20.0),
            session("none", "omp", "", 10.0),
        ];
        let missing = missing_cwds(&sessions);
        assert_eq!(missing, HashSet::from([gone_cwd.clone()]));

        let shown = |gone: Option<&HashSet<String>>| {
            filter_sessions(&sessions, "", None, None, false, gone, 0.0)
        };
        assert_eq!(shown(None), vec![0, 1, 2]);
        assert_eq!(shown(Some(&missing)), vec![0, 2]);
        assert_eq!(
            filter_sessions(&sessions, "", None, Some(&gone_cwd), false, None, 0.0),
            vec![1]
        );
        assert!(
            filter_sessions(
                &sessions,
                "",
                None,
                Some(&gone_cwd),
                false,
                Some(&missing),
                0.0
            )
            .is_empty()
        );

        let mut derived = Derived::default();
        derived.refresh_library(&sessions, None, false, Some(&missing), 0.0, String::new());
        let cwds: HashSet<&str> = derived
            .workspaces
            .iter()
            .map(|row| row.cwd.as_str())
            .collect();
        assert_eq!(cwds, HashSet::from([live_cwd.as_str(), ""]));
        assert_eq!(derived.source_counts.get("omp").copied(), Some(2));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_guessed_or_relative_path_is_never_called_missing() {
        let root = scratch("guess");
        // What the Cursor scanner reads back for a real folder named `my-app`.
        let guessed = root.join("my/app").to_string_lossy().into_owned();
        let sessions = [
            session("cursor", "cursor", &guessed, 2.0),
            session("relative", "omp", "not/absolute", 1.0),
        ];
        assert!(missing_cwds(&sessions).is_empty());

        // Another agent that recorded the same path is real evidence.
        let both = [
            session("cursor", "cursor", &guessed, 2.0),
            session("claude", "claude", &guessed, 1.0),
        ];
        assert_eq!(missing_cwds(&both), HashSet::from([guessed.clone()]));

        let _ = fs::remove_dir_all(&root);
    }
}
