//! Promptscope's window. The library index, filters, tax cache, reveal, and
//! copy live here. `promptscope report` still writes the per-session analysis.

#[cfg(test)]
mod bench;
mod convo;
#[cfg(feature = "devtools")]
mod devinput;
mod lanes;
mod live;
mod panel;
#[cfg(feature = "devtools")]
mod perf;
mod replay;
mod scan;
mod settings;
mod tables;
mod trail;
mod tray;
mod ui;
mod views;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{
    AnyWindowHandle, AppContext as _, ClipboardItem, Context, Div, Entity, FocusHandle,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render, ScrollHandle,
    ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, div, prelude::FluentBuilder as _, px,
};
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::description_list::{DescriptionItem, DescriptionList};
use gpui_kit::component::dialog::DialogButtonProps;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::list::{ListEvent, ListState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::setting::{
    SettingField, SettingGroup, SettingItem, SettingPage, Settings,
};
use gpui_kit::component::sidebar::{Sidebar, SidebarGroup, SidebarMenu, SidebarMenuItem};
use gpui_kit::component::slider::{SliderEvent, SliderState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::{
    ActiveTheme as _, IndexPath, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use ns_ui::Machine;
use scan::{Digest, Library, Reference, STANDING_LABELS, Session};
use serde_json::Value;
#[cfg(feature = "devtools")]
use serde_json::json;

use crate::live::{LiveCenter, LiveTarget, WindowMemory};
pub(crate) use crate::trail::{count, origin, took};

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

/// What each measured session carries, keyed by session id, plus each session's
/// resolved slot so the tax passes never re-hash the ids. `slots` is parallel to
/// the session list; it fills up as the sessions are measured.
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

    /// Files the measurement of the session sitting at `index`.
    fn insert(&mut self, index: usize, id: String, digest: Digest) {
        let slot = self.list.len() as u32;
        self.list.push(digest);
        self.by_id.insert(id, slot);
        if let Some(entry) = self.slots.get_mut(index) {
            *entry = Some(slot);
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
    /// How many of the shown sessions are in the prompt totals.
    measured: usize,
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
        self.measured = shown
            .iter()
            .filter(|&&index| digests.digest_of(index).is_some())
            .count();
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
    /// The machine this window reads, for life; None is this Mac. The tray and
    /// the settings always belong to this Mac.
    machine: Option<Machine>,
    machines: Entity<ns_ui::MachinePicker>,
    sessions: Vec<Session>,
    digests: Digests,
    /// Sessions are still being measured in the background.
    measuring: bool,
    skipped: u32,
    notes: String,
    query: String,
    /// Kit's input owns the caret, selection, and undo history; the
    /// subscription mirrors its value into `query`, which the filter reads.
    query_input: Entity<InputState>,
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
    jobs: Jobs,
    status: String,
    generation: u64,
    update_text: String,
    update_ready: bool,
    update_url: String,
    /// The running app bundle's version, read once when the window opens.
    version: String,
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
    session_detail_scroll: ScrollHandle,
    /// The session list. It owns its keyboard focus and Up/Down.
    list: Entity<ListState<views::SessionRows>>,
    _list_sub: Subscription,
    /// A row the next frame scrolls to, and a search box it empties: both
    /// need the window, which the callers do not have.
    list_scroll: Option<(usize, ScrollStrategy)>,
    clear_search: bool,
    replay_slider: Entity<SliderState>,
    _slider_sub: Subscription,
    tables: Tables,
    /// Focused while Settings is up, so Escape closes it.
    settings_focus: FocusHandle,
    settings_focused: bool,
    /// Takes the keyboard when no widget has it, so Escape is always heard.
    page_focus: FocusHandle,
    window_handle: AnyWindowHandle,
    /// Width of the area beside the sidebar, from the last frame.
    content_width: f32,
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

/// The data tables of the trajectory and prompt tabs. Each keeps its sort and
/// column widths between frames.
struct Tables {
    trail_tools: tables::Table,
    events: tables::Table,
    standing: tables::Table,
    skills: tables::Table,
    mcp: tables::Table,
    tool_cost: tables::Table,
}

impl Tables {
    fn new(window: &mut Window, cx: &mut gpui::App) -> Self {
        Self {
            trail_tools: tables::new_table(window, cx),
            events: tables::new_table(window, cx),
            standing: tables::new_table(window, cx),
            skills: tables::new_table(window, cx),
            mcp: tables::new_table(window, cx),
            tool_cost: tables::new_table(window, cx),
        }
    }
}

/// Quiet period after a keystroke before the list refilters.
const QUERY_DEBOUNCE_MS: u64 = 130;
/// How long one background step measures before the page shows its results.
const MEASURE_BATCH: Duration = Duration::from_millis(400);

/// Reports kept for the Replay analysis panel. Older ones are read again.
const REPLAY_REPORT_CACHE: usize = 32;

/// Which background jobs the window is waiting for. Each ends only itself.
#[derive(Clone, Copy, Default)]
struct Jobs {
    scan: bool,
    /// An update check or install.
    update: bool,
}

impl Jobs {
    fn set_scanning(&mut self, on: bool) {
        self.scan = on;
    }

    fn set_updating(&mut self, on: bool) {
        self.update = on;
    }

    fn scanning(self) -> bool {
        self.scan
    }

    fn updating(self) -> bool {
        self.update
    }

    fn any(self) -> bool {
        self.scanning() || self.updating()
    }
}

impl PromptscopeWindow {
    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        live: Entity<LiveCenter>,
        memory: Rc<RefCell<WindowMemory>>,
    ) -> Self {
        Self::new_on(None, window, cx, live, memory)
    }

    fn new_on(
        machine: Option<Machine>,
        window: &mut Window,
        cx: &mut Context<Self>,
        live: Entity<LiveCenter>,
        memory: Rc<RefCell<WindowMemory>>,
    ) -> Self {
        let owner = cx.weak_entity();
        let picker = ns_ui::MachinePicker::new(
            scan::REMOTE,
            machine.clone(),
            window,
            move |machine, window, cx| {
                let live = owner.update(cx, |this, _| {
                    this.remember();
                    this.live.clone()
                });
                if let Ok(live) = live {
                    open_machine(machine, live, window, cx);
                }
            },
        );
        let saved = memory.borrow().clone();
        let query_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search title, path, id…"));
        if !saved.query.is_empty() {
            let text = saved.query.clone();
            query_input.update(cx, |input, cx| input.set_value(text, window, cx));
        }
        let _query_sub = cx.subscribe_in(
            &query_input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let text = this.query_input.read(cx).value().to_string();
                    if text != this.query {
                        this.query = text;
                        this.schedule_refilter(cx);
                        cx.notify();
                    }
                }
                // Enter applies the search at once and hands the arrows to the
                // list, which Kit keeps out of the Tab order.
                InputEvent::PressEnter { .. } => {
                    this.query = this.query_input.read(cx).value().to_string();
                    this.refilter();
                    this.list.update(cx, |list, cx| list.focus(window, cx));
                    cx.notify();
                }
                _ => {}
            },
        );
        let rows = views::SessionRows {
            window: cx.weak_entity(),
            count: 0,
            selected: None,
        };
        let list = cx.new(|cx| ListState::new(rows, window, cx));
        let _list_sub = cx.subscribe(&list, |this, _, event: &ListEvent, cx| {
            if let ListEvent::Select(at) | ListEvent::Confirm(at) = event
                && let Some(&slot) = this.shown.get(at.row)
            {
                let id = this.sessions[slot].id.clone();
                if this.selected.as_ref() != Some(&id) {
                    this.open(id, cx);
                }
            }
        });
        let replay_slider = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(1.)
                .step(0.001)
                .default_value(0.)
        });
        let _slider_sub = cx.subscribe(&replay_slider, |this, _, event: &SliderEvent, cx| {
            if let SliderEvent::Change(value) = event {
                let share = f64::from(value.start());
                this.set_replay_playing(false, cx);
                if let Some(span) = this.replay_window().map(|window| window.span()) {
                    this.replay_at = share.clamp(0.0, 1.0) * span;
                }
                cx.notify();
            }
        });
        let mut window_state = Self {
            machine,
            machines: cx.new(|_| picker),
            sessions: Vec::new(),
            digests: Digests::default(),
            measuring: false,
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
            jobs: Jobs {
                scan: true,
                update: false,
            },
            status: "Scanning".into(),
            generation: 0,
            update_text: String::new(),
            update_ready: false,
            update_url: String::new(),
            version: settings::app_version(),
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
            session_detail_scroll: ScrollHandle::new(),
            list,
            _list_sub,
            list_scroll: None,
            clear_search: false,
            replay_slider,
            _slider_sub,
            tables: Tables::new(window, cx),
            settings_focus: cx.focus_handle(),
            settings_focused: false,
            page_focus: cx.focus_handle(),
            window_handle: window.window_handle(),
            content_width: f32::from(window.viewport_size().width),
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
        let view = cx.weak_entity();
        cx.defer(move |cx| {
            owner.update(cx, |live, cx| live.attach_main(handle, view, cx));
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
    /// not seen it yet.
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
        self.list_scroll = Some((
            row,
            if top {
                ScrollStrategy::Top
            } else {
                ScrollStrategy::Nearest
            },
        ));
    }

    /// Scrolls the session list towards `y` points, as a wheel would. Perf runs only.
    #[cfg(feature = "devtools")]
    fn perf_scroll_list(&mut self, y: f32) {
        self.list_scroll = Some(((y / 48.) as usize, ScrollStrategy::Top));
    }

    /// Makes the list show the session's own workspace, with its row in view.
    fn follow_session(&mut self, session: &Session) {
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
            self.clear_search = true;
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
        let machine = self.machine.clone();
        cx.spawn(async move |this, cx| {
            let raw = cx
                .background_spawn(async move {
                    scan::promptscope(machine.as_ref(), &["report", &spawn_id, &locator, "--json"])
                        .text()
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
                    replay::keep_report(
                        &mut this.replay_reports,
                        report_id.clone(),
                        report,
                        this.replay_selected.as_deref(),
                        REPLAY_REPORT_CACHE,
                    );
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

    /// Shows a toast. A warning or an error stays until it is closed, so a
    /// later success cannot push it out of sight unread.
    fn notice(&mut self, note: Notification, cx: &mut Context<Self>) {
        let handle = self.window_handle;
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| window.push_notification(note, cx));
        });
    }

    fn notice_success(&mut self, text: &'static str, cx: &mut Context<Self>) {
        self.notice(Notification::success(text), cx);
    }

    fn notice_warning(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.notice(Notification::warning(text.into()).autohide(false), cx);
    }

    fn copy_analysis(&mut self, cx: &mut Context<Self>) {
        if self.report.is_empty() || self.report.starts_with("Reading") {
            self.notice_warning("No analysis yet.", cx);
        } else {
            cx.write_to_clipboard(ClipboardItem::new_string(self.report.clone()));
            self.notice_success("Analysis copied.", cx);
        }
    }

    /// Settings' Light appearance switch: saved, then the shared theme reloads.
    fn set_light(&mut self, light: bool, cx: &mut Context<Self>) {
        self.live.update(cx, |live, cx| live.set_light(light, cx));
        cx.refresh_windows();
    }

    fn set_hide_missing(&mut self, on: bool, cx: &mut Context<Self>) {
        self.hide_missing_workspaces = on;
        self.live
            .update(cx, |live, cx| live.set_hide_missing_workspaces(on, cx));
        self.release_hidden_place();
        self.refilter();
        cx.notify();
    }

    /// Opens the Replay screen from the start of its range.
    fn show_replay(&mut self, cx: &mut Context<Self>) {
        self.settings_open = false;
        self.replay_open = true;
        self.workspace = None;
        self.selected = None;
        self.report.clear();
        self.clear_trail();
        self.refilter();
        self.replay_at = 0.0;
        cx.notify();
    }

    fn show_overview(&mut self, cx: &mut Context<Self>) {
        self.settings_open = false;
        self.leave_replay(cx);
        self.go_overview();
        cx.notify();
    }

    fn show_workspace(&mut self, cwd: String, cx: &mut Context<Self>) {
        self.settings_open = false;
        self.leave_replay(cx);
        self.workspace = Some(cwd);
        self.selected = None;
        self.ws_view = "sessions".into();
        self.report.clear();
        self.clear_trail();
        self.refilter();
        cx.notify();
    }

    fn sidebar_width(viewport: f32) -> f32 {
        if viewport < 800. { 200. } else { 256. }
    }

    /// The session list's width beside a detail.
    fn list_width(&self) -> f32 {
        if self.content_width < 900. {
            280.
        } else {
            320.
        }
    }

    /// Whether the list stays beside an open session: only while the detail
    /// still fits its widest table.
    fn split(&self) -> bool {
        self.content_width >= views::LIST_WIDTH + tables::MIN_PANE
    }

    /// The width the detail pane draws in.
    fn detail_width(&self) -> f32 {
        if !self.split() || self.selected.is_none() {
            self.content_width
        } else {
            self.content_width - self.list_width()
        }
    }

    fn scan(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        self.jobs.set_scanning(true);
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
        let machine = self.machine.clone();
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_spawn(async move {
                    if let Some(machine) = machine {
                        // Its folders cannot be probed from here, so none count as gone.
                        return scan::scan_remote(&machine).map(|found| (found, HashSet::new()));
                    }
                    let library = scan::scan(&home);
                    let missing = missing_cwds(&library.sessions);
                    Ok((library, missing))
                })
                .await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                let loaded = match loaded {
                    Ok(loaded) => loaded,
                    Err(error) => {
                        this.jobs.set_scanning(false);
                        this.status = "Could not scan".into();
                        this.notice_warning(&error, cx);
                        cx.notify();
                        return;
                    }
                };
                this.missing = loaded.1;
                apply_library(this, loaded.0, cx);
                let found = this.sessions.len();
                if found == 0 {
                    // Auto-hides: the empty page says the same, under the toast.
                    this.notice(Notification::warning("No sessions found on disk."), cx);
                } else {
                    let skipped = this.skipped;
                    let text = if skipped > 0 {
                        format!("Scanned {found} sessions\n{skipped} could not be read")
                    } else {
                        format!("Scanned {found} sessions")
                    };
                    this.notice(Notification::success(text), cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Measures what each session's requests carry, in the background: the
    /// sessions the library shows by default first, newest first. The totals
    /// follow as the measurements come in.
    fn measure(&mut self, references: Vec<Reference>, cx: &mut Context<Self>) {
        let mut left: Vec<(usize, Reference)> = references
            .into_iter()
            .enumerate()
            .filter(|&(index, _)| self.digests.digest_of(index).is_none())
            .collect();
        // Taken from the end.
        left.reverse();
        left.sort_by_key(|(_, reference)| !reference.is_noise());
        self.measuring = !left.is_empty();
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            while !left.is_empty() {
                let (rest, found, lost) = cx
                    .background_spawn(async move {
                        let started = std::time::Instant::now();
                        let mut found = Vec::new();
                        let mut lost = None;
                        while started.elapsed() < MEASURE_BATCH
                            && let Some((index, reference)) = left.pop()
                        {
                            match scan::measure(&reference) {
                                Ok(Some(digest)) => {
                                    found.push((index, reference.id().to_string(), digest));
                                }
                                Ok(None) => {}
                                Err(error) => {
                                    lost = Some(error);
                                    left.clear();
                                }
                            }
                        }
                        (left, found, lost)
                    })
                    .await;
                left = rest;
                let done = left.is_empty();
                let current = this.update(cx, |this, cx| {
                    if this.generation != generation {
                        return false;
                    }
                    for (index, id, digest) in found {
                        this.digests.insert(index, id, digest);
                    }
                    this.measuring = !done;
                    if let Some(error) = &lost {
                        this.notice_warning(error, cx);
                    }
                    this.derived.refresh_shown(
                        &this.sessions,
                        &this.digests,
                        &this.shown,
                        &this.replay_range,
                    );
                    cx.notify();
                    true
                });
                if !matches!(current, Ok(true)) {
                    return;
                }
            }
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
        self.settings_open = false;
        self.follow_session(&session);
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
        let machine = self.machine.clone();
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_spawn(async move {
                    let read = |end: &[&str]| {
                        let args = [&["report", &report_id, &locator], end].concat();
                        scan::promptscope(machine.as_ref(), &args).text()
                    };
                    let text = read(&[]);
                    let trajectory = read(&["--json"]);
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
                    this.notice_warning("The analysis came back empty.", cx);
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
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn check_update(&mut self, cx: &mut Context<Self>) {
        if self.jobs.updating() {
            return;
        }
        self.jobs.set_updating(true);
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
                this.jobs.set_updating(false);
                this.finish_update(&text, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Shows what an update check or install reported, as status text and a toast.
    fn finish_update(&mut self, raw: &str, cx: &mut Context<Self>) {
        let report = update_report(raw);
        self.status = report.text.clone();
        self.update_text = report.text.clone();
        self.update_ready = report.available;
        self.update_url = report.url.clone();
        let text = report.text.clone();
        let note = if report.available {
            Notification::info(text)
        } else if report.latest.is_empty() {
            Notification::warning(text).autohide(false)
        } else {
            Notification::success(text)
        };
        self.notice(note, cx);
        cx.notify();
    }

    fn install_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.jobs.updating() {
            return;
        }
        let detail = SharedString::from(format!(
            "{}\n\nPromptscope updates the command and the app. Quit and reopen Promptscope to finish.",
            self.update_text
        ));
        let this = cx.entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let ok = this.clone();
            dialog
                .title("Install the new promptscope?")
                .description(
                    div()
                        .id("update-confirm-message")
                        .max_h(px(200.))
                        .overflow_y_scroll()
                        .child(detail.clone()),
                )
                .button_props(
                    DialogButtonProps::default()
                        .ok_text("Install")
                        .ok_variant(ButtonVariant::Primary)
                        .show_cancel(true),
                )
                .on_ok(move |_, _, cx| {
                    ok.update(cx, |this, cx| this.run_install_update(cx));
                    true
                })
        });
    }

    fn run_install_update(&mut self, cx: &mut Context<Self>) {
        if self.jobs.updating() {
            return;
        }
        self.jobs.set_updating(true);
        self.status = "Installing update".into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let text = cx
                .background_spawn(async {
                    ns_ui::tool_output(
                        "promptscope",
                        &[
                            "update".into(),
                            "--json".into(),
                            "--replace-running-app".into(),
                        ],
                    )
                })
                .await;
            this.update(cx, |this, cx| {
                this.jobs.set_updating(false);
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

/// The message and hint of the CLI's `--json` error object.
fn cli_error(raw: &str) -> Option<String> {
    let value: Value = serde_json::from_str(embedded_json(raw)).ok()?;
    let error = value.get("error")?;
    let message = error.get("message")?.as_str()?;
    Some(match error.get("hint").and_then(Value::as_str) {
        Some(hint) if !hint.is_empty() => format!("{message}\n{hint}"),
        _ => message.to_string(),
    })
}

/// The JSON inside what running the CLI gave back: a failed run adds an
/// `exit 1` line, which would otherwise make the whole reply the message.
fn embedded_json(raw: &str) -> &str {
    match (raw.find('{'), raw.rfind('}')) {
        (Some(from), Some(to)) if from < to => &raw[from..=to],
        _ => raw,
    }
}

/// An update report with install results spelled out. The updater's JSON keeps
/// the running binary's version after installing, which `parse_update` would
/// read as "newer than the latest release".
fn update_report(raw: &str) -> ns_ui::UpdateReport {
    let json = embedded_json(raw);
    let mut report = ns_ui::parse_update("promptscope", json);
    let Ok(value) = serde_json::from_str::<Value>(json) else {
        return report;
    };
    if value.get("error").and_then(Value::as_str).is_some() {
        return report;
    }
    let latest = value.get("latest").and_then(Value::as_str).unwrap_or("");
    let current = value.get("current").and_then(Value::as_str).unwrap_or("");
    if latest.is_empty() {
        return report;
    }
    let available = value
        .get("updateAvailable")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let app_updated = value
        .pointer("/app/updated")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let installed = value
        .get("installPath")
        .and_then(Value::as_str)
        .is_some_and(|path| path.ends_with(&format!("promptscope-{latest}")));
    if !available && app_updated {
        report.text =
            format!("Updated Promptscope to {latest}. Quit and reopen Promptscope to finish.");
    } else if !available && installed && latest != current {
        report.text = format!("Updated promptscope to {latest}");
    } else if available && current == latest {
        let app_installed = value
            .pointer("/app/installed")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !app_installed.is_empty() && app_installed != latest {
            report.text =
                format!("Promptscope {latest} is available (installed app {app_installed})");
        }
    }
    report
}

/// Shows `machine` in the main window: a new view, so nothing of the old one
/// can reach it. Only this Mac's view is remembered for the tray.
pub(crate) fn open_machine(
    machine: Option<Machine>,
    live: Entity<LiveCenter>,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    let title = ns_ui::window_title("Promptscope");
    window.set_window_title(&match &machine {
        Some(machine) => format!("{title} — {machine}"),
        None => title.to_string(),
    });
    let memory = if machine.is_some() {
        Rc::default()
    } else {
        live.read(cx).memory()
    };
    ns_ui::replace_view(window, cx, |window, cx| {
        PromptscopeWindow::new_on(machine, window, cx, live, memory)
    });
}

fn apply_library(
    window: &mut PromptscopeWindow,
    library: Library,
    cx: &mut Context<PromptscopeWindow>,
) {
    window.skipped = library.skipped;
    window.notes = library.notes.join("\n");
    // A log that did not change keeps its measurement.
    let kept: HashMap<String, Digest> = {
        let known: HashMap<&str, (&str, &Digest)> = window
            .sessions
            .iter()
            .enumerate()
            .filter_map(|(index, session)| {
                let digest = window.digests.digest_of(index)?;
                Some((session.id.as_str(), (session.fingerprint.as_str(), digest)))
            })
            .collect();
        library
            .sessions
            .iter()
            .filter_map(|session| {
                let (fingerprint, digest) = known.get(session.id.as_str())?;
                (*fingerprint == session.fingerprint)
                    .then(|| (session.id.clone(), (*digest).clone()))
            })
            .collect()
    };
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
    window.digests = Digests::new(kept, &window.sessions);
    window.measure(library.references, cx);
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
    window.jobs.set_scanning(false);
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

/// A live row the library scan has not seen yet. A later rescan keeps it only if the scanner agrees.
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

impl PromptscopeWindow {
    /// Hands the widgets that keep their own state what this frame holds.
    fn sync_widgets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.clear_search) {
            self.query_input
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        let count = self.shown.len();
        let selected = self
            .selected
            .as_ref()
            .and_then(|id| {
                self.shown
                    .iter()
                    .position(|&slot| &self.sessions[slot].id == id)
            })
            .map(|row| IndexPath::default().row(row));
        let scroll = self.list_scroll.take();
        self.list.update(cx, |list, cx| {
            let rows = list.delegate_mut();
            let changed = rows.count != count;
            rows.count = count;
            if rows.selected != selected {
                list.set_selected_index(selected, window, cx);
            }
            if let Some((row, strategy)) = scroll {
                list.scroll_to_item(IndexPath::default().row(row), strategy, window, cx);
            }
            if changed {
                cx.notify();
            }
        });
        if self.replay_open
            && let Some(span) = self.replay_window().map(|span| span.span())
        {
            let share = (self.replay_at / span).clamp(0.0, 1.0) as f32;
            self.replay_slider.update(cx, |slider, cx| {
                if (slider.value().start() - share).abs() > 0.0005 {
                    slider.set_value(share, window, cx);
                }
            });
        }
        if self.settings_open != self.settings_focused {
            self.settings_focused = self.settings_open;
            if self.settings_open {
                window.focus(&self.settings_focus, cx);
            }
        }
        if window.focused(cx).is_none() {
            window.focus(&self.page_focus, cx);
        }
    }

    fn sidebar(&self, width: f32, cx: &mut Context<Self>) -> Sidebar<SidebarGroup<SidebarMenu>> {
        let entity = cx.entity();
        let range = self.time_range.clone();
        let range_label = TIME_RANGES
            .iter()
            .find(|(id, ..)| *id == range.as_ref())
            .map_or("All time", |(_, label, _)| *label);
        let time = Button::new("time-range")
            .small()
            .outline()
            .w_full()
            .label(range_label)
            .dropdown_caret(true)
            .tooltip("Limit sessions by when they last changed")
            .dropdown_menu(move |menu, _, _| {
                TIME_RANGES.iter().fold(menu, |menu, (id, label, _)| {
                    let entity = entity.clone();
                    menu.item(
                        PopupMenuItem::new(*label)
                            .checked(*id == range.as_ref())
                            .on_click(move |_, _, cx| {
                                entity.update(cx, |this, cx| {
                                    this.set_time_range((*id).into());
                                    cx.notify();
                                });
                            }),
                    )
                })
            });
        let library = !self.settings_open;
        let places = SidebarMenu::new()
            .child(
                SidebarMenuItem::new("Overview")
                    .icon(IconName::LayoutGrid)
                    .active(
                        library
                            && !self.replay_open
                            && self.workspace.is_none()
                            && self.selected.is_none(),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.show_overview(cx))),
            )
            .child(
                SidebarMenuItem::new("Replay")
                    .icon(IconName::RotateCcwClock)
                    .active(library && self.replay_open)
                    .on_click(cx.listener(|this, _, _, cx| this.show_replay(cx))),
            )
            .child(
                SidebarMenuItem::new("Settings")
                    .icon(IconName::Settings)
                    .active(self.settings_open)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings_open = !this.settings_open;
                        cx.notify();
                    })),
            );

        // The list is capped, so a workspace past the cap that the user is in
        // (for example through an opened session) comes first.
        let active = (library && !self.replay_open)
            .then(|| self.workspace.clone())
            .flatten();
        let workspaces = &self.derived.workspaces;
        let past_cap = active
            .as_ref()
            .and_then(|cwd| workspaces.iter().skip(40).find(|row| &row.cwd == cwd));
        let rows = SidebarMenu::new().children(
            past_cap
                .into_iter()
                .chain(workspaces.iter().take(40))
                .map(|row| {
                    let cwd = row.cwd.clone();
                    let count = ui::grouped(row.count as i64);
                    SidebarMenuItem::new(format!("{}{}", row.hint, row.name))
                        .icon(IconName::Folder)
                        .active(active.as_ref() == Some(&row.cwd))
                        .suffix(move |_, cx| {
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(count.clone())
                        })
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.show_workspace(cwd.clone(), cx)),
                        )
                }),
        );
        Sidebar::new("sidebar")
            .collapsible(false)
            .w(px(width))
            .header(
                v_flex()
                    .w_full()
                    .gap_2()
                    .child(self.machines.clone())
                    .child(time),
            )
            .child(SidebarGroup::new("Library").child(places))
            .child(SidebarGroup::new("Workspaces").child(rows))
    }

    fn settings_page(&self, cx: &mut Context<Self>) -> Div {
        let entity = cx.entity();
        let switch = |on: bool, set: fn(&mut Self, bool, &mut Context<Self>)| {
            let entity = entity.clone();
            SettingField::switch(
                move |_| on,
                move |value, cx| entity.update(cx, |this, cx| set(this, value, cx)),
            )
        };
        let close_to_tray = self.live.read(cx).close_to_tray();
        let light = self.live.read(cx).light();
        let library = SettingGroup::new()
            .title("Library")
            .item(
                SettingItem::new(
                    "Hide temporary and subagent sessions",
                    switch(self.hide_noise, |this, on, cx| {
                        this.hide_noise = on;
                        this.refilter();
                        cx.notify();
                    }),
                )
                .description("Sessions under /tmp and nested sessions."),
            )
            .item(
                SettingItem::new(
                    "Hide missing workspaces",
                    switch(self.hide_missing_workspaces, Self::set_hide_missing),
                )
                .description(
                    "Workspace folders that are no longer on disk. Sessions with no folder stay listed.",
                ),
            );
        let app = SettingGroup::new()
            .title("Window")
            .item(
                SettingItem::new(
                    "Close to tray",
                    switch(close_to_tray, |this, on, cx| {
                        this.live
                            .update(cx, |live, cx| live.set_close_to_tray(on, cx));
                        cx.notify();
                    }),
                )
                .description(
                    "The red button and Cmd+W put the window away and the menu bar keeps watching. Cmd+Q still quits.",
                ),
            )
            .item(SettingItem::new(
                "Light appearance",
                switch(light, Self::set_light),
            ));

        let version = self.version.clone();
        let busy = self.jobs.updating();
        let installing = busy && self.status.contains("Install");
        let ready = self.update_ready;
        let checked = !self.update_text.is_empty();
        let update_url = self.update_url.clone();
        let update_entity = entity.clone();
        let status = if installing {
            "Installing update…".to_string()
        } else if busy {
            "Checking for updates…".to_string()
        } else {
            self.update_text.clone()
        };
        let updates = SettingGroup::new()
            .title("Updates")
            .item(SettingItem::render(move |_, _, cx| {
                let check = update_entity.clone();
                let install = update_entity.clone();
                let url = update_url.clone();
                let status = status.clone();
                v_flex()
                    .w_full()
                    .gap_2()
                    .when(!checked && !busy, |column| {
                        column.child(Alert::info(
                            "update-hint",
                            "Check whether promptscope is already up to date.",
                        ))
                    })
                    .child(
                        DescriptionList::vertical()
                            .columns(1)
                            .child(DescriptionItem::new("Installed").value(version.clone())),
                    )
                    .when(!status.is_empty(), |column| {
                        column.child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(status),
                        )
                    })
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                Button::new("check-update")
                                    .small()
                                    .outline()
                                    .icon(IconName::RefreshCw)
                                    .label("Check for updates")
                                    .loading(busy && !installing)
                                    .on_click(move |_, _, cx| {
                                        check.update(cx, |this, cx| this.check_update(cx));
                                    }),
                            )
                            .when(!url.is_empty(), |row| {
                                row.child(
                                    Button::new("open-release")
                                        .small()
                                        .outline()
                                        .icon(IconName::ExternalLink)
                                        .label("Open release page")
                                        .on_click(move |_, _, _| ns_ui::open_url(&url)),
                                )
                            })
                            .when(ready, |row| {
                                row.child(
                                    Button::new("install-update")
                                        .small()
                                        .primary()
                                        .icon(IconName::Download)
                                        .label("Install update")
                                        .loading(installing)
                                        .on_click(move |_, window, cx| {
                                            install.update(cx, |this, cx| {
                                                this.install_update(window, cx);
                                            });
                                        }),
                                )
                            }),
                    )
                    .text_color(cx.theme().foreground)
            }));
        v_flex()
            .size_full()
            .min_h_0()
            .track_focus(&self.settings_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.settings_open = false;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap_2()
                    .px_4()
                    .py_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        Button::new("settings-back")
                            .small()
                            .ghost()
                            .icon(IconName::ArrowLeft)
                            .tooltip("Close settings")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings_open = false;
                                cx.notify();
                            })),
                    )
                    .child(div().font_semibold().child("Settings")),
            )
            .child(
                div().flex_1().min_h_0().child(
                    Settings::new("settings")
                        .searchable(false)
                        .sidebar_width(px(160.))
                        .page(
                            SettingPage::new("General")
                                .group(updates)
                                .group(library)
                                .group(app),
                        ),
                ),
            )
    }
}

impl Render for PromptscopeWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(feature = "devtools")]
        let _clock = perf::clock();
        let viewport = f32::from(window.viewport_size().width);
        let side = Self::sidebar_width(viewport);
        self.content_width = viewport - side;
        self.narrow = self.content_width < NARROW_BELOW;
        self.sync_widgets(window, cx);

        let main = if self.settings_open {
            self.settings_page(cx).into_any_element()
        } else if self.jobs.scanning() && self.sessions.is_empty() {
            views::loading("Scanning library…", 8).into_any_element()
        } else if self.replay_open {
            div()
                .id("replay-scroll")
                .size_full()
                .overflow_y_scroll()
                .p_4()
                .child(replay::view(self, cx))
                .into_any_element()
        } else {
            views::page(self, &self.derived.source_counts, cx)
        };
        let meta = format!(
            "{} on {} · {} shown · {} measured",
            self.sessions.len(),
            self.machine.as_ref().map_or("disk", Machine::name),
            self.shown.len(),
            self.digests.len()
        );
        let status = StatusBar::new()
            .left(
                h_flex()
                    .gap_2()
                    .when(self.jobs.any(), |row| row.child(Spinner::new().xsmall()))
                    .child(self.status.clone()),
            )
            .right(meta);
        v_flex()
            .size_full()
            .track_focus(&self.page_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && this.selected.is_some() {
                    this.back_to_workspace();
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .font_family(cx.theme().font_family.clone())
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .child(self.sidebar(side, cx))
                    .child(div().flex_1().min_w_0().min_h_0().child(main)),
            )
            .child(status)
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
    let needle = scan::fold(query.trim());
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
            if let Some(reason) = cli_error(raw) {
                return ui::clip(&reason, 400);
            }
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

/// Below this content width the list and the detail take turns.
const NARROW_BELOW: f32 = 600.;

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

/// One sidebar workspace row: the folder name, a dim parent hint where names
/// collide, and the session count.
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
    "key",
    "theme",
    "settings",
    "popover",
    "panel-shot",
    "tray",
    "mouse",
    "tray-click",
    "window",
    "main-shot",
];

#[cfg(feature = "devtools")]
struct PromptDevState<'a> {
    busy: bool,
    /// Library scans started, so a driver can tell that its click started one.
    scans: u64,
    sessions: usize,
    shown: usize,
    /// Shown sessions in the prompt totals, and what those add up to.
    measured: usize,
    standing_bytes: i64,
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
        "scans": state.scans,
        "sessions": state.sessions,
        "shown": state.shown,
        "measured": state.measured,
        "standingBytes": state.standing_bytes,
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
fn tray_state_value(live: &LiveCenter) -> Value {
    let (installed, working, warning, popover_open, main_open) = live.tray_summary();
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
            "measured": {"type": "integer", "minimum": 0},
            "standingBytes": {"type": "integer", "minimum": 0},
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
        ns_ui::DevCommand::new("key", "Press a key inside the app, not through the OS.", true)
            .arg("key", "string", true, "Such as tab, shift-tab, down, enter, escape.")
            .arg("panel", "boolean", false, "Send it to the popover."),
        ns_ui::DevCommand::new("theme", "Switch the light or dark appearance.", true).arg(
            "light",
            "boolean",
            false,
            "Default true.",
        ),
        ns_ui::DevCommand::new("settings", "Open or close the settings page.", true).arg(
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
        ns_ui::DevCommand::new("mouse", "Move, click, drag, or wheel inside the window.", true)
            .arg("kind", "string", true, "move, click, drag, or wheel.")
            .arg("x", "number", true, "Points from the left.")
            .arg("y", "number", true, "Points from the top.")
            .arg("to_x", "number", false, "Where a drag ends.")
            .arg("to_y", "number", false, "Where a drag ends.")
            .arg("dy", "number", false, "Wheel distance in points.")
            .arg("cmd", "boolean", false, "Hold Command.")
            .arg("panel", "boolean", false, "Send to the tray popover."),
        ns_ui::DevCommand::new("tray-click", "Left click the tray icon.", true),
        ns_ui::DevCommand::new("window", "Close, reopen, or count windows.", true).arg(
            "action",
            "string",
            false,
            "close, reopen, or blur-popover. Omit to count.",
        ),
        ns_ui::DevCommand::new("main-shot", "Capture the current main window.", false).arg(
            "path",
            "string",
            true,
            "PNG path.",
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
                    (tray_state_value(live), live_state_value(live))
                };
                Ok(prompt_state_value(&PromptDevState {
                    busy: self.jobs.any(),
                    scans: self.generation,
                    sessions: self.sessions.len(),
                    shown: self.shown.len(),
                    measured: self.derived.measured,
                    standing_bytes: self.derived.standing.iter().map(|(_, bytes)| *bytes).sum(),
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
                self.show_workspace(path, cx);
                Ok(json!({"workspace": self.workspace}))
            }
            // {"cmd":"replay","range":"24h","at":0.5,"group":"workspace","select":"dsh:…"}:
            // at is a share of the window; select does not move the cursor.
            "replay" => {
                let at = self.replay_at;
                self.show_replay(cx);
                self.replay_at = at;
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
            // {"cmd":"key","key":"down"}: a keystroke dispatched in this process.
            "key" => {
                let key = text("key").ok_or("key is required")?;
                let stroke = gpui::Keystroke::parse(Box::leak(key.to_string().into_boxed_str()))
                    .map_err(|error| error.to_string())?;
                let panel = args.get("panel").and_then(Value::as_bool).unwrap_or(false);
                let handle = if panel {
                    self.live
                        .read(cx)
                        .panel_window()
                        .ok_or("the popover is not open")?
                } else {
                    self.window_handle
                };
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        window.dispatch_keystroke(stroke, cx);
                    });
                });
                Ok(json!({"key": key}))
            }
            // {"cmd":"theme","light":true}: the Light appearance switch.
            "theme" => {
                let light = args.get("light").and_then(Value::as_bool).unwrap_or(true);
                self.set_light(light, cx);
                Ok(json!({"light": light}))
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
                self.show_overview(cx);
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
                    if !trail::PROMPT_TABS.iter().any(|(id, _)| *id == tab) {
                        return Err(format!(
                            "promptTab is one of standing, skills, mcp, tools, notes, not {tab}"
                        ));
                    }
                    self.prompt_tab = tab.to_string().into();
                }
                if let Some(tab) = text("tab") {
                    if !trail::TRAIL_TABS.iter().any(|(id, _)| *id == tab) {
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
                    live.panel_window()
                };
                let handle = handle.ok_or("the popover is not open")?;
                ns_ui::capture_window(cx, handle, std::path::Path::new(path))
            }
            // {"cmd":"tray"}
            "tray" => {
                let live = self.live.read(cx);
                Ok(tray_state_value(live))
            }
            // {"cmd":"mouse","kind":"click","x":10,"y":20}: see `devinput`.
            "mouse" => {
                let panel = args.get("panel").and_then(Value::as_bool).unwrap_or(false);
                let live = self.live.read(cx);
                let handle = if panel {
                    live.panel_window().ok_or("the popover is not open")?
                } else {
                    live.main_window().ok_or("the window is closed")?
                };
                devinput::mouse(handle, args, cx)?;
                Ok(json!({"sent": true}))
            }
            // {"cmd":"tray-click"}: AppKit's own left click on the status item.
            "tray-click" => {
                self.live.read(cx).click_tray()?;
                Ok(json!({"clicked": true}))
            }
            // {"cmd":"window","action":"close"}: the red button. "reopen" asks
            // twice, as two quick tray picks would. Anything else only counts.
            "window" => {
                match text("action") {
                    #[cfg(target_os = "macos")]
                    Some("close") => devinput::close_button()?,
                    #[cfg(target_os = "macos")]
                    Some("blur-popover") => devinput::blur_popover()?,
                    Some("reopen") => self.live.update(cx, |live, cx| {
                        live.open_main(None, cx);
                        live.open_main(None, cx);
                    }),
                    _ => {}
                }
                Ok(json!({
                    "windows": cx.windows().len(),
                    "main": self.live.read(cx).main_window().is_some(),
                }))
            }
            // {"cmd":"main-shot","path":"/tmp/w.png"}: the window the tray
            // reopened, which `shot` does not know.
            "main-shot" => {
                let path = text("path").ok_or("path is required")?;
                let handle = self.live.read(cx).main_window();
                let handle = handle.ok_or("the window is closed")?;
                ns_ui::capture_window(cx, handle, std::path::Path::new(path))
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
                scans: 1,
                sessions: 8,
                shown: 3,
                measured: 2,
                standing_bytes: 40,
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
        assert_eq!(stamped["measured"], 2);
        assert_eq!(stamped["standingBytes"], 40);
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
                scans: 1,
                sessions: 0,
                shown: 0,
                measured: 0,
                standing_bytes: 0,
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
                }],
                mcp: vec![
                    Named {
                        name: "filesystem".into(),
                        bytes: 0,
                    },
                    Named {
                        name: "github".into(),
                        bytes: 500,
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
                    }],
                    mcp: vec![Named {
                        name: "postgres".into(),
                        bytes: 10,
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

    #[test]
    fn a_search_finds_vietnamese_stored_decomposed() {
        let mut sessions = vec![session("a", 1.0)];
        // "ti\u{1ebf}ng Vi\u{1ec7}t" as separate letters and marks.
        sessions[0].title = "Kie\u{302}\u{309}m tie\u{302}\u{301}ng Vie\u{302}\u{323}t".into();
        crate::scan::prepare_search_keys(&mut sessions);
        for query in [
            "ti\u{1ebf}ng vi\u{1ec7}t",
            "TIE\u{302}\u{301}NG",
            "Ki\u{1ec3}m",
        ] {
            let found = crate::filter_sessions(&sessions, query, None, None, false, None, 0.0);
            assert_eq!(found, [0], "{query}");
        }
    }

    #[test]
    fn a_failed_update_check_shows_its_reason_alone() {
        let raw =
            "{\"current\":\"0.3.0\",\"latest\":null,\"error\":\"GitHub request failed\"}\nexit 1";
        let report = ns_ui::parse_update("promptscope", crate::embedded_json(raw));
        assert_eq!(report.text, "GitHub request failed");
        assert_eq!(crate::embedded_json("not found"), "not found");
    }

    #[test]
    fn an_install_result_says_what_was_updated() {
        let app = crate::update_report(
            "{\"current\":\"0.5.1\",\"latest\":\"0.6.0\",\"updateAvailable\":false,\"asset\":null,\"installPath\":\"/tmp/bin/promptscope-0.6.0\",\"app\":{\"path\":\"/tmp/Promptscope.app\",\"installed\":\"0.6.0\",\"updated\":true}}",
        );
        assert_eq!(
            app.text,
            "Updated Promptscope to 0.6.0. Quit and reopen Promptscope to finish."
        );
        assert!(!app.available);
        let cli = crate::update_report(
            "{\"current\":\"0.5.1\",\"latest\":\"0.6.0\",\"updateAvailable\":false,\"asset\":null,\"installPath\":\"/tmp/bin/promptscope-0.6.0\"}",
        );
        assert_eq!(cli.text, "Updated promptscope to 0.6.0");
        let app_only = crate::update_report(
            "{\"current\":\"0.6.0\",\"latest\":\"0.6.0\",\"updateAvailable\":true,\"asset\":null,\"installPath\":\"/tmp/bin/promptscope-0.6.0\",\"app\":{\"path\":\"/tmp/Promptscope.app\",\"installed\":\"0.5.1\",\"updated\":false}}",
        );
        assert_eq!(
            app_only.text,
            "Promptscope 0.6.0 is available (installed app 0.5.1)"
        );
    }

    #[test]
    fn an_unreadable_session_shows_the_message_not_the_envelope() {
        let raw = "{\"error\":{\"code\":\"protocol\",\"exit\":4,\"message\":\"could not parse the log\",\"hint\":\"not a devin log\"}}\nexit 4";
        assert_eq!(
            crate::report_failure(raw, &[]),
            "could not parse the log\nnot a devin log"
        );
        assert_eq!(crate::report_failure("no such file", &[]), "no such file");
    }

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

    /// Every library of four sessions over times around the edges, with and
    /// without a clock: the Replay window ends at the newest shown session and
    /// holds exactly the shown ones within the range.
    #[test]
    fn the_replay_window_holds_the_shown_sessions_in_range() {
        use crate::replay::{ReplayWindow, range_secs};
        let span = range_secs("6h");
        let newest = 1_000_000.0;
        let times = [
            0.0,
            newest - span - 1.0,
            newest - span,
            newest - 1.0,
            newest,
        ];
        for code in 0..5_usize.pow(4) {
            let sessions: Vec<Session> = (0..4)
                .map(|at| session("s", times[code / 5_usize.pow(at) % 5]))
                .collect();
            for shown in [vec![0, 1, 2, 3], vec![3, 1], vec![]] {
                let window = ReplayWindow::of(&sessions, &shown, "6h");
                let end = shown
                    .iter()
                    .map(|&index: &usize| sessions[index].updated)
                    .filter(|&at| at > 0.0)
                    .max_by(f64::total_cmp);
                let Some(end) = end else {
                    assert!(window.is_none(), "{code} {shown:?}");
                    continue;
                };
                let window = window.expect("a session has a clock");
                assert_eq!((window.start, window.end), (end - span, end));
                let inside: Vec<usize> = shown
                    .iter()
                    .copied()
                    .filter(|&index| sessions[index].updated >= end - span)
                    .collect();
                assert_eq!(window.indexes, inside, "{code} {shown:?}");
            }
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

#[cfg(test)]
mod job_tests {
    use super::Jobs;

    /// formal/window/Window.tla `OwnFlag`: every ordering of starting and
    /// ending the jobs leaves exactly the unfinished ones shown as running.
    #[test]
    fn a_job_that_ends_never_ends_another() {
        // 0 scan starts, 1 scan ends, 2 update starts, 3 update ends.
        const STEPS: u32 = 6;
        for code in 0..4_u32.pow(STEPS) {
            let mut jobs = Jobs::default();
            let (mut scanning, mut updating) = (false, false);
            let mut rest = code;
            for _ in 0..STEPS {
                match rest % 4 {
                    0 => (scanning, _) = (true, jobs.set_scanning(true)),
                    1 => (scanning, _) = (false, jobs.set_scanning(false)),
                    2 => (updating, _) = (true, jobs.set_updating(true)),
                    _ => (updating, _) = (false, jobs.set_updating(false)),
                }
                rest /= 4;
                assert_eq!(
                    (jobs.scanning(), jobs.updating()),
                    (scanning, updating),
                    "{code}"
                );
                assert_eq!(jobs.any(), scanning || updating, "{code}");
            }
        }
    }
}
