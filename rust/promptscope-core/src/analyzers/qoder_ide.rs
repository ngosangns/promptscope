use crate::analyzers::claude::{mcp_parts, note_skills};
use crate::json::{compact_len, count, int, percent};
use crate::models::*;
use crate::order::StableOrder;
use crate::text::*;
use rusqlite::Connection;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::path::Path;

/// The Qoder IDE keeps sessions in SQLite: `chat_sessions` for metadata,
/// `chat_session_messages` for the conversation and
/// `chat_session_context_usage` for the context-composition snapshot. The
/// snapshot carries percentage shares; on current builds `tokenCountsAvailable`
/// is false and its system-prompt, MCP and tool lists are empty, while skills
/// are listed with percentage shares only.
pub struct QoderIdeAnalyzer;

impl QoderIdeAnalyzer {
    pub fn report(reference: &SessionRef) -> SessionReport {
        let Some((db, session_id)) = split_locator(&reference.locator) else {
            return SessionReport::empty(
                reference.clone(),
                "Could not read the Qoder IDE database.",
            );
        };
        if !db.exists() {
            return SessionReport::empty(
                reference.clone(),
                "Could not read the Qoder IDE database.",
            );
        }
        let Ok(connection) =
            Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        else {
            return SessionReport::empty(
                reference.clone(),
                "The Qoder IDE database is locked or unreadable.",
            );
        };
        analyze(reference, &connection, session_id)
    }
}

fn split_locator(locator: &str) -> Option<(&Path, &str)> {
    let (db, id) = locator.rsplit_once('#')?;
    (!db.is_empty() && !id.is_empty()).then(|| (Path::new(db), id))
}

#[derive(Default)]
struct SessionRow {
    title: String,
    cwd: String,
    model: Option<String>,
    kind: Option<String>,
    origin: Option<String>,
}

struct MessageMeta<'a> {
    status: &'a str,
    failure: Option<&'a str>,
    attachments: i64,
}

#[derive(Default)]
struct State {
    standing: HashMap<SliceKind, i64>,
    transcript: HashMap<SliceKind, i64>,
    sections: Vec<SectionMeasure>,
    tools: HashMap<String, ToolMeasure>,
    skills: Vec<SkillMeasure>,
    mcp: Vec<McpMeasure>,
    heavy: Vec<(String, i64)>,
    turns: Vec<TurnMeasure>,
    trajectory: Vec<TrajectoryEntry>,
    last_compaction: Option<usize>,
    turn_index: i64,
    user_bytes: i64,
    reply_bytes: i64,
    in_turn: bool,
    open_preview: String,
    context_percent: Option<f64>,
    context_window: Option<i64>,
    prompt_tokens: Option<i64>,
    snapshot_model: Option<String>,
    token_counts_available: Option<bool>,
    window_from_preferences: bool,
    derived_tokens: bool,
    saw_nested: bool,
    attachments: i64,
    attachment_count: i64,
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

    fn compaction(&mut self, at: Option<i64>, label: String) {
        let index = add_entry(
            &mut self.trajectory,
            at,
            self.turn_index.max(1),
            "compaction",
            label,
        );
        self.last_compaction = Some(index);
    }

    fn message(
        &mut self,
        role: &str,
        parts: &[Value],
        at: Option<i64>,
        boundary: bool,
        meta: MessageMeta<'_>,
    ) {
        let MessageMeta {
            status,
            failure,
            attachments,
        } = meta;
        if boundary {
            self.compaction(at, "compaction".to_string());
        }
        if attachments > 0 {
            self.attachments += attachments;
            self.attachment_count += 1;
        }
        let message_failed = matches!(
            status,
            "failed" | "error" | "interrupted" | "cancelled" | "aborted"
        );
        let mut user_text = String::new();
        let mut user_bytes = 0i64;
        if attachments > 0 {
            if role == "user" {
                user_bytes = attachments;
            } else if role == "assistant" {
                *self.transcript.entry(SliceKind::Assistant).or_insert(0) += attachments;
                self.reply_bytes += attachments;
            } else {
                *self.standing.entry(SliceKind::Other).or_insert(0) += attachments;
            }
        }
        for part in parts {
            let part_type = part.get("type").and_then(Value::as_str).unwrap_or("");
            let part_at = clock_millis(part.get("startedAt")).or(at);
            match part_type {
                "text" => {
                    let body = part.get("text").and_then(Value::as_str).unwrap_or("");
                    let bytes = body.len() as i64;
                    if role == "user" {
                        user_bytes += bytes;
                        if !body.is_empty() {
                            if !user_text.is_empty() {
                                user_text.push('\n');
                            }
                            user_text.push_str(body);
                        }
                    } else if role == "assistant" {
                        *self.transcript.entry(SliceKind::Assistant).or_insert(0) += bytes;
                        self.reply_bytes += bytes;
                        if bytes > 0 {
                            let index = add_entry(
                                &mut self.trajectory,
                                part_at,
                                self.turn_index.max(1),
                                "assistant",
                                preview(body, 80),
                            );
                            self.trajectory[index].bytes = bytes;
                            self.trajectory[index].failed = message_failed;
                        }
                    } else {
                        *self.standing.entry(SliceKind::Other).or_insert(0) += bytes;
                        if let Some(index) = self.last_compaction {
                            if index < self.trajectory.len() {
                                self.trajectory[index].bytes += bytes;
                            }
                        }
                    }
                }
                "thinking" => {
                    let body = part
                        .get("thinking")
                        .and_then(Value::as_str)
                        .or_else(|| part.get("text").and_then(Value::as_str))
                        .unwrap_or("");
                    let bytes = body.len() as i64;
                    *self.transcript.entry(SliceKind::Reasoning).or_insert(0) += bytes;
                    self.reply_bytes += bytes;
                    if bytes > 0 {
                        let index = add_entry(
                            &mut self.trajectory,
                            part_at,
                            self.turn_index.max(1),
                            "reasoning",
                            "reasoning",
                        );
                        self.trajectory[index].bytes = bytes;
                        self.trajectory[index].duration_ms = int(part.get("durationMs"));
                        self.trajectory[index].failed = message_failed;
                    }
                }
                "tool" => {
                    if let Some(tool) = part.get("tool").and_then(Value::as_object) {
                        self.tool(tool, at);
                    }
                }
                "hook" => {
                    self.hook(part, part_at);
                }
                "contextCompression" => {
                    self.compaction(part_at, "compaction".to_string());
                }
                _ => {}
            }
        }
        if role == "user" && user_bytes > 0 {
            *self.transcript.entry(SliceKind::User).or_insert(0) += user_bytes;
            let cleaned = clean_query(&user_text)
                .or_else(|| (attachments > 0).then(|| "attachment".to_string()));
            if let Some(cleaned) = cleaned {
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
                self.trajectory[index].bytes = user_bytes;
                self.user_bytes = user_bytes;
                self.reply_bytes = 0;
                self.in_turn = true;
            }
        }
        if message_failed {
            let detail = failure
                .filter(|failure| !failure.is_empty())
                .unwrap_or(status);
            let label = if detail == status {
                format!("message {status}")
            } else {
                format!("message {status} · {}", preview(detail, 70))
            };
            let index = add_entry(
                &mut self.trajectory,
                at,
                self.turn_index.max(1),
                "error",
                label,
            );
            self.trajectory[index].failed = true;
        }
    }

    /// Selections ride on the user payload, not inside a part. They explain why
    /// a request carried a skill, agent or connector, so they become one notice
    /// rather than a byte measurement.
    fn selection(&mut self, payload: &Map<String, Value>, at: Option<i64>) {
        let mut labels = Vec::new();
        for (key, label) in [
            ("selectedSkillNames", "skill"),
            ("selectedAgentNames", "agent"),
            ("selectedCapabilityCommands", "command"),
            ("selectedConnectorIds", "connector"),
            ("selectedPluginIds", "plugin"),
        ] {
            let names: Vec<&str> = payload
                .get(key)
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[])
                .iter()
                .filter_map(Value::as_str)
                .filter(|name| !name.is_empty())
                .collect();
            if names.is_empty() {
                continue;
            }
            let shown = names.iter().take(3).copied().collect::<Vec<_>>().join(", ");
            let more = names.len().saturating_sub(3);
            labels.push(if more > 0 {
                format!("{label} {shown} +{more}")
            } else {
                format!("{label} {shown}")
            });
        }
        if labels.is_empty() {
            return;
        }
        add_entry(
            &mut self.trajectory,
            at,
            self.turn_index.max(1),
            "notice",
            format!("selection · {}", preview(&labels.join(" · "), 100)),
        );
    }

    fn hook(&mut self, part: &Value, at: Option<i64>) {
        let hook = part.get("hook");
        let event = hook
            .and_then(|hook| {
                hook.get("event")
                    .or_else(|| hook.get("name"))
                    .or_else(|| hook.get("type"))
            })
            .and_then(Value::as_str)
            .unwrap_or("hook");
        let status = hook
            .and_then(|hook| hook.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let exit = hook
            .and_then(|hook| int(hook.get("exitCode")))
            .filter(|code| *code != 0);
        let failed =
            matches!(status, "failed" | "error" | "cancelled" | "timeout") || exit.is_some();
        let start = hook
            .and_then(|hook| clock_millis(hook.get("startedAt")))
            .or(at);
        let end = hook.and_then(|hook| clock_millis(hook.get("completedAt")));
        let index = add_entry(
            &mut self.trajectory,
            start,
            self.turn_index.max(1),
            "notice",
            format!("hook · {event}"),
        );
        close_entry(&mut self.trajectory, Some(index), end, 0, failed);
        if let Some(duration) = hook
            .and_then(|hook| int(hook.get("durationMs")))
            .or_else(|| int(part.get("durationMs")))
        {
            self.trajectory[index].duration_ms = Some(
                self.trajectory[index]
                    .duration_ms
                    .unwrap_or(0)
                    .max(duration),
            );
        }
    }

    fn note_snapshot_skill(&mut self, name: &str, origin: Option<&str>, percent: f64, tokens: i64) {
        let summary = if tokens > 0 {
            format!("{percent:.1}% · {tokens} tokens")
        } else {
            format!("{percent:.1}%")
        };
        if let Some(existing) = self.skills.iter_mut().find(|skill| skill.name == name) {
            if existing.summary.is_empty() {
                existing.summary = summary;
            }
            return;
        }
        let mut measure = SkillMeasure::new(name, 0);
        measure.origin = origin.unwrap_or("snapshot").to_string();
        measure.summary = summary;
        self.skills.push(measure);
    }

    fn tool(&mut self, tool: &Map<String, Value>, at: Option<i64>) {
        let input = tool.get("input");
        let raw_name = tool.get("name").and_then(Value::as_str).unwrap_or("tool");
        let name = if raw_name == "mcp_call" {
            input
                .and_then(Value::as_object)
                .and_then(|map| map.get("toolName"))
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
                .unwrap_or(raw_name)
                .to_string()
        } else {
            raw_name.to_string()
        };
        let mut args = input
            .filter(|value| value.is_object())
            .map(compact_len)
            .unwrap_or_else(|| {
                input
                    .and_then(Value::as_str)
                    .map(|text| text.len() as i64)
                    .unwrap_or(0)
            });
        for key in ["writeFileBefore", "userQuestionAnswers"] {
            if let Some(value) = tool.get(key) {
                args += payload_bytes(value);
            }
        }
        let mut response_bytes = value_len(tool.get("response"));
        if let Some(images) = tool.get("resultImages").and_then(Value::as_array) {
            response_bytes += images.iter().map(payload_bytes).sum::<i64>();
        }
        let status = tool.get("status").and_then(Value::as_str).unwrap_or("");
        let failed = matches!(
            status,
            "failed" | "error" | "cancelled" | "denied" | "timeout" | "interrupted" | "aborted"
        );
        if tool
            .get("parentToolUseId")
            .and_then(Value::as_str)
            .filter(|parent| !parent.is_empty())
            .is_some()
        {
            self.saw_nested = true;
        }
        let start = clock_millis(tool.get("startedAt")).or(at);
        let end = clock_millis(tool.get("completedAt"));

        let row = self
            .tools
            .entry(name.clone())
            .or_insert_with(|| ToolMeasure::new(&name));
        row.calls += 1;
        row.result_bytes += response_bytes;
        if response_bytes > 0 {
            self.heavy.push((name.clone(), response_bytes));
        }

        let mcp = mcp_parts(&name);
        let label = if let Some((server, tool_name)) = &mcp {
            format!("mcp · {server}/{tool_name}")
        } else {
            TrailLabel::tool(&name, input, None)
        };
        let index = add_entry(
            &mut self.trajectory,
            start,
            self.turn_index.max(1),
            if TrailLabel::is_subagent(&name) {
                "subagent"
            } else {
                "tool"
            },
            label,
        );
        self.trajectory[index].bytes = args;
        close_entry(
            &mut self.trajectory,
            Some(index),
            end,
            response_bytes,
            failed,
        );
        if let Some(duration) = int(tool.get("durationMs")) {
            self.trajectory[index].duration_ms = Some(
                self.trajectory[index]
                    .duration_ms
                    .unwrap_or(0)
                    .max(duration),
            );
        }
        if let Some((server, tool_name)) = mcp {
            let entry = match self.mcp.iter_mut().find(|measure| measure.name == server) {
                Some(entry) => entry,
                None => {
                    let mut measure = McpMeasure::new(server, 0);
                    measure.status = "called".into();
                    self.mcp.push(measure);
                    self.mcp.last_mut().expect("just pushed")
                }
            };
            if !entry.tools.iter().any(|known| known == &tool_name) {
                entry.tools.push(tool_name);
            }
            entry.tool_count = Some(entry.tools.len() as i64);
        }
        note_skills(&name, input, &mut self.skills);
    }

    fn snapshot(&mut self, snapshot: Option<&Value>) {
        let Some(snapshot) = snapshot else { return };
        let Some(object) = snapshot.as_object() else {
            return;
        };
        if let Some(model) = object
            .get("model")
            .and_then(Value::as_str)
            .filter(|model| !model.is_empty())
        {
            self.snapshot_model = Some(model.to_string());
        }
        self.token_counts_available = object.get("tokenCountsAvailable").and_then(Value::as_bool);
        let window = count(object.get("maxTokens"))
            .filter(|tokens| *tokens > 0)
            .or_else(|| count(object.get("rawMaxTokens")).filter(|tokens| *tokens > 0));
        if let Some(window) = window {
            self.context_window = Some(window);
        }
        if let Some(percent) = percent(object.get("percentage")) {
            self.context_percent = Some(percent * 100.0);
        }
        if let Some(tokens) = count(object.get("totalTokens")).filter(|tokens| *tokens > 0) {
            self.prompt_tokens = Some(tokens);
        }
        if let Some(categories) = object.get("categories").and_then(Value::as_array) {
            for category in categories {
                let Some(category) = category.as_object() else {
                    continue;
                };
                let name = category
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("category");
                let percent = percent(category.get("percentage")).unwrap_or(0.0) * 100.0;
                let tokens = count(category.get("tokens")).unwrap_or(0);
                let preview = if tokens > 0 {
                    format!("{percent:.1}% · {tokens} tokens")
                } else {
                    format!("{percent:.1}%")
                };
                self.sections.push(SectionMeasure::new(name, 0, preview));
            }
        }
        if let Some(sections) = object.get("systemPromptSections").and_then(Value::as_array) {
            let mut total = 0i64;
            for section in sections {
                match section {
                    Value::String(text) => {
                        let bytes = text.len() as i64;
                        total += bytes;
                        self.sections.push(SectionMeasure::new(
                            preview(text, 40),
                            bytes,
                            preview(text, 160),
                        ));
                    }
                    Value::Object(map) => {
                        let name = map
                            .get("name")
                            .or_else(|| map.get("title"))
                            .or_else(|| map.get("id"))
                            .and_then(Value::as_str)
                            .unwrap_or("section");
                        let body = map
                            .get("content")
                            .or_else(|| map.get("text"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let bytes = count(map.get("bytes"))
                            .or_else(|| count(map.get("length")))
                            .unwrap_or(body.len() as i64);
                        total += bytes;
                        self.sections
                            .push(SectionMeasure::new(name, bytes, preview(body, 160)));
                    }
                    _ => {}
                }
            }
            if total > 0 {
                *self.standing.entry(SliceKind::System).or_insert(0) += total;
            }
        }
        if let Some(skills) = object.get("skills") {
            if let Some(items) = skills.as_array() {
                let mut total = 0i64;
                for skill in items {
                    let (name, bytes, path) = match skill {
                        Value::String(text) => (text.as_str(), 0, None),
                        Value::Object(map) => {
                            let name = map.get("name").and_then(Value::as_str).unwrap_or("skill");
                            let bytes = count(map.get("catalogBytes"))
                                .or_else(|| count(map.get("bytes")))
                                .unwrap_or(0);
                            let path = map.get("path").and_then(Value::as_str);
                            (name, bytes, path)
                        }
                        _ => continue,
                    };
                    if name.is_empty() {
                        continue;
                    }
                    total += bytes;
                    let mut measure = SkillMeasure::new(name, bytes);
                    measure.path = path.map(str::to_string);
                    measure.origin = skill_origin(path).to_string();
                    self.skills.push(measure);
                }
                if total > 0 {
                    *self.standing.entry(SliceKind::Skills).or_insert(0) += total;
                }
            } else if let Some(map) = skills.as_object() {
                let items = map
                    .get("skillFrontmatter")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                for skill in items {
                    let Some(skill) = skill.as_object() else {
                        continue;
                    };
                    let name = skill
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim();
                    if name.is_empty() {
                        continue;
                    }
                    let percent = percent(skill.get("percentageOfContext")).unwrap_or(0.0) * 100.0;
                    let tokens = count(skill.get("tokens")).unwrap_or(0);
                    let origin = skill.get("source").and_then(Value::as_str);
                    self.note_snapshot_skill(name, origin, percent, tokens);
                }
            }
        }
        for (key, status) in [("mcpTools", "cached"), ("systemTools", "cached")] {
            let Some(items) = object.get(key).and_then(Value::as_array) else {
                continue;
            };
            if key == "mcpTools" {
                let mut total = 0i64;
                for item in items {
                    let (server, bytes) = match item {
                        Value::String(text) => (text.as_str(), 0),
                        Value::Object(map) => (
                            map.get("server")
                                .or_else(|| map.get("name"))
                                .and_then(Value::as_str)
                                .unwrap_or("server"),
                            count(map.get("catalogBytes"))
                                .or_else(|| count(map.get("bytes")))
                                .unwrap_or(0),
                        ),
                        _ => continue,
                    };
                    total += bytes;
                    let mut measure = McpMeasure::new(server, bytes);
                    measure.status = status.into();
                    self.mcp.push(measure);
                }
                if total > 0 {
                    *self.standing.entry(SliceKind::Mcp).or_insert(0) += total;
                }
            } else {
                let mut total = 0i64;
                for item in items {
                    let (name, bytes) = match item {
                        Value::String(text) => (text.as_str(), 0),
                        Value::Object(map) => (
                            map.get("name")
                                .or_else(|| map.get("id"))
                                .and_then(Value::as_str)
                                .unwrap_or("tool"),
                            count(map.get("definitionBytes"))
                                .or_else(|| count(map.get("bytes")))
                                .unwrap_or(0),
                        ),
                        _ => continue,
                    };
                    total += bytes;
                    let entry = self
                        .tools
                        .entry(name.to_string())
                        .or_insert_with(|| ToolMeasure::new(name));
                    entry.definition_bytes = entry.definition_bytes.max(bytes);
                }
                if total > 0 {
                    *self.standing.entry(SliceKind::ToolDefs).or_insert(0) += total;
                }
            }
        }
        if let Some(memory) = object.get("memoryFiles").and_then(Value::as_array) {
            if !memory.is_empty() {
                let declared: i64 = memory
                    .iter()
                    .filter_map(|file| count(file.get("bytes")))
                    .filter(|bytes| *bytes > 0)
                    .sum();
                let bytes = if declared > 0 {
                    declared
                } else {
                    list_bytes(memory)
                };
                *self.standing.entry(SliceKind::Rules).or_insert(0) += bytes;
                self.sections.push(SectionMeasure::new(
                    "memoryFiles",
                    bytes,
                    format!("{} files", memory.len()),
                ));
            }
        }
        for key in ["slashCommands", "deferredBuiltinTools", "agents"] {
            let Some(items) = object.get(key).and_then(Value::as_array) else {
                continue;
            };
            if items.is_empty() {
                continue;
            }
            self.sections.push(SectionMeasure::new(
                key,
                list_bytes(items),
                format!("{} entries", items.len()),
            ));
        }
    }
}

fn value_len(value: Option<&Value>) -> i64 {
    match value {
        Some(Value::String(text)) => text.len() as i64,
        Some(other) => compact_len(other),
        None => 0,
    }
}

fn payload_bytes(value: &Value) -> i64 {
    match value {
        Value::String(text) => text.len() as i64,
        Value::Array(items) => items.iter().map(payload_bytes).sum(),
        Value::Object(map) => map.values().map(payload_bytes).sum(),
        _ => 0,
    }
}

fn list_bytes(items: &[Value]) -> i64 {
    items.iter().map(payload_bytes).sum()
}

fn analyze(reference: &SessionRef, connection: &Connection, session_id: &str) -> SessionReport {
    let mut state = State::default();
    let session = connection
        .query_row(
            "select title, cwd, model, session_kind, origin_session_id from chat_sessions where session_id = ?1",
            [session_id],
            |row| {
                Ok(SessionRow {
                    title: row.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    cwd: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    model: row.get::<_, Option<String>>(2)?,
                    kind: row.get::<_, Option<String>>(3)?,
                    origin: row.get::<_, Option<String>>(4)?,
                })
            },
        )
        .ok();
    let snapshot: Option<Value> = connection
        .query_row(
            "select snapshot_json from chat_session_context_usage where session_id = ?1 order by updated_at desc limit 1",
            [session_id],
            |row| row.get::<_, String>(0),
        )
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok());

    let has_status = connection
        .query_row(
            "select count(*) from pragma_table_info('chat_session_messages') where name = 'status'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap_or(0)
        > 0;
    let query = if has_status {
        "select payload_json, role, is_compaction_boundary, turn_started_at, created_at, status
         from chat_session_messages where session_id = ?1 order by sequence"
    } else {
        "select payload_json, role, is_compaction_boundary, turn_started_at, created_at, 'completed'
         from chat_session_messages where session_id = ?1 order by sequence"
    };
    if let Ok(mut statement) = connection.prepare(query) {
        if let Ok(rows) = statement.query_map([session_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                row.get::<_, Option<i64>>(2)?.unwrap_or(0) != 0,
                row.get::<_, Option<i64>>(3)?,
                row.get::<_, Option<i64>>(4)?,
                row.get::<_, Option<String>>(5)?.unwrap_or_default(),
            ))
        }) {
            for row in rows.flatten() {
                let (payload, role, boundary, turn_started, created, status) = row;
                let at = turn_started.or(created);
                let Ok(value) = serde_json::from_str::<Value>(&payload) else {
                    continue;
                };
                let parts = value
                    .get("parts")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let failure = value
                    .get("failureReason")
                    .and_then(Value::as_str)
                    .filter(|reason| !reason.is_empty())
                    .or_else(|| {
                        value
                            .get("resultErrorCode")
                            .and_then(Value::as_str)
                            .filter(|code| !code.is_empty())
                    })
                    .map(str::to_string);
                let attachments = value
                    .get("attachments")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|item| count(item.get("size")))
                            .sum::<i64>()
                    })
                    .unwrap_or(0);
                let status = if status.is_empty() {
                    "completed"
                } else {
                    status.as_str()
                };
                state.message(
                    &role,
                    parts,
                    at,
                    boundary,
                    MessageMeta {
                        status,
                        failure: failure.as_deref(),
                        attachments,
                    },
                );
                if let Some(payload) = value.as_object() {
                    state.selection(payload, at);
                }
            }
        }
    }
    state.close_turn();
    state.snapshot(snapshot.as_ref());

    let mut context_window = state.context_window;
    if context_window.is_none() {
        let model_key = state
            .snapshot_model
            .clone()
            .or_else(|| session.as_ref().and_then(|session| session.model.clone()));
        if let Some(model_key) = model_key {
            if let Ok(found) = connection.query_row(
                "select context_window from chat_model_preferences where model_key = ?1",
                [model_key.as_str()],
                |row| row.get::<_, Option<i64>>(0),
            ) {
                if let Some(found) = found.filter(|window| *window > 0) {
                    context_window = Some(found);
                    state.window_from_preferences = true;
                }
            }
        }
    }
    if state.prompt_tokens.is_none() {
        if let (Some(percent), Some(window)) = (state.context_percent, context_window) {
            state.prompt_tokens = Some((percent / 100.0 * window as f64) as i64);
            state.derived_tokens = true;
        }
    }
    state.context_window = context_window;

    let notes = notes(&state, session.as_ref(), snapshot.as_ref());
    let mut report_reference = reference.clone();
    if let Some(session) = &session {
        if !session.title.is_empty() {
            report_reference.title = session.title.clone();
        }
        if !session.cwd.is_empty() {
            report_reference.cwd = session.cwd.clone();
        }
        if report_reference.model.is_none() {
            report_reference.model = session.model.clone();
        }
    }
    if report_reference.model.is_none() {
        report_reference.model = state.snapshot_model.clone();
    }
    SessionReport {
        reference: report_reference,
        standing: Slice::pack(&state.standing),
        transcript: Slice::pack(&state.transcript),
        sections: state.sections,
        skills: StableOrder::skills_by_reads(state.skills),
        mcp: StableOrder::mcp_by_catalog(state.mcp),
        tools: StableOrder::tools_by_calls(state.tools.into_values()),
        turns: state.turns,
        trajectory: state.trajectory,
        heavy: StableOrder::heavy(state.heavy, 5),
        steering: Vec::new(),
        context_percent: state.context_percent.or(reference.context_percent),
        context_window: state.context_window,
        prompt_tokens: state.prompt_tokens,
        notes,
        truncated: false,
    }
}

fn notes(state: &State, session: Option<&SessionRow>, snapshot: Option<&Value>) -> Vec<String> {
    let mut notes = Vec::new();
    if state.token_counts_available == Some(true) {
        notes.push(
            "Qoder IDE snapshot token counts are available; the transcript is read from the IDE SQLite database."
                .to_string(),
        );
    } else {
        notes.push(
            "Qoder IDE records context percentages but zero absolute token counts; the transcript is read from the IDE SQLite database."
                .to_string(),
        );
    }
    if state.derived_tokens {
        notes.push(format!(
            "Prompt tokens are derived from the latest context percentage x the {} token context window, not recorded.",
            state.context_window.unwrap_or(0)
        ));
    }
    if state.window_from_preferences {
        notes.push(
            "The context window comes from chat_model_preferences, not from the session snapshot."
                .to_string(),
        );
    }
    let empty_lists = snapshot
        .and_then(|snapshot| snapshot.as_object())
        .map(|object| {
            [
                "systemPromptSections",
                "mcpTools",
                "systemTools",
                "memoryFiles",
            ]
            .iter()
            .all(|key| {
                object
                    .get(*key)
                    .and_then(Value::as_array)
                    .map(Vec::is_empty)
                    .unwrap_or(true)
            }) && !skills_present(object.get("skills"))
        })
        .unwrap_or(true);
    if empty_lists {
        notes.push(
            "This build's context snapshot has no system-prompt, skill or MCP lists; the category shares are percentages only."
                .to_string(),
        );
    }
    if let Some(stats) = snapshot
        .and_then(|snapshot| snapshot.as_object())
        .and_then(|object| object.get("sessionStats"))
        .and_then(Value::as_object)
    {
        let messages = int(stats.get("messageCount")).unwrap_or(0);
        let prompts = int(stats.get("promptCount")).unwrap_or(0);
        let calls = stats.get("toolCalls").and_then(Value::as_object);
        let total = calls.and_then(|calls| int(calls.get("total"))).unwrap_or(0);
        let succeeded = calls
            .and_then(|calls| int(calls.get("succeeded")))
            .unwrap_or(0);
        let failed = calls
            .and_then(|calls| int(calls.get("failed")))
            .unwrap_or(0);
        let lines = stats.get("linesChanged").and_then(Value::as_object);
        let added = lines.and_then(|lines| int(lines.get("added"))).unwrap_or(0);
        let removed = lines
            .and_then(|lines| int(lines.get("removed")))
            .unwrap_or(0);
        if messages > 0 || prompts > 0 || total > 0 {
            notes.push(format!(
                "Snapshot stats: {prompts} prompts, {messages} messages, {total} tool calls ({succeeded} ok, {failed} failed), {added} lines added and {removed} removed."
            ));
        }
    }
    let duplicates = snapshot
        .and_then(|snapshot| snapshot.as_object())
        .and_then(|object| object.get("duplicateFileReads"))
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    if duplicates > 0 {
        notes.push(format!(
            "The snapshot flags {duplicates} duplicate file reads."
        ));
    }
    if state.attachment_count > 0 {
        notes.push(format!(
            "{} attachments are counted from their recorded size; preview data was not read.",
            state.attachment_count
        ));
    }
    if state.saw_nested {
        notes.push("Some tool calls are nested subagent steps (parentToolUseId).".to_string());
    }
    let subagent = session
        .map(|session| {
            session.kind.as_deref() == Some("sideChat")
                || session
                    .origin
                    .as_deref()
                    .map(|origin| !origin.is_empty())
                    .unwrap_or(false)
        })
        .unwrap_or(false)
        || !state.trajectory.is_empty()
            && state
                .trajectory
                .iter()
                .any(|entry| entry.kind == "subagent");
    if subagent {
        notes.push("This session is a side chat (subagent).".to_string());
    }
    notes
}

fn skills_present(skills: Option<&Value>) -> bool {
    match skills {
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(map)) => map
            .get("skillFrontmatter")
            .and_then(Value::as_array)
            .map(|items| !items.is_empty())
            .unwrap_or(false),
        _ => false,
    }
}
