use crate::environment::LibraryRoots;
use crate::json::sort_value;
use crate::live::{LiveSession, LiveSnapshot};
use crate::models::SessionRef;
use crate::scanner::{LibraryScanner, SessionAnalyzer};
use chrono::{DateTime, Utc};
use notify::{Config, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

const DEBOUNCE: Duration = Duration::from_millis(500);
const SWEEP: Duration = Duration::from_secs(10);
const FULL_RESCAN: Duration = Duration::from_secs(60);
const UNKNOWN_RESCAN: Duration = Duration::from_secs(10);
const MAX_ANALYSES_PER_TICK: usize = 8;
const UNKNOWN_CLOCK_BUDGET: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchOptions {
    pub roots: LibraryRoots,
    /// Include sessions whose last recorded activity is at or after this instant.
    pub since: DateTime<Utc>,
    /// `since` was given as a span, so the window moves with the clock.
    pub sliding: bool,
    pub interval: Duration,
    pub once: bool,
    pub json: bool,
    /// The clock for the first snapshot; the runner advances it with elapsed time.
    pub now: DateTime<Utc>,
}

/// Streams one live snapshot per line until stdin closes, or prints one snapshot
/// with `--once`. Returns the process exit code.
pub fn run_watch(options: &WatchOptions, out: &mut impl Write) -> i32 {
    crate::log_info!(
        "watch",
        "start interval_ms={} once={} json={}",
        options.interval.as_millis(),
        options.once,
        options.json
    );
    let started = Instant::now();
    let result = Runner::run(options, out);
    crate::log_info!(
        "watch",
        "stop after_ms={} result={}",
        started.elapsed().as_millis(),
        match &result {
            Ok(()) => "ok".to_string(),
            Err(error) => error.to_string(),
        }
    );
    match result {
        Ok(()) => 0,
        Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => 0,
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "promptscope watch: {error}");
            5
        }
    }
}

struct IndexEntry {
    reference: SessionRef,
    live: Option<LiveSession>,
}

struct Runner {
    options: WatchOptions,
    since_ms: i64,
    started: Instant,
    /// The wall clock at the start. `Instant` stands still while a Mac sleeps, so
    /// ages cannot come from it.
    started_wall: DateTime<Utc>,
    base: DateTime<Utc>,
    index: HashMap<String, IndexEntry>,
    dir_ids: HashMap<PathBuf, Vec<String>>,
    file_ids: HashMap<PathBuf, Vec<String>>,
    stem_ids: HashMap<(PathBuf, String), Vec<String>>,
    dirty: HashMap<String, Instant>,
    stamps: HashMap<String, Option<SystemTime>>,
    scan_notes: BTreeSet<String>,
    runtime_notes: BTreeSet<String>,
    _watcher: Option<RecommendedWatcher>,
    events: Receiver<PathBuf>,
    rescan_at: Option<Instant>,
    last_sweep: Instant,
    last_scan: Instant,
    sequence: u64,
}

impl Runner {
    fn run(options: &WatchOptions, out: &mut impl Write) -> std::io::Result<()> {
        let mut runner = Runner::new(options);
        let stop = Arc::new(AtomicBool::new(false));
        if !options.once {
            watch_stdin(stop.clone());
        }
        let start = runner.started;
        let mut next_emit = start;
        let mut initial = true;
        loop {
            let now = Instant::now();
            let now_ms = if options.once {
                options.now.timestamp_millis()
            } else {
                runner.clock_ms(Utc::now())
            };
            if !options.once && stop.load(Ordering::SeqCst) {
                break;
            }
            runner.drain_events(now);
            runner.flush_dirty(now, now_ms);
            if now.duration_since(runner.last_sweep) >= SWEEP {
                runner.sweep(now);
                runner.last_sweep = now;
            }
            let rescan_due = runner.rescan_at.is_some_and(|at| now >= at)
                || now.duration_since(runner.last_scan) >= FULL_RESCAN;
            if rescan_due {
                runner.rescan(now);
            }
            if options.once || now >= next_emit {
                let snapshot = runner.snapshot(now_ms, initial);
                runner.write(out, &snapshot)?;
                runner.sequence += 1;
                initial = false;
                if options.once {
                    break;
                }
                next_emit = now + options.interval;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }

    fn new(options: &WatchOptions) -> Self {
        let started = Instant::now();
        let now_ms = options.now.timestamp_millis();
        let since_ms = options.since.timestamp_millis();
        let mut runner = Runner {
            options: options.clone(),
            since_ms,
            started,
            started_wall: Utc::now(),
            base: options.now,
            index: HashMap::new(),
            dir_ids: HashMap::new(),
            file_ids: HashMap::new(),
            stem_ids: HashMap::new(),
            dirty: HashMap::new(),
            stamps: HashMap::new(),
            scan_notes: BTreeSet::new(),
            runtime_notes: BTreeSet::new(),
            _watcher: None,
            events: mpsc::channel::<PathBuf>().1,
            rescan_at: None,
            last_sweep: started,
            last_scan: started,
            sequence: 0,
        };
        runner.rescan(started);
        if !options.once {
            runner.install_watcher();
        }
        // The first snapshot must be useful immediately, so analyze the active
        // candidates now instead of waiting for the debounce tick.
        let mut unknown_budget = UNKNOWN_CLOCK_BUDGET;
        let ready: Vec<SessionRef> = runner
            .index
            .values()
            .filter(|entry| {
                entry.live.is_none() && {
                    let known = entry.reference.updated_at.is_some();
                    if known {
                        runner.candidate(&entry.reference)
                    } else if unknown_budget > 0 {
                        unknown_budget -= 1;
                        runner.candidate(&entry.reference)
                    } else {
                        false
                    }
                }
            })
            .map(|entry| entry.reference.clone())
            .collect();
        for reference in ready {
            runner.analyze(&reference, now_ms);
            runner.dirty.remove(&reference.id);
        }
        runner
    }

    fn clock_ms(&self, wall: DateTime<Utc>) -> i64 {
        self.base.timestamp_millis() + (wall - self.started_wall).num_milliseconds()
    }

    fn candidate(&self, reference: &SessionRef) -> bool {
        if reference.is_noise() {
            return false;
        }
        match reference.updated_at {
            Some(updated) if updated.timestamp_millis() < self.since_ms => {
                // Some providers stamp a session only now and then. A log written
                // lately is worth a look; the clocks in it decide whether it is shown.
                !reference.locator.contains('#')
                    && stamp_of(reference).is_some_and(|written| {
                        DateTime::<Utc>::from(written).timestamp_millis() >= self.since_ms
                    })
            }
            _ => true,
        }
    }

    fn install_watcher(&mut self) {
        let (sender, receiver) = mpsc::channel();
        self.events = receiver;
        let watcher = RecommendedWatcher::new(
            move |result: notify::Result<notify::Event>| {
                if let Ok(event) = result {
                    for path in event.paths {
                        let _ = sender.send(path);
                    }
                }
            },
            Config::default(),
        );
        let mut watcher = match watcher {
            Ok(watcher) => watcher,
            Err(error) => {
                crate::log_warn!("watch", "filesystem watcher unavailable: {error}");
                self.runtime_notes
                    .insert(format!("live filesystem watch unavailable: {error}"));
                return;
            }
        };
        let mut watched = 0usize;
        let mut seen = HashSet::new();
        for root in watch_roots(&self.options.roots) {
            if !seen.insert(root.clone()) {
                continue;
            }
            if !root.is_dir() {
                continue;
            }
            if let Err(error) = watcher.watch(&root, RecursiveMode::Recursive) {
                crate::log_warn!("watch", "could not watch {}: {error}", root.display());
                self.runtime_notes
                    .insert(format!("could not watch {}: {error}", root.display()));
            } else {
                crate::log_debug!("watch", "watching {}", root.display());
                watched += 1;
            }
        }
        if watched == 0 {
            crate::log_warn!("watch", "no session directory could be watched");
            self.runtime_notes
                .insert("no session directory could be watched; relying on rescans".into());
        }
        self._watcher = Some(watcher);
    }

    fn rescan(&mut self, now: Instant) {
        crate::log_debug!("watch", "rescan");
        let scan = LibraryScanner::scan(&self.options.roots);
        self.scan_notes = scan.notes.into_iter().collect();
        let old = std::mem::take(&mut self.index);
        let mut index = HashMap::new();
        let mut unknown_budget = UNKNOWN_CLOCK_BUDGET;
        for reference in scan.sessions {
            let previous = old.get(&reference.id);
            let changed =
                previous.is_some_and(|entry| entry.reference.fingerprint != reference.fingerprint);
            // A stale row stays until the new read replaces it.
            let keep = previous.and_then(|entry| entry.live.clone());
            let mut candidate = self.candidate(&reference);
            if reference.updated_at.is_none() {
                if unknown_budget == 0 {
                    candidate = false;
                } else {
                    unknown_budget -= 1;
                }
            }
            if (keep.is_none() && candidate) || (keep.is_some() && changed) {
                self.mark(reference.id.clone(), now);
            }
            let id = reference.id.clone();
            // Two logs can claim one id; a hidden one must not cover the other.
            if reference.is_noise() && index.contains_key(&id) {
                continue;
            }
            index.insert(
                id,
                IndexEntry {
                    reference,
                    live: keep,
                },
            );
        }
        self.index = index;
        self.dirty.retain(|id, _| self.index.contains_key(id));
        self.rebuild_locators();
        // Baselines stay as they were taken at the last read; a new one here would
        // hide a write that nothing has read yet.
        let index = &self.index;
        self.stamps.retain(|id, _| index.contains_key(id));
        self.last_scan = now;
        self.rescan_at = None;
    }

    fn rebuild_locators(&mut self) {
        self.dir_ids.clear();
        self.file_ids.clear();
        self.stem_ids.clear();
        for (id, entry) in &self.index {
            let path = locator_path(&entry.reference);
            if path.is_dir() {
                self.dir_ids.entry(path).or_default().push(id.clone());
            } else {
                self.file_ids
                    .entry(path.clone())
                    .or_default()
                    .push(id.clone());
                if let (Some(parent), Some(stem)) = (path.parent(), path.file_stem()) {
                    self.stem_ids
                        .entry((parent.to_path_buf(), stem.to_string_lossy().into_owned()))
                        .or_default()
                        .push(id.clone());
                }
            }
        }
        for ids in self.dir_ids.values_mut() {
            ids.sort();
            ids.dedup();
        }
        for ids in self.file_ids.values_mut() {
            ids.sort();
            ids.dedup();
        }
        for ids in self.stem_ids.values_mut() {
            ids.sort();
            ids.dedup();
        }
    }

    /// The debounce runs from the first unread change, so a session that is
    /// written without pause is still read.
    fn mark(&mut self, id: String, now: Instant) {
        self.dirty.entry(id).or_insert(now);
    }

    /// The only read of a session log.
    fn analyze(&mut self, reference: &SessionRef, now_ms: i64) {
        // Stamped before the read: a write during it shows up in the next sweep.
        let stamp = stamp_of(reference);
        let report = SessionAnalyzer::report(reference);
        #[cfg(test)]
        follow_tests::after_read();
        self.stamps.insert(reference.id.clone(), stamp);
        if let Some(entry) = self.index.get_mut(&reference.id) {
            entry.live = Some(LiveSession::from_report(&report, now_ms));
        }
    }

    fn drain_events(&mut self, now: Instant) {
        while let Ok(path) = self.events.try_recv() {
            if let Some(ids) = self.file_ids.get(&path) {
                for id in ids {
                    self.dirty.entry(id.clone()).or_insert(now);
                }
                continue;
            }
            // A sidecar (`.json`, `-wal`, `-shm`) shares the locator's stem, so it
            // marks that session and not every neighbour in the folder.
            if let (Some(parent), Some(stem)) = (path.parent(), path.file_stem()) {
                if let Some(ids) = self
                    .stem_ids
                    .get(&(parent.to_path_buf(), stem.to_string_lossy().into_owned()))
                {
                    for id in ids {
                        self.dirty.entry(id.clone()).or_insert(now);
                    }
                    continue;
                }
            }
            let mut current = path.parent();
            while let Some(dir) = current {
                if let Some(ids) = self.dir_ids.get(dir) {
                    for id in ids {
                        self.dirty.entry(id.clone()).or_insert(now);
                    }
                    break;
                }
                current = dir.parent();
            }
            if current.is_some() {
                continue;
            }
            if session_candidate_path(&path) {
                let at = now + UNKNOWN_RESCAN;
                self.rescan_at = Some(match self.rescan_at {
                    Some(previous) if previous < at => previous,
                    _ => at,
                });
            }
        }
    }

    fn flush_dirty(&mut self, now: Instant, now_ms: i64) {
        let mut ready: Vec<(Instant, String)> = self
            .dirty
            .iter()
            .filter(|(_, at)| now.duration_since(**at) >= DEBOUNCE)
            .map(|(id, at)| (*at, id.clone()))
            .collect();
        // Longest waiting first, so busy sessions cannot keep another one unread.
        ready.sort();
        for (_, id) in ready.into_iter().take(MAX_ANALYSES_PER_TICK) {
            self.dirty.remove(&id);
            let Some(entry) = self.index.get(&id) else {
                continue;
            };
            let reference = entry.reference.clone();
            self.analyze(&reference, now_ms);
        }
    }

    fn sweep(&mut self, now: Instant) {
        let current = self.current_stamps();
        for (id, stamp) in &current {
            let previous = self.stamps.get(id).copied().flatten();
            if *stamp != previous && stamp.is_some() {
                self.dirty.entry(id.clone()).or_insert(now);
            }
        }
        self.stamps = current;
    }

    /// The newest mtime in a session folder, or a file's own mtime. It is only a
    /// dirty signal; state ages come from provider clocks.
    fn current_stamps(&self) -> HashMap<String, Option<SystemTime>> {
        self.index
            .iter()
            .filter(|(_, entry)| entry.live.is_some())
            .map(|(id, entry)| (id.clone(), stamp_of(&entry.reference)))
            .collect()
    }

    fn snapshot(&self, now_ms: i64, initial: bool) -> LiveSnapshot {
        let since_ms = if self.options.sliding {
            self.since_ms + (now_ms - self.base.timestamp_millis())
        } else {
            self.since_ms
        };
        let sessions: Vec<LiveSession> = self
            .index
            .values()
            .filter_map(|entry| entry.live.as_ref())
            .map(|live| live.at(now_ms))
            .filter(|live| live.last_activity_at.is_some_and(|at| at >= since_ms))
            .collect();
        let mut notes: Vec<String> = self.scan_notes.iter().cloned().collect();
        notes.extend(self.runtime_notes.iter().cloned());
        notes.sort();
        LiveSnapshot::new(
            self.sequence,
            now_ms,
            initial,
            (self.base.timestamp_millis() - self.since_ms).max(0),
            sessions,
            notes,
        )
    }

    fn write(&self, out: &mut impl Write, snapshot: &LiveSnapshot) -> std::io::Result<()> {
        if self.options.json {
            let mut value = snapshot.to_value();
            sort_value(&mut value);
            let text = serde_json::to_string(&value).unwrap_or_default();
            writeln!(out, "{text}")?;
        } else {
            write!(out, "{}", snapshot_text(snapshot))?;
        }
        out.flush()
    }
}

fn watch_stdin(stop: Arc<AtomicBool>) {
    if std::io::stdin().is_terminal() {
        return;
    }
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin();
        let mut buffer = [0u8; 256];
        loop {
            match stdin.read(&mut buffer) {
                Ok(0) | Err(_) => {
                    stop.store(true, Ordering::SeqCst);
                    break;
                }
                Ok(_) => {}
            }
        }
    });
}

fn watch_roots(roots: &LibraryRoots) -> Vec<PathBuf> {
    vec![
        roots.grok.join("sessions"),
        roots.kiro.join("sessions"),
        roots.omp.join("agent/sessions"),
        roots.pi.join("agent/sessions"),
        roots.devin.join("cli/transcripts"),
        roots.dsh.join("sessions"),
        roots.claude.join("projects"),
        roots.codex.join("sessions"),
        roots.cursor.clone(),
        roots.qoder.join("projects"),
        roots.qoder_ide.clone(),
    ]
}

fn locator_path(reference: &SessionRef) -> PathBuf {
    let locator = match reference.locator.split_once('#') {
        Some((path, _)) => path,
        None => reference.locator.as_str(),
    };
    PathBuf::from(locator)
}

fn stamp_of(reference: &SessionRef) -> Option<SystemTime> {
    let path = locator_path(reference);
    let metadata = std::fs::metadata(&path).ok()?;
    if metadata.is_file() {
        return metadata.modified().ok();
    }
    let mut newest = metadata.modified().ok();
    let entries = std::fs::read_dir(&path).ok()?;
    for entry in entries.flatten() {
        if let Ok(modified) = entry.metadata().and_then(|meta| meta.modified()) {
            newest = Some(match newest {
                Some(previous) if previous > modified => previous,
                _ => modified,
            });
        }
    }
    newest
}

/// An event that cannot be matched to a known session but could be a new one.
fn session_candidate_path(path: &Path) -> bool {
    let text = path.to_string_lossy().to_lowercase();
    let marker = [
        "/sessions/",
        "/projects/",
        "/transcripts/",
        "/chats/",
        "ai-code-tracking",
        "main.sqlite",
    ]
    .iter()
    .any(|needle| text.contains(needle));
    if !marker {
        return false;
    }
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    name.ends_with(".jsonl")
        || name.ends_with(".json")
        || name.ends_with(".db")
        || name.ends_with(".db-wal")
        || name.ends_with(".db-shm")
        || name.ends_with(".zst")
        || name.ends_with(".zstd")
        || name == "main.sqlite"
        || name == "main.sqlite-wal"
        || name == "main.sqlite-shm"
}

fn snapshot_text(snapshot: &LiveSnapshot) -> String {
    let mut lines = vec![format!(
        "live sessions {}  ({} working)",
        snapshot.sessions.len(),
        snapshot
            .sessions
            .iter()
            .filter(|session| session.state == crate::live::LiveState::Working)
            .count()
    )];
    if snapshot.sessions.is_empty() {
        lines.push("no active sessions".into());
    }
    for session in &snapshot.sessions {
        let age = session.idle_ms.map(age_text).unwrap_or_else(|| "-".into());
        let context = session
            .context_percent
            .map(|percent| format!("{percent:.0}%"))
            .unwrap_or_else(|| "-".into());
        lines.push(format!(
            "{:<8} {:<12} {:<40} ctx {:<5} {}",
            session.state.raw(),
            session.source,
            truncate(&session.title, 40),
            context,
            age
        ));
    }
    for note in &snapshot.notes {
        lines.push(format!("note: {note}"));
    }
    format!("{}\n", lines.join("\n"))
}

fn truncate(text: &str, width: usize) -> String {
    let mut out = String::new();
    for (index, character) in text.chars().enumerate() {
        if index >= width {
            out.push('…');
            break;
        }
        out.push(character);
    }
    out
}

fn age_text(milliseconds: i64) -> String {
    let seconds = (milliseconds / 1000).max(0);
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3600 {
        format!("{}m", seconds / 60)
    } else {
        format!("{}h", seconds / 3600)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::environment::LibraryRoots;

    fn roots() -> LibraryRoots {
        LibraryRoots {
            grok: PathBuf::from("/nonexistent/grok"),
            kiro: PathBuf::from("/nonexistent/kiro"),
            omp: PathBuf::from("/nonexistent/omp"),
            pi: PathBuf::from("/nonexistent/pi"),
            devin: PathBuf::from("/nonexistent/devin"),
            dsh: PathBuf::from("/nonexistent/dsh"),
            claude: PathBuf::from("/nonexistent/claude"),
            codex: PathBuf::from("/nonexistent/codex"),
            cursor: PathBuf::from("/nonexistent/cursor"),
            qoder: PathBuf::from("/nonexistent/qoder"),
            qoder_ide: PathBuf::from("/nonexistent/qoder-ide"),
        }
    }

    #[test]
    fn session_candidates_are_transcripts_and_databases() {
        assert!(session_candidate_path(Path::new(
            "/home/u/.claude/projects/p/abc.jsonl"
        )));
        assert!(session_candidate_path(Path::new(
            "/home/u/.codex/sessions/2026/10/27/rollout.jsonl.zst"
        )));
        assert!(session_candidate_path(Path::new(
            "/home/u/Library/Application Support/com.qoder.app.stable/main.sqlite"
        )));
        assert!(!session_candidate_path(Path::new(
            "/home/u/.grok/settings.json"
        )));
        assert!(!session_candidate_path(Path::new(
            "/home/u/.grok/sessions/log.txt"
        )));
    }

    #[test]
    fn once_prints_one_snapshot_with_no_sessions() {
        let options = WatchOptions {
            roots: roots(),
            since: Utc::now() - chrono::Duration::minutes(30),
            sliding: true,
            interval: Duration::from_secs(2),
            once: true,
            json: true,
            now: Utc::now(),
        };
        let mut out = Vec::new();
        assert_eq!(run_watch(&options, &mut out), 0);
        let text = String::from_utf8(out).unwrap();
        let value: serde_json::Value = serde_json::from_str(text.trim()).unwrap();
        assert_eq!(value["type"], "snapshot");
        assert_eq!(value["sessions"].as_array().unwrap().len(), 0);
    }
}

/// The rules of `formal/watch/Watch.tla`, checked on the real `Runner`: random
/// writes (with and without a filesystem event), clock steps, sweeps and
/// rescans against a session of invented content.
#[cfg(test)]
mod follow_tests {
    use super::*;
    use crate::live::LiveEntry;
    use proptest::prelude::*;
    use std::fs::OpenOptions;

    const BASE_MS: i64 = 1_792_000_000_000;

    thread_local! {
        static AFTER_READ: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = Default::default();
    }

    /// Runs once, between a log being read and the result being stored.
    pub(super) fn after_read() {
        if let Some(run) = AFTER_READ.with(|hook| hook.borrow_mut().take()) {
            run();
        }
    }

    struct Lab {
        _dir: tempfile::TempDir,
        roots: LibraryRoots,
        session: PathBuf,
        writes: u64,
    }

    impl Lab {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let at = |name: &str| dir.path().join(name);
            let roots = LibraryRoots {
                grok: at("grok"),
                kiro: at("kiro"),
                omp: at("omp"),
                pi: at("pi"),
                devin: at("devin"),
                dsh: at("dsh"),
                claude: at("claude"),
                codex: at("codex"),
                cursor: at("cursor"),
                qoder: at("qoder"),
                qoder_ide: at("qoder-ide"),
            };
            let session = roots.grok.join("sessions/work/s1");
            std::fs::create_dir_all(&session).unwrap();
            std::fs::write(
                session.join("summary.json"),
                r#"{"info":{"id":"s1","cwd":"/work"},"updated_at":"2026-10-14T09:00:00Z"}"#,
            )
            .unwrap();
            let mut lab = Lab {
                _dir: dir,
                roots,
                session,
                writes: 0,
            };
            lab.write(true);
            lab.write(false);
            lab
        }

        /// One appended row. `chat` rows change the scan fingerprint;
        /// `updates.jsonl` rows do not.
        fn write(&mut self, chat: bool) -> PathBuf {
            self.writes += 1;
            let n = self.writes;
            let (name, row) = if chat {
                (
                    "chat_history.jsonl",
                    format!(r#"{{"type":"user","content":"<user_query>step {n}</user_query>"}}"#),
                )
            } else {
                let ms = BASE_MS + n as i64;
                (
                    "updates.jsonl",
                    format!(
                        r#"{{"method":"session/update","params":{{"update":{{"sessionUpdate":"tool_call","toolCallId":"c{n}","title":"tool{n}","rawInput":{{}}}},"_meta":{{"agentTimestampMs":{ms}}}}}}}"#
                    ),
                )
            };
            let path = self.session.join(name);
            let mut file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .unwrap();
            writeln!(file, "{row}").unwrap();
            // A distinct mtime per write, later than the folder's own as a real
            // append is.
            file.set_modified(SystemTime::now() + Duration::from_secs(n))
                .unwrap();
            path
        }

        fn runner(&self) -> (Runner, mpsc::Sender<PathBuf>) {
            let now = DateTime::from_timestamp_millis(BASE_MS).unwrap();
            let mut runner = Runner::new(&WatchOptions {
                roots: self.roots.clone(),
                since: now - chrono::Duration::days(30),
                sliding: true,
                interval: Duration::from_secs(2),
                once: true,
                json: true,
                now,
            });
            let (sender, receiver) = mpsc::channel();
            runner.events = receiver;
            (runner, sender)
        }
    }

    type Seen = (i64, i64, Option<LiveEntry>);

    fn seen(live: &LiveSession) -> Seen {
        (live.transcript_bytes, live.turn, live.last_entry.clone())
    }

    fn on_disk(lab: &Lab) -> Seen {
        let reference = LibraryScanner::scan(&lab.roots).sessions.remove(0);
        seen(&LiveSession::from_report(
            &SessionAnalyzer::report(&reference),
            BASE_MS,
        ))
    }

    fn row(runner: &Runner) -> Option<Seen> {
        runner.snapshot(BASE_MS, false).sessions.first().map(seen)
    }

    fn step(runner: &mut Runner, now: Instant) {
        runner.drain_events(now);
        runner.flush_dirty(now, BASE_MS);
    }

    fn settle(runner: &mut Runner, mut now: Instant) {
        for _ in 0..4 {
            now += FULL_RESCAN;
            step(runner, now);
            runner.rescan(now);
            now += SWEEP;
            step(runner, now);
            runner.sweep(now);
            now += DEBOUNCE;
            step(runner, now);
        }
    }

    #[derive(Clone, Debug)]
    enum Op {
        Write { chat: bool, event: bool },
        Pass(u64),
        Sweep,
        Rescan,
    }

    fn op() -> impl Strategy<Value = Op> {
        prop_oneof![
            4 => (any::<bool>(), any::<bool>()).prop_map(|(chat, event)| Op::Write { chat, event }),
            4 => (50u64..700).prop_map(Op::Pass),
            1 => Just(Op::Sweep),
            2 => Just(Op::Rescan),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 256, failure_persistence: None, ..ProptestConfig::default() })]

        #[test]
        fn a_row_stays_and_ends_on_what_the_log_says(ops in prop::collection::vec(op(), 1..24)) {
            let mut lab = Lab::new();
            let (mut runner, events) = lab.runner();
            let mut now = runner.started;
            prop_assert!(row(&runner).is_some());
            for op in ops {
                match op {
                    Op::Write { chat, event } => {
                        let path = lab.write(chat);
                        if event {
                            events.send(path).unwrap();
                        }
                    }
                    Op::Pass(ms) => {
                        now += Duration::from_millis(ms);
                        step(&mut runner, now);
                    }
                    Op::Sweep => runner.sweep(now),
                    Op::Rescan => runner.rescan(now),
                }
                prop_assert!(row(&runner).is_some(), "the row vanished");
            }
            settle(&mut runner, now);
            prop_assert_eq!(row(&runner), Some(on_disk(&lab)));
        }
    }

    #[test]
    fn a_session_written_without_pause_is_still_analyzed() {
        let mut lab = Lab::new();
        let (mut runner, events) = lab.runner();
        let before = row(&runner);
        let mut now = runner.started;
        for _ in 0..20 {
            events.send(lab.write(false)).unwrap();
            now += Duration::from_millis(100);
            step(&mut runner, now);
        }
        assert_ne!(row(&runner), before, "two seconds of writes, never read");
    }

    #[test]
    fn a_write_during_a_read_is_picked_up_by_the_sweep() {
        let mut lab = Lab::new();
        let (mut runner, events) = lab.runner();
        let mut now = runner.started;
        events.send(lab.write(false)).unwrap();
        step(&mut runner, now);
        // The next write lands while that one is being read, and its event is lost.
        let mut other = Lab {
            _dir: tempfile::tempdir().unwrap(),
            roots: lab.roots.clone(),
            session: lab.session.clone(),
            writes: lab.writes,
        };
        AFTER_READ.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move || {
                other.write(false);
            }))
        });
        now += DEBOUNCE;
        step(&mut runner, now);
        settle(&mut runner, now);
        assert_eq!(row(&runner), Some(on_disk(&lab)));
    }

    #[test]
    fn a_row_leaves_when_its_span_has_passed() {
        let mut lab = Lab::new();
        lab.write(false);
        let (mut runner, _events) = lab.runner();
        let listed =
            |runner: &Runner, after: i64| runner.snapshot(BASE_MS + after, false).sessions.len();
        // Thirty days of window, and a last event at the watch clock.
        let span = 30 * 24 * 60 * 60 * 1000;
        assert_eq!(listed(&runner, span - 1000), 1);
        assert_eq!(listed(&runner, span + 60_000), 0);
        runner.options.sliding = false;
        assert_eq!(
            listed(&runner, span + 60_000),
            1,
            "an instant does not move"
        );
    }

    #[test]
    fn a_rescan_does_not_swallow_an_unseen_write() {
        let mut lab = Lab::new();
        let (mut runner, _events) = lab.runner();
        let now = runner.started;
        lab.write(false);
        runner.rescan(now);
        settle(&mut runner, now);
        assert_eq!(row(&runner), Some(on_disk(&lab)));
    }

    /// The stream is re-read only when a log changes, but time passes anyway.
    #[test]
    fn a_row_ages_while_nothing_is_written() {
        let lab = Lab::new();
        let (runner, _events) = lab.runner();
        let state = |minutes: i64| {
            let row = runner
                .snapshot(BASE_MS + minutes * 60_000, false)
                .sessions
                .remove(0);
            (row.state.raw(), row.idle_ms.unwrap() / 60_000)
        };
        assert_eq!(state(0).0, "working");
        assert_eq!(state(6), ("stalled", 6));
        assert_eq!(state(20), ("stalled", 20));
    }

    /// The tray keeps `watch` running for days, over nights with the lid shut.
    #[test]
    fn the_clock_goes_on_while_the_mac_sleeps() {
        let lab = Lab::new();
        let (runner, _events) = lab.runner();
        let night = chrono::Duration::hours(8);
        assert_eq!(
            runner.clock_ms(runner.started_wall + night),
            BASE_MS + night.num_milliseconds()
        );
    }

    /// Grok stamps `summary.json` now and then; the log beside it is newer.
    #[test]
    fn a_session_with_an_old_stamp_and_a_fresh_log_is_listed_at_once() {
        let lab = Lab::new();
        let now = DateTime::from_timestamp_millis(BASE_MS).unwrap();
        let runner = Runner::new(&WatchOptions {
            roots: lab.roots.clone(),
            since: now - chrono::Duration::minutes(30),
            sliding: true,
            interval: Duration::from_secs(2),
            once: true,
            json: true,
            now,
        });
        assert!(row(&runner).is_some());
    }

    #[test]
    fn the_session_waiting_longest_is_read_first() {
        let lab = Lab::new();
        let (mut runner, _events) = lab.runner();
        let start = runner.started;
        for n in 0..40u64 {
            runner
                .dirty
                .insert(format!("s{n}"), start + Duration::from_millis(n));
        }
        runner.flush_dirty(start + Duration::from_secs(1), BASE_MS);
        let mut left: Vec<Duration> = runner.dirty.values().map(|at| *at - start).collect();
        left.sort();
        assert_eq!(left[0], Duration::from_millis(MAX_ANALYSES_PER_TICK as u64));
    }

    /// Which session a filesystem event marks: the file itself, else its
    /// sidecars (same folder and stem), else the session folder above it; a
    /// transcript nobody knows asks for a rescan. Every ordered pair of events.
    #[test]
    fn an_event_marks_its_own_session_and_no_neighbour() {
        let lab = Lab::new();
        let root = lab._dir.path().join("x/sessions");
        std::fs::create_dir_all(root.join("folder/deep")).unwrap();
        for file in ["a.jsonl", "b.jsonl", "c.sqlite"] {
            std::fs::write(root.join(file), "").unwrap();
        }
        let (mut runner, events) = lab.runner();
        let template = runner.index.values().next().unwrap().reference.clone();
        runner.index.clear();
        for (id, locator) in [
            ("a", "a.jsonl"),
            ("b", "b.jsonl"),
            ("c1", "c.sqlite#1"),
            ("c2", "c.sqlite#2"),
            ("folder", "folder"),
        ] {
            let mut reference = template.clone();
            reference.id = id.into();
            reference.locator = root.join(locator).to_string_lossy().into_owned();
            runner.index.insert(
                id.into(),
                IndexEntry {
                    reference,
                    live: None,
                },
            );
        }
        runner.rebuild_locators();
        let cases: &[(&str, &[&str], bool)] = &[
            ("a.jsonl", &["a"], false),
            ("a.json", &["a"], false),
            ("b.jsonl", &["b"], false),
            ("c.sqlite", &["c1", "c2"], false),
            ("c.sqlite-wal", &["c1", "c2"], false),
            ("folder/updates.jsonl", &["folder"], false),
            ("folder/deep/er.txt", &["folder"], false),
            ("new.jsonl", &[], true),
            ("new.txt", &[], false),
        ];
        let now = runner.started;
        for first in cases {
            for second in cases {
                runner.dirty.clear();
                runner.rescan_at = None;
                for (path, ..) in [first, second] {
                    events.send(root.join(path)).unwrap();
                }
                runner.drain_events(now);
                let got: BTreeSet<&str> = runner.dirty.keys().map(String::as_str).collect();
                let want: BTreeSet<&str> = first.1.iter().chain(second.1).copied().collect();
                assert_eq!(got, want, "{} then {}", first.0, second.0);
                assert_eq!(
                    runner.rescan_at,
                    (first.2 || second.2).then(|| now + UNKNOWN_RESCAN),
                    "{} then {}",
                    first.0,
                    second.0
                );
            }
        }
    }
}

#[cfg(test)]
mod extra_tests {
    use super::*;
    use std::io::ErrorKind;

    fn options(root: &Path, once: bool) -> WatchOptions {
        let mut roots = LibraryRoots::under(root);
        // The tests use real subfolders of one temp home.
        roots.grok = root.join(".grok");
        roots.kiro = root.join(".kiro");
        WatchOptions {
            roots,
            since: Utc::now() - chrono::Duration::hours(1),
            sliding: true,
            interval: Duration::from_millis(250),
            once,
            json: true,
            now: Utc::now(),
        }
    }

    fn write_pi_file(root: &Path, name: &str) -> PathBuf {
        let path = root
            .join(".pi/agent/sessions/proj")
            .join(format!("{name}.jsonl"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let rows = [
            serde_json::json!({"type": "session", "id": name, "timestamp": "2026-10-19T00:00:00Z", "cwd": "/work/pi"}),
            serde_json::json!({"type": "message", "timestamp": "2026-10-19T00:00:01Z", "message": {"role": "user", "content": "hi"}}),
        ];
        let text = rows
            .iter()
            .map(|row| row.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(&path, text).unwrap();
        path
    }

    fn write_grok_folder(root: &Path, id: &str) -> PathBuf {
        let folder = root.join(".grok/sessions/group").join(id);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("summary.json"),
            format!("{{\"info\":{{\"id\":\"{id}\",\"cwd\":\"/work/g\"}}}}"),
        )
        .unwrap();
        std::fs::write(
            folder.join("chat_history.jsonl"),
            "{\"type\":\"user\",\"content\":\"hi\"}\n",
        )
        .unwrap();
        folder
    }

    #[test]
    fn text_snapshot_helpers_and_paths() {
        assert_eq!(age_text(-5), "0s");
        assert_eq!(age_text(59_999), "59s");
        assert_eq!(age_text(60_000), "1m");
        assert_eq!(age_text(3_600_000), "1h");
        assert_eq!(truncate("abcdef", 3), "abc…");
        assert_eq!(truncate("ab", 3), "ab");
        let live = crate::live::LiveSession {
            id: "grok:g".into(),
            source: "grok".into(),
            title: "T".into(),
            cwd: "/w".into(),
            model: None,
            agent: None,
            locator: "/tmp/g".into(),
            updated_at: None,
            last_activity_at: Some(1),
            idle_ms: Some(1000),
            state: crate::live::LiveState::Working,
            transcript_bytes: 1,
            context_percent: Some(12.6),
            context_window: None,
            prompt_tokens: None,
            turn: 0,
            last_entry: None,
        };
        let snapshot = LiveSnapshot::new(0, 1, true, 1000, vec![live.clone()], vec!["note".into()]);
        let text = snapshot_text(&snapshot);
        assert!(text.contains("live sessions 1  (1 working)"));
        assert!(text.contains("ctx 13%"));
        assert!(text.contains("note: note"));
        let empty = LiveSnapshot::new(0, 1, true, 1000, vec![], vec![]);
        assert!(snapshot_text(&empty).contains("no active sessions"));
        let mut old = live.clone();
        old.last_activity_at = None;
        old.idle_ms = None;
        old.context_percent = None;
        old.title = "x".repeat(50);
        let old = LiveSnapshot::new(0, 1, true, 1000, vec![old], vec![]);
        let text = snapshot_text(&old);
        assert!(text.contains("…"));
        assert!(text.contains("ctx -"));
        assert!(text.contains(" -"));

        assert_eq!(
            locator_path(&crate::models::SessionRef {
                locator: "/a/b.sqlite#id".into(),
                ..crate::models::SessionRef {
                    id: "x".into(),
                    session_id: "x".into(),
                    source: crate::models::AgentSource::QoderIde,
                    title: "x".into(),
                    cwd: String::new(),
                    model: None,
                    agent: None,
                    created_at: None,
                    updated_at: None,
                    locator: String::new(),
                    transcript_bytes: 0,
                    is_subagent: false,
                    is_temporary: false,
                    context_percent: None,
                    fingerprint: String::new(),
                }
            }),
            PathBuf::from("/a/b.sqlite")
        );
        for name in [
            "a.jsonl",
            "a.json",
            "a.db",
            "a.db-wal",
            "a.db-shm",
            "a.zst",
            "a.zstd",
            "main.sqlite",
            "main.sqlite-wal",
            "main.sqlite-shm",
        ] {
            assert!(
                session_candidate_path(Path::new(&format!("/x/sessions/{name}"))),
                "{name}"
            );
        }
        assert!(session_candidate_path(Path::new(
            "/x/ai-code-tracking/x.db"
        )));
        assert!(!session_candidate_path(Path::new("/x/other/a.jsonl")));
        assert!(!session_candidate_path(Path::new("/x/sessions/")));
        let roots = LibraryRoots::under(Path::new("/h"));
        assert_eq!(watch_roots(&roots).len(), 11);
    }

    #[test]
    fn watcher_starts_and_reports_missing_roots() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".grok/sessions")).unwrap();
        let mut opts = options(root, false);
        // Duplicate root paths are watched once.
        opts.roots.kiro = opts.roots.grok.clone();
        let runner = Runner::new(&opts);
        assert!(!runner
            .runtime_notes
            .iter()
            .any(|note| note.contains("no session directory")));

        let none = tempfile::tempdir().unwrap();
        let quiet = Runner::new(&options(none.path(), false));
        assert!(quiet
            .runtime_notes
            .iter()
            .any(|note| note.contains("no session directory could be watched")));
    }

    #[test]
    fn drain_events_marks_files_stems_folders_and_new_candidates() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = write_pi_file(root, "p1");
        let folder = write_grok_folder(root, "g1");
        let opts = options(root, true);
        let mut runner = Runner::new(&opts);
        let (sender, receiver) = mpsc::channel();
        runner.events = receiver;
        let now = Instant::now();

        sender.send(file.clone()).unwrap();
        sender.send(file.with_extension("json")).unwrap();
        sender.send(folder.join("chat_history.jsonl")).unwrap();
        sender.send(folder.join("nested/other.txt")).unwrap();
        sender
            .send(root.join(".claude/projects/new/s2.jsonl"))
            .unwrap();
        runner.drain_events(now);
        assert!(runner.dirty.contains_key("pi:p1"));
        assert!(runner.dirty.contains_key("grok:g1"));
        let first_rescan = runner
            .rescan_at
            .expect("unknown transcript schedules rescan");
        assert_eq!(first_rescan, now + UNKNOWN_RESCAN);

        runner.drain_events(now + Duration::from_secs(5));
        assert_eq!(runner.rescan_at, Some(first_rescan));
        sender
            .send(root.join(".claude/projects/new/s3.jsonl"))
            .unwrap();
        runner.drain_events(now + Duration::from_secs(10));
        assert_eq!(
            runner.rescan_at,
            Some(first_rescan),
            "the earlier rescan stays scheduled"
        );
        sender.send(root.join(".grok/settings.json")).unwrap();
        runner.drain_events(now + Duration::from_secs(12));
        assert_eq!(runner.rescan_at, Some(first_rescan));
    }

    #[test]
    fn flush_dirty_reads_at_most_eight_per_tick() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for index in 0..10 {
            write_pi_file(root, &format!("p{index}"));
        }
        let opts = options(root, true);
        let mut runner = Runner::new(&opts);
        let now = Instant::now();
        let old = now - DEBOUNCE - Duration::from_secs(1);
        for entry in runner.index.values_mut() {
            entry.live = None;
        }
        runner.dirty.clear();
        for index in 0..10 {
            runner.dirty.insert(format!("pi:p{index}"), old);
        }
        runner.flush_dirty(now, opts.now.timestamp_millis());
        assert_eq!(
            runner.dirty.len(),
            2,
            "eight read, two left for the next tick"
        );
        assert_eq!(
            runner
                .index
                .values()
                .filter(|entry| entry.live.is_some())
                .count(),
            8
        );
    }

    struct Failing(ErrorKind);
    impl Write for Failing {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::new(self.0, "fail"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn watch_write_errors_break_pipe_is_ok_other_is_five() {
        let dir = tempfile::tempdir().unwrap();
        let opts = options(dir.path(), true);
        assert_eq!(run_watch(&opts, &mut Failing(ErrorKind::BrokenPipe)), 0);
        assert_eq!(run_watch(&opts, &mut Failing(ErrorKind::Other)), 5);
    }
}
