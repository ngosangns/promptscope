//! Library index. Paths and noise rules follow the promptscope CLI scanner.
//! Aggregate skill and MCP tax comes from the digest cache that scanner
//! already wrote. Opening one session still uses `promptscope report`.

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;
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
    #[allow(dead_code)]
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
}

#[derive(Clone, PartialEq, Debug)]
pub struct Named {
    pub name: String,
    pub bytes: i64,
    #[allow(dead_code)]
    pub detail: String,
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

pub fn scan(home: &Path) -> Library {
    let mut sessions = Vec::new();
    let mut notes = Vec::new();
    let mut skipped = 0u32;
    let grok = home.join(".grok/sessions");
    if grok.is_dir() {
        scan_grok(&grok, &mut sessions);
    } else {
        notes.push(format!("Not found: {}", grok.display()));
    }
    let kiro = home.join(".kiro/sessions");
    if kiro.is_dir() {
        skipped += scan_kiro(&kiro, &mut sessions);
    } else {
        notes.push(format!("Not found: {}", kiro.display()));
    }
    for (source, rel) in [("omp", ".omp/agent/sessions"), ("pi", ".pi/agent/sessions")] {
        let root = home.join(rel);
        if root.is_dir() {
            scan_pi(&root, source, &mut sessions);
        } else {
            notes.push(format!("Not found: {}", root.display()));
        }
    }
    let devin = home.join(".local/share/devin/cli/transcripts");
    if devin.is_dir() {
        scan_devin(&devin, &mut sessions);
    } else {
        notes.push(format!("Not found: {}", devin.display()));
    }
    let dsh = home.join(".dsh/sessions");
    if dsh.is_dir() {
        skipped += scan_dsh(&dsh, &mut sessions);
    } else {
        notes.push(format!("Not found: {}", dsh.display()));
    }
    let claude = home.join(".claude/projects");
    if claude.is_dir() {
        scan_claude(&claude, &mut sessions);
    } else {
        notes.push(format!("Not found: {}", claude.display()));
    }
    let codex = home.join(".codex/sessions");
    if codex.is_dir() {
        scan_codex(&codex, &mut sessions);
    } else {
        notes.push(format!("Not found: {}", codex.display()));
    }
    let cursor = home.join(".cursor/projects");
    if cursor.is_dir() {
        scan_cursor(&cursor, &mut sessions);
    } else {
        notes.push(format!("Not found: {}", cursor.display()));
    }
    sessions.sort_by(|left, right| right.updated.total_cmp(&left.updated));
    Library {
        sessions,
        skipped,
        notes,
    }
}

pub fn load_digests(home: &Path) -> HashMap<String, Digest> {
    let path = home
        .join("Library/Application Support")
        .join(crate::settings::data_dir())
        .join("digests.json");
    let Ok(text) = fs::read_to_string(path) else {
        return HashMap::new();
    };
    let Ok(envelope) = serde_json::from_str::<Envelope>(&text) else {
        return HashMap::new();
    };
    if envelope.version != 1 {
        return HashMap::new();
    }
    envelope
        .items
        .into_iter()
        .map(|item| {
            (
                item.id,
                Digest {
                    skills: item.skills.into_iter().map(named).collect(),
                    mcp: item.mcp.into_iter().map(named).collect(),
                    standing: item
                        .standing
                        .into_iter()
                        .map(|slice| Slice {
                            kind: slice.kind,
                            bytes: slice.bytes,
                        })
                        .collect(),
                    context_percent: item.context_percent,
                },
            )
        })
        .collect()
}

fn named(raw: RawNamed) -> Named {
    Named {
        name: raw.name,
        bytes: raw.bytes,
        detail: raw.detail,
    }
}

fn scan_grok(root: &Path, out: &mut Vec<Session>) {
    for group in dirs(root) {
        for child in dirs(&group) {
            let Ok(text) = fs::read_to_string(child.join("summary.json")) else {
                continue;
            };
            let Ok(summary) = serde_json::from_str::<Value>(&text) else {
                continue;
            };
            let info = summary.get("info");
            let session_id = info
                .and_then(|item| text_at(item, "id"))
                .unwrap_or_else(|| file_name(&child));
            let cwd = info
                .and_then(|item| text_at(item, "cwd"))
                .unwrap_or_default();
            let title = text_at(&summary, "generated_title")
                .or_else(|| text_at(&summary, "session_summary"))
                .or_else(|| grok_prompt_title(&child.join("chat_history.jsonl")))
                .unwrap_or_else(|| "Untitled".into());
            let updated =
                time_at(&summary, "updated_at").or_else(|| time_at(&summary, "last_active_at"));
            let created = time_at(&summary, "created_at");
            let chat = file_len(&child.join("chat_history.jsonl"));
            let system = file_len(&child.join("system_prompt.txt"));
            let tools = file_len(&child.join("tool_definitions.json"));
            let locator = child.to_string_lossy().into_owned();
            let subagent = locator.to_lowercase().contains("subagent");
            out.push(Session {
                id: format!("grok:{session_id}"),
                source: "grok".into(),
                title,
                cwd: cwd.clone(),
                model: text_at(&summary, "current_model_id").unwrap_or_default(),
                agent: text_at(&summary, "agent_name").unwrap_or_default(),
                locator,
                updated: updated.or(created).unwrap_or(0.0),
                bytes: chat,
                noise: subagent || is_temporary(&cwd),
                fingerprint: format!("{chat}|{system}|{tools}|{}", updated.unwrap_or(0.0)),
                search_key: String::new(),
            });
        }
    }
}

fn scan_kiro(root: &Path, out: &mut Vec<Session>) -> u32 {
    let mut skipped = 0;
    for entry in dirs(root) {
        if file_name(&entry) == "cli" {
            skipped += scan_kiro_cli(&entry, out);
            continue;
        }
        for child in dirs(&entry) {
            if !file_name(&child).starts_with("sess_") {
                continue;
            }
            let Ok(text) = fs::read_to_string(child.join("session.json")) else {
                continue;
            };
            let Ok(object) = serde_json::from_str::<Value>(&text) else {
                continue;
            };
            let session_id = text_at(&object, "id").unwrap_or_else(|| file_name(&child));
            let cwd = object
                .get("workspacePaths")
                .and_then(|item| item.as_array())
                .and_then(|list| list.first())
                .and_then(|item| item.as_str())
                .or_else(|| {
                    object
                        .get("rootPaths")
                        .and_then(|item| item.as_array())
                        .and_then(|list| list.first())
                        .and_then(|item| item.as_str())
                })
                .unwrap_or("")
                .to_string();
            let updated = time_at(&object, "lastModifiedAt");
            let created = time_at(&object, "createdAt");
            let transcript = file_len(&child.join("messages.jsonl"));
            let subagent = text_at(&object, "rootConversationId").is_some();
            out.push(Session {
                id: format!("kiro-ide:{session_id}"),
                source: "kiro-ide".into(),
                title: text_at(&object, "title").unwrap_or_else(|| "Untitled".into()),
                cwd: cwd.clone(),
                model: text_at(&object, "modelId").unwrap_or_default(),
                agent: text_at(&object, "agentMode").unwrap_or_default(),
                locator: child.to_string_lossy().into_owned(),
                updated: updated.or(created).unwrap_or(0.0),
                bytes: transcript,
                noise: subagent || is_temporary(&cwd),
                fingerprint: format!("{transcript}|{}", updated.unwrap_or(0.0)),
                search_key: String::new(),
            });
        }
    }
    skipped
}

fn scan_kiro_cli(root: &Path, out: &mut Vec<Session>) -> u32 {
    let mut sizes = HashMap::new();
    let mut skipped = 0;
    for file in files(root) {
        if file.extension().and_then(|ext| ext.to_str()) == Some("jsonl") {
            sizes.insert(
                file.file_stem()
                    .and_then(|name| name.to_str())
                    .unwrap_or("")
                    .to_string(),
                file_len(&file),
            );
        }
    }
    for file in files(root) {
        if file.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let id = file
            .file_stem()
            .and_then(|name| name.to_str())
            .unwrap_or("")
            .to_string();
        let transcript = sizes.get(&id).copied().unwrap_or(0);
        if transcript == 0 {
            skipped += 1;
            continue;
        }
        let object = fs::read_to_string(&file)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .unwrap_or(Value::Null);
        let cwd = text_at(&object, "cwd").unwrap_or_default();
        let updated = time_at(&object, "updated_at");
        let created = time_at(&object, "created_at");
        let mut title = text_at(&object, "title").unwrap_or_default();
        if title.is_empty() {
            title = cli_prompt_title(&file.with_extension("jsonl"))
                .unwrap_or_else(|| "Untitled".into());
        }
        let percent = object
            .pointer("/session_state/conversation_metadata/last_context_usage/percentage")
            .and_then(|item| item.as_f64())
            .or_else(|| {
                object
                    .pointer("/session_state/rts_model_state/context_usage_percentage")
                    .and_then(|item| item.as_f64())
            });
        let model = object
            .pointer("/session_state/rts_model_state/model_info/model_id")
            .and_then(|item| item.as_str())
            .or_else(|| {
                object
                    .pointer("/session_state/conversation_metadata/last_context_usage/model_id")
                    .and_then(|item| item.as_str())
            })
            .unwrap_or("")
            .to_string();
        let agent = object
            .pointer("/session_state/agent_name")
            .and_then(|item| item.as_str())
            .unwrap_or("")
            .to_string();
        let reason = text_at(&object, "session_created_reason").unwrap_or_default();
        out.push(Session {
            id: format!("kiro-cli:{id}"),
            source: "kiro-cli".into(),
            title,
            cwd: cwd.clone(),
            model,
            agent,
            locator: file.to_string_lossy().into_owned(),
            updated: updated.or(created).unwrap_or(0.0),
            bytes: transcript,
            noise: reason == "subagent" || is_temporary(&cwd),
            fingerprint: format!(
                "{transcript}|{}|{}",
                percent.unwrap_or(0.0),
                updated.unwrap_or(0.0)
            ),
            search_key: String::new(),
        });
    }
    skipped
}

/// First real user request in a Grok log that has no generated title. The log
/// opens with the system prompt and injected context blocks, so skip any user
/// message that is only a `<system-reminder>` or `<user_info>` block and take
/// the `<user_query>` body when there is one.
fn grok_prompt_title(path: &Path) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    let mut taken = 0usize;
    for line in text_lines(file) {
        taken += line.len();
        if taken > 400_000 {
            break;
        }
        let Ok(object) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if object.get("type").and_then(|item| item.as_str()) != Some("user") {
            continue;
        }
        let text = object.get("content").map(value_text).unwrap_or_default();
        let body = match text.split_once("<user_query>") {
            Some((_, rest)) => rest.split("</user_query>").next().unwrap_or(rest),
            None if text.trim_start().starts_with('<') => continue,
            None => text.as_str(),
        };
        let title = preview(body, 90);
        if !title.is_empty() {
            return Some(title);
        }
    }
    None
}

fn cli_prompt_title(path: &Path) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    let mut taken = 0usize;
    for line in text_lines(file) {
        taken += line.len();
        if taken > 64_000 {
            break;
        }
        let Ok(object) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if object.get("kind").and_then(|item| item.as_str()) != Some("Prompt") {
            continue;
        }
        let text = object
            .pointer("/data/content")
            .map(value_text)
            .unwrap_or_default();
        let preview = preview(&text, 120);
        if !preview.is_empty() {
            return Some(preview);
        }
    }
    None
}

fn scan_pi(root: &Path, source: &str, out: &mut Vec<Session>) {
    for group in dirs(root) {
        for child in files(&group) {
            if child.extension().and_then(|ext| ext.to_str()) == Some("jsonl")
                && file_len(&child) > 0
            {
                out.push(pi_session(&child, source, false));
            }
        }
        for nested in dirs(&group) {
            for file in files(&nested) {
                if file.extension().and_then(|ext| ext.to_str()) == Some("jsonl")
                    && file_len(&file) > 0
                {
                    out.push(pi_session(&file, source, true));
                }
            }
        }
    }
}

fn pi_session(path: &Path, source: &str, subagent: bool) -> Session {
    let header = read_pi_header(path);
    let modified = mtime(path);
    let session_id = if header.id.is_empty() {
        file_stem(path)
    } else {
        header.id
    };
    let title = if header.title.is_empty() {
        session_id.clone()
    } else {
        header.title
    };
    let updated = header
        .updated
        .or(Some(modified))
        .or(header.created)
        .unwrap_or(0.0);
    let cwd = header.cwd;
    Session {
        id: format!("{source}:{session_id}"),
        source: source.into(),
        title,
        cwd: cwd.clone(),
        model: header.model,
        agent: String::new(),
        locator: path.to_string_lossy().into_owned(),
        updated,
        bytes: file_len(path),
        noise: subagent || is_temporary(&cwd),
        fingerprint: format!("{}|{updated}", file_len(path)),
        search_key: String::new(),
    }
}

struct PiHeader {
    id: String,
    cwd: String,
    title: String,
    model: String,
    created: Option<f64>,
    updated: Option<f64>,
}

fn read_pi_header(path: &Path) -> PiHeader {
    let mut header = PiHeader {
        id: String::new(),
        cwd: String::new(),
        title: String::new(),
        model: String::new(),
        created: None,
        updated: None,
    };
    let Ok(file) = fs::File::open(path) else {
        return header;
    };
    let mut taken = 0usize;
    let mut has_title = false;
    let mut has_session = false;
    let mut has_model = false;
    for line in text_lines(file) {
        taken += line.len();
        if taken > 256 * 1024 {
            break;
        }
        let Ok(object) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        match object.get("type").and_then(|item| item.as_str()) {
            Some("title") => {
                if let Some(title) = text_at(&object, "title") {
                    header.title = title;
                    has_title = true;
                }
                header.updated = header.updated.or_else(|| time_at(&object, "updatedAt"));
            }
            Some("session") => {
                if let Some(id) = text_at(&object, "id") {
                    header.id = id;
                    has_session = true;
                }
                if let Some(cwd) = text_at(&object, "cwd") {
                    header.cwd = cwd;
                }
                header.created = header.created.or_else(|| time_at(&object, "timestamp"));
            }
            Some("model_change") => {
                if let Some(model) =
                    text_at(&object, "model").or_else(|| text_at(&object, "modelId"))
                {
                    header.model = model;
                    has_model = true;
                }
            }
            Some("message") => {
                let role = object
                    .pointer("/message/role")
                    .and_then(|item| item.as_str());
                if role == Some("user") && header.title.is_empty() {
                    let content = object
                        .pointer("/message/content")
                        .map(value_text)
                        .unwrap_or_default();
                    header.title = preview(&content, 90);
                    break;
                }
            }
            _ => {}
        }
        if has_title && has_session && has_model {
            break;
        }
    }
    header
}

fn scan_devin(root: &Path, out: &mut Vec<Session>) {
    for file in files(root) {
        if file.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let bytes = file_len(&file);
        if bytes <= 32 {
            continue;
        }
        let modified = mtime(&file);
        let (session_id, title, model, agent, created, updated) = if bytes > 1_500_000 {
            (
                file_stem(&file),
                file_stem(&file),
                String::new(),
                String::new(),
                None,
                Some(modified),
            )
        } else {
            devin_meta(&file, modified)
        };
        let updated = updated.or(created).unwrap_or(modified);
        out.push(Session {
            id: format!("devin:{session_id}"),
            source: "devin".into(),
            title: if title.is_empty() {
                session_id.clone()
            } else {
                title
            },
            cwd: String::new(),
            model,
            agent,
            locator: file.to_string_lossy().into_owned(),
            updated,
            bytes,
            noise: false,
            fingerprint: format!("{bytes}|{updated}"),
            search_key: String::new(),
        });
    }
}

fn devin_meta(
    path: &Path,
    modified: f64,
) -> (String, String, String, String, Option<f64>, Option<f64>) {
    let Ok(text) = fs::read_to_string(path) else {
        return (
            file_stem(path),
            file_stem(path),
            String::new(),
            String::new(),
            None,
            Some(modified),
        );
    };
    let Ok(object) = serde_json::from_str::<Value>(&text) else {
        return (
            file_stem(path),
            file_stem(path),
            String::new(),
            String::new(),
            None,
            Some(modified),
        );
    };
    let session_id = text_at(&object, "session_id").unwrap_or_else(|| file_stem(path));
    let model = object
        .pointer("/agent/model_name")
        .and_then(|item| item.as_str())
        .unwrap_or("")
        .to_string();
    let agent = object
        .pointer("/agent/name")
        .and_then(|item| item.as_str())
        .unwrap_or("")
        .to_string();
    let steps = object.get("steps").and_then(|item| item.as_array());
    let created = steps
        .and_then(|list| list.first())
        .and_then(|step| time_at(step, "timestamp"));
    let updated = steps
        .and_then(|list| list.last())
        .and_then(|step| time_at(step, "timestamp"));
    let mut title = String::new();
    if let Some(steps) = steps {
        for step in steps {
            if step.get("source").and_then(|item| item.as_str()) == Some("user") {
                title = preview(&text_at(step, "message").unwrap_or_default(), 90);
                if !title.is_empty() {
                    break;
                }
            }
        }
    }
    (
        session_id,
        title,
        model,
        agent,
        created,
        updated.or(Some(modified)),
    )
}

/// `~/.dsh/sessions/--<cwd>--/<id>/session.vN.jsonl[.zstd]`. The highest N is
/// the current log. v4 only; a log with no turn is skipped. Header fields come
/// from `zstd -dc` when the file is compressed, and stop once they are known.
fn scan_dsh(root: &Path, out: &mut Vec<Session>) -> u32 {
    let mut skipped = 0u32;
    for project in dirs(root) {
        for child in dirs(&project) {
            let Some(log) = dsh_log(&child) else {
                continue;
            };
            let header = dsh_header(&log);
            if header.version != Some(4) || !header.has_turn {
                skipped += 1;
                continue;
            }
            let bytes = file_len(&log);
            let updated = mtime(&log);
            let session_id = if header.id.is_empty() {
                file_name(&child)
            } else {
                header.id
            };
            out.push(Session {
                id: format!("dsh:{session_id}"),
                source: "dsh".into(),
                title: if header.title.is_empty() {
                    session_id.clone()
                } else {
                    header.title
                },
                cwd: header.cwd.clone(),
                model: header.model,
                agent: header.agent,
                locator: log.to_string_lossy().into_owned(),
                updated,
                bytes,
                noise: header.subagent || is_temporary(&header.cwd),
                fingerprint: format!("{bytes}|{updated}"),
                search_key: String::new(),
            });
        }
    }
    skipped
}

struct DshHeader {
    version: Option<i64>,
    id: String,
    cwd: String,
    title: String,
    model: String,
    agent: String,
    subagent: bool,
    has_turn: bool,
}

fn dsh_log(dir: &Path) -> Option<PathBuf> {
    let mut best: Option<(i64, PathBuf)> = None;
    for file in files(dir) {
        let name = file_name(&file);
        if !name.starts_with("session.v") || !name.contains(".jsonl") {
            continue;
        }
        let version: i64 = name
            .trim_start_matches("session.v")
            .chars()
            .take_while(|ch| ch.is_ascii_digit())
            .collect::<String>()
            .parse()
            .unwrap_or(0);
        if best.as_ref().is_none_or(|current| version > current.0) {
            best = Some((version, file));
        }
    }
    best.map(|(_, path)| path)
}

fn dsh_header(path: &Path) -> DshHeader {
    let mut header = DshHeader {
        version: None,
        id: String::new(),
        cwd: String::new(),
        title: String::new(),
        model: String::new(),
        agent: String::new(),
        subagent: false,
        has_turn: false,
    };
    let text = dsh_text(path);
    for line in text.lines() {
        let Ok(object) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match object.get("type").and_then(|item| item.as_str()) {
            Some("session") => {
                header.version = object.get("version").and_then(|item| item.as_i64());
                header.id = text_at(&object, "id").unwrap_or_default();
                header.cwd = text_at(&object, "cwd").unwrap_or_default();
                header.agent = text_at(&object, "agentPreset").unwrap_or_default();
                header.subagent = object
                    .get("delegationDepth")
                    .and_then(|item| item.as_i64())
                    .unwrap_or(0)
                    > 0;
            }
            Some("request/context") => {
                if let Some(model) = object.pointer("/data/model").and_then(|item| item.as_str()) {
                    header.model = model.to_string();
                }
            }
            Some("user/message") => {
                let kind = object
                    .pointer("/data/source/kind")
                    .and_then(|item| item.as_str());
                if kind == Some("user") && header.title.is_empty() {
                    let content = object
                        .pointer("/data/content")
                        .cloned()
                        .unwrap_or(Value::Null);
                    header.title = preview(&value_text(&content), 90);
                }
            }
            Some("turn/start") => header.has_turn = true,
            _ => {}
        }
        if header.has_turn
            && !header.title.is_empty()
            && !header.model.is_empty()
            && header.version.is_some()
        {
            break;
        }
    }
    header
}

fn dsh_text(path: &Path) -> String {
    if path.extension().and_then(|ext| ext.to_str()) == Some("zstd") {
        return zstd_first_line(path);
    }
    let Ok(file) = fs::File::open(path) else {
        return String::new();
    };
    // Up to the first turn: the list needs it to tell a real session from an
    // empty one, and nothing after it.
    let mut taken = String::new();
    for line in text_lines(file) {
        taken.push_str(&line);
        taken.push('\n');
        if line.contains("\"turn/start\"") {
            break;
        }
    }
    taken
}

/// Lines of a log. A bad byte spoils its own line, not the rest of the read.
fn text_lines(file: fs::File) -> impl Iterator<Item = String> {
    BufReader::new(file)
        .split(b'\n')
        .map_while(Result::ok)
        .map(|line| String::from_utf8_lossy(&line).into_owned())
}

/// The library list only needs the session row. `zstd` is not at a fixed path.
fn zstd_first_line(path: &Path) -> String {
    let Some(binary) = zstd_binary() else {
        return String::new();
    };
    let Ok(mut child) = std::process::Command::new(binary)
        .args(["-dc", "--"])
        .arg(path)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
    else {
        return String::new();
    };
    // Listing needs the session row plus the first turn. zstd delivers that in
    // small writes, so read until a turn row shows up, the cap is hit, or the
    // pipe goes quiet. Then stop the process instead of draining the transcript.
    let mut taken = Vec::new();
    if let Some(mut stdout) = child.stdout.take() {
        read_prefix(&mut stdout, &mut taken);
    }
    let _ = child.kill();
    let _ = child.wait();
    String::from_utf8_lossy(&taken).into_owned()
}

fn read_prefix(stdout: &mut std::process::ChildStdout, taken: &mut Vec<u8>) {
    use std::io::Read;
    let mut buf = [0u8; 8192];
    let start = std::time::Instant::now();
    loop {
        if taken.len() >= 256 * 1024 || taken.windows(12).any(|w| w == b"\"turn/start\"") {
            break;
        }
        if start.elapsed() > std::time::Duration::from_millis(1500) {
            break;
        }
        match stdout.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => taken.extend_from_slice(&buf[..n]),
            Err(_) => break,
        }
    }
}

fn zstd_binary() -> Option<String> {
    if let Some(path) = which_zstd() {
        return Some(path);
    }
    ["/opt/homebrew/bin/zstd", "/usr/local/bin/zstd"]
        .into_iter()
        .find(|candidate| Path::new(candidate).is_file())
        .map(str::to_string)
}

fn which_zstd() -> Option<String> {
    let output = std::process::Command::new("/usr/bin/which")
        .arg("zstd")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if path.is_empty() { None } else { Some(path) }
}

/// `~/.claude/projects/<encoded cwd>/<session>.jsonl`. Sidechains and
/// `subagents/` files are noise. Rows carry `sessionId`, `cwd`, `timestamp`.
fn scan_claude(root: &Path, out: &mut Vec<Session>) {
    for file in walk_files(root) {
        if file.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
            continue;
        }
        let bytes = file_len(&file);
        if bytes == 0 {
            continue;
        }
        let header = claude_header(&file);
        let folder = file_stem(&file);
        let session_id = if header.id.is_empty() {
            folder.clone()
        } else {
            header.id
        };
        let locator = file.to_string_lossy().into_owned();
        let subagent =
            header.subagent || locator.contains("/subagents/") || folder.starts_with("agent-");
        let updated = {
            let modified = mtime(&file);
            if modified > 0.0 {
                modified
            } else {
                header.created.unwrap_or(0.0)
            }
        };
        out.push(Session {
            id: format!("claude-code:{session_id}"),
            source: "claude-code".into(),
            title: if header.title.is_empty() {
                session_id.clone()
            } else {
                header.title
            },
            cwd: header.cwd.clone(),
            model: header.model,
            agent: String::new(),
            locator,
            updated,
            bytes,
            noise: subagent || is_temporary(&header.cwd),
            fingerprint: format!("{bytes}|{updated}"),
            search_key: String::new(),
        });
    }
}

#[derive(Default)]
struct ClaudeHeader {
    id: String,
    cwd: String,
    title: String,
    model: String,
    created: Option<f64>,
    subagent: bool,
}

fn claude_header(path: &Path) -> ClaudeHeader {
    let mut header = ClaudeHeader::default();
    let Ok(file) = fs::File::open(path) else {
        return header;
    };
    let mut taken = 0usize;
    let mut query = String::new();
    for line in text_lines(file) {
        taken += line.len();
        if taken > 512 * 1024 {
            break;
        }
        let Ok(object) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if header.created.is_none() {
            header.created = time_at(&object, "timestamp");
        }
        if object
            .get("isSidechain")
            .and_then(|item| item.as_bool())
            .unwrap_or(false)
        {
            header.subagent = true;
        }
        if let Some(id) = text_at(&object, "sessionId") {
            header.id = id;
        }
        if let Some(cwd) = object.get("cwd").and_then(|item| item.as_str())
            && !cwd.is_empty()
        {
            header.cwd = cwd.to_string();
        }
        match object
            .get("type")
            .and_then(|item| item.as_str())
            .unwrap_or("")
        {
            "summary" => {
                if let Some(summary) = text_at(&object, "summary") {
                    header.title = preview(&summary, 90);
                }
            }
            "assistant" => {
                let model = object
                    .pointer("/message/model")
                    .and_then(|item| item.as_str())
                    .unwrap_or("");
                if !model.is_empty() && model != "<synthetic>" {
                    header.model = model.to_string();
                }
            }
            "user"
                if query.is_empty()
                    && !object
                        .get("isMeta")
                        .and_then(|item| item.as_bool())
                        .unwrap_or(false)
                    && !object
                        .get("isCompactSummary")
                        .and_then(|item| item.as_bool())
                        .unwrap_or(false) =>
            {
                let text = match object.pointer("/message/content") {
                    Some(Value::String(text)) => text.clone(),
                    other => other.map(value_text).unwrap_or_default(),
                };
                if let Some(cleaned) = clean_query(&text) {
                    query = cleaned;
                }
            }
            _ => {}
        }
        if !header.title.is_empty() && !header.id.is_empty() && !header.model.is_empty() {
            break;
        }
    }
    if header.title.is_empty() && !query.is_empty() {
        header.title = preview(&query, 90);
    }
    header
}

/// `~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl[.zst]`. `session_meta` holds
/// the id, cwd and model; `turn_context` refreshes the model.
fn scan_codex(root: &Path, out: &mut Vec<Session>) {
    for file in walk_files(root) {
        let name = file_name(&file);
        let is_rollout = name.starts_with("rollout-")
            && (name.ends_with(".jsonl") || name.ends_with(".jsonl.zst"));
        let bytes = file_len(&file);
        if !is_rollout || bytes == 0 {
            continue;
        }
        let header = codex_header(&file);
        let folder = file_stem(&file);
        let session_id = if header.id.is_empty() {
            folder.clone()
        } else {
            header.id
        };
        let updated = mtime(&file);
        let locator = file.to_string_lossy().into_owned();
        out.push(Session {
            id: format!("codex:{session_id}"),
            source: "codex".into(),
            title: if header.title.is_empty() {
                session_id.clone()
            } else {
                header.title
            },
            cwd: header.cwd.clone(),
            model: header.model,
            agent: String::new(),
            locator,
            updated,
            bytes,
            noise: header.subagent || is_temporary(&header.cwd),
            fingerprint: format!("{bytes}|{updated}"),
            search_key: String::new(),
        });
    }
}

#[derive(Default)]
struct CodexHeader {
    id: String,
    cwd: String,
    title: String,
    model: String,
    subagent: bool,
}

fn codex_header(path: &Path) -> CodexHeader {
    let mut header = CodexHeader::default();
    let text = if path.extension().and_then(|ext| ext.to_str()) == Some("zst") {
        zstd_first_line(path)
    } else {
        prefix_text(path, 256 * 1024)
    };
    for line in text.lines() {
        let Ok(object) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let payload = object.get("payload");
        match object
            .get("type")
            .and_then(|item| item.as_str())
            .unwrap_or("")
        {
            "session_meta" => {
                let Some(payload) = payload else { continue };
                if let Some(id) = text_at(payload, "id") {
                    header.id = id;
                }
                if let Some(cwd) = payload.get("cwd").and_then(|item| item.as_str()) {
                    header.cwd = cwd.to_string();
                }
                if let Some(model) = text_at(payload, "model") {
                    header.model = model;
                }
                if payload
                    .get("source")
                    .and_then(|item| item.as_object())
                    .is_some_and(|source| {
                        source.contains_key("subagent") || source.contains_key("parent_session_id")
                    })
                {
                    header.subagent = true;
                }
            }
            "turn_context" => {
                if let Some(model) = payload.and_then(|payload| text_at(payload, "model")) {
                    header.model = model;
                }
            }
            "response_item"
                if header.title.is_empty()
                    && payload
                        .and_then(|payload| text_at(payload, "type"))
                        .as_deref()
                        == Some("message")
                    && payload
                        .and_then(|payload| text_at(payload, "role"))
                        .as_deref()
                        == Some("user") =>
            {
                let text = payload
                    .and_then(|payload| payload.get("content"))
                    .map(value_text)
                    .unwrap_or_default();
                if let Some(cleaned) = clean_query(&text) {
                    header.title = preview(&cleaned, 90);
                }
            }
            _ => {}
        }
        if !header.id.is_empty() && !header.title.is_empty() && !header.model.is_empty() {
            break;
        }
    }
    header
}

/// `~/.cursor/projects/<encoded cwd>/agent-transcripts/<id>/<id>.jsonl`. The
/// transcript has no clock, model or title, so the title comes from the first
/// user message and the time from the file.
fn scan_cursor(root: &Path, out: &mut Vec<Session>) {
    for project in dirs(root) {
        let transcripts = project.join("agent-transcripts");
        if !transcripts.is_dir() {
            continue;
        }
        let cwd = decode_project(&file_name(&project));
        for file in walk_files(&transcripts) {
            if file.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
                continue;
            }
            let bytes = file_len(&file);
            if bytes == 0 {
                continue;
            }
            let folder = file_stem(&file);
            let title = cursor_title(&file).unwrap_or_else(|| folder.clone());
            let locator = file.to_string_lossy().into_owned();
            let updated = mtime(&file);
            let subagent = locator.contains("/subagents/") || folder.starts_with("agent-");
            out.push(Session {
                id: format!("cursor:{folder}"),
                source: "cursor".into(),
                title,
                cwd: cwd.clone(),
                model: String::new(),
                agent: String::new(),
                locator,
                updated,
                bytes,
                noise: subagent || is_temporary(&cwd),
                fingerprint: format!("{bytes}|{updated}"),
                search_key: String::new(),
            });
        }
    }
}

fn cursor_title(path: &Path) -> Option<String> {
    let Ok(file) = fs::File::open(path) else {
        return None;
    };
    let mut taken = 0usize;
    for line in text_lines(file) {
        taken += line.len();
        if taken > 512 * 1024 {
            break;
        }
        let Ok(object) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if object.get("role").and_then(|item| item.as_str()) != Some("user") {
            continue;
        }
        let text = object
            .pointer("/message/content")
            .map(value_text)
            .unwrap_or_default();
        if let Some(cleaned) = clean_query(&text) {
            return Some(preview(&cleaned, 90));
        }
    }
    None
}

fn decode_project(name: &str) -> String {
    if name.is_empty() {
        String::new()
    } else {
        format!("/{}", name.replace('-', "/"))
    }
}

fn prefix_text(path: &Path, limit: usize) -> String {
    let Ok(file) = fs::File::open(path) else {
        return String::new();
    };
    let mut taken = Vec::new();
    use std::io::Read;
    let _ = BufReader::new(file)
        .take(limit as u64)
        .read_to_end(&mut taken);
    String::from_utf8_lossy(&taken).into_owned()
}

fn clean_query(text: &str) -> Option<String> {
    let mut rest = text.to_string();
    for (open, close) in [
        ("<environment_context>", "</environment_context>"),
        ("<user_instructions>", "</user_instructions>"),
        ("<permissions instructions>", "</permissions instructions>"),
        ("<system-reminder>", "</system-reminder>"),
        ("<command-message>", "</command-message>"),
    ] {
        while let Some(start) = rest.find(open) {
            let after = start + open.len();
            let Some(offset) = rest[after..].find(close) else {
                break;
            };
            let end = after + offset + close.len();
            rest.replace_range(start..end, " ");
        }
    }
    let trimmed = rest.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("<command-name>")
        || trimmed.starts_with("<local-command")
        || trimmed.starts_with("<bash-input>")
        || trimmed.starts_with("Caveat: The messages below were generated")
    {
        return None;
    }
    Some(trimmed.to_string())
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

pub fn is_temporary(cwd: &str) -> bool {
    cwd.starts_with("/tmp")
        || cwd.starts_with("/private/tmp")
        || cwd.starts_with("/var/folders")
        || cwd.starts_with("/private/var/folders")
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

fn preview(text: &str, limit: usize) -> String {
    let trimmed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if trimmed.chars().count() <= limit {
        trimmed
    } else {
        trimmed.chars().take(limit).collect::<String>() + "…"
    }
}

fn value_text(value: &Value) -> String {
    if let Some(text) = value.as_str() {
        return text.to_string();
    }
    let Some(parts) = value.as_array() else {
        return String::new();
    };
    parts
        .iter()
        .filter_map(|part| part.get("text").and_then(|item| item.as_str()))
        .collect::<Vec<_>>()
        .join(" ")
}

fn text_at(value: &Value, key: &str) -> Option<String> {
    let text = value.get(key)?.as_str()?.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

fn time_at(value: &Value, key: &str) -> Option<f64> {
    unix_rfc3339(value.get(key)?.as_str()?)
}

fn unix_rfc3339(text: &str) -> Option<f64> {
    let text = text.trim();
    if text.len() < 19 {
        return None;
    }
    let year: i32 = text.get(0..4)?.parse().ok()?;
    let month: u32 = text.get(5..7)?.parse().ok()?;
    let day: u32 = text.get(8..10)?.parse().ok()?;
    let hour: u32 = text.get(11..13)?.parse().ok()?;
    let minute: u32 = text.get(14..16)?.parse().ok()?;
    let second: u32 = text.get(17..19)?.parse().ok()?;
    let mut fraction = 0.0;
    let mut rest = &text[19..];
    if let Some(stripped) = rest.strip_prefix('.') {
        let digits: String = stripped
            .chars()
            .take_while(|ch| ch.is_ascii_digit())
            .collect();
        if !digits.is_empty() {
            fraction = format!("0.{digits}").parse().unwrap_or(0.0);
            rest = &stripped[digits.len()..];
        }
    }
    let offset = if rest.starts_with('Z') || rest.is_empty() {
        0
    } else if rest.starts_with('+') || rest.starts_with('-') {
        let sign = if rest.starts_with('-') { -1 } else { 1 };
        let hours: i32 = rest.get(1..3)?.parse().ok()?;
        let minutes: i32 = rest
            .get(4..6)
            .and_then(|text| text.parse().ok())
            .unwrap_or(0);
        sign * (hours * 3600 + minutes * 60)
    } else {
        return None;
    };
    let days = days_from_civil(year, month, day)?;
    Some(
        days as f64 * 86_400.0
            + hour as f64 * 3600.0
            + minute as f64 * 60.0
            + second as f64
            + fraction
            - offset as f64,
    )
}

fn days_from_civil(year: i32, month: u32, day: u32) -> Option<i64> {
    if !(1..=12).contains(&month) || day == 0 || day > 31 {
        return None;
    }
    let year = year as i64 - if month <= 2 { 1 } else { 0 };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = (year - era * 400) as u64;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp as u64 + 2) / 5 + day as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe as i64 - 719_468)
}

fn dirs(path: &Path) -> Vec<PathBuf> {
    entries(path)
        .into_iter()
        .filter(|path| path.is_dir())
        .collect()
}

fn files(path: &Path) -> Vec<PathBuf> {
    entries(path)
        .into_iter()
        .filter(|path| path.is_file())
        .collect()
}

fn entries(path: &Path) -> Vec<PathBuf> {
    let Ok(read) = fs::read_dir(path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in read.flatten() {
        let path = entry.path();
        if path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with('.'))
        {
            continue;
        }
        out.push(path);
    }
    out
}

fn file_len(path: &Path) -> u64 {
    fs::metadata(path).map(|meta| meta.len()).unwrap_or(0)
}

fn mtime(path: &Path) -> f64 {
    fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("")
        .to_string()
}

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("")
        .to_string()
}

#[derive(Deserialize)]
struct Envelope {
    version: i32,
    #[serde(default)]
    items: Vec<RawDigest>,
}

#[derive(Deserialize)]
struct RawDigest {
    id: String,
    #[serde(default)]
    skills: Vec<RawNamed>,
    #[serde(default)]
    mcp: Vec<RawNamed>,
    #[serde(default)]
    standing: Vec<RawSlice>,
    #[serde(default, rename = "contextPercent")]
    context_percent: Option<f64>,
}

#[derive(Deserialize)]
struct RawNamed {
    #[serde(default)]
    name: String,
    #[serde(default)]
    bytes: i64,
    #[serde(default)]
    detail: String,
}

#[derive(Deserialize)]
struct RawSlice {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    bytes: i64,
}

#[allow(dead_code)]
fn _epoch() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporary_paths_and_timestamps() {
        assert!(is_temporary("/tmp/job"));
        assert!(is_temporary("/private/var/folders/ab"));
        assert!(!is_temporary("/Users/me/project"));
        let unix = unix_rfc3339("1970-01-01T00:00:00Z").unwrap();
        assert!(unix.abs() < 0.001);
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
}
