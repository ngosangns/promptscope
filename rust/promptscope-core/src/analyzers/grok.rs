use crate::json::{compact_len, consider_heavy, content_text, count, int};
use crate::models::*;
use crate::order::StableOrder;
use crate::text::*;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub const DIGEST_CAP: i64 = 512 * 1024;
pub const REPORT_CAP: i64 = 48 * 1024 * 1024;
pub const UPDATES_CAP: i64 = 256 * 1024 * 1024;

pub struct GrokAnalyzer;

impl GrokAnalyzer {
    pub fn digest(reference: &SessionRef) -> SessionDigest {
        Self::analyze(reference, false).digest()
    }

    pub fn report(reference: &SessionRef) -> SessionReport {
        Self::analyze(reference, true)
    }

    pub fn analyze(reference: &SessionRef, full: bool) -> SessionReport {
        let root = Path::new(&reference.locator);
        let mut notes: Vec<String> = Vec::new();

        let system_url = root.join("system_prompt.txt");
        let system_text = std::fs::read_to_string(&system_url).unwrap_or_default();
        let system_bytes = if system_text.is_empty() {
            0
        } else {
            file_size(&system_url)
        };
        let sections = sections(&system_text);

        let mut tools = tool_definitions(&root.join("tool_definitions.json"));
        let tool_def_bytes: i64 = tools.iter().map(|tool| tool.definition_bytes).sum();
        if tools.is_empty() && file_size(&root.join("tool_definitions.json")) > 0 {
            notes.push("Could not read tool_definitions.json.".into());
        }

        let mut skills: Vec<SkillMeasure> = Vec::new();
        let mut mcp: Vec<McpMeasure> = Vec::new();
        let mut rules_bytes = 0i64;
        let mut other_reminder_bytes = 0i64;
        let mut standing_skills = 0i64;
        let mut standing_mcp = 0i64;
        let mut saw_compaction = false;
        let mut saw_query = false;

        let mut transcript: HashMap<SliceKind, i64> = HashMap::new();
        let mut turns: Vec<TurnMeasure> = Vec::new();
        let mut current_turn: Option<usize> = None;
        let mut call_names: HashMap<String, String> = HashMap::new();
        let mut heavy: Vec<(String, i64)> = Vec::new();
        let mut turn_user = 0i64;
        let mut turn_reply = 0i64;
        let mut chat_trail: Vec<TrajectoryEntry> = Vec::new();
        let mut chat_trail_tool: HashMap<String, usize> = HashMap::new();

        let chat_url = root.join("chat_history.jsonl");
        let cap = if full { REPORT_CAP } else { DIGEST_CAP };
        let truncated = for_each_line(&chat_url, cap, |line| {
            let Some(object) = JsonFile::line_object(line) else {
                return true;
            };
            let kind = object.get("type").and_then(Value::as_str).unwrap_or("");
            let reason = object.get("synthetic_reason").and_then(Value::as_str);
            let text = content_text(object.get("content"));
            let text_bytes = text.len() as i64;

            if kind == "compaction_meta" || reason == Some("compaction_meta") {
                saw_compaction = true;
            }

            if kind == "system" {
                add(&mut transcript, SliceKind::System, text_bytes);
                return !(!full && saw_query);
            }
            if kind == "reasoning" {
                let stored = encrypted_bytes(&object);
                let bytes = if stored > 0 { stored } else { text_bytes };
                add(&mut transcript, SliceKind::Reasoning, bytes);
                if full {
                    let turn = (turns.len().max(1)) as i64;
                    let index = chat_trail.len();
                    chat_trail.push(TrajectoryEntry {
                        index,
                        at: None,
                        turn,
                        kind: "reasoning".into(),
                        label: "reasoning".into(),
                        bytes,
                        duration_ms: None,
                        failed: false,
                        tokens: None,
                    });
                }
                if current_turn.is_some() {
                    turn_reply += bytes;
                }
                return true;
            }
            if kind == "assistant" {
                add(&mut transcript, SliceKind::Assistant, text_bytes);
                turn_reply += text_bytes;
                if full && text_bytes > 0 {
                    let index = chat_trail.len();
                    chat_trail.push(TrajectoryEntry {
                        index,
                        at: None,
                        turn: (turns.len().max(1)) as i64,
                        kind: "assistant".into(),
                        label: preview(&text, 80),
                        bytes: text_bytes,
                        duration_ms: None,
                        failed: false,
                        tokens: None,
                    });
                }
                if let Some(calls) = object.get("tool_calls").and_then(Value::as_array) {
                    for call in calls {
                        let id = call.get("id").and_then(Value::as_str).unwrap_or("");
                        let name = call.get("name").and_then(Value::as_str).unwrap_or("tool");
                        if !id.is_empty() {
                            call_names.insert(id.to_string(), name.to_string());
                        }
                        let arguments = call.get("arguments").and_then(Value::as_str).unwrap_or("");
                        if full {
                            if !id.is_empty() {
                                chat_trail_tool.insert(id.to_string(), chat_trail.len());
                            }
                            let index = chat_trail.len();
                            chat_trail.push(TrajectoryEntry {
                                index,
                                at: None,
                                turn: (turns.len().max(1)) as i64,
                                kind: "tool".into(),
                                label: name.to_string(),
                                bytes: arguments.len() as i64,
                                duration_ms: None,
                                failed: false,
                                tokens: None,
                            });
                        }
                        note_tool(&mut tools, name, true, 0);
                        note_skill_reads(&mut skills, arguments);
                    }
                }
                return true;
            }
            if kind == "tool_result" {
                add(&mut transcript, SliceKind::ToolResult, text_bytes);
                turn_reply += text_bytes;
                let id = object
                    .get("tool_call_id")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let name = call_names.get(id).cloned().unwrap_or_else(|| "tool".into());
                if full {
                    if let Some(index) = chat_trail_tool.get(id).copied() {
                        if index < chat_trail.len() {
                            chat_trail[index].bytes += text_bytes;
                        }
                    }
                }
                note_tool(&mut tools, &name, false, text_bytes);
                consider_heavy(&mut heavy, &name, text_bytes);
                return true;
            }

            let is_query = user_query(&text).is_some() && reason.is_none();
            if reason == Some("system_reminder")
                || (!is_query
                    && (text.contains("<user_rules")
                        || text.contains("<user_info")
                        || text.contains("skills are available")
                        || text.contains("MCP servers")))
            {
                if text.contains("skills are available") {
                    let parsed = attach_disk(crate::text::skills(&text));
                    preserve_reads(&mut skills, parsed);
                    standing_skills = text_bytes;
                    add(&mut transcript, SliceKind::Skills, text_bytes);
                } else if text.contains("MCP servers") {
                    mcp = mcp_servers(&text);
                    standing_mcp = text_bytes;
                    add(&mut transcript, SliceKind::Mcp, text_bytes);
                } else if text.contains("<user_rules")
                    || text.contains("<user_info")
                    || text.contains("<rules>")
                {
                    rules_bytes = text_bytes;
                    add(&mut transcript, SliceKind::Rules, text_bytes);
                } else {
                    other_reminder_bytes += text_bytes;
                    add(&mut transcript, SliceKind::Other, text_bytes);
                }
                return true;
            }

            if is_query {
                close_turn(&mut turns, current_turn, turn_user, turn_reply);
                let query = user_query(&text).unwrap_or_else(|| text.clone());
                let turn_index = turns.len();
                turns.push(TurnMeasure {
                    index: turn_index as i64 + 1,
                    preview: preview(&query, 90),
                    user_bytes: text_bytes,
                    reply_bytes: 0,
                });
                current_turn = Some(turn_index);
                turn_user = text_bytes;
                turn_reply = 0;
                add(&mut transcript, SliceKind::User, text_bytes);
                if full {
                    let index = chat_trail.len();
                    chat_trail.push(TrajectoryEntry {
                        index,
                        at: None,
                        turn: turn_index as i64 + 1,
                        kind: "user".into(),
                        label: preview(&query, 80),
                        bytes: text_bytes,
                        duration_ms: None,
                        failed: false,
                        tokens: None,
                    });
                }
                saw_query = true;
                return full;
            }

            if kind == "user" {
                if reason.is_some() {
                    add(&mut transcript, SliceKind::Other, text_bytes);
                } else {
                    add(&mut transcript, SliceKind::User, text_bytes);
                    turn_reply += text_bytes;
                }
                return true;
            }
            add(
                &mut transcript,
                SliceKind::Other,
                text_bytes.max(line.len() as i64),
            );
            true
        });

        close_turn(&mut turns, current_turn, turn_user, turn_reply);

        let mut trajectory: Vec<TrajectoryEntry> = Vec::new();
        if full {
            let streamed = stream_trajectory(&root.join("updates.jsonl"));
            trajectory = streamed.entries;
            if streamed.truncated {
                notes.push(format!(
                    "updates.jsonl is longer than {}; the timeline stops there.",
                    ByteFormat::bytes(UPDATES_CAP)
                ));
            }
            if trajectory.is_empty() {
                trajectory = chat_trail;
                if !trajectory.is_empty() {
                    notes.push(
                        "No updates.jsonl stream with events. The trajectory comes from chat_history.jsonl and has no clock."
                            .into(),
                    );
                }
            }
        }

        merge_events(&root.join("events.jsonl"), &mut mcp);

        if system_text.is_empty() {
            notes.push("The session has no system_prompt.txt.".into());
        }
        if skills.is_empty() {
            notes.push("No skill catalog found at the start of the chat history.".into());
        }
        if saw_compaction {
            notes.push(
                "The session was compacted. The transcript on disk is larger than the remaining context."
                    .into(),
            );
        }
        if truncated {
            notes.push(if full {
                format!(
                    "The transcript is longer than {}; the rest is not counted.",
                    ByteFormat::bytes(REPORT_CAP)
                )
            } else {
                format!(
                    "The quick measure reads only the first {} of the transcript.",
                    ByteFormat::bytes(DIGEST_CAP)
                )
            });
        }
        notes.push("Tokens are a byte/4 estimate, not the model's tokenizer.".into());
        notes.push("MCP tool schemas are not part of the prompt. Grok loads them through search_tool. The MCP figure here is the server description block.".into());

        let standing = Slice::non_empty(vec![
            Slice::new(
                SliceKind::System,
                if system_bytes > 0 {
                    system_bytes
                } else {
                    *transcript.get(&SliceKind::System).unwrap_or(&0)
                },
            ),
            Slice::new(SliceKind::Skills, standing_skills),
            Slice::new(SliceKind::Mcp, standing_mcp),
            Slice::new(SliceKind::Rules, rules_bytes),
            Slice::new(SliceKind::ToolDefs, tool_def_bytes),
            Slice::new(SliceKind::Other, other_reminder_bytes),
        ]);

        let ranked_tools =
            StableOrder::tools_by_weight(tools.into_iter().filter(|tool| {
                tool.definition_bytes > 0 || tool.calls > 0 || tool.result_bytes > 0
            }));

        SessionReport {
            reference: reference.clone(),
            standing,
            transcript: Slice::pack(&transcript),
            sections,
            skills: StableOrder::skills_by_catalog(skills),
            mcp: StableOrder::mcp_by_catalog(mcp),
            tools: ranked_tools,
            turns,
            trajectory,
            heavy: StableOrder::heavy(heavy, 8),
            steering: Vec::new(),
            context_percent: None,
            context_window: None,
            prompt_tokens: None,
            notes,
            truncated: truncated && full,
        }
    }
}

fn add(map: &mut HashMap<SliceKind, i64>, kind: SliceKind, bytes: i64) {
    if bytes <= 0 {
        return;
    }
    *map.entry(kind).or_insert(0) += bytes;
}

fn close_turn(
    turns: &mut [TurnMeasure],
    current: Option<usize>,
    user_bytes: i64,
    reply_bytes: i64,
) {
    let Some(index) = current else { return };
    if index >= turns.len() {
        return;
    }
    turns[index].user_bytes = user_bytes;
    turns[index].reply_bytes = reply_bytes;
}

fn encrypted_bytes(object: &Value) -> i64 {
    if let Some(text) = object.get("encrypted_content").and_then(Value::as_str) {
        return text.len() as i64;
    }
    if let Some(text) = object.get("summary").and_then(Value::as_str) {
        return text.len() as i64;
    }
    0
}

fn tool_definitions(path: &Path) -> Vec<ToolMeasure> {
    let size = file_size(path);
    if size == 0 || size >= 8_000_000 {
        return Vec::new();
    }
    let Ok(data) = std::fs::read(path) else {
        return Vec::new();
    };
    let Ok(Value::Array(list)) = serde_json::from_slice::<Value>(&data) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|item| {
            if !item.is_object() {
                return None;
            }
            let name = item
                .get("function")
                .and_then(|function| function.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("tool");
            Some(ToolMeasure {
                name: name.to_string(),
                definition_bytes: compact_len(item),
                calls: 0,
                result_bytes: 0,
            })
        })
        .collect()
}

fn note_tool(tools: &mut Vec<ToolMeasure>, name: &str, call: bool, result_bytes: i64) {
    if let Some(row) = tools.iter_mut().find(|row| row.name == name) {
        row.calls += if call { 1 } else { 0 };
        row.result_bytes += result_bytes;
        return;
    }
    tools.push(ToolMeasure {
        name: name.to_string(),
        definition_bytes: 0,
        calls: if call { 1 } else { 0 },
        result_bytes,
    });
}

fn preserve_reads(existing: &mut Vec<SkillMeasure>, replacement: Vec<SkillMeasure>) {
    let mut reads: HashMap<String, i64> = HashMap::new();
    for skill in existing.iter() {
        *reads.entry(skill.name.clone()).or_insert(0) += skill.read_count;
    }
    *existing = replacement
        .into_iter()
        .map(|mut skill| {
            skill.read_count = *reads.get(&skill.name).unwrap_or(&0);
            skill
        })
        .collect();
}

fn note_skill_reads(skills: &mut Vec<SkillMeasure>, arguments: &str) {
    let arguments = normalize_slashes(arguments);
    if arguments.is_empty() {
        return;
    }
    let mut hit: HashSet<String> = HashSet::new();
    for skill in skills.iter_mut() {
        let path_hit = skill
            .path
            .as_deref()
            .map(|path| arguments.contains(path))
            .unwrap_or(false);
        let name_hit = arguments.contains(&format!("/skills/{}/SKILL.md", skill.name))
            || arguments.contains(&format!("/skills/{}\\SKILL.md", skill.name));
        if path_hit || name_hit {
            skill.read_count += 1;
            hit.insert(skill.name.clone());
        }
    }
    for path in skill_paths(&arguments) {
        let Some(name) = skill_name(&path) else {
            continue;
        };
        if hit.contains(&name) {
            continue;
        }
        if let Some(skill) = skills.iter_mut().find(|skill| skill.name == name) {
            skill.read_count += 1;
        } else {
            skills.push(SkillMeasure {
                name: name.clone(),
                catalog_bytes: 0,
                summary: "Read from a tool, not in the catalog.".into(),
                path: Some(path.clone()),
                origin: "project".into(),
                disk_bytes: SkillFiles::disk_bytes(Some(&path)),
                read_count: 1,
            });
        }
        hit.insert(name);
    }
}

fn attach_disk(skills: Vec<SkillMeasure>) -> Vec<SkillMeasure> {
    skills
        .into_iter()
        .map(|mut skill| {
            skill.disk_bytes = SkillFiles::disk_bytes(skill.path.as_deref());
            skill
        })
        .collect()
}

fn merge_events(path: &Path, mcp: &mut Vec<McpMeasure>) {
    if file_size(path) <= 0 {
        return;
    }
    let mut live: HashMap<String, (String, Vec<String>, Option<i64>)> = HashMap::new();
    for_each_line(path, 400_000, |line| {
        if !line.contains("mcp_server_") {
            return true;
        }
        let Some(object) = JsonFile::line_object(line) else {
            return true;
        };
        let kind = object.get("type").and_then(Value::as_str).unwrap_or("");
        let name = object
            .get("server_name")
            .and_then(Value::as_str)
            .unwrap_or("");
        if name.is_empty() {
            return true;
        }
        if kind == "mcp_server_connected" {
            let tools = object
                .get("tools")
                .and_then(Value::as_array)
                .map(|tools| {
                    tools
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect::<Vec<String>>()
                })
                .unwrap_or_default();
            let count = object
                .get("tool_count")
                .and_then(Value::as_i64)
                .unwrap_or(tools.len() as i64);
            live.insert(name.to_string(), ("connected".into(), tools, Some(count)));
        } else if kind == "mcp_server_failed" {
            let error = object
                .get("error_type")
                .and_then(Value::as_str)
                .unwrap_or("failed");
            let status = if error == "auth_required" {
                "auth"
            } else {
                "failed"
            };
            let count = live.get(name).and_then(|row| row.2);
            live.insert(name.to_string(), (status.into(), Vec::new(), count));
        }
        true
    });
    for (name, info) in live {
        if let Some(index) = mcp.iter().position(|server| server.name == name) {
            mcp[index].tool_count = info.2.or(mcp[index].tool_count);
            mcp[index].status = info.0;
            mcp[index].tools = info.1;
        } else {
            mcp.push(McpMeasure {
                name,
                catalog_bytes: 0,
                tool_count: info.2,
                status: info.0,
                tools: info.1,
                blurb: String::new(),
            });
        }
    }
}

struct StreamState {
    entries: Vec<TrajectoryEntry>,
    open: HashMap<String, usize>,
    turn: i64,
    last_chunk: Option<(String, usize)>,
    compaction_at: Option<usize>,
    prompt_tokens: Option<i64>,
}

impl StreamState {
    fn chunk(&mut self, kind: &str, text: &str, at: Option<i64>) {
        if text.is_empty() {
            return;
        }
        if let Some((last_kind, index)) = &self.last_chunk {
            if last_kind == kind && *index < self.entries.len() {
                self.entries[*index].bytes += text.len() as i64;
                close_entry(&mut self.entries, Some(*index), at, 0, false);
                return;
            }
        }
        let index = self.entries.len();
        self.last_chunk = Some((kind.to_string(), index));
        self.entries.push(TrajectoryEntry {
            index,
            at,
            turn: self.turn.max(1),
            kind: kind.to_string(),
            label: if kind == "reasoning" {
                "reasoning".into()
            } else {
                preview(text, 80)
            },
            bytes: text.len() as i64,
            duration_ms: None,
            failed: false,
            tokens: self.prompt_tokens,
        });
    }
}

struct Streamed {
    entries: Vec<TrajectoryEntry>,
    truncated: bool,
}

fn stream_trajectory(path: &Path) -> Streamed {
    if file_size(path) <= 0 {
        return Streamed {
            entries: Vec::new(),
            truncated: false,
        };
    }
    let mut state = StreamState {
        entries: Vec::new(),
        open: HashMap::new(),
        turn: 0,
        last_chunk: None,
        compaction_at: None,
        prompt_tokens: None,
    };

    let wanted = [
        "user_message_chunk",
        "agent_message_chunk",
        "agent_thought_chunk",
        "tool_call\"",
        "auto_compact_",
        "retry_state",
        "turn_completed",
    ];
    let truncated = for_each_line(path, UPDATES_CAP, |line| {
        let marked = wanted
            .iter()
            .any(|marker| line.contains(&format!("\"sessionUpdate\":\"{marker}")));
        let finished = line.contains("\"sessionUpdate\":\"tool_call_update\"")
            && (line.contains("\"status\":\"completed\"")
                || line.contains("\"status\":\"failed\""));
        if !marked && !finished {
            return true;
        }
        let Some(object) = JsonFile::line_object(line) else {
            return true;
        };
        let Some(params) = object.get("params") else {
            return true;
        };
        let Some(update) = params.get("update") else {
            return true;
        };
        let Some(kind) = update.get("sessionUpdate").and_then(Value::as_str) else {
            return true;
        };
        let meta = params.get("_meta");
        let at = clock_millis(meta.and_then(|meta| meta.get("agentTimestampMs")))
            .or_else(|| clock_millis(object.get("timestamp")));
        if let Some(used) = count(meta.and_then(|meta| meta.get("totalTokens"))) {
            if used > 0 {
                state.prompt_tokens = Some(used);
            }
        }
        let content = update.get("content");
        let text = content
            .and_then(|content| content.get("text"))
            .and_then(Value::as_str)
            .unwrap_or("");

        match kind {
            "user_message_chunk" => {
                let prompt_index =
                    count(update.get("_meta").and_then(|meta| meta.get("promptIndex")));
                if let Some((last_kind, last_index)) = state.last_chunk.clone() {
                    if last_kind == "user"
                        && last_index < state.entries.len()
                        && (prompt_index.is_none()
                            || prompt_index.map(|value| value + 1)
                                == Some(state.entries[last_index].turn))
                    {
                        state.entries[last_index].bytes += text.len() as i64;
                        return true;
                    }
                }
                state.turn = prompt_index
                    .map(|value| value + 1)
                    .unwrap_or(state.turn + 1);
                let index = state.entries.len();
                state.last_chunk = Some(("user".into(), index));
                state.entries.push(TrajectoryEntry {
                    index,
                    at,
                    turn: state.turn,
                    kind: "user".into(),
                    label: preview(text, 80),
                    bytes: text.len() as i64,
                    duration_ms: None,
                    failed: false,
                    tokens: None,
                });
            }
            "agent_message_chunk" => state.chunk("assistant", text, at),
            "agent_thought_chunk" => state.chunk("reasoning", text, at),
            "tool_call" => {
                state.last_chunk = None;
                let tool = update.get("_meta").and_then(|meta| meta.get("x.ai/tool"));
                let title = update
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("tool");
                let name = tool
                    .and_then(|tool| tool.get("name"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| title.split(':').next().unwrap_or(title).trim().to_string());
                let id = update
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let input = update.get("rawInput");
                let size = input.map(compact_len).unwrap_or(0);
                let label = TrailLabel::tool(
                    &name,
                    tool.and_then(|tool| tool.get("input")).or(input),
                    None,
                );
                let index = state.entries.len();
                state.entries.push(TrajectoryEntry {
                    index,
                    at,
                    turn: state.turn.max(1),
                    kind: if TrailLabel::is_subagent(&name) {
                        "subagent".into()
                    } else {
                        "tool".into()
                    },
                    label,
                    bytes: size,
                    duration_ms: None,
                    failed: false,
                    tokens: state.prompt_tokens,
                });
                if !id.is_empty() {
                    state.open.insert(id.to_string(), index);
                }
            }
            "tool_call_update" => {
                let id = update
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let Some(index) = state.open.remove(id) else {
                    return true;
                };
                if index >= state.entries.len() {
                    return true;
                }
                let mut output = 0i64;
                if let Some(parts) = update.get("content").and_then(Value::as_array) {
                    output = parts
                        .iter()
                        .map(|part| {
                            part.get("content")
                                .and_then(|content| content.get("text"))
                                .and_then(Value::as_str)
                                .map(|text| text.len() as i64)
                                .unwrap_or(0)
                        })
                        .sum();
                }
                if output == 0 {
                    if let Some(raw) = update.get("rawOutput") {
                        output = compact_len(raw);
                    }
                }
                let failed = update.get("status").and_then(Value::as_str) == Some("failed");
                close_entry(&mut state.entries, Some(index), at, output, failed);
            }
            "auto_compact_started" => {
                state.last_chunk = None;
                let used = count(update.get("tokens_used"));
                let index = state.entries.len();
                state.entries.push(TrajectoryEntry {
                    index,
                    at,
                    turn: state.turn.max(1),
                    kind: "compaction".into(),
                    label: used
                        .map(|used| format!("compaction at {used} tokens"))
                        .unwrap_or_else(|| "compaction started".into()),
                    bytes: 0,
                    duration_ms: None,
                    failed: false,
                    tokens: used,
                });
                state.compaction_at = Some(index);
            }
            "auto_compact_completed" => {
                if let Some(index) = state.compaction_at {
                    if index < state.entries.len() {
                        if let (Some(before), Some(after)) = (
                            count(update.get("tokens_before")),
                            count(update.get("tokens_after")),
                        ) {
                            state.entries[index].label =
                                format!("compaction {before} → {after} tokens");
                        }
                        if let Some(ms) = int(update.get("elapsed_ms")) {
                            state.entries[index].duration_ms = Some(ms);
                        }
                    }
                }
                state.compaction_at = None;
                if let Some(after) = count(update.get("tokens_after")) {
                    state.prompt_tokens = Some(after);
                }
            }
            "retry_state" => {
                state.last_chunk = None;
                let attempt = int(update.get("attempt"))
                    .map(|attempt| {
                        format!(
                            " {}/{}",
                            attempt,
                            int(update.get("max_retries")).unwrap_or(0)
                        )
                    })
                    .unwrap_or_default();
                let index = state.entries.len();
                state.entries.push(TrajectoryEntry {
                    index,
                    at,
                    turn: state.turn.max(1),
                    kind: "retry".into(),
                    label: format!(
                        "retry{attempt} · {}",
                        preview(
                            update.get("reason").and_then(Value::as_str).unwrap_or(""),
                            60
                        )
                    ),
                    bytes: 0,
                    duration_ms: None,
                    failed: true,
                    tokens: None,
                });
            }
            "turn_completed" => {
                state.last_chunk = None;
                let reason = update
                    .get("stop_reason")
                    .and_then(Value::as_str)
                    .unwrap_or("end_turn");
                if let Some(ms) = int(update.get("elapsed_ms")) {
                    if let Some(index) = state
                        .entries
                        .iter()
                        .rposition(|entry| entry.kind == "user" && entry.turn == state.turn.max(1))
                    {
                        if state.entries[index].duration_ms.is_none() {
                            state.entries[index].duration_ms = Some(ms);
                        }
                    }
                }
                if reason != "end_turn" {
                    let index = state.entries.len();
                    state.entries.push(TrajectoryEntry {
                        index,
                        at,
                        turn: state.turn.max(1),
                        kind: "error".into(),
                        label: format!("turn {reason}"),
                        bytes: 0,
                        duration_ms: None,
                        failed: true,
                        tokens: None,
                    });
                }
            }
            _ => {}
        }
        true
    });
    Streamed {
        entries: state.entries,
        truncated,
    }
}
