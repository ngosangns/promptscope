#![allow(dead_code)]

pub mod schema;

use promptscope_core::{AgentSource, LibraryRoots, PromptscopeEnvironment, SessionRef};
use serde_json::Value;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// Minimal Qoder IDE schema used by the scanner and analyzer.
pub const QODER_TABLES: &[&str] = &[
    "create table if not exists chat_sessions (
        session_id text primary key,
        title text,
        cwd text,
        model text,
        session_kind text,
        origin_session_id text,
        created_at integer,
        updated_at integer,
        archived integer default 0,
        deleted_at integer
    )",
    "create table if not exists chat_session_messages (
        session_id text,
        sequence integer,
        payload_json text,
        payload_bytes integer,
        role text,
        is_compaction_boundary integer default 0,
        turn_started_at integer,
        created_at integer,
        status text default 'completed'
    )",
    "create table if not exists chat_session_context_usage (
        session_id text,
        updated_at integer,
        snapshot_json text
    )",
    "create table if not exists chat_model_preferences (
        model_key text primary key,
        visible integer default 1,
        context_window integer,
        reasoning_effort text,
        updated_at integer
    )",
];

/// Every fixture lives under this temp directory. No test reads a real home.
pub struct Lab {
    pub dir: TempDir,
}

impl Lab {
    pub fn new() -> Lab {
        Lab {
            dir: TempDir::new().expect("temp dir"),
        }
    }

    pub fn path(&self, relative: &str) -> PathBuf {
        self.dir.path().join(relative)
    }

    pub fn write(&self, relative: &str, text: &str) -> PathBuf {
        let path = self.path(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create fixture parent");
        }
        std::fs::write(&path, text).expect("write fixture");
        path
    }

    pub fn write_json(&self, relative: &str, value: &Value) -> PathBuf {
        self.write(relative, &serde_json::to_string(value).expect("json"))
    }

    pub fn write_lines(&self, relative: &str, rows: &[Value]) -> PathBuf {
        let text = rows
            .iter()
            .map(|row| serde_json::to_string(row).expect("json"))
            .collect::<Vec<_>>()
            .join("\n");
        self.write(relative, &text)
    }

    pub fn sqlite(&self, relative: &str, schema: &[&str]) -> PathBuf {
        let path = self.path(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create sqlite parent");
        }
        let connection = rusqlite::Connection::open(&path).expect("open sqlite fixture");
        for statement in schema {
            connection.execute_batch(statement).expect("sqlite schema");
        }
        path
    }

    pub fn env(&self) -> PromptscopeEnvironment {
        let roots = self.roots();
        for relative in [
            "grok/sessions",
            "kiro/sessions",
            "omp/agent/sessions",
            "pi/agent/sessions",
            "devin/cli/transcripts",
            "dsh/sessions",
            "claude/projects",
            "codex/sessions",
            "cursor/projects",
            "qoder/projects",
            "qoder-ide",
        ] {
            std::fs::create_dir_all(self.path(relative)).expect("create root");
        }
        self.sqlite("qoder-ide/main.sqlite", QODER_TABLES);
        PromptscopeEnvironment::new(roots, self.path("skill"))
    }

    pub fn roots(&self) -> LibraryRoots {
        LibraryRoots {
            grok: self.path("grok"),
            kiro: self.path("kiro"),
            omp: self.path("omp"),
            pi: self.path("pi"),
            devin: self.path("devin"),
            dsh: self.path("dsh"),
            claude: self.path("claude"),
            codex: self.path("codex"),
            cursor: self.path("cursor"),
            qoder: self.path("qoder"),
            qoder_ide: self.path("qoder-ide"),
        }
    }

    pub fn reference(&self, source: AgentSource, relative: &str) -> SessionRef {
        let locator = self.path(relative);
        SessionRef {
            id: format!("{}:t", source.raw()),
            source,
            session_id: "t".into(),
            title: "t".into(),
            cwd: "/tmp/x".into(),
            model: None,
            agent: None,
            created_at: None,
            updated_at: None,
            locator: locator.to_string_lossy().into_owned(),
            transcript_bytes: 1,
            is_subagent: false,
            is_temporary: false,
            context_percent: None,
            fingerprint: "x".into(),
        }
    }
}

pub fn kinds(report: &promptscope_core::SessionReport) -> Vec<String> {
    report
        .trajectory
        .iter()
        .map(|entry| entry.kind.clone())
        .collect()
}

pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root")
}

pub fn schemas_dir() -> PathBuf {
    repo_root().join("schemas/v1")
}

pub fn standing_bytes(
    report: &promptscope_core::SessionReport,
    kind: promptscope_core::SliceKind,
) -> i64 {
    report
        .standing
        .iter()
        .find(|slice| slice.kind == kind)
        .map(|slice| slice.bytes)
        .unwrap_or(0)
}
