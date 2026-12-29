//! The library, as `promptscope-core` finds it: the same scanner and the same
//! measurements the CLI uses, in the shapes the window draws.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use ns_ui::{Machine, RemoteTool, ToolResult};
use promptscope_core::{LibraryRoots, LibraryScanner, NamedBytes, SessionAnalyzer, SessionRef};
use serde_json::Value;
use unicode_normalization::UnicodeNormalization as _;

#[derive(Clone)]
pub struct Session {
    pub id: String,
    pub source: String,
    pub title: String,
    pub cwd: String,
    pub model: String,
    pub agent: String,
    pub locator: String,
    pub updated: f64,
    pub bytes: u64,
    pub noise: bool,
    pub fingerprint: String,
    /// The lowercased searchable fields, so a query does not lowercase them.
    pub search_key: String,
}

impl Session {
    /// Lowercase the fields a search covers into one reusable key.
    pub fn build_search_key(&self) -> String {
        let mut key = String::with_capacity(
            self.title.len() + self.cwd.len() + self.id.len() + self.model.len() + self.agent.len(),
        );
        for field in [&self.title, &self.cwd, &self.id, &self.model, &self.agent] {
            key.push_str(&fold(field));
            key.push('\0');
        }
        key
    }
}

/// How a search compares text: lower case, one spelling per accented letter.
/// macOS paths and some agents store Vietnamese decomposed; typing composes it.
pub fn fold(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).nfc().collect()
}

/// Fills `search_key` once for every session, after a scan or a load.
pub fn prepare_search_keys(sessions: &mut [Session]) {
    for session in sessions {
        session.search_key = session.build_search_key();
    }
}

pub struct Library {
    pub sessions: Vec<Session>,
    pub skipped: u32,
    pub notes: Vec<String>,
    /// What it takes to measure each session, parallel to `sessions`.
    pub references: Vec<Reference>,
}

/// Where a session is measured.
pub enum Reference {
    /// Here, by the core.
    Local(SessionRef),
    /// There, by the `promptscope` of that machine.
    Remote(Machine, Session),
}

impl Reference {
    pub fn id(&self) -> &str {
        match self {
            Self::Local(reference) => &reference.id,
            Self::Remote(_, session) => &session.id,
        }
    }

    pub fn is_noise(&self) -> bool {
        match self {
            Self::Local(reference) => reference.is_noise(),
            Self::Remote(_, session) => session.noise,
        }
    }
}

/// The oldest `promptscope` whose output this window was tested with over SSH.
pub const REMOTE: RemoteTool = RemoteTool {
    tool: "promptscope",
    least: "0.5.1",
    text: |text| text,
};

/// Runs `promptscope` on the machine the window shows.
pub fn promptscope(machine: Option<&Machine>, args: &[&str]) -> ToolResult {
    let args: Vec<String> = args.iter().map(ToString::to_string).collect();
    ns_ui::run_tool_on(machine, REMOTE.tool, &args)
}

#[derive(Clone, PartialEq, Debug)]
pub struct Named {
    pub name: String,
    pub bytes: i64,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Slice {
    pub kind: String,
    pub bytes: i64,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Digest {
    pub skills: Vec<Named>,
    pub mcp: Vec<Named>,
    pub standing: Vec<Slice>,
    pub context_percent: Option<f64>,
}

/// Every session on disk, newest first.
pub fn scan(home: &Path) -> Library {
    let found = LibraryScanner::scan(&LibraryRoots::under(home));
    let mut references = found.sessions;
    references.sort_by_key(|reference| std::cmp::Reverse(reference.updated_at));
    Library {
        sessions: references.iter().map(session).collect(),
        skipped: found.skipped_empty_cli.max(0) as u32,
        notes: found.notes,
        references: references.into_iter().map(Reference::Local).collect(),
    }
}

/// Every session on `machine`, newest first, as its own `promptscope` lists them.
pub fn scan_remote(machine: &Machine) -> Result<Library, String> {
    let listed = promptscope(
        Some(machine),
        &[
            "sessions",
            "list",
            "--json",
            "--include-subagents",
            "--include-temporary",
        ],
    );
    if !listed.ok {
        return Err(listed.text());
    }
    let sessions = listed_sessions(&listed.stdout)
        .ok_or_else(|| format!("{machine} sent a session list this window cannot read."))?;
    Ok(Library {
        references: sessions
            .iter()
            .map(|session| Reference::Remote(machine.clone(), session.clone()))
            .collect(),
        sessions,
        skipped: 0,
        notes: Vec::new(),
    })
}

fn listed_sessions(raw: &str) -> Option<Vec<Session>> {
    let value: Value = serde_json::from_str(raw).ok()?;
    let mut sessions: Vec<Session> = value
        .get("sessions")?
        .as_array()?
        .iter()
        .filter_map(listed_session)
        .collect();
    sessions.sort_by(|a, b| b.updated.total_cmp(&a.updated));
    Some(sessions)
}

fn listed_session(row: &Value) -> Option<Session> {
    let text = |key: &str| row.get(key).and_then(Value::as_str).unwrap_or("");
    let is = |key: &str| row.get(key).and_then(Value::as_bool).unwrap_or(false);
    let bytes = row
        .get("transcriptBytes")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let (id, source, locator) = (text("id"), text("source"), text("locator"));
    // These become arguments of a command: an option is not a session.
    if [id, source, locator]
        .iter()
        .any(|word| word.is_empty() || word.starts_with('-'))
    {
        return None;
    }
    Some(Session {
        id: id.into(),
        source: source.into(),
        title: text("title").into(),
        cwd: text("cwd").into(),
        model: text("model").into(),
        agent: text("agent").into(),
        locator: locator.into(),
        updated: text("updatedAt")
            .parse::<jiff::Timestamp>()
            .map_or(0.0, |at| at.as_millisecond() as f64 / 1_000.0),
        bytes,
        noise: is("isSubagent") || is("isTemporary"),
        fingerprint: format!("{} {bytes}", text("updatedAt")),
        search_key: String::new(),
    })
}

fn session(reference: &SessionRef) -> Session {
    Session {
        id: reference.id.clone(),
        source: reference.source.raw().into(),
        title: reference.title.clone(),
        cwd: reference.cwd.clone(),
        model: reference.model.clone().unwrap_or_default(),
        agent: reference.agent.clone().unwrap_or_default(),
        locator: reference.locator.clone(),
        updated: reference
            .updated_at
            .map_or(0.0, |at| at.timestamp_millis() as f64 / 1_000.0),
        bytes: reference.transcript_bytes.max(0) as u64,
        noise: reference.is_noise(),
        fingerprint: reference.fingerprint.clone(),
        search_key: String::new(),
    }
}

/// What a session's requests carry. `Ok(None)` when its log cannot be measured,
/// `Err` when its machine cannot be reached, so the rest is not worth trying.
pub fn measure(reference: &Reference) -> Result<Option<Digest>, String> {
    match reference {
        Reference::Local(reference) => Ok(measure_here(reference)),
        Reference::Remote(machine, session) => {
            let report = promptscope(
                Some(machine),
                &[
                    "report",
                    &session.source,
                    &session.locator,
                    "--json",
                    "--section",
                    "standing,skills,mcp",
                ],
            );
            // ssh itself ends with 255, a run that never started with -1.
            if matches!(report.code, -1 | 255) {
                return Err(report.text());
            }
            Ok(report.ok.then(|| digest_from(&report.stdout)).flatten())
        }
    }
}

/// The same figures as `SessionReport::digest`, from the report's JSON. The
/// context share is not one of the report's sections; the session page reads it
/// from the full report.
fn digest_from(raw: &str) -> Option<Digest> {
    let value: Value = serde_json::from_str(raw).ok()?;
    let rows = |key: &str| value.get(key)?.as_array();
    let bytes = |row: &Value, key: &str| row.get(key).and_then(Value::as_i64).unwrap_or(0);
    let named = |row: &Value| {
        Some(Named {
            name: row.get("name")?.as_str()?.into(),
            bytes: bytes(row, "catalogBytes"),
        })
    };
    Some(Digest {
        skills: rows("skills")?.iter().filter_map(named).collect(),
        mcp: rows("mcp")?.iter().filter_map(named).collect(),
        standing: rows("standing")?
            .iter()
            .filter_map(|row| {
                Some(Slice {
                    kind: row.get("kind")?.as_str()?.into(),
                    bytes: bytes(row, "bytes"),
                })
            })
            .filter(|slice| slice.bytes > 0)
            .collect(),
        context_percent: None,
    })
}

/// A parser that panics must not take the window with it.
fn measure_here(reference: &SessionRef) -> Option<Digest> {
    let digest = catch_unwind(AssertUnwindSafe(|| SessionAnalyzer::digest(reference))).ok()?;
    Some(Digest {
        skills: digest.skills.into_iter().map(named).collect(),
        mcp: digest.mcp.into_iter().map(named).collect(),
        standing: digest
            .standing
            .into_iter()
            .map(|slice| Slice {
                kind: slice.kind.raw().into(),
                bytes: slice.bytes,
            })
            .collect(),
        context_percent: digest.context_percent,
    })
}

fn named(item: NamedBytes) -> Named {
    Named {
        name: item.name,
        bytes: item.bytes,
    }
}

pub fn is_temporary(cwd: &str) -> bool {
    promptscope_core::text::Paths::is_temporary(cwd)
}

pub fn short_cwd(cwd: &str) -> String {
    if cwd.is_empty() {
        "(no workspace)".into()
    } else {
        ns_ui::path_name(cwd)
    }
}

/// The standing prompt labels, `Other` last. `slice_label` and
/// `standing_slot` read the same table, so aggregation can index totals by
/// slot instead of hashing label strings.
pub const STANDING_LABELS: [&str; 11] = [
    "System prompt",
    "Skill",
    "MCP",
    "Rules & user info",
    "Tool definitions",
    "User",
    "Assistant",
    "Tool results",
    "Saved reasoning",
    "Steering",
    "Other",
];

/// The `STANDING_LABELS` slot a standing slice kind sums into; unknown kinds
/// land in `Other`, exactly like `slice_label`.
pub fn standing_slot(kind: &str) -> usize {
    match kind {
        "system" => 0,
        "skills" => 1,
        "mcp" => 2,
        "rules" => 3,
        "toolDefs" => 4,
        "user" => 5,
        "assistant" => 6,
        "toolResult" => 7,
        "reasoning" => 8,
        "steering" => 9,
        _ => 10,
    }
}

pub fn slice_label(kind: &str) -> &'static str {
    STANDING_LABELS[standing_slot(kind)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    #[test]
    fn temporary_paths() {
        assert!(is_temporary("/tmp/job"));
        assert!(is_temporary("/private/var/folders/ab"));
        assert!(!is_temporary("/Users/me/project"));
    }

    fn home(name: &str, rel: &str, bytes: &[u8]) -> PathBuf {
        let home =
            std::env::temp_dir().join(format!("promptscope-scan-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let path = home.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
        home
    }

    #[test]
    fn a_plain_dsh_log_is_listed() {
        let log = concat!(
            r#"{"type":"session","version":4,"id":"d1","cwd":"/work/app"}"#,
            "\n",
            r#"{"type":"user/message","data":{"source":{"kind":"user"},"content":"explain"}}"#,
            "\n",
            r#"{"type":"turn/start","data":{}}"#,
            "\n",
        );
        let home = home(
            "dsh",
            ".dsh/sessions/--w--/d1/session.v4.jsonl",
            log.as_bytes(),
        );
        let library = scan(&home);
        assert_eq!(library.skipped, 0);
        assert_eq!(library.sessions.len(), 1);
        assert_eq!(library.sessions[0].title, "explain");
        let _ = fs::remove_dir_all(home);
    }

    #[test]
    fn a_bad_byte_does_not_end_the_header_read() {
        let mut log = b"{\"type\":\"progress\",\"text\":\"\xff\"}\n".to_vec();
        log.extend_from_slice(
            br#"{"type":"user","sessionId":"c1","cwd":"/work/app","message":{"content":"still here"}}"#,
        );
        let home = home("bad-byte", ".claude/projects/-work-app/c1.jsonl", &log);
        let library = scan(&home);
        assert_eq!(library.sessions[0].title, "still here");
        assert_eq!(library.sessions[0].cwd, "/work/app");
        let _ = fs::remove_dir_all(home);
    }

    #[test]
    fn a_qoder_session_is_listed_and_measured() {
        let log = concat!(
            r#"{"type":"user","sessionId":"q1","cwd":"/work/app","message":{"content":"tidy up"}}"#,
            "\n",
            r#"{"type":"user","sessionId":"q1","isMeta":true,"message":{"content":"injected"}}"#,
            "\n",
        );
        let home = home(
            "qoder",
            ".qoder/projects/-work-app/q1.jsonl",
            log.as_bytes(),
        );
        let library = scan(&home);
        assert_eq!(library.sessions[0].id, "qoder-cli:q1");
        let digest = measure(&library.references[0]).unwrap().unwrap();
        assert_eq!(
            digest.standing,
            [Slice {
                kind: "other".into(),
                bytes: 8
            }]
        );
        let _ = fs::remove_dir_all(home);
    }

    #[test]
    fn another_machine_gives_the_same_figures_as_this_one() {
        let log = concat!(
            r#"{"type":"user","sessionId":"q2","cwd":"/work/app","message":{"content":"tidy up"}}"#,
            "\n",
            r#"{"type":"user","sessionId":"q2","isMeta":true,"message":{"content":"injected"}}"#,
            "\n",
        );
        let home = home(
            "there",
            ".qoder/projects/-work-app/q2.jsonl",
            log.as_bytes(),
        );
        let library = scan(&home);
        let Reference::Local(reference) = &library.references[0] else {
            panic!("scanned here");
        };
        let report = SessionAnalyzer::report(reference);
        let raw = promptscope_core::report_json::ReportJSON::payload(&report).to_string();
        assert_eq!(digest_from(&raw), measure_here(reference));
        assert_eq!(digest_from("not json"), None);
        let _ = fs::remove_dir_all(home);
    }

    #[test]
    fn a_session_list_from_another_machine_is_checked() {
        let row = |id: &str, at: &str, noise: bool| {
            serde_json::json!({
                "id": id, "source": "codex", "locator": "/h/a.jsonl", "title": "t",
                "cwd": "/w", "model": null, "agent": null, "updatedAt": at,
                "transcriptBytes": 12, "isSubagent": noise, "isTemporary": false,
            })
        };
        let raw = serde_json::json!({ "sessions": [
            row("codex:old", "2026-01-01T00:00:00Z", true),
            row("codex:new", "2026-01-02T00:00:00.500Z", false),
            row("--force", "2026-01-03T00:00:00Z", false),
            { "id": "codex:no-path" },
        ]});
        let sessions = listed_sessions(&raw.to_string()).unwrap();
        let ids: Vec<&str> = sessions.iter().map(|session| session.id.as_str()).collect();
        assert_eq!(ids, ["codex:new", "codex:old"]);
        assert_eq!(sessions[0].updated, 1_767_312_000.5);
        assert!(sessions[1].noise && !sessions[0].noise);
        assert!(listed_sessions("{}").is_none());
    }
}
