//! Live session state for the tray. The watch child process streams NDJSON
//! snapshots; this module parses them, restarts the child with backoff, and
//! owns the windows the tray opens.

use std::cell::RefCell;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{
    ActivationPolicy, AnyWindowHandle, App, AppContext, Bounds, Context, Entity, Global,
    WeakEntity, WindowBounds, WindowKind, WindowOptions, point, px, size,
};
use serde::Deserialize;

use crate::PromptscopeWindow;
use crate::panel::LivePanel;
use crate::settings::AppSettings;
use crate::tray::{self, Tray, TrayRow};

const RESTART_MIN: Duration = Duration::from_secs(2);
const RESTART_MAX: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(100);
const PANEL_SIZE: (f32, f32) = (360., 480.);
/// A click on the status item closes the popover through focus loss first.
/// This window lets that close count as the toggle instead of a reopen.
const TOGGLE_GUARD: Duration = Duration::from_millis(400);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LiveState {
    Starting,
    Working,
    Waiting,
    Stalled,
    Error,
    Idle,
    #[default]
    Unknown,
}

impl LiveState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Working => "working",
            Self::Waiting => "waiting",
            Self::Stalled => "stalled",
            Self::Error => "error",
            Self::Idle => "idle",
            Self::Unknown => "unknown",
        }
    }

    /// Urgent first. Ties are broken by idle time in [`LiveCenter::rows`].
    pub fn rank(self) -> u8 {
        match self {
            Self::Error => 0,
            Self::Stalled => 1,
            Self::Working => 2,
            Self::Starting => 3,
            Self::Waiting => 4,
            Self::Idle => 5,
            Self::Unknown => 6,
        }
    }

    /// Whether the tray shows this session. Idle sessions and sessions with
    /// no clock at all are left out.
    pub fn is_live(self) -> bool {
        !matches!(self, Self::Idle | Self::Unknown)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LiveEntry {
    pub at: Option<i64>,
    pub duration_ms: Option<i64>,
    pub failed: bool,
    pub kind: String,
    pub label: String,
    pub tokens: Option<i64>,
    pub turn: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LiveSession {
    pub id: String,
    pub source: String,
    pub title: String,
    pub cwd: String,
    pub model: Option<String>,
    pub agent: Option<String>,
    pub locator: String,
    pub updated_at: Option<String>,
    pub last_activity_at: Option<i64>,
    pub idle_ms: Option<i64>,
    pub state: LiveState,
    pub transcript_bytes: i64,
    pub context_percent: Option<f64>,
    pub context_window: Option<i64>,
    pub prompt_tokens: Option<i64>,
    pub turn: i64,
    pub last_entry: Option<LiveEntry>,
}

impl LiveSession {
    /// What the last event was, in a few words. Message previews stay out of
    /// the snapshot, so a user turn reads as just that.
    pub fn action(&self) -> String {
        let Some(entry) = &self.last_entry else {
            return "no events yet".into();
        };
        let kind = match entry.kind.as_str() {
            "user" => "user prompt".to_string(),
            "assistant" => "assistant reply".to_string(),
            "reasoning" => "thinking".to_string(),
            "tool" => {
                if entry.label.is_empty() {
                    "tool call".to_string()
                } else {
                    format!("tool {}", entry.label)
                }
            }
            "subagent" => "subagent".to_string(),
            "compaction" => "compaction".to_string(),
            "approval" => "approval".to_string(),
            "retry" => "retry".to_string(),
            "error" => "error".to_string(),
            "job" => "background job".to_string(),
            "notice" => "notice".to_string(),
            other => other.to_string(),
        };
        if entry.failed {
            format!("{kind} failed")
        } else if let Some(ms) = entry.duration_ms {
            format!("{kind} · {}", duration_text(ms))
        } else {
            kind
        }
    }

    pub fn target(&self) -> LiveTarget {
        LiveTarget {
            id: self.id.clone(),
            source: self.source.clone(),
            title: self.title.clone(),
            cwd: self.cwd.clone(),
            locator: self.locator.clone(),
            model: self.model.clone().unwrap_or_default(),
            agent: self.agent.clone().unwrap_or_default(),
            updated_at_ms: self.last_activity_at.unwrap_or(0),
            transcript_bytes: self.transcript_bytes.max(0) as u64,
        }
    }
}

fn duration_text(ms: i64) -> String {
    if ms < 1_000 {
        format!("{ms} ms")
    } else if ms < 60_000 {
        format!("{:.1} s", ms as f64 / 1_000.)
    } else {
        format!("{} m", ms / 60_000)
    }
}

/// A human age: "4 s", "3 m", "2 h", "5 d".
pub fn age_text(ms: i64) -> String {
    if ms < 60_000 {
        format!("{} s", (ms / 1_000).max(0))
    } else if ms < 3_600_000 {
        format!("{} m", ms / 60_000)
    } else if ms < 86_400_000 {
        format!("{} h", ms / 3_600_000)
    } else {
        format!("{} d", ms / 86_400_000)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LiveSnapshot {
    #[serde(rename = "type")]
    pub kind: String,
    pub schema_version: u64,
    pub sequence: u64,
    pub at: i64,
    pub initial: bool,
    pub active_window_ms: i64,
    pub idle_after_ms: i64,
    pub stall_after_ms: i64,
    pub sessions: Vec<LiveSession>,
    pub notes: Vec<String>,
}

/// One NDJSON line. A malformed line, another document type, or a schema
/// this build does not know is skipped.
pub fn parse_snapshot(line: &str) -> Option<LiveSnapshot> {
    let snapshot: LiveSnapshot = serde_json::from_str(line).ok()?;
    (snapshot.kind == "snapshot" && snapshot.schema_version == 1).then_some(snapshot)
}

/// A session the app should open even when its own scan has not seen it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LiveTarget {
    pub id: String,
    pub source: String,
    pub title: String,
    pub cwd: String,
    pub locator: String,
    pub model: String,
    pub agent: String,
    pub updated_at_ms: i64,
    pub transcript_bytes: u64,
}

/// What the window was showing, so closing to the tray and reopening does not
/// lose the user's place.
#[derive(Clone, Debug)]
pub struct WindowMemory {
    pub workspace: Option<String>,
    pub source: Option<String>,
    pub query: String,
    pub hide_noise: bool,
    pub time_range: String,
    pub ws_view: String,
    pub selected: Option<String>,
    pub settings_open: bool,
    pub live: Option<LiveTarget>,
}

impl Default for WindowMemory {
    fn default() -> Self {
        Self {
            workspace: None,
            source: None,
            query: String::new(),
            hide_noise: true,
            time_range: "all".into(),
            ws_view: "sessions".into(),
            selected: None,
            settings_open: false,
            live: None,
        }
    }
}

pub enum LiveEvent {
    Snapshot(LiveSnapshot),
    Exited { code: Option<i32>, stderr: String },
}

/// The watch child. stdout is read on a thread; stderr is collected so a
/// missing `watch` command can be told apart from a crash.
pub struct Watcher {
    child: Arc<Mutex<Child>>,
    stdin: Option<ChildStdin>,
}

impl Watcher {
    pub fn spawn(path: &Path, events: Sender<LiveEvent>) -> std::io::Result<Self> {
        let mut child = Command::new(path)
            .args(["watch", "--json", "--interval", "2s"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let stdin = child.stdin.take();
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("watch has no stdout"))?;
        let stderr_pipe = child
            .stderr
            .take()
            .ok_or_else(|| std::io::Error::other("watch has no stderr"))?;
        let stderr = Arc::new(Mutex::new(String::new()));
        let sink = stderr.clone();
        let stderr_reader = std::thread::Builder::new()
            .name("promptscope-watch-stderr".into())
            .spawn(move || {
                let mut reader = BufReader::new(stderr_pipe);
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap_or(0) > 0 {
                    if let Ok(mut text) = sink.lock()
                        && text.len() < 8_000
                    {
                        text.push_str(&line);
                    }
                    line.clear();
                }
            })?;
        let child = Arc::new(Mutex::new(child));
        let watched = child.clone();
        std::thread::Builder::new()
            .name("promptscope-watch-reader".into())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                let mut line = String::new();
                loop {
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            if let Some(snapshot) = parse_snapshot(&line)
                                && events.send(LiveEvent::Snapshot(snapshot)).is_err()
                            {
                                return;
                            }
                            line.clear();
                        }
                    }
                }
                let code = watched
                    .lock()
                    .ok()
                    .and_then(|mut child| child.wait().ok())
                    .and_then(|status| status.code());
                let _ = stderr_reader.join();
                let stderr = stderr.lock().map(|text| text.clone()).unwrap_or_default();
                let _ = events.send(LiveEvent::Exited { code, stderr });
            })?;
        Ok(Self { child, stdin })
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        // Closing stdin asks the watcher to stop on its own; the kill covers a
        // child that does not.
        self.stdin.take();
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LiveStatus {
    Starting,
    Running,
    Restarting,
    NeedsUpdate,
    Failed(String),
}

impl LiveStatus {
    pub fn label(&self) -> String {
        match self {
            Self::Starting => "starting".into(),
            Self::Running => "live".into(),
            Self::Restarting => "reconnecting".into(),
            Self::NeedsUpdate => "update needed".into(),
            Self::Failed(message) => format!("unavailable: {message}"),
        }
    }
}

/// An update is needed when an older CLI does not know the command. Exit 2 is
/// the usage exit; the message names the command the caller asked for.
pub fn needs_update_exit(code: Option<i32>, stderr: &str) -> bool {
    code == Some(2) && stderr.to_lowercase().contains("unknown command")
}

/// 2 s, 4 s, 8 s, 16 s, then 30 s.
pub fn restart_delay(failures: u32) -> Duration {
    let steps = failures.saturating_sub(1).min(4);
    (RESTART_MIN * (1 << steps)).min(RESTART_MAX)
}

/// A Dev run that was asked not to take the focus.
fn quiet() -> bool {
    cfg!(feature = "devtools") && std::env::var_os("NS_DEV_QUIET").is_some()
}

/// Brings the app forward.
fn come_forward(cx: &mut App) {
    if !quiet() {
        cx.activate(true);
    }
}

pub struct LiveCenter {
    snapshot: Option<LiveSnapshot>,
    status: LiveStatus,
    failures: u32,
    restart_at: Option<Instant>,
    watcher: Option<Watcher>,
    events: Option<Receiver<LiveEvent>>,
    settings: AppSettings,
    settings_path: PathBuf,
    memory: Rc<RefCell<WindowMemory>>,
    /// Any window, because the launch window is built by ns-ui, not here.
    main: Option<(AnyWindowHandle, WeakEntity<PromptscopeWindow>)>,
    /// A main window was asked for and is not built yet.
    opening_main: bool,
    panel: Option<(AnyWindowHandle, WeakEntity<LivePanel>)>,
    /// The popover request still opening, and how many there have been.
    panel_pending: Option<u64>,
    panel_opens: u64,
    panel_closed_at: Option<Instant>,
    tray: Option<Tray>,
    tray_actions: Option<Receiver<tray::TrayAction>>,
}

/// Keeps the live center alive after the main window closes. Without it the
/// only reference would be the window's, and the tray would vanish with it.
struct LiveHandle(#[allow(dead_code)] Entity<LiveCenter>);

impl Global for LiveHandle {}

impl LiveCenter {
    /// Creates the watcher and the status item, then starts the poll loop.
    /// Call this before the first window so the tray exists at launch.
    pub fn start(cx: &mut App) -> Entity<Self> {
        let center = cx.new(|cx| {
            let settings_path = AppSettings::path();
            let settings = AppSettings::load(&settings_path);
            // Runs before the first window, so it opens in the saved appearance.
            ns_ui::set_light(settings.light);
            ns_ui::apply_kit_theme(settings.light, cx);
            let (tray, tray_actions) = tray::install();
            let mut center = Self {
                snapshot: None,
                status: LiveStatus::Starting,
                failures: 0,
                restart_at: None,
                watcher: None,
                events: None,
                settings,
                settings_path,
                memory: Rc::new(RefCell::new(WindowMemory::default())),
                main: None,
                opening_main: false,
                panel: None,
                panel_pending: None,
                panel_opens: 0,
                panel_closed_at: None,
                tray,
                tray_actions,
            };
            center.launch();
            center.poll_forever(cx);
            center
        });
        cx.set_global(LiveHandle(center.clone()));
        center
    }

    fn launch(&mut self) {
        let (sender, receiver) = mpsc::channel();
        match Watcher::spawn(&ns_ui::tool_path("promptscope"), sender) {
            Ok(watcher) => {
                self.watcher = Some(watcher);
                self.events = Some(receiver);
                self.status = LiveStatus::Starting;
            }
            Err(error) => {
                self.failures += 1;
                self.status = LiveStatus::Failed(error.to_string());
                self.restart_at = Some(Instant::now() + restart_delay(self.failures));
            }
        }
    }

    fn poll_forever(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                if this.update(cx, |this, cx| this.poll(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn poll(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        if let Some(events) = self.events.take() {
            while let Ok(event) = events.try_recv() {
                match event {
                    LiveEvent::Snapshot(snapshot) => {
                        if self.snapshot.as_ref().map(|old| old.sequence) != Some(snapshot.sequence)
                        {
                            changed = true;
                        }
                        self.snapshot = Some(snapshot);
                        self.status = LiveStatus::Running;
                        self.failures = 0;
                    }
                    LiveEvent::Exited { code, stderr } => {
                        let _ = self.watcher.take();
                        if needs_update_exit(code, &stderr) {
                            self.status = LiveStatus::NeedsUpdate;
                        } else {
                            self.failures += 1;
                            self.status = LiveStatus::Restarting;
                            self.restart_at = Some(Instant::now() + restart_delay(self.failures));
                            if code != Some(0) && !stderr.trim().is_empty() {
                                self.status = LiveStatus::Failed(last_line(&stderr));
                            }
                        }
                        changed = true;
                    }
                }
            }
            self.events = Some(events);
        }
        if self
            .restart_at
            .is_some_and(|at| Instant::now() >= at && self.status != LiveStatus::NeedsUpdate)
        {
            self.restart_at = None;
            self.launch();
            changed = true;
        }
        if let Some(actions) = self.tray_actions.take() {
            while let Ok(action) = actions.try_recv() {
                changed = true;
                self.handle_tray(action, cx);
            }
            self.tray_actions = Some(actions);
        }
        if changed {
            self.publish_tray();
            cx.notify();
        }
    }

    fn handle_tray(&mut self, action: tray::TrayAction, cx: &mut Context<Self>) {
        match action {
            tray::TrayAction::TogglePopover => {
                if self
                    .panel_closed_at
                    .is_some_and(|at| at.elapsed() < TOGGLE_GUARD)
                {
                    self.panel_closed_at = None;
                    return;
                }
                self.toggle_panel(cx);
            }
            tray::TrayAction::OpenApp => {
                self.close_panel(cx);
                self.open_main(None, cx);
            }
            tray::TrayAction::OpenSettings => {
                self.close_panel(cx);
                self.memory.borrow_mut().settings_open = true;
                self.open_main(None, cx);
            }
            tray::TrayAction::OpenSession(target) => {
                self.close_panel(cx);
                self.open_main(Some(target), cx);
            }
            tray::TrayAction::Quit => cx.quit(),
        }
    }

    fn publish_tray(&mut self) {
        let (working, waiting, warning) = self.counts();
        let rows: Vec<TrayRow> = self
            .rows()
            .into_iter()
            .take(5)
            .map(|session| TrayRow {
                source: session.source.clone(),
                title: session.title.clone(),
                state: session.state.label().to_string(),
                target: session.target(),
            })
            .collect();
        let header = match &self.status {
            LiveStatus::NeedsUpdate => "Update promptscope to watch live sessions".to_string(),
            LiveStatus::Failed(message) => format!("Watcher unavailable · {message}"),
            _ => format!("{working} working · {waiting} waiting"),
        };
        let tooltip = if working + waiting == 0 {
            "Promptscope · no active session".to_string()
        } else {
            format!("Promptscope · {working} working · {waiting} waiting")
        };
        let title = if working > 0 {
            working.to_string()
        } else {
            String::new()
        };
        if let Some(tray) = self.tray.as_mut() {
            tray.update(&title, warning, &tooltip, header, rows);
        }
    }

    /// `(working, waiting, any_warning)` over the whole snapshot.
    pub fn counts(&self) -> (usize, usize, bool) {
        let mut working = 0;
        let mut waiting = 0;
        let mut warning = false;
        for session in self.snapshot.iter().flat_map(|snapshot| &snapshot.sessions) {
            match session.state {
                LiveState::Working | LiveState::Starting => working += 1,
                LiveState::Waiting => waiting += 1,
                LiveState::Error | LiveState::Stalled => warning = true,
                _ => {}
            }
        }
        (working, waiting, warning)
    }

    /// Live rows, urgent first, then least idle first.
    pub fn rows(&self) -> Vec<&LiveSession> {
        let mut rows: Vec<&LiveSession> = self
            .snapshot
            .iter()
            .flat_map(|snapshot| &snapshot.sessions)
            .filter(|session| session.state.is_live())
            .collect();
        rows.sort_by(|left, right| {
            left.state
                .rank()
                .cmp(&right.state.rank())
                .then_with(|| {
                    left.idle_ms
                        .unwrap_or(i64::MAX)
                        .cmp(&right.idle_ms.unwrap_or(i64::MAX))
                })
                .then_with(|| left.id.cmp(&right.id))
        });
        rows
    }

    #[cfg_attr(not(feature = "devtools"), allow(dead_code))]
    pub fn snapshot(&self) -> Option<&LiveSnapshot> {
        self.snapshot.as_ref()
    }

    pub fn status(&self) -> &LiveStatus {
        &self.status
    }

    pub fn needs_update(&self) -> bool {
        self.status == LiveStatus::NeedsUpdate
    }

    pub fn close_to_tray(&self) -> bool {
        self.settings.close_to_tray
    }

    pub fn set_close_to_tray(&mut self, on: bool, cx: &mut Context<Self>) {
        self.settings.close_to_tray = on;
        if let Err(error) = self.settings.save(&self.settings_path) {
            eprintln!("promptscope: could not save settings: {error}");
        }
        cx.notify();
    }

    pub fn hide_missing_workspaces(&self) -> bool {
        self.settings.hide_missing_workspaces
    }

    pub fn set_hide_missing_workspaces(&mut self, on: bool, cx: &mut Context<Self>) {
        self.settings.hide_missing_workspaces = on;
        if let Err(error) = self.settings.save(&self.settings_path) {
            eprintln!("promptscope: could not save settings: {error}");
        }
        cx.notify();
    }

    pub fn light(&self) -> bool {
        self.settings.light
    }

    pub fn set_light(&mut self, on: bool, cx: &mut Context<Self>) {
        self.settings.light = on;
        if let Err(error) = self.settings.save(&self.settings_path) {
            eprintln!("promptscope: could not save settings: {error}");
        }
        ns_ui::set_light(on);
        ns_ui::apply_kit_theme(on, cx);
        cx.notify();
    }

    pub fn memory(&self) -> Rc<RefCell<WindowMemory>> {
        self.memory.clone()
    }

    /// The user closed the last window. The watcher and the status item stay,
    /// and the app leaves the Dock until the tray brings the window back.
    pub fn hide_main(&mut self, cx: &mut Context<Self>) {
        self.close_panel(cx);
        self.main = None;
        cx.set_activation_policy(ActivationPolicy::Accessory);
        cx.notify();
    }

    /// Registers the window so the tray can bring it back instead of making a
    /// second one. The window calls this as it is built.
    pub fn attach_main(
        &mut self,
        handle: AnyWindowHandle,
        view: WeakEntity<PromptscopeWindow>,
        cx: &mut Context<Self>,
    ) {
        self.main = Some((handle, view));
        self.opening_main = false;
        cx.notify();
    }

    fn main_open(&self) -> Option<(AnyWindowHandle, Entity<PromptscopeWindow>)> {
        let (handle, view) = self.main.as_ref()?;
        Some((*handle, view.upgrade()?))
    }

    /// Opens the main window, or brings it back if it is already up. A target
    /// opens in that window even when it was already up.
    pub fn open_main(&mut self, target: Option<LiveTarget>, cx: &mut Context<Self>) {
        if let Some(target) = &target {
            let mut memory = self.memory.borrow_mut();
            memory.settings_open = false;
            memory.workspace = None;
            memory.live = Some(target.clone());
            memory.selected = Some(target.id.clone());
        }
        cx.set_activation_policy(ActivationPolicy::Regular);
        if let Some((handle, view)) = self.main_open() {
            let show_settings = self.memory.borrow().settings_open;
            // Deferred: the view reads this entity, which is leased here.
            let live = cx.entity();
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, cx| {
                    // The tray watches this Mac, whatever machine is open. The
                    // new view takes the session from the memory set above.
                    if target.is_some() && view.read(cx).machine.is_some() {
                        crate::open_machine(None, live.clone(), window, cx);
                        if !quiet() {
                            window.activate_window();
                        }
                        return;
                    }
                    view.update(cx, |view, cx| {
                        if let Some(target) = &target {
                            view.open_live(target, cx);
                        } else if show_settings {
                            view.show_settings(cx);
                        }
                    });
                    if !quiet() {
                        window.activate_window();
                    }
                });
                come_forward(cx);
            });
            return;
        }
        // The window opens asynchronously. A second request while it does
        // only updates the memory the new window reads.
        if self.opening_main {
            return;
        }
        self.opening_main = true;
        let live = cx.entity();
        let memory = self.memory.clone();
        cx.defer(move |cx| {
            let view_live = live.clone();
            let opening = ns_ui::open_main_window("Promptscope", cx, move |window, cx| {
                PromptscopeWindow::new(window, cx, view_live, memory)
            });
            let live = live.downgrade();
            cx.spawn(async move |cx| {
                if let Err(error) = opening.await {
                    eprintln!("promptscope: could not open the window: {error}");
                    let _ = live.update(cx, |live, _| live.opening_main = false);
                }
            })
            .detach();
            come_forward(cx);
        });
    }

    pub fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.close_panel(cx);
        self.memory.borrow_mut().settings_open = true;
        self.open_main(None, cx);
    }

    pub fn open_session(&mut self, target: LiveTarget, cx: &mut Context<Self>) {
        self.close_panel(cx);
        self.open_main(Some(target), cx);
    }

    pub fn panel_open(&self) -> bool {
        self.panel
            .as_ref()
            .is_some_and(|(_, view)| view.upgrade().is_some())
    }

    /// The main window, while it is open.
    #[cfg(feature = "devtools")]
    pub fn main_window(&self) -> Option<AnyWindowHandle> {
        self.main_open().map(|(handle, _)| handle)
    }

    #[cfg(feature = "devtools")]
    pub fn click_tray(&self) -> Result<(), String> {
        self.tray
            .as_ref()
            .and_then(|tray| tray.click())
            .ok_or_else(|| "no tray icon".to_string())
    }

    /// The popover's window, so the dev channel can capture it too.
    #[cfg(feature = "devtools")]
    pub fn panel_window(&self) -> Option<AnyWindowHandle> {
        self.panel
            .as_ref()
            .and_then(|(handle, view)| view.upgrade().map(|_| *handle))
    }

    pub fn panel_closed(&mut self) {
        self.panel_closed_at = Some(Instant::now());
    }

    pub fn close_panel(&mut self, cx: &mut Context<Self>) {
        self.panel_pending = None;
        if let Some((handle, _)) = self.panel.take() {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            });
        }
    }

    pub fn toggle_panel(&mut self, cx: &mut Context<Self>) {
        if self.panel_open() || self.panel_pending.is_some() {
            self.close_panel(cx);
            return;
        }
        self.show_panel(true, cx);
    }

    /// Opens the popover under the status item. `activate` brings the app
    /// forward, which a status item click needs and the dev channel does not.
    pub fn show_panel(&mut self, activate: bool, cx: &mut Context<Self>) {
        if self.panel_open() || self.panel_pending.is_some() {
            if activate {
                come_forward(cx);
            }
            return;
        }
        self.panel = None;
        let anchor = self
            .tray
            .as_ref()
            .and_then(|tray| tray.anchor(PANEL_SIZE.0, PANEL_SIZE.1));
        let Some((x, y)) = anchor else {
            eprintln!("promptscope: no tray anchor for the popover");
            return;
        };
        let bounds = Bounds::new(
            point(px(x), px(y)),
            size(px(PANEL_SIZE.0), px(PANEL_SIZE.1)),
        );
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            kind: WindowKind::PopUp,
            focus: true,
            show: true,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        };
        self.panel_opens += 1;
        let request = self.panel_opens;
        self.panel_pending = Some(request);
        let live = cx.entity();
        // Deferred: the popover's first render reads this entity, which is
        // leased for the rest of this call.
        cx.defer(move |cx| {
            if activate {
                come_forward(cx);
            }
            let view_live = live.clone();
            let opening = gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| LivePanel::new(view_live, window, cx))
            });
            cx.spawn(async move |cx| {
                let opened = opening.await;
                live.update(cx, |center, cx| match opened {
                    Ok((handle, view)) if center.panel_pending == Some(request) => {
                        center.panel_pending = None;
                        center.panel = Some((handle, view.downgrade()));
                        cx.notify();
                    }
                    // Closed again before it opened.
                    Ok((handle, _)) => cx.defer(move |cx| {
                        let _ = handle.update(cx, |_, window, _| window.remove_window());
                    }),
                    Err(error) => {
                        center.panel_pending = None;
                        eprintln!("promptscope: could not open the popover: {error}");
                    }
                });
            })
            .detach();
        });
    }

    /// Tray state for the dev channel and for `state`.
    #[cfg_attr(not(feature = "devtools"), allow(dead_code))]
    pub fn tray_summary(&self) -> (bool, usize, bool, bool, bool) {
        let (working, _, warning) = self.counts();
        (
            self.tray.is_some(),
            working,
            warning,
            self.panel_open(),
            self.main_open().is_some(),
        )
    }
}

fn last_line(text: &str) -> String {
    text.lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .map(|line| line.trim().to_string())
        .unwrap_or_else(|| text.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(document: &str) -> String {
        format!(
            r#"{{"type":"snapshot","schemaVersion":1,"sequence":1,"at":1000,"initial":false,"activeWindowMs":1800000,"idleAfterMs":900000,"stallAfterMs":300000,"sessions":[{}],"notes":[]}}"#,
            document
        )
    }

    fn session(id: &str, state: &str, idle: i64) -> String {
        format!(
            r#"{{"id":"{id}","source":"dsh","title":"t","cwd":"/w","model":null,"agent":"a","locator":"/w/log","updatedAt":null,"lastActivityAt":1000,"idleMs":{idle},"state":"{state}","transcriptBytes":10,"contextPercent":null,"contextWindow":null,"promptTokens":null,"turn":0,"lastEntry":null}}"#
        )
    }

    #[test]
    fn a_snapshot_line_parses() {
        let snapshot = parse_snapshot(&line(&session("dsh:a", "working", 10))).unwrap();
        assert_eq!(snapshot.sequence, 1);
        assert_eq!(snapshot.sessions[0].state, LiveState::Working);
        assert_eq!(snapshot.sessions[0].action(), "no events yet");
    }

    #[test]
    fn bad_lines_and_other_documents_are_skipped() {
        assert!(parse_snapshot("not json").is_none());
        assert!(parse_snapshot(r#"{"type":"event","schemaVersion":1}"#).is_none());
        assert!(parse_snapshot(r#"{"type":"snapshot","schemaVersion":2,"sessions":[]}"#).is_none());
        assert!(parse_snapshot("").is_none());
    }

    #[test]
    fn rows_are_urgent_first_and_drop_idle() {
        let center = LiveCenter {
            snapshot: parse_snapshot(&line(&format!(
                "{},{},{},{}",
                session("dsh:working", "working", 100),
                session("dsh:error", "error", 900),
                session("dsh:idle", "idle", 10),
                session("dsh:waiting", "waiting", 500)
            ))),
            status: LiveStatus::Running,
            failures: 0,
            restart_at: None,
            watcher: None,
            events: None,
            settings: AppSettings::default(),
            settings_path: PathBuf::new(),
            memory: Rc::new(RefCell::new(WindowMemory::default())),
            main: None,
            opening_main: false,
            panel: None,
            panel_pending: None,
            panel_opens: 0,
            panel_closed_at: None,
            tray: None,
            tray_actions: None,
        };
        let ids: Vec<&str> = center.rows().iter().map(|row| row.id.as_str()).collect();
        assert_eq!(ids, ["dsh:error", "dsh:working", "dsh:waiting"]);
    }

    #[test]
    fn an_old_cli_asks_for_an_update() {
        assert!(needs_update_exit(Some(2), "error: unknown command: watch"));
        assert!(!needs_update_exit(Some(1), "unknown command"));
        assert!(!needs_update_exit(Some(2), "boom"));
        assert!(!needs_update_exit(None, "unknown command"));
    }

    #[test]
    fn restart_delay_caps_at_thirty_seconds() {
        assert_eq!(restart_delay(1), Duration::from_secs(2));
        assert_eq!(restart_delay(2), Duration::from_secs(4));
        assert_eq!(restart_delay(3), Duration::from_secs(8));
        assert_eq!(restart_delay(4), Duration::from_secs(16));
        assert_eq!(restart_delay(5), Duration::from_secs(30));
        assert_eq!(restart_delay(99), Duration::from_secs(30));
    }

    #[test]
    fn ages_read_in_seconds_minutes_hours_and_days() {
        assert_eq!(age_text(4_500), "4 s");
        assert_eq!(age_text(180_000), "3 m");
        assert_eq!(age_text(7_200_000), "2 h");
        assert_eq!(age_text(172_800_000), "2 d");
    }
}
