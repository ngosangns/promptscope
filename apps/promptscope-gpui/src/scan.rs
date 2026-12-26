//! The library, as `promptscope-core` finds it: the same scanner and the same
//! measurements the CLI uses, in the shapes the window draws.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use promptscope_core::{LibraryRoots, LibraryScanner, NamedBytes, SessionAnalyzer, SessionRef};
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
    /// What the core needs to measure each session, parallel to `sessions`.
    pub references: Vec<SessionRef>,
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
        references,
    }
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

/// What a session's requests carry. None when its log cannot be measured: a
/// parser that panics must not take the window with it.
pub fn measure(reference: &SessionRef) -> Option<Digest> {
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
        let digest = measure(&library.references[0]).unwrap();
        assert_eq!(
            digest.standing,
            [Slice {
                kind: "other".into(),
                bytes: 8
            }]
        );
        let _ = fs::remove_dir_all(home);
    }
}
