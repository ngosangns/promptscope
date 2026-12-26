use crate::json::{compact_len, content_text, count};
use crate::models::*;
use crate::order::StableOrder;
use crate::text::*;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::path::Path;

/// Claude Code writes one JSONL per session. It records every message, tool call
/// and tool result with a timestamp and the provider usage, but not the system
/// prompt, CLAUDE.md, the context window or the tool schemas.
pub struct ClaudeAnalyzer;

const CAP: i64 = 64 * 1024 * 1024;

impl ClaudeAnalyzer {
    pub fn report(reference: &SessionRef) -> SessionReport {
        let path = Path::new(&reference.locator);
        let (text, truncated) = read_text(path, CAP);
        if text.is_empty() && !path.exists() {
            return SessionReport::empty(
                reference.clone(),
                "Could not read the Claude Code transcript.",
            );
        }
        analyze(reference, &text, truncated)
    }
}

fn analyze(reference: &SessionRef, text: &str, truncated: bool) -> SessionReport {
    let mut standing: HashMap<SliceKind, i64> = HashMap::new();
    let mut transcript: HashMap<SliceKind, i64> = HashMap::new();
    let mut tools: HashMap<String, ToolMeasure> = HashMap::new();
    let mut skills: Vec<SkillMeasure> = Vec::new();
    let mut heavy: Vec<(String, i64)> = Vec::new();
    let mut turns: Vec<TurnMeasure> = Vec::new();
    let mut trajectory: Vec<TrajectoryEntry> = Vec::new();
    let mut call_entries: HashMap<String, usize> = HashMap::new();
    let mut call_names: HashMap<String, String> = HashMap::new();
    let mut last_compaction: Option<usize> = None;
    let mut turn_index = 0i64;
    let mut user_bytes = 0i64;
    let mut reply_bytes = 0i64;
    let mut in_turn = false;
    let mut open_preview = String::new();
    let mut prompt_tokens: Option<i64> = None;
    // A subagent's rows can sit in the main transcript; its prompt is another one.
    let mut main_tokens: Option<i64> = None;
    let mut model: Option<String> = None;
    let mut subagent = false;
    let mut saw_summary = false;

    for line in text.split('\n') {
        let Some(Value::Object(object)) = JsonFile::line_object(line) else {
            continue;
        };
        let kind = object.get("type").and_then(Value::as_str).unwrap_or("");
        let at = clock_millis(object.get("timestamp"));
        let sidechain = object
            .get("isSidechain")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        subagent |= sidechain;
        match kind {
            "user" => {
                let Some(message) = object.get("message").and_then(Value::as_object) else {
                    continue;
                };
                let is_meta = object
                    .get("isMeta")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let compact_summary = object
                    .get("isCompactSummary")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let mut text_bytes = 0i64;
                let mut query = String::new();
                match message.get("content") {
                    Some(Value::Array(parts)) => {
                        for part in parts {
                            match part.get("type").and_then(Value::as_str).unwrap_or("") {
                                "tool_result" => {
                                    let body = content_text(part.get("content"));
                                    let size = body.len() as i64;
                                    let failed = part
                                        .get("is_error")
                                        .and_then(Value::as_bool)
                                        .unwrap_or(false);
                                    *transcript.entry(SliceKind::ToolResult).or_insert(0) += size;
                                    reply_bytes += size;
                                    if size > 0 {
                                        let name = part
                                            .get("tool_use_id")
                                            .and_then(Value::as_str)
                                            .and_then(|id| call_names.get(id).cloned())
                                            .unwrap_or_else(|| "tool".to_string());
                                        tools
                                            .entry(name.clone())
                                            .or_insert_with(|| ToolMeasure::new(&name))
                                            .result_bytes += size;
                                        heavy.push((name, size));
                                    }
                                    if let Some(id) =
                                        part.get("tool_use_id").and_then(Value::as_str)
                                    {
                                        close_entry(
                                            &mut trajectory,
                                            call_entries.get(id).copied(),
                                            at,
                                            size,
                                            failed,
                                        );
                                    }
                                }
                                "text" => {
                                    let part_text =
                                        part.get("text").and_then(Value::as_str).unwrap_or("");
                                    text_bytes += part_text.len() as i64;
                                    if !part_text.is_empty() {
                                        if !query.is_empty() {
                                            query.push('\n');
                                        }
                                        query.push_str(part_text);
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    Some(Value::String(content)) => {
                        text_bytes = content.len() as i64;
                        query = content.clone();
                    }
                    _ => {}
                }
                if compact_summary {
                    saw_summary = true;
                    *standing.entry(SliceKind::Other).or_insert(0) += text_bytes;
                    if let Some(index) = last_compaction {
                        if index < trajectory.len() {
                            trajectory[index].bytes += text_bytes;
                        }
                    }
                    continue;
                }
                if is_meta {
                    *standing.entry(SliceKind::Other).or_insert(0) += text_bytes;
                    continue;
                }
                *transcript.entry(SliceKind::User).or_insert(0) += text_bytes;
                let Some(cleaned) = clean_query(&query) else {
                    continue;
                };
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
                    at,
                    turn_index,
                    "user",
                    preview(&cleaned, 80),
                );
                trajectory[index].bytes = query.len() as i64;
                user_bytes = query.len() as i64;
                reply_bytes = 0;
                in_turn = true;
            }
            "assistant" => {
                let Some(message) = object.get("message").and_then(Value::as_object) else {
                    continue;
                };
                if message.get("model").and_then(Value::as_str).is_some() {
                    model = message
                        .get("model")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                }
                let usage = message
                    .get("usage")
                    .and_then(Value::as_object)
                    .or_else(|| object.get("usage").and_then(Value::as_object));
                if let Some(until) = usage_input(usage) {
                    prompt_tokens = Some(until);
                    if !sidechain {
                        main_tokens = prompt_tokens;
                    }
                }
                let parts = message
                    .get("content")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                for part in parts {
                    match part.get("type").and_then(Value::as_str).unwrap_or("") {
                        "text" => {
                            let body = part.get("text").and_then(Value::as_str).unwrap_or("");
                            let bytes = body.len() as i64;
                            *transcript.entry(SliceKind::Assistant).or_insert(0) += bytes;
                            reply_bytes += bytes;
                            if !body.is_empty() {
                                let index = add_entry(
                                    &mut trajectory,
                                    at,
                                    turn_index.max(1),
                                    "assistant",
                                    preview(body, 80),
                                );
                                trajectory[index].bytes = bytes;
                                trajectory[index].tokens = prompt_tokens;
                            }
                        }
                        "thinking" => {
                            let body = part
                                .get("thinking")
                                .and_then(Value::as_str)
                                .or_else(|| part.get("text").and_then(Value::as_str))
                                .unwrap_or("");
                            let bytes = body.len() as i64;
                            *transcript.entry(SliceKind::Reasoning).or_insert(0) += bytes;
                            reply_bytes += bytes;
                            if bytes > 0 {
                                let index = add_entry(
                                    &mut trajectory,
                                    at,
                                    turn_index.max(1),
                                    "reasoning",
                                    "reasoning",
                                );
                                trajectory[index].bytes = bytes;
                                trajectory[index].tokens = prompt_tokens;
                            }
                        }
                        "tool_use" => {
                            let name = part.get("name").and_then(Value::as_str).unwrap_or("tool");
                            let id = part.get("id").and_then(Value::as_str).unwrap_or("");
                            let input = part.get("input");
                            let args = input
                                .filter(|value| value.is_object())
                                .map(compact_len)
                                .unwrap_or(0);
                            let row = tools
                                .entry(name.to_string())
                                .or_insert_with(|| ToolMeasure::new(name));
                            row.calls += 1;
                            let label = if let Some((server, tool)) = mcp_parts(name) {
                                format!("mcp · {server}/{tool}")
                            } else {
                                TrailLabel::tool(name, input, None)
                            };
                            let index = add_entry(
                                &mut trajectory,
                                at,
                                turn_index.max(1),
                                if TrailLabel::is_subagent(name) {
                                    "subagent"
                                } else {
                                    "tool"
                                },
                                label,
                            );
                            trajectory[index].bytes = args;
                            trajectory[index].tokens = prompt_tokens;
                            if !id.is_empty() {
                                call_entries.insert(id.to_string(), index);
                                call_names.insert(id.to_string(), name.to_string());
                            }
                            note_skills(name, input, &mut skills);
                        }
                        _ => {}
                    }
                }
            }
            "system" => {
                let subtype = object.get("subtype").and_then(Value::as_str).unwrap_or("");
                if subtype == "compact_boundary" {
                    let hidden = object
                        .get("compactMetadata")
                        .and_then(Value::as_object)
                        .and_then(|meta| count(meta.get("preTokens")));
                    let label = hidden
                        .map(|tokens| format!("compaction · {tokens} tokens"))
                        .unwrap_or_else(|| "compaction".to_string());
                    let index =
                        add_entry(&mut trajectory, at, turn_index.max(1), "compaction", label);
                    last_compaction = Some(index);
                } else if subtype.contains("error") {
                    let message = object
                        .get("error")
                        .and_then(Value::as_str)
                        .or_else(|| object.get("message").and_then(Value::as_str))
                        .unwrap_or("");
                    let index = add_entry(
                        &mut trajectory,
                        at,
                        turn_index.max(1),
                        "error",
                        format!("request failed · {}", preview(message, 70)),
                    );
                    trajectory[index].failed = true;
                } else if subtype.contains("hook") {
                    add_entry(
                        &mut trajectory,
                        at,
                        turn_index.max(1),
                        "notice",
                        format!("hook · {subtype}"),
                    );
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

    let mcp = mcp_servers_from_tools(&tools);
    let mut notes = vec![
        "Claude Code does not record the system prompt, CLAUDE.md, the context window or the tool schemas. Injected meta messages are under Other.".to_string(),
        "Input tokens are input + cache read + cache creation of the last assistant message, not byte/4.".to_string(),
        "The skill table lists the SKILL.md files the agent read. MCP servers come from mcp__server__tool calls.".to_string(),
    ];
    if subagent {
        notes.push("This transcript holds sidechain (subagent) rows.".to_string());
    }
    if saw_summary {
        notes.push("After a compaction the summary lives in a user message marked isCompactSummary; it is counted under Other.".to_string());
    }
    if truncated {
        notes.push("The file is longer than 64 MB and was not read in full.".to_string());
    }
    let mut report_reference = reference.clone();
    if report_reference.model.is_none() {
        report_reference.model = model;
    }
    let ranked = StableOrder::heavy(heavy, 5);
    SessionReport {
        reference: report_reference,
        standing: Slice::pack(&standing),
        transcript: Slice::pack(&transcript),
        sections: Vec::new(),
        skills,
        mcp,
        tools: StableOrder::tools_by_calls(tools.into_values()),
        turns,
        trajectory,
        heavy: ranked,
        steering: Vec::new(),
        context_percent: None,
        context_window: None,
        prompt_tokens: main_tokens.or(prompt_tokens),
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

/// Claude bills the cached prefix apart but it is still the prompt the model saw.
fn usage_input(usage: Option<&Map<String, Value>>) -> Option<i64> {
    let usage = usage?;
    let total = count(usage.get("input_tokens")).unwrap_or(0)
        + count(usage.get("cache_creation_input_tokens")).unwrap_or(0)
        + count(usage.get("cache_read_input_tokens")).unwrap_or(0);
    (total > 0).then_some(total)
}

pub(crate) fn note_skills(name: &str, input: Option<&Value>, skills: &mut Vec<SkillMeasure>) {
    if name == "Skill" {
        if let Some(input) = input.and_then(Value::as_object) {
            let skill = input
                .get("skill")
                .and_then(Value::as_str)
                .or_else(|| input.get("name").and_then(Value::as_str))
                .unwrap_or("");
            if !skill.is_empty() {
                note_read(skills, skill, None);
            }
        }
    }
    let text = input
        .filter(|value| value.is_object())
        .and_then(|value| serde_json::to_string(value).ok())
        .unwrap_or_default();
    for path in skill_paths(&text) {
        if let Some(skill) = skill_name(&path) {
            note_read(skills, &skill, Some(path));
        }
    }
}

pub(crate) fn note_read(skills: &mut Vec<SkillMeasure>, name: &str, path: Option<String>) {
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

pub(crate) fn mcp_parts(name: &str) -> Option<(String, String)> {
    let rest = name.strip_prefix("mcp__")?;
    let end = rest.find("__")?;
    let server = &rest[..end];
    let tool = &rest[end + 2..];
    if server.is_empty() || tool.is_empty() {
        return None;
    }
    Some((server.to_string(), tool.to_string()))
}

pub(crate) fn mcp_servers_from_tools(tools: &HashMap<String, ToolMeasure>) -> Vec<McpMeasure> {
    let mut grouped: HashMap<String, Vec<String>> = HashMap::new();
    for name in tools.keys() {
        if let Some((server, tool)) = mcp_parts(name) {
            grouped.entry(server).or_default().push(tool);
        }
    }
    let mut servers: Vec<McpMeasure> = grouped
        .into_iter()
        .map(|(server, mut tools)| {
            tools.sort();
            McpMeasure {
                name: server,
                catalog_bytes: 0,
                tool_count: Some(tools.len() as i64),
                status: "called".into(),
                tools,
                blurb: String::new(),
            }
        })
        .collect();
    servers.sort_by(|left, right| left.name.cmp(&right.name));
    servers
}
