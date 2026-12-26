use crate::json::{consider_heavy, count, double, percent, string_value};
use crate::models::*;
use crate::order::StableOrder;
use crate::text::*;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub struct KiroIdeAnalyzer;

impl KiroIdeAnalyzer {
    pub fn report(reference: &SessionRef) -> SessionReport {
        let root = Path::new(&reference.locator);
        let mut notes = vec![
            "Kiro does not record the full system prompt in the session. The standing prompt here is the steering files placed into context.".to_string(),
            "The skill catalog is not in the log. The skill table lists the SKILL.md files the agent read.".to_string(),
        ];
        let mut transcript: HashMap<SliceKind, i64> = HashMap::new();
        let mut tools: HashMap<String, ToolMeasure> = HashMap::new();
        let mut call_names: HashMap<String, String> = HashMap::new();
        let mut skills: HashMap<String, SkillMeasure> = HashMap::new();
        let mut steering: Vec<NamedBytes> = Vec::new();
        let mut turns: Vec<TurnMeasure> = Vec::new();
        let mut trajectory: Vec<TrajectoryEntry> = Vec::new();
        let mut heavy: Vec<(String, i64)> = Vec::new();
        let mut context_percent: Option<f64> = None;
        let mut credits = 0.0f64;
        let mut turn_user = 0i64;
        let mut turn_reply = 0i64;
        let mut saw_turn = false;
        let mut call_entries: HashMap<String, usize> = HashMap::new();
        let mut approvals: HashMap<String, usize> = HashMap::new();
        let mut subagents: HashMap<String, usize> = HashMap::new();
        let mut turn_entry: Option<usize> = None;
        let mut last_event_at: Option<i64> = None;
        let mut hook_runs = 0i64;

        let messages = root.join("messages.jsonl");
        let truncated = for_each_line(&messages, crate::analyzers::grok::REPORT_CAP, |line| {
            let Some(object) = JsonFile::line_object(line) else {
                return true;
            };
            let payload = if object.is_object() {
                object
                    .get("payload")
                    .filter(|value| value.is_object())
                    .unwrap_or(&object)
            } else {
                &object
            };
            let kind = payload.get("type").and_then(Value::as_str).unwrap_or("");
            let at = kiro_millis(object.get("timestamp"));
            let keep_last = kind != "ContextualHookInvoked" && kind != "session_metadata";

            match kind {
                "user" => {
                    let text = payload.get("content").and_then(Value::as_str).unwrap_or("");
                    let bytes = text.len() as i64;
                    add(&mut transcript, SliceKind::User, bytes);
                    if saw_turn && !turns.is_empty() {
                        let index = turns.len() - 1;
                        turns[index].user_bytes = turn_user;
                        turns[index].reply_bytes = turn_reply;
                    }
                    let turn_number = turns.len() as i64 + 1;
                    turns.push(TurnMeasure {
                        index: turn_number,
                        preview: preview(text, 90),
                        user_bytes: bytes,
                        reply_bytes: 0,
                    });
                    turn_entry = Some(push_entry(
                        &mut trajectory,
                        at,
                        turn_number,
                        "user",
                        preview(text, 90),
                        bytes,
                    ));
                    turn_user = bytes;
                    turn_reply = 0;
                    saw_turn = true;
                }
                "assistant" => {
                    let text = payload.get("content").and_then(Value::as_str).unwrap_or("");
                    let bytes = text.len() as i64;
                    add(&mut transcript, SliceKind::Assistant, bytes);
                    turn_reply += bytes;
                    let reasoning =
                        payload.get("operationType").and_then(Value::as_str) == Some("Reasoning");
                    let duration = match (last_event_at, at) {
                        (Some(start), Some(end)) if end >= start => Some(end - start),
                        _ => None,
                    };
                    let mut entry = TrajectoryEntry::new(
                        trajectory.len(),
                        at,
                        turns.len().max(1) as i64,
                        if reasoning { "reasoning" } else { "assistant" },
                        if reasoning {
                            "reasoning".to_string()
                        } else {
                            preview(text, 80)
                        },
                    );
                    entry.bytes = bytes;
                    entry.duration_ms = duration;
                    trajectory.push(entry);
                }
                "tool_call" => {
                    let name = payload
                        .get("toolName")
                        .and_then(Value::as_str)
                        .unwrap_or("tool");
                    let id = payload
                        .get("toolCallId")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if !id.is_empty() {
                        call_names.insert(id.to_string(), name.to_string());
                    }
                    let args = string_value(payload.get("args"));
                    add(&mut transcript, SliceKind::Other, args.len() as i64);
                    bump_tool(&mut tools, name, true, 0);
                    absorb_skills(&args, &mut skills);
                    let status = payload.get("status").and_then(Value::as_str).unwrap_or("");
                    let index = push_entry(
                        &mut trajectory,
                        at,
                        turns.len().max(1) as i64,
                        if TrailLabel::is_subagent(name) {
                            "subagent"
                        } else {
                            "tool"
                        },
                        TrailLabel::tool(name, payload.get("args"), None),
                        args.len() as i64,
                    );
                    trajectory[index].failed = status == "denied" || status == "failed";
                    if !id.is_empty() {
                        call_entries.insert(id.to_string(), index);
                    }
                }
                "tool_result" => {
                    let text = match payload.get("content") {
                        Some(Value::String(text)) => text.clone(),
                        other => string_value(other),
                    };
                    let bytes = text.len() as i64;
                    add(&mut transcript, SliceKind::ToolResult, bytes);
                    turn_reply += bytes;
                    let id = payload
                        .get("toolCallId")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let name = call_names.get(id).cloned().unwrap_or_else(|| "tool".into());
                    bump_tool(&mut tools, &name, false, bytes);
                    consider_heavy(&mut heavy, &name, bytes);
                    close_entry(
                        &mut trajectory,
                        call_entries.remove(id),
                        at,
                        bytes,
                        payload.get("success").and_then(Value::as_bool) == Some(false),
                    );
                }
                "pending_interaction" => {
                    let id = payload
                        .get("toolCallId")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let question = payload
                        .get("question")
                        .and_then(Value::as_str)
                        .unwrap_or("approval");
                    let index = push_entry(
                        &mut trajectory,
                        at,
                        turns.len().max(1) as i64,
                        "approval",
                        format!("waiting · {}", preview(question, 60)),
                        0,
                    );
                    if !id.is_empty() {
                        approvals.insert(id.to_string(), index);
                    }
                }
                "interaction_resolved" => {
                    let id = payload
                        .get("toolCallId")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let chosen = payload
                        .get("selectedOption")
                        .and_then(Value::as_str)
                        .or_else(|| payload.get("outcome").and_then(Value::as_str))
                        .unwrap_or("");
                    let failed = chosen == "reject"
                        || chosen == "cancelled"
                        || payload.get("outcome").and_then(Value::as_str) == Some("cancelled");
                    close_entry(&mut trajectory, approvals.get(id).copied(), at, 0, failed);
                    if let Some(index) = approvals.get(id).copied() {
                        if index < trajectory.len() && !chosen.is_empty() {
                            trajectory[index].label += &format!(" → {chosen}");
                        }
                    }
                }
                "sub_agent_start" => {
                    let id = payload
                        .get("subSessionId")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let name = payload
                        .get("subAgentName")
                        .and_then(Value::as_str)
                        .unwrap_or("agent");
                    let detail = payload
                        .get("explanation")
                        .and_then(Value::as_str)
                        .or_else(|| payload.get("prompt").and_then(Value::as_str))
                        .unwrap_or("");
                    let index = push_entry(
                        &mut trajectory,
                        at,
                        turns.len().max(1) as i64,
                        "subagent",
                        format!("{name} · {}", preview(detail, 60)),
                        payload
                            .get("prompt")
                            .and_then(Value::as_str)
                            .map(|text| text.len() as i64)
                            .unwrap_or(0),
                    );
                    if !id.is_empty() {
                        subagents.insert(id.to_string(), index);
                    }
                }
                "sub_agent_complete" => {
                    let id = payload
                        .get("subSessionId")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let bytes = payload
                        .get("response")
                        .and_then(Value::as_str)
                        .map(|text| text.len() as i64)
                        .unwrap_or(0);
                    let failed = payload
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("success")
                        != "success";
                    close_entry(
                        &mut trajectory,
                        subagents.get(id).copied(),
                        at,
                        bytes,
                        failed,
                    );
                }
                "ContextualHookInvoked" => hook_runs += 1,
                "turn_end" => {
                    let reason = payload
                        .get("stopReason")
                        .and_then(Value::as_str)
                        .unwrap_or("end_turn");
                    close_entry(&mut trajectory, turn_entry, at, 0, false);
                    if reason != "end_turn" {
                        let index = push_entry(
                            &mut trajectory,
                            at,
                            turns.len().max(1) as i64,
                            "error",
                            format!("turn {reason}"),
                            0,
                        );
                        trajectory[index].failed = true;
                    }
                }
                "steering_inclusion" => {
                    let docs: Vec<String> = payload
                        .get("documents")
                        .and_then(Value::as_array)
                        .map(|docs| {
                            docs.iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_default();
                    steering = docs
                        .iter()
                        .map(|doc| {
                            let path = path_of(doc);
                            let bytes = SkillFiles::disk_bytes(Some(&path)).unwrap_or(0);
                            NamedBytes::with_detail(path, bytes, "steering")
                        })
                        .collect();
                    push_entry(
                        &mut trajectory,
                        at,
                        turns.len().max(1) as i64,
                        "notice",
                        format!("steering · {} files", docs.len()),
                        0,
                    );
                }
                "session_metadata" => {
                    if payload.get("key").and_then(Value::as_str) == Some("contextUsage") {
                        context_percent = percent(
                            payload
                                .get("value")
                                .and_then(|value| value.get("usagePercentage")),
                        )
                        .or(context_percent);
                    }
                }
                "usage_summary" => {
                    let rows = payload
                        .get("promptTurnSummaries")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    let turn_credits: f64 = rows
                        .iter()
                        .map(|row| double(row.get("usage")).unwrap_or(0.0))
                        .sum();
                    credits += turn_credits;
                    let elapsed = double(payload.get("elapsedTime")).map(|value| value as i64);
                    let used: HashSet<&str> = rows
                        .iter()
                        .flat_map(|row| {
                            row.get("usedTools")
                                .and_then(Value::as_array)
                                .map(|tools| {
                                    tools.iter().filter_map(Value::as_str).collect::<Vec<_>>()
                                })
                                .unwrap_or_default()
                        })
                        .collect();
                    let status = payload
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("done");
                    let index = push_entry(
                        &mut trajectory,
                        at,
                        turns.len().max(1) as i64,
                        "notice",
                        format!(
                            "{turn_credits:.2} credits · {} tools · {status}",
                            used.len()
                        ),
                        0,
                    );
                    trajectory[index].duration_ms = elapsed;
                    trajectory[index].failed = payload
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("success")
                        != "success";
                }
                _ => {}
            }
            if keep_last {
                last_event_at = at.or(last_event_at);
            }
            true
        });
        if saw_turn && !turns.is_empty() {
            let index = turns.len() - 1;
            turns[index].user_bytes = turn_user;
            turns[index].reply_bytes = turn_reply;
        }
        if truncated {
            notes.push("The transcript is longer than the read limit.".into());
        }
        if hook_runs > 0 {
            notes.push(format!(
                "{hook_runs} hook runs are counted but not drawn as events."
            ));
        }
        notes.push("Kiro stamps a tool call and its result at the same instant, so tool rows have no duration. Reasoning and reply rows show the wait since the previous event.".into());
        if credits > 0.0 {
            notes.push(format!(
                "Kiro recorded {credits:.2} credits for the completed turns."
            ));
        }
        if let Some(percent) = context_percent {
            notes.push(format!("Last context usage: {percent:.1}%."));
        }

        let steering_bytes: i64 = steering.iter().map(|doc| doc.bytes).sum();
        let standing = Slice::non_empty(vec![Slice::new(SliceKind::Steering, steering_bytes)]);
        SessionReport {
            reference: reference.clone(),
            standing,
            transcript: Slice::pack(&transcript),
            sections: Vec::new(),
            skills: StableOrder::skills_by_reads(skills.into_values()),
            mcp: Vec::new(),
            tools: StableOrder::tools_by_results(tools.into_values()),
            turns,
            trajectory,
            heavy: StableOrder::heavy(heavy, 8),
            steering,
            context_percent: context_percent.or(reference.context_percent),
            context_window: None,
            prompt_tokens: None,
            notes,
            truncated,
        }
    }
}

pub struct KiroCliAnalyzer;

impl KiroCliAnalyzer {
    pub fn report(reference: &SessionRef) -> SessionReport {
        let json_url = Path::new(&reference.locator);
        let jsonl_url = json_url.with_extension("jsonl");
        let sidecar = JsonFile::object(json_url, 8_000_000);
        let meta = sidecar.as_ref().map(cli_context);
        let mut notes = vec![
            "Kiro CLI does not store the system prompt in the transcript. Context % comes from the sidecar JSON when present.".to_string(),
        ];
        let mut context_percent = reference.context_percent;
        let mut context_window: Option<i64> = None;
        if let Some(meta) = &meta {
            context_percent = meta.0.or(context_percent);
            context_window = meta.1;
        }
        if let (Some(percent), Some(window)) = (context_percent, context_window) {
            let used = (percent / 100.0 * window as f64) as i64;
            notes.push(format!(
                "Recorded context is about {used} / {window} tokens ({percent:.1}%)."
            ));
        }

        let mut transcript: HashMap<SliceKind, i64> = HashMap::new();
        let mut tools: HashMap<String, ToolMeasure> = HashMap::new();
        let mut call_names: HashMap<String, String> = HashMap::new();
        let mut skills: HashMap<String, SkillMeasure> = HashMap::new();
        let mut turns: Vec<TurnMeasure> = Vec::new();
        let mut trajectory: Vec<TrajectoryEntry> = Vec::new();
        let mut heavy: Vec<(String, i64)> = Vec::new();
        let mut turn_reply = 0i64;

        let metas: Vec<Value> = sidecar
            .as_ref()
            .and_then(|object| object.get("session_state"))
            .and_then(|state| state.get("conversation_metadata"))
            .and_then(|meta| meta.get("user_turn_metadatas"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut message_turn: HashMap<String, usize> = HashMap::new();
        for (index, meta) in metas.iter().enumerate() {
            if let Some(ids) = meta.get("message_ids").and_then(Value::as_array) {
                for id in ids.iter().filter_map(Value::as_str) {
                    message_turn.insert(id.to_string(), index);
                }
            }
        }
        let mut turn_first: HashMap<usize, usize> = HashMap::new();
        let mut turn_last: HashMap<usize, usize> = HashMap::new();
        let mut call_entries: HashMap<String, usize> = HashMap::new();
        let mut current_turn_index: i64 = -1;

        let truncated = for_each_line(&jsonl_url, crate::analyzers::grok::REPORT_CAP, |line| {
            let Some(object) = JsonFile::line_object(line) else {
                return true;
            };
            let kind = object.get("kind").and_then(Value::as_str).unwrap_or("");
            let data = object
                .get("data")
                .filter(|value| value.is_object())
                .cloned()
                .unwrap_or(Value::Object(Default::default()));
            if let Some(id) = data.get("message_id").and_then(Value::as_str) {
                if let Some(turn) = message_turn.get(id) {
                    current_turn_index = *turn as i64;
                }
            }
            let turn_number = (current_turn_index + 1).max(turns.len() as i64).max(1);
            match kind {
                "Prompt" => {
                    let text = part_text(data.get("content"));
                    add(&mut transcript, SliceKind::User, text.len() as i64);
                    if let Some(turn) = turns.last_mut() {
                        turn.reply_bytes = turn_reply;
                    }
                    turns.push(TurnMeasure {
                        index: turns.len() as i64 + 1,
                        preview: preview(&text, 90),
                        user_bytes: text.len() as i64,
                        reply_bytes: 0,
                    });
                    let stamp =
                        clock_millis(data.get("meta").and_then(|meta| meta.get("timestamp")));
                    let index = push_entry(
                        &mut trajectory,
                        stamp,
                        (current_turn_index + 1).max(turns.len() as i64),
                        "user",
                        preview(&text, 90),
                        text.len() as i64,
                    );
                    if current_turn_index >= 0 {
                        note_turn(
                            &mut turn_first,
                            &mut turn_last,
                            current_turn_index as usize,
                            index,
                        );
                    }
                    turn_reply = 0;
                }
                "AssistantMessage" => {
                    let Some(parts) = data.get("content").and_then(Value::as_array) else {
                        return true;
                    };
                    for part in parts {
                        let part_kind = part.get("kind").and_then(Value::as_str).unwrap_or("");
                        let mut index: Option<usize> = None;
                        if part_kind == "text" {
                            if let Some(text) = part.get("data").and_then(Value::as_str) {
                                add(&mut transcript, SliceKind::Assistant, text.len() as i64);
                                turn_reply += text.len() as i64;
                                if !text.is_empty() {
                                    index = Some(push_entry(
                                        &mut trajectory,
                                        None,
                                        turn_number,
                                        "assistant",
                                        preview(text, 80),
                                        text.len() as i64,
                                    ));
                                }
                            }
                        } else if part_kind == "thinking" {
                            let bytes = string_bytes(part.get("data"));
                            add(&mut transcript, SliceKind::Reasoning, bytes);
                            turn_reply += bytes;
                            let visible = part
                                .get("data")
                                .and_then(|data| data.get("text"))
                                .and_then(Value::as_str)
                                .map(|text| text.len() as i64)
                                .unwrap_or(0);
                            if visible > 0 {
                                index = Some(push_entry(
                                    &mut trajectory,
                                    None,
                                    turn_number,
                                    "reasoning",
                                    "reasoning",
                                    visible,
                                ));
                            }
                        } else if part_kind == "toolUse" {
                            if let Some(payload) = part.get("data") {
                                let name = payload
                                    .get("name")
                                    .and_then(Value::as_str)
                                    .unwrap_or("tool");
                                let id = payload
                                    .get("toolUseId")
                                    .and_then(Value::as_str)
                                    .unwrap_or("");
                                if !id.is_empty() {
                                    call_names.insert(id.to_string(), name.to_string());
                                }
                                let args = string_value(payload.get("input"));
                                add(&mut transcript, SliceKind::Other, args.len() as i64);
                                bump_tool(&mut tools, name, true, 0);
                                absorb_skills(&args, &mut skills);
                                let call = push_entry(
                                    &mut trajectory,
                                    None,
                                    turn_number,
                                    if TrailLabel::is_subagent(name) {
                                        "subagent"
                                    } else {
                                        "tool"
                                    },
                                    TrailLabel::tool(name, payload.get("input"), None),
                                    args.len() as i64,
                                );
                                if !id.is_empty() {
                                    call_entries.insert(id.to_string(), call);
                                }
                                index = Some(call);
                            }
                        }
                        if let Some(index) = index {
                            if current_turn_index >= 0 {
                                note_turn(
                                    &mut turn_first,
                                    &mut turn_last,
                                    current_turn_index as usize,
                                    index,
                                );
                            }
                        }
                    }
                }
                "ToolResults" => {
                    let mut failed_ids: HashSet<String> = HashSet::new();
                    if let Some(rows) = data.get("content").and_then(Value::as_array) {
                        for item in rows {
                            if let Some(result) = item.get("data") {
                                if result.get("status").and_then(Value::as_str) == Some("error") {
                                    if let Some(id) =
                                        result.get("toolUseId").and_then(Value::as_str)
                                    {
                                        failed_ids.insert(id.to_string());
                                    }
                                }
                            }
                        }
                    }
                    if let Some(results) = data.get("results").and_then(Value::as_object) {
                        for (id, value) in results {
                            let bytes = string_bytes(Some(value));
                            add(&mut transcript, SliceKind::ToolResult, bytes);
                            turn_reply += bytes;
                            let name = call_names.get(id).cloned().unwrap_or_else(|| "tool".into());
                            bump_tool(&mut tools, &name, false, bytes);
                            consider_heavy(&mut heavy, &name, bytes);
                            let result_bytes = string_bytes(value.get("result"));
                            close_entry(
                                &mut trajectory,
                                call_entries.remove(id),
                                None,
                                result_bytes,
                                failed_ids.contains(id),
                            );
                        }
                    }
                }
                _ => add(&mut transcript, SliceKind::Other, line.len() as i64),
            }
            true
        });

        if let Some(turn) = turns.last_mut() {
            turn.reply_bytes = turn_reply;
        }

        let mut interpolated = false;
        for (turn, meta) in metas.iter().enumerate() {
            let (Some(first), Some(last)) = (
                turn_first.get(&turn).copied(),
                turn_last.get(&turn).copied(),
            ) else {
                continue;
            };
            let seconds = meta
                .get("turn_duration")
                .map(|duration| {
                    double(duration.get("secs")).unwrap_or(0.0)
                        + double(duration.get("nanos")).unwrap_or(0.0) / 1_000_000_000.0
                })
                .unwrap_or(0.0);
            let end = kiro_millis(meta.get("end_timestamp"));
            let begin = trajectory
                .get(first)
                .and_then(|entry| entry.at)
                .or_else(|| end.map(|end| end - (seconds * 1000.0) as i64));
            let Some(begin) = begin else {
                continue;
            };
            let span = end.unwrap_or(begin) - begin;
            let span = span.max(0);
            let count = (last.saturating_sub(first)).max(1) as i64;
            for index in first..=last {
                if let Some(entry) = trajectory.get_mut(index) {
                    if entry.at.is_none() {
                        entry.at = Some(begin + span * (index as i64 - first as i64) / count);
                        interpolated = true;
                    }
                }
            }
            let requests = double(meta.get("total_request_count")).unwrap_or(0.0) as i64;
            let credits: f64 = meta
                .get("metering_usage")
                .and_then(Value::as_array)
                .map(|rows| {
                    rows.iter()
                        .map(|row| double(row.get("value")).unwrap_or(0.0))
                        .sum()
                })
                .unwrap_or(0.0);
            let ended = meta
                .get("end_reason")
                .and_then(Value::as_str)
                .unwrap_or("UserTurnEnd");
            let mut label = format!(
                "turn done · {requests} requests · {credits:.2} credits · {}",
                meta.get("model").and_then(Value::as_str).unwrap_or("?")
            );
            let _ = &mut label;
            let tokens = double(meta.get("final_context_usage_percentage")).and_then(|percent| {
                context_window.map(|window| (percent / 100.0 * window as f64) as i64)
            });
            let mut entry = TrajectoryEntry::new(
                trajectory.len(),
                Some(end.unwrap_or(begin + span)),
                turn as i64 + 1,
                "notice",
                label,
            );
            entry.duration_ms = Some((seconds * 1000.0) as i64);
            entry.failed = ended != "UserTurnEnd";
            entry.tokens = tokens;
            trajectory.push(entry);
        }
        trajectory.sort_by_key(|entry| (entry.at.unwrap_or(i64::MAX), entry.index));
        for (index, entry) in trajectory.iter_mut().enumerate() {
            entry.index = index;
        }
        if interpolated {
            notes.push("Kiro CLI stamps only the prompt and the end of each turn. Events in between keep their real order and are spread across the recorded turn time.".into());
        }
        if truncated {
            notes.push("The transcript is longer than the read limit.".into());
        }
        notes.push(
            "The byte/4 token estimate is used only when the sidecar has no context window.".into(),
        );

        SessionReport {
            reference: reference.clone(),
            standing: Vec::new(),
            transcript: Slice::pack(&transcript),
            sections: Vec::new(),
            skills: StableOrder::skills_by_reads(skills.into_values()),
            mcp: Vec::new(),
            tools: StableOrder::tools_by_results(tools.into_values()),
            turns,
            trajectory,
            heavy: StableOrder::heavy(heavy, 8),
            steering: Vec::new(),
            context_percent,
            context_window,
            prompt_tokens: None,
            notes,
            truncated,
        }
    }
}

pub fn cli_context(object: &Value) -> (Option<f64>, Option<i64>, Option<String>, Option<String>) {
    let state = object.get("session_state");
    let conv = state.and_then(|state| state.get("conversation_metadata"));
    let usage = conv.and_then(|conv| conv.get("last_context_usage"));
    let rts = state.and_then(|state| state.get("rts_model_state"));
    let info = rts.and_then(|rts| rts.get("model_info"));
    let percent = percent(usage.and_then(|usage| usage.get("percentage")))
        .or_else(|| percent(rts.and_then(|rts| rts.get("context_usage_percentage"))));
    let window = count(info.and_then(|info| info.get("context_window_tokens")));
    let model = info
        .and_then(|info| info.get("model_id"))
        .and_then(Value::as_str)
        .or_else(|| {
            usage
                .and_then(|usage| usage.get("model_id"))
                .and_then(Value::as_str)
        })
        .map(str::to_string);
    let agent = state
        .and_then(|state| state.get("agent_name"))
        .and_then(Value::as_str)
        .map(str::to_string);
    (percent, window, model, agent)
}

pub fn part_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| {
                if part.get("kind").and_then(Value::as_str) == Some("text") {
                    part.get("data").and_then(Value::as_str).map(str::to_string)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        other => string_value(other),
    }
}

fn string_bytes(value: Option<&Value>) -> i64 {
    match value {
        Some(Value::String(text)) => text.len() as i64,
        Some(Value::Array(items)) => items.iter().map(|item| string_bytes(Some(item))).sum(),
        Some(Value::Object(map)) => map.values().map(|item| string_bytes(Some(item))).sum(),
        _ => 0,
    }
}

pub fn kiro_millis(value: Option<&Value>) -> Option<i64> {
    let text = value.and_then(Value::as_str)?;
    dates_parse(text).map(|date| date.timestamp_millis())
}

fn add(map: &mut HashMap<SliceKind, i64>, kind: SliceKind, bytes: i64) {
    if bytes <= 0 {
        return;
    }
    *map.entry(kind).or_insert(0) += bytes;
}

fn push_entry(
    entries: &mut Vec<TrajectoryEntry>,
    at: Option<i64>,
    turn: i64,
    kind: &str,
    label: impl Into<String>,
    bytes: i64,
) -> usize {
    let index = entries.len();
    let mut entry = TrajectoryEntry::new(index, at, turn, kind, label);
    entry.bytes = bytes;
    entries.push(entry);
    index
}

fn note_turn(
    first: &mut HashMap<usize, usize>,
    last: &mut HashMap<usize, usize>,
    turn: usize,
    index: usize,
) {
    first.entry(turn).or_insert(index);
    last.insert(turn, index);
}

fn bump_tool(tools: &mut HashMap<String, ToolMeasure>, name: &str, call: bool, result: i64) {
    let row = tools
        .entry(name.to_string())
        .or_insert_with(|| ToolMeasure::new(name));
    if call {
        row.calls += 1;
    }
    row.result_bytes += result;
}

fn absorb_skills(text: &str, skills: &mut HashMap<String, SkillMeasure>) {
    let text = normalize_slashes(text);
    for path in skill_paths(&text) {
        let Some(name) = skill_name(&path) else {
            continue;
        };
        if let Some(skill) = skills.get_mut(&name) {
            skill.read_count += 1;
        } else {
            skills.insert(
                name.clone(),
                SkillMeasure {
                    name,
                    catalog_bytes: 0,
                    summary: "Read from a tool.".into(),
                    path: Some(path.clone()),
                    origin: "project".into(),
                    disk_bytes: SkillFiles::disk_bytes(Some(&path)),
                    read_count: 1,
                },
            );
        }
    }
}

fn path_of(value: &str) -> String {
    if let Some(rest) = value.strip_prefix("file://") {
        return percent_decode(rest);
    }
    value.replace("file://", "")
}
