use crate::json::{compact_len, count, parse_catalog_skills};
use crate::models::*;
use crate::order::StableOrder;
use crate::text::*;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

/// Devin CLI writes an ATIF JSON transcript. System steps are the standing prompt:
/// identity, MCP catalog, skill catalog, rules, and tool schemas on the agent record.
pub struct DevinAnalyzer;

const CAP: i64 = 12 * 1024 * 1024;

impl DevinAnalyzer {
    pub fn report(reference: &SessionRef) -> SessionReport {
        let path = Path::new(&reference.locator);
        let Some(object) = JsonFile::object(path, CAP) else {
            return SessionReport::empty(
                reference.clone(),
                "Could not read the Devin transcript, or the file is larger than 12 MB.",
            );
        };
        analyze(reference, &object, file_size(path) > CAP)
    }
}

fn analyze(reference: &SessionRef, object: &Value, truncated: bool) -> SessionReport {
    let mut standing: HashMap<SliceKind, i64> = HashMap::new();
    let mut transcript: HashMap<SliceKind, i64> = HashMap::new();
    let mut sections: Vec<SectionMeasure> = Vec::new();
    let mut skills: Vec<SkillMeasure> = Vec::new();
    let mut mcp: Vec<McpMeasure> = Vec::new();
    let mut tools: HashMap<String, ToolMeasure> = HashMap::new();
    let mut heavy: Vec<(String, i64)> = Vec::new();
    let mut turns: Vec<TurnMeasure> = Vec::new();
    let mut trajectory: Vec<TrajectoryEntry> = Vec::new();
    let mut rules_bytes = 0i64;
    let mut summary_bytes = 0i64;
    let mut prompt_tokens: Option<i64> = None;

    if let Some(definitions) = object
        .get("agent")
        .and_then(|agent| agent.get("tool_definitions"))
        .and_then(Value::as_array)
    {
        for tool in definitions {
            let name = tool
                .get("function")
                .and_then(|function| function.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("tool");
            let size = compact_len(tool);
            *standing.entry(SliceKind::ToolDefs).or_insert(0) += size;
            tools
                .entry(name.to_string())
                .or_insert_with(|| ToolMeasure::new(name))
                .definition_bytes = size;
        }
    }

    let steps = object
        .get("steps")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut turn_index = 0i64;
    let mut user_bytes = 0i64;
    let mut reply_bytes = 0i64;
    let mut in_turn = false;
    let mut open_preview = String::new();
    let mut last_user: Option<i64> = None;
    let mut previous_source = String::new();

    for step in &steps {
        let source = step.get("source").and_then(Value::as_str).unwrap_or("");
        let message = step.get("message").and_then(Value::as_str).unwrap_or("");
        let bytes = message.len() as i64;
        match source {
            "system" => {
                let kind = classify(message, step);
                match kind {
                    DevinKind::Skills => {
                        standing.insert(SliceKind::Skills, bytes);
                        skills = parse_catalog_skills(
                            message,
                            crate::json::CatalogPattern::Bold,
                            "unknown",
                        );
                    }
                    DevinKind::Mcp => {
                        standing.insert(SliceKind::Mcp, bytes);
                        mcp = parse_mcp(message);
                    }
                    DevinKind::Rules => rules_bytes = bytes,
                    DevinKind::Summary => {
                        summary_bytes = bytes;
                        let index = add_entry(
                            &mut trajectory,
                            clock_millis(step.get("timestamp")),
                            turn_index.max(1),
                            "compaction",
                            "continued from a summary",
                        );
                        trajectory[index].bytes = bytes;
                    }
                    DevinKind::System => {
                        *standing.entry(SliceKind::System).or_insert(0) += bytes;
                    }
                }
                sections.push(SectionMeasure::new(
                    section_name(message, kind),
                    bytes,
                    preview(message, 120),
                ));
            }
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
                turn_index += 1;
                open_preview = preview(message, 140);
                let index = add_entry(
                    &mut trajectory,
                    clock_millis(step.get("timestamp")),
                    turn_index,
                    "user",
                    open_preview.clone(),
                );
                trajectory[index].bytes = bytes;
                user_bytes = bytes;
                reply_bytes = 0;
                in_turn = true;
                *transcript.entry(SliceKind::User).or_insert(0) += bytes;
                last_user = clock_millis(step.get("timestamp"));
            }
            "agent" => {
                *transcript.entry(SliceKind::Assistant).or_insert(0) += bytes;
                let reasoning = step
                    .get("reasoning_content")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let reasoning_bytes = reasoning.len() as i64;
                *transcript.entry(SliceKind::Reasoning).or_insert(0) += reasoning_bytes;
                reply_bytes += bytes + reasoning_bytes;
                let at = clock_millis(step.get("timestamp"));
                let prompt = step
                    .get("metrics")
                    .and_then(|metrics| count(metrics.get("prompt_tokens")));
                if prompt.is_some() {
                    prompt_tokens = prompt;
                }
                // The agent stamp is the end of the step. Only the step right after a user
                // message has a clean model latency; later gaps also hold the previous tool run.
                let latency = match (at, last_user) {
                    (Some(end), Some(start)) if end >= start && previous_source == "user" => {
                        Some(end - start)
                    }
                    _ => None,
                };
                let mut first = true;
                let mut span = || {
                    let value = if first { latency } else { None };
                    first = false;
                    value
                };
                if !reasoning.is_empty() {
                    let index = add_entry(
                        &mut trajectory,
                        at,
                        turn_index.max(1),
                        "reasoning",
                        "reasoning",
                    );
                    trajectory[index].bytes = reasoning_bytes;
                    trajectory[index].duration_ms = span();
                    trajectory[index].tokens = prompt;
                }
                if !message.is_empty() {
                    let index = add_entry(
                        &mut trajectory,
                        at,
                        turn_index.max(1),
                        "assistant",
                        preview(message, 80),
                    );
                    trajectory[index].bytes = bytes;
                    trajectory[index].duration_ms = span();
                    trajectory[index].tokens = prompt;
                }
                let calls = step
                    .get("tool_calls")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let mut results: HashMap<String, String> = HashMap::new();
                if let Some(rows) = step
                    .get("observation")
                    .and_then(|observation| observation.get("results"))
                    .and_then(Value::as_array)
                {
                    for row in rows {
                        results.insert(
                            row.get("source_call_id")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                            row.get("content")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                        );
                    }
                }
                for call in &calls {
                    let name = call
                        .get("function_name")
                        .and_then(Value::as_str)
                        .unwrap_or("tool");
                    let id = call
                        .get("tool_call_id")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let body = results.get(id).map(String::as_str).unwrap_or("");
                    let result = body.len() as i64;
                    let row = tools
                        .entry(name.to_string())
                        .or_insert_with(|| ToolMeasure::new(name));
                    row.calls += 1;
                    row.result_bytes += result;
                    *transcript.entry(SliceKind::ToolResult).or_insert(0) += result;
                    reply_bytes += result;
                    if result > 0 {
                        heavy.push((name.to_string(), result));
                    }
                    let arguments = call.get("arguments");
                    let args = arguments
                        .filter(|value| value.is_object())
                        .map(compact_len)
                        .unwrap_or(0);
                    let waited = parse_no_output_seconds(body);
                    let index = add_entry(
                        &mut trajectory,
                        at,
                        turn_index.max(1),
                        if TrailLabel::is_subagent(name) {
                            "subagent"
                        } else {
                            "tool"
                        },
                        devin_label(name, arguments),
                    );
                    trajectory[index].bytes = args + result;
                    trajectory[index].duration_ms = waited.map(|seconds| (seconds * 1000.0) as i64);
                    trajectory[index].failed = TrailLabel::looks_failed(body);
                    trajectory[index].tokens = prompt;
                    note_skill(call, name, &mut skills);
                }
                if previous_source != "user" {
                    last_user = None;
                }
            }
            _ => {
                *transcript.entry(SliceKind::Other).or_insert(0) += bytes;
            }
        }
        previous_source = source.to_string();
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
    if summary_bytes > 0 {
        *standing.entry(SliceKind::Other).or_insert(0) += summary_bytes;
    }

    let mut notes = vec![
        "The standing prompt is the system steps (identity, skills, MCP, rules) plus the tool schema. The summary of the previous session is under Other.".to_string(),
        "Input tokens are prompt_tokens of the last agent turn, not byte/4.".to_string(),
    ];
    if truncated {
        notes.push("The file is larger than 12 MB and was not read in full.".to_string());
    }
    let ranked = StableOrder::heavy(heavy, 5);
    SessionReport {
        reference: reference.clone(),
        standing: Slice::pack(&standing),
        transcript: Slice::pack(&transcript),
        sections,
        skills,
        mcp,
        tools: StableOrder::tools_by_calls(tools.into_values()),
        turns,
        trajectory,
        heavy: ranked,
        steering: Vec::new(),
        context_percent: None,
        context_window: None,
        prompt_tokens,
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum DevinKind {
    System,
    Skills,
    Mcp,
    Rules,
    Summary,
}

fn classify(message: &str, step: &Value) -> DevinKind {
    let operation = step
        .get("extra")
        .and_then(|extra| extra.get("telemetry"))
        .and_then(|telemetry| telemetry.get("operation"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if message.contains("<available_skills>") {
        return DevinKind::Skills;
    }
    if message.contains("Available MCP Servers") {
        return DevinKind::Mcp;
    }
    if operation == "content" || message.contains("<rules") {
        return DevinKind::Rules;
    }
    if message.starts_with("You are continuing work") {
        return DevinKind::Summary;
    }
    DevinKind::System
}

fn section_name(message: &str, kind: DevinKind) -> String {
    match kind {
        DevinKind::Skills => "available_skills".into(),
        DevinKind::Mcp => "mcp".into(),
        DevinKind::Rules => "rules".into(),
        DevinKind::Summary => "previous session summary".into(),
        DevinKind::System => {
            let line = message.lines().next().unwrap_or("system");
            preview(line, 48)
        }
    }
}

fn parse_mcp(text: &str) -> Vec<McpMeasure> {
    let Some(open) = text.find('{') else {
        return Vec::new();
    };
    let Some(close) = text.rfind('}') else {
        return Vec::new();
    };
    if open >= close {
        return Vec::new();
    }
    let Some(Value::Object(object)) = JsonFile::line_object(&text[open..=close]) else {
        return Vec::new();
    };
    let Some(servers) = object.get("servers").and_then(Value::as_array) else {
        return Vec::new();
    };
    servers
        .iter()
        .filter_map(|server| {
            let name = server.get("name").and_then(Value::as_str)?;
            if name.is_empty() {
                return None;
            }
            let blurb = server
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("");
            Some(McpMeasure {
                name: name.to_string(),
                catalog_bytes: (blurb.len() as i64).max(name.len() as i64),
                tool_count: None,
                status: "listed".into(),
                tools: Vec::new(),
                blurb: preview(blurb, 180),
            })
        })
        .collect()
}

fn note_skill(call: &Value, name: &str, skills: &mut Vec<SkillMeasure>) {
    let arguments = call.get("arguments").filter(|value| value.is_object());
    if name == "skill" {
        if let Some(arguments) = arguments {
            let skill = arguments
                .get("name")
                .and_then(Value::as_str)
                .or_else(|| arguments.get("skill").and_then(Value::as_str))
                .unwrap_or("");
            if !skill.is_empty() {
                bump(skills, skill, None);
            }
        }
    }
    let text = arguments.map(compact_json_lossy).unwrap_or_default();
    for path in skill_paths(&text) {
        if let Some(skill) = skill_name(&path) {
            bump(skills, &skill, Some(path));
        }
    }
}

fn bump(skills: &mut Vec<SkillMeasure>, name: &str, path: Option<String>) {
    if let Some(index) = skills.iter().position(|skill| skill.name == name) {
        skills[index].read_count += 1;
        if skills[index].path.is_none() {
            skills[index].path = path;
        }
        return;
    }
    skills.push(SkillMeasure {
        name: name.to_string(),
        catalog_bytes: 0,
        summary: String::new(),
        origin: skill_origin(path.as_deref()).to_string(),
        path,
        disk_bytes: None,
        read_count: 1,
    });
}

fn compact_json_lossy(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

fn devin_label(name: &str, arguments: Option<&Value>) -> String {
    let Some(arguments) = arguments.and_then(Value::as_object) else {
        return name.to_string();
    };
    if name == "mcp_call_tool" {
        let server = arguments
            .get("server_name")
            .and_then(Value::as_str)
            .unwrap_or("?");
        let tool = arguments
            .get("tool_name")
            .and_then(Value::as_str)
            .unwrap_or("?");
        return format!("mcp · {server}/{tool}");
    }
    if name == "run_subagent" {
        let title = arguments
            .get("title")
            .and_then(Value::as_str)
            .or_else(|| arguments.get("task").and_then(Value::as_str))
            .unwrap_or("");
        return format!("subagent · {}", preview(title, 60));
    }
    TrailLabel::tool(name, Some(&Value::Object(arguments.clone())), None)
}

/// `No output produced after N seconds` is the only wait Devin records.
fn parse_no_output_seconds(body: &str) -> Option<f64> {
    const NEEDLE: &str = "No output produced after ";
    let start = body.find(NEEDLE)? + NEEDLE.len();
    let rest = &body[start..];
    let end = rest.find(' ')?;
    rest[..end].parse().ok()
}
