use crate::json::compact_len;
use crate::models::*;
use crate::order::StableOrder;
use crate::text::*;
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Cursor writes a bare `{role, message}` JSONL per conversation plus a project
/// cache of MCP servers. The transcript has no clock, token count, tool result,
/// model or system prompt; the tracking database adds title, model and update
/// time when it has them.
pub struct CursorAnalyzer;

const CAP: i64 = 48 * 1024 * 1024;

impl CursorAnalyzer {
    pub fn report(reference: &SessionRef) -> SessionReport {
        let path = Path::new(&reference.locator);
        let (text, truncated) = read_text(path, CAP);
        if text.is_empty() && !path.exists() {
            return SessionReport::empty(
                reference.clone(),
                "Could not read the Cursor transcript.",
            );
        }
        analyze(reference, &text, truncated)
    }
}

fn analyze(reference: &SessionRef, text: &str, truncated: bool) -> SessionReport {
    let mut transcript: HashMap<SliceKind, i64> = HashMap::new();
    let mut tools: HashMap<String, ToolMeasure> = HashMap::new();
    let mut skills: Vec<SkillMeasure> = Vec::new();
    let mut turns: Vec<TurnMeasure> = Vec::new();
    let mut trajectory: Vec<TrajectoryEntry> = Vec::new();
    let mut turn_index = 0i64;
    let mut user_bytes = 0i64;
    let mut reply_bytes = 0i64;
    let mut in_turn = false;
    let mut open_preview = String::new();
    let mut called_servers: HashMap<String, Vec<String>> = HashMap::new();

    for line in text.split('\n') {
        let Some(Value::Object(object)) = JsonFile::line_object(line) else {
            continue;
        };
        let role = object.get("role").and_then(Value::as_str).unwrap_or("");
        let Some(message) = object.get("message").and_then(Value::as_object) else {
            continue;
        };
        let parts = message
            .get("content")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        match role {
            "user" => {
                let text = parts
                    .iter()
                    .filter_map(|part| part.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join("\n");
                let bytes = text.len() as i64;
                if let Some(cleaned) = clean_query(&text) {
                    if in_turn {
                        close_turn(
                            &mut turns,
                            turn_index,
                            &open_preview,
                            user_bytes,
                            reply_bytes,
                        );
                    }
                    turn_index += 1;
                    open_preview = preview(&cleaned, 140);
                    let index = add_entry(
                        &mut trajectory,
                        None,
                        turn_index,
                        "user",
                        preview(&cleaned, 80),
                    );
                    trajectory[index].bytes = bytes;
                    user_bytes = bytes;
                    reply_bytes = 0;
                    in_turn = true;
                }
                *transcript.entry(SliceKind::User).or_insert(0) += bytes;
            }
            "assistant" => {
                for part in parts {
                    match part.get("type").and_then(Value::as_str).unwrap_or("") {
                        "text" => {
                            let text = part.get("text").and_then(Value::as_str).unwrap_or("");
                            let bytes = text.len() as i64;
                            *transcript.entry(SliceKind::Assistant).or_insert(0) += bytes;
                            reply_bytes += bytes;
                            if !text.is_empty() {
                                let index = add_entry(
                                    &mut trajectory,
                                    None,
                                    turn_index.max(1),
                                    "assistant",
                                    preview(text, 80),
                                );
                                trajectory[index].bytes = bytes;
                            }
                        }
                        "thinking" => {
                            let text = part
                                .get("thinking")
                                .and_then(Value::as_str)
                                .or_else(|| part.get("text").and_then(Value::as_str))
                                .unwrap_or("");
                            let bytes = text.len() as i64;
                            *transcript.entry(SliceKind::Reasoning).or_insert(0) += bytes;
                            reply_bytes += bytes;
                            if bytes > 0 {
                                let index = add_entry(
                                    &mut trajectory,
                                    None,
                                    turn_index.max(1),
                                    "reasoning",
                                    "reasoning",
                                );
                                trajectory[index].bytes = bytes;
                            }
                        }
                        "tool_use" => {
                            let name = part.get("name").and_then(Value::as_str).unwrap_or("tool");
                            let input = part.get("input");
                            let args = input
                                .filter(|value| value.is_object())
                                .map(compact_len)
                                .unwrap_or(0);
                            let (recorded_name, label, server, called) = cursor_tool(name, input);
                            if let (Some(server), Some(called)) = (server, called) {
                                let row = called_servers.entry(server).or_default();
                                if !row.contains(&called) {
                                    row.push(called);
                                }
                            }
                            let row = tools
                                .entry(recorded_name.clone())
                                .or_insert_with(|| ToolMeasure::new(&recorded_name));
                            row.calls += 1;
                            let index = add_entry(
                                &mut trajectory,
                                None,
                                turn_index.max(1),
                                if TrailLabel::is_subagent(name) {
                                    "subagent"
                                } else {
                                    "tool"
                                },
                                label,
                            );
                            trajectory[index].bytes = args;
                            note_skills(input, &mut skills);
                            let text = input.map(compact_json_lossy).unwrap_or_default();
                            for path in skill_paths(&text) {
                                if let Some(skill) = skill_name(&path) {
                                    note_read(&mut skills, &skill, Some(path));
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    if in_turn {
        close_turn(
            &mut turns,
            turn_index,
            &open_preview,
            user_bytes,
            reply_bytes,
        );
    }

    let mut mcp = cursor_mcp(reference, &called_servers);
    mcp.sort_by(|left, right| {
        right
            .catalog_bytes
            .cmp(&left.catalog_bytes)
            .then_with(|| left.name.cmp(&right.name))
    });
    let mut notes = vec![
        "Cursor transcripts record only role and content: no timestamps, tool results, model, token counts or system prompt.".to_string(),
        "MCP servers come from the project cache under mcps/; the skill table lists the SKILL.md files the agent read.".to_string(),
    ];
    if truncated {
        notes.push("The file is longer than 48 MB and was not read in full.".to_string());
    }
    SessionReport {
        reference: reference.clone(),
        standing: Vec::new(),
        transcript: Slice::pack(&transcript),
        sections: Vec::new(),
        skills,
        mcp,
        tools: StableOrder::tools_by_calls(tools.into_values()),
        turns,
        trajectory,
        heavy: StableOrder::heavy(Vec::new(), 5),
        steering: Vec::new(),
        context_percent: None,
        context_window: None,
        prompt_tokens: None,
        notes,
        truncated,
    }
}

fn close_turn(
    turns: &mut Vec<TurnMeasure>,
    index: i64,
    preview: &str,
    user_bytes: i64,
    reply_bytes: i64,
) {
    turns.push(TurnMeasure {
        index,
        preview: preview.to_string(),
        user_bytes,
        reply_bytes,
    });
}

/// A Cursor tool call is either native (`Read`, `Shell`) or a dynamic call whose
/// namespace names an MCP server (`cursor` is the built-in tool namespace).
fn cursor_tool(
    name: &str,
    input: Option<&Value>,
) -> (String, String, Option<String>, Option<String>) {
    if name == "CallDynamicTool" {
        if let Some(input) = input.and_then(Value::as_object) {
            let namespace = input
                .get("namespace")
                .and_then(Value::as_str)
                .unwrap_or("cursor");
            let tool = input
                .get("toolName")
                .and_then(Value::as_str)
                .unwrap_or("tool");
            if namespace != "cursor" && !namespace.is_empty() {
                return (
                    format!("mcp__{namespace}__{tool}"),
                    format!("mcp · {namespace}/{tool}"),
                    Some(namespace.to_string()),
                    Some(tool.to_string()),
                );
            }
            return (tool.to_string(), format!("cursor · {tool}"), None, None);
        }
        return (name.to_string(), name.to_string(), None, None);
    }
    if name == "GetDynamicTools" {
        if let Some(input) = input.and_then(Value::as_object) {
            if let Some(namespace) = input.get("namespace").and_then(Value::as_str) {
                if namespace != "cursor" && !namespace.is_empty() {
                    return (
                        name.to_string(),
                        format!("tools · {namespace}"),
                        Some(namespace.to_string()),
                        None,
                    );
                }
            }
        }
    }
    let label = TrailLabel::tool(name, input, None);
    (name.to_string(), label, None, None)
}

fn note_skills(input: Option<&Value>, skills: &mut Vec<SkillMeasure>) {
    let Some(input) = input.and_then(Value::as_object) else {
        return;
    };
    if let Some(skill) = input.get("skill").and_then(Value::as_str) {
        note_read(skills, skill, None);
    }
}

fn note_read(skills: &mut Vec<SkillMeasure>, name: &str, path: Option<String>) {
    if let Some(index) = skills.iter().position(|skill| skill.name == name) {
        skills[index].read_count += 1;
        if skills[index].path.is_none() {
            skills[index].path = path;
        }
        if skills[index].disk_bytes.is_none() {
            skills[index].disk_bytes = SkillFiles::disk_bytes(skills[index].path.as_deref());
        }
        return;
    }
    skills.push(SkillMeasure {
        name: name.to_string(),
        catalog_bytes: 0,
        summary: String::new(),
        origin: skill_origin(path.as_deref()).to_string(),
        disk_bytes: SkillFiles::disk_bytes(path.as_deref()),
        path,
        read_count: 1,
    });
}

fn compact_json_lossy(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// The project directory caches one directory per MCP server, one JSON file per tool.
fn cursor_mcp(reference: &SessionRef, called: &HashMap<String, Vec<String>>) -> Vec<McpMeasure> {
    let mut servers: HashMap<String, McpMeasure> = HashMap::new();
    if let Some(project) = cursor_project_dir(&reference.locator) {
        let mcps = project.join("mcps");
        for entry in read_entries(&mcps) {
            if !entry.is_dir() {
                continue;
            }
            let name = entry
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            let mut tools: Vec<String> = Vec::new();
            let mut bytes = 0i64;
            for tool in read_entries(&entry.join("tools")) {
                let Some(file_name) = tool
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                else {
                    continue;
                };
                if !file_name.ends_with(".json") {
                    continue;
                }
                let stem = &file_name[..file_name.len() - 5];
                let mut tool_name = stem.to_string();
                if let Some(Value::Object(object)) = JsonFile::object(&tool, 1024 * 1024) {
                    if let Some(name) = object.get("name").and_then(Value::as_str) {
                        if !name.is_empty() {
                            tool_name = name.to_string();
                        }
                    }
                }
                tools.push(tool_name);
                bytes += file_size(&tool);
            }
            tools.sort();
            tools.dedup();
            servers.insert(
                name.clone(),
                McpMeasure {
                    name,
                    catalog_bytes: bytes,
                    tool_count: Some(tools.len() as i64),
                    status: "cached".into(),
                    tools,
                    blurb: String::new(),
                },
            );
        }
    }
    for (server, tools) in called {
        let entry = servers.entry(server.clone()).or_insert_with(|| McpMeasure {
            name: server.clone(),
            catalog_bytes: 0,
            tool_count: None,
            status: "called".into(),
            tools: Vec::new(),
            blurb: String::new(),
        });
        if entry.status != "cached" {
            entry.status = "called".into();
        }
        for tool in tools {
            if !entry.tools.contains(tool) {
                entry.tools.push(tool.clone());
            }
        }
        entry.tools.sort();
        if entry.status == "called" {
            entry.tool_count = Some(entry.tools.len() as i64);
        }
    }
    servers.into_values().collect()
}

fn cursor_project_dir(locator: &str) -> Option<PathBuf> {
    let file = Path::new(locator);
    let session = file.parent()?;
    let transcripts = session.parent()?;
    let project = transcripts.parent()?;
    Some(project.to_path_buf())
}

fn read_entries(path: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(path) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|entry| {
            entry
                .file_name()
                .map(|name| !name.to_string_lossy().starts_with('.'))
                .unwrap_or(false)
        })
        .collect()
}

#[derive(Clone, Debug, Default)]
pub struct CursorSummary {
    pub title: Option<String>,
    pub model: Option<String>,
    pub updated: Option<DateTime<Utc>>,
}

/// `ai-tracking/ai-code-tracking.db` is optional and often empty or locked.
pub fn summaries(root: &Path) -> HashMap<String, CursorSummary> {
    let mut map: HashMap<String, CursorSummary> = HashMap::new();
    let db = root.join("ai-tracking/ai-code-tracking.db");
    if !db.exists() {
        return map;
    }
    let Ok(connection) =
        rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
    else {
        return map;
    };
    let Ok(mut statement) = connection
        .prepare("select conversationId, title, model, updatedAt from conversation_summaries")
    else {
        return map;
    };
    let Ok(rows) = statement.query_map([], |row| {
        let id: String = row.get(0)?;
        let title: Option<String> = row.get(1)?;
        let model: Option<String> = row.get(2)?;
        let updated: Option<i64> = row.get(3)?;
        Ok((id, title, model, updated))
    }) else {
        return map;
    };
    for row in rows.flatten() {
        let (id, title, model, updated) = row;
        map.insert(
            id,
            CursorSummary {
                title: title.filter(|text| !text.trim().is_empty()),
                model: model.filter(|text| !text.trim().is_empty()),
                updated: updated.and_then(|value| {
                    if value > 1_000_000_000_000 {
                        DateTime::<Utc>::from_timestamp_millis(value)
                    } else {
                        DateTime::<Utc>::from_timestamp(value, 0)
                    }
                }),
            },
        );
    }
    map
}
