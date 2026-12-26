use crate::json::{compact_len, content_text, count, double, int, percent};
use crate::models::*;
use crate::order::StableOrder;
use crate::text::*;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

pub struct PiFamilyAnalyzer;

impl PiFamilyAnalyzer {
    pub fn report(reference: &SessionRef) -> SessionReport {
        Self::analyze(reference, true)
    }

    pub fn digest(reference: &SessionRef) -> SessionDigest {
        Self::analyze(reference, false).digest()
    }

    fn analyze(reference: &SessionRef, full: bool) -> SessionReport {
        let path = Path::new(&reference.locator);
        let mut state = PiAccumulator::new(reference.source);
        let cap = if full { 32 * 1024 * 1024 } else { 768 * 1024 };
        state.truncated = for_each_line(path, cap, |line| {
            if let Some(object) = JsonFile::line_object(line) {
                state.consume(&object);
            }
            true
        });
        if !full {
            state.apply_usage_tail(&tail(path, 256 * 1024));
        }
        state.finish();
        state.report(reference)
    }
}

struct PiAccumulator {
    source: AgentSource,
    standing: HashMap<SliceKind, i64>,
    transcript: HashMap<SliceKind, i64>,
    sections: Vec<SectionMeasure>,
    skills: Vec<SkillMeasure>,
    mcp: Vec<McpMeasure>,
    tools: HashMap<String, ToolMeasure>,
    steering: Vec<NamedBytes>,
    turns: Vec<TurnMeasure>,
    trajectory: Vec<TrajectoryEntry>,
    heavy: Vec<(String, i64)>,
    context_percent: Option<f64>,
    context_window: Option<i64>,
    prompt_tokens: Option<i64>,
    non_message_tokens: Option<i64>,
    saw_sections: bool,
    truncated: bool,
    call_entries: HashMap<String, usize>,
    tool_starts: HashMap<String, i64>,
    turn_index: i64,
    turn_preview: String,
    user_bytes: i64,
    reply_bytes: i64,
    in_turn: bool,
}

impl PiAccumulator {
    fn new(source: AgentSource) -> Self {
        PiAccumulator {
            source,
            standing: HashMap::new(),
            transcript: HashMap::new(),
            sections: Vec::new(),
            skills: Vec::new(),
            mcp: Vec::new(),
            tools: HashMap::new(),
            steering: Vec::new(),
            turns: Vec::new(),
            trajectory: Vec::new(),
            heavy: Vec::new(),
            context_percent: None,
            context_window: None,
            prompt_tokens: None,
            non_message_tokens: None,
            saw_sections: false,
            truncated: false,
            call_entries: HashMap::new(),
            tool_starts: HashMap::new(),
            turn_index: 0,
            turn_preview: String::new(),
            user_bytes: 0,
            reply_bytes: 0,
            in_turn: false,
        }
    }

    fn consume(&mut self, object: &Value) {
        if object.get("type").and_then(Value::as_str) != Some("message") {
            self.consume_event(object);
            return;
        }
        let Some(message) = object.get("message") else {
            return;
        };
        let role = message.get("role").and_then(Value::as_str).unwrap_or("");
        if role == "system"
            && message
                .get("sections")
                .map(Value::is_object)
                .unwrap_or(false)
        {
            self.apply_sections(message);
            return;
        }
        match role {
            "user" => {
                self.close_turn();
                let text = content_text(message.get("content"));
                self.turn_index += 1;
                self.turn_preview = preview(&text, 140);
                let at = clock_millis(message.get("timestamp"))
                    .or_else(|| clock_millis(object.get("timestamp")));
                let index = add_entry(
                    &mut self.trajectory,
                    at,
                    self.turn_index,
                    "user",
                    self.turn_preview.clone(),
                );
                self.trajectory[index].bytes = text.len() as i64;
                self.user_bytes = text.len() as i64;
                self.reply_bytes = 0;
                self.in_turn = true;
                add(&mut self.transcript, SliceKind::User, text.len() as i64);
            }
            "assistant" => self.consume_assistant(message, object),
            "toolResult" => {
                let text = content_text(message.get("content"));
                let name = message
                    .get("toolName")
                    .and_then(Value::as_str)
                    .unwrap_or("tool");
                add(
                    &mut self.transcript,
                    SliceKind::ToolResult,
                    text.len() as i64,
                );
                self.note_tool(name, false, text.len() as i64);
                self.heavy.push((name.to_string(), text.len() as i64));
                let at = clock_millis(message.get("timestamp"))
                    .or_else(|| clock_millis(object.get("timestamp")));
                let failed = message
                    .get("isError")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let id = message
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if let Some(index) = self.call_entries.remove(id) {
                    close_entry(
                        &mut self.trajectory,
                        Some(index),
                        at,
                        text.len() as i64,
                        failed,
                    );
                } else {
                    let index = add_entry(&mut self.trajectory, at, self.turn_index, "tool", name);
                    self.trajectory[index].bytes = text.len() as i64;
                    self.trajectory[index].failed = failed;
                }
                self.reply_bytes += text.len() as i64;
            }
            _ => {
                let text = content_text(message.get("content"));
                add(&mut self.transcript, SliceKind::Other, text.len() as i64);
                self.reply_bytes += text.len() as i64;
            }
        }
    }

    fn apply_usage_tail(&mut self, tail: &str) {
        let mut lines: Vec<&str> = tail.split('\n').collect();
        if lines.len() > 1 {
            lines.remove(0);
        }
        for line in lines {
            let Some(object) = JsonFile::line_object(line) else {
                continue;
            };
            if object.get("type").and_then(Value::as_str) != Some("message") {
                continue;
            }
            if let Some(message) = object.get("message") {
                if message.get("role").and_then(Value::as_str) == Some("assistant") {
                    self.note_usage(message);
                }
            }
        }
    }

    fn finish(&mut self) {
        self.close_turn();
    }

    fn report(&self, reference: &SessionRef) -> SessionReport {
        let mut notes = vec![
            "Tokens marked ~ are byte/4. Input tokens, when present, come from the usage of the last assistant message (input + cache read + cache write).".to_string(),
        ];
        if self.source == AgentSource::Omp && !self.saw_sections {
            notes.push("OMP does not store the system prompt text, only system-prompt-digest. The skill catalog and MCP are not in this file.".into());
        }
        if let Some(tokens) = self.non_message_tokens {
            notes.push(format!("Non-message tokens at the last turn: {tokens}."));
        }
        if self.truncated {
            notes.push(
                "The file is longer than the part that was read. Open the session to read more."
                    .into(),
            );
        }
        SessionReport {
            reference: reference.clone(),
            standing: Slice::pack(&self.standing),
            transcript: Slice::pack(&self.transcript),
            sections: self.sections.clone(),
            skills: StableOrder::skills_by_catalog(self.skills.clone()),
            mcp: self.mcp.clone(),
            tools: StableOrder::tools_by_calls(self.tools.values().cloned()),
            turns: self.turns.clone(),
            trajectory: self.trajectory.clone(),
            heavy: StableOrder::heavy(self.heavy.clone(), 8),
            steering: self.steering.clone(),
            context_percent: self.context_percent,
            context_window: self.context_window,
            prompt_tokens: self.prompt_tokens,
            notes,
            truncated: self.truncated,
        }
    }

    fn apply_sections(&mut self, message: &Value) {
        let Some(sections) = message.get("sections").and_then(Value::as_object) else {
            return;
        };
        self.saw_sections = true;
        let mut next: HashMap<SliceKind, i64> = HashMap::new();
        let mut listed: Vec<SectionMeasure> = Vec::new();
        let take = |key: &str,
                    kind: SliceKind,
                    sections: &serde_json::Map<String, Value>,
                    next: &mut HashMap<SliceKind, i64>,
                    listed: &mut Vec<SectionMeasure>|
         -> Option<String> {
            let text = sections.get(key).and_then(Value::as_str)?;
            if text.is_empty() {
                return None;
            }
            let bytes = text.len() as i64;
            *next.entry(kind).or_insert(0) += bytes;
            listed.push(SectionMeasure::new(key, bytes, preview(text, 120)));
            Some(text.to_string())
        };
        if let Some(text) = take(
            "preamble",
            SliceKind::System,
            sections,
            &mut next,
            &mut listed,
        ) {
            let _ = text;
        }
        if let Some(text) = take(
            "tools",
            SliceKind::ToolDefs,
            sections,
            &mut next,
            &mut listed,
        ) {
            let _ = text;
        }
        if let Some(text) = take("rules", SliceKind::Rules, sections, &mut next, &mut listed) {
            let _ = text;
        }
        if let Some(text) = take("docs", SliceKind::Other, sections, &mut next, &mut listed) {
            let _ = text;
        }
        if let Some(text) = take(
            "project_context",
            SliceKind::Steering,
            sections,
            &mut next,
            &mut listed,
        ) {
            self.steering = project_files(&text);
        }
        if let Some(text) = take(
            "skills",
            SliceKind::Skills,
            sections,
            &mut next,
            &mut listed,
        ) {
            self.replace_skills(parse_pi_skills(&text));
        }
        if let Some(text) = take("cwd", SliceKind::Other, sections, &mut next, &mut listed) {
            let _ = text;
        }
        if let Some(text) = take(
            "mcp_servers",
            SliceKind::Mcp,
            sections,
            &mut next,
            &mut listed,
        ) {
            self.mcp = parse_pi_mcp(&text);
        }
        if let Some(added) = message.get("toolsAdded").and_then(Value::as_array) {
            *next.entry(SliceKind::ToolDefs).or_insert(0) +=
                compact_len(&Value::Array(added.clone()));
            for item in added {
                let Some(name) = item.get("name").and_then(Value::as_str) else {
                    continue;
                };
                let size = compact_len(item);
                let row = self
                    .tools
                    .entry(name.to_string())
                    .or_insert_with(|| ToolMeasure::new(name));
                row.definition_bytes = size;
            }
        }
        self.standing = next;
        self.sections = listed;
    }

    fn consume_assistant(&mut self, message: &Value, object: &Value) {
        let parts = message
            .get("content")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let started = clock_millis(message.get("timestamp"));
        let finished = clock_millis(message.get("completedAt"))
            .or_else(|| clock_millis(object.get("timestamp")));
        let span = double(message.get("duration"))
            .map(|value| value as i64)
            .or_else(|| match (started, finished) {
                (Some(start), Some(end)) if end >= start => Some(end - start),
                _ => None,
            });
        let usage = message.get("usage");
        let prompt = usage.map(prompt_size).filter(|value| *value > 0);
        let mut first = true;

        for part in parts {
            let Some(item) = part.as_object() else {
                continue;
            };
            match item.get("type").and_then(Value::as_str) {
                Some("text") => {
                    let text = item.get("text").and_then(Value::as_str).unwrap_or("");
                    add(
                        &mut self.transcript,
                        SliceKind::Assistant,
                        text.len() as i64,
                    );
                    self.reply_bytes += text.len() as i64;
                    if !text.is_empty() {
                        let index = add_entry(
                            &mut self.trajectory,
                            started.or(finished),
                            self.turn_index,
                            "assistant",
                            preview(text, 80),
                        );
                        self.trajectory[index].bytes = text.len() as i64;
                        self.trajectory[index].duration_ms = if first { span } else { None };
                        self.trajectory[index].tokens = prompt;
                        first = false;
                    }
                }
                Some("thinking") => {
                    let text = item
                        .get("thinking")
                        .and_then(Value::as_str)
                        .or_else(|| item.get("text").and_then(Value::as_str))
                        .unwrap_or("");
                    add(
                        &mut self.transcript,
                        SliceKind::Reasoning,
                        text.len() as i64,
                    );
                    self.reply_bytes += text.len() as i64;
                    if !text.is_empty() {
                        let index = add_entry(
                            &mut self.trajectory,
                            started.or(finished),
                            self.turn_index,
                            "reasoning",
                            "reasoning",
                        );
                        self.trajectory[index].bytes = text.len() as i64;
                        self.trajectory[index].duration_ms = if first { span } else { None };
                        self.trajectory[index].tokens = prompt;
                        first = false;
                    }
                }
                Some("toolCall") => {
                    let name = item.get("name").and_then(Value::as_str).unwrap_or("tool");
                    let args = argument_text(item.get("arguments"));
                    self.note_tool(name, true, 0);
                    self.note_skill_use(name, item.get("arguments"), &args);
                    let id = item.get("id").and_then(Value::as_str).unwrap_or("");
                    let at = self.tool_starts.get(id).copied().or(finished).or(started);
                    let index = add_entry(
                        &mut self.trajectory,
                        at,
                        self.turn_index,
                        if TrailLabel::is_subagent(name) {
                            "subagent"
                        } else {
                            "tool"
                        },
                        TrailLabel::tool(
                            name,
                            item.get("arguments"),
                            item.get("intent").and_then(Value::as_str),
                        ),
                    );
                    self.trajectory[index].bytes = args.len() as i64;
                    self.trajectory[index].tokens = prompt;
                    if !id.is_empty() {
                        self.call_entries.insert(id.to_string(), index);
                    }
                }
                _ => {}
            }
        }
        self.note_usage(message);
        let stop = message
            .get("stopReason")
            .and_then(Value::as_str)
            .unwrap_or("");
        if stop == "error" || stop == "aborted" || stop == "length" {
            let reason = message
                .get("errorMessage")
                .and_then(Value::as_str)
                .unwrap_or(stop);
            let index = add_entry(
                &mut self.trajectory,
                finished.or(started),
                self.turn_index.max(1),
                "error",
                if stop == "error" {
                    format!("request failed · {}", preview(reason, 70))
                } else {
                    format!("reply {stop}")
                },
            );
            self.trajectory[index].duration_ms = if first { span } else { None };
            self.trajectory[index].failed = true;
        }
    }

    fn consume_event(&mut self, object: &Value) {
        let kind = object.get("type").and_then(Value::as_str).unwrap_or("");
        let at = clock_millis(object.get("timestamp"));
        let turn = self.turn_index.max(1);
        match kind {
            "compaction" => {
                let before = count(object.get("tokensBefore"));
                let after = count(object.get("tokensAfter"));
                let method = object
                    .get("method")
                    .and_then(Value::as_str)
                    .unwrap_or("compaction");
                let range = match (before, after) {
                    (Some(before), Some(after)) => format!(" {before} → {after} tokens"),
                    _ => String::new(),
                };
                let index = add_entry(
                    &mut self.trajectory,
                    at,
                    turn,
                    "compaction",
                    format!("{method}{range}"),
                );
                self.trajectory[index].bytes = object
                    .get("summary")
                    .and_then(Value::as_str)
                    .map(|text| text.len() as i64)
                    .unwrap_or(0);
                self.trajectory[index].tokens = before;
            }
            "model_change" => {
                let model = object
                    .get("model")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| {
                        [object.get("provider"), object.get("modelId")]
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join("/")
                    });
                if !model.is_empty() {
                    add_entry(
                        &mut self.trajectory,
                        at,
                        turn,
                        "notice",
                        format!("model → {model}"),
                    );
                }
            }
            "mode_change" => {
                if let Some(mode) = object.get("mode").and_then(Value::as_str) {
                    add_entry(
                        &mut self.trajectory,
                        at,
                        turn,
                        "notice",
                        format!("mode → {mode}"),
                    );
                }
            }
            "ttsr_injection" => {
                let rules = object
                    .get("injectedRules")
                    .and_then(Value::as_array)
                    .map(|rules| {
                        rules
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                add_entry(
                    &mut self.trajectory,
                    at,
                    turn,
                    "notice",
                    format!("rules injected · {}", preview(&rules, 60)),
                );
            }
            "custom" => {
                let data = object.get("data");
                match object.get("customType").and_then(Value::as_str) {
                    Some("tool_execution_start") => {
                        if let (Some(id), Some(started)) = (
                            data.and_then(|data| data.get("toolCallId"))
                                .and_then(Value::as_str),
                            clock_millis(data.and_then(|data| data.get("startedAt"))),
                        ) {
                            self.tool_starts.insert(id.to_string(), started);
                        }
                    }
                    Some("session_exit") => {
                        let reason = data
                            .and_then(|data| data.get("reason"))
                            .and_then(Value::as_str)
                            .unwrap_or("exit");
                        // A signal exit is a crash; anything else is a clean
                        // shutdown. A normal exit is a notice, not an error, so
                        // the live tray does not flag a finished session red.
                        let crashed = data
                            .and_then(|data| data.get("kind"))
                            .and_then(Value::as_str)
                            == Some("signal");
                        let index = add_entry(
                            &mut self.trajectory,
                            clock_millis(data.and_then(|data| data.get("recordedAt"))).or(at),
                            turn,
                            if crashed { "error" } else { "notice" },
                            format!("session ended · {reason}"),
                        );
                        self.trajectory[index].failed = crashed;
                    }
                    Some("goal-completed") => {
                        let used = count(data.and_then(|data| data.get("tokensUsed")))
                            .map(|tokens| format!(" · {tokens} tokens"))
                            .unwrap_or_default();
                        let index = add_entry(
                            &mut self.trajectory,
                            at,
                            turn,
                            "notice",
                            format!("goal completed{used}"),
                        );
                        self.trajectory[index].duration_ms =
                            int(data.and_then(|data| data.get("timeUsedSeconds")))
                                .map(|seconds| seconds * 1000);
                    }
                    _ => {}
                }
            }
            "custom_message" => {
                let custom = object
                    .get("customType")
                    .and_then(Value::as_str)
                    .unwrap_or("message");
                let details = object.get("details");
                let ignored = [
                    "image-attachment",
                    "goal-mode-context",
                    "firstmate-sessionstart-nudge",
                ];
                if ignored.contains(&custom) {
                    return;
                }
                let size = object
                    .get("content")
                    .and_then(Value::as_str)
                    .map(|text| text.len() as i64)
                    .unwrap_or(0);
                let mut label = custom.to_string();
                let mut duration: Option<i64> = None;
                let mut failed = false;
                match custom {
                    "skill-prompt" => {
                        label = format!(
                            "skill invoked · {}",
                            details
                                .and_then(|details| details.get("name"))
                                .and_then(Value::as_str)
                                .unwrap_or("?")
                        );
                    }
                    "async-result" => {
                        let job = details
                            .and_then(|details| details.get("jobs"))
                            .and_then(Value::as_array)
                            .and_then(|jobs| jobs.first());
                        label = format!(
                            "background job done · {}",
                            preview(
                                job.and_then(|job| job.get("label"))
                                    .and_then(Value::as_str)
                                    .unwrap_or(""),
                                50
                            )
                        );
                        duration = int(job.and_then(|job| job.get("durationMs")));
                    }
                    "irc:incoming" => {
                        label = format!(
                            "message from agent {}",
                            details
                                .and_then(|details| details.get("from"))
                                .and_then(Value::as_str)
                                .unwrap_or("?")
                        );
                    }
                    "thinking-loop-redirect"
                    | "tool-call-loop-redirect"
                    | "todo-error-reminder"
                    | "interrupted-thinking" => {
                        label = format!("guard · {custom}");
                        failed = true;
                    }
                    _ => {}
                }
                let index = add_entry(&mut self.trajectory, at, turn, "notice", label);
                self.trajectory[index].bytes = size;
                self.trajectory[index].duration_ms = duration;
                self.trajectory[index].failed = failed;
            }
            _ => {}
        }
    }

    fn note_usage(&mut self, message: &Value) {
        let Some(usage) = message.get("usage") else {
            return;
        };
        let total = prompt_size(usage);
        if total > 0 {
            self.prompt_tokens = Some(total);
        }
        if let Some(percent) = percent(usage.get("contextPercent")) {
            if percent > 0.0 {
                self.context_percent = Some(percent);
                if total > 0 {
                    let raw = total as f64 / (percent / 100.0);
                    let nearest = (raw / 1000.0).round() * 1000.0;
                    self.context_window = Some(if (nearest - raw).abs() / raw < 0.02 {
                        nearest as i64
                    } else {
                        raw.round() as i64
                    });
                }
            }
        }
        if let Some(snapshot) = message.get("contextSnapshot") {
            if let Some(tokens) = count(snapshot.get("nonMessageTokens")) {
                self.non_message_tokens = Some(tokens);
            }
        }
    }

    fn note_skill_use(&mut self, name: &str, arguments: Option<&Value>, text: &str) {
        if name == "skill" {
            if let Some(object) = arguments.and_then(Value::as_object) {
                if let Some(skill) = object
                    .get("name")
                    .and_then(Value::as_str)
                    .or_else(|| object.get("skill").and_then(Value::as_str))
                {
                    if !skill.is_empty() {
                        self.note_read(skill, None);
                    }
                }
            }
        }
        for path in skill_paths(text) {
            if let Some(skill) = skill_name(&path) {
                self.note_read(&skill, Some(&path));
            }
        }
    }

    fn note_read(&mut self, name: &str, path: Option<&str>) {
        if let Some(index) = self.skills.iter().position(|skill| skill.name == name) {
            self.skills[index].read_count += 1;
            if self.skills[index].path.is_none() {
                self.skills[index].path = path.map(str::to_string);
            }
            if self.skills[index].disk_bytes.is_none() {
                let chosen = path
                    .map(str::to_string)
                    .or_else(|| self.skills[index].path.clone());
                self.skills[index].disk_bytes = SkillFiles::disk_bytes(chosen.as_deref());
            }
            return;
        }
        self.skills.push(SkillMeasure {
            name: name.to_string(),
            catalog_bytes: 0,
            summary: String::new(),
            path: path.map(str::to_string),
            origin: skill_origin(path).to_string(),
            disk_bytes: SkillFiles::disk_bytes(path),
            read_count: 1,
        });
    }

    fn replace_skills(&mut self, catalog: Vec<SkillMeasure>) {
        let mut reads: HashMap<String, i64> = HashMap::new();
        for skill in &self.skills {
            *reads.entry(skill.name.clone()).or_insert(0) += skill.read_count;
        }
        let mut merged = catalog;
        for skill in merged.iter_mut() {
            skill.read_count = reads.remove(&skill.name).unwrap_or(0);
        }
        for (name, count) in reads {
            if count > 0 {
                merged.push(SkillMeasure {
                    name,
                    catalog_bytes: 0,
                    summary: String::new(),
                    path: None,
                    origin: "unknown".into(),
                    disk_bytes: None,
                    read_count: count,
                });
            }
        }
        self.skills = merged;
    }

    fn note_tool(&mut self, name: &str, call: bool, result: i64) {
        let row = self
            .tools
            .entry(name.to_string())
            .or_insert_with(|| ToolMeasure::new(name));
        if call {
            row.calls += 1;
        }
        row.result_bytes += result;
    }

    fn close_turn(&mut self) {
        if !self.in_turn {
            return;
        }
        self.turns.push(TurnMeasure {
            index: self.turn_index,
            preview: self.turn_preview.clone(),
            user_bytes: self.user_bytes,
            reply_bytes: self.reply_bytes,
        });
        self.in_turn = false;
    }
}

/// Fresh input, the prefix read from the cache and the prefix written to it are
/// three parts of one prompt.
fn prompt_size(usage: &Value) -> i64 {
    ["input", "cacheRead", "cacheWrite"]
        .into_iter()
        .filter_map(|key| count(usage.get(key)))
        .sum()
}

fn add(map: &mut HashMap<SliceKind, i64>, kind: SliceKind, bytes: i64) {
    if bytes <= 0 {
        return;
    }
    *map.entry(kind).or_insert(0) += bytes;
}

fn parse_pi_skills(text: &str) -> Vec<SkillMeasure> {
    let mut skills = Vec::new();
    for block in text.split("<skill>").skip(1) {
        let body = block.split("</skill>").next().unwrap_or(block);
        let Some(name) = xml_value("name", body) else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        let path = xml_value("location", body);
        let summary = xml_value("description", body).unwrap_or_default();
        skills.push(SkillMeasure {
            name,
            catalog_bytes: body.len() as i64,
            summary: preview(&summary, 180),
            path: path.clone(),
            origin: skill_origin(path.as_deref()).to_string(),
            disk_bytes: SkillFiles::disk_bytes(path.as_deref()),
            read_count: 0,
        });
    }
    skills
}

fn parse_pi_mcp(text: &str) -> Vec<McpMeasure> {
    let mut servers: Vec<McpMeasure> = Vec::new();
    let mut bucket: Vec<String> = Vec::new();
    fn flush(servers: &mut Vec<McpMeasure>, bucket: &mut Vec<String>) {
        let Some(first) = bucket.first() else {
            return;
        };
        let block = bucket.join("\n");
        let trimmed = first.trim();
        let Some(mut rest) = trimmed.strip_prefix("- ") else {
            bucket.clear();
            return;
        };
        if let Some(stripped) = rest.strip_prefix("mcp__") {
            rest = stripped;
        }
        let (name, status) = if let Some(open) = rest.find('(') {
            if let Some(close_offset) = rest[open..].find(')') {
                let close = open + close_offset;
                (
                    rest[..open].trim().to_string(),
                    rest[open + 1..close].to_string(),
                )
            } else {
                (
                    rest.split([':', ' ']).next().unwrap_or("").to_string(),
                    "listed".into(),
                )
            }
        } else {
            (
                rest.split([':', ' ']).next().unwrap_or("").to_string(),
                "listed".into(),
            )
        };
        let blurb = block
            .split_once(':')
            .map(|(_, rest)| rest)
            .unwrap_or("")
            .to_string();
        if !name.is_empty() {
            servers.push(McpMeasure {
                name,
                catalog_bytes: block.len() as i64,
                tool_count: None,
                status,
                tools: Vec::new(),
                blurb: preview(&blurb, 180),
            });
        }
        bucket.clear();
    }
    for line in text.split('\n') {
        if line.trim().starts_with("- ") {
            flush(&mut servers, &mut bucket);
            bucket.push(line.to_string());
        } else if !bucket.is_empty() {
            bucket.push(line.to_string());
        }
    }
    flush(&mut servers, &mut bucket);
    servers
}

fn project_files(text: &str) -> Vec<NamedBytes> {
    let marker = "<project_instructions";
    let mut out = Vec::new();
    for part in text.split(marker).skip(1) {
        let full = format!("{marker}{part}");
        let Some(path) = xml_attribute("path", &full) else {
            continue;
        };
        let body = part.split("</project_instructions>").next().unwrap_or(part);
        out.push(NamedBytes::with_detail(
            path,
            body.len() as i64,
            "project_instructions",
        ));
    }
    out
}

fn xml_value(tag: &str, text: &str) -> Option<String> {
    let open_marker = format!("<{tag}>");
    let close_marker = format!("</{tag}>");
    let open = text.find(&open_marker)?;
    let close = text.find(&close_marker)?;
    if open + open_marker.len() > close {
        return None;
    }
    Some(text[open + open_marker.len()..close].trim().to_string())
}

fn xml_attribute(name: &str, text: &str) -> Option<String> {
    let marker = format!("{name}=\"");
    let start = text.find(&marker)? + marker.len();
    let end = text[start..].find('"')?;
    Some(text[start..start + end].to_string())
}

fn argument_text(arguments: Option<&Value>) -> String {
    match arguments {
        Some(Value::String(text)) => normalize_slashes(text),
        Some(value) => normalize_slashes(&crate::json::compact_json(value)),
        None => String::new(),
    }
}
