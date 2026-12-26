use crate::json::{compact_len, content_text, count};
use crate::models::*;
use crate::order::StableOrder;
use crate::text::*;
use crate::zstd::{LogText, ZstdCommand};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Codex writes a rollout JSONL (sometimes `.zst`). The system prompt is the
/// `session_meta.instructions`, the model and context window come from
/// `turn_context` and `token_count`, and every response item is stamped.
pub struct CodexAnalyzer;

const CAP: i64 = 96 * 1024 * 1024;

impl CodexAnalyzer {
    pub fn report(reference: &SessionRef) -> SessionReport {
        let path = Path::new(&reference.locator);
        let Some(log) = CodexLog::text(path) else {
            return SessionReport::empty(
                reference.clone(),
                "Could not read or decompress the Codex rollout.",
            );
        };
        analyze(reference, &log)
    }
}

fn analyze(reference: &SessionRef, log: &LogText) -> SessionReport {
    let mut standing: HashMap<SliceKind, i64> = HashMap::new();
    let mut transcript: HashMap<SliceKind, i64> = HashMap::new();
    let mut tools: HashMap<String, ToolMeasure> = HashMap::new();
    let mut skills: Vec<SkillMeasure> = Vec::new();
    let mut heavy: Vec<(String, i64)> = Vec::new();
    let mut turns: Vec<TurnMeasure> = Vec::new();
    let mut trajectory: Vec<TrajectoryEntry> = Vec::new();
    let mut call_entries: HashMap<String, usize> = HashMap::new();
    let mut call_names: HashMap<String, String> = HashMap::new();
    let mut seen_results: HashSet<String> = HashSet::new();
    let mut turn_index = 0i64;
    let mut user_bytes = 0i64;
    let mut reply_bytes = 0i64;
    let mut in_turn = false;
    let mut open_preview = String::new();
    let mut prompt_tokens: Option<i64> = None;
    let mut context_window: Option<i64> = None;
    let mut model: Option<String> = None;
    let mut subagent = false;
    let mut saw_meta = false;
    let mut saw_instructions = false;
    let mut agents_bytes = 0i64;
    let mut rules_bytes = 0i64;
    let mut developer_bytes = 0i64;
    let mut tool_defs = 0i64;

    for line in log.text.split('\n') {
        let Some(Value::Object(object)) = JsonFile::line_object(line) else {
            continue;
        };
        let kind = object.get("type").and_then(Value::as_str).unwrap_or("");
        let at = clock_millis(object.get("timestamp"));
        let payload = object.get("payload").and_then(Value::as_object);
        match kind {
            "session_meta" => {
                let Some(payload) = payload else { continue };
                // A fork copies its parent's rows, `session_meta` included. The
                // first one is this session's.
                if saw_meta {
                    continue;
                }
                saw_meta = true;
                if payload
                    .get("source")
                    .and_then(Value::as_object)
                    .is_some_and(|source| {
                        source.contains_key("subagent") || source.contains_key("parent_session_id")
                    })
                {
                    subagent = true;
                }
                for key in ["instructions", "base_instructions"] {
                    // Older rollouts hold the text itself, newer ones `{"text": …}`.
                    let recorded = payload.get(key);
                    if let Some(text) = recorded
                        .and_then(Value::as_str)
                        .or_else(|| recorded?.get("text")?.as_str())
                    {
                        if !text.is_empty() {
                            *standing.entry(SliceKind::System).or_insert(0) += text.len() as i64;
                            saw_instructions = true;
                        }
                    }
                }
                if let Some(found) = payload.get("model").and_then(Value::as_str) {
                    if !found.is_empty() {
                        model = Some(found.to_string());
                    }
                }
            }
            "turn_context" => {
                let Some(payload) = payload else { continue };
                if let Some(found) = payload.get("model").and_then(Value::as_str) {
                    if !found.is_empty() {
                        model = Some(found.to_string());
                    }
                }
                if let Some(text) = payload.get("user_instructions").and_then(Value::as_str) {
                    if !text.is_empty() {
                        rules_bytes = text.len() as i64;
                    }
                }
                if let Some(found) = count(payload.get("model_context_window")) {
                    context_window = Some(found);
                }
                if let Some(listed) = payload.get("tools").and_then(Value::as_array) {
                    let mut total = 0i64;
                    for tool in listed {
                        let name = tool
                            .get("name")
                            .and_then(Value::as_str)
                            .or_else(|| {
                                tool.get("function")
                                    .and_then(|function| function.get("name"))
                                    .and_then(Value::as_str)
                            })
                            .unwrap_or("tool");
                        let size = compact_len(tool);
                        total += size;
                        tools
                            .entry(name.to_string())
                            .or_insert_with(|| ToolMeasure::new(name))
                            .definition_bytes = size;
                    }
                    if total > 0 {
                        tool_defs = total;
                    }
                }
            }
            "response_item" => {
                let Some(payload) = payload else { continue };
                let item = payload.get("type").and_then(Value::as_str).unwrap_or("");
                match item {
                    "message" => {
                        let role = payload.get("role").and_then(Value::as_str).unwrap_or("");
                        let body = message_text(payload.get("content"));
                        let bytes = body.len() as i64;
                        match role {
                            "user" => {
                                // AGENTS.md is logged as a user message. The last copy is
                                // the one in the prompt.
                                let agents = agents_md(&body).map_or(0, |text| text.len() as i64);
                                if agents > 0 {
                                    agents_bytes = agents;
                                }
                                let bytes = bytes - agents;
                                *transcript.entry(SliceKind::User).or_insert(0) += bytes;
                                let Some(cleaned) = clean_query(&body) else {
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
                                trajectory[index].bytes = bytes;
                                user_bytes = bytes;
                                reply_bytes = 0;
                                in_turn = true;
                            }
                            "developer" => {
                                developer_bytes = developer_bytes.max(bytes);
                            }
                            "assistant" => {
                                *transcript.entry(SliceKind::Assistant).or_insert(0) += bytes;
                                reply_bytes += bytes;
                                if !body.is_empty() {
                                    let index = add_entry(
                                        &mut trajectory,
                                        at,
                                        turn_index.max(1),
                                        "assistant",
                                        preview(&body, 80),
                                    );
                                    trajectory[index].bytes = bytes;
                                    trajectory[index].tokens = prompt_tokens;
                                }
                            }
                            _ => {
                                *transcript.entry(SliceKind::Other).or_insert(0) += bytes;
                            }
                        }
                    }
                    "reasoning" => {
                        let body = reasoning_text(payload);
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
                    "function_call" | "custom_tool_call" | "local_shell_call"
                    | "web_search_call" | "mcp_tool_call" | "mcp_call" => {
                        let (name, label, args, call_id) = codex_call(item, payload);
                        let id = call_id.unwrap_or_default();
                        if !id.is_empty() {
                            call_names.insert(id.clone(), name.clone());
                        }
                        tools
                            .entry(name.clone())
                            .or_insert_with(|| ToolMeasure::new(&name))
                            .calls += 1;
                        let index = add_entry(
                            &mut trajectory,
                            at,
                            turn_index.max(1),
                            if TrailLabel::is_subagent(&name) {
                                "subagent"
                            } else {
                                "tool"
                            },
                            label,
                        );
                        trajectory[index].bytes = args;
                        trajectory[index].tokens = prompt_tokens;
                        if !id.is_empty() {
                            call_entries.insert(id, index);
                        }
                        note_skills(&name, payload, &mut skills);
                    }
                    "function_call_output" | "custom_tool_call_output" => {
                        let body = content_text(payload.get("output"));
                        let size = body.len() as i64;
                        let id = payload
                            .get("call_id")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        if !seen_results.insert(id.clone()) {
                            continue;
                        }
                        let name = call_names
                            .get(&id)
                            .cloned()
                            .unwrap_or_else(|| "tool".to_string());
                        let row = tools
                            .entry(name.clone())
                            .or_insert_with(|| ToolMeasure::new(&name));
                        row.result_bytes += size;
                        *transcript.entry(SliceKind::ToolResult).or_insert(0) += size;
                        reply_bytes += size;
                        if size > 0 {
                            heavy.push((name, size));
                        }
                        close_entry(
                            &mut trajectory,
                            call_entries.get(&id).copied(),
                            at,
                            size,
                            TrailLabel::looks_failed(&body),
                        );
                    }
                    _ => {}
                }
            }
            "event_msg" => {
                let Some(payload) = payload else { continue };
                match payload.get("type").and_then(Value::as_str).unwrap_or("") {
                    "token_count" => {
                        let info = payload.get("info").and_then(Value::as_object);
                        if let Some(usage) = info
                            .and_then(|info| info.get("last_token_usage"))
                            .and_then(Value::as_object)
                        {
                            // `input_tokens` already includes the cached prefix.
                            let total = count(usage.get("input_tokens")).unwrap_or(0);
                            if total > 0 {
                                prompt_tokens = Some(total);
                            }
                        }
                        if let Some(window) =
                            info.and_then(|info| count(info.get("model_context_window")))
                        {
                            context_window = Some(window);
                        }
                    }
                    "context_compacted" => {
                        add_entry(
                            &mut trajectory,
                            at,
                            turn_index.max(1),
                            "compaction",
                            "context compacted",
                        );
                    }
                    "error" | "stream_error" => {
                        let message = payload
                            .get("message")
                            .and_then(Value::as_str)
                            .or_else(|| {
                                payload
                                    .get("error")
                                    .and_then(|error| error.get("message"))
                                    .and_then(Value::as_str)
                            })
                            .unwrap_or("");
                        let index = add_entry(
                            &mut trajectory,
                            at,
                            turn_index.max(1),
                            "error",
                            format!("request failed · {}", preview(message, 70)),
                        );
                        trajectory[index].failed = true;
                    }
                    "turn_aborted" => {
                        let reason = payload
                            .get("reason")
                            .and_then(Value::as_str)
                            .unwrap_or("aborted");
                        let index = add_entry(
                            &mut trajectory,
                            at,
                            turn_index.max(1),
                            "error",
                            format!("turn {reason}"),
                        );
                        trajectory[index].failed = true;
                    }
                    _ => {}
                }
            }
            "compacted" => {
                let Some(payload) = payload else { continue };
                let summary = payload.get("message").and_then(Value::as_str).unwrap_or("");
                let index = add_entry(
                    &mut trajectory,
                    at,
                    turn_index.max(1),
                    "compaction",
                    "compaction",
                );
                trajectory[index].bytes = summary.len() as i64;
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
    if !saw_instructions {
        standing.remove(&SliceKind::System);
    }
    // Rollouts with AGENTS.md as a message keep other instructions in the
    // developer message; older ones may repeat the same text there.
    let rules_bytes = if agents_bytes > 0 {
        rules_bytes.max(agents_bytes) + developer_bytes
    } else {
        rules_bytes.max(developer_bytes)
    };
    if rules_bytes > 0 {
        standing.insert(SliceKind::Rules, rules_bytes);
    }
    if tool_defs > 0 {
        standing.insert(SliceKind::ToolDefs, tool_defs);
    }

    let percent = match (prompt_tokens, context_window) {
        (Some(tokens), Some(window)) if window > 0 => Some(100.0 * tokens as f64 / window as f64),
        _ => None,
    };
    let mut notes = vec![
        "The standing prompt is session_meta instructions plus AGENTS.md on turn_context. Tool schemas are counted only when turn_context lists them.".to_string(),
        "Input tokens are input_tokens of the last token_count event; the cached prefix is already inside it.".to_string(),
        "Skills come from skill calls and SKILL.md paths; MCP servers from mcp__server__tool calls.".to_string(),
    ];
    if subagent {
        notes.push("This session was started as a subagent.".to_string());
    }
    notes.extend(log.notes(CAP));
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
        mcp: mcp_servers_from_tools(&tools),
        tools: StableOrder::tools_by_calls(tools.into_values()),
        turns,
        trajectory,
        heavy: ranked,
        steering: Vec::new(),
        context_percent: percent,
        context_window,
        prompt_tokens,
        notes,
        truncated: log.truncated || log.partial,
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

fn message_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        other => content_text(other),
    }
}

fn reasoning_text(payload: &serde_json::Map<String, Value>) -> String {
    if let Some(listed) = payload.get("summary").and_then(Value::as_array) {
        let text = listed
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n");
        if !text.is_empty() {
            return text;
        }
    }
    if let Some(content) = payload.get("content") {
        let text = message_text(Some(content));
        if !text.is_empty() {
            return text;
        }
    }
    payload
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// Returns (recorded tool name, label, argument bytes, call id).
fn codex_call(
    item: &str,
    payload: &serde_json::Map<String, Value>,
) -> (String, String, i64, Option<String>) {
    let call_id = payload
        .get("call_id")
        .and_then(Value::as_str)
        .or_else(|| payload.get("id").and_then(Value::as_str))
        .map(str::to_string);
    match item {
        "local_shell_call" => {
            let command = payload
                .get("action")
                .and_then(|action| action.get("command"))
                .map(|command| match command {
                    Value::Array(parts) => parts
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(" "),
                    other => content_text(Some(other)),
                })
                .unwrap_or_default();
            let bytes = command.len() as i64;
            (
                "shell".into(),
                format!("shell · {}", preview(&command, 70)),
                bytes,
                call_id,
            )
        }
        "web_search_call" => {
            let query = payload
                .get("action")
                .and_then(|action| action.get("query"))
                .and_then(Value::as_str)
                .unwrap_or("");
            (
                "web_search".into(),
                format!("web_search · {}", preview(query, 70)),
                query.len() as i64,
                call_id,
            )
        }
        "mcp_tool_call" | "mcp_call" => {
            let server = payload
                .get("server")
                .and_then(Value::as_str)
                .unwrap_or("mcp");
            let tool = payload
                .get("tool")
                .and_then(Value::as_str)
                .unwrap_or("tool");
            let name = format!("mcp__{server}__{tool}");
            let args = payload
                .get("arguments")
                .map(|arguments| match arguments {
                    Value::String(text) => text.len() as i64,
                    other => compact_len(other),
                })
                .unwrap_or(0);
            (name, format!("mcp · {server}/{tool}"), args, call_id)
        }
        _ => {
            let name = payload
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("tool");
            let arguments = payload.get("arguments").or_else(|| payload.get("input"));
            let (label, args) = match arguments {
                Some(Value::String(text)) => {
                    let parsed: Option<Value> = serde_json::from_str(text).ok();
                    (
                        TrailLabel::tool(name, parsed.as_ref(), None),
                        text.len() as i64,
                    )
                }
                Some(value) => (
                    TrailLabel::tool(name, Some(value), None),
                    compact_len(value),
                ),
                None => (name.to_string(), 0),
            };
            (name.to_string(), label, args, call_id)
        }
    }
}

fn note_skills(
    name: &str,
    payload: &serde_json::Map<String, Value>,
    skills: &mut Vec<SkillMeasure>,
) {
    let arguments = payload.get("arguments").or_else(|| payload.get("input"));
    if name.eq_ignore_ascii_case("skill") {
        let object = match arguments {
            Some(Value::Object(map)) => Some(map.clone()),
            Some(Value::String(text)) => serde_json::from_str::<Value>(text)
                .ok()
                .and_then(|value| value.as_object().cloned()),
            _ => None,
        };
        if let Some(object) = object {
            let skill = object
                .get("skill")
                .and_then(Value::as_str)
                .or_else(|| object.get("name").and_then(Value::as_str))
                .unwrap_or("");
            if !skill.is_empty() {
                note_read(skills, skill, None);
            }
        }
    }
    let text = arguments.map(compact_json_lossy).unwrap_or_default();
    for path in skill_paths(&text) {
        if let Some(skill) = skill_name(&path) {
            note_read(skills, &skill, Some(path));
        }
    }
}

fn compact_json_lossy(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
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

fn mcp_servers_from_tools(tools: &HashMap<String, ToolMeasure>) -> Vec<McpMeasure> {
    let mut grouped: HashMap<String, Vec<String>> = HashMap::new();
    for name in tools.keys() {
        if let Some(rest) = name.strip_prefix("mcp__") {
            if let Some(end) = rest.find("__") {
                let server = &rest[..end];
                let tool = &rest[end + 2..];
                if !server.is_empty() && !tool.is_empty() {
                    grouped
                        .entry(server.to_string())
                        .or_default()
                        .push(tool.to_string());
                }
            }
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

pub struct CodexLog;

impl CodexLog {
    pub fn text(path: &Path) -> Option<LogText> {
        if path.extension().and_then(|ext| ext.to_str()) == Some("zst") {
            return ZstdCommand::inflate(path, CAP);
        }
        plain_log(path, CAP)
    }

    pub fn prefix(path: &Path) -> Option<String> {
        if path.extension().and_then(|ext| ext.to_str()) == Some("zst") {
            return ZstdCommand::inflate(path, HEAD).map(|log| log.text);
        }
        Some(read_text(path, HEAD).0)
    }
}

/// The session row and the first turn land in the first 256 KB.
const HEAD: i64 = 256 * 1024;

pub(crate) fn plain_log(path: &Path, cap: i64) -> Option<LogText> {
    let (text, truncated) = read_text(path, cap);
    if text.is_empty() && !path.exists() {
        return None;
    }
    Some(LogText {
        text,
        truncated,
        partial: false,
    })
}
