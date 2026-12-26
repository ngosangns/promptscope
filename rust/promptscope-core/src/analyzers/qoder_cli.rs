use crate::analyzers::claude::{mcp_parts, note_read, note_skills};
use crate::json::{compact_len, content_text, count, double, int, percent};
use crate::models::*;
use crate::order::StableOrder;
use crate::text::*;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::path::Path;

/// Qoder CLI writes one Claude-Code-shaped JSONL per session under
/// `~/.qoder/projects/<project>/`. It records the conversation, tool calls and
/// catalogs, but no system prompt and no absolute token counts: assistant usage
/// carries only a context ratio and credits.
pub struct QoderCliAnalyzer;

const CAP: i64 = 64 * 1024 * 1024;

impl QoderCliAnalyzer {
    pub fn report(reference: &SessionRef) -> SessionReport {
        let path = Path::new(&reference.locator);
        let (text, truncated) = read_text(path, CAP);
        if text.is_empty() && !path.exists() {
            return SessionReport::empty(
                reference.clone(),
                "Could not read the Qoder CLI transcript.",
            );
        }
        analyze(reference, &text, truncated)
    }
}

#[derive(Default)]
struct PendingAssistant {
    id: String,
    at: Option<i64>,
    model: Option<String>,
    content: Vec<Value>,
    usage: Option<Value>,
    sidechain: bool,
    failed: bool,
    api_error: bool,
    error: Option<String>,
}

#[derive(Default)]
struct State {
    standing: HashMap<SliceKind, i64>,
    transcript: HashMap<SliceKind, i64>,
    tools: HashMap<String, ToolMeasure>,
    skills: Vec<SkillMeasure>,
    mcp: HashMap<String, McpMeasure>,
    mcp_instructions: HashMap<String, i64>,
    heavy: Vec<(String, i64)>,
    turns: Vec<TurnMeasure>,
    trajectory: Vec<TrajectoryEntry>,
    call_entries: HashMap<String, usize>,
    call_names: HashMap<String, String>,
    last_compaction: Option<usize>,
    turn_index: i64,
    user_bytes: i64,
    reply_bytes: i64,
    in_turn: bool,
    open_preview: String,
    context_percent: Option<f64>,
    context_window: Option<i64>,
    prompt_tokens: Option<i64>,
    main_context_percent: Option<f64>,
    main_prompt_tokens: Option<i64>,
    credits: f64,
    credit_requests: i64,
    recorded_tokens: bool,
    reasoning_effort: Option<String>,
    title: Option<String>,
    ai_title: Option<String>,
    last_prompt: Option<String>,
    cwd: Option<String>,
    model: Option<String>,
    subagent: bool,
    collapsed: i64,
    saw_summary: bool,
}

impl State {
    fn close_turn(&mut self) {
        if !self.in_turn {
            return;
        }
        self.turns.push(TurnMeasure {
            index: self.turn_index,
            preview: self.open_preview.clone(),
            user_bytes: self.user_bytes,
            reply_bytes: self.reply_bytes,
        });
        self.in_turn = false;
    }

    fn note_skill_catalog(&mut self, name: &str, bytes: i64) {
        if let Some(existing) = self.skills.iter_mut().find(|skill| skill.name == name) {
            existing.catalog_bytes = existing.catalog_bytes.max(bytes);
            return;
        }
        let mut skill = SkillMeasure::new(name, bytes);
        skill.origin = "catalog".into();
        self.skills.push(skill);
    }

    fn note_mcp_tool(&mut self, server: &str, tool: &str, bytes: i64) {
        let entry = self.mcp.entry(server.to_string()).or_insert_with(|| {
            let mut measure = McpMeasure::new(server, 0);
            measure.status = "listed".into();
            measure
        });
        if !entry.tools.iter().any(|known| known == tool) {
            entry.tools.push(tool.to_string());
            entry.catalog_bytes += bytes;
        }
        entry.tool_count = Some(entry.tools.len() as i64);
    }

    fn note_mcp_instructions(&mut self, server: &str, bytes: i64) {
        let entry = self.mcp_instructions.entry(server.to_string()).or_insert(0);
        *entry = (*entry).max(bytes);
    }

    fn user_row(&mut self, at: Option<i64>, object: &Map<String, Value>) {
        let Some(message) = object.get("message").and_then(Value::as_object) else {
            return;
        };
        self.parse_user(at, message, object);
    }

    fn parse_user(
        &mut self,
        at: Option<i64>,
        message: &Map<String, Value>,
        object: &Map<String, Value>,
    ) {
        let is_meta = object
            .get("isMeta")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let compact_summary = object
            .get("isCompactSummary")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let denied = object
            .get("toolDenialKind")
            .and_then(Value::as_str)
            .map(|kind| !kind.is_empty())
            .unwrap_or(false);
        let mut text_bytes = 0i64;
        let mut query = String::new();
        match message.get("content") {
            Some(Value::Array(parts)) => {
                for part in parts {
                    match part.get("type").and_then(Value::as_str).unwrap_or("") {
                        "tool_result" => {
                            let body = content_text(part.get("content"));
                            let mut size = body.len() as i64;
                            if let Some(blocks) = part.get("content").and_then(Value::as_array) {
                                for block in blocks {
                                    if block.get("type").and_then(Value::as_str) == Some("image") {
                                        size += image_bytes(block);
                                    }
                                }
                            }
                            let failed = part
                                .get("is_error")
                                .and_then(Value::as_bool)
                                .unwrap_or(false)
                                || denied
                                || tool_result_failed(object.get("toolUseResult"))
                                || TrailLabel::looks_failed(&body);
                            *self.transcript.entry(SliceKind::ToolResult).or_insert(0) += size;
                            self.reply_bytes += size;
                            if size > 0 {
                                let name = part
                                    .get("tool_use_id")
                                    .and_then(Value::as_str)
                                    .and_then(|id| self.call_names.get(id).cloned())
                                    .unwrap_or_else(|| "tool".to_string());
                                self.tools
                                    .entry(name.clone())
                                    .or_insert_with(|| ToolMeasure::new(&name))
                                    .result_bytes += size;
                                self.heavy.push((name, size));
                            }
                            if let Some(id) = part.get("tool_use_id").and_then(Value::as_str) {
                                close_entry(
                                    &mut self.trajectory,
                                    self.call_entries.get(id).copied(),
                                    at,
                                    size,
                                    failed,
                                );
                            }
                        }
                        "text" => {
                            let part_text = part.get("text").and_then(Value::as_str).unwrap_or("");
                            text_bytes += part_text.len() as i64;
                            if !part_text.is_empty() {
                                if !query.is_empty() {
                                    query.push('\n');
                                }
                                query.push_str(part_text);
                            }
                        }
                        "image" => {
                            text_bytes += image_bytes(part);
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
            self.saw_summary = true;
            *self.standing.entry(SliceKind::Other).or_insert(0) += text_bytes;
            if let Some(index) = self.last_compaction {
                if index < self.trajectory.len() {
                    self.trajectory[index].bytes += text_bytes;
                }
            }
            return;
        }
        if is_meta {
            *self.standing.entry(SliceKind::Other).or_insert(0) += text_bytes;
            return;
        }
        *self.transcript.entry(SliceKind::User).or_insert(0) += text_bytes;
        let Some(cleaned) = clean_query(&query) else {
            return;
        };
        if self.in_turn {
            self.close_turn();
        }
        self.turn_index += 1;
        self.open_preview = preview(&cleaned, 140);
        let index = add_entry(
            &mut self.trajectory,
            at,
            self.turn_index,
            "user",
            preview(&cleaned, 80),
        );
        self.trajectory[index].bytes = query.len() as i64;
        self.user_bytes = text_bytes;
        self.reply_bytes = 0;
        self.in_turn = true;
    }

    fn flush_assistant(&mut self, pending: Option<PendingAssistant>) {
        let Some(pending) = pending else { return };
        if let Some(model) = &pending.model {
            self.model = Some(model.clone());
        }
        let usage = pending.usage.as_ref().and_then(Value::as_object);
        let recorded = usage_input(usage);
        let ratio = usage
            .and_then(|usage| percent(usage.get("context_usage_ratio")))
            .filter(|ratio| *ratio > 0.0);
        if let Some(credits) = usage
            .and_then(|usage| double(usage.get("credits")))
            .filter(|credits| *credits > 0.0)
        {
            self.credits += credits;
            self.credit_requests += 1;
        }
        if recorded.is_some() {
            self.recorded_tokens = true;
        }
        let tokens = recorded.or_else(|| {
            ratio
                .zip(self.context_window)
                .map(|(ratio, window)| (ratio * window as f64) as i64)
        });
        if let Some(ratio) = ratio {
            let percent = ratio * 100.0;
            self.context_percent = Some(percent);
            self.prompt_tokens = tokens;
            if !pending.sidechain {
                self.main_context_percent = Some(percent);
                self.main_prompt_tokens = tokens;
            }
        } else if recorded.is_some() {
            self.prompt_tokens = tokens;
            if !pending.sidechain {
                self.main_prompt_tokens = tokens;
            }
        }
        let first = self.trajectory.len();

        if pending.api_error {
            let bytes = pending
                .content
                .iter()
                .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .map(|text| text.len() as i64)
                .sum::<i64>();
            *self.standing.entry(SliceKind::Other).or_insert(0) += bytes;
            let message = pending.error.as_deref().unwrap_or("request failed");
            let index = add_entry(
                &mut self.trajectory,
                pending.at,
                self.turn_index.max(1),
                "error",
                format!("request failed · {}", preview(message, 70)),
            );
            self.trajectory[index].failed = true;
            return;
        }

        for part in &pending.content {
            match part.get("type").and_then(Value::as_str).unwrap_or("") {
                "text" => {
                    let body = part.get("text").and_then(Value::as_str).unwrap_or("");
                    let bytes = body.len() as i64;
                    *self.transcript.entry(SliceKind::Assistant).or_insert(0) += bytes;
                    self.reply_bytes += bytes;
                    if !body.is_empty() {
                        let index = add_entry(
                            &mut self.trajectory,
                            pending.at,
                            self.turn_index.max(1),
                            "assistant",
                            preview(body, 80),
                        );
                        self.trajectory[index].bytes = bytes;
                        self.trajectory[index].tokens = tokens;
                        self.trajectory[index].failed = pending.failed;
                    }
                }
                "thinking" | "redacted_thinking" => {
                    let redacted =
                        part.get("type").and_then(Value::as_str) == Some("redacted_thinking");
                    let body = if redacted {
                        part.get("data")
                            .and_then(Value::as_str)
                            .or_else(|| part.get("reasoning_item").and_then(Value::as_str))
                            .unwrap_or("")
                    } else {
                        part.get("thinking")
                            .and_then(Value::as_str)
                            .or_else(|| part.get("text").and_then(Value::as_str))
                            .unwrap_or("")
                    };
                    let bytes = body.len() as i64;
                    *self.transcript.entry(SliceKind::Reasoning).or_insert(0) += bytes;
                    self.reply_bytes += bytes;
                    if bytes > 0 {
                        let index = add_entry(
                            &mut self.trajectory,
                            pending.at,
                            self.turn_index.max(1),
                            "reasoning",
                            if redacted {
                                "redacted reasoning"
                            } else {
                                "reasoning"
                            },
                        );
                        self.trajectory[index].bytes = bytes;
                        self.trajectory[index].tokens = tokens;
                        self.trajectory[index].failed = pending.failed;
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
                    self.tools
                        .entry(name.to_string())
                        .or_insert_with(|| ToolMeasure::new(name))
                        .calls += 1;
                    let label = if let Some((server, tool)) = mcp_parts(name) {
                        format!("mcp · {server}/{tool}")
                    } else {
                        TrailLabel::tool(name, input, None)
                    };
                    let index = add_entry(
                        &mut self.trajectory,
                        pending.at,
                        self.turn_index.max(1),
                        if TrailLabel::is_subagent(name) {
                            "subagent"
                        } else {
                            "tool"
                        },
                        label,
                    );
                    self.trajectory[index].bytes = args;
                    self.trajectory[index].tokens = tokens;
                    self.trajectory[index].failed = pending.failed;
                    if !id.is_empty() {
                        self.call_entries.insert(id.to_string(), index);
                        self.call_names.insert(id.to_string(), name.to_string());
                    }
                    note_skills(name, input, &mut self.skills);
                }
                _ => {}
            }
        }

        if pending.failed {
            let message = pending.error.as_deref().unwrap_or("turn aborted");
            let index = add_entry(
                &mut self.trajectory,
                pending.at,
                self.turn_index.max(1),
                "error",
                format!("turn failed · {}", preview(message, 70)),
            );
            self.trajectory[index].failed = true;
            for entry in &mut self.trajectory[first..] {
                entry.failed = true;
            }
        }
    }

    fn system_row(&mut self, at: Option<i64>, object: &Map<String, Value>) {
        let subtype = object.get("subtype").and_then(Value::as_str).unwrap_or("");
        if subtype == "compact_boundary" {
            let hidden = object
                .get("compactMetadata")
                .and_then(Value::as_object)
                .and_then(|meta| count(meta.get("preTokens")));
            let trigger = object
                .get("compactMetadata")
                .and_then(Value::as_object)
                .and_then(|meta| meta.get("trigger"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let label = match (hidden, trigger.is_empty()) {
                (Some(tokens), false) => format!("compaction · {tokens} tokens · {trigger}"),
                (Some(tokens), true) => format!("compaction · {tokens} tokens"),
                (None, false) => format!("compaction · {trigger}"),
                (None, true) => "compaction".to_string(),
            };
            let index = add_entry(
                &mut self.trajectory,
                at,
                self.turn_index.max(1),
                "compaction",
                label,
            );
            self.last_compaction = Some(index);
        } else if subtype == "api_retry" {
            let attempt = int(object.get("attempt")).unwrap_or(0);
            let max = int(object.get("max_retries")).unwrap_or(0);
            let delay = int(object.get("retry_delay_ms"));
            let code = object
                .get("error_status")
                .map(|value| match value {
                    Value::String(text) => text.clone(),
                    Value::Number(number) => number.to_string(),
                    _ => String::new(),
                })
                .unwrap_or_default();
            let message = object.get("error").and_then(Value::as_str).unwrap_or("");
            let detail = if code.is_empty() {
                preview(message, 70)
            } else {
                format!("{code} {}", preview(message, 50))
                    .trim()
                    .to_string()
            };
            let label = if detail.is_empty() {
                format!("retry {attempt}/{max}")
            } else {
                format!("retry {attempt}/{max} · {detail}")
            };
            let index = add_entry(
                &mut self.trajectory,
                at,
                self.turn_index.max(1),
                "retry",
                label,
            );
            self.trajectory[index].failed = true;
            self.trajectory[index].duration_ms = delay;
        } else if subtype.contains("error") {
            let message = object
                .get("content")
                .and_then(Value::as_str)
                .or_else(|| object.get("error").and_then(Value::as_str))
                .unwrap_or("");
            let index = add_entry(
                &mut self.trajectory,
                at,
                self.turn_index.max(1),
                "error",
                format!("request failed · {}", preview(message, 70)),
            );
            self.trajectory[index].failed = true;
        } else if subtype == "informational" {
            let message = object
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or("informational");
            add_entry(
                &mut self.trajectory,
                at,
                self.turn_index.max(1),
                "notice",
                preview(message, 80),
            );
        } else if subtype.contains("hook") {
            add_entry(
                &mut self.trajectory,
                at,
                self.turn_index.max(1),
                "notice",
                format!("hook · {subtype}"),
            );
        }
    }

    fn attachment_row(&mut self, at: Option<i64>, object: &Map<String, Value>) {
        let Some(attachment) = object.get("attachment").and_then(Value::as_object) else {
            return;
        };
        let kind = attachment.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "skill_listing" => {
                let content = attachment
                    .get("content")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let bytes = content.len() as i64;
                let names = attachment
                    .get("names")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let share = if names.is_empty() {
                    0
                } else {
                    bytes / names.len() as i64
                };
                for name in names {
                    if let Some(name) = name.as_str() {
                        self.note_skill_catalog(name, share);
                    }
                }
            }
            "invoked_skills" => {
                let skills = attachment
                    .get("skills")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let mut bytes = 0i64;
                for skill in skills {
                    let Some(name) = skill.get("name").and_then(Value::as_str) else {
                        continue;
                    };
                    let path = skill.get("path").and_then(Value::as_str);
                    bytes += skill
                        .get("content")
                        .and_then(Value::as_str)
                        .map(|content| content.len() as i64)
                        .unwrap_or(0);
                    note_read(&mut self.skills, name, path.map(str::to_string));
                }
                *self.transcript.entry(SliceKind::ToolResult).or_insert(0) += bytes;
            }
            "mcp_lazy_tools_delta" => {
                let content = attachment
                    .get("content")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let names = attachment
                    .get("addedNames")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let share = if names.is_empty() {
                    0
                } else {
                    content.len() as i64 / names.len() as i64
                };
                for name in names {
                    let Some(name) = name.as_str() else { continue };
                    if let Some((server, tool)) = mcp_parts(name) {
                        self.note_mcp_tool(&server, &tool, share);
                    }
                }
            }
            "mcp_instructions_delta" => {
                let names = attachment
                    .get("addedNames")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let bytes = attachment
                    .get("addedBlocks")
                    .and_then(Value::as_array)
                    .map(|blocks| {
                        blocks
                            .iter()
                            .filter_map(Value::as_str)
                            .map(|block| block.len() as i64)
                            .sum::<i64>()
                    })
                    .unwrap_or(0);
                let share = if names.is_empty() {
                    0
                } else {
                    bytes / names.len() as i64
                };
                for name in names {
                    if let Some(name) = name.as_str() {
                        self.note_mcp_instructions(name, share);
                    }
                }
            }
            "hook_error_during_execution" => {
                let message = attachment
                    .get("content")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let index = add_entry(
                    &mut self.trajectory,
                    at,
                    self.turn_index.max(1),
                    "error",
                    format!("hook · {}", preview(message, 70)),
                );
                self.trajectory[index].failed = true;
            }
            _ => {
                let bytes = attachment_bytes(attachment);
                *self.standing.entry(SliceKind::Other).or_insert(0) += bytes;
            }
        }
    }

    fn runtime_row(&mut self, at: Option<i64>, object: &Map<String, Value>) {
        if let Some(window) = count(object.get("contextWindow")).filter(|window| *window > 0) {
            self.context_window = Some(window);
        }
        let model = object
            .get("model")
            .and_then(Value::as_str)
            .filter(|model| !model.is_empty());
        let effort = object
            .get("reasoningEffort")
            .and_then(Value::as_str)
            .filter(|effort| !effort.is_empty());
        let model_changed = model
            .map(|model| self.model.as_deref() != Some(model))
            .unwrap_or(false);
        let effort_changed = effort
            .map(|effort| self.reasoning_effort.as_deref() != Some(effort))
            .unwrap_or(false);
        if model_changed || effort_changed {
            let label = match (model, effort) {
                (Some(model), Some(effort)) => format!("model · {model} · {effort}"),
                (Some(model), None) => format!("model · {model}"),
                (None, Some(effort)) => format!("effort · {effort}"),
                (None, None) => String::new(),
            };
            if !label.is_empty() {
                add_entry(
                    &mut self.trajectory,
                    at,
                    self.turn_index.max(1),
                    "notice",
                    label,
                );
            }
        }
        if let Some(model) = model {
            self.model = Some(model.to_string());
        }
        if let Some(effort) = effort {
            self.reasoning_effort = Some(effort.to_string());
        }
    }
}

/// A streamed assistant message repeats its `message.id` across several rows,
/// and each row carries one content fragment (thinking, then text, then one
/// tool call per row). Append the fragments, keeping the longer copy when a
/// text or thinking block arrives incrementally.
fn merge_assistant(current: &mut Vec<Value>, incoming: &[Value]) {
    for part in incoming {
        let part_type = part.get("type").and_then(Value::as_str).unwrap_or("");
        match part_type {
            "text" | "thinking" => merge_streamed(current, part, part_type),
            "tool_use" => {
                let id = part.get("id").and_then(Value::as_str);
                let existing = current.iter().position(|known| {
                    known.get("type").and_then(Value::as_str) == Some("tool_use")
                        && known.get("id").and_then(Value::as_str) == id
                });
                match existing {
                    Some(index) => {
                        if let (Some(Value::Object(known)), Some(Value::Object(fresh))) =
                            (current[index].get_mut("input"), part.get("input"))
                        {
                            for (key, value) in fresh {
                                known.insert(key.clone(), value.clone());
                            }
                        } else {
                            current[index] = part.clone();
                        }
                        for (key, value) in part.as_object().into_iter().flatten() {
                            if key.as_str() != "input" {
                                current[index][key.as_str()] = value.clone();
                            }
                        }
                    }
                    None => current.push(part.clone()),
                }
            }
            _ => {
                if !current.contains(part) {
                    current.push(part.clone());
                }
            }
        }
    }
}

fn block_text<'a>(value: &'a Value, key: &str) -> &'a str {
    value
        .get(key)
        .and_then(Value::as_str)
        .or_else(|| value.get("text").and_then(Value::as_str))
        .unwrap_or("")
}

/// Qoder writes zero token fields today, but a build that records them should
/// not be ignored. Cache reads are part of the prompt the model saw.
fn usage_input(usage: Option<&Map<String, Value>>) -> Option<i64> {
    let usage = usage?;
    let total = count(usage.get("input_tokens")).unwrap_or(0)
        + count(usage.get("cache_read_input_tokens")).unwrap_or(0)
        + count(usage.get("cache_creation_input_tokens")).unwrap_or(0);
    (total > 0).then_some(total)
}

/// `toolUseResult` mirrors the text already present in the `tool_result` block,
/// so it is never counted again. Its flags are the only structured failure
/// signal Qoder records.
fn tool_result_failed(value: Option<&Value>) -> bool {
    let Some(object) = value.and_then(Value::as_object) else {
        return false;
    };
    let flag = |key: &str| object.get(key).and_then(Value::as_bool) == Some(true);
    flag("isError")
        || flag("isHardFailure")
        || flag("interrupted")
        || flag("timedOut")
        || object.get("success").and_then(Value::as_bool) == Some(false)
        || int(object.get("exitCode"))
            .map(|code| code != 0)
            .unwrap_or(false)
}

fn payload_bytes(value: &Value) -> i64 {
    match value {
        Value::String(text) => text.len() as i64,
        Value::Array(items) => items.iter().map(payload_bytes).sum(),
        Value::Object(map) => map.values().map(payload_bytes).sum(),
        _ => 0,
    }
}

fn attachment_bytes(attachment: &Map<String, Value>) -> i64 {
    attachment
        .iter()
        .filter(|(key, _)| key.as_str() != "type")
        .map(|(_, value)| payload_bytes(value))
        .sum()
}

fn image_bytes(part: &Value) -> i64 {
    part.get("source")
        .or_else(|| part.get("image"))
        .map(payload_bytes)
        .unwrap_or(0)
}

fn merge_streamed(current: &mut Vec<Value>, part: &Value, key: &str) {
    let existing = current
        .iter()
        .position(|known| known.get("type").and_then(Value::as_str) == Some(key));
    let Some(index) = existing else {
        current.push(part.clone());
        return;
    };
    let old = block_text(&current[index], key);
    let incoming = block_text(part, key);
    if incoming.starts_with(old) {
        current[index] = part.clone();
    } else if !old.starts_with(incoming) {
        current.push(part.clone());
    }
}

fn analyze(reference: &SessionRef, text: &str, truncated: bool) -> SessionReport {
    let mut state = State::default();
    let mut pending: Option<PendingAssistant> = None;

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
        if sidechain {
            state.subagent = true;
        }
        if kind != "assistant" {
            state.flush_assistant(pending.take());
        }
        match kind {
            "assistant" => {
                let Some(message) = object.get("message").and_then(Value::as_object) else {
                    continue;
                };
                let id = message
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let content = message
                    .get("content")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let model = message
                    .get("model")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let usage = message.get("usage").cloned();
                let api_error = object
                    .get("isApiErrorMessage")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let aborted = object
                    .get("aborted")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let error = object
                    .get("error")
                    .and_then(Value::as_str)
                    .or_else(|| {
                        object
                            .get("errorDetails")
                            .and_then(|details| details.get("message"))
                            .and_then(Value::as_str)
                    })
                    .or_else(|| object.get("errorFallbackMessage").and_then(Value::as_str))
                    .or_else(|| object.get("displayErrorCode").and_then(Value::as_str))
                    .map(str::to_string);
                let failed = api_error || aborted || error.is_some();
                match pending.take() {
                    Some(mut current) if current.id == id => {
                        state.collapsed += 1;
                        merge_assistant(&mut current.content, content);
                        if current.usage.is_none() {
                            current.usage = usage;
                        }
                        if current.at.is_none() {
                            current.at = at;
                        }
                        current.sidechain |= sidechain;
                        current.failed |= failed;
                        current.api_error |= api_error;
                        if current.error.is_none() {
                            current.error = error;
                        }
                        pending = Some(current);
                    }
                    Some(current) => {
                        state.flush_assistant(Some(current));
                        pending = Some(PendingAssistant {
                            id,
                            at,
                            model,
                            content: content.to_vec(),
                            usage,
                            sidechain,
                            failed,
                            api_error,
                            error,
                        });
                    }
                    None => {
                        pending = Some(PendingAssistant {
                            id,
                            at,
                            model,
                            content: content.to_vec(),
                            usage,
                            sidechain,
                            failed,
                            api_error,
                            error,
                        });
                    }
                }
            }
            "user" => state.user_row(at, &object),
            "system" => state.system_row(at, &object),
            "attachment" => state.attachment_row(at, &object),
            "runtime-config" => state.runtime_row(at, &object),
            "custom-title" => {
                state.title = object
                    .get("customTitle")
                    .and_then(Value::as_str)
                    .filter(|title| !title.is_empty())
                    .map(str::to_string);
            }
            "ai-title" => {
                state.ai_title = object
                    .get("aiTitle")
                    .and_then(Value::as_str)
                    .filter(|title| !title.is_empty())
                    .map(str::to_string);
            }
            "last-prompt" => {
                state.last_prompt = object
                    .get("lastPrompt")
                    .and_then(Value::as_str)
                    .filter(|prompt| !prompt.is_empty())
                    .map(str::to_string);
            }
            "workspace-directories" if state.cwd.is_none() => {
                state.cwd = object
                    .get("directories")
                    .and_then(Value::as_array)
                    .and_then(|directories| directories.first())
                    .and_then(Value::as_str)
                    .filter(|cwd| !cwd.is_empty())
                    .map(str::to_string);
            }
            _ => {}
        }
    }
    state.flush_assistant(pending.take());
    state.close_turn();

    let (session_percent, session_tokens) = if let Some(percent) = state.main_context_percent {
        (Some(percent), state.main_prompt_tokens)
    } else {
        (state.context_percent, state.prompt_tokens)
    };
    let prompt_tokens = session_tokens.or_else(|| {
        session_percent
            .zip(state.context_window)
            .map(|(percent, window)| (percent / 100.0 * window as f64) as i64)
    });
    if let Some(tokens) = prompt_tokens {
        for entry in &mut state.trajectory {
            if entry.tokens.is_none()
                && matches!(
                    entry.kind.as_str(),
                    "assistant" | "reasoning" | "tool" | "subagent"
                )
            {
                entry.tokens = Some(tokens);
            }
        }
    }

    let instructions: i64 = state.mcp_instructions.values().copied().sum();
    if instructions > 0 {
        for (server, bytes) in &state.mcp_instructions {
            if let Some(entry) = state.mcp.get_mut(server) {
                entry.catalog_bytes += bytes;
            } else {
                let mut entry = McpMeasure::new(server.clone(), *bytes);
                entry.status = "listed".into();
                state.mcp.insert(server.clone(), entry);
            }
        }
    }

    let skills_bytes: i64 = state.skills.iter().map(|skill| skill.catalog_bytes).sum();
    if skills_bytes > 0 {
        state.standing.insert(SliceKind::Skills, skills_bytes);
    }
    let mcp_bytes: i64 = state.mcp.values().map(|server| server.catalog_bytes).sum();
    if mcp_bytes > 0 {
        state.standing.insert(SliceKind::Mcp, mcp_bytes);
    }

    let mut mcp: Vec<McpMeasure> = state.mcp.into_values().collect();
    for entry in &mut mcp {
        entry.tools.sort();
    }
    let heavy = state.heavy.clone();
    let mut notes = Vec::new();
    if state.recorded_tokens {
        notes.push(
            "Qoder CLI recorded absolute input tokens on at least one request; the token figure is input + cache read + cache creation, not byte/4. The context figure still comes from usage.context_usage_ratio x runtime-config.contextWindow.".to_string(),
        );
    } else {
        notes.push(
            "Qoder CLI does not record the system prompt or absolute token counts. The context figure comes from usage.context_usage_ratio x runtime-config.contextWindow.".to_string(),
        );
    }
    if state.collapsed > 0 {
        notes.push("Streamed assistant rows repeat a message id; each row carries one fragment and the fragments are merged before counting.".to_string());
    }
    notes.push(
        "MCP catalogs come from mcp__server__tool attachments; the skill table combines the listing with SKILL.md reads.".to_string(),
    );
    if state.credits > 0.0 {
        notes.push(format!(
            "Qoder recorded {:.2} credits across {} requests.",
            state.credits, state.credit_requests
        ));
    }
    if state.subagent {
        notes.push("This transcript contains sidechain (subagent) rows.".to_string());
    }
    if state.saw_summary {
        notes.push("After a compaction the summary lives in a user message marked isCompactSummary; it is counted under Other.".to_string());
    }
    if session_percent.is_some() && state.context_window.is_none() {
        notes.push(
            "runtime-config did not record a context window; prompt tokens are not available."
                .to_string(),
        );
    }
    if truncated {
        notes.push("The file is longer than 64 MB and was not read in full.".to_string());
    }

    let mut report_reference = reference.clone();
    if report_reference.model.is_none() {
        report_reference.model = state.model.clone();
    }
    if report_reference.title.trim().is_empty() {
        report_reference.title = state
            .title
            .clone()
            .or_else(|| state.ai_title.clone())
            .or_else(|| {
                state
                    .last_prompt
                    .as_deref()
                    .map(|prompt| preview(prompt, 90))
            })
            .unwrap_or_default();
    }
    if report_reference.cwd.trim().is_empty() {
        if let Some(cwd) = state.cwd.clone() {
            report_reference.cwd = cwd;
        }
    }
    SessionReport {
        reference: report_reference,
        standing: Slice::pack(&state.standing),
        transcript: Slice::pack(&state.transcript),
        sections: Vec::new(),
        skills: StableOrder::skills_by_reads(state.skills),
        mcp: StableOrder::mcp_by_catalog(mcp),
        tools: StableOrder::tools_by_calls(state.tools.into_values()),
        turns: state.turns,
        trajectory: state.trajectory,
        heavy: StableOrder::heavy(heavy, 5),
        steering: Vec::new(),
        context_percent: session_percent.or(reference.context_percent),
        context_window: state.context_window,
        prompt_tokens,
        notes,
        truncated,
    }
}
