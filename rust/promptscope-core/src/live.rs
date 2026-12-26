use crate::models::{SessionReport, TrajectoryEntry};
use crate::text::utc_string;
use serde_json::{json, Value};

/// A session older than this is no longer part of the live snapshot.
pub const ACTIVE_WINDOW_MS: i64 = 30 * 60 * 1000;
/// No event for this long is idle. The tray hides idle rows.
pub const IDLE_AFTER_MS: i64 = 15 * 60 * 1000;
/// An unfinished turn for this long is stalled.
pub const STALL_AFTER_MS: i64 = 5 * 60 * 1000;
/// Activity within this window is always "working".
pub const RECENT_MS: i64 = 15 * 1000;
/// A session with no events this young is still starting.
pub const STARTING_MS: i64 = 60 * 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LiveState {
    Unknown,
    Starting,
    Waiting,
    Working,
    Idle,
    Stalled,
    Error,
}

impl LiveState {
    pub fn raw(self) -> &'static str {
        match self {
            LiveState::Unknown => "unknown",
            LiveState::Starting => "starting",
            LiveState::Waiting => "waiting",
            LiveState::Working => "working",
            LiveState::Idle => "idle",
            LiveState::Stalled => "stalled",
            LiveState::Error => "error",
        }
    }

    /// Menu and panel order. Lower is more urgent.
    pub fn rank(self) -> u8 {
        match self {
            LiveState::Error => 0,
            LiveState::Stalled => 1,
            LiveState::Working => 2,
            LiveState::Starting => 3,
            LiveState::Waiting => 4,
            LiveState::Idle => 5,
            LiveState::Unknown => 6,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveEntry {
    pub turn: i64,
    pub kind: String,
    pub label: String,
    pub at: Option<i64>,
    pub duration_ms: Option<i64>,
    pub failed: bool,
    pub tokens: Option<i64>,
}

impl LiveEntry {
    pub fn from_trajectory(entry: &TrajectoryEntry) -> Self {
        LiveEntry {
            turn: entry.turn,
            kind: entry.kind.clone(),
            // Message previews are user text; the snapshot stays metadata-only.
            label: match entry.kind.as_str() {
                "user" | "assistant" | "reasoning" => String::new(),
                _ => entry.label.clone(),
            },
            at: entry.at,
            duration_ms: entry.duration_ms,
            failed: entry.failed,
            tokens: entry.tokens,
        }
    }

    pub fn to_value(&self) -> Value {
        json!({
            "at": self.at,
            "durationMs": self.duration_ms,
            "failed": self.failed,
            "kind": self.kind,
            "label": self.label,
            "tokens": self.tokens,
            "turn": self.turn,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LiveSession {
    pub id: String,
    pub source: String,
    pub title: String,
    pub cwd: String,
    pub model: Option<String>,
    pub agent: Option<String>,
    pub locator: String,
    pub updated_at: Option<chrono::DateTime<chrono::Utc>>,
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
    /// `now_ms` is the watcher clock. Only provider-recorded clocks count: file
    /// mtimes would make fixture sessions look active in every test.
    pub fn from_report(report: &SessionReport, now_ms: i64) -> Self {
        let reference = &report.reference;
        let last_entry = report.trajectory.last().map(LiveEntry::from_trajectory);
        let updated_ms = reference.updated_at.map(|date| date.timestamp_millis());
        let last_activity_at = [last_entry.as_ref().and_then(|entry| entry.at), updated_ms]
            .into_iter()
            .flatten()
            .max()
            .map(|at| at.min(now_ms));
        let idle_ms = last_activity_at.map(|at| (now_ms - at).max(0));
        LiveSession {
            id: reference.id.clone(),
            source: reference.source.raw().to_string(),
            title: reference.title.clone(),
            cwd: reference.cwd.clone(),
            model: reference.model.clone(),
            agent: reference.agent.clone(),
            locator: reference.locator.clone(),
            updated_at: reference.updated_at,
            last_activity_at,
            idle_ms,
            state: state_of(last_entry.as_ref(), idle_ms),
            transcript_bytes: reference.transcript_bytes,
            context_percent: report.context_percent,
            context_window: report.context_window,
            prompt_tokens: report.prompt_tokens,
            turn: last_entry.as_ref().map(|entry| entry.turn).unwrap_or(0),
            last_entry,
        }
    }

    /// The same session at a later moment: a log nobody writes to still ages.
    pub fn at(&self, now_ms: i64) -> Self {
        let idle_ms = self.last_activity_at.map(|at| (now_ms - at).max(0));
        LiveSession {
            idle_ms,
            state: state_of(self.last_entry.as_ref(), idle_ms),
            ..self.clone()
        }
    }

    pub fn to_value(&self) -> Value {
        json!({
            "agent": self.agent,
            "contextPercent": self.context_percent,
            "contextWindow": self.context_window,
            "cwd": self.cwd,
            "id": self.id,
            "idleMs": self.idle_ms,
            "lastActivityAt": self.last_activity_at,
            "lastEntry": self.last_entry.as_ref().map(LiveEntry::to_value),
            "locator": self.locator,
            "model": self.model,
            "promptTokens": self.prompt_tokens,
            "source": self.source,
            "state": self.state.raw(),
            "title": self.title,
            "transcriptBytes": self.transcript_bytes,
            "turn": self.turn,
            "updatedAt": self.updated_at.map(utc_string),
        })
    }

    pub fn is_idle(&self) -> bool {
        self.state == LiveState::Idle
    }
}

/// The snapshot order: urgent first, then least idle, then id.
pub fn sort_sessions(sessions: &mut [LiveSession]) {
    sessions.sort_by(|left, right| {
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
}

pub fn state_of(last: Option<&LiveEntry>, idle_ms: Option<i64>) -> LiveState {
    let Some(last) = last else {
        return match idle_ms {
            Some(idle) if idle >= IDLE_AFTER_MS => LiveState::Idle,
            Some(idle) if idle <= STARTING_MS => LiveState::Starting,
            Some(_) => LiveState::Waiting,
            None => LiveState::Unknown,
        };
    };
    if last.failed || last.kind == "error" {
        return LiveState::Error;
    }
    let idle = idle_ms.unwrap_or(i64::MAX);
    let open_tail = match last.kind.as_str() {
        "tool" => last.duration_ms.is_none(),
        "user" | "reasoning" | "subagent" | "compaction" | "retry" => true,
        _ => false,
    };
    if idle >= STALL_AFTER_MS && open_tail {
        return LiveState::Stalled;
    }
    if idle >= IDLE_AFTER_MS {
        return LiveState::Idle;
    }
    if idle <= RECENT_MS || open_tail {
        return LiveState::Working;
    }
    LiveState::Waiting
}

#[derive(Clone, Debug, PartialEq)]
pub struct LiveSnapshot {
    pub sequence: u64,
    pub at: i64,
    pub initial: bool,
    pub active_window_ms: i64,
    pub sessions: Vec<LiveSession>,
    pub notes: Vec<String>,
}

impl LiveSnapshot {
    pub fn new(
        sequence: u64,
        at: i64,
        initial: bool,
        active_window_ms: i64,
        mut sessions: Vec<LiveSession>,
        notes: Vec<String>,
    ) -> Self {
        sort_sessions(&mut sessions);
        LiveSnapshot {
            sequence,
            at,
            initial,
            active_window_ms,
            sessions,
            notes,
        }
    }

    pub fn to_value(&self) -> Value {
        json!({
            "type": "snapshot",
            "schemaVersion": 1,
            "sequence": self.sequence,
            "at": self.at,
            "initial": self.initial,
            "activeWindowMs": self.active_window_ms,
            "idleAfterMs": IDLE_AFTER_MS,
            "stallAfterMs": STALL_AFTER_MS,
            "sessions": self.sessions.iter().map(LiveSession::to_value).collect::<Vec<_>>(),
            "notes": self.notes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(kind: &str, at: Option<i64>, duration_ms: Option<i64>, failed: bool) -> LiveEntry {
        LiveEntry {
            turn: 1,
            kind: kind.into(),
            label: String::new(),
            at,
            duration_ms,
            failed,
            tokens: None,
        }
    }

    #[test]
    fn a_failed_tail_is_an_error_at_any_age() {
        for idle in [
            0,
            RECENT_MS,
            STALL_AFTER_MS,
            IDLE_AFTER_MS,
            ACTIVE_WINDOW_MS,
        ] {
            let tail = entry("assistant", Some(0), Some(1), true);
            assert_eq!(state_of(Some(&tail), Some(idle)), LiveState::Error);
        }
        let tail = entry("error", Some(0), None, false);
        assert_eq!(state_of(Some(&tail), Some(0)), LiveState::Error);
    }

    #[test]
    fn an_open_turn_stalls_after_five_minutes() {
        let tail = entry("tool", Some(0), None, false);
        assert_eq!(state_of(Some(&tail), Some(RECENT_MS)), LiveState::Working);
        assert_eq!(
            state_of(Some(&tail), Some(STALL_AFTER_MS - 1)),
            LiveState::Working
        );
        assert_eq!(
            state_of(Some(&tail), Some(STALL_AFTER_MS)),
            LiveState::Stalled
        );
        assert_eq!(
            state_of(Some(&tail), Some(IDLE_AFTER_MS)),
            LiveState::Stalled
        );
    }

    #[test]
    fn a_closed_turn_is_not_working_forever() {
        let tail = entry("tool", Some(0), Some(250), false);
        assert_eq!(state_of(Some(&tail), Some(RECENT_MS)), LiveState::Working);
        assert_eq!(
            state_of(Some(&tail), Some(STALL_AFTER_MS)),
            LiveState::Waiting
        );
        assert_eq!(state_of(Some(&tail), Some(IDLE_AFTER_MS)), LiveState::Idle);
    }

    #[test]
    fn an_assistant_tail_waits_then_goes_idle() {
        let tail = entry("assistant", Some(0), Some(100), false);
        assert_eq!(state_of(Some(&tail), Some(RECENT_MS)), LiveState::Working);
        assert_eq!(
            state_of(Some(&tail), Some(RECENT_MS + 1)),
            LiveState::Waiting
        );
        assert_eq!(state_of(Some(&tail), Some(IDLE_AFTER_MS)), LiveState::Idle);
    }

    #[test]
    fn an_empty_session_starts_then_waits_then_goes_idle() {
        assert_eq!(state_of(None, Some(0)), LiveState::Starting);
        assert_eq!(state_of(None, Some(STARTING_MS)), LiveState::Starting);
        assert_eq!(state_of(None, Some(STARTING_MS + 1)), LiveState::Waiting);
        assert_eq!(state_of(None, Some(IDLE_AFTER_MS)), LiveState::Idle);
        assert_eq!(state_of(None, None), LiveState::Unknown);
    }

    #[test]
    fn message_previews_stay_out_of_the_snapshot() {
        use crate::models::TrajectoryEntry;
        for kind in ["user", "assistant", "reasoning"] {
            let live = LiveEntry::from_trajectory(&TrajectoryEntry::new(0, Some(0), 1, kind, "zz"));
            assert!(live.label.is_empty(), "{kind}");
        }
        let tool = LiveEntry::from_trajectory(&TrajectoryEntry::new(0, Some(0), 1, "tool", "Read"));
        assert_eq!(tool.label, "Read");
    }

    #[test]
    fn snapshot_order_is_urgent_first() {
        let mut sessions = vec![
            session("a", LiveState::Waiting, 10),
            session("b", LiveState::Error, 500),
            session("c", LiveState::Working, 20),
            session("d", LiveState::Stalled, 30),
        ];
        sort_sessions(&mut sessions);
        let ids: Vec<&str> = sessions.iter().map(|session| session.id.as_str()).collect();
        assert_eq!(ids, vec!["b", "d", "c", "a"]);
    }

    fn session(id: &str, state: LiveState, idle_ms: i64) -> LiveSession {
        LiveSession {
            id: id.into(),
            source: "grok".into(),
            title: id.into(),
            cwd: "/work".into(),
            model: None,
            agent: None,
            locator: "/tmp/x".into(),
            updated_at: None,
            last_activity_at: Some(1_000),
            idle_ms: Some(idle_ms),
            state,
            transcript_bytes: 0,
            context_percent: None,
            context_window: None,
            prompt_tokens: None,
            turn: 0,
            last_entry: None,
        }
    }

    #[test]
    fn snapshot_value_has_the_schema_keys() {
        let snapshot = LiveSnapshot::new(
            7,
            2_000,
            true,
            ACTIVE_WINDOW_MS,
            vec![session("a", LiveState::Working, 10)],
            vec!["note".into()],
        );
        let value = snapshot.to_value();
        assert_eq!(value["type"], "snapshot");
        assert_eq!(value["schemaVersion"], 1);
        assert_eq!(value["sequence"], 7);
        assert_eq!(value["activeWindowMs"], ACTIVE_WINDOW_MS);
        assert_eq!(value["sessions"][0]["state"], "working");
        assert_eq!(value["notes"][0], "note");
    }
}
