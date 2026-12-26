//! Extra trajectories and event rows for the Pi family and Cursor, from the
//! shapes their logs actually carry.

mod support;

use promptscope_core::{AgentSource, LibraryScanner, SessionAnalyzer, SessionRef, SliceKind};
use serde_json::{json, Value};
use support::{standing_bytes, Lab};

fn scan(lab: &Lab) -> Vec<SessionRef> {
    LibraryScanner::scan(&lab.roots()).sessions
}

fn find<'a>(sessions: &'a [SessionRef], id: &str) -> &'a SessionRef {
    sessions
        .iter()
        .find(|session| session.session_id == id)
        .unwrap_or_else(|| panic!("missing session {id}"))
}

#[test]
fn pi_events_custom_messages_tools_and_sections() {
    let lab = Lab::new();
    let skill = lab.write("pi/agent/skills/beta/SKILL.md", "beta body");
    let rows: Vec<Value> = vec![
        json!({"type": "session", "id": "pi-events", "timestamp": "2026-10-19T00:00:00Z", "cwd": "/work/pi"}),
        json!({"type": "message", "message": {"role": "system", "content": "", "sections": {
            "preamble": "",
            "tools": "",
            "rules": "<rules>r</rules>",
            "docs": "doc",
            "project_context": "<project_instructions path=\"/work/CLAUDE.md\">keep</project_instructions>\n<project_instructions>no path</project_instructions>",
            "skills": format!(
                "<skill><name></name></skill><skill><description>no name</description></skill><skill><name>beta</name><description>Beta skill</description><location>{}</location></skill>",
                skill.display()
            ),
            "cwd": "/work/pi",
            "mcp_servers": "- mcp__plain (tools): one\n  more\n- unclosed(x\n- bare"
        }, "toolsAdded": [{"name": "read"}, {"description": "no name"}]}}),
        json!({"type": "message", "timestamp": "2026-10-19T00:00:01Z", "message": {"role": "user", "content": "hello"}}),
        json!({"type": "custom", "customType": "tool_execution_start", "data": {"toolCallId": "t1", "startedAt": "2026-10-19T00:00:01.500Z"}}),
        json!({"type": "message", "message": {"role": "assistant", "timestamp": "2026-10-19T00:00:02Z", "content": [
            {"type": "thinking", "text": "thought"},
            {"type": "text", "text": ""},
            {"type": "toolCall", "id": "t1", "name": "skill", "arguments": {"name": "beta"}},
            {"type": "toolCall", "name": "subagent_task", "arguments": "{\"path\":\"/x/skills/beta/SKILL.md\"}", "intent": "do"},
            {"type": "toolCall", "name": "workflow", "arguments": {"skill": "beta"}},
            {"type": "unknown"}
        ], "usage": {"input": 100, "cacheRead": 50, "contextPercent": 12.3456}, "contextSnapshot": {"nonMessageTokens": 42}, "stopReason": "aborted"}}),
        json!({"type": "message", "timestamp": "2026-10-19T00:00:03Z", "message": {"role": "toolResult", "toolCallId": "t1", "toolName": "skill", "content": "result", "isError": true}}),
        json!({"type": "message", "timestamp": "2026-10-19T00:00:04Z", "message": {"role": "toolResult", "toolName": "orphan", "content": "x"}}),
        json!({"type": "message", "message": {"role": "assistant", "content": [{"type": "text", "text": "done"}], "stopReason": "error", "errorMessage": "boom"}}),
        json!({"type": "message", "message": {"role": "assistant", "content": [{"type": "text", "text": "cut"}], "stopReason": "length"}}),
        json!({"type": "compaction", "timestamp": "2026-10-19T00:00:05Z", "tokensBefore": 50, "tokensAfter": 20, "method": "summarize", "summary": "short"}),
        json!({"type": "model_change", "provider": "p", "modelId": "m"}),
        json!({"type": "model_change"}),
        json!({"type": "mode_change", "mode": "plan"}),
        json!({"type": "mode_change"}),
        json!({"type": "ttsr_injection", "injectedRules": ["r1", "r2", 1]}),
        json!({"type": "custom", "customType": "tool_execution_start", "data": {}}),
        json!({"type": "custom", "customType": "goal-completed", "timestamp": "2026-10-19T00:00:06Z", "data": {"tokensUsed": 7, "timeUsedSeconds": 3}}),
        json!({"type": "custom", "customType": "goal-completed", "data": {}}),
        json!({"type": "custom", "customType": "unknown", "data": {}}),
        json!({"type": "custom", "customType": "session_exit", "data": {}}),
        json!({"type": "custom_message", "customType": "image-attachment", "content": "x"}),
        json!({"type": "custom_message", "customType": "skill-prompt", "content": "abc", "details": {"name": "beta"}}),
        json!({"type": "custom_message", "customType": "async-result", "content": "abc", "details": {"jobs": [{"label": "job one", "durationMs": 120}]}}),
        json!({"type": "custom_message", "customType": "async-result", "details": {}}),
        json!({"type": "custom_message", "customType": "irc:incoming", "details": {"from": "bot"}}),
        json!({"type": "custom_message", "customType": "irc:incoming"}),
        json!({"type": "custom_message", "customType": "thinking-loop-redirect"}),
        json!({"type": "custom_message"}),
        json!({"type": "message", "message": {"role": "assistant", "content": [{"type": "thinking", "thinking": "deep"}], "stopReason": "aborted"}}),
        json!({"type": "message"}),
        json!({"type": "message", "message": {"role": "other", "content": "misc"}}),
        json!({"type": "message", "message": {"role": "system", "content": "plain"}}),
        json!({"type": "message", "message": {"role": "system", "content": "", "sections": "not an object"}}),
    ];
    lab.write_lines("pi/agent/sessions/proj/events.jsonl", &rows);
    let sessions = scan(&lab);
    let report = SessionAnalyzer::report(find(&sessions, "pi-events"));

    let labels: Vec<&str> = report
        .trajectory
        .iter()
        .map(|entry| entry.label.as_str())
        .collect();
    let kinds: Vec<&str> = report
        .trajectory
        .iter()
        .map(|entry| entry.kind.as_str())
        .collect();
    for needle in [
        "mode → plan",
        "rules injected · r1, r2",
        "goal completed · 7 tokens",
        "skill invoked · beta",
        "background job done · job one",
        "message from agent bot",
        "guard · thinking-loop-redirect",
        "session ended · exit",
        "model → p/m",
    ] {
        assert!(labels.contains(&needle), "missing {needle} in {labels:?}");
    }
    assert!(kinds.contains(&"subagent"));
    assert!(kinds.contains(&"compaction"));
    let failed: Vec<&str> = report
        .trajectory
        .iter()
        .filter(|entry| entry.failed)
        .map(|entry| entry.label.as_str())
        .collect();
    assert!(failed.contains(&"reply aborted"));
    assert!(failed.contains(&"request failed · boom"));
    assert!(report
        .trajectory
        .iter()
        .any(|entry| entry.kind == "tool" && entry.label.starts_with("skill ·") && entry.failed));
    assert!(failed.contains(&"reply length"));
    assert!(failed.contains(&"guard · thinking-loop-redirect"));
    let goal = report
        .trajectory
        .iter()
        .find(|entry| entry.label == "goal completed · 7 tokens")
        .unwrap();
    assert_eq!(goal.duration_ms, Some(3000));
    let skill_call = report
        .tools
        .iter()
        .find(|tool| tool.name == "skill")
        .unwrap();
    assert_eq!(skill_call.calls, 1);
    assert!(skill_call.result_bytes > 0);
    assert!(report.tools.iter().any(|tool| tool.name == "orphan"));
    assert!(report.tools.iter().any(|tool| tool.name == "read"));
    assert!(report.skills.iter().any(|skill| skill.name == "beta"));
    let beta = report
        .skills
        .iter()
        .find(|skill| skill.name == "beta")
        .unwrap();
    assert_eq!(beta.read_count, 2);
    let names: Vec<&str> = report.mcp.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, ["plain", "unclosed(x", "bare"]);
    assert_eq!(report.steering[0].name, "/work/CLAUDE.md");
    assert!(report.context_percent.unwrap() > 12.3);
    assert_eq!(report.prompt_tokens, Some(150));
    assert_eq!(report.context_window, Some(1215));
    assert!(report
        .notes
        .iter()
        .any(|note| note.contains("Non-message tokens at the last turn: 42")));
    assert!(!report.truncated);

    // The quick digest reads the same file with the small cap.
    let digest = SessionAnalyzer::digest(find(&sessions, "pi-events"));
    assert_eq!(digest.id, "pi:pi-events");
}

#[test]
fn cursor_thinking_dynamic_tools_skills_and_cached_mcp() {
    let lab = Lab::new();
    let project = "cursor/projects/Users-me-app";
    let transcript = format!("{project}/agent-transcripts/u1/u1.jsonl");
    let rows: Vec<Value> = vec![
        json!({"role": "user", "message": {"content": [{"type": "text", "text": "hello"}, {"type": "image"}]}}),
        json!({"role": "user", "message": {"content": [{"type": "text", "text": "second"}]}}),
        json!({"role": "assistant", "message": {"content": [
            {"type": "text", "text": ""},
            {"type": "text", "text": "reply"},
            {"type": "thinking", "thinking": "think"},
            {"type": "thinking", "text": "text think"},
            {"type": "thinking"},
            {"type": "tool_use", "name": "CallDynamicTool", "input": {"namespace": "github", "toolName": "search"}},
            {"type": "tool_use", "name": "CallDynamicTool", "input": {"namespace": "cursor", "toolName": "Read"}},
            {"type": "tool_use", "name": "CallDynamicTool", "input": {"namespace": "other", "toolName": "ping"}},
            {"type": "tool_use", "name": "CallDynamicTool"},
            {"type": "tool_use", "name": "CallDynamicTool", "input": {"namespace": "", "toolName": "x"}},
            {"type": "tool_use", "name": "GetDynamicTools", "input": {"namespace": "toolsrv"}},
            {"type": "tool_use", "name": "GetDynamicTools", "input": {"namespace": "cursor"}},
            {"type": "tool_use", "name": "GetDynamicTools"},
            {"type": "tool_use", "name": "Read", "input": {"path": "/x", "skill": "beta"}},
            {"type": "tool_use", "name": "Read", "input": {"path": "/a/skills/beta/SKILL.md"}},
            {"type": "tool_use", "name": "Read", "input": "not object"},
            {"type": "other"}
        ]}}),
        json!({"role": "assistant", "message": {"content": []}}),
        json!({"role": "helper", "message": {"content": [{"type": "text", "text": "ignored"}]}}),
        json!({"role": "assistant"}),
        json!({"role": "user", "message": {"content": [{"type": "text", "text": "<command-name>x</command-name>"}]}}),
    ];
    lab.write_lines(&transcript, &rows);
    let tool = lab.write(
        &format!("{project}/mcps/github/tools/search.json"),
        "{\"name\":\"SearchCode\"}",
    );
    assert!(tool.exists());
    lab.write(
        &format!("{project}/mcps/github/tools/readme.txt"),
        "ignored",
    );
    lab.write(
        &format!("{project}/mcps/github/tools/broken.json"),
        "not json",
    );
    lab.write(&format!("{project}/mcps/plainfile"), "not a dir");
    lab.write(&format!("{project}/mcps/.hidden/tools/a.json"), "{}");
    lab.write(&format!("{project}/mcps/empty/tools/.keep"), "x");

    let sessions = scan(&lab);
    let reference = find(&sessions, "u1");
    assert_eq!(reference.cwd, "/Users/me/app");
    let report = SessionAnalyzer::report(reference);
    let kinds: Vec<&str> = report
        .trajectory
        .iter()
        .map(|entry| entry.kind.as_str())
        .collect();
    assert!(kinds.contains(&"reasoning"));
    assert!(kinds.contains(&"assistant"));
    let labels: Vec<&str> = report
        .trajectory
        .iter()
        .map(|entry| entry.label.as_str())
        .collect();
    assert!(labels.contains(&"mcp · github/search"));
    assert!(labels.contains(&"cursor · Read"));
    assert!(labels.contains(&"tools · toolsrv"));
    let tool_names: Vec<&str> = report.tools.iter().map(|tool| tool.name.as_str()).collect();
    for name in [
        "mcp__github__search",
        "Read",
        "CallDynamicTool",
        "GetDynamicTools",
    ] {
        assert!(tool_names.contains(&name), "{name} not in {tool_names:?}");
    }
    assert!(report.tools.iter().any(|tool| tool.name == "x"));
    assert!(report.skills.iter().any(|skill| skill.name == "beta"));
    let github = report
        .mcp
        .iter()
        .find(|server| server.name == "github")
        .unwrap();
    assert_eq!(github.status, "cached");
    assert_eq!(github.tool_count, Some(2));
    assert!(github.tools.contains(&"SearchCode".to_string()));
    assert!(github.tools.contains(&"search".to_string()));
    let other = report
        .mcp
        .iter()
        .find(|server| server.name == "other")
        .unwrap();
    assert_eq!(other.status, "called");
    assert_eq!(other.tool_count, Some(1));
    let empty = report
        .mcp
        .iter()
        .find(|server| server.name == "empty")
        .unwrap();
    assert_eq!(empty.tool_count, Some(0));
    assert!(report.trajectory.iter().any(|entry| entry.kind == "user"));
}

#[test]
fn cursor_missing_transcript_returns_an_empty_note() {
    let lab = Lab::new();
    lab.write_lines(
        "cursor/projects/Users-me-app/agent-transcripts/u1/other.jsonl",
        &[json!({"role": "user", "message": {"content": [{"type": "text", "text": "x"}]}})],
    );
    let sessions = scan(&lab);
    let mut missing = find(&sessions, "other").clone();
    missing.session_id = "gone".into();
    missing.locator = lab
        .path("cursor/projects/Users-me-app/agent-transcripts/u1/gone.jsonl")
        .to_string_lossy()
        .into_owned();
    let report = SessionAnalyzer::report(&missing);
    assert!(report.notes[0].contains("Could not read the Cursor transcript."));
    assert!(report.trajectory.is_empty());
}

#[test]
fn cursor_tracking_database_rows_and_bad_database() {
    let lab = Lab::new();
    lab.write_lines(
        "cursor/projects/Users-me-app/agent-transcripts/u1/c1.jsonl",
        &[json!({"role": "user", "message": {"content": [{"type": "text", "text": "hello cursor"}]}})],
    );
    let db = lab.path("cursor/ai-tracking/ai-code-tracking.db");
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    {
        let connection = rusqlite::Connection::open(&db).unwrap();
        connection
            .execute_batch(
                "create table conversation_summaries (conversationId text, title text, model text, updatedAt integer);
                 insert into conversation_summaries values ('c1', 'Summary title', 'model-x', 1700000000000);
                 insert into conversation_summaries values ('c2', '  ', '', 1700000000);
                 insert into conversation_summaries values ('c3', null, null, null);",
            )
            .unwrap();
    }
    let sessions = scan(&lab);
    let c1 = find(&sessions, "c1");
    assert_eq!(c1.title, "Summary title");
    assert_eq!(c1.model.as_deref(), Some("model-x"));
    assert!(c1.updated_at.is_some());

    // A database that is not SQLite, or lacks the table, is ignored.
    let broken = Lab::new();
    broken.write_lines(
        "cursor/projects/Users-me-app/agent-transcripts/u1/c1.jsonl",
        &[json!({"role": "user", "message": {"content": [{"type": "text", "text": "hello"}]}})],
    );
    broken.write("cursor/ai-tracking/ai-code-tracking.db", "not sqlite");
    let sessions = scan(&broken);
    assert_eq!(find(&sessions, "c1").title, "hello");
    let empty_table = Lab::new();
    empty_table.write_lines(
        "cursor/projects/Users-me-app/agent-transcripts/u1/c1.jsonl",
        &[json!({"role": "user", "message": {"content": [{"type": "text", "text": "hello"}]}})],
    );
    let db = empty_table.path("cursor/ai-tracking/ai-code-tracking.db");
    empty_table.sqlite(
        "cursor/ai-tracking/ai-code-tracking.db",
        &["create table other (x text)"],
    );
    assert!(db.exists());
    let sessions = scan(&empty_table);
    assert_eq!(find(&sessions, "c1").title, "hello");
}

#[test]
fn pi_missing_file_reports_truncated_and_no_events() {
    let lab = Lab::new();
    let reference = SessionRef {
        id: "pi:gone".into(),
        source: AgentSource::Pi,
        session_id: "gone".into(),
        title: "gone".into(),
        cwd: String::new(),
        model: None,
        agent: None,
        created_at: None,
        updated_at: None,
        locator: lab.path("pi/missing.jsonl").to_string_lossy().into_owned(),
        transcript_bytes: 0,
        is_subagent: false,
        is_temporary: false,
        context_percent: None,
        fingerprint: "x".into(),
    };
    let report = SessionAnalyzer::report(&reference);
    assert_eq!(report.trajectory.len(), 0);
    assert!(report.standing.is_empty());
    assert_eq!(report.reference.id, "pi:gone");
}

#[test]
fn grok_reasoning_compaction_tool_calls_and_events() {
    let lab = Lab::new();
    let session = "grok/sess-extra";
    let known = lab.write("skills/known/SKILL.md", "known body");
    let unknown = lab.write("other/skills/other/SKILL.md", "other body");
    lab.write(&format!("{session}/tool_definitions.json"), "not json");
    let skill_reminder = format!(
        "<system-reminder>\nThe following skills are available for use:\n\n- known: Does known things.\n  Absolute path: {}\n</system-reminder>",
        known.display()
    );
    let arguments = json!({
        "paths": [known.display().to_string(), unknown.display().to_string()],
        "other": "/a/skills/gone/SKILL.md"
    })
    .to_string();
    lab.write_lines(
        &format!("{session}/chat_history.jsonl"),
        &[
            json!({"type": "system", "content": "You are a test agent."}),
            json!({"type": "user", "content": "<system-reminder>x</system-reminder>", "synthetic_reason": "system_reminder"}),
            json!({"type": "user", "content": "<rules>be brief</rules>", "synthetic_reason": "system_reminder"}),
            json!({"type": "user", "content": skill_reminder, "synthetic_reason": "system_reminder"}),
            json!({"type": "user", "content": "<system-reminder>\nMCP servers connected:\n- ctx (2 tools): docs\n</system-reminder>", "synthetic_reason": "system_reminder"}),
            json!({"type": "reasoning", "encrypted_content": "zzzzzzzzzz"}),
            json!({"type": "reasoning", "summary": "sum"}),
            json!({"type": "reasoning", "content": "plain thought"}),
            json!({"type": "compaction_meta"}),
            json!({"type": "user", "content": "<user_query>first</user_query>"}),
            json!({"type": "assistant", "content": "working", "tool_calls": [
                {"id": "c1", "name": "read_file", "arguments": arguments},
                {"name": "no_id", "arguments": "{}"}
            ]}),
            json!({"type": "tool_result", "tool_call_id": "c1", "content": "result body"}),
            json!({"type": "tool_result", "tool_call_id": "missing", "content": "orphan"}),
            json!({"type": "user", "content": "queued", "synthetic_reason": "context"}),
            json!({"type": "weird", "content": "other block"}),
        ],
    );
    lab.write_lines(
        &format!("{session}/events.jsonl"),
        &[
            json!({"type": "mcp_server_connected", "server_name": "ctx", "tool_count": 5, "tools": ["search"]}),
            json!({"type": "mcp_server_connected", "server_name": "fresh", "tools": ["a", 1]}),
            json!({"type": "mcp_server_failed", "server_name": "auth", "error_type": "auth_required"}),
            json!({"type": "mcp_server_failed", "server_name": "down", "error_type": "timeout"}),
            json!({"type": "mcp_server_failed", "server_name": "fresh", "error_type": "timeout"}),
            json!({"type": "mcp_server_connected", "tools": ["ignored"]}),
            json!({"type": "other"}),
            json!("not json"),
        ],
    );
    let base: i64 = 1_792_000_000_000;
    let row = |update: Value, ms: i64| {
        json!({"timestamp": ms / 1000, "method": "session/update",
               "params": {"sessionId": "sess-extra", "update": update, "_meta": {"agentTimestampMs": ms}}})
    };
    lab.write_lines(
        &format!("{session}/updates.jsonl"),
        &[
            json!({"method": "no params"}),
            json!({"params": {"sessionId": "x"}}),
            json!({"params": {"update": "not an object"}}),
            row(json!({"sessionUpdate": "user_message_chunk", "content": {"text": "one"}}), base),
            row(json!({"sessionUpdate": "user_message_chunk", "content": {"text": " more"}}), base + 10),
            row(json!({"sessionUpdate": "user_message_chunk", "content": {"text": "two"}, "_meta": {"promptIndex": 1}}), base + 20),
            row(json!({"sessionUpdate": "agent_message_chunk", "content": {"text": ""}}), base + 30),
            row(json!({"sessionUpdate": "agent_message_chunk", "content": {"text": "part"}}), base + 40),
            row(json!({"sessionUpdate": "agent_message_chunk", "content": {"text": " two"}}), base + 50),
            row(json!({"sessionUpdate": "agent_thought_chunk", "content": {"text": "think"}}), base + 60),
            row(json!({"sessionUpdate": "agent_thought_chunk", "content": {"text": " again"}}), base + 70),
            row(json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "title": "shell: ls", "rawInput": {"cmd": "ls"}}), base + 80),
            row(json!({"sessionUpdate": "tool_call", "title": "lone", "_meta": {"totalTokens": 77}}), base + 90),
            row(json!({"sessionUpdate": "tool_call", "toolCallId": "c2", "title": "Read", "rawInput": {"file_path": "/a/b"},
                        "_meta": {"x.ai/tool": {"name": "Read", "input": {"path": "/a/b"}}}}), base + 100),
            row(json!({"sessionUpdate": "tool_call", "toolCallId": "c3", "title": "task"}), base + 110),
            row(json!({"sessionUpdate": "tool_call_update", "toolCallId": "missing", "status": "completed"}), base + 120),
            row(json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "completed",
                        "content": [{"type": "content", "content": {"text": "out"}}]}), base + 130),
            row(json!({"sessionUpdate": "tool_call_update", "toolCallId": "c2", "status": "failed",
                        "rawOutput": {"error": "no"}}), base + 140),
            row(json!({"sessionUpdate": "tool_call_update", "toolCallId": "c3", "status": "failed"}), base + 150),
            row(json!({"sessionUpdate": "auto_compact_started"}), base + 160),
            row(json!({"sessionUpdate": "auto_compact_completed", "tokens_after": 33}), base + 170),
            row(json!({"sessionUpdate": "auto_compact_started", "tokens_used": 99}), base + 180),
            row(json!({"sessionUpdate": "auto_compact_completed", "tokens_before": 99, "tokens_after": 11}), base + 190),
            row(json!({"sessionUpdate": "retry_state", "attempt": 2, "max_retries": 4, "reason": "busy"}), base + 200),
            row(json!({"sessionUpdate": "retry_state"}), base + 210),
            row(json!({"sessionUpdate": "turn_completed", "stop_reason": "max_tokens", "elapsed_ms": 500}), base + 220),
            row(json!({"sessionUpdate": "turn_completed"}), base + 230),
            row(json!({"sessionUpdate": "auto_compact_completed"}), base + 240),
        ],
    );
    let report = SessionAnalyzer::report(&lab.reference(AgentSource::Grok, session));
    let trail = &report.trajectory;
    let labels: Vec<&str> = trail.iter().map(|entry| entry.label.as_str()).collect();
    assert!(report
        .transcript
        .iter()
        .any(|slice| slice.kind == promptscope_core::SliceKind::Reasoning && slice.bytes >= 10));
    assert!(report
        .notes
        .iter()
        .any(|note| note.contains("The session was compacted")));
    assert!(report
        .notes
        .iter()
        .any(|note| note.contains("no system_prompt.txt")));
    assert!(report
        .notes
        .iter()
        .any(|note| note.contains("tool_definitions.json")));
    assert!(labels.iter().any(|label| label.contains("shell ·")) || labels.contains(&"shell"));
    assert!(labels.contains(&"Read · /a/b"));
    assert!(labels.contains(&"retry 2/4 · busy"));
    assert!(labels.contains(&"retry · "));
    assert!(labels.contains(&"compaction started"));
    assert!(labels.contains(&"compaction 99 → 11 tokens"));
    assert!(labels.contains(&"turn max_tokens"));
    let failed: Vec<&str> = trail
        .iter()
        .filter(|entry| entry.failed)
        .map(|entry| entry.label.as_str())
        .collect();
    assert!(failed.contains(&"retry 2/4 · busy"));
    assert!(failed.contains(&"Read · /a/b"));
    assert!(failed.contains(&"task"));
    assert!(failed.contains(&"turn max_tokens"));
    let tools: Vec<&str> = report.tools.iter().map(|tool| tool.name.as_str()).collect();
    for name in ["read_file", "no_id", "tool"] {
        assert!(tools.contains(&name), "{name} missing from {tools:?}");
    }
    assert!(report
        .skills
        .iter()
        .any(|skill| skill.name == "known" && skill.read_count == 1));
    assert!(report
        .skills
        .iter()
        .any(|skill| skill.name == "other" && skill.read_count == 1));
    assert!(report.skills.iter().any(|skill| skill.name == "gone"));
    let mcp: Vec<(&str, &str)> = report
        .mcp
        .iter()
        .map(|row| (row.name.as_str(), row.status.as_str()))
        .collect();
    assert!(mcp.contains(&("ctx", "connected")));
    assert!(mcp.contains(&("fresh", "failed")));
    assert!(mcp.contains(&("auth", "auth")));
    assert!(mcp.contains(&("down", "failed")));

    // Digest stops at the first real query by design, and has fewer entries.
    let digest = SessionAnalyzer::digest(&lab.reference(AgentSource::Grok, session));
    assert_eq!(digest.id, "grok:t");
    assert!(digest.skills.iter().any(|skill| skill.name == "known"));
}

#[test]
fn grok_bad_tool_definitions_and_fallback_titles() {
    let lab = Lab::new();
    let session = "grok/sess-bad";
    lab.write_lines(
        &format!("{session}/chat_history.jsonl"),
        &[json!({"type": "user", "content": "<user_query>hello there</user_query>"})],
    );
    lab.write(&format!("{session}/tool_definitions.json"), "[1, 2]");
    let report = SessionAnalyzer::report(&lab.reference(AgentSource::Grok, session));
    assert!(report.tools.is_empty());
    assert!(report
        .notes
        .iter()
        .any(|note| note.contains("tool_definitions.json")));
    let trail = report.trajectory;
    assert_eq!(trail.len(), 1);
    assert_eq!(trail[0].kind, "user");
}

#[test]
fn codex_every_item_and_event_kind() {
    let lab = Lab::new();
    let file = lab.write_lines(
        "codex/sessions/2026/10/20/rollout-extra.jsonl",
        &[
            json!({"timestamp": "2026-10-20T10:00:00.000Z", "type": "session_meta"}),
            json!({"timestamp": "2026-10-20T10:00:00.000Z", "type": "session_meta", "payload": {
                "id": "cx1", "cwd": "/work/app", "model": "",
                "source": {"subagent": {"depth": 1}},
                "instructions": "",
                "base_instructions": {"text": "BASE RULES"}}}),
            json!({"type": "session_meta", "payload": {"id": "ignored", "instructions": "SECOND"}}),
            json!({"type": "turn_context"}),
            json!({"type": "turn_context", "payload": {
                "model": "gpt-x", "user_instructions": "FOLLOW", "model_context_window": 1000,
                "tools": [{"function": {"name": "fn_tool", "description": "d"}}, {"name": "shell"}]}}),
            json!({"type": "response_item"}),
            json!({"type": "response_item", "payload": {"type": "message", "role": "user", "content": [
                {"type": "input_text", "text": "# AGENTS.md instructions for /w\n<INSTRUCTIONS>rule</INSTRUCTIONS>\nreal task"}]}}),
            json!({"type": "response_item", "payload": {"type": "message", "role": "user", "content": "second task"}}),
            json!({"type": "response_item", "payload": {"type": "message", "role": "user", "content": "<system-reminder>only</system-reminder>"}}),
            json!({"type": "response_item", "payload": {"type": "message", "role": "developer", "content": [
                {"type": "input_text", "text": "dev rules"}]}}),
            json!({"type": "response_item", "payload": {"type": "message", "role": "assistant", "content": "done"}}),
            json!({"type": "response_item", "payload": {"type": "message", "role": "assistant", "content": ""}}),
            json!({"type": "response_item", "payload": {"type": "message", "role": "tool", "content": "other role"}}),
            json!({"type": "response_item", "payload": {"type": "reasoning", "summary": []}}),
            json!({"type": "response_item", "payload": {"type": "reasoning", "summary": [{"text": ""}], "content": "from content"}}),
            json!({"type": "response_item", "payload": {"type": "reasoning", "text": "plain thought"}}),
            json!({"type": "response_item", "payload": {"type": "reasoning", "summary": [{"text": ""}]}}),
            json!({"type": "response_item", "payload": {"type": "function_call", "name": "fn_tool",
                "arguments": "{\"command\":[\"ls\"]}", "call_id": "c1"}}),
            json!({"type": "response_item", "payload": {"type": "function_call", "name": "custom",
                "input": {"path": "/a/b"}, "id": "c2"}}),
            json!({"type": "response_item", "payload": {"type": "function_call", "call_id": "c3"}}),
            json!({"type": "response_item", "payload": {"type": "local_shell_call", "call_id": "c4",
                "action": {"command": ["bash", "-c", "echo hi"]}}}),
            json!({"type": "response_item", "payload": {"type": "local_shell_call", "call_id": "c5",
                "action": {"command": "single string"}}}),
            json!({"type": "response_item", "payload": {"type": "web_search_call", "action": {"query": "rust docs"}}}),
            json!({"type": "response_item", "payload": {"type": "web_search_call"}}),
            json!({"type": "response_item", "payload": {"type": "mcp_tool_call", "server": "ctx", "tool": "q",
                "arguments": "{\"q\":1}", "call_id": "c6"}}),
            json!({"type": "response_item", "payload": {"type": "mcp_call", "arguments": {"q": 2}, "call_id": "c7"}}),
            json!({"type": "response_item", "payload": {"type": "function_call", "name": "task", "arguments": "{}"}}),
            json!({"type": "response_item", "payload": {"type": "function_call", "name": "skill",
                "arguments": "{\"skill\":\"beta\"}", "call_id": "c8"}}),
            json!({"type": "response_item", "payload": {"type": "function_call", "name": "skill",
                "arguments": {"name": "gamma", "path": "/a/skills/gamma/SKILL.md"}, "call_id": "c9"}}),
            json!({"type": "response_item", "payload": {"type": "function_call", "name": "skill",
                "arguments": "not json", "call_id": "c10"}}),
            json!({"type": "response_item", "payload": {"type": "function_call", "name": "mcp__empty__tool",
                "call_id": "c11"}}),
            json!({"type": "response_item", "payload": {"type": "function_call_output", "call_id": "c1", "output": "file"}}),
            json!({"type": "response_item", "payload": {"type": "function_call_output", "call_id": "c1", "output": "dup"}}),
            json!({"type": "response_item", "payload": {"type": "custom_tool_call_output", "call_id": "missing", "output": "Error: bad"}}),
            json!({"type": "response_item", "payload": {"type": "function_call_output", "call_id": "c2", "output": ""}}),
            json!({"type": "event_msg"}),
            json!({"type": "event_msg", "payload": {"type": "token_count"}}),
            json!({"type": "event_msg", "payload": {"type": "token_count", "info": {"last_token_usage": {"input_tokens": 0}, "model_context_window": 1000}}}),
            json!({"type": "event_msg", "payload": {"type": "token_count", "info": {"last_token_usage": {"input_tokens": 500}}}}),
            json!({"type": "event_msg", "payload": {"type": "error", "message": "bad"}}),
            json!({"type": "event_msg", "payload": {"type": "stream_error", "error": {"message": "dropped"}}}),
            json!({"type": "event_msg", "payload": {"type": "error"}}),
            json!({"type": "event_msg", "payload": {"type": "turn_aborted"}}),
            json!({"type": "event_msg", "payload": {"type": "unknown"}}),
            json!({"type": "compacted"}),
            json!({"type": "compacted", "payload": {}}),
            json!({"type": "unknown"}),
        ],
    );
    let report = SessionAnalyzer::report(&lab.reference(
        AgentSource::Codex,
        file.strip_prefix(lab.dir.path()).unwrap().to_str().unwrap(),
    ));
    assert_eq!(
        standing_bytes(&report, SliceKind::System),
        "BASE RULES".len() as i64
    );
    let rules_note = report.notes.iter().any(|note| note.contains("subagent"));
    assert!(rules_note);
    assert_eq!(report.reference.model.as_deref(), Some("gpt-x"));
    assert_eq!(report.prompt_tokens, Some(500));
    assert_eq!(report.context_window, Some(1000));
    let labels: Vec<&str> = report
        .trajectory
        .iter()
        .map(|entry| entry.label.as_str())
        .collect();
    for needle in [
        "shell · bash -c echo hi",
        "shell · single string",
        "web_search · rust docs",
        "mcp · ctx/q",
        "mcp · mcp/tool",
    ] {
        assert!(labels.contains(&needle), "missing {needle} in {labels:?}");
    }
    assert!(report
        .trajectory
        .iter()
        .any(|entry| entry.kind == "subagent"));
    assert!(report
        .trajectory
        .iter()
        .any(|entry| entry.label == "request failed · bad"));
    assert!(report
        .trajectory
        .iter()
        .any(|entry| entry.label == "request failed · dropped"));
    assert!(report
        .trajectory
        .iter()
        .any(|entry| entry.label == "turn aborted"));
    let failed: Vec<&str> = report
        .trajectory
        .iter()
        .filter(|entry| entry.failed)
        .map(|entry| entry.label.as_str())
        .collect();
    assert!(failed.contains(&"request failed · bad"));
    assert!(failed.contains(&"turn aborted"));
    assert!(
        report
            .trajectory
            .iter()
            .filter(|entry| entry.kind == "compaction")
            .count()
            >= 1
    );
    assert!(report
        .skills
        .iter()
        .any(|skill| skill.name == "beta" && skill.read_count == 1));
    assert!(report
        .skills
        .iter()
        .any(|skill| skill.name == "gamma" && skill.path.is_some()));
    let mcp_names: Vec<&str> = report.mcp.iter().map(|row| row.name.as_str()).collect();
    assert!(mcp_names.contains(&"ctx"));
    assert!(mcp_names.contains(&"mcp"));
    assert!(mcp_names.contains(&"empty"));
    assert!(report
        .tools
        .iter()
        .any(|tool| tool.name == "custom" && tool.calls == 1));
    assert!(report.tools.iter().any(|tool| tool.name == "tool"));
    assert_eq!(report.turns.len(), 2);

    let missing = lab.path("codex/sessions/missing.jsonl");
    assert!(promptscope_core::analyzers::codex::CodexLog::text(&missing).is_none());
    assert_eq!(
        promptscope_core::analyzers::codex::CodexLog::prefix(&missing).as_deref(),
        Some("")
    );
}

#[test]
fn claude_compaction_sidechain_skills_and_mcp_parts() {
    let lab = Lab::new();
    let file = lab.write_lines(
        "claude/projects/-work-app/extra.jsonl",
        &[
            json!({"type": "summary", "summary": "Claude extra"}),
            json!({"type": "system", "subtype": "compact_boundary", "timestamp": "2026-10-20T10:00:00Z",
                   "compactMetadata": {"preTokens": 1000}}),
            json!({"type": "system", "subtype": "compact_boundary"}),
            json!({"type": "system", "subtype": "api_error", "error": "overloaded"}),
            json!({"type": "system", "subtype": "api_error", "message": "fallback message"}),
            json!({"type": "system", "subtype": "api_error"}),
            json!({"type": "system", "subtype": "hook_started"}),
            json!({"type": "system", "subtype": "other"}),
            json!({"type": "user", "isCompactSummary": true, "message": {"content": "summary body"}}),
            json!({"type": "user", "message": {"content": [
                {"type": "text", "text": "first line"},
                {"type": "text", "text": ""},
                {"type": "text", "text": "second line"},
                {"type": "unknown"}]}}),
            json!({"type": "user", "isMeta": true, "message": {"content": "meta note"}}),
            json!({"type": "user", "message": {"content": "<system-reminder>only</system-reminder>"}}),
            json!({"type": "user"}),
            json!({"type": "assistant", "timestamp": "2026-10-20T10:00:01Z", "message": {
                "model": "claude-x", "usage": {"input_tokens": 10, "cache_creation_input_tokens": 20, "cache_read_input_tokens": 30},
                "content": [
                    {"type": "text", "text": ""},
                    {"type": "text", "text": "reply"},
                    {"type": "thinking", "text": "thought via text"},
                    {"type": "thinking"},
                    {"type": "tool_use", "name": "Skill", "id": "s1",
                     "input": {"skill": "gamma", "path": "/a/skills/gamma/SKILL.md"}},
                    {"type": "tool_use", "name": "Skill", "id": "",
                     "input": {"name": "delta"}},
                    {"type": "tool_use", "name": "Skill", "input": "not object"},
                    {"type": "tool_use", "name": "mcp__server__tool", "id": "m1", "input": {"x": 1}},
                    {"type": "tool_use", "name": "mcp__only", "id": "m2"},
                    {"type": "tool_use", "name": "task", "id": "t1", "input": {"description": "sub"}},
                    {"type": "tool_use", "id": "t2"},
                    {"type": "unknown"}]}}),
            json!({"type": "user", "timestamp": "2026-10-20T10:00:02Z", "message": {"content": [
                {"type": "tool_result", "tool_use_id": "s1", "content": "skill body", "is_error": true},
                {"type": "tool_result", "tool_use_id": "missing", "content": ""}]}}),
            json!({"type": "assistant", "isSidechain": true, "message": {
                "usage": {"input_tokens": 5000}, "content": [{"type": "text", "text": "side reply"}]}}),
            json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "top usage"}]}, "usage": {"input_tokens": 7}}),
            json!({"type": "assistant"}),
            json!({"type": "other"}),
            json!("not json"),
        ],
    );
    let report = SessionAnalyzer::report(&lab.reference(
        AgentSource::ClaudeCode,
        file.strip_prefix(lab.dir.path()).unwrap().to_str().unwrap(),
    ));
    assert_eq!(
        report.prompt_tokens,
        Some(7),
        "the last main-chain assistant usage wins"
    );
    let labels: Vec<&str> = report
        .trajectory
        .iter()
        .map(|entry| entry.label.as_str())
        .collect();
    for needle in [
        "compaction · 1000 tokens",
        "compaction",
        "request failed · overloaded",
        "request failed · fallback message",
        "request failed · ",
        "hook · hook_started",
    ] {
        assert!(labels.contains(&needle), "missing {needle} in {labels:?}");
    }
    let failed: Vec<&str> = report
        .trajectory
        .iter()
        .filter(|entry| entry.failed)
        .map(|entry| entry.label.as_str())
        .collect();
    assert!(failed.contains(&"request failed · overloaded"));
    assert!(failed.contains(&"Skill · /a/skills/gamma/SKILL.md") || failed.contains(&"Skill"));
    assert!(report.notes.iter().any(|note| note.contains("sidechain")));
    assert!(report
        .notes
        .iter()
        .any(|note| note.contains("isCompactSummary")));
    let skill_names: Vec<&str> = report
        .skills
        .iter()
        .map(|skill| skill.name.as_str())
        .collect();
    assert!(skill_names.contains(&"gamma"), "{skill_names:?}");
    assert!(skill_names.contains(&"delta"));
    let tool_names: Vec<&str> = report.tools.iter().map(|tool| tool.name.as_str()).collect();
    assert!(tool_names.contains(&"mcp__server__tool"));
    assert!(tool_names.contains(&"task"));
    assert!(tool_names.contains(&"tool"));
    let mcp_names: Vec<&str> = report.mcp.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(mcp_names, ["server"]);
    assert!(
        report.turns[0].preview.contains("first line")
            && report.turns[0].preview.contains("second line")
    );
    assert!(report
        .trajectory
        .iter()
        .any(|entry| entry.kind == "subagent"));

    let missing = lab.path("claude/projects/p/missing.jsonl");
    let mut reference = lab.reference(AgentSource::ClaudeCode, "claude/projects/p/missing.jsonl");
    reference.locator = missing.to_string_lossy().into_owned();
    let empty = SessionAnalyzer::report(&reference);
    assert!(empty.notes[0].contains("Could not read the Claude Code transcript."));
}

#[test]
fn devin_steps_summary_rules_and_mcp_edges() {
    let lab = Lab::new();
    let file = lab.write_json(
        "devin/cli/transcripts/extra.json",
        &json!({
            "session_id": "dev-extra",
            "agent": {"name": "devin", "tool_definitions": [
                {"function": {"name": "read", "description": "Read"}},
                {"type": "other"}
            ]},
            "steps": [
                {"source": "system", "message": "You are continuing work on a task.", "timestamp": "2026-10-20T10:00:00Z"},
                {"source": "system", "message": "<rules>be brief</rules>"},
                {"source": "system", "message": "## Available MCP Servers no braces"},
                {"source": "system", "message": "## Available MCP Servers {bad json}"},
                {"source": "system", "message": "## Available MCP Servers {}{}"},
                {"source": "system", "message": "## Available MCP Servers {\"servers\":\"no\"}"},
                {"source": "system", "message": "## Available MCP Servers\n{\"servers\":[{\"name\":\"a\",\"description\":\"desc\"},{\"name\":\"\",\"description\":\"skip\"},{\"description\":\"no name\"}]}"},
                {"source": "system", "message": "plain system\nsecond line"},
                {"source": "user", "timestamp": "2026-10-20T10:01:00Z", "message": "do it"},
                {"source": "user", "message": ""},
                {"source": "agent", "timestamp": "2026-10-20T10:01:05Z", "message": "working",
                 "reasoning_content": "thinking", "metrics": {"prompt_tokens": 123},
                 "tool_calls": [
                     {"tool_call_id": "c1", "function_name": "mcp_call_tool", "arguments": {"server_name": "a", "tool_name": "t"}},
                     {"tool_call_id": "c2", "function_name": "run_subagent", "arguments": {"title": "sub"}},
                     {"tool_call_id": "c3", "function_name": "run_subagent", "arguments": {"task": "task title"}},
                     {"tool_call_id": "c4", "function_name": "skill", "arguments": {"name": "gamma"}},
                     {"tool_call_id": "c5", "function_name": "read", "arguments": {"path": "/a/skills/delta/SKILL.md"}},
                     {"tool_call_id": "c6", "function_name": "read", "arguments": "not object"},
                     {"function_name": "shell"}
                 ],
                 "observation": {"results": [
                     {"source_call_id": "c1", "content": "No output produced after 2.5 seconds"},
                     {"source_call_id": "c4", "content": "skill body"},
                     {"source_call_id": "c5", "content": "Error: bad"},
                     {"source_call_id": "", "content": "no id"}
                 ]}},
                {"source": "agent", "timestamp": "2026-10-20T10:01:06Z", "message": ""},
                {"source": "user", "message": "again"},
                {"source": "other", "message": "misc"}
            ]
        }),
    );
    let report = SessionAnalyzer::report(&lab.reference(
        AgentSource::Devin,
        file.strip_prefix(lab.dir.path()).unwrap().to_str().unwrap(),
    ));
    assert_eq!(report.prompt_tokens, Some(123));
    let labels: Vec<&str> = report
        .trajectory
        .iter()
        .map(|entry| entry.label.as_str())
        .collect();
    for needle in [
        "continued from a summary",
        "mcp · a/t",
        "subagent · sub",
        "subagent · task title",
        "read",
    ] {
        assert!(
            labels.iter().any(|label| label.contains(needle)),
            "missing {needle} in {labels:?}"
        );
    }
    let mcp_names: Vec<&str> = report.mcp.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(mcp_names, ["a"]);
    assert!(report
        .standing
        .iter()
        .any(|slice| slice.kind == promptscope_core::SliceKind::Other));
    assert!(report.skills.iter().any(|skill| skill.name == "gamma"));
    assert!(report.skills.iter().any(|skill| skill.name == "delta"));
    let waited = report
        .trajectory
        .iter()
        .find(|entry| entry.label == "mcp · a/t")
        .unwrap();
    assert_eq!(waited.duration_ms, Some(2500));
    assert!(report.tools.iter().any(|tool| tool.name == "tool"));
    assert!(report.reference.id.starts_with("devin:"));

    let missing = lab.reference(AgentSource::Devin, "devin/cli/transcripts/missing.json");
    let empty = SessionAnalyzer::report(&missing);
    assert!(empty.notes[0].contains("Could not read the Devin transcript"));
    let bad = lab.write("devin/cli/transcripts/bad.json", "not json");
    let mut bad_ref = lab.reference(AgentSource::Devin, "devin/cli/transcripts/bad.json");
    bad_ref.locator = bad.to_string_lossy().into_owned();
    assert!(SessionAnalyzer::report(&bad_ref).notes[0].contains("Could not read"));
}

#[test]
fn kiro_ide_branches_and_cli_sidecar_edges() {
    let lab = Lab::new();
    lab.write_lines(
        "ide-extra/messages.jsonl",
        &[
            json!("not an object"),
            json!({"type": "user", "content": "top level"}),
            json!({"type": "user", "content": 42}),
            json!({"timestamp": "2026-10-20T10:00:00Z", "payload": {"type": "user", "content": "second"}}),
            json!({"timestamp": "2026-10-20T10:00:02Z", "payload": {"type": "assistant", "operationType": "Reasoning", "content": "think"}}),
            json!({"timestamp": "2026-10-20T10:00:03Z", "payload": {"type": "assistant", "content": "reply"}}),
            json!({"payload": {"type": "assistant", "content": "no clock reply"}}),
            json!({"payload": {"type": "tool_call", "status": "denied", "args": {"path": "/a/skills/ide-skill/SKILL.md"}}}),
            json!({"payload": {"type": "tool_call", "toolCallId": "", "toolName": "read_file", "status": "approved", "args": "plain"}}),
            json!({"payload": {"type": "tool_result", "toolCallId": "missing", "content": ["a", {"b": "c"}]}}),
            json!({"payload": {"type": "pending_interaction"}}),
            json!({"payload": {"type": "pending_interaction", "toolCallId": "p1", "question": "Q?"}}),
            json!({"timestamp": "2026-10-20T10:00:04Z", "payload": {"type": "interaction_resolved", "toolCallId": "p1", "outcome": "cancelled"}}),
            json!({"payload": {"type": "sub_agent_start", "subAgentName": "explore", "prompt": "do"}}),
            json!({"payload": {"type": "sub_agent_start", "subSessionId": "s1", "subAgentName": "explore", "explanation": "exp"}}),
            json!({"timestamp": "2026-10-20T10:00:05Z", "payload": {"type": "sub_agent_complete", "subSessionId": "s1", "status": "failed"}}),
            json!({"payload": {"type": "sub_agent_complete", "subSessionId": "unknown", "status": "success"}}),
            json!({"payload": {"type": "ContextualHookInvoked"}}),
            json!({"payload": {"type": "ContextualHookInvoked"}}),
            json!({"payload": {"type": "turn_end"}}),
            json!({"payload": {"type": "steering_inclusion"}}),
            json!({"payload": {"type": "steering_inclusion", "documents": ["file:///tmp/nonexist.md", 3]}}),
            json!({"payload": {"type": "session_metadata", "key": "other", "value": {}}}),
            json!({"payload": {"type": "session_metadata", "key": "contextUsage", "value": {}}}),
            json!({"payload": {"type": "session_metadata", "key": "contextUsage", "value": {"usagePercentage": 33.3}}}),
            json!({"payload": {"type": "usage_summary", "promptTurnSummaries": [{"usage": 2.0, "usedTools": ["x"]}], "elapsedTime": 5000}}),
            json!({"payload": {"type": "unknown"}}),
        ],
    );
    let ide = SessionAnalyzer::report(&lab.reference(AgentSource::KiroIde, "ide-extra"));
    assert!(ide.notes.iter().any(|note| note.contains("2 hook runs")));
    assert!(ide.notes.iter().any(|note| note.contains("2.00 credits")));
    assert!((ide.context_percent.unwrap() - 33.3).abs() < 0.01);
    assert!(ide.skills.iter().any(|skill| skill.name == "ide-skill"));
    assert!(ide.tools.iter().any(|tool| tool.name == "tool"));
    assert!(ide.turns.iter().any(|turn| turn.preview == "second"));
    let failed: Vec<&str> = ide
        .trajectory
        .iter()
        .filter(|entry| entry.failed)
        .map(|entry| entry.label.as_str())
        .collect();
    assert!(failed.iter().any(|label| label.starts_with("tool")));
    assert!(failed.iter().any(|label| label.ends_with("cancelled")));
    assert!(failed
        .iter()
        .any(|label| label.starts_with("explore · exp")));
    assert!(ide
        .trajectory
        .iter()
        .any(|entry| entry.label.contains("2.00 credits")));
    assert!(ide.trajectory.iter().any(|entry| entry.kind == "reasoning"));

    let _sidecar = lab.write_json(
        "cli-extra.json",
        &json!({"session_state": {
            "agent_name": "kiro_default",
            "conversation_metadata": {
                "last_context_usage": {"percentage": 20.0, "model_id": "from-usage"},
                "user_turn_metadatas": [
                    {"message_ids": ["m1", "m2", "m3"], "end_timestamp": "2026-09-30T00:00:10Z",
                     "turn_duration": {"secs": 10, "nanos": 500_000_000},
                     "end_reason": "Aborted", "total_request_count": 1, "model": "auto",
                     "metering_usage": [{"value": 0.25}, {"value": 0.5}]},
                    {"end_timestamp": "2026-09-30T00:00:12Z"},
                    {"message_ids": ["m9"], "end_timestamp": "2026-09-30T00:00:20Z"}
                ]},
            "rts_model_state": {"model_info": {"model_id": "m", "context_window_tokens": 1000},
                                "context_usage_percentage": 30.0}
        }}),
    );
    lab.write_lines(
        "cli-extra.jsonl",
        &[
            json!("not object"),
            json!({"kind": "Prompt", "data": {"message_id": "m1", "content": "string prompt"}}),
            json!({"kind": "Prompt", "data": {"message_id": "m1", "content": [{"kind": "text", "data": "line "}, {"kind": "text", "data": "two"}, {"kind": "other", "data": "x"}]}}),
            json!({"kind": "AssistantMessage", "data": {"message_id": "m2", "content": "not array"}}),
            json!({"kind": "AssistantMessage", "data": {"message_id": "m2", "content": [
                {"kind": "text", "data": ""},
                {"kind": "text", "data": "hi"},
                {"kind": "text"},
                {"kind": "thinking", "data": {"text": "deep", "hidden": "x"}},
                {"kind": "thinking", "data": {}},
                {"kind": "toolUse"},
                {"kind": "toolUse", "data": {"toolUseId": "u1", "name": "read", "input": {"path": "/a/skills/cli-skill/SKILL.md"}}},
                {"kind": "toolUse", "data": {"name": "task", "input": {"description": "sub"}}},
                {"kind": "other"}]}}),
            json!({"kind": "ToolResults", "data": {"message_id": "m3",
                "content": [{"kind": "toolResult", "data": {"toolUseId": "u1", "status": "error"}}],
                "results": {"u1": {"result": {"Error": "bad"}}, "unknown": {"result": {"Success": {"stdout": "ok"}}}}}}),
            json!({"kind": "Unknown", "data": {}}),
            json!({"kind": "Prompt", "data": {"message_id": "m9", "content": [{"kind": "text", "data": "orphan turn"}]}}),
        ],
    );
    let cli_ref = lab.reference(AgentSource::KiroCli, "cli-extra.json");
    let cli = SessionAnalyzer::report(&cli_ref);
    assert_eq!(cli.context_window, Some(1000));
    assert!(cli
        .notes
        .iter()
        .any(|note| note.contains("Recorded context")));
    assert!(cli.notes.iter().any(|note| note.contains("spread across")));
    assert!(cli.skills.iter().any(|skill| skill.name == "cli-skill"));
    let cli_failed: Vec<&str> = cli
        .trajectory
        .iter()
        .filter(|entry| entry.failed)
        .map(|entry| entry.kind.as_str())
        .collect();
    assert!(cli_failed.contains(&"tool"));
    assert!(cli_failed.contains(&"notice"));
    assert!(cli.trajectory.iter().any(|entry| entry.kind == "subagent"));
    assert!(cli.trajectory.iter().any(|entry| entry.kind == "user"));
    assert!(cli
        .trajectory
        .iter()
        .any(|entry| entry.label.contains("0.75 credits")));
}

#[test]
fn dsh_attempts_jobs_todos_and_context_messages() {
    let lab = Lab::new();
    let row = |kind: &str, time: i64, data: Value| json!({"type": kind, "seq": time, "time": 1_792_000_000_000i64 + time, "data": data});
    let file = lab.write_lines(
        "dsh-extra/session.v4.jsonl",
        &[
            json!({"type": "session", "version": 4, "id": "dsh-extra", "cwd": "/work", "createdAt": 1_792_000_000_000i64}),
            row("turn/start", 0, json!({"turn": 1})),
            row("system/message", 1, json!({"message": {"role": "system", "content": [{"type": "text", "text": "system text"}]}})),
            row("user/message", 2, json!({"content": [{"type": "text", "text": "agent instructions"}], "source": {"kind": "agent-instructions"}})),
            row("user/message", 3, json!({"content": "The following skills are available:\n- `one`: first", "source": {"kind": "skill-catalog"}})),
            row("user/message", 4, json!({"content": "skill one", "source": {"kind": "skill-invocation"}})),
            row("user/message", 5, json!({"content": "runtime", "source": {"kind": "runtime-context"}})),
            row("user/message", 6, json!({"content": "time", "source": {"kind": "time-context"}})),
            row("user/message", 7, json!({"content": [{"type": "text", "text": "do it"}], "source": {"kind": "user"}})),
            row("assistant/attempt", 10, json!({"stream": [
                "not an object", {"chunk": "not object"},
                {"chunk": {"type": "delta"}},
                {"chunk": {"type": "finish"}},
                {"chunk": {"type": "finish", "reason": {"kind": "stop"}}},
                {"time": 1_792_000_000_011i64, "chunk": {"type": "finish", "reason": {"kind": "error", "failure": {"message": "boom"}}}}
            ]})),
            row("assistant/attempt", 12, json!({"stream": [{"chunk": {"type": "finish", "reason": {"kind": "error"}}}]})),
            row("assistant/message", 20, json!({"turn": 1, "step": 1,
                "message": {"role": "assistant", "interrupted": true, "content": [
                    {"type": "reasoning", "text": ""},
                    {"type": "text", "text": "partial reply"}]}})),
            row("llm/retry", 21, json!({"failure": {}})),
            row("job/registered", 30, json!({"startedAt": 1_792_000_000_030i64})),
            row("job/registered", 31, json!({"jobId": "j1", "label": "long job", "startedAt": 1_792_000_000_031i64})),
            row("job/settled", 32, json!({"jobId": "unknown", "status": "completed", "detail": "exit code: 2"})),
            row("job/settled", 33, json!({"jobId": "j1", "status": "killed", "detail": "exit code: 1"})),
            row("job/settled", 34, json!({"jobId": "j1"})),
            row("todo/write", 40, json!({"todos": [{"status": "completed"}, {"status": "pending"}]})),
            row("todo/write", 41, json!({})),
            row("model/selection", 42, json!({})),
            row("model/selection", 43, json!({"provider": "p", "model": "m"})),
            row("tool/call", 50, json!({"name": "task", "arguments": "{\"description\":\"x\"}"})),
            row("tool/call", 51, json!({"callId": "c1", "name": "bash", "arguments": "{\"command\":\"ls\"}"})),
            row("tool/result", 52, json!({"callId": "c1", "message": {"toolCallId": "c1", "content": [{"type": "text", "text": "out"}]}})),
            row("tool/result", 53, json!({"message": {"content": "orphan"}})),
            row("compaction/start", 60, json!({})),
            row("compaction/summary", 61, json!({"compactionId": "missing"})),
            row("compaction/end", 62, json!({"compactionId": "missing"})),
            row("unknown/kind", 70, json!({})),
            json!("not json"),
        ],
    );
    let report = SessionAnalyzer::report(&lab.reference(
        AgentSource::Dsh,
        file.strip_prefix(lab.dir.path()).unwrap().to_str().unwrap(),
    ));
    let labels: Vec<&str> = report
        .trajectory
        .iter()
        .map(|entry| entry.label.as_str())
        .collect();
    for needle in [
        "request failed · boom",
        "request failed · ",
        "todos 1/2 done",
        "todos 0/0 done",
        "model → ?/?",
        "model → p/m",
        "skill invoked · skill one",
    ] {
        assert!(labels.contains(&needle), "missing {needle} in {labels:?}");
    }
    assert!(labels.iter().any(|label| label.contains("long job")));
    assert!(labels.iter().any(|label| label.ends_with("· killed")));
    assert!(report
        .trajectory
        .iter()
        .any(|entry| entry.kind == "subagent"));
    assert!(report
        .trajectory
        .iter()
        .any(|entry| entry.label == "reply interrupted" && entry.failed));
    assert!(report
        .tools
        .iter()
        .any(|tool| tool.name == "bash" && tool.result_bytes > 0));
    assert!(report.tools.iter().any(|tool| tool.name == "tool"));
    assert!(report.skills.iter().any(|skill| skill.name == "one"));
    assert!(report
        .standing
        .iter()
        .any(|slice| slice.kind == promptscope_core::SliceKind::System));
    assert!(report
        .standing
        .iter()
        .any(|slice| slice.kind == promptscope_core::SliceKind::Rules));
}
