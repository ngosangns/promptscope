//! Session files are written by other programs, may be cut at any byte, and
//! belong to the user. Every source is read here damaged in every way that is
//! cheap to make: nothing may panic, no figure may go negative, a line still
//! being written changes no count, and reading never changes a file.

mod support;

use promptscope_core::text::for_each_line;
use promptscope_core::{
    LibraryScanner, PromptscopeDispatch, SessionAnalyzer, SessionRef, SessionReport,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};
use support::Lab;

/// Threads the field-by-field pass is split over.
const SHARES: usize = 8;
const WORDS: &str = "đọc tệp 🦀 đi";

/// One small session per source, with text that does not fit one byte a letter.
/// Returns the text files written.
fn corpus(lab: &Lab) -> Vec<PathBuf> {
    let skill = lab.write("repo/skills/alpha/SKILL.md", WORDS);
    let skill = skill.display().to_string();
    let reminder = format!(
        "<system-reminder>\nThe following skills are available for use:\n\n- alpha: {WORDS}\n  Absolute path: {skill}\n\nMCP servers connected:\n- context7 (2 tools): {WORDS}\n</system-reminder>"
    );
    let at = "2026-10-20T10:00:00.000Z";
    let mut files = Vec::new();
    let mut doc = |name: &str, value: Value| files.push(lab.write_json(name, &value));

    doc(
        "grok/sessions/g/g1/summary.json",
        json!({"info": {"id": "g1", "cwd": "/work/é"}, "generated_title": WORDS, "current_model_id": "grok",
               "created_at": at, "updated_at": at}),
    );
    doc(
        "grok/sessions/g/g1/tool_definitions.json",
        json!([{"type": "function", "function": {"name": "read_file", "description": WORDS}}]),
    );
    doc(
        "kiro/sessions/ws/sess_a/session.json",
        json!({"id": "sess_a", "title": WORDS, "modelId": "auto", "workspacePaths": ["/work/é"],
               "createdAt": at, "lastModifiedAt": at}),
    );
    doc(
        "kiro/sessions/cli/c1.json",
        json!({"session_id": "c1", "cwd": "/work/é", "created_at": at, "updated_at": at, "title": WORDS,
               "session_state": {"agent_name": "kiro",
                   "conversation_metadata": {"last_context_usage": {"percentage": 26.5},
                       "user_turn_metadatas": [{"message_ids": ["m1", "m2", "m3"], "end_timestamp": at,
                           "turn_duration": {"secs": 10, "nanos": 0}, "end_reason": "UserTurnEnd",
                           "total_request_count": 2, "metering_usage": [{"value": 0.5}]}]},
                   "rts_model_state": {"model_info": {"model_id": "auto", "context_window_tokens": 200000}}}}),
    );
    doc(
        "devin/cli/transcripts/d1.json",
        json!({"schema_version": "ATIF-v1.7", "session_id": "d1",
               "agent": {"name": "devin", "model_name": "SWE", "tool_definitions": [{"type": "function", "function": {"name": "skill", "description": WORDS}}]},
               "steps": [
                   {"step_id": 1, "source": "system", "timestamp": at, "message": format!("<available_skills>\n- **alpha**: {WORDS}\n</available_skills>")},
                   {"step_id": 2, "source": "user", "timestamp": at, "message": WORDS},
                   {"step_id": 3, "source": "agent", "timestamp": at, "message": WORDS,
                    "metrics": {"prompt_tokens": 4321, "completion_tokens": 20},
                    "tool_calls": [{"tool_call_id": "c1", "function_name": "skill", "arguments": {"name": "alpha"}}],
                    "observation": {"results": [{"source_call_id": "c1", "content": WORDS}]}}]}),
    );
    doc(
        "cursor/projects/Users-me-app/mcps/figma/tools/get.json",
        json!({"name": "get", "description": WORDS}),
    );

    let mut lines = |name: &str, rows: &[Value]| files.push(lab.write_lines(name, rows));
    lines(
        "grok/sessions/g/g1/chat_history.jsonl",
        &[
            json!({"type": "system", "content": format!("You are a test agent.\n<rules>\n{WORDS}\n</rules>")}),
            json!({"type": "user", "content": reminder, "synthetic_reason": "system_reminder"}),
            json!({"type": "user", "content": format!("<user_query>{WORDS}</user_query>")}),
            json!({"type": "assistant", "content": WORDS, "tool_calls": [{"id": "c1", "name": "read_file", "arguments": format!("{{\"target_file\":\"{skill}\"}}")}]}),
            json!({"type": "tool_result", "tool_call_id": "c1", "content": WORDS}),
        ],
    );
    let update = |update: Value| {
        json!({"timestamp": 1_792_000_000, "method": "session/update",
               "params": {"sessionId": "g1", "update": update, "_meta": {"agentTimestampMs": 1_792_000_000_000_i64}}})
    };
    lines(
        "grok/sessions/g/g1/updates.jsonl",
        &[
            update(
                json!({"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": WORDS}, "_meta": {"promptIndex": 0}}),
            ),
            update(
                json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "title": "read_file", "rawInput": {"path": skill}}),
            ),
            update(
                json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "completed",
                          "content": [{"type": "content", "content": {"type": "text", "text": WORDS}}]}),
            ),
            update(
                json!({"sessionUpdate": "auto_compact_completed", "tokens_before": 200, "tokens_after": 20, "elapsed_ms": 900}),
            ),
        ],
    );
    lines(
        "grok/sessions/g/g1/events.jsonl",
        &[
            json!({"type": "mcp_server_connected", "server_name": "context7", "tool_count": 2, "tools": ["a", "b"]}),
        ],
    );
    let ide = |payload: Value| json!({"id": "i", "timestamp": at, "payload": payload});
    lines(
        "kiro/sessions/ws/sess_a/messages.jsonl",
        &[
            ide(json!({"type": "user", "content": WORDS})),
            ide(
                json!({"type": "tool_call", "toolCallId": "t1", "toolName": "read_file", "args": {"path": skill}}),
            ),
            ide(
                json!({"type": "tool_result", "toolCallId": "t1", "content": WORDS, "success": true}),
            ),
            ide(
                json!({"type": "session_metadata", "key": "contextUsage", "value": {"usagePercentage": 12.5}}),
            ),
            ide(
                json!({"type": "usage_summary", "promptTurnSummaries": [{"usage": 1.5}], "elapsedTime": 11000, "status": "success"}),
            ),
        ],
    );
    let cli = |kind: &str, data: Value| json!({"version": "v1", "kind": kind, "data": data});
    lines(
        "kiro/sessions/cli/c1.jsonl",
        &[
            cli(
                "Prompt",
                json!({"message_id": "m1", "content": [{"kind": "text", "data": WORDS}], "meta": {"timestamp": 1_790_726_400}}),
            ),
            cli(
                "AssistantMessage",
                json!({"message_id": "m2", "content": [{"kind": "text", "data": WORDS},
                    {"kind": "toolUse", "data": {"toolUseId": "u1", "name": "shell", "input": {"command": WORDS}}}]}),
            ),
            cli(
                "ToolResults",
                json!({"message_id": "m3", "content": [{"kind": "toolResult", "data": {"toolUseId": "u1", "status": "ok", "content": [{"kind": "text", "data": WORDS}]}}]}),
            ),
        ],
    );
    for (root, id) in [("pi", "p1"), ("omp", "o1")] {
        lines(
            &format!("{root}/agent/sessions/proj/{id}.jsonl"),
            &[
                json!({"type": "session", "id": id, "timestamp": at, "cwd": "/work/é"}),
                json!({"type": "message", "message": {"role": "system", "content": "", "sections": {
                    "preamble": WORDS, "skills": format!("<skills>\n<skill>\n<name>alpha</name>\n<description>{WORDS}</description>\n<location>{skill}</location>\n</skill>\n</skills>"),
                    "mcp_servers": "<mcp_servers>\n- mcp__neo (codemode): é\n</mcp_servers>"},
                    "toolsAdded": [{"name": "read", "description": WORDS}]}}),
                json!({"type": "message", "message": {"role": "user", "content": [{"type": "text", "text": WORDS}]}}),
                json!({"type": "message", "message": {"role": "assistant",
                    "content": [{"type": "toolCall", "id": "c1", "name": "read", "arguments": {"path": skill}}],
                    "usage": {"input": 100, "cacheRead": 50, "output": 10, "totalTokens": 160, "contextPercent": 10.0},
                    "contextSnapshot": {"promptTokens": 150, "nonMessageTokens": 15}}}),
                json!({"type": "message", "message": {"role": "toolResult", "toolCallId": "c1", "toolName": "read", "content": [{"type": "text", "text": WORDS}]}}),
            ],
        );
    }
    lines(
        "dsh/sessions/proj/s1/session.v4.jsonl",
        &[
            json!({"type": "session", "version": 4, "id": "s1", "createdAt": 1_792_474_601_407.0, "cwd": "/work/é", "delegationDepth": 0}),
            json!({"type": "turn/start", "time": 1_792_477_539_414.0, "data": {"turn": 1}}),
            json!({"type": "system/message", "data": {"message": {"role": "system", "content": [{"type": "text", "text": WORDS}]}}}),
            json!({"type": "user/message", "time": 1_792_477_539_468.0, "data": {"content": [{"type": "text", "text": WORDS}], "source": {"kind": "user"}, "role": "user"}}),
            json!({"type": "request/header", "data": {"header": {"config": {"model": "grok"}, "tools": [{"name": "mcp__c__q", "description": WORDS}]}}}),
            json!({"type": "request/context", "data": {"contextWindow": 500000}}),
            json!({"type": "tool/call", "time": 1_792_477_540_000.0, "data": {"callId": "c1", "name": "bash", "arguments": "{\"command\":\"ls\"}"}}),
            json!({"type": "tool/result", "time": 1_792_477_541_000.0, "data": {"message": {"toolCallId": "c1", "content": [{"type": "text", "text": WORDS}]}}}),
            json!({"type": "assistant/message", "time": 1_792_477_542_037.0, "data": {"message": {"content": [{"type": "text", "text": WORDS}]}, "usage": {"inputTokens": 21206}}}),
        ],
    );
    lines(
        "claude/projects/-work-app/a1.jsonl",
        &[
            json!({"type": "user", "timestamp": at, "sessionId": "a1", "cwd": "/work/é", "message": {"role": "user", "content": WORDS}}),
            json!({"type": "assistant", "timestamp": at, "message": {"role": "assistant", "model": "claude",
                "usage": {"input_tokens": 100, "cache_read_input_tokens": 900, "cache_creation_input_tokens": 50},
                "content": [{"type": "thinking", "thinking": WORDS}, {"type": "text", "text": WORDS},
                    {"type": "tool_use", "id": "t1", "name": "Read", "input": {"file_path": skill}}]}}),
            json!({"type": "user", "timestamp": at, "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t1", "content": WORDS}]}}),
            json!({"type": "system", "subtype": "compact_boundary", "timestamp": at, "compactMetadata": {"preTokens": 120000}}),
        ],
    );
    let codex =
        |kind: &str, payload: Value| json!({"timestamp": at, "type": kind, "payload": payload});
    lines(
        "codex/sessions/2026/10/20/rollout-1.jsonl",
        &[
            codex(
                "session_meta",
                json!({"id": "x1", "timestamp": at, "cwd": "/work/é", "model": "gpt", "instructions": WORDS}),
            ),
            codex(
                "turn_context",
                json!({"model": "gpt", "user_instructions": WORDS, "model_context_window": 272000, "tools": [{"name": "shell", "description": WORDS}]}),
            ),
            codex(
                "response_item",
                json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": WORDS}]}),
            ),
            codex(
                "response_item",
                json!({"type": "reasoning", "summary": [{"type": "summary_text", "text": WORDS}]}),
            ),
            codex(
                "response_item",
                json!({"type": "function_call", "name": "shell", "arguments": "{\"command\":[\"ls\"]}", "call_id": "c9"}),
            ),
            codex(
                "response_item",
                json!({"type": "function_call_output", "call_id": "c9", "output": WORDS}),
            ),
            codex(
                "event_msg",
                json!({"type": "token_count", "info": {"last_token_usage": {"input_tokens": 2000, "cached_input_tokens": 1500}, "model_context_window": 272000}}),
            ),
        ],
    );
    lines(
        "cursor/projects/Users-me-app/agent-transcripts/u1/u1.jsonl",
        &[
            json!({"role": "user", "message": {"content": [{"type": "text", "text": WORDS}]}}),
            json!({"role": "assistant", "message": {"content": [{"type": "text", "text": WORDS}, {"type": "tool_use", "name": "Read", "input": {"path": skill}}]}}),
        ],
    );
    let qoder = |kind: &str, message: Value| json!({"type": kind, "timestamp": at, "sessionId": "q1", "cwd": "/work/é", "message": message});
    lines(
        "qoder/projects/-work-app/q1.jsonl",
        &[
            json!({"type": "runtime-config", "timestamp": at, "model": "qwen", "contextWindow": 200000}),
            qoder(
                "user",
                json!({"role": "user", "content": [{"type": "text", "text": WORDS}]}),
            ),
            qoder(
                "assistant",
                json!({"id": "m1", "role": "assistant", "usage": {"input_tokens": 5, "context_usage_ratio": 0.25, "credits": 1.0},
                "content": [{"type": "tool_use", "id": "c1", "name": "Read", "input": {"file_path": skill}}]}),
            ),
            qoder(
                "user",
                json!({"role": "user", "content": [{"type": "tool_result", "tool_use_id": "c1", "content": [{"type": "text", "text": WORDS}]}]}),
            ),
            json!({"type": "attachment", "sessionId": "q1", "attachment": {"type": "skill_listing", "content": WORDS, "names": ["alpha"]}}),
        ],
    );
    files
}

fn sessions(lab: &Lab) -> Vec<SessionRef> {
    LibraryScanner::scan(&lab.roots()).sessions
}

fn negative(report: &SessionReport) -> Option<&'static str> {
    let slices = report.standing.iter().chain(&report.transcript);
    if slices.into_iter().any(|slice| slice.bytes < 0) {
        return Some("slice bytes");
    }
    if report.prompt_tokens.is_some_and(|tokens| tokens < 0) {
        return Some("prompt tokens");
    }
    if report.context_window.is_some_and(|window| window < 0) {
        return Some("context window");
    }
    if report.context_percent.is_some_and(|percent| percent < 0.0) {
        return Some("context percent");
    }
    if report.tools.iter().any(|tool| tool.result_bytes < 0) {
        return Some("tool bytes");
    }
    if report.trajectory.iter().any(|entry| entry.bytes < 0) {
        return Some("trajectory bytes");
    }
    None
}

/// Runs `check`, keeping one example per distinct failure.
fn probe(failures: &mut BTreeMap<String, String>, case: &str, check: impl FnOnce()) {
    if let Err(panic) = catch_unwind(AssertUnwindSafe(check)) {
        let message = panic
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| panic.downcast_ref::<&str>().map(|text| text.to_string()))
            .unwrap_or_default();
        let message: String = message.chars().take(160).collect();
        failures.entry(message).or_insert_with(|| case.to_string());
    }
}

fn read_all(references: &[SessionRef]) {
    for reference in references {
        let report = SessionAnalyzer::report(reference);
        if let Some(field) = negative(&report) {
            panic!("negative {field} from {}", reference.source.raw());
        }
        SessionAnalyzer::digest(reference);
    }
}

/// The sessions a damaged file can change: those whose folder or file holds it.
fn owners(all: &[SessionRef], file: &Path) -> Vec<SessionRef> {
    all.iter()
        .filter(|reference| {
            let locator = Path::new(&reference.locator);
            file == locator
                || file.starts_with(locator)
                || file.with_extension("json") == locator.with_extension("json")
        })
        .cloned()
        .collect()
}

#[test]
fn the_corpus_covers_every_source() {
    let lab = Lab::new();
    lab.env();
    let files = corpus(&lab);
    let all = sessions(&lab);
    let sources: BTreeSet<&str> = all.iter().map(|session| session.source.raw()).collect();
    assert_eq!(sources.len(), 11, "{sources:?}");
    for file in &files {
        let cache = file.to_string_lossy().contains("/mcps/");
        assert!(
            cache || !owners(&all, file).is_empty(),
            "{}",
            file.display()
        );
    }
    read_all(&all);
}

#[test]
fn a_file_cut_at_any_byte_is_read_without_panic() {
    let lab = Lab::new();
    lab.env();
    let files = corpus(&lab);
    let all = sessions(&lab);
    let mut failures = BTreeMap::new();
    for file in &files {
        let whole = std::fs::read(file).unwrap();
        let readers = owners(&all, file);
        for cut in 0..whole.len() {
            std::fs::write(file, &whole[..cut]).unwrap();
            let case = format!("{} cut at {cut}", file.display());
            probe(&mut failures, &case, || read_all(&readers));
            // Listing reads headers of its own.
            if cut % 16 == 0 {
                probe(&mut failures, &case, || {
                    sessions(&lab);
                });
            }
        }
        std::fs::write(file, whole).unwrap();
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

fn pointers(value: &Value, prefix: String, out: &mut Vec<String>) {
    out.push(prefix.clone());
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                let key = key.replace('~', "~0").replace('/', "~1");
                pointers(child, format!("{prefix}/{key}"), out);
            }
        }
        Value::Array(items) => {
            for (index, child) in items.iter().enumerate() {
                pointers(child, format!("{prefix}/{index}"), out);
            }
        }
        _ => {}
    }
}

fn hostile() -> Vec<Value> {
    vec![
        Value::Null,
        json!(true),
        json!(-1),
        json!(i64::MIN),
        json!(i64::MAX),
        json!(u64::MAX),
        json!(1e308),
        json!(""),
        json!("é".repeat(400)),
        json!("<user_query><system-reminder><skills_instructions>\n- é: 🦀\nAbsolute path: é/SKILL.md"),
        json!("- **é**: 🦀\n- `é`: 🦀\nExit code: é"),
        json!("file://%é%2/skills/é/SKILL.md"),
        json!([]),
        json!({}),
        json!([[[null]], {"text": 1}]),
    ]
}

/// One thread's part of the files, in a folder of its own.
fn replace_fields(share: usize) -> BTreeMap<String, String> {
    let lab = Lab::new();
    lab.env();
    let files = corpus(&lab);
    let all = sessions(&lab);
    let hostile = hostile();
    let mut failures = BTreeMap::new();
    for file in files.iter().skip(share).step_by(SHARES) {
        let whole = std::fs::read_to_string(file).unwrap();
        let readers = owners(&all, file);
        let jsonl = file.extension().is_some_and(|ext| ext == "jsonl");
        let rows: Vec<&str> = if jsonl {
            whole.lines().collect()
        } else {
            vec![whole.as_str()]
        };
        for (row, text) in rows.iter().enumerate() {
            let original: Value = serde_json::from_str(text).unwrap();
            let mut paths = Vec::new();
            pointers(&original, String::new(), &mut paths);
            for path in paths {
                for bad in &hostile {
                    let mut value = original.clone();
                    *value.pointer_mut(&path).unwrap() = bad.clone();
                    let damaged = value.to_string();
                    let mut copy = rows.clone();
                    copy[row] = &damaged;
                    // Twice over, so a sum of two hostile counts is made too.
                    let body = if jsonl {
                        format!("{}\n{}", copy.join("\n"), damaged)
                    } else {
                        damaged.clone()
                    };
                    std::fs::write(file, body).unwrap();
                    let case = format!("{} row {row} {path} = {bad}", file.display());
                    probe(&mut failures, &case, || read_all(&readers));
                    probe(&mut failures, &case, || {
                        sessions(&lab);
                    });
                }
            }
        }
        std::fs::write(file, whole).unwrap();
    }
    failures
}

#[test]
fn any_field_replaced_by_nonsense_is_read_without_panic() {
    let workers: Vec<_> = (0..SHARES)
        .map(|share| std::thread::spawn(move || replace_fields(share)))
        .collect();
    let mut failures = BTreeMap::new();
    for worker in workers {
        failures.extend(worker.join().unwrap());
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn binary_garbage_and_deep_nesting_are_skipped() {
    let lab = Lab::new();
    lab.env();
    let files = corpus(&lab);
    let all = sessions(&lab);
    let deep = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
    let garbage: [&[u8]; 3] = [
        b"\xff\xfe\x00\x01{{{",
        deep.as_bytes(),
        b"SQLite format 3\x00",
    ];
    for file in &files {
        let whole = std::fs::read(file).unwrap();
        let readers = owners(&all, file);
        let jsonl = file.extension().is_some_and(|ext| ext == "jsonl");
        for junk in garbage {
            let before: Vec<_> = readers.iter().map(figures).collect();
            if jsonl {
                let mut body = whole.clone();
                body.push(b'\n');
                body.extend_from_slice(junk);
                std::fs::write(file, body).unwrap();
                let after: Vec<_> = readers.iter().map(figures).collect();
                assert_eq!(after, before, "{}", file.display());
            }
            std::fs::write(file, junk).unwrap();
            read_all(&readers);
            sessions(&lab);
            std::fs::write(file, &whole).unwrap();
        }
    }
}

/// What the window adds up from a transcript.
fn figures(reference: &SessionRef) -> String {
    let report = SessionAnalyzer::report(reference);
    let slices: Vec<_> = report
        .standing
        .iter()
        .chain(&report.transcript)
        .map(|slice| (slice.kind, slice.bytes))
        .collect();
    let tools: Vec<_> = report
        .tools
        .iter()
        .map(|tool| (tool.name.clone(), tool.calls, tool.result_bytes))
        .collect();
    format!(
        "{slices:?} {tools:?} turns {} events {} tokens {:?}",
        report.turns.len(),
        report.trajectory.len(),
        report.prompt_tokens
    )
}

/// An agent appends while this reads. The unfinished line must count for nothing.
#[test]
fn a_line_still_being_written_changes_no_figure() {
    let lab = Lab::new();
    lab.env();
    let files = corpus(&lab);
    let all = sessions(&lab);
    let mut wrong = BTreeSet::new();
    for file in files
        .iter()
        .filter(|file| file.extension().is_some_and(|ext| ext == "jsonl"))
    {
        let whole = std::fs::read(file).unwrap();
        let readers = owners(&all, file);
        let mut settled = 0usize;
        let mut expected: Vec<String> = Vec::new();
        for cut in 1..whole.len() {
            if whole[cut - 1] == b'\n' {
                settled = cut;
                std::fs::write(file, &whole[..settled]).unwrap();
                expected = readers.iter().map(figures).collect();
            }
            // A cut just before the newline leaves a whole row.
            if settled == 0 || cut == settled || whole[cut] == b'\n' || cut % 7 != 0 {
                continue;
            }
            std::fs::write(file, &whole[..cut]).unwrap();
            if readers.iter().map(figures).collect::<Vec<_>>() != expected {
                wrong.insert(file.display().to_string());
            }
        }
        std::fs::write(file, whole).unwrap();
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

fn snapshot(root: &Path, out: &mut BTreeMap<PathBuf, (Vec<u8>, SystemTime)>) {
    for entry in std::fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            snapshot(&path, out);
        } else {
            let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
            out.insert(path.clone(), (std::fs::read(&path).unwrap(), modified));
        }
    }
}

#[test]
fn no_command_changes_a_session_file() {
    let lab = Lab::new();
    let environment = lab.env();
    corpus(&lab);
    // The IDE keeps its databases in WAL mode. Here it died with rows still in
    // the log, which the next writer to close the file would copy back.
    let writer = rusqlite::Connection::open(lab.path("qoder-ide/main.sqlite")).unwrap();
    writer
        .execute_batch(
            "pragma journal_mode=wal;
             pragma wal_autocheckpoint=0;
             insert into chat_sessions (session_id, title, cwd, created_at, updated_at)
               values ('ide-1', 't', '/work/app', 1, 1);
             insert into chat_session_messages (session_id, sequence, payload_json, payload_bytes, role)
               values ('ide-1', 1, '{\"parts\":[{\"type\":\"text\",\"text\":\"hi\"}]}', 40, 'user');",
        )
        .unwrap();
    let db = lab.path("qoder-ide/main.sqlite");
    let wal = lab.path("qoder-ide/main.sqlite-wal");
    let kept = (std::fs::read(&db).unwrap(), std::fs::read(&wal).unwrap());
    drop(writer);
    std::fs::write(&db, kept.0).unwrap();
    std::fs::write(&wal, kept.1).unwrap();
    lab.sqlite(
        "cursor/ai-tracking/ai-code-tracking.db",
        &[
            "create table conversation_summaries (conversationId text, title text, model text, updatedAt integer);
             insert into conversation_summaries values ('u1', 'named', 'm', 1792000000000);",
        ],
    );

    let mut before = BTreeMap::new();
    snapshot(lab.dir.path(), &mut before);

    let all = sessions(&lab);
    assert!(all.iter().any(|session| session.session_id == "ide-1"));
    let run = |args: &[&str]| {
        let argv: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
        PromptscopeDispatch::dispatch(&argv, "0.0.0-dev", &environment)
    };
    run(&["scan", "--json"]);
    run(&["sessions", "list", "--all", "--json"]);
    for session in &all {
        run(&["sessions", "show", &session.id, "--json"]);
        run(&["report", &session.id, "--json"]);
    }
    run(&["watch", "--once", "--json"]);
    read_all(&all);

    let mut after = BTreeMap::new();
    snapshot(lab.dir.path(), &mut after);
    let sidecar = |path: &Path| {
        let name = path.to_string_lossy();
        // SQLite's own shared-memory index; it holds no session data.
        name.ends_with("-shm")
    };
    before.retain(|path, _| !sidecar(path));
    after.retain(|path, _| !sidecar(path));
    let changed: Vec<_> = before
        .keys()
        .chain(after.keys())
        .filter(|path| before.get(*path) != after.get(*path))
        .collect();
    assert!(changed.is_empty(), "{changed:#?}");
}

/// Tool results with a pasted image reach many megabytes on one line.
#[test]
fn a_very_long_line_is_read_in_reasonable_time() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log.jsonl");
    let long = "a".repeat(24 * 1024 * 1024);
    std::fs::write(&path, format!("{long}\nshort\n")).unwrap();
    let started = Instant::now();
    let mut lengths = Vec::new();
    for_each_line(&path, 64 * 1024 * 1024, |line| {
        lengths.push(line.len());
        true
    });
    assert_eq!(lengths, [long.len(), 5]);
    assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
}

/// DSH writes `.zstd` and Codex may write `.zst`. They are read through the
/// `zstd` program, which the machine running these tests must have.
#[test]
fn a_compressed_log_reads_like_the_plain_one_and_a_cut_one_is_refused() {
    let lab = Lab::new();
    lab.env();
    let files = corpus(&lab);
    let plain = sessions(&lab);
    for (name, suffix) in [("session.v4.jsonl", "zstd"), ("rollout-1.jsonl", "zst")] {
        let file = files
            .iter()
            .find(|file| file.ends_with(name) || file.to_string_lossy().ends_with(name))
            .unwrap();
        let before = owners(&plain, file);
        let expected = figures(&before[0]);
        let status = std::process::Command::new("zstd")
            .args(["-q", "--rm"])
            .arg(file)
            .arg("-o")
            .arg(format!("{}.{suffix}", file.display()))
            .status()
            .expect("zstd is installed");
        assert!(status.success());
        let packed = PathBuf::from(format!("{}.{suffix}", file.display()));
        let all = sessions(&lab);
        let after = all
            .iter()
            .find(|session| session.id == before[0].id)
            .expect("still listed");
        assert_eq!(after.title, before[0].title);
        assert_eq!(figures(after), expected, "{name}");

        let whole = std::fs::read(&packed).unwrap();
        std::fs::write(&packed, &whole[..whole.len() / 2]).unwrap();
        let cut = SessionAnalyzer::report(after);
        assert!(
            cut.transcript.is_empty() && !cut.notes.is_empty(),
            "{name}: {:?}",
            cut.notes
        );
        sessions(&lab);
    }
}
