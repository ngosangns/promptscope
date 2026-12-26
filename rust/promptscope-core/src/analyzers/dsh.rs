use crate::json::{content_text, count, epoch_millis, int, parse_catalog_skills, CatalogPattern};
use crate::models::*;
use crate::order::StableOrder;
use crate::text::*;
use crate::zstd::ZstdCommand;
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

/// DeepSeek Harness writes one append-only session log, `session.vN.jsonl` or
/// the same name with `.zstd`. v4 is the only generation this reader accepts.
/// The standing prompt is the rendered system message plus the user rows whose
/// source says what they are: instructions, the skill catalog, and runtime
/// snapshots. Tool schemas live on the latest `request/header`.
pub struct DshAnalyzer;

impl DshAnalyzer {
    pub fn report(reference: &SessionRef) -> SessionReport {
        let path = Path::new(&reference.locator);
        let Some(text) = DshLog::text(path) else {
            return SessionReport::empty(reference.clone(), "Could not decompress the DSH log.");
        };
        analyze(reference, &text)
    }
}

fn analyze(reference: &SessionRef, text: &str) -> SessionReport {
    let mut version: Option<i64> = None;
    let mut standing: HashMap<SliceKind, i64> = HashMap::new();
    let mut transcript: HashMap<SliceKind, i64> = HashMap::new();
    let mut skills: Vec<SkillMeasure> = Vec::new();
    let mut rules_bytes = 0i64;
    let mut runtime_bytes = 0i64;
    let mut time_bytes = 0i64;
    let mut catalog_bytes = 0i64;
    let mut tools: HashMap<String, ToolMeasure> = HashMap::new();
    let mut call_names: HashMap<String, String> = HashMap::new();
    let mut heavy: Vec<(String, i64)> = Vec::new();
    let mut turns: Vec<TurnMeasure> = Vec::new();
    let mut trajectory: Vec<TrajectoryEntry> = Vec::new();
    let mut current_turn = 0i64;
    let mut step_start: Option<i64> = None;
    let mut call_entries: HashMap<String, usize> = HashMap::new();
    let mut job_entries: HashMap<String, usize> = HashMap::new();
    let mut compaction_entries: HashMap<String, usize> = HashMap::new();
    let mut turn_entry: Option<usize> = None;
    let mut prompt_tokens: Option<i64> = None;
    let mut context_window: Option<i64> = None;
    let mut model: Option<String> = None;
    let mut pruned_tokens = 0i64;
    let mut pruned_ranges = 0i64;
    let mut saw_turn = false;
    let mut turn_index = 0i64;
    let mut user_bytes = 0i64;
    let mut reply_bytes = 0i64;
    let mut in_turn = false;
    let mut open_preview = String::new();

    for line in text.split('\n') {
        let Some(Value::Object(object)) = JsonFile::line_object(line) else {
            continue;
        };
        let kind = object.get("type").and_then(Value::as_str).unwrap_or("");
        let data = object.get("data").and_then(Value::as_object);
        let data_value = Value::Object(data.cloned().unwrap_or_default());
        let data = data_value.as_object().expect("object");
        let at = epoch_millis(object.get("time"));
        match kind {
            "session" => {
                version = int(object.get("version"));
            }
            "turn/start" => {
                saw_turn = true;
                current_turn = count(data.get("turn")).unwrap_or(current_turn + 1);
            }
            "step/start" => {
                step_start = epoch_millis(object.get("time"));
            }
            "turn/end" => {
                let reason = data
                    .get("reason")
                    .and_then(Value::as_object)
                    .and_then(|reason| reason.get("kind"))
                    .and_then(Value::as_str)
                    .unwrap_or("completed");
                close_entry(&mut trajectory, turn_entry, at, 0, false);
                if reason != "completed" {
                    let index = add_entry(
                        &mut trajectory,
                        at,
                        current_turn.max(1),
                        "error",
                        format!("turn {reason}"),
                    );
                    trajectory[index].failed = true;
                }
            }
            "llm/retry" => {
                let failure = data.get("failure").and_then(Value::as_object);
                let retry = int(data.get("retry"))
                    .map(|count| format!(" {}/{}", count, int(data.get("maxRetries")).unwrap_or(0)))
                    .unwrap_or_default();
                let code = failure
                    .and_then(|failure| failure.get("code"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let message = failure
                    .and_then(|failure| failure.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let index = add_entry(
                    &mut trajectory,
                    at,
                    current_turn.max(1),
                    "retry",
                    format!(
                        "retry{retry} · {}",
                        preview(&format!("{code} {message}"), 70)
                    ),
                );
                trajectory[index].duration_ms = int(data.get("delayMs"));
                trajectory[index].failed = true;
            }
            "assistant/attempt" => {
                for item in data
                    .get("stream")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[])
                {
                    let Some(chunk) = item.get("chunk").and_then(Value::as_object) else {
                        continue;
                    };
                    if chunk.get("type").and_then(Value::as_str) != Some("finish") {
                        continue;
                    }
                    let Some(reason) = chunk.get("reason").and_then(Value::as_object) else {
                        continue;
                    };
                    if reason.get("kind").and_then(Value::as_str) != Some("error") {
                        continue;
                    }
                    let message = reason
                        .get("failure")
                        .and_then(Value::as_object)
                        .and_then(|failure| failure.get("message"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let index = add_entry(
                        &mut trajectory,
                        epoch_millis(item.get("time")).or(at),
                        current_turn.max(1),
                        "error",
                        format!("request failed · {}", preview(message, 70)),
                    );
                    trajectory[index].failed = true;
                }
            }
            "job/registered" => {
                let id = data.get("jobId").and_then(Value::as_str).unwrap_or("");
                let label = data.get("label").and_then(Value::as_str).unwrap_or("job");
                let index = add_entry(
                    &mut trajectory,
                    int(data.get("startedAt")).or(at),
                    current_turn.max(1),
                    "job",
                    preview(label, 70),
                );
                if !id.is_empty() {
                    job_entries.insert(id.to_string(), index);
                }
            }
            "job/settled" => {
                let status = data
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("completed");
                let detail = data.get("detail").and_then(Value::as_str).unwrap_or("");
                let bad = status != "completed"
                    || (detail.contains("exit code:") && !detail.ends_with("exit code: 0"));
                let id = data.get("jobId").and_then(Value::as_str).unwrap_or("");
                let index = job_entries.get(id).copied();
                close_entry(
                    &mut trajectory,
                    index,
                    int(data.get("finishedAt")).or(at),
                    0,
                    bad,
                );
                if let Some(index) = index {
                    if index < trajectory.len() && status != "completed" {
                        trajectory[index].label.push_str(&format!(" · {status}"));
                    }
                }
            }
            "todo/write" => {
                let todos = data
                    .get("todos")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let done = todos
                    .iter()
                    .filter(|todo| todo.get("status").and_then(Value::as_str) == Some("completed"))
                    .count();
                add_entry(
                    &mut trajectory,
                    at,
                    current_turn.max(1),
                    "notice",
                    format!("todos {done}/{} done", todos.len()),
                );
            }
            "model/selection" => {
                let provider = data.get("provider").and_then(Value::as_str).unwrap_or("?");
                let model = data.get("model").and_then(Value::as_str).unwrap_or("?");
                add_entry(
                    &mut trajectory,
                    at,
                    current_turn.max(1),
                    "notice",
                    format!("model → {provider}/{model}"),
                );
            }
            "system/message" => {
                let text = dsh_message_text(data.get("message"));
                standing.insert(SliceKind::System, text.len() as i64);
            }
            "user/message" => {
                let source_kind = data
                    .get("source")
                    .and_then(Value::as_object)
                    .and_then(|source| source.get("kind"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let text = content_text(data.get("content"));
                let bytes = text.len() as i64;
                match source_kind {
                    "agent-instructions" => rules_bytes = bytes,
                    "skill-catalog" => {
                        catalog_bytes = bytes;
                        skills = parse_catalog_skills(&text, CatalogPattern::Backtick, "catalog");
                    }
                    "skill-invocation" => {
                        let index = add_entry(
                            &mut trajectory,
                            at,
                            current_turn.max(1),
                            "notice",
                            format!("skill invoked · {}", preview(&text, 60)),
                        );
                        trajectory[index].bytes = bytes;
                    }
                    "runtime-context" => runtime_bytes = bytes,
                    "time-context" => time_bytes = bytes,
                    "user" => {
                        if in_turn {
                            close_turn(
                                &mut turns,
                                turn_index,
                                &open_preview,
                                user_bytes,
                                reply_bytes,
                            );
                        }
                        let index = add_entry(
                            &mut trajectory,
                            at,
                            current_turn.max(turn_index + 1),
                            "user",
                            preview(&text, 80),
                        );
                        trajectory[index].bytes = bytes;
                        turn_entry = Some(index);
                        turn_index += 1;
                        open_preview = preview(&text, 140);
                        user_bytes = bytes;
                        reply_bytes = 0;
                        in_turn = true;
                        *transcript.entry(SliceKind::User).or_insert(0) += bytes;
                    }
                    _ => {}
                }
            }
            "request/header" => {
                // A series repeats the same catalog. Last header wins, matching the other agents.
                let Some(header) = data.get("header").and_then(Value::as_object) else {
                    continue;
                };
                let Some(listed) = header.get("tools").and_then(Value::as_array) else {
                    continue;
                };
                standing.insert(SliceKind::ToolDefs, 0);
                let mut definitions: HashMap<String, i64> = HashMap::new();
                for tool in listed {
                    let name = tool.get("name").and_then(Value::as_str).unwrap_or("tool");
                    let size = crate::json::compact_len(tool);
                    *standing.entry(SliceKind::ToolDefs).or_insert(0) += size;
                    definitions.insert(name.to_string(), size);
                }
                for (name, size) in definitions {
                    tools
                        .entry(name.clone())
                        .or_insert_with(|| ToolMeasure::new(name))
                        .definition_bytes = size;
                }
                if let Some(config) = header.get("config").and_then(Value::as_object) {
                    if let Some(found) = dsh_non_empty(config.get("model")) {
                        model = Some(found);
                    }
                }
            }
            "request/context" => {
                context_window = count(data.get("contextWindow")).or(context_window);
                if let Some(found) = dsh_non_empty(data.get("model")) {
                    model = Some(found);
                }
            }
            "tool/call" => {
                let name = data.get("name").and_then(Value::as_str).unwrap_or("tool");
                let call_id = data.get("callId").and_then(Value::as_str).unwrap_or("");
                if !call_id.is_empty() {
                    call_names.insert(call_id.to_string(), name.to_string());
                }
                let arguments = data.get("arguments").and_then(Value::as_str).unwrap_or("");
                let index = add_entry(
                    &mut trajectory,
                    at,
                    current_turn,
                    if TrailLabel::is_subagent(name) {
                        "subagent"
                    } else {
                        "tool"
                    },
                    TrailLabel::tool(name, data.get("arguments"), None),
                );
                trajectory[index].bytes = arguments.len() as i64;
                if !call_id.is_empty() {
                    call_entries.insert(call_id.to_string(), index);
                }
                tools
                    .entry(name.to_string())
                    .or_insert_with(|| ToolMeasure::new(name))
                    .calls += 1;
            }
            "tool/result" => {
                let message = data.get("message").and_then(Value::as_object);
                let call_id = message
                    .and_then(|message| message.get("toolCallId"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let name = call_names
                    .get(call_id)
                    .map(String::as_str)
                    .unwrap_or("tool");
                let body = content_text(message.and_then(|message| message.get("content")));
                let size = body.len() as i64;
                let row = tools
                    .entry(name.to_string())
                    .or_insert_with(|| ToolMeasure::new(name));
                row.result_bytes += size;
                *transcript.entry(SliceKind::ToolResult).or_insert(0) += size;
                reply_bytes += size;
                if size > 0 {
                    heavy.push((name.to_string(), size));
                }
                let failed = message
                    .and_then(|message| message.get("isError"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                close_entry(
                    &mut trajectory,
                    call_entries.get(call_id).copied(),
                    at,
                    size,
                    failed,
                );
            }
            "assistant/message" => {
                let message = data.get("message").and_then(Value::as_object);
                let began = step_start.or(at);
                let usage = data.get("usage").and_then(Value::as_object);
                // The prompt the provider saw is fresh input plus the cached prefix.
                let input = usage
                    .and_then(|usage| count(usage.get("inputTokens")))
                    .map(|input| {
                        input
                            + usage
                                .and_then(|usage| count(usage.get("cacheReadTokens")))
                                .unwrap_or(0)
                    });
                let parts = message
                    .and_then(|message| message.get("content"))
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let mut first = true;
                for part in parts {
                    let text = part.get("text").and_then(Value::as_str).unwrap_or("");
                    let size = text.len() as i64;
                    let part_type = part.get("type").and_then(Value::as_str).unwrap_or("");
                    let think = if first {
                        first = false;
                        match (at, began) {
                            (Some(end), Some(start)) if end >= start => Some(end - start),
                            _ => None,
                        }
                    } else {
                        None
                    };
                    if part_type == "reasoning" {
                        *transcript.entry(SliceKind::Reasoning).or_insert(0) += size;
                        if size > 0 {
                            let index = add_entry(
                                &mut trajectory,
                                began,
                                current_turn,
                                "reasoning",
                                "reasoning",
                            );
                            trajectory[index].bytes = size;
                            trajectory[index].duration_ms = think;
                            trajectory[index].tokens = input;
                        }
                    } else if part_type == "text" {
                        *transcript.entry(SliceKind::Assistant).or_insert(0) += size;
                        if size > 0 {
                            let index = add_entry(
                                &mut trajectory,
                                began,
                                current_turn,
                                "assistant",
                                preview(text, 80),
                            );
                            trajectory[index].bytes = size;
                            trajectory[index].duration_ms = think;
                            trajectory[index].tokens = input;
                        }
                    } else {
                        *transcript.entry(SliceKind::Assistant).or_insert(0) += size;
                    }
                    reply_bytes += size;
                }
                // A cached prefix is billed apart but is still in the prompt: a session whose
                // every request hits the cache records inputTokens 0.
                if input.is_some() {
                    prompt_tokens = input;
                }
                let interrupted = message
                    .and_then(|message| message.get("interrupted"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                    || data
                        .get("interrupted")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                if interrupted {
                    let index = add_entry(
                        &mut trajectory,
                        at,
                        current_turn,
                        "error",
                        "reply interrupted",
                    );
                    trajectory[index].failed = true;
                }
            }
            "compaction/start" => {
                let id = data
                    .get("compactionId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let index = add_entry(
                    &mut trajectory,
                    at,
                    current_turn,
                    "compaction",
                    "compaction",
                );
                if !id.is_empty() {
                    compaction_entries.insert(id.to_string(), index);
                }
            }
            "compaction/summary" => {
                let id = data
                    .get("compactionId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if let Some(index) = compaction_entries.get(id).copied() {
                    if index < trajectory.len() {
                        let hidden = count(data.get("shadowedTokenCount")).unwrap_or(0);
                        let summary = content_text(data.get("summary")).len() as i64;
                        trajectory[index].bytes = summary;
                        trajectory[index].label = format!("compaction · {hidden} tokens → summary");
                    }
                }
            }
            "compaction/end" => {
                let id = data
                    .get("compactionId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                close_entry(
                    &mut trajectory,
                    compaction_entries.get(id).copied(),
                    at,
                    0,
                    false,
                );
            }
            "compaction/prune" => {
                pruned_ranges += 1;
                pruned_tokens += count(data.get("shadowedTokenCount")).unwrap_or(0);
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
    if rules_bytes > 0 {
        standing.insert(SliceKind::Rules, rules_bytes);
    }
    if catalog_bytes > 0 {
        standing.insert(SliceKind::Skills, catalog_bytes);
    }
    let snapshot_bytes = runtime_bytes + time_bytes;
    if snapshot_bytes > 0 {
        standing.insert(SliceKind::Other, snapshot_bytes);
    }

    let mut notes = vec![
        "The standing prompt is the rendered system prompt plus rules, skill catalog and runtime snapshot. The tool schema comes from the latest request/header.".to_string(),
        "Input tokens are inputTokens of the last assistant turn, not byte/4.".to_string(),
        "DSH does not record SKILL.md paths, so there is no disk size or read count.".to_string(),
    ];
    if !saw_turn {
        notes.push("The log has no turns.".to_string());
    }
    if let Some(version) = version {
        if version != 4 {
            notes.push(format!("Log version {version} is not read. Only v4."));
        }
    }
    if pruned_ranges > 0 {
        notes.push(format!(
            "Compaction hid {pruned_ranges} ranges, {pruned_tokens} tokens estimated by the harness."
        ));
    }
    let mut report_reference = reference.clone();
    if report_reference.model.is_none() {
        if let Some(model) = &model {
            report_reference.model = Some(model.clone());
        }
    }
    let percent = match (prompt_tokens, context_window) {
        (Some(tokens), Some(window)) if window > 0 => Some(100.0 * tokens as f64 / window as f64),
        _ => None,
    };
    let ranked = StableOrder::heavy(heavy, 5);
    let mut tool_list: Vec<ToolMeasure> = tools.into_values().collect();
    tool_list.sort_by(|left, right| {
        right
            .calls
            .cmp(&left.calls)
            .then_with(|| left.name.cmp(&right.name))
    });
    let mcp = dsh_mcp_servers(&tool_list);
    SessionReport {
        reference: report_reference,
        standing: Slice::pack(&standing),
        transcript: Slice::pack(&transcript),
        sections: Vec::new(),
        skills,
        mcp,
        tools: tool_list,
        turns,
        trajectory,
        heavy: ranked,
        steering: Vec::new(),
        context_percent: percent,
        context_window,
        prompt_tokens,
        notes,
        truncated: false,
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

pub struct DshLog;

impl DshLog {
    /// Plain `.jsonl` is what the tests write. A `.zstd` log is inflated with the `zstd` binary.
    pub fn text(path: &Path) -> Option<String> {
        if path.extension().and_then(|ext| ext.to_str()) == Some("zstd") {
            return ZstdCommand::inflate(path, false);
        }
        let (text, _) = read_text(path, 64 * 1024 * 1024);
        if text.is_empty() && !path.exists() {
            return None;
        }
        Some(text)
    }

    /// The session row is the first line, so the library list stops there.
    pub fn prefix(path: &Path) -> Option<String> {
        if path.extension().and_then(|ext| ext.to_str()) == Some("zstd") {
            return ZstdCommand::inflate(path, true);
        }
        DshLog::text(path)
    }

    /// The first session row, for the library list. Stops once cwd, depth, and a real user line are known.
    pub fn header(path: &Path) -> DshHeader {
        let Some(text) = DshLog::prefix(path) else {
            return DshHeader::default();
        };
        let mut header = DshHeader::default();
        for line in text.split('\n') {
            let Some(Value::Object(object)) = JsonFile::line_object(line) else {
                continue;
            };
            match object.get("type").and_then(Value::as_str).unwrap_or("") {
                "session" => {
                    header.version = int(object.get("version"));
                    header.id = dsh_non_empty(object.get("id")).unwrap_or(header.id);
                    if let Some(cwd) = object.get("cwd").and_then(Value::as_str) {
                        header.cwd = cwd.to_string();
                    }
                    if let Some(millis) = int(object.get("createdAt")) {
                        header.created = DateTime::<Utc>::from_timestamp_millis(millis);
                    }
                    header.subagent = int(object.get("delegationDepth")).unwrap_or(0) > 0;
                    header.agent = dsh_non_empty(object.get("agentPreset"));
                }
                "request/context" => {
                    let data = object.get("data").and_then(Value::as_object);
                    if let Some(found) = dsh_non_empty(data.and_then(|data| data.get("model"))) {
                        header.model = Some(found);
                    }
                }
                "user/message" => {
                    let data = object.get("data").and_then(Value::as_object);
                    let source = data
                        .and_then(|data| data.get("source"))
                        .and_then(Value::as_object);
                    if source
                        .and_then(|source| source.get("kind"))
                        .and_then(Value::as_str)
                        == Some("user")
                        && header.title.is_empty()
                    {
                        header.title =
                            preview(&content_text(data.and_then(|data| data.get("content"))), 90);
                    }
                }
                "turn/start" => header.has_turn = true,
                _ => {}
            }
            if header.has_turn
                && !header.title.is_empty()
                && header.model.is_some()
                && header.version.is_some()
            {
                break;
            }
        }
        header
    }
}

#[derive(Default, Clone, Debug)]
pub struct DshHeader {
    pub version: Option<i64>,
    pub id: String,
    pub cwd: String,
    pub title: String,
    pub model: Option<String>,
    pub agent: Option<String>,
    pub created: Option<DateTime<Utc>>,
    pub subagent: bool,
    pub has_turn: bool,
}

fn dsh_message_text(message: Option<&Value>) -> String {
    let Some(message) = message.and_then(Value::as_object) else {
        return String::new();
    };
    content_text(message.get("content"))
}

/// `mcp__server__tool` is one flat list in the header. The server is the middle piece.
fn dsh_mcp_servers(tools: &[ToolMeasure]) -> Vec<McpMeasure> {
    let mut grouped: HashMap<String, Vec<&ToolMeasure>> = HashMap::new();
    for tool in tools {
        if let Some(server) = mcp_server(&tool.name) {
            grouped.entry(server).or_default().push(tool);
        }
    }
    let mut names: Vec<String> = grouped.keys().cloned().collect();
    names.sort();
    names
        .into_iter()
        .map(|server| {
            let rows = &grouped[&server];
            let prefix = format!("mcp__{server}__");
            let mut tools: Vec<String> = rows
                .iter()
                .map(|tool| {
                    tool.name
                        .strip_prefix(&prefix)
                        .unwrap_or(&tool.name)
                        .to_string()
                })
                .collect();
            tools.sort();
            McpMeasure {
                name: server,
                catalog_bytes: rows.iter().map(|tool| tool.definition_bytes).sum(),
                tool_count: Some(tools.len() as i64),
                status: "schema".into(),
                tools,
                blurb: String::new(),
            }
        })
        .collect()
}

fn mcp_server(name: &str) -> Option<String> {
    let rest = name.strip_prefix("mcp__")?;
    let end = rest.find("__")?;
    let server = &rest[..end];
    if server.is_empty() {
        None
    } else {
        Some(server.to_string())
    }
}

fn dsh_non_empty(value: Option<&Value>) -> Option<String> {
    match value.and_then(Value::as_str) {
        Some(text) if !text.is_empty() => Some(text.to_string()),
        _ => None,
    }
}
