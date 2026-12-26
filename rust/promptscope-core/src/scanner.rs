use crate::analyzers::claude::ClaudeAnalyzer;
use crate::analyzers::codex::{CodexAnalyzer, CodexLog};
use crate::analyzers::cursor::{summaries, CursorAnalyzer};
use crate::analyzers::devin::DevinAnalyzer;
use crate::analyzers::dsh::{DshAnalyzer, DshLog};
use crate::analyzers::grok::GrokAnalyzer;
use crate::analyzers::kiro::{cli_context, part_text, KiroCliAnalyzer, KiroIdeAnalyzer};
use crate::analyzers::pi::PiFamilyAnalyzer;
use crate::analyzers::qoder_cli::QoderCliAnalyzer;
use crate::analyzers::qoder_ide::QoderIdeAnalyzer;
use crate::environment::LibraryRoots;
use crate::json::{content_text, percent};
use crate::models::*;
use crate::text::*;
use chrono::{DateTime, Utc};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub struct SessionAnalyzer;

impl SessionAnalyzer {
    pub fn report(reference: &SessionRef) -> SessionReport {
        match reference.source {
            AgentSource::Grok => GrokAnalyzer::report(reference),
            AgentSource::KiroIde => KiroIdeAnalyzer::report(reference),
            AgentSource::KiroCli => KiroCliAnalyzer::report(reference),
            AgentSource::Omp | AgentSource::Pi => PiFamilyAnalyzer::report(reference),
            AgentSource::Devin => DevinAnalyzer::report(reference),
            AgentSource::Dsh => DshAnalyzer::report(reference),
            AgentSource::ClaudeCode => ClaudeAnalyzer::report(reference),
            AgentSource::Codex => CodexAnalyzer::report(reference),
            AgentSource::Cursor => CursorAnalyzer::report(reference),
            AgentSource::QoderIde => QoderIdeAnalyzer::report(reference),
            AgentSource::QoderCli => QoderCliAnalyzer::report(reference),
        }
    }

    pub fn digest(reference: &SessionRef) -> SessionDigest {
        match reference.source {
            AgentSource::Grok => GrokAnalyzer::digest(reference),
            AgentSource::Omp | AgentSource::Pi => PiFamilyAnalyzer::digest(reference),
            AgentSource::KiroIde
            | AgentSource::KiroCli
            | AgentSource::Devin
            | AgentSource::Dsh
            | AgentSource::ClaudeCode
            | AgentSource::Codex
            | AgentSource::Cursor
            | AgentSource::QoderIde
            | AgentSource::QoderCli => SessionAnalyzer::report(reference).digest(),
        }
    }
}

pub struct LibraryScanner;

impl LibraryScanner {
    pub fn scan(roots: &LibraryRoots) -> LibraryScan {
        let started = std::time::Instant::now();
        let mut sessions: Vec<SessionRef> = Vec::new();
        let mut notes: Vec<String> = Vec::new();
        let mut skipped = 0i64;

        let grok = roots.grok.join("sessions");
        if grok.exists() {
            sessions.extend(scan_grok(&grok));
        } else {
            notes.push(format!("Not found: {}.", grok.display()));
        }

        let kiro = roots.kiro.join("sessions");
        if kiro.exists() {
            let (found, empty) = scan_kiro(&kiro);
            sessions.extend(found);
            skipped = empty;
        } else {
            notes.push(format!("Not found: {}.", kiro.display()));
        }

        let omp = roots.omp.join("agent/sessions");
        if omp.exists() {
            sessions.extend(scan_pi_family(&omp, AgentSource::Omp));
        } else {
            notes.push(format!("Not found: {}.", omp.display()));
        }

        let pi = roots.pi.join("agent/sessions");
        if pi.exists() {
            sessions.extend(scan_pi_family(&pi, AgentSource::Pi));
        } else {
            notes.push(format!("Not found: {}.", pi.display()));
        }

        let devin = roots.devin.join("cli/transcripts");
        if devin.exists() {
            sessions.extend(scan_devin(&devin));
        } else {
            notes.push(format!("Not found: {}.", devin.display()));
        }

        let dsh = roots.dsh.join("sessions");
        if dsh.exists() {
            let (found, empty) = scan_dsh(&dsh);
            sessions.extend(found);
            skipped += empty;
        } else {
            notes.push(format!("Not found: {}.", dsh.display()));
        }

        let claude = roots.claude.join("projects");
        if claude.exists() {
            sessions.extend(scan_claude(&claude));
        } else {
            notes.push(format!("Not found: {}.", claude.display()));
        }

        let codex = roots.codex.join("sessions");
        if codex.exists() {
            sessions.extend(scan_codex(&codex));
        } else {
            notes.push(format!("Not found: {}.", codex.display()));
        }

        let cursor = roots.cursor.join("projects");
        if cursor.exists() {
            sessions.extend(scan_cursor(&cursor, &roots.cursor));
        } else {
            notes.push(format!("Not found: {}.", cursor.display()));
        }

        let qoder_db = qoder_db(&roots.qoder_ide);
        let (qoder_ide, ide_note) = match qoder_db.as_deref() {
            Some(db) => qoder_ide_rows(db),
            None => (HashMap::new(), None),
        };
        if let Some(note) = ide_note {
            notes.push(note);
        }
        if qoder_db.is_none() {
            notes.push(format!(
                "Not found: {}.",
                roots.qoder_ide.join("main.sqlite").display()
            ));
        }
        let qoder = roots.qoder.join("projects");
        let mut qoder_seen: HashSet<String> = HashSet::new();
        if qoder.exists() {
            let (found, empty, seen) = scan_qoder_cli(&qoder, &qoder_ide);
            sessions.extend(found);
            skipped += empty;
            qoder_seen = seen;
        } else {
            notes.push(format!("Not found: {}.", qoder.display()));
        }
        if let Some(db) = qoder_db {
            sessions.extend(scan_qoder_ide(&db, &qoder_ide, &qoder_seen));
        }

        for note in &notes {
            crate::log_debug!("scan", "{note}");
        }
        crate::log_debug!(
            "scan",
            "done sessions={} skipped_empty_cli={skipped} notes={} elapsed_ms={}",
            sessions.len(),
            notes.len(),
            started.elapsed().as_millis()
        );
        LibraryScan {
            sessions,
            skipped_empty_cli: skipped,
            notes,
        }
    }
}

fn scan_grok(root: &Path) -> Vec<SessionRef> {
    let mut sessions = Vec::new();
    for group in entries(root) {
        if !group.is_dir() {
            continue;
        }
        for child in entries(&group) {
            if !child.is_dir() {
                continue;
            }
            let summary_path = child.join("summary.json");
            if !summary_path.exists() {
                continue;
            }
            let summary = JsonFile::object(&summary_path, 4 * 1024 * 1024).unwrap_or(Value::Null);
            let info = summary.get("info").and_then(Value::as_object);
            let folder = file_name(&child);
            let session_id = info
                .and_then(|info| info.get("id"))
                .and_then(Value::as_str)
                .unwrap_or(&folder)
                .to_string();
            let cwd = info
                .and_then(|info| info.get("cwd"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let title = non_empty(summary.get("generated_title"))
                .or_else(|| non_empty(summary.get("session_summary")))
                .or_else(|| grok_prompt_title(&child.join("chat_history.jsonl")))
                .unwrap_or_else(|| "Untitled".to_string());
            let updated = parse_date(summary.get("updated_at"))
                .or_else(|| parse_date(summary.get("last_active_at")));
            let created = parse_date(summary.get("created_at"));
            let chat_bytes = file_size(&child.join("chat_history.jsonl"));
            let system_bytes = file_size(&child.join("system_prompt.txt"));
            let tool_bytes = file_size(&child.join("tool_definitions.json"));
            let locator = child.to_string_lossy().into_owned();
            sessions.push(SessionRef {
                id: format!("grok:{session_id}"),
                source: AgentSource::Grok,
                session_id: session_id.clone(),
                title,
                cwd: cwd.clone(),
                model: non_empty(summary.get("current_model_id")),
                agent: non_empty(summary.get("agent_name")),
                created_at: created,
                updated_at: updated.or(created),
                locator: locator.clone(),
                transcript_bytes: chat_bytes,
                is_subagent: locator.to_lowercase().contains("subagent"),
                is_temporary: Paths::is_temporary(&cwd),
                context_percent: None,
                fingerprint: format!(
                    "{chat_bytes}|{system_bytes}|{tool_bytes}|{}",
                    epoch_text(updated.or(created))
                ),
            });
        }
    }
    sessions
}

/// The first request in a Grok log whose session has no title yet. The log opens
/// with the system prompt and injected blocks, which are not requests.
fn grok_prompt_title(path: &Path) -> Option<String> {
    let mut title = None;
    for_each_line(path, 512 * 1024, |line| {
        let Some(object) = JsonFile::line_object(line) else {
            return true;
        };
        if object.get("type").and_then(Value::as_str) != Some("user") {
            return true;
        }
        let text = content_text(object.get("content"));
        let body = match user_query(&text) {
            Some(query) => query,
            None if text.trim_start().starts_with('<') => return true,
            None => text,
        };
        let shown = preview(&body, 90);
        if shown.is_empty() {
            return true;
        }
        title = Some(shown);
        false
    });
    title
}

fn scan_kiro(root: &Path) -> (Vec<SessionRef>, i64) {
    let mut sessions = Vec::new();
    let mut skipped = 0i64;
    for entry in entries(root) {
        if !entry.is_dir() {
            continue;
        }
        if file_name(&entry) == "cli" {
            let (found, empty) = scan_kiro_cli(&entry);
            sessions.extend(found);
            skipped += empty;
            continue;
        }
        for child in entries(&entry) {
            if !file_name(&child).starts_with("sess_") || !child.is_dir() {
                continue;
            }
            let Some(object) = JsonFile::object(&child.join("session.json"), 8 * 1024 * 1024)
            else {
                continue;
            };
            let folder = file_name(&child);
            let session_id = object
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or(&folder)
                .to_string();
            let cwd = first_string(object.get("workspacePaths"))
                .or_else(|| first_string(object.get("rootPaths")))
                .unwrap_or_default();
            let updated = parse_date(object.get("lastModifiedAt"));
            let created = parse_date(object.get("createdAt"));
            let transcript = file_size(&child.join("messages.jsonl"));
            let child_of = non_empty(object.get("rootConversationId"));
            sessions.push(SessionRef {
                id: format!("kiro-ide:{session_id}"),
                source: AgentSource::KiroIde,
                session_id: session_id.clone(),
                title: non_empty(object.get("title")).unwrap_or_else(|| "Untitled".to_string()),
                cwd: cwd.clone(),
                model: non_empty(object.get("modelId")),
                agent: non_empty(object.get("agentMode")),
                created_at: created,
                updated_at: updated.or(created),
                locator: child.to_string_lossy().into_owned(),
                transcript_bytes: transcript,
                is_subagent: child_of.is_some(),
                is_temporary: Paths::is_temporary(&cwd),
                context_percent: None,
                fingerprint: format!("{transcript}|{}", epoch_text(updated.or(created))),
            });
        }
    }
    (sessions, skipped)
}

fn scan_kiro_cli(root: &Path) -> (Vec<SessionRef>, i64) {
    let files = entries(root);
    let mut transcripts: HashMap<String, i64> = HashMap::new();
    for file in &files {
        if file.extension().and_then(|ext| ext.to_str()) == Some("jsonl") {
            transcripts.insert(file_stem(file), file_size(file));
        }
    }
    let mut sessions = Vec::new();
    let mut skipped = 0i64;
    for file in &files {
        if file.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let id = file_stem(file);
        let transcript = transcripts.get(&id).copied().unwrap_or(0);
        if transcript <= 0 {
            skipped += 1;
            continue;
        }
        let object = JsonFile::object(file, 8 * 1024 * 1024).unwrap_or(Value::Null);
        let (percent, window, model, agent) = cli_context(&object);
        let _ = window;
        let cwd = object
            .get("cwd")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let updated = parse_date(object.get("updated_at"));
        let created = parse_date(object.get("created_at"));
        let reason = object.get("session_created_reason").and_then(Value::as_str);
        let mut title = non_empty(object.get("title")).unwrap_or_default();
        if title.is_empty() {
            let mut transcript_path = file.clone();
            transcript_path.set_extension("jsonl");
            title = cli_prompt_title(&transcript_path).unwrap_or_else(|| "Untitled".to_string());
        }
        sessions.push(SessionRef {
            id: format!("kiro-cli:{id}"),
            source: AgentSource::KiroCli,
            session_id: id.clone(),
            title,
            cwd: cwd.clone(),
            model,
            agent,
            created_at: created,
            updated_at: updated.or(created),
            locator: file.to_string_lossy().into_owned(),
            transcript_bytes: transcript,
            is_subagent: reason == Some("subagent"),
            is_temporary: Paths::is_temporary(&cwd),
            context_percent: percent,
            fingerprint: format!(
                "{transcript}|{}|{}",
                decimal_text(percent.unwrap_or(0.0)),
                epoch_text(updated.or(created))
            ),
        });
    }
    (sessions, skipped)
}

fn cli_prompt_title(path: &Path) -> Option<String> {
    let mut title: Option<String> = None;
    for_each_line(path, 64_000, |line| {
        let Some(object) = JsonFile::line_object(line) else {
            return true;
        };
        if object.get("kind").and_then(Value::as_str) != Some("Prompt") {
            return true;
        }
        let data = object.get("data");
        let text = part_text(data.and_then(|data| data.get("content")));
        let trimmed = preview(&text, 120);
        if !trimmed.is_empty() {
            title = Some(trimmed);
        }
        false
    });
    title
}

fn scan_pi_family(root: &Path, source: AgentSource) -> Vec<SessionRef> {
    let mut sessions = Vec::new();
    for group in entries(root) {
        if !group.is_dir() {
            continue;
        }
        for child in entries(&group) {
            if child.extension().and_then(|ext| ext.to_str()) == Some("jsonl")
                && file_size(&child) > 0
            {
                sessions.push(pi_session(&child, source, false));
            }
        }
        for child in entries(&group) {
            if !child.is_dir() {
                continue;
            }
            for file in entries(&child) {
                if file.extension().and_then(|ext| ext.to_str()) == Some("jsonl")
                    && file_size(&file) > 0
                {
                    sessions.push(pi_session(&file, source, true));
                }
            }
        }
    }
    sessions
}

fn pi_session(path: &Path, source: AgentSource, subagent: bool) -> SessionRef {
    let header = read_pi_header(path);
    let modified = modified_at(path);
    let session_id = if header.id.is_empty() {
        file_stem(path)
    } else {
        header.id.clone()
    };
    let title = if header.title.is_empty() {
        session_id.clone()
    } else {
        header.title.clone()
    };
    // `title` rows carry the time of the title, not of the session.
    let updated = header
        .updated
        .max(last_stamp(path))
        .or(modified)
        .or(header.created);
    SessionRef {
        id: format!("{}:{session_id}", source.raw()),
        source,
        session_id,
        title,
        cwd: header.cwd.clone(),
        model: header.model,
        agent: None,
        created_at: header.created,
        updated_at: updated,
        locator: path.to_string_lossy().into_owned(),
        transcript_bytes: file_size(path),
        is_subagent: subagent,
        is_temporary: Paths::is_temporary(&header.cwd),
        context_percent: None,
        fingerprint: format!("{}|{}", file_size(path), epoch_text(updated)),
    }
}

/// The recorded time of the newest row, from the end of the log.
fn last_stamp(path: &Path) -> Option<DateTime<Utc>> {
    tail(path, 64 * 1024).lines().rev().find_map(|line| {
        let millis = clock_millis(JsonFile::line_object(line)?.get("timestamp"))?;
        DateTime::<Utc>::from_timestamp_millis(millis)
    })
}

#[derive(Default)]
struct PiHeader {
    id: String,
    cwd: String,
    title: String,
    model: Option<String>,
    created: Option<DateTime<Utc>>,
    updated: Option<DateTime<Utc>>,
}

fn read_pi_header(path: &Path) -> PiHeader {
    let mut header = PiHeader::default();
    let mut has_title = false;
    let mut has_session = false;
    let mut has_model = false;
    for_each_line(path, 256 * 1024, |line| {
        let Some(object) = JsonFile::line_object(line) else {
            return true;
        };
        match object.get("type").and_then(Value::as_str).unwrap_or("") {
            "title" => {
                if let Some(title) = non_empty(object.get("title")) {
                    header.title = title;
                }
                header.updated = parse_date(object.get("updatedAt")).or(header.updated);
                has_title = !header.title.is_empty();
            }
            "session" => {
                if let Some(id) = non_empty(object.get("id")) {
                    header.id = id;
                }
                if let Some(cwd) = object.get("cwd").and_then(Value::as_str) {
                    header.cwd = cwd.to_string();
                }
                header.created = parse_date(object.get("timestamp")).or(header.created);
                has_session = !header.id.is_empty();
            }
            "model_change" => {
                header.model = non_empty(object.get("model"))
                    .or_else(|| non_empty(object.get("modelId")))
                    .or_else(|| header.model.clone());
                has_model = header.model.is_some();
            }
            "message" => {
                let message = object.get("message");
                let role = message.and_then(|message| message.get("role"));
                if role.and_then(Value::as_str) == Some("user") && header.title.is_empty() {
                    header.title = preview(
                        &pi_content(message.and_then(|message| message.get("content"))),
                        90,
                    );
                    return false;
                }
            }
            _ => {}
        }
        !(has_title && has_session && has_model)
    });
    header
}

fn pi_content(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::new(),
    }
}

fn scan_devin(root: &Path) -> Vec<SessionRef> {
    let mut sessions = Vec::new();
    for file in entries(root) {
        if file.extension().and_then(|ext| ext.to_str()) != Some("json") || file_size(&file) <= 32 {
            continue;
        }
        let modified = modified_at(&file);
        let object = JsonFile::object(&file, 8_000_000);
        let folder = file_stem(&file);
        let session_id = object
            .as_ref()
            .and_then(|object| non_empty(object.get("session_id")))
            .unwrap_or(folder);
        let agent = object.as_ref().and_then(|object| object.get("agent"));
        let model = non_empty(agent.and_then(|agent| agent.get("model_name")));
        let steps = object
            .as_ref()
            .and_then(|object| object.get("steps"))
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let created = steps
            .first()
            .and_then(|step| parse_date(step.get("timestamp")));
        let updated = steps
            .last()
            .and_then(|step| parse_date(step.get("timestamp")))
            .or(modified);
        let mut title = String::new();
        for step in steps {
            if step.get("source").and_then(Value::as_str) == Some("user") {
                title = preview(
                    step.get("message").and_then(Value::as_str).unwrap_or(""),
                    90,
                );
                if !title.is_empty() {
                    break;
                }
            }
        }
        if title.is_empty() {
            title = session_id.clone();
        }
        sessions.push(SessionRef {
            id: format!("devin:{session_id}"),
            source: AgentSource::Devin,
            session_id: session_id.clone(),
            title,
            cwd: String::new(),
            model,
            agent: non_empty(agent.and_then(|agent| agent.get("name"))),
            created_at: created,
            updated_at: updated.or(created),
            locator: file.to_string_lossy().into_owned(),
            transcript_bytes: file_size(&file),
            is_subagent: false,
            is_temporary: false,
            context_percent: None,
            fingerprint: format!("{}|{}", file_size(&file), epoch_text(updated.or(created))),
        });
    }
    sessions
}

fn scan_dsh(root: &Path) -> (Vec<SessionRef>, i64) {
    let mut sessions = Vec::new();
    let mut skipped = 0i64;
    for project in entries(root) {
        if !project.is_dir() {
            continue;
        }
        for child in entries(&project) {
            if !child.is_dir() {
                continue;
            }
            let Some(log) = dsh_log(&child) else {
                continue;
            };
            let header = DshLog::header(&log);
            if header.version != Some(4) || !header.has_turn {
                skipped += 1;
                continue;
            }
            let folder = file_name(&child);
            let session_id = if header.id.is_empty() {
                folder
            } else {
                header.id.clone()
            };
            let modified = modified_at(&log);
            let title = if header.title.is_empty() {
                session_id.clone()
            } else {
                header.title.clone()
            };
            sessions.push(SessionRef {
                id: format!("dsh:{session_id}"),
                source: AgentSource::Dsh,
                session_id: session_id.clone(),
                title,
                cwd: header.cwd.clone(),
                model: header.model.clone(),
                agent: header.agent.clone(),
                created_at: header.created,
                updated_at: modified.or(header.created),
                locator: log.to_string_lossy().into_owned(),
                transcript_bytes: file_size(&log),
                is_subagent: header.subagent,
                is_temporary: Paths::is_temporary(&header.cwd),
                context_percent: None,
                fingerprint: format!("{}|{}", file_size(&log), epoch_text(modified)),
            });
        }
    }
    (sessions, skipped)
}

/// Current log is `session.vN.jsonl` or `session.vN.jsonl.zstd`. The highest N wins.
fn dsh_log(directory: &Path) -> Option<PathBuf> {
    let mut best: Option<(i64, PathBuf)> = None;
    for file in entries(directory) {
        let name = file_name(&file);
        if !name.starts_with("session.v") || !name.contains(".jsonl") {
            continue;
        }
        let version: i64 = name["session.v".len()..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse()
            .unwrap_or(0);
        if best
            .as_ref()
            .map(|(current, _)| version > *current)
            .unwrap_or(true)
        {
            best = Some((version, file));
        }
    }
    best.map(|(_, path)| path)
}

fn scan_claude(root: &Path) -> Vec<SessionRef> {
    let mut sessions = Vec::new();
    for file in walk_files(root) {
        if file.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
            continue;
        }
        if file_size(&file) == 0 {
            continue;
        }
        let header = claude_header(&file);
        let folder = file_stem(&file);
        let locator = file.to_string_lossy().into_owned();
        let own_file = locator.contains("/subagents/") || folder.starts_with("agent-");
        let subagent = header.subagent() || own_file;
        // A subagent's rows carry the id of the session that started it.
        let session_id = if header.id.is_empty() || own_file {
            folder.clone()
        } else {
            header.id.clone()
        };
        let modified = modified_at(&file);
        let title = if header.title.is_empty() {
            session_id.clone()
        } else {
            header.title.clone()
        };
        let updated = modified.or(header.created);
        sessions.push(SessionRef {
            id: format!("claude-code:{session_id}"),
            source: AgentSource::ClaudeCode,
            session_id: session_id.clone(),
            title,
            cwd: header.cwd.clone(),
            model: header.model,
            agent: None,
            created_at: header.created,
            updated_at: updated,
            locator,
            transcript_bytes: file_size(&file),
            is_subagent: subagent,
            is_temporary: Paths::is_temporary(&header.cwd),
            context_percent: None,
            fingerprint: format!("{}|{}", file_size(&file), epoch_text(updated)),
        });
    }
    sessions
}

#[derive(Default)]
struct ClaudeHeader {
    id: String,
    cwd: String,
    title: String,
    model: Option<String>,
    created: Option<DateTime<Utc>>,
    plain_rows: i64,
    sidechain_rows: i64,
}

impl ClaudeHeader {
    /// Older versions wrote subagent rows into the main transcript; only a file
    /// with nothing else is a subagent's.
    fn subagent(&self) -> bool {
        self.sidechain_rows > 0 && self.plain_rows == 0
    }
}

fn claude_header(path: &Path) -> ClaudeHeader {
    let mut header = ClaudeHeader::default();
    let mut query = String::new();
    for_each_line(path, 512 * 1024, |line| {
        let Some(Value::Object(object)) = JsonFile::line_object(line) else {
            return true;
        };
        if header.created.is_none() {
            header.created = parse_date(object.get("timestamp"));
        }
        match object.get("isSidechain").and_then(Value::as_bool) {
            Some(true) => header.sidechain_rows += 1,
            Some(false) => header.plain_rows += 1,
            None => {}
        }
        if let Some(id) = non_empty(object.get("sessionId")) {
            header.id = id;
        }
        if let Some(cwd) = object.get("cwd").and_then(Value::as_str) {
            if !cwd.is_empty() {
                header.cwd = cwd.to_string();
            }
        }
        match object.get("type").and_then(Value::as_str).unwrap_or("") {
            "summary" => {
                if let Some(summary) = non_empty(object.get("summary")) {
                    header.title = preview(&summary, 90);
                }
            }
            "assistant" => {
                let model = object
                    .get("message")
                    .and_then(|message| message.get("model"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if !model.is_empty() && model != "<synthetic>" {
                    header.model = Some(model.to_string());
                }
            }
            "user"
                if query.is_empty()
                    && !object
                        .get("isMeta")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                    && !object
                        .get("isCompactSummary")
                        .and_then(Value::as_bool)
                        .unwrap_or(false) =>
            {
                let message = object.get("message");
                let text = match message.and_then(|message| message.get("content")) {
                    Some(Value::String(text)) => text.clone(),
                    other => content_text(other),
                };
                if let Some(cleaned) = clean_query(&text) {
                    query = cleaned;
                }
            }
            _ => {}
        }
        header.title.is_empty() || header.id.is_empty() || header.model.is_none()
    });
    if header.title.is_empty() && !query.is_empty() {
        header.title = preview(&query, 90);
    }
    header
}

fn scan_codex(root: &Path) -> Vec<SessionRef> {
    let mut sessions = Vec::new();
    for file in walk_files(root) {
        let name = file_name(&file);
        let is_rollout = name.starts_with("rollout-")
            && (name.ends_with(".jsonl") || name.ends_with(".jsonl.zst"));
        if !is_rollout || file_size(&file) == 0 {
            continue;
        }
        let header = codex_header(&file);
        let folder = file_stem(&file);
        let session_id = if header.id.is_empty() {
            folder.clone()
        } else {
            header.id.clone()
        };
        let modified = modified_at(&file);
        let title = if header.title.is_empty() {
            session_id.clone()
        } else {
            header.title.clone()
        };
        let updated = modified.or(header.created);
        let locator = file.to_string_lossy().into_owned();
        sessions.push(SessionRef {
            id: format!("codex:{session_id}"),
            source: AgentSource::Codex,
            session_id: session_id.clone(),
            title,
            cwd: header.cwd.clone(),
            model: header.model,
            agent: None,
            created_at: header.created,
            updated_at: updated,
            locator,
            transcript_bytes: file_size(&file),
            is_subagent: header.subagent,
            is_temporary: Paths::is_temporary(&header.cwd),
            context_percent: None,
            fingerprint: format!("{}|{}", file_size(&file), epoch_text(updated)),
        });
    }
    sessions
}

#[derive(Default)]
struct CodexHeader {
    id: String,
    cwd: String,
    title: String,
    model: Option<String>,
    created: Option<DateTime<Utc>>,
    subagent: bool,
}

fn codex_header(path: &Path) -> CodexHeader {
    let mut header = CodexHeader::default();
    let mut saw_meta = false;
    let Some(text) = CodexLog::prefix(path) else {
        return header;
    };
    for line in text.split('\n') {
        let Some(Value::Object(object)) = JsonFile::line_object(line) else {
            continue;
        };
        let payload = object.get("payload").and_then(Value::as_object);
        match object.get("type").and_then(Value::as_str).unwrap_or("") {
            "session_meta" => {
                let Some(payload) = payload else { continue };
                // The first one is this session's; a fork copies its parent's after it.
                if saw_meta {
                    continue;
                }
                saw_meta = true;
                if let Some(id) = non_empty(payload.get("id")) {
                    header.id = id;
                }
                if let Some(cwd) = payload.get("cwd").and_then(Value::as_str) {
                    header.cwd = cwd.to_string();
                }
                header.created = parse_date(payload.get("timestamp"))
                    .or_else(|| parse_date(object.get("timestamp")));
                if payload
                    .get("source")
                    .and_then(Value::as_object)
                    .is_some_and(|source| {
                        source.contains_key("subagent") || source.contains_key("parent_session_id")
                    })
                {
                    header.subagent = true;
                }
                if let Some(model) = payload.get("model").and_then(Value::as_str) {
                    if !model.is_empty() {
                        header.model = Some(model.to_string());
                    }
                }
            }
            "turn_context" => {
                if let Some(model) = payload
                    .and_then(|payload| payload.get("model"))
                    .and_then(Value::as_str)
                {
                    if !model.is_empty() {
                        header.model = Some(model.to_string());
                    }
                }
            }
            "response_item"
                if header.title.is_empty()
                    && payload
                        .and_then(|payload| payload.get("type"))
                        .and_then(Value::as_str)
                        == Some("message")
                    && payload
                        .and_then(|payload| payload.get("role"))
                        .and_then(Value::as_str)
                        == Some("user") =>
            {
                let text = match payload.and_then(|payload| payload.get("content")) {
                    Some(Value::Array(parts)) => parts
                        .iter()
                        .filter_map(|part| part.get("text").and_then(Value::as_str))
                        .collect::<Vec<_>>()
                        .join("\n"),
                    other => content_text(other),
                };
                if let Some(cleaned) = clean_query(&text) {
                    header.title = preview(&cleaned, 90);
                }
            }
            _ => {}
        }
        if !header.id.is_empty() && !header.title.is_empty() && header.model.is_some() {
            break;
        }
    }
    header
}

fn scan_cursor(root: &Path, cursor_home: &Path) -> Vec<SessionRef> {
    let summaries = summaries(cursor_home);
    let mut sessions = Vec::new();
    for project in entries(root) {
        let transcripts = project.join("agent-transcripts");
        if !transcripts.is_dir() {
            continue;
        }
        let cwd = decode_project(&file_name(&project));
        for file in walk_files(&transcripts) {
            if file.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
                continue;
            }
            if file_size(&file) == 0 {
                continue;
            }
            let folder = file_stem(&file);
            let summary = summaries.get(&folder);
            let title = summary
                .and_then(|summary| summary.title.clone())
                .filter(|text| !text.is_empty())
                .or_else(|| cursor_title(&file))
                .unwrap_or_else(|| folder.clone());
            let modified = modified_at(&file);
            let updated = summary.and_then(|summary| summary.updated).or(modified);
            let locator = file.to_string_lossy().into_owned();
            let subagent = locator.contains("/subagents/") || folder.starts_with("agent-");
            sessions.push(SessionRef {
                id: format!("cursor:{folder}"),
                source: AgentSource::Cursor,
                session_id: folder.clone(),
                title,
                cwd: cwd.clone(),
                model: summary.and_then(|summary| summary.model.clone()),
                agent: None,
                created_at: None,
                updated_at: updated,
                locator,
                transcript_bytes: file_size(&file),
                is_subagent: subagent,
                is_temporary: Paths::is_temporary(&cwd),
                context_percent: None,
                fingerprint: format!("{}|{}", file_size(&file), epoch_text(updated)),
            });
        }
    }
    sessions
}

fn cursor_title(path: &Path) -> Option<String> {
    let mut title = None;
    for_each_line(path, 512 * 1024, |line| {
        let Some(object) = JsonFile::line_object(line) else {
            return true;
        };
        if object.get("role").and_then(Value::as_str) != Some("user") {
            return true;
        }
        let message = object.get("message");
        let parts = message
            .and_then(|message| message.get("content"))
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let text = parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n");
        if let Some(cleaned) = clean_query(&text) {
            title = Some(preview(&cleaned, 90));
        }
        false
    });
    title
}

#[derive(Default)]
struct QoderHeader {
    id: String,
    cwd: String,
    model: Option<String>,
    custom_title: Option<String>,
    ai_title: Option<String>,
    last_prompt: Option<String>,
    created: Option<DateTime<Utc>>,
    plain_rows: i64,
    sidechain_rows: i64,
}

impl QoderHeader {
    /// A main transcript embeds its sidechains; only a file whose visible rows
    /// are all sidechain is a subagent transcript.
    fn subagent(&self) -> bool {
        self.sidechain_rows > 0 && self.plain_rows == 0
    }
}

#[derive(Default)]
struct QoderRow {
    title: String,
    cwd: String,
    model: Option<String>,
    kind: Option<String>,
    origin: Option<String>,
    created: Option<DateTime<Utc>>,
    updated: Option<DateTime<Utc>>,
    percent: Option<f64>,
    bytes: i64,
}

fn qoder_header(path: &Path) -> QoderHeader {
    let mut header = QoderHeader::default();
    for_each_line(path, 512 * 1024, |line| {
        let Some(Value::Object(object)) = JsonFile::line_object(line) else {
            return true;
        };
        fill_qoder_header(&mut header, &object, true);
        true
    });
    for line in tail(path, 256 * 1024).split('\n') {
        if let Some(Value::Object(object)) = JsonFile::line_object(line) {
            fill_qoder_header(&mut header, &object, false);
        }
    }
    header
}

fn fill_qoder_header(header: &mut QoderHeader, object: &Map<String, Value>, head: bool) {
    if header.id.is_empty() {
        header.id = non_empty(object.get("sessionId")).unwrap_or_default();
    }
    if object
        .get("isSidechain")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        header.sidechain_rows += 1;
    } else {
        header.plain_rows += 1;
    }
    if header.cwd.is_empty() {
        header.cwd = non_empty(object.get("cwd")).unwrap_or_default();
    }
    if head && header.created.is_none() {
        header.created = parse_date(object.get("timestamp"));
    }
    match object.get("type").and_then(Value::as_str).unwrap_or("") {
        "runtime-config" => {
            if header.model.is_none() {
                header.model = non_empty(object.get("model"));
            }
        }
        "assistant" => {
            if header.model.is_none() {
                header.model = non_empty(
                    object
                        .get("message")
                        .and_then(|message| message.get("model")),
                );
            }
        }
        "workspace-directories" => {
            if header.cwd.is_empty() {
                header.cwd = object
                    .get("directories")
                    .and_then(Value::as_array)
                    .and_then(|directories| directories.first())
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
            }
        }
        "custom-title" => header.custom_title = non_empty(object.get("customTitle")),
        "ai-title" => header.ai_title = non_empty(object.get("aiTitle")),
        "last-prompt" => header.last_prompt = non_empty(object.get("lastPrompt")),
        _ => {}
    }
}

fn qoder_title(header: &QoderHeader, ide: Option<&QoderRow>, fallback: &str) -> String {
    header
        .custom_title
        .clone()
        .or_else(|| header.ai_title.clone())
        .or_else(|| {
            header
                .last_prompt
                .as_deref()
                .map(|prompt| preview(prompt, 90))
        })
        .or_else(|| {
            ide.map(|row| row.title.clone())
                .filter(|title| !title.is_empty())
        })
        .unwrap_or_else(|| fallback.to_string())
}

fn scan_qoder_cli(
    root: &Path,
    ide: &HashMap<String, QoderRow>,
) -> (Vec<SessionRef>, i64, HashSet<String>) {
    let mut found: HashMap<String, (PathBuf, QoderHeader)> = HashMap::new();
    let mut skipped = 0i64;
    for file in walk_files(root) {
        if file.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
            continue;
        }
        if file_size(&file) == 0 {
            skipped += 1;
            continue;
        }
        let header = qoder_header(&file);
        // Like Claude Code, a transcript under `subagents/` may carry the id of the
        // session that started it.
        let id = if header.id.is_empty() || file.to_string_lossy().contains("/subagents/") {
            file_stem(&file)
        } else {
            header.id.clone()
        };
        if id.is_empty() {
            continue;
        }
        let replace = match found.get(&id) {
            Some((existing, _)) => modified_at(existing) < modified_at(&file),
            None => true,
        };
        if replace {
            found.insert(id, (file, header));
        }
    }

    let mut rows: Vec<(String, PathBuf, QoderHeader)> = found
        .into_iter()
        .map(|(id, (file, header))| (id, file, header))
        .collect();
    rows.sort_by(|left, right| left.0.cmp(&right.0));
    let mut sessions = Vec::new();
    let mut seen = HashSet::new();
    for (id, file, header) in rows {
        seen.insert(id.clone());
        let ide_row = ide.get(&id);
        let fallback = file_stem(&file);
        let title = qoder_title(&header, ide_row, &fallback);
        let cwd = if header.cwd.is_empty() {
            ide_row.map(|row| row.cwd.clone()).unwrap_or_default()
        } else {
            header.cwd.clone()
        };
        let model = header
            .model
            .clone()
            .or_else(|| ide_row.and_then(|row| row.model.clone()));
        let modified = modified_at(&file);
        let updated = match (modified, ide_row.and_then(|row| row.updated)) {
            (Some(left), Some(right)) => Some(left.max(right)),
            (left, right) => left.or(right),
        };
        let created = header
            .created
            .or_else(|| ide_row.and_then(|row| row.created));
        let locator = file.to_string_lossy().into_owned();
        let subagent = header.subagent()
            || ide_row
                .map(|row| {
                    row.kind.as_deref() == Some("sideChat")
                        || row
                            .origin
                            .as_deref()
                            .map(|origin| !origin.is_empty())
                            .unwrap_or(false)
                })
                .unwrap_or(false)
            || locator.contains("/subagents/");
        sessions.push(SessionRef {
            id: format!("qoder-cli:{id}"),
            source: AgentSource::QoderCli,
            session_id: id,
            title,
            cwd: cwd.clone(),
            model,
            agent: None,
            created_at: created,
            updated_at: updated,
            locator,
            transcript_bytes: file_size(&file),
            is_subagent: subagent,
            is_temporary: Paths::is_temporary(&cwd),
            context_percent: ide_row
                .and_then(|row| row.percent)
                .map(|percent| percent * 100.0),
            fingerprint: format!("{}|{}", file_size(&file), epoch_text(updated)),
        });
    }
    (sessions, skipped, seen)
}

pub(crate) fn qoder_db(base: &Path) -> Option<PathBuf> {
    let shared = base
        .parent()
        .unwrap_or_else(|| Path::new(""))
        .join("Qoder/SharedClientCache/cache/db/local.db");
    [base.join("main.sqlite"), shared]
        .into_iter()
        .find(|path| path.exists())
}

/// Archived sessions stay valid and are the enrichment source for CLI
/// sessions; only deleted rows are dropped.
fn qoder_ide_rows(db: &Path) -> (HashMap<String, QoderRow>, Option<String>) {
    let mut rows = HashMap::new();
    let Ok(connection) =
        rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
    else {
        return (
            rows,
            Some("The Qoder IDE database is locked or unreadable.".to_string()),
        );
    };
    let Ok(mut statement) = connection.prepare(
        "select s.session_id, s.title, s.cwd, s.model, s.session_kind, s.origin_session_id,
                s.created_at, s.updated_at, u.snapshot_json,
                (select coalesce(sum(m.payload_bytes), 0)
                   from chat_session_messages m where m.session_id = s.session_id)
           from chat_sessions s
           left join chat_session_context_usage u on u.session_id = s.session_id
             and u.updated_at = (select max(updated_at) from chat_session_context_usage
                                  where session_id = s.session_id)
          where s.deleted_at is null",
    ) else {
        return (
            rows,
            Some(
                "The Qoder IDE database has no chat_sessions table in a known layout.".to_string(),
            ),
        );
    };
    let Ok(mapped) = statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<String>>(1)?.unwrap_or_default(),
            row.get::<_, Option<String>>(2)?.unwrap_or_default(),
            row.get::<_, Option<String>>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, Option<String>>(5)?,
            row.get::<_, Option<i64>>(6)?,
            row.get::<_, Option<i64>>(7)?,
            row.get::<_, Option<String>>(8)?,
            row.get::<_, Option<i64>>(9)?.unwrap_or(0),
        ))
    }) else {
        return (
            rows,
            Some("The Qoder IDE session table could not be read.".to_string()),
        );
    };
    for row in mapped.flatten() {
        let (id, title, cwd, model, kind, origin, created, updated, snapshot, bytes) = row;
        let snapshot = snapshot.and_then(|text| serde_json::from_str::<Value>(&text).ok());
        let percent = snapshot
            .as_ref()
            .and_then(|value| percent(value.get("percentage")));
        let model = model.or_else(|| {
            snapshot
                .as_ref()
                .and_then(|value| value.get("model"))
                .and_then(Value::as_str)
                .filter(|model| !model.is_empty())
                .map(str::to_string)
        });
        rows.insert(
            id,
            QoderRow {
                title,
                cwd,
                model,
                kind,
                origin,
                created: created.and_then(DateTime::<Utc>::from_timestamp_millis),
                updated: updated.and_then(DateTime::<Utc>::from_timestamp_millis),
                percent,
                bytes,
            },
        );
    }
    (rows, None)
}

fn scan_qoder_ide(
    db: &Path,
    ide: &HashMap<String, QoderRow>,
    seen: &HashSet<String>,
) -> Vec<SessionRef> {
    let mut rows: Vec<(&String, &QoderRow)> = ide.iter().collect();
    rows.sort_by(|left, right| left.0.cmp(right.0));
    let mut sessions = Vec::new();
    for (id, row) in rows {
        if seen.contains(id) {
            continue;
        }
        let updated = row.updated.or(row.created);
        sessions.push(SessionRef {
            id: format!("qoder-ide:{id}"),
            source: AgentSource::QoderIde,
            session_id: id.clone(),
            title: if row.title.is_empty() {
                id.clone()
            } else {
                row.title.clone()
            },
            cwd: row.cwd.clone(),
            model: row.model.clone(),
            agent: None,
            created_at: row.created,
            updated_at: updated,
            locator: format!("{}#{id}", db.display()),
            transcript_bytes: row.bytes,
            is_subagent: row.kind.as_deref() == Some("sideChat")
                || row
                    .origin
                    .as_deref()
                    .map(|origin| !origin.is_empty())
                    .unwrap_or(false),
            is_temporary: Paths::is_temporary(&row.cwd),
            context_percent: row.percent.map(|percent| percent * 100.0),
            fingerprint: format!("{}|{}", epoch_text(updated), row.bytes),
        });
    }
    sessions
}

/// Cursor names the project directory after its path with `/` replaced by `-`.
fn decode_project(name: &str) -> String {
    if name.is_empty() {
        return String::new();
    }
    format!("/{}", name.replace('-', "/"))
}

fn entries(path: &Path) -> Vec<PathBuf> {
    let Ok(read) = std::fs::read_dir(path) else {
        return Vec::new();
    };
    read.filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|entry| {
            entry
                .file_name()
                .map(|name| !name.to_string_lossy().starts_with('.'))
                .unwrap_or(false)
        })
        .collect()
}

fn walk_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(directory) = stack.pop() {
        for entry in entries(&directory) {
            if entry.is_dir() {
                stack.push(entry);
            } else {
                files.push(entry);
            }
        }
    }
    files
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn non_empty(value: Option<&Value>) -> Option<String> {
    let text = value.and_then(Value::as_str)?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn first_string(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn parse_date(value: Option<&Value>) -> Option<DateTime<Utc>> {
    let text = value.and_then(Value::as_str)?;
    dates_parse(text)
}

fn modified_at(path: &Path) -> Option<DateTime<Utc>> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(DateTime::<Utc>::from(modified))
}

fn epoch_text(date: Option<DateTime<Utc>>) -> String {
    match date {
        Some(date) => decimal_text(date.timestamp_millis() as f64 / 1000.0),
        None => "0.0".to_string(),
    }
}

/// One decimal place for whole numbers, so fingerprints stay stable across builds.
fn decimal_text(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{value:.1}")
    } else {
        format!("{value}")
    }
}
