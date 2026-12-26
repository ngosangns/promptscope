mod support;

use promptscope_core::text::{mcp_servers, sections, skill_name, skills};
use promptscope_core::{AgentSource, LibraryScanner, SessionAnalyzer, SliceKind};
use serde_json::json;
use support::{kinds, standing_bytes, Lab};

#[test]
fn sections_ignore_inline_tags() {
    let text = "You are a test agent. See the <user_query> tag.\n\n<dangerous_actions>\nDo not delete.\n</dangerous_actions>\n\n<work_policy>\nFinish the task.\n</work_policy>\n";
    let found = sections(text);
    assert_eq!(
        found
            .iter()
            .map(|section| section.name.as_str())
            .collect::<Vec<_>>(),
        ["preamble", "dangerous_actions", "work_policy"]
    );
    let danger = found
        .iter()
        .find(|section| section.name == "dangerous_actions")
        .unwrap();
    assert!(danger.preview.contains("Do not delete"));
    assert!(danger.bytes > "Do not delete.".len() as i64);
    assert_eq!(
        found.iter().map(|section| section.bytes).sum::<i64>(),
        text.len() as i64
    );
}

#[test]
fn skill_and_mcp_catalogs() {
    let found = skills(
        "The following skills are available for use:\n\n\
         - alpha-skill: Reads the repo.\n  Use when: looking around.\n  Absolute path: /Users/me/.grok/skills/alpha-skill/SKILL.md\n\
         - beta: Second skill.\n  Absolute path: /Users/me/project/skills/beta/SKILL.md\n",
    );
    assert_eq!(
        found
            .iter()
            .map(|skill| skill.name.as_str())
            .collect::<Vec<_>>(),
        ["alpha-skill", "beta"]
    );
    assert_eq!(found[0].origin, "user");
    assert_eq!(found[1].origin, "project");
    assert!(found[0].catalog_bytes > 0);

    let servers = mcp_servers(
        "MCP servers connected:\n\
         - context7 (2 tools): Docs for libraries.\n\
         - cursor (3 tools): Editor tools.\n\n\
         MCP servers that failed to connect:\n\
         - browseros-neo (\"handshake failed\")\n\
         - cloudflare-api (auth required)\n",
    );
    assert_eq!(
        servers
            .iter()
            .map(|server| server.name.as_str())
            .collect::<Vec<_>>(),
        ["context7", "cursor", "browseros-neo", "cloudflare-api"]
    );
    assert_eq!(servers[0].status, "connected");
    assert_eq!(servers[0].tool_count, Some(2));
    assert_eq!(servers[2].status, "failed");
    assert_eq!(servers[3].status, "auth");
    assert!(servers[0].catalog_bytes > 0);
}

#[test]
fn grok_session_budget() {
    let lab = Lab::new();
    let skill = lab.write("skills/alpha-skill/SKILL.md", "full skill body");
    let guidance = "You are a test agent. See the <user_query> tag.\n\n<dangerous_actions>\nDo not delete.\n</dangerous_actions>\n";
    let session = "grok/sess";
    lab.write(&format!("{session}/system_prompt.txt"), guidance);
    lab.write_json(
        &format!("{session}/tool_definitions.json"),
        &json!([{"type": "function", "function": {"name": "read_file", "description": "Read a file", "parameters": {"type": "object"}}}]),
    );
    lab.write_lines(
        &format!("{session}/events.jsonl"),
        &[
            json!({"type": "mcp_server_connected", "server_name": "context7", "tool_count": 2, "tools": ["resolve-library-id", "query-docs"]}),
            json!({"type": "mcp_server_failed", "server_name": "cloudflare-api", "error_type": "auth_required"}),
        ],
    );
    let rules =
        "<user_info>\nOS Version: macos\n</user_info>\n<user_rules>\nBe brief.\n</user_rules>";
    let skill_reminder = format!(
        "<system-reminder>\nThe following skills are available for use:\n\n- alpha-skill: Reads the repo.\n  Absolute path: {}\n</system-reminder>",
        skill.display()
    );
    let mcp_reminder = "<system-reminder>\nMCP servers connected:\n- context7 (2 tools): Docs for libraries.\n\nMCP servers that failed to connect:\n- cloudflare-api (auth required)\n</system-reminder>";
    let arguments =
        serde_json::to_string(&json!({"target_file": skill.display().to_string()})).unwrap();
    lab.write_lines(
        &format!("{session}/chat_history.jsonl"),
        &[
            json!({"type": "system", "content": guidance}),
            json!({"type": "user", "content": rules}),
            json!({"type": "user", "content": skill_reminder, "synthetic_reason": "system_reminder"}),
            json!({"type": "user", "content": mcp_reminder, "synthetic_reason": "system_reminder"}),
            json!({"type": "user", "content": "<user_query>analyze session</user_query>"}),
            json!({"type": "assistant", "content": "reading", "tool_calls": [{"id": "c1", "name": "read_file", "arguments": arguments}]}),
            json!({"type": "tool_result", "tool_call_id": "c1", "content": "full skill body"}),
        ],
    );
    lab.write_json(
        &format!("{session}/summary.json"),
        &json!({
            "info": {"id": "sess", "cwd": "/Users/me/app"},
            "generated_title": "Analysis",
            "current_model_id": "grok-4.7",
            "created_at": "2026-10-17T10:00:00Z",
            "updated_at": "2026-10-17T10:05:00Z",
        }),
    );

    let report = SessionAnalyzer::report(&lab.reference(AgentSource::Grok, session));
    assert_eq!(
        report
            .sections
            .iter()
            .map(|section| section.name.as_str())
            .collect::<Vec<_>>(),
        ["preamble", "dangerous_actions"]
    );
    assert_eq!(report.skills.len(), 1);
    assert_eq!(report.skills[0].name, "alpha-skill");
    assert_eq!(report.skills[0].read_count, 1);
    assert_eq!(
        report.skills[0].disk_bytes,
        Some("full skill body".len() as i64)
    );
    let context7 = report
        .mcp
        .iter()
        .find(|server| server.name == "context7")
        .unwrap();
    assert_eq!(context7.status, "connected");
    assert_eq!(context7.tools, ["resolve-library-id", "query-docs"]);
    assert_eq!(
        report
            .mcp
            .iter()
            .find(|server| server.name == "cloudflare-api")
            .unwrap()
            .status,
        "auth"
    );
    assert_eq!(report.turns[0].preview, "analyze session");
    assert_eq!(
        report
            .tools
            .iter()
            .find(|tool| tool.name == "read_file")
            .unwrap()
            .calls,
        1
    );
    assert!(
        report
            .tools
            .iter()
            .find(|tool| tool.name == "read_file")
            .unwrap()
            .result_bytes
            > 0
    );
    for kind in [
        SliceKind::System,
        SliceKind::Skills,
        SliceKind::Mcp,
        SliceKind::Rules,
        SliceKind::ToolDefs,
    ] {
        assert!(
            report.standing.iter().any(|slice| slice.kind == kind),
            "missing {kind:?}"
        );
    }
    assert_eq!(
        standing_bytes(&report, SliceKind::System),
        guidance.len() as i64
    );
}

#[test]
fn grok_trajectory_from_updates_stream() {
    let lab = Lab::new();
    let session = "grok/sess";
    lab.write_lines(
        &format!("{session}/chat_history.jsonl"),
        &[
            json!({"type": "system", "content": "You are a test agent."}),
            json!({"type": "user", "content": "<user_query>hi</user_query>"}),
        ],
    );
    let base: i64 = 1_792_000_000_000;
    let row = |update: serde_json::Value, ms: i64| {
        json!({"timestamp": ms / 1000, "method": "session/update",
               "params": {"sessionId": "sess", "update": update, "_meta": {"agentTimestampMs": ms}}})
    };
    lab.write_lines(
        &format!("{session}/updates.jsonl"),
        &[
            row(json!({"sessionUpdate": "hook_execution", "event_name": "pre_tool_use"}), base),
            row(json!({"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "fix it"}, "_meta": {"promptIndex": 0}}), base + 100),
            row(json!({"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "thinking"}}), base + 1_000),
            row(json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "reading"}}), base + 2_000),
            row(json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "title": "read_file",
                        "rawInput": {"path": "a"}, "_meta": {"x.ai/tool": {"name": "read_file"}}}), base + 3_000),
            row(json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "completed",
                        "content": [{"type": "content", "content": {"type": "text", "text": "file body"}}]}), base + 3_500),
            row(json!({"sessionUpdate": "auto_compact_started", "tokens_used": 200}), base + 4_000),
            row(json!({"sessionUpdate": "auto_compact_completed", "tokens_before": 200, "tokens_after": 20,
                        "elapsed_ms": 900}), base + 4_900),
        ],
    );
    let trail = SessionAnalyzer::report(&lab.reference(AgentSource::Grok, session)).trajectory;
    assert_eq!(
        trail
            .iter()
            .map(|entry| entry.kind.as_str())
            .collect::<Vec<_>>(),
        ["user", "reasoning", "assistant", "tool", "compaction"]
    );
    assert_eq!(trail[0].turn, 1);
    assert_eq!(trail[0].at, Some(base + 100));
    assert_eq!(trail[3].label, "read_file · a");
    assert_eq!(trail[3].duration_ms, Some(500));
    assert!(trail[3].bytes > "file body".len() as i64);
    assert_eq!(trail[4].duration_ms, Some(900));
    assert_eq!(trail[4].label, "compaction 200 → 20 tokens");
}

#[test]
fn grok_trajectory_falls_back_to_chat_history() {
    let lab = Lab::new();
    let session = "grok/sess";
    lab.write_lines(
        &format!("{session}/chat_history.jsonl"),
        &[
            json!({"type": "system", "content": "You are a test agent."}),
            json!({"type": "user", "content": "<user_query>list files</user_query>"}),
            json!({"type": "assistant", "content": "listing", "tool_calls": [{"id": "c1", "name": "list_dir", "arguments": "{}"}]}),
            json!({"type": "tool_result", "tool_call_id": "c1", "content": "a b c"}),
        ],
    );
    let report = SessionAnalyzer::report(&lab.reference(AgentSource::Grok, session));
    assert_eq!(kinds(&report), ["user", "assistant", "tool"]);
    assert_eq!(report.trajectory[0].at, None);
    assert_eq!(report.trajectory[2].label, "list_dir");
    assert!(report.trajectory[2].bytes > "a b c".len() as i64 - 1);
}

#[test]
fn kiro_and_scanner() {
    let lab = Lab::new();
    lab.write_json(
        "grok/sessions/tmpgroup/subagent-1/summary.json",
        &json!({"info": {"id": "sub-1", "cwd": "/tmp/eval"}, "generated_title": "sub", "updated_at": "2026-10-17T10:00:00Z"}),
    );
    lab.write_json(
        "grok/sessions/work/real/summary.json",
        &json!({"info": {"id": "real-1", "cwd": "/Users/me/app"}, "generated_title": "Real work",
                "current_model_id": "grok-4.7", "updated_at": "2026-10-17T11:00:00Z"}),
    );
    let agents = lab.write("kiro/sessions/ws/sess_abc/AGENTS.md", "steer");
    let skill = lab.write("repo/skills/daily-report/SKILL.md", "daily");
    lab.write_json(
        "kiro/sessions/ws/sess_abc/session.json",
        &json!({"id": "sess_abc", "title": "Daily", "agentMode": "vibe", "modelId": "claude-sonnet-5.5",
                "workspacePaths": ["/Users/me/app"], "createdAt": "2026-10-07T20:15:14.328Z",
                "lastModifiedAt": "2026-10-08T01:56:58.182Z"}),
    );
    lab.write_lines(
        "kiro/sessions/ws/sess_abc/messages.jsonl",
        &[
            json!({"id": "s", "payload": {"type": "steering_inclusion", "documents": [format!("file://{}", agents.display())]}}),
            json!({"id": "u", "payload": {"type": "user", "content": "is there a daily report skill?"}}),
            json!({"id": "c", "payload": {"type": "tool_call", "toolCallId": "c1", "toolName": "read_file", "args": {"path": skill.display().to_string()}}}),
            json!({"id": "r", "payload": {"type": "tool_result", "toolCallId": "c1", "content": "daily"}}),
            json!({"id": "m", "payload": {"type": "session_metadata", "key": "contextUsage", "value": {"usagePercentage": 12.5}}}),
        ],
    );
    lab.write_json(
        "kiro/sessions/cli/cli-1.json",
        &json!({"session_id": "cli-1", "cwd": "/Users/me/app", "created_at": "2026-10-05T18:16:28Z",
                "updated_at": "2026-10-05T18:20:00Z", "title": "Remove MCP backend", "session_created_reason": "user",
                "session_state": {"agent_name": "kiro_default",
                    "conversation_metadata": {"last_context_usage": {"percentage": 26.5, "model_id": "auto"}},
                    "rts_model_state": {"model_info": {"model_id": "auto", "context_window_tokens": 200000}}}}),
    );
    lab.write_lines(
        "kiro/sessions/cli/cli-1.jsonl",
        &[
            json!({"version": "v1", "kind": "Prompt", "data": {"content": [{"kind": "text", "data": "Remove the MCP backend"}]}}),
            json!({"version": "v1", "kind": "AssistantMessage", "data": {"content": [
                {"kind": "text", "data": "I'll look."},
                {"kind": "toolUse", "data": {"toolUseId": "t1", "name": "shell", "input": {"command": "git status"}}}]}}),
            json!({"version": "v1", "kind": "ToolResults", "data": {"results": {"t1": {"tool": {"kind": "shell"}, "result": {"Success": {"stdout": "clean"}}}}}}),
        ],
    );
    lab.write("kiro/sessions/cli/empty.json", "");
    lab.write("kiro/sessions/cli/empty.jsonl", "");
    lab.write_json(
        "kiro/sessions/cli/cli-sub.json",
        &json!({"session_id": "cli-sub", "cwd": "/Users/me/app", "title": "child", "session_created_reason": "subagent", "updated_at": "2026-10-05T18:20:00Z"}),
    );
    lab.write_lines(
        "kiro/sessions/cli/cli-sub.jsonl",
        &[json!({"version": "v1", "kind": "Prompt", "data": {"content": [{"kind": "text", "data": "sub task"}]}})],
    );

    let scan = LibraryScanner::scan(&lab.roots());
    assert_eq!(scan.skipped_empty_cli, 1);
    let find = |id: &str| {
        scan.sessions
            .iter()
            .find(|session| session.session_id == id)
            .unwrap()
    };
    assert!(find("sub-1").is_subagent);
    assert!(find("sub-1").is_temporary);
    assert!(!find("real-1").is_noise());
    assert_eq!(find("real-1").model.as_deref(), Some("grok-4.7"));
    assert_eq!(find("sess_abc").source, AgentSource::KiroIde);
    assert!((find("cli-1").context_percent.unwrap() - 26.5).abs() < 0.01);
    assert!(find("cli-sub").is_subagent);

    let ide = SessionAnalyzer::report(find("sess_abc"));
    assert_eq!(ide.steering[0].bytes, "steer".len() as i64);
    assert_eq!(ide.skills[0].name, "daily-report");
    assert_eq!(ide.skills[0].read_count, 1);
    assert!((ide.context_percent.unwrap() - 12.5).abs() < 0.01);
    assert_eq!(ide.turns[0].preview, "is there a daily report skill?");
    assert_eq!(
        ide.tools
            .iter()
            .find(|tool| tool.name == "read_file")
            .unwrap()
            .result_bytes,
        "daily".len() as i64
    );

    let cli = SessionAnalyzer::report(find("cli-1"));
    assert_eq!(cli.context_window, Some(200000));
    assert_eq!(
        cli.tools
            .iter()
            .find(|tool| tool.name == "shell")
            .unwrap()
            .calls,
        1
    );
    assert!(
        cli.tools
            .iter()
            .find(|tool| tool.name == "shell")
            .unwrap()
            .result_bytes
            > 0
    );
    assert_eq!(cli.turns[0].preview, "Remove the MCP backend");
    assert!(cli.notes.iter().any(|note| note.contains("200000")));
}

#[test]
fn pi_omp_and_devin() {
    let lab = Lab::new();
    let skill = lab.write("pi/agent/skills/alpha-skill/SKILL.md", "skill body");
    let pi = "pi/agent/sessions/--proj--/sess.jsonl";
    lab.write_lines(
        pi,
        &[
            json!({"type": "session", "id": "pi-1", "timestamp": "2026-10-04T07:19:44Z", "cwd": "/Users/me/app"}),
            json!({"type": "model_change", "modelId": "swe-2"}),
            json!({"type": "message", "message": {
                "role": "system", "content": "", "sections": {
                    "preamble": "You are pi.",
                    "tools": "<tools>\n- read: Read\n</tools>",
                    "rules": "<rules>\nBe brief.\n</rules>",
                    "skills": format!("<skills>\n<skill>\n<name>alpha-skill</name>\n<description>Reads things.</description>\n<location>{}</location>\n</skill>\n</skills>", skill.display()),
                    "mcp_servers": "<mcp_servers>\n- mcp__browseros_neo (codemode): Browser for agents.\n</mcp_servers>",
                    "cwd": "<cwd>\n/Users/me/app\n</cwd>"
                },
                "toolsAdded": [{"name": "read", "description": "Read a file"}]}}),
            json!({"type": "message", "message": {"role": "user", "content": [{"type": "text", "text": "read skill"}]}}),
            json!({"type": "message", "message": {
                "role": "assistant",
                "content": [{"type": "toolCall", "name": "read", "arguments": {"path": skill.display().to_string()}}],
                "usage": {"input": 100, "cacheRead": 50, "output": 10, "totalTokens": 160}}}),
        ],
    );
    let omp = "omp/agent/sessions/-proj/main.jsonl";
    lab.write_lines(
        omp,
        &[
            json!({"type": "title", "title": "Fix daemon", "updatedAt": "2026-10-08T08:40:00Z"}),
            json!({"type": "session", "id": "omp-1", "timestamp": "2026-10-08T08:36:39Z", "cwd": "/Users/me/app"}),
            json!({"type": "model_change", "model": "kiro/claude"}),
            json!({"type": "message", "message": {"role": "user", "content": [{"type": "text", "text": "fix daemon"}]}}),
            json!({"type": "message", "message": {
                "role": "assistant",
                "content": [{"type": "toolCall", "name": "read", "arguments": {"path": skill.display().to_string()}}],
                "usage": {"input": 20000, "cacheRead": 0, "output": 10, "totalTokens": 20010, "contextPercent": 10.0},
                "contextSnapshot": {"promptTokens": 20000, "nonMessageTokens": 1500}}}),
        ],
    );
    lab.write_lines(
        "omp/agent/sessions/-proj/main/child.jsonl",
        &[
            json!({"type": "session", "id": "omp-child", "timestamp": "2026-10-08T08:41:00Z", "cwd": "/Users/me/app"}),
            json!({"type": "message", "message": {"role": "user", "content": [{"type": "text", "text": "sub task"}]}}),
        ],
    );
    lab.write_json(
        "devin/cli/transcripts/calm-session.json",
        &json!({
            "schema_version": "ATIF-v1.7", "session_id": "calm-session",
            "agent": {"name": "devin", "model_name": "SWE-2 High",
                "tool_definitions": [{"type": "function", "function": {"name": "skill", "description": "Invoke a skill"}}]},
            "steps": [
                {"step_id": 1, "source": "system", "timestamp": "2026-10-15T16:24:38Z",
                 "message": "You are Devin, an interactive command line agent.",
                 "extra": {"telemetry": {"source": "sysprompt", "operation": "normal"}}},
                {"step_id": 2, "source": "system", "timestamp": "2026-10-15T16:24:39Z",
                 "message": "## Available MCP Servers\n{\"servers\":[{\"name\":\"context7\",\"description\":\"Docs for libraries.\"}]}"},
                {"step_id": 3, "source": "system", "timestamp": "2026-10-15T16:24:40Z",
                 "message": "<available_skills>\n- **alpha-skill**: Reads the repo.\n- **daily-report**: Writes the report.\n</available_skills>"},
                {"step_id": 4, "source": "user", "timestamp": "2026-10-15T16:25:00Z", "message": "use skill alpha"},
                {"step_id": 5, "source": "agent", "timestamp": "2026-10-15T16:25:10Z", "message": "Opening skill.",
                 "metrics": {"prompt_tokens": 4321, "completion_tokens": 20},
                 "tool_calls": [{"tool_call_id": "c1", "function_name": "skill", "arguments": {"name": "alpha-skill"}}],
                 "observation": {"results": [{"source_call_id": "c1", "content": "skill body"}]}},
            ],
        }),
    );

    let scan = LibraryScanner::scan(&lab.roots());
    let find = |id: &str| {
        scan.sessions
            .iter()
            .find(|session| session.session_id == id)
            .unwrap()
    };
    assert_eq!(find("pi-1").source, AgentSource::Pi);
    assert_eq!(find("pi-1").cwd, "/Users/me/app");
    assert_eq!(find("pi-1").title, "read skill");
    assert_eq!(find("omp-1").title, "Fix daemon");
    assert_eq!(find("omp-1").model.as_deref(), Some("kiro/claude"));
    assert!(find("omp-child").is_subagent);
    assert_eq!(find("calm-session").source, AgentSource::Devin);
    assert_eq!(find("calm-session").model.as_deref(), Some("SWE-2 High"));
    assert_eq!(find("calm-session").title, "use skill alpha");

    let pi_report = SessionAnalyzer::report(find("pi-1"));
    assert_eq!(pi_report.skills[0].name, "alpha-skill");
    assert_eq!(pi_report.skills[0].origin, "project");
    assert_eq!(pi_report.skills[0].read_count, 1);
    assert_eq!(
        pi_report.skills[0].disk_bytes,
        Some("skill body".len() as i64)
    );
    assert_eq!(pi_report.mcp[0].name, "browseros_neo");
    assert_eq!(pi_report.mcp[0].status, "codemode");
    assert!(standing_bytes(&pi_report, SliceKind::System) > 0);
    assert!(standing_bytes(&pi_report, SliceKind::Skills) > 0);
    assert_eq!(pi_report.prompt_tokens, Some(150));
    assert_eq!(
        pi_report
            .tools
            .iter()
            .find(|tool| tool.name == "read")
            .unwrap()
            .calls,
        1
    );
    assert_eq!(pi_report.turns[0].preview, "read skill");
    let digest = SessionAnalyzer::digest(find("pi-1"));
    assert_eq!(digest.prompt_tokens, Some(150));
    assert!(digest.standing_bytes() > 0);

    let omp_report = SessionAnalyzer::report(find("omp-1"));
    assert_eq!(omp_report.standing_bytes(), 0);
    assert_eq!(omp_report.skills[0].name, "alpha-skill");
    assert_eq!(omp_report.skills[0].read_count, 1);
    assert_eq!(omp_report.prompt_tokens, Some(20000));
    assert!((omp_report.context_percent.unwrap() - 10.0).abs() < 0.01);
    assert_eq!(omp_report.context_window, Some(200000));
    assert!(omp_report.sections.is_empty());
    assert!(omp_report
        .notes
        .iter()
        .any(|note| note.contains("does not store")));

    let devin = SessionAnalyzer::report(find("calm-session"));
    assert_eq!(
        devin
            .skills
            .iter()
            .map(|skill| skill.name.as_str())
            .collect::<Vec<_>>(),
        ["alpha-skill", "daily-report"]
    );
    assert_eq!(devin.skills[0].read_count, 1);
    assert_eq!(devin.mcp[0].name, "context7");
    assert!(devin.mcp[0].catalog_bytes > 0);
    assert_eq!(devin.prompt_tokens, Some(4321));
    assert!(standing_bytes(&devin, SliceKind::System) > 0);
    assert!(standing_bytes(&devin, SliceKind::ToolDefs) > 0);
    assert_eq!(
        devin
            .tools
            .iter()
            .find(|tool| tool.name == "skill")
            .unwrap()
            .calls,
        1
    );
    assert_eq!(
        devin
            .tools
            .iter()
            .find(|tool| tool.name == "skill")
            .unwrap()
            .result_bytes,
        "skill body".len() as i64
    );
    assert_eq!(devin.turns[0].preview, "use skill alpha");
}

#[test]
fn omp_normal_exit_is_a_notice_not_an_error() {
    use promptscope_core::{LiveSession, LiveState};

    let lab = Lab::new();
    let clean = "omp/agent/sessions/-proj/clean.jsonl";
    lab.write_lines(
        clean,
        &[
            json!({"type": "session", "id": "omp-clean", "timestamp": "2026-10-27T17:00:00Z", "cwd": "/Users/me/app"}),
            json!({"type": "message", "message": {"role": "user", "content": [{"type": "text", "text": "do it"}]}}),
            json!({"type": "message", "message": {"role": "assistant", "content": [{"type": "text", "text": "done"}]}}),
            json!({"type": "custom", "customType": "session_exit",
                   "data": {"reason": "dispose", "kind": "normal", "recordedAt": "2026-10-27T17:00:30Z"}}),
        ],
    );
    let crashed = "omp/agent/sessions/-proj/crashed.jsonl";
    lab.write_lines(
        crashed,
        &[
            json!({"type": "session", "id": "omp-crashed", "timestamp": "2026-10-27T17:00:00Z", "cwd": "/Users/me/app"}),
            json!({"type": "message", "message": {"role": "user", "content": [{"type": "text", "text": "do it"}]}}),
            json!({"type": "custom", "customType": "session_exit",
                   "data": {"reason": "sigterm", "kind": "signal", "recordedAt": "2026-10-27T17:00:30Z"}}),
        ],
    );

    let scan = LibraryScanner::scan(&lab.roots());
    let find = |id: &str| {
        scan.sessions
            .iter()
            .find(|session| session.session_id == id)
            .unwrap()
    };

    let clean_report = SessionAnalyzer::report(find("omp-clean"));
    let clean_tail = clean_report.trajectory.last().unwrap();
    assert_eq!(clean_tail.kind, "notice");
    assert!(!clean_tail.failed);
    // A finished session is not red in the tray: it ages to idle, never error.
    let now = clean_tail.at.unwrap();
    assert_ne!(
        LiveSession::from_report(&clean_report, now).state,
        LiveState::Error
    );

    let crashed_report = SessionAnalyzer::report(find("omp-crashed"));
    let crashed_tail = crashed_report.trajectory.last().unwrap();
    assert_eq!(crashed_tail.kind, "error");
    assert!(crashed_tail.failed);
    let now = crashed_tail.at.unwrap();
    assert_eq!(
        LiveSession::from_report(&crashed_report, now).state,
        LiveState::Error
    );
}

#[test]
fn dsh_report_and_trajectory() {
    let lab = Lab::new();
    let file = lab.write_lines(
        "dsh/sessions/--Users-me-app--/session-dsh-1/session.v4.jsonl",
        &[
            json!({"type": "session", "version": 4, "id": "session-dsh-1", "createdAt": 1_792_474_601_407.0,
                   "cwd": "/Users/me/app", "delegationDepth": 0, "agentPreset": "standard"}),
            json!({"type": "turn/start", "time": 1_792_477_539_414.0, "data": {"turn": 1}}),
            json!({"type": "system/message", "data": {"message": {"role": "system", "content": [{"type": "text", "text": "You are an AI agent powered by DeepSeek Harness."}]}}}),
            json!({"type": "user/message", "time": 1_792_477_539_468.0, "data": {
                "content": [{"type": "text", "text": "measure this session"}], "source": {"kind": "user"}, "role": "user"}}),
            json!({"type": "user/message", "data": {
                "content": [{"type": "text", "text": "Follow AGENTS.md."}],
                "source": {"kind": "agent-instructions", "form": "instructions"}, "role": "user"}}),
            json!({"type": "user/message", "data": {
                "content": [{"type": "text", "text": "<available_skills>\n- `alpha-skill`: Reads the repo.\n- `daily-report`: Writes the report.\n</available_skills>"}],
                "source": {"kind": "skill-catalog", "form": "catalog"}, "role": "user"}}),
            json!({"type": "user/message", "data": {
                "content": [{"type": "text", "text": "Current working directory: /Users/me/app"}],
                "source": {"kind": "runtime-context", "form": "snapshot"}, "role": "user"}}),
            json!({"type": "request/header", "data": {"header": {
                "config": {"provider": "grok", "model": "grok-4.7"},
                "tools": [{"name": "bash", "description": "Run a command"},
                          {"name": "mcp__context7__resolve", "description": "Resolve a library"},
                          {"name": "mcp__context7__query", "description": "Query docs"}]}, "reason": "initial"}}),
            json!({"type": "request/context", "data": {"provider": "grok", "model": "grok-4.7", "contextWindow": 500000}}),
            json!({"type": "tool/call", "time": 1_792_477_540_000.0, "data": {"callId": "c1", "name": "bash", "arguments": "{\"command\":\"ls\"}"}}),
            json!({"type": "tool/result", "time": 1_792_477_541_000.0, "data": {"message": {"toolCallId": "c1", "content": [{"type": "text", "text": "Cargo.toml"}], "isError": false}}}),
            json!({"type": "assistant/message", "time": 1_792_477_542_037.0, "data": {
                "message": {"content": [{"type": "reasoning", "text": "measuring"}, {"type": "text", "text": "xong"}]},
                "usage": {"inputTokens": 21206, "outputTokens": 68}}}),
            json!({"type": "compaction/prune", "data": {"shadowedTokenCount": 120}}),
            json!({"type": "turn/end", "data": {"turn": 1}}),
        ],
    );
    lab.write_lines(
        "dsh/sessions/--Users-me-app--/session-dsh-child/session.v4.jsonl",
        &[
            json!({"type": "session", "version": 4, "id": "session-dsh-child", "createdAt": 1_792_474_701_407.0,
                   "cwd": "/tmp/job", "delegationDepth": 1, "agentPreset": "standard"}),
            json!({"type": "turn/start", "data": {"turn": 1}}),
            json!({"type": "user/message", "data": {"content": [{"type": "text", "text": "child task"}], "source": {"kind": "user"}, "role": "user"}}),
        ],
    );
    lab.write_lines(
        "dsh/sessions/--Users-me-app--/session-dsh-old/session.v3.jsonl",
        &[
            json!({"type": "session", "version": 3, "id": "session-dsh-old", "cwd": "/Users/me/app"}),
            json!({"type": "turn/start", "data": {"turn": 1}}),
        ],
    );

    let scan = LibraryScanner::scan(&lab.roots());
    let find = |id: &str| {
        scan.sessions
            .iter()
            .find(|session| session.session_id == id)
            .unwrap()
    };
    assert_eq!(find("session-dsh-1").source, AgentSource::Dsh);
    assert_eq!(find("session-dsh-1").cwd, "/Users/me/app");
    assert_eq!(find("session-dsh-1").model.as_deref(), Some("grok-4.7"));
    assert_eq!(find("session-dsh-1").title, "measure this session");
    assert!(!find("session-dsh-1").is_subagent);
    assert!(find("session-dsh-child").is_subagent);
    assert!(find("session-dsh-child").is_temporary);
    assert!(scan
        .sessions
        .iter()
        .all(|session| session.session_id != "session-dsh-old"));

    let report = SessionAnalyzer::report(&lab.reference(
        AgentSource::Dsh,
        file.strip_prefix(lab.dir.path()).unwrap().to_str().unwrap(),
    ));
    assert_eq!(
        report
            .skills
            .iter()
            .map(|skill| skill.name.as_str())
            .collect::<Vec<_>>(),
        ["alpha-skill", "daily-report"]
    );
    assert_eq!(report.skills[0].read_count, 0);
    assert_eq!(report.skills[0].disk_bytes, None);
    assert_eq!(report.mcp[0].name, "context7");
    assert_eq!(report.mcp[0].tools, ["query", "resolve"]);
    assert_eq!(report.prompt_tokens, Some(21206));
    assert_eq!(report.context_window, Some(500000));
    assert!(standing_bytes(&report, SliceKind::System) > 0);
    assert!(standing_bytes(&report, SliceKind::Rules) > 0);
    assert!(standing_bytes(&report, SliceKind::Skills) > 0);
    assert!(standing_bytes(&report, SliceKind::ToolDefs) > 0);
    assert_eq!(
        report
            .tools
            .iter()
            .find(|tool| tool.name == "bash")
            .unwrap()
            .calls,
        1
    );
    assert_eq!(
        report
            .tools
            .iter()
            .find(|tool| tool.name == "bash")
            .unwrap()
            .result_bytes,
        "Cargo.toml".len() as i64
    );
    assert_eq!(report.turns[0].preview, "measure this session");
    assert_eq!(kinds(&report), ["user", "tool", "reasoning", "assistant"]);
    assert_eq!(
        report
            .trajectory
            .iter()
            .find(|entry| entry.kind == "tool")
            .unwrap()
            .label,
        "bash · ls"
    );
    assert!(report.trajectory[0].at.is_some());
    assert_eq!(
        report
            .trajectory
            .iter()
            .find(|entry| entry.kind == "tool")
            .unwrap()
            .duration_ms,
        Some(1000)
    );
    assert_eq!(
        report
            .transcript
            .iter()
            .find(|slice| slice.kind == SliceKind::Reasoning)
            .unwrap()
            .bytes,
        "measuring".len() as i64
    );
    assert!(report.notes.iter().any(|note| note.contains("120")));
    assert_eq!(
        SessionAnalyzer::digest(find("session-dsh-1")).prompt_tokens,
        Some(21206)
    );
}

#[test]
fn grok_trajectory_marks_failures_retries_and_labels() {
    let lab = Lab::new();
    let session = "grok/sess";
    lab.write_lines(
        &format!("{session}/chat_history.jsonl"),
        &[json!({"type": "system", "content": "x"})],
    );
    let base: i64 = 1_792_000_000_000;
    let row = |update: serde_json::Value, ms: i64, total: Option<i64>| {
        let mut meta = json!({"agentTimestampMs": ms});
        if let Some(total) = total {
            meta["totalTokens"] = json!(total);
        }
        json!({"method": "session/update", "params": {"update": update, "_meta": meta}})
    };
    lab.write_lines(
        &format!("{session}/updates.jsonl"),
        &[
            row(json!({"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "go"}, "_meta": {"promptIndex": 0}}), base, None),
            row(json!({"sessionUpdate": "tool_call", "toolCallId": "a", "title": "read_file", "rawInput": {},
                        "_meta": {"x.ai/tool": {"name": "read_file", "input": {"target_file": "/a/b.md"}}}}), base + 1_000, Some(777)),
            row(json!({"sessionUpdate": "tool_call_update", "toolCallId": "a", "status": "failed",
                        "content": [{"type": "content", "content": {"type": "text", "text": "Error: missing"}}]}), base + 1_400, None),
            row(json!({"sessionUpdate": "retry_state", "type": "retrying", "attempt": 1, "max_retries": 15, "reason": "transport"}), base + 2_000, None),
            row(json!({"sessionUpdate": "turn_completed", "stop_reason": "cancelled", "elapsed_ms": 3_000}), base + 3_000, None),
        ],
    );
    let trail = SessionAnalyzer::report(&lab.reference(AgentSource::Grok, session)).trajectory;
    assert_eq!(
        trail
            .iter()
            .map(|entry| entry.kind.as_str())
            .collect::<Vec<_>>(),
        ["user", "tool", "retry", "error"]
    );
    assert_eq!(trail[0].duration_ms, Some(3_000));
    assert_eq!(trail[1].label, "read_file · /a/b.md");
    assert!(trail[1].failed);
    assert_eq!(trail[1].duration_ms, Some(400));
    assert_eq!(trail[1].tokens, Some(777));
    assert!(trail[2].failed);
    assert_eq!(trail[3].label, "turn cancelled");
}

#[test]
fn pi_trajectory_reads_numeric_clocks_and_errors() {
    let lab = Lab::new();
    let base: i64 = 1_792_000_000_000;
    let file = lab.write_lines(
        "pi.jsonl",
        &[
            json!({"type": "session", "version": 3, "id": "s", "timestamp": "2026-10-14T17:46:39.000Z", "cwd": "/x"}),
            json!({"type": "model_change", "id": "m", "timestamp": "2026-10-14T17:46:39.100Z", "provider": "xai", "modelId": "grok"}),
            json!({"type": "message", "id": "u", "timestamp": "2026-10-14T17:46:40.000Z",
                   "message": {"role": "user", "content": [{"type": "text", "text": "do it"}], "timestamp": base}}),
            json!({"type": "message", "id": "a", "timestamp": "2026-10-14T17:46:42.600Z", "message": {
                "role": "assistant", "timestamp": base + 100, "duration": 2_500.0,
                "usage": {"input": 1000, "cacheRead": 500, "output": 5},
                "content": [{"type": "thinking", "thinking": "hm"},
                            {"type": "toolCall", "id": "c1", "name": "bash", "arguments": {"command": "ls"}, "intent": "List files"}]}}),
            json!({"type": "message", "id": "r", "timestamp": "2026-10-14T17:46:44.100Z", "message": {
                "role": "toolResult", "toolCallId": "c1", "toolName": "bash", "isError": true,
                "content": [{"type": "text", "text": "boom"}], "timestamp": base + 4_100}}),
            json!({"type": "message", "id": "e", "timestamp": "2026-10-14T17:46:45.000Z", "message": {
                "role": "assistant", "timestamp": base + 5_000, "stopReason": "error",
                "errorMessage": "rate limit", "content": []}}),
            json!({"type": "compaction", "id": "k", "timestamp": "2026-10-14T17:46:46.000Z",
                   "tokensBefore": 200000, "tokensAfter": 40000, "method": "snapcompact", "summary": "sum"}),
        ],
    );
    let trail = SessionAnalyzer::report(&lab.reference(
        AgentSource::Pi,
        file.strip_prefix(lab.dir.path()).unwrap().to_str().unwrap(),
    ))
    .trajectory;
    assert_eq!(
        trail
            .iter()
            .map(|entry| entry.kind.as_str())
            .collect::<Vec<_>>(),
        ["notice", "user", "reasoning", "tool", "error", "compaction"]
    );
    assert_eq!(trail[1].at, Some(base));
    assert_eq!(trail[2].duration_ms, Some(2_500));
    assert_eq!(trail[2].tokens, Some(1_500));
    assert_eq!(trail[3].label, "bash · List files");
    assert!(trail[3].failed);
    assert_eq!(trail[3].duration_ms, Some(1_500));
    assert!(trail[4].failed);
    assert_eq!(trail[5].label, "snapcompact 200000 → 40000 tokens");
}

#[test]
fn devin_trajectory_latency_failures_and_mcp_labels() {
    let lab = Lab::new();
    let file = lab.write_json(
        "devin.json",
        &json!({
            "agent": {"name": "devin"},
            "steps": [
                {"step_id": 1, "timestamp": "2026-10-20T10:00:00.000Z", "source": "user", "message": "check it"},
                {"step_id": 2, "timestamp": "2026-10-20T10:00:04.000Z", "source": "agent", "message": "looking",
                 "reasoning_content": "think", "metrics": {"prompt_tokens": 900, "completion_tokens": 10},
                 "tool_calls": [
                    {"tool_call_id": "t1", "function_name": "exec", "arguments": {"command": "false"}},
                    {"tool_call_id": "t2", "function_name": "mcp_call_tool",
                     "arguments": {"server_name": "figma", "tool_name": "get_file"}}],
                 "observation": {"results": [
                    {"source_call_id": "t1", "content": "Output from command in shell x:\n\nExit code: 1"},
                    {"source_call_id": "t2", "content": "ok"}]}},
            ],
        }),
    );
    let trail = SessionAnalyzer::report(&lab.reference(
        AgentSource::Devin,
        file.strip_prefix(lab.dir.path()).unwrap().to_str().unwrap(),
    ))
    .trajectory;
    assert_eq!(
        trail
            .iter()
            .map(|entry| entry.kind.as_str())
            .collect::<Vec<_>>(),
        ["user", "reasoning", "assistant", "tool", "tool"]
    );
    assert_eq!(trail[1].duration_ms, Some(4_000));
    assert_eq!(trail[1].tokens, Some(900));
    assert_eq!(trail[2].duration_ms, None);
    assert_eq!(trail[3].label, "exec · false");
    assert!(trail[3].failed);
    assert_eq!(trail[4].label, "mcp · figma/get_file");
    assert!(!trail[4].failed);
}

#[test]
fn kiro_ide_trajectory_covers_approvals_subagents_and_credits() {
    let lab = Lab::new();
    let rows = [
        ("00.000", json!({"type": "user", "content": "hello"})),
        (
            "01.000",
            json!({"type": "tool_call", "toolCallId": "t1", "toolName": "read_file", "args": {"path": "/a"}, "status": "approved"}),
        ),
        (
            "01.000",
            json!({"type": "tool_result", "toolCallId": "t1", "content": "body", "success": true}),
        ),
        (
            "02.000",
            json!({"type": "pending_interaction", "toolCallId": "t2", "question": "Load skill: x"}),
        ),
        (
            "05.000",
            json!({"type": "interaction_resolved", "toolCallId": "t2", "outcome": "selected", "selectedOption": "accept"}),
        ),
        (
            "06.000",
            json!({"type": "sub_agent_start", "subSessionId": "s1", "subAgentName": "explore", "prompt": "find"}),
        ),
        (
            "09.000",
            json!({"type": "sub_agent_complete", "subSessionId": "s1", "response": "found", "status": "success"}),
        ),
        (
            "10.000",
            json!({"type": "tool_call", "toolCallId": "t3", "toolName": "execute_bash", "args": {"command": "x"}, "status": "approved"}),
        ),
        (
            "10.500",
            json!({"type": "tool_result", "toolCallId": "t3", "content": "nope", "success": false}),
        ),
        (
            "11.000",
            json!({"type": "usage_summary", "promptTurnSummaries": [{"usage": 1.5, "usedTools": ["read_file"]}],
                          "elapsedTime": 11_000, "status": "success"}),
        ),
        ("11.000", json!({"type": "turn_end", "stopReason": "error"})),
    ];
    let values: Vec<serde_json::Value> = rows
        .iter()
        .map(|(time, payload)| json!({"id": "id", "timestamp": format!("2026-10-20T10:00:{time}Z"), "payload": payload}))
        .collect();
    lab.write_lines("ide/messages.jsonl", &values);
    let trail = SessionAnalyzer::report(&lab.reference(AgentSource::KiroIde, "ide")).trajectory;
    assert_eq!(
        trail
            .iter()
            .map(|entry| entry.kind.as_str())
            .collect::<Vec<_>>(),
        ["user", "tool", "approval", "subagent", "tool", "notice", "error"]
    );
    assert_eq!(trail[1].duration_ms, None);
    assert_eq!(trail[2].duration_ms, Some(3_000));
    assert!(trail[2].label.ends_with("accept"));
    assert_eq!(trail[3].duration_ms, Some(3_000));
    assert_eq!(trail[4].duration_ms, Some(500));
    assert!(trail[4].failed);
    assert!(trail[5].label.contains("1.50 credits"));
    assert!(trail[6].failed);
}

#[test]
fn kiro_cli_trajectory_uses_sidecar_turn_clock() {
    let lab = Lab::new();
    lab.write_lines(
        "cli.jsonl",
        &[
            json!({"version": "v1", "kind": "Prompt", "data": {"message_id": "m1", "content": [{"kind": "text", "data": "start"}],
                   "meta": {"timestamp": 1_790_726_400}}}),
            json!({"version": "v1", "kind": "AssistantMessage", "data": {"message_id": "m2", "content": [
                {"kind": "text", "data": "ok"},
                {"kind": "toolUse", "data": {"toolUseId": "u1", "name": "shell", "input": {"command": "ls"}}}]}}),
            json!({"version": "v1", "kind": "ToolResults", "data": {"message_id": "m3",
                "content": [{"kind": "toolResult", "data": {"toolUseId": "u1", "status": "error", "content": []}}],
                "results": {"u1": {"result": {"Error": "bad"}}}}}),
        ],
    );
    let sidecar = lab.write_json(
        "cli.json",
        &json!({"session_state": {"conversation_metadata": {"user_turn_metadatas": [{
            "message_ids": ["m1", "m2", "m3"], "end_timestamp": "2026-09-30T00:00:10Z",
            "turn_duration": {"secs": 10, "nanos": 0}, "end_reason": "UserTurnEnd",
            "total_request_count": 2, "model": "auto", "metering_usage": [{"value": 0.5}]}]}}}),
    );
    let trail = SessionAnalyzer::report(
        &lab.reference(
            AgentSource::KiroCli,
            sidecar
                .strip_prefix(lab.dir.path())
                .unwrap()
                .to_str()
                .unwrap(),
        ),
    )
    .trajectory;
    assert_eq!(
        trail
            .iter()
            .map(|entry| entry.kind.as_str())
            .collect::<Vec<_>>(),
        ["user", "assistant", "tool", "notice"]
    );
    assert_eq!(trail[0].at, Some(1_790_726_400_000));
    assert!(trail[2].failed);
    assert_eq!(trail[3].duration_ms, Some(10_000));
    let times: Vec<i64> = trail.iter().filter_map(|entry| entry.at).collect();
    assert_eq!(times.len(), trail.len());
    let mut sorted = times.clone();
    sorted.sort();
    assert_eq!(times, sorted);
}

#[test]
fn dsh_trajectory_covers_retries_jobs_compaction_and_think_time() {
    let lab = Lab::new();
    let row = |kind: &str, time: i64, data: serde_json::Value| json!({"type": kind, "seq": time, "time": 1_792_000_000_000i64 + time, "data": data});
    let file = lab.write_lines(
        "session.v4.jsonl",
        &[
            json!({"type": "session", "version": 4, "id": "s", "cwd": "/x", "createdAt": 1_792_000_000_000i64}),
            row("turn/start", 0, json!({"turn": 1})),
            row("user/message", 1, json!({"content": [{"type": "text", "text": "go"}], "source": {"kind": "user"}})),
            row("step/start", 10, json!({"turn": 1, "step": 1})),
            row("llm/retry", 500, json!({"retry": 1, "maxRetries": 5, "delayMs": 450.0,
                "failure": {"code": "RATE_LIMIT", "message": "quota"}})),
            row("assistant/message", 3_000, json!({"turn": 1, "step": 1,
                "message": {"role": "assistant", "content": [{"type": "reasoning", "text": "hmm"}, {"type": "text", "text": "done"}]},
                "usage": {"inputTokens": 100, "cacheReadTokens": 900}})),
            row("tool/call", 3_001, json!({"turn": 1, "step": 1, "callId": "c", "name": "bash", "arguments": "{\"command\":\"ls\"}"})),
            row("tool/result", 3_501, json!({"turn": 1, "step": 1,
                "message": {"toolCallId": "c", "isError": true, "content": [{"type": "text", "text": "x"}]}})),
            row("job/registered", 3_600, json!({"jobId": "j", "label": "sleep 9", "startedAt": 1_792_000_003_600i64})),
            row("job/settled", 5_600, json!({"jobId": "j", "status": "killed", "finishedAt": 1_792_000_005_600i64})),
            row("compaction/start", 6_000, json!({"compactionId": "k", "turn": 1})),
            row("compaction/summary", 7_000, json!({"compactionId": "k", "summary": [{"type": "text", "text": "sum"}], "shadowedTokenCount": 800})),
            row("compaction/end", 7_100, json!({"compactionId": "k", "turn": 1})),
            row("turn/end", 8_000, json!({"turn": 1, "reason": {"kind": "aborted"}})),
        ],
    );
    let report = SessionAnalyzer::report(&lab.reference(
        AgentSource::Dsh,
        file.strip_prefix(lab.dir.path()).unwrap().to_str().unwrap(),
    ));
    assert_eq!(
        kinds(&report),
        [
            "user",
            "retry",
            "reasoning",
            "assistant",
            "tool",
            "job",
            "compaction",
            "error"
        ]
    );
    assert_eq!(report.trajectory[0].duration_ms, Some(7_999));
    assert_eq!(report.trajectory[2].duration_ms, Some(2_990));
    assert_eq!(report.trajectory[2].tokens, Some(1_000));
    assert_eq!(report.prompt_tokens, Some(1_000));
    assert_eq!(report.trajectory[4].duration_ms, Some(500));
    assert!(report.trajectory[4].failed);
    assert!(report.trajectory[5].failed);
    assert_eq!(report.trajectory[5].duration_ms, Some(2_000));
    assert_eq!(report.trajectory[6].duration_ms, Some(1_100));
    assert!(report.trajectory[6].label.contains("800"));
    assert_eq!(report.trajectory[7].label, "turn aborted");
}

#[test]
fn claude_report_reads_usage_sidechains_and_compaction() {
    let lab = Lab::new();
    let skill = lab.write("repo/skills/alpha/SKILL.md", "alpha body");
    let file = lab.write_lines(
        "claude/projects/-work-app/session.jsonl",
        &[
            json!({"type": "user", "timestamp": "2026-10-20T10:00:00.000Z", "sessionId": "s1", "cwd": "/work/app",
                   "message": {"role": "user", "content": "<system-reminder>ctx</system-reminder>"}, "isMeta": true}),
            json!({"type": "user", "timestamp": "2026-10-20T10:00:01.000Z", "sessionId": "s1", "cwd": "/work/app",
                   "message": {"role": "user", "content": [{"type": "text", "text": "explain the code"}]}}),
            json!({"type": "assistant", "timestamp": "2026-10-20T10:00:03.000Z", "sessionId": "s1", "cwd": "/work/app",
                   "message": {"role": "assistant", "model": "claude-sonnet-4-5",
                       "usage": {"input_tokens": 100, "cache_read_input_tokens": 900, "cache_creation_input_tokens": 50},
                       "content": [
                           {"type": "thinking", "thinking": "hmm"},
                           {"type": "text", "text": "sure"},
                           {"type": "tool_use", "id": "t1", "name": "Read", "input": {"file_path": skill.display().to_string()}},
                           {"type": "tool_use", "id": "t2", "name": "mcp__context7__query-docs", "input": {"query": "x"}}]}}),
            json!({"type": "user", "timestamp": "2026-10-20T10:00:04.000Z", "sessionId": "s1", "cwd": "/work/app",
                   "message": {"role": "user", "content": [
                       {"type": "tool_result", "tool_use_id": "t1", "content": [{"type": "text", "text": "alpha body"}]},
                       {"type": "tool_result", "tool_use_id": "t2", "content": "docs", "is_error": true}]}}),
            json!({"type": "system", "subtype": "compact_boundary", "timestamp": "2026-10-20T10:01:00.000Z",
                   "compactMetadata": {"preTokens": 120000}}),
            json!({"type": "user", "timestamp": "2026-10-20T10:01:01.000Z", "isCompactSummary": true,
                   "message": {"role": "user", "content": [{"type": "text", "text": "summary of earlier"}]}}),
            json!({"type": "system", "subtype": "stop_hook_summary", "timestamp": "2026-10-20T10:01:02.000Z"}),
        ],
    );
    let report = SessionAnalyzer::report(&lab.reference(
        AgentSource::ClaudeCode,
        file.strip_prefix(lab.dir.path()).unwrap().to_str().unwrap(),
    ));
    assert_eq!(
        kinds(&report),
        [
            "user",
            "reasoning",
            "assistant",
            "tool",
            "tool",
            "compaction",
            "notice"
        ]
    );
    assert_eq!(report.turns[0].preview, "explain the code");
    assert_eq!(report.prompt_tokens, Some(1050));
    assert_eq!(report.reference.model.as_deref(), Some("claude-sonnet-4-5"));
    assert_eq!(report.skills[0].name, "alpha");
    assert_eq!(report.skills[0].read_count, 1);
    assert_eq!(report.skills[0].disk_bytes, Some("alpha body".len() as i64));
    assert_eq!(report.mcp[0].name, "context7");
    assert_eq!(report.mcp[0].tools, ["query-docs"]);
    assert_eq!(report.mcp[0].status, "called");
    assert_eq!(
        report
            .tools
            .iter()
            .find(|tool| tool.name == "Read")
            .unwrap()
            .result_bytes,
        "alpha body".len() as i64
    );
    assert!(
        report
            .trajectory
            .iter()
            .find(|entry| entry.kind == "tool" && entry.label.contains("context7"))
            .unwrap()
            .failed
    );
    assert_eq!(
        report
            .trajectory
            .iter()
            .find(|entry| entry.kind == "compaction")
            .unwrap()
            .bytes,
        "summary of earlier".len() as i64
    );
    // Injected messages and the compaction summary are not what the user typed.
    assert_eq!(
        standing_bytes(&report, SliceKind::Other),
        ("<system-reminder>ctx</system-reminder>".len() + "summary of earlier".len()) as i64
    );
    let user = report
        .transcript
        .iter()
        .find(|slice| slice.kind == SliceKind::User)
        .unwrap();
    assert_eq!(user.bytes, "explain the code".len() as i64);
    assert!(report
        .notes
        .iter()
        .any(|note| note.contains("does not record the system prompt")));
}

#[test]
fn codex_report_reads_instructions_tokens_and_results() {
    let lab = Lab::new();
    let file = lab.write_lines(
        "codex/sessions/2026/10/20/rollout-1.jsonl",
        &[
            json!({"timestamp": "2026-10-20T10:00:00.000Z", "type": "session_meta", "payload": {
                "id": "c1", "timestamp": "2026-10-20T10:00:00.000Z", "cwd": "/work/app",
                "model": "gpt-5-codex", "instructions": "You are Codex.", "source": "interactive"}}),
            json!({"type": "turn_context", "payload": {
                "model": "gpt-5-codex", "user_instructions": "Follow AGENTS.md.", "model_context_window": 272000,
                "tools": [{"name": "shell", "description": "Run a command"},
                          {"name": "mcp__context7__query", "description": "Query docs"}]}}),
            json!({"type": "response_item", "payload": {"type": "message", "role": "user", "content": [
                {"type": "input_text", "text": "<environment_context>cwd</environment_context>\nfix the test"}]}}),
            json!({"type": "response_item", "payload": {"type": "reasoning", "summary": [{"type": "summary_text", "text": "thinking"}]}}),
            json!({"type": "response_item", "payload": {"type": "message", "role": "assistant", "content": [
                {"type": "output_text", "text": "done"}]}}),
            json!({"type": "response_item", "payload": {"type": "function_call", "name": "shell",
                "arguments": "{\"command\":[\"ls\"]}", "call_id": "c9"}}),
            json!({"type": "response_item", "payload": {"type": "function_call_output", "call_id": "c9", "output": "file"}}),
            json!({"type": "response_item", "payload": {"type": "mcp_tool_call", "server": "context7", "tool": "query",
                "arguments": {"q": "x"}, "call_id": "c10"}}),
            json!({"type": "event_msg", "payload": {"type": "token_count", "info": {
                "last_token_usage": {"input_tokens": 2000, "cached_input_tokens": 1500, "output_tokens": 20},
                "model_context_window": 272000}}}),
            json!({"type": "event_msg", "payload": {"type": "context_compacted"}}),
            json!({"type": "compacted", "payload": {"message": "summary"}}),
            json!({"type": "event_msg", "payload": {"type": "turn_aborted", "reason": "cancelled"}}),
        ],
    );
    let report = SessionAnalyzer::report(&lab.reference(
        AgentSource::Codex,
        file.strip_prefix(lab.dir.path()).unwrap().to_str().unwrap(),
    ));
    assert_eq!(
        kinds(&report),
        [
            "user",
            "reasoning",
            "assistant",
            "tool",
            "tool",
            "compaction",
            "compaction",
            "error"
        ]
    );
    assert_eq!(report.turns[0].preview, "fix the test");
    assert_eq!(
        standing_bytes(&report, SliceKind::System),
        "You are Codex.".len() as i64
    );
    assert_eq!(
        standing_bytes(&report, SliceKind::Rules),
        "Follow AGENTS.md.".len() as i64
    );
    assert!(standing_bytes(&report, SliceKind::ToolDefs) > 0);
    assert_eq!(report.prompt_tokens, Some(2000));
    assert_eq!(report.context_window, Some(272000));
    assert!(report.context_percent.unwrap() > 0.7 && report.context_percent.unwrap() < 0.8);
    assert_eq!(
        report
            .tools
            .iter()
            .find(|tool| tool.name == "shell")
            .unwrap()
            .calls,
        1
    );
    assert_eq!(
        report
            .tools
            .iter()
            .find(|tool| tool.name == "shell")
            .unwrap()
            .result_bytes,
        "file".len() as i64
    );
    assert_eq!(
        report
            .tools
            .iter()
            .find(|tool| tool.name == "mcp__context7__query")
            .unwrap()
            .calls,
        1
    );
    assert_eq!(report.mcp[0].name, "context7");
    assert_eq!(report.mcp[0].tools, ["query"]);
    assert!(report.trajectory.last().unwrap().failed);
    assert_eq!(
        report
            .trajectory
            .iter()
            .find(|entry| entry.kind == "compaction" && entry.bytes > 0)
            .unwrap()
            .bytes,
        "summary".len() as i64
    );
    assert_eq!(report.reference.model.as_deref(), Some("gpt-5-codex"));
}

#[test]
fn cursor_report_reads_transcript_and_project_mcp_cache() {
    let lab = Lab::new();
    let skill = lab.write("repo/skills/alpha/SKILL.md", "alpha body");
    lab.write_json(
        "cursor/projects/Users-me-app/mcps/figma/tools/get_file.json",
        &json!({"name": "get_file", "description": "Get a file"}),
    );
    let file = lab.write_lines(
        "cursor/projects/Users-me-app/agent-transcripts/session-1/session-1.jsonl",
        &[
            json!({"role": "user", "message": {"content": [{"type": "text", "text": "find skill"}]}}),
            json!({"role": "assistant", "message": {"content": [
                {"type": "text", "text": "ok"},
                {"type": "tool_use", "name": "Read", "input": {"path": skill.display().to_string()}},
                {"type": "tool_use", "name": "CallDynamicTool", "input": {"namespace": "context7", "toolName": "query-docs", "arguments": {"q": "x"}}}]}}),
        ],
    );
    let report = SessionAnalyzer::report(&lab.reference(
        AgentSource::Cursor,
        file.strip_prefix(lab.dir.path()).unwrap().to_str().unwrap(),
    ));
    assert!(report.standing.is_empty());
    assert_eq!(report.turns[0].preview, "find skill");
    assert!(report.turns[0].user_bytes > 0);
    assert_eq!(kinds(&report), ["user", "assistant", "tool", "tool"]);
    assert!(report.trajectory.iter().all(|entry| entry.at.is_none()));
    assert_eq!(report.skills[0].name, "alpha");
    assert_eq!(report.skills[0].read_count, 1);
    assert_eq!(
        report
            .mcp
            .iter()
            .find(|server| server.name == "figma")
            .unwrap()
            .status,
        "cached"
    );
    let context7 = report
        .mcp
        .iter()
        .find(|server| server.name == "context7")
        .unwrap();
    assert_eq!(context7.status, "called");
    assert_eq!(context7.tools, ["query-docs"]);
    assert_eq!(
        report
            .tools
            .iter()
            .find(|tool| tool.name == "Read")
            .unwrap()
            .calls,
        1
    );
    assert!(report
        .notes
        .iter()
        .any(|note| note.contains("no timestamps")));
    assert_eq!(report.prompt_tokens, None);
}

#[test]
fn scanner_finds_claude_codex_and_cursor() {
    let lab = Lab::new();
    lab.write_lines(
        "claude/projects/-work-app/deadbeef.jsonl",
        &[
            json!({"type": "summary", "summary": "Claude title"}),
            json!({"type": "user", "timestamp": "2026-10-20T10:00:00.000Z", "sessionId": "claude-1", "cwd": "/work/app",
                   "message": {"role": "user", "content": "hello claude"}}),
            json!({"type": "assistant", "timestamp": "2026-10-20T10:00:01.000Z", "sessionId": "claude-1", "cwd": "/work/app",
                   "message": {"role": "assistant", "model": "claude-sonnet-4-5", "content": []}}),
        ],
    );
    lab.write_lines(
        "codex/sessions/2026/10/20/rollout-2.jsonl",
        &[
            json!({"timestamp": "2026-10-20T09:00:00.000Z", "type": "session_meta", "payload": {
                "id": "codex-1", "timestamp": "2026-10-20T09:00:00.000Z", "cwd": "/work/codex", "model": "gpt-5-codex"}}),
            json!({"type": "response_item", "payload": {"type": "message", "role": "user", "content": [
                {"type": "input_text", "text": "hello codex"}]}}),
        ],
    );
    lab.write_lines(
        "cursor/projects/Users-me-app/agent-transcripts/cursor-1/cursor-1.jsonl",
        &[
            json!({"role": "user", "message": {"content": [{"type": "text", "text": "hello cursor"}]}}),
        ],
    );
    let scan = LibraryScanner::scan(&lab.env().roots);
    assert_eq!(scan.notes, Vec::<String>::new());
    let claude = scan
        .sessions
        .iter()
        .find(|session| session.source == AgentSource::ClaudeCode)
        .unwrap();
    assert_eq!(claude.id, "claude-code:claude-1");
    assert_eq!(claude.title, "Claude title");
    assert_eq!(claude.cwd, "/work/app");
    assert_eq!(claude.model.as_deref(), Some("claude-sonnet-4-5"));

    let codex = scan
        .sessions
        .iter()
        .find(|session| session.source == AgentSource::Codex)
        .unwrap();
    assert_eq!(codex.id, "codex:codex-1");
    assert_eq!(codex.title, "hello codex");
    assert_eq!(codex.cwd, "/work/codex");
    assert_eq!(codex.model.as_deref(), Some("gpt-5-codex"));

    let cursor = scan
        .sessions
        .iter()
        .find(|session| session.source == AgentSource::Cursor)
        .unwrap();
    assert_eq!(cursor.id, "cursor:cursor-1");
    assert_eq!(cursor.title, "hello cursor");
    assert_eq!(cursor.cwd, "/Users/me/app");
}

#[test]
fn qoder_cli_report_collapses_streamed_rows() {
    let lab = Lab::new();
    let skill_path = "/work/repo/skills/alpha/SKILL.md";
    let file = lab.write_lines(
        "qoder/projects/-work-repo/shared-1.jsonl",
        &[
            json!({"type": "runtime-config", "timestamp": "2026-05-01T10:00:00.000Z",
                   "model": "qwen3-coder", "contextWindow": 200000, "reasoningEffort": "high"}),
            json!({"type": "user", "timestamp": "2026-05-01T10:00:01.000Z", "sessionId": "shared-1", "cwd": "/work/repo",
                   "message": {"role": "user", "content": [{"type": "text", "text": "Please inspect the build"}]}}),
            json!({"type": "assistant", "timestamp": "2026-05-01T10:00:02.000Z", "sessionId": "shared-1", "cwd": "/work/repo",
                   "message": {"id": "m1", "role": "assistant", "model": "qwen3-coder", "content": [
                       {"type": "thinking", "thinking": "hmm"}]}}),
            json!({"type": "assistant", "timestamp": "2026-05-01T10:00:03.000Z", "sessionId": "shared-1", "cwd": "/work/repo",
                   "message": {"id": "m1", "role": "assistant", "model": "qwen3-coder", "content": [
                       {"type": "text", "text": "Look"}]}}),
            json!({"type": "assistant", "timestamp": "2026-05-01T10:00:04.000Z", "sessionId": "shared-1", "cwd": "/work/repo",
                   "message": {"id": "m1", "role": "assistant", "model": "qwen3-coder",
                       "usage": {"input_tokens": 0, "output_tokens": 0, "context_usage_ratio": 0.25},
                       "content": [{"type": "text", "text": "Looking into it"}]}}),
            json!({"type": "assistant", "timestamp": "2026-05-01T10:00:05.000Z", "sessionId": "shared-1", "cwd": "/work/repo",
                   "message": {"id": "m1", "role": "assistant", "model": "qwen3-coder", "content": [
                       {"type": "tool_use", "id": "call_1", "name": "Read", "input": {"file_path": skill_path}}]}}),
            json!({"type": "assistant", "timestamp": "2026-05-01T10:00:06.000Z", "sessionId": "shared-1", "cwd": "/work/repo",
                   "message": {"id": "m1", "role": "assistant", "model": "qwen3-coder", "content": [
                       {"type": "thinking", "thinking": "hmm deeper"}]}}),
            json!({"type": "assistant", "timestamp": "2026-05-01T10:00:07.000Z", "sessionId": "shared-1", "cwd": "/work/repo",
                   "message": {"id": "m1", "role": "assistant", "model": "qwen3-coder", "content": [
                       {"type": "tool_use", "id": "call_1", "name": "Read", "input": {"file_path": skill_path}}]}}),
            json!({"type": "user", "timestamp": "2026-05-01T10:00:08.000Z", "sessionId": "shared-1", "cwd": "/work/repo",
                   "message": {"role": "user", "content": [
                       {"type": "tool_result", "tool_use_id": "call_1", "content": [{"type": "text", "text": "SKILL.md body"}]}]}}),
            json!({"type": "attachment", "sessionId": "shared-1", "attachment": {
                "type": "skill_listing", "content": "alpha beta gamma", "names": ["alpha", "beta"]}}),
            json!({"type": "attachment", "sessionId": "shared-1", "attachment": {
                "type": "invoked_skills", "skills": [{"name": "alpha", "path": skill_path}]}}),
            json!({"type": "attachment", "sessionId": "shared-1", "attachment": {
                "type": "mcp_lazy_tools_delta", "content": "tool schema", "addedNames": ["mcp__files__read"]}}),
            json!({"type": "attachment", "sessionId": "shared-1", "attachment": {
                "type": "mcp_instructions_delta", "addedNames": ["files"], "addedBlocks": ["instructions"]}}),
            json!({"type": "system", "subtype": "other", "isSidechain": true, "timestamp": "2026-05-01T10:00:06.000Z"}),
        ],
    );
    let report = SessionAnalyzer::report(&lab.reference(
        AgentSource::QoderCli,
        file.strip_prefix(lab.dir.path()).unwrap().to_str().unwrap(),
    ));

    assert_eq!(
        kinds(&report),
        ["notice", "user", "reasoning", "assistant", "tool"]
    );
    let transcript = |kind: SliceKind| {
        report
            .transcript
            .iter()
            .find(|slice| slice.kind == kind)
            .map(|slice| slice.bytes)
            .unwrap_or(0)
    };
    assert_eq!(
        transcript(SliceKind::Assistant),
        "Looking into it".len() as i64
    );
    assert_eq!(transcript(SliceKind::Reasoning), "hmm deeper".len() as i64);
    assert_eq!(report.turns[0].preview, "Please inspect the build");
    assert_eq!(report.context_percent, Some(25.0));
    assert_eq!(report.context_window, Some(200000));
    assert_eq!(report.prompt_tokens, Some(50000));
    assert_eq!(report.reference.model.as_deref(), Some("qwen3-coder"));
    let assistant = report
        .trajectory
        .iter()
        .find(|entry| entry.kind == "assistant")
        .unwrap();
    assert_eq!(assistant.tokens, Some(50000));

    assert_eq!(report.skills[0].name, "alpha");
    assert_eq!(report.skills[0].catalog_bytes, 8);
    assert_eq!(report.skills[0].read_count, 2);
    assert_eq!(report.skills[0].path.as_deref(), Some(skill_path));
    assert_eq!(report.skills[1].name, "beta");
    assert_eq!(standing_bytes(&report, SliceKind::Skills), 16);

    assert_eq!(report.mcp[0].name, "files");
    assert_eq!(report.mcp[0].status, "listed");
    assert_eq!(report.mcp[0].tools, ["read"]);
    assert_eq!(report.mcp[0].catalog_bytes, 23);
    assert_eq!(standing_bytes(&report, SliceKind::Mcp), 23);

    let read = report
        .tools
        .iter()
        .find(|tool| tool.name == "Read")
        .unwrap();
    assert_eq!(read.calls, 1);
    assert_eq!(read.result_bytes, "SKILL.md body".len() as i64);
    assert_eq!(report.heavy[0].tool, "Read");
    assert!(report
        .notes
        .iter()
        .any(|note| note.contains("does not record the system prompt")));
    assert!(report
        .notes
        .iter()
        .any(|note| note.contains("Streamed assistant rows")));
    assert!(report.notes.iter().any(|note| note.contains("sidechain")));
}

#[test]
fn qoder_ide_report_reads_snapshot_and_tools() {
    let lab = Lab::new();
    lab.sqlite("qoder-ide/main.sqlite", support::QODER_TABLES);
    let snapshot = json!({
        "percentage": 0.4,
        "categories": [
            {"name": "system_prompt", "percentage": 0.1, "tokens": 0},
            {"name": "messages", "percentage": 0.3, "tokens": 0}
        ],
        "systemPromptSections": [],
        "skills": [],
        "mcpTools": [],
        "systemTools": [],
        "memoryFiles": []
    })
    .to_string();
    let user_payload =
        json!({"parts": [{"type": "text", "text": "inspect the parser"}]}).to_string();
    let reply_payload = json!({"parts": [
        {"type": "thinking", "thinking": "look", "durationMs": 50},
        {"type": "tool", "tool": {"name": "Read", "input": {"file_path": "/work/app/src/parser.rs"},
            "response": "fn parse() {}", "status": "completed", "durationMs": 30}},
        {"type": "text", "text": "fixed it"}
    ]})
    .to_string();
    let insert = format!(
        "insert into chat_sessions (session_id, title, cwd, model, session_kind, origin_session_id,
            created_at, updated_at, archived, deleted_at)
         values ('ide-1', 'Fix the parser', '/work/app', 'qwen3-coder', null, null,
            1777629600000, 1777629605000, 0, null);
         insert into chat_session_context_usage (session_id, updated_at, snapshot_json)
         values ('ide-1', 1777629605000, '{snapshot}');
         insert into chat_session_messages (session_id, sequence, payload_json, payload_bytes,
            role, is_compaction_boundary, turn_started_at, created_at) values
         ('ide-1', 1, '{user_payload}', 100, 'user', 0, 1777629600000, null),
         ('ide-1', 2, '{reply_payload}', 200, 'assistant', 0, 1777629601000, null);"
    );
    let db = lab.sqlite("qoder-ide/main.sqlite", &[insert.as_str()]);

    let mut reference = lab.reference(AgentSource::QoderIde, "qoder-ide/main.sqlite");
    reference.locator = format!("{}#ide-1", db.display());
    reference.session_id = "ide-1".into();
    let report = SessionAnalyzer::report(&reference);

    assert_eq!(report.reference.title, "Fix the parser");
    assert_eq!(report.reference.cwd, "/work/app");
    assert_eq!(report.reference.model.as_deref(), Some("qwen3-coder"));
    assert_eq!(report.context_percent, Some(40.0));
    assert_eq!(report.context_window, None);
    assert_eq!(report.prompt_tokens, None);
    assert_eq!(kinds(&report), ["user", "reasoning", "tool", "assistant"]);
    assert_eq!(report.turns[0].preview, "inspect the parser");
    assert_eq!(report.sections[0].name, "system_prompt");
    assert_eq!(report.sections[0].preview, "10.0%");
    assert_eq!(report.sections[1].name, "messages");
    assert_eq!(report.sections[1].preview, "30.0%");
    let read = report
        .tools
        .iter()
        .find(|tool| tool.name == "Read")
        .unwrap();
    assert_eq!(read.calls, 1);
    assert_eq!(read.result_bytes, "fn parse() {}".len() as i64);
    assert_eq!(report.heavy[0].tool, "Read");
    assert!(report
        .notes
        .iter()
        .any(|note| note.contains("zero absolute token counts")));
    assert!(report
        .notes
        .iter()
        .any(|note| note.contains("no system-prompt, skill or MCP lists")));
}

#[test]
fn qoder_scan_dedupes_cli_and_ide() {
    let lab = Lab::new();
    lab.sqlite("qoder-ide/main.sqlite", support::QODER_TABLES);
    let snapshot = json!({"percentage": 0.4}).to_string();
    let insert = format!(
        "insert into chat_sessions (session_id, title, cwd, model, session_kind, origin_session_id,
            created_at, updated_at, archived, deleted_at) values
         ('shared-1', 'IDE title', '/work/repo', 'qwen3-coder', null, null,
            1777629600000, 1777629605000, 0, null),
         ('db-only', 'DB only', '/work/other', 'qwen3-max', 'sideChat', null,
            1777629500000, 1777629505000, 0, null);
         insert into chat_session_context_usage (session_id, updated_at, snapshot_json) values
         ('shared-1', 1777629605000, '{snapshot}'),
         ('db-only', 1777629505000, '{snapshot}');"
    );
    lab.sqlite("qoder-ide/main.sqlite", &[insert.as_str()]);
    lab.write_lines(
        "qoder/projects/-work-repo/shared-1.jsonl",
        &[
            json!({"type": "custom-title", "customTitle": "JSONL title", "sessionId": "shared-1",
                   "timestamp": "2026-05-01T09:00:00.000Z", "cwd": "/work/repo"}),
            json!({"type": "user", "sessionId": "shared-1", "cwd": "/work/repo",
                   "timestamp": "2026-05-01T09:00:01.000Z",
                   "message": {"role": "user", "content": "hello"}}),
        ],
    );

    let scan = LibraryScanner::scan(&lab.roots());
    let find = |id: &str| scan.sessions.iter().find(|session| session.id == id);

    let cli = find("qoder-cli:shared-1").expect("jsonl-backed session");
    assert_eq!(cli.title, "JSONL title");
    assert_eq!(cli.context_percent, Some(40.0));
    assert!(find("qoder-ide:shared-1").is_none());

    let ide = find("qoder-ide:db-only").expect("db-only session");
    assert_eq!(ide.title, "DB only");
    assert!(ide.is_subagent);
    assert_eq!(ide.context_percent, Some(40.0));
    assert!(find("qoder-cli:db-only").is_none());
}

#[test]
fn qoder_ide_reads_skill_dict_and_mcp_calls() {
    let lab = Lab::new();
    lab.sqlite("qoder-ide/main.sqlite", support::QODER_TABLES);
    let snapshot = json!({
        "percentage": 0.2,
        "categories": [{"name": "skills", "percentage": 0.05, "tokens": 0}],
        "systemPromptSections": [],
        "skills": {
            "totalSkills": 1,
            "includedSkills": 1,
            "tokens": 0,
            "percentageOfContext": 0.05,
            "skillFrontmatter": [
                {"name": "alpha", "percentageOfContext": 0.05, "tokens": 0, "source": "project"}
            ]
        },
        "mcpTools": [],
        "systemTools": [],
        "memoryFiles": []
    })
    .to_string();
    let payload = json!({"parts": [
        {"type": "text", "text": "hi"},
        {"type": "tool", "tool": {"name": "mcp_call",
            "input": {"toolName": "mcp__files__read", "arguments": {"path": "/x"}},
            "response": "done", "status": "completed", "durationMs": 12}},
        {"type": "tool", "tool": {"name": "Bash", "input": {"command": "ls"},
            "status": "running", "startedAt": 1_777_629_600_000i64}}
    ]})
    .to_string();
    let insert = format!(
        "insert into chat_sessions (session_id, title, cwd, model, session_kind, origin_session_id,
            created_at, updated_at, archived, deleted_at)
         values ('ide-2', 'Skill chat', '/work/app', 'qwen3-coder', 'sideChat', null,
            1777629600000, 1777629605000, 0, null);
         insert into chat_session_context_usage (session_id, updated_at, snapshot_json)
         values ('ide-2', 1777629605000, '{snapshot}');
         insert into chat_session_messages (session_id, sequence, payload_json, payload_bytes,
            role, is_compaction_boundary, turn_started_at, created_at)
         values ('ide-2', 1, '{payload}', 10, 'assistant', 0, 1777629601000, null);"
    );
    let db = lab.sqlite("qoder-ide/main.sqlite", &[insert.as_str()]);

    let mut reference = lab.reference(AgentSource::QoderIde, "qoder-ide/main.sqlite");
    reference.locator = format!("{}#ide-2", db.display());
    reference.session_id = "ide-2".into();
    let report = SessionAnalyzer::report(&reference);

    assert_eq!(report.skills.len(), 1);
    assert_eq!(report.skills[0].name, "alpha");
    assert_eq!(report.skills[0].summary, "5.0%");
    assert_eq!(report.skills[0].origin, "project");
    assert_eq!(report.mcp[0].name, "files");
    assert_eq!(report.mcp[0].status, "called");
    assert_eq!(report.mcp[0].tools, ["read"]);
    assert_eq!(report.mcp[0].tool_count, Some(1));
    assert_eq!(
        report
            .tools
            .iter()
            .find(|tool| tool.name == "mcp__files__read")
            .unwrap()
            .calls,
        1
    );
    assert!(
        !report
            .trajectory
            .iter()
            .find(|entry| entry.label.contains("mcp · files/read"))
            .unwrap()
            .failed
    );
    assert!(
        !report
            .trajectory
            .iter()
            .find(|entry| entry.label.contains("Bash"))
            .unwrap()
            .failed
    );
    assert!(!report
        .notes
        .iter()
        .any(|note| note.contains("no system-prompt, skill or MCP lists")));
    assert!(report.notes.iter().any(|note| note.contains("side chat")));
}

#[test]
fn qoder_cli_report_reads_failures_credits_and_fallbacks() {
    let lab = Lab::new();
    let file = lab.write_lines(
        "qoder/projects/-work-qoder/full-1.jsonl",
        &[
            json!({"type": "runtime-config", "timestamp": "2026-05-01T10:00:00.000Z",
                   "model": "qwen3-coder", "contextWindow": 100000, "reasoningEffort": "high"}),
            json!({"type": "custom-title", "customTitle": "Full coverage", "sessionId": "full-1",
                   "timestamp": "2026-05-01T10:00:00.500Z"}),
            json!({"type": "workspace-directories", "directories": ["/work/qoder"],
                   "timestamp": "2026-05-01T10:00:00.600Z"}),
            json!({"type": "user", "timestamp": "2026-05-01T10:00:01.000Z", "sessionId": "full-1",
                   "cwd": "/work/qoder", "message": {"role": "user", "content": [
                       {"type": "text", "text": "hello"},
                       {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "abc"}}
                   ]}}),
            json!({"type": "assistant", "timestamp": "2026-05-01T10:00:02.000Z", "sessionId": "full-1",
                   "message": {"id": "m1", "role": "assistant", "model": "qwen3-coder", "content": [
                       {"type": "thinking", "thinking": "think"}]}}),
            json!({"type": "assistant", "timestamp": "2026-05-01T10:00:02.100Z", "sessionId": "full-1",
                   "message": {"id": "m1", "role": "assistant", "model": "qwen3-coder", "content": [
                       {"type": "text", "text": "answer"}]}}),
            json!({"type": "assistant", "timestamp": "2026-05-01T10:00:02.200Z", "sessionId": "full-1",
                   "message": {"id": "m1", "role": "assistant", "model": "qwen3-coder", "content": [
                       {"type": "redacted_thinking", "data": "hidden"}]}}),
            json!({"type": "assistant", "timestamp": "2026-05-01T10:00:02.300Z", "sessionId": "full-1",
                   "message": {"id": "m1", "role": "assistant", "model": "qwen3-coder", "content": [
                       {"type": "tool_use", "id": "call_1", "name": "Read", "input": {"file_path": "/x"}}]}}),
            json!({"type": "assistant", "timestamp": "2026-05-01T10:00:02.400Z", "sessionId": "full-1",
                   "message": {"id": "m1", "role": "assistant", "model": "qwen3-coder",
                       "usage": {"input_tokens": 0, "context_usage_ratio": 0.25, "credits": 2.5},
                       "content": []}}),
            json!({"type": "user", "timestamp": "2026-05-01T10:00:03.000Z", "sessionId": "full-1",
                   "toolDenialKind": "user-rejected", "toolUseResult": {"isError": true, "exitCode": 1},
                   "message": {"role": "user", "content": [
                       {"type": "tool_result", "tool_use_id": "call_1", "is_error": false,
                        "content": [{"type": "text", "text": "oops"}]}]}}),
            json!({"type": "system", "subtype": "api_retry", "timestamp": "2026-05-01T10:00:03.500Z",
                   "attempt": 1, "max_retries": 3, "retry_delay_ms": 1500,
                   "error_status": 429, "error": "slow down"}),
            json!({"type": "system", "subtype": "informational", "timestamp": "2026-05-01T10:00:03.600Z",
                   "content": "heads up"}),
            json!({"type": "system", "subtype": "compact_boundary", "timestamp": "2026-05-01T10:00:03.700Z",
                   "compactMetadata": {"preTokens": 1000, "trigger": "auto"}}),
            json!({"type": "runtime-config", "timestamp": "2026-05-01T10:00:04.000Z",
                   "model": "qwen3-max", "contextWindow": 200000, "reasoningEffort": "low"}),
            json!({"type": "assistant", "timestamp": "2026-05-01T10:00:05.000Z", "sessionId": "full-1",
                   "message": {"id": "m2", "role": "assistant", "model": "qwen3-max",
                       "usage": {"input_tokens": 10, "cache_read_input_tokens": 90, "cache_creation_input_tokens": 0,
                                 "context_usage_ratio": 0.5, "credits": 1.25},
                       "content": [{"type": "text", "text": "done"}]}}),
            json!({"type": "attachment", "timestamp": "2026-05-01T10:00:05.100Z", "sessionId": "full-1",
                   "attachment": {"type": "task_reminder", "content": "abc", "itemCount": 1}}),
            json!({"type": "assistant", "timestamp": "2026-05-01T10:00:06.000Z", "sessionId": "full-1",
                   "errorDetails": {"message": "quota exceeded"}, "isApiErrorMessage": true,
                   "message": {"id": "m3", "role": "assistant", "model": "qwen3-max",
                       "content": [{"type": "text", "text": "API error text"}]}}),
            json!({"type": "assistant", "timestamp": "2026-05-01T10:00:07.000Z", "sessionId": "full-1",
                   "aborted": true,
                   "message": {"id": "m4", "role": "assistant", "model": "qwen3-max",
                       "content": [{"type": "text", "text": "partial"}]}}),
            json!({"type": "assistant", "timestamp": "2026-05-01T10:00:08.000Z", "sessionId": "full-1",
                   "isSidechain": true,
                   "message": {"id": "m5", "role": "assistant", "model": "qwen3-max",
                       "usage": {"context_usage_ratio": 0.9},
                       "content": [{"type": "text", "text": "sub"}]}}),
        ],
    );
    let mut reference = lab.reference(
        AgentSource::QoderCli,
        file.strip_prefix(lab.dir.path()).unwrap().to_str().unwrap(),
    );
    reference.title = String::new();
    reference.cwd = String::new();
    let report = SessionAnalyzer::report(&reference);

    assert_eq!(report.reference.title, "Full coverage");
    assert_eq!(report.reference.cwd, "/work/qoder");
    assert_eq!(report.reference.model.as_deref(), Some("qwen3-max"));
    assert_eq!(report.context_window, Some(200000));
    assert_eq!(report.context_percent, Some(50.0));
    assert_eq!(report.prompt_tokens, Some(100));

    let transcript = |kind: SliceKind| {
        report
            .transcript
            .iter()
            .find(|slice| slice.kind == kind)
            .map(|slice| slice.bytes)
            .unwrap_or(0)
    };
    assert_eq!(transcript(SliceKind::User), ("hello".len() + 18) as i64);
    assert_eq!(transcript(SliceKind::ToolResult), "oops".len() as i64);
    assert_eq!(
        transcript(SliceKind::Assistant),
        ("answer".len() + "done".len() + "partial".len() + "sub".len()) as i64
    );
    assert_eq!(
        transcript(SliceKind::Reasoning),
        ("think".len() + "hidden".len()) as i64
    );
    assert_eq!(
        standing_bytes(&report, SliceKind::Other),
        ("abc".len() + "API error text".len()) as i64
    );

    let retry = report
        .trajectory
        .iter()
        .find(|entry| entry.kind == "retry")
        .unwrap();
    assert!(retry.failed);
    assert_eq!(retry.duration_ms, Some(1500));
    assert!(retry.label.contains("429"));
    assert!(report
        .trajectory
        .iter()
        .any(|entry| entry.kind == "notice" && entry.label == "heads up"));
    assert!(report
        .trajectory
        .iter()
        .any(|entry| entry.kind == "notice" && entry.label.contains("model · qwen3-max")));
    assert!(report
        .trajectory
        .iter()
        .any(|entry| entry.kind == "compaction" && entry.label.contains("1000 tokens")));
    assert!(report.trajectory.iter().any(|entry| {
        entry.kind == "error"
            && entry.failed
            && entry.label.contains("request failed · quota exceeded")
    }));
    assert!(report.trajectory.iter().any(|entry| {
        entry.kind == "error" && entry.failed && entry.label.contains("turn failed")
    }));
    let read = report
        .tools
        .iter()
        .find(|tool| tool.name == "Read")
        .unwrap();
    assert_eq!(read.calls, 1);
    assert_eq!(read.result_bytes, "oops".len() as i64);
    assert!(
        report
            .trajectory
            .iter()
            .find(|entry| entry.kind == "tool" && entry.label.contains("Read"))
            .unwrap()
            .failed
    );

    assert!(report
        .notes
        .iter()
        .any(|note| note.contains("recorded absolute input tokens")));
    assert!(report
        .notes
        .iter()
        .any(|note| note.contains("3.75 credits")));
    assert!(report.notes.iter().any(|note| note.contains("sidechain")));
    assert!(report
        .notes
        .iter()
        .any(|note| note.contains("Streamed assistant rows")));
}

#[test]
fn qoder_ide_reads_token_counts_failures_and_attachments() {
    let lab = Lab::new();
    lab.sqlite("qoder-ide/main.sqlite", support::QODER_TABLES);
    let snapshot = json!({
        "percentage": 0.5,
        "tokenCountsAvailable": true,
        "model": "qwen3-max",
        "categories": [
            {"name": "system_prompt", "percentage": 0.1, "tokens": 0},
            {"name": "messages", "percentage": 0.4, "tokens": 0}
        ],
        "systemPromptSections": [{"name": "base", "content": "abc", "bytes": 3}],
        "skills": [{"name": "alpha", "catalogBytes": 5, "path": "/work/repo/skills/alpha/SKILL.md"}],
        "mcpTools": [{"server": "files", "catalogBytes": 7}],
        "systemTools": [{"name": "Read", "definitionBytes": 9}],
        "memoryFiles": [{"path": "AGENTS.md", "bytes": 4}],
        "slashCommands": ["/review"],
        "duplicateFileReads": ["a", "b"],
        "sessionStats": {
            "messageCount": 3,
            "promptCount": 1,
            "toolCalls": {"total": 2, "succeeded": 1, "failed": 1},
            "linesChanged": {"added": 7, "removed": 2}
        }
    })
    .to_string();
    let user_payload = json!({
        "attachments": [{"id": "a1", "kind": "image", "name": "shot.png", "size": 10,
                         "previewDataUrl": "data:image/png;base64,ignored"}],
        "parts": [{"type": "text", "text": "first"}, {"type": "text", "text": "second"}],
        "selectedSkillNames": ["alpha"]
    })
    .to_string();
    let failed_payload = json!({
        "failureReason": "boom",
        "parts": [
            {"type": "thinking", "thinking": "why", "durationMs": 50},
            {"type": "text", "text": "partial"},
            {"type": "tool", "tool": {"name": "Read", "input": {"file_path": "/x"},
                "response": "ok", "resultImages": [{"data": "zz"}], "status": "failed",
                "startedAt": 1777629602000i64, "completedAt": 1777629602030i64, "durationMs": 30}}
        ]
    })
    .to_string();
    let hook_payload = json!({
        "parts": [
            {"type": "hook", "hook": {"event": "PreToolUse", "status": "failed",
                "exitCode": 2, "durationMs": 12}},
            {"type": "contextCompression", "status": "completed"}
        ],
        "selectedConnectorIds": ["conn-1"]
    })
    .to_string();
    let insert = format!(
        "insert into chat_sessions (session_id, title, cwd, model, session_kind, origin_session_id,
            created_at, updated_at, archived, deleted_at)
         values ('ide-full', 'Full IDE', '/work/ide', null, 'standard', null,
            1777629600000, 1777629605000, 1, null);
         insert into chat_session_context_usage (session_id, updated_at, snapshot_json)
         values ('ide-full', 1777629605000, '{snapshot}');
         insert into chat_model_preferences (model_key, visible, context_window, updated_at)
         values ('qwen3-max', 1, 400000, 1777629605000);
         insert into chat_session_messages (session_id, sequence, payload_json, payload_bytes,
            role, is_compaction_boundary, turn_started_at, created_at, status) values
         ('ide-full', 1, '{user_payload}', 100, 'user', 0, 1777629600000, null, 'completed'),
         ('ide-full', 2, '{failed_payload}', 200, 'assistant', 0, 1777629601000, null, 'failed'),
         ('ide-full', 3, '{hook_payload}', 300, 'assistant', 0, 1777629603000, null, 'completed');"
    );
    let db = lab.sqlite("qoder-ide/main.sqlite", &[insert.as_str()]);

    let mut reference = lab.reference(AgentSource::QoderIde, "qoder-ide/main.sqlite");
    reference.locator = format!("{}#ide-full", db.display());
    reference.session_id = "ide-full".into();
    reference.title.clear();
    reference.cwd.clear();
    let report = SessionAnalyzer::report(&reference);

    assert_eq!(report.reference.title, "Full IDE");
    assert_eq!(report.reference.cwd, "/work/ide");
    assert_eq!(report.reference.model.as_deref(), Some("qwen3-max"));
    assert_eq!(report.context_percent, Some(50.0));
    assert_eq!(report.context_window, Some(400000));
    assert_eq!(report.prompt_tokens, Some(200000));

    assert_eq!(standing_bytes(&report, SliceKind::System), 3);
    assert_eq!(standing_bytes(&report, SliceKind::Skills), 5);
    assert_eq!(standing_bytes(&report, SliceKind::Mcp), 7);
    assert_eq!(standing_bytes(&report, SliceKind::ToolDefs), 9);
    assert_eq!(standing_bytes(&report, SliceKind::Rules), 4);
    assert_eq!(report.sections[0].name, "system_prompt");
    assert_eq!(report.sections[0].preview, "10.0%");
    assert!(report
        .sections
        .iter()
        .any(|section| section.name == "base" && section.bytes == 3));
    assert!(report
        .sections
        .iter()
        .any(|section| section.name == "slashCommands"));
    assert!(report
        .sections
        .iter()
        .any(|section| section.name == "memoryFiles" && section.bytes == 4));

    assert_eq!(report.skills[0].name, "alpha");
    assert_eq!(report.skills[0].catalog_bytes, 5);
    assert_eq!(report.skills[0].origin, "project");
    assert_eq!(report.mcp[0].name, "files");
    let read = report
        .tools
        .iter()
        .find(|tool| tool.name == "Read")
        .unwrap();
    assert_eq!(read.calls, 1);
    assert_eq!(read.definition_bytes, 9);
    assert_eq!(read.result_bytes, 4);

    let transcript = |kind: SliceKind| {
        report
            .transcript
            .iter()
            .find(|slice| slice.kind == kind)
            .map(|slice| slice.bytes)
            .unwrap_or(0)
    };
    assert_eq!(transcript(SliceKind::User), 21);
    assert_eq!(transcript(SliceKind::Assistant), "partial".len() as i64);
    assert_eq!(transcript(SliceKind::Reasoning), "why".len() as i64);
    assert_eq!(report.turns[0].preview, "first second");
    assert_eq!(report.turns[0].user_bytes, 21);

    assert!(report.trajectory.iter().any(|entry| {
        entry.kind == "error" && entry.failed && entry.label.contains("message failed · boom")
    }));
    assert!(report
        .trajectory
        .iter()
        .any(|entry| entry.kind == "notice" && entry.label.contains("selection · skill alpha")));
    assert!(report
        .trajectory
        .iter()
        .any(|entry| entry.kind == "notice" && entry.label.contains("connector conn-1")));
    assert!(report.trajectory.iter().any(|entry| {
        entry.kind == "notice" && entry.label.contains("hook · PreToolUse") && entry.failed
    }));
    assert!(report
        .trajectory
        .iter()
        .any(|entry| entry.kind == "compaction"));
    assert!(
        report
            .trajectory
            .iter()
            .find(|entry| entry.kind == "tool")
            .unwrap()
            .failed
    );

    assert!(report
        .notes
        .iter()
        .any(|note| note.contains("Prompt tokens are derived")));
    assert!(report
        .notes
        .iter()
        .any(|note| note.contains("chat_model_preferences")));
    assert!(report
        .notes
        .iter()
        .any(|note| note.contains("Snapshot stats: 1 prompts")));
    assert!(report
        .notes
        .iter()
        .any(|note| note.contains("2 duplicate file reads")));
    assert!(report
        .notes
        .iter()
        .any(|note| note.contains("1 attachments are counted")));
}

#[test]
fn qoder_scan_keeps_archived_and_separates_sidechains() {
    let lab = Lab::new();
    lab.sqlite("qoder-ide/main.sqlite", support::QODER_TABLES);
    let snapshot = json!({"percentage": 0.2, "model": "qwen3-max"}).to_string();
    let insert = format!(
        "insert into chat_sessions (session_id, title, cwd, model, session_kind, origin_session_id,
            created_at, updated_at, archived, deleted_at) values
         ('shared-1', 'JSONL wins', '/work/repo', 'qwen3-coder', 'standard', null,
            1777629600000, 1777629605000, 0, null),
         ('archived-1', 'Archived', '/work/old', null, 'standard', null,
            1777629600000, 1777629605000, 1, null),
         ('deleted-1', 'Deleted', '/work/gone', null, 'standard', null,
            1777629600000, 1777629605000, 0, 1777629609000);
         insert into chat_session_context_usage (session_id, updated_at, snapshot_json) values
         ('shared-1', 1777629605000, '{snapshot}'),
         ('archived-1', 1777629605000, '{snapshot}'),
         ('deleted-1', 1777629605000, '{snapshot}');"
    );
    lab.sqlite("qoder-ide/main.sqlite", &[insert.as_str()]);
    lab.write_lines(
        "qoder/projects/-work-repo/shared-1.jsonl",
        &[
            json!({"type": "user", "sessionId": "shared-1", "cwd": "/work/repo",
                   "timestamp": "2026-05-01T09:00:01.000Z",
                   "message": {"role": "user", "content": "hello"}}),
            json!({"type": "assistant", "sessionId": "shared-1", "cwd": "/work/repo",
                   "isSidechain": true, "timestamp": "2026-05-01T09:00:02.000Z",
                   "message": {"id": "side", "role": "assistant", "content": [
                       {"type": "text", "text": "nested"}]}}),
        ],
    );
    lab.write_lines(
        "qoder/projects/-work-repo/side-1.jsonl",
        &[
            json!({"type": "assistant", "sessionId": "side-1", "isSidechain": true,
                 "timestamp": "2026-05-01T09:00:02.000Z",
                 "message": {"id": "only", "role": "assistant", "content": [
                     {"type": "text", "text": "sub only"}]}}),
        ],
    );

    let scan = LibraryScanner::scan(&lab.roots());
    let find = |id: &str| scan.sessions.iter().find(|session| session.id == id);

    assert!(
        !find("qoder-cli:shared-1")
            .expect("mixed transcript")
            .is_subagent
    );
    assert!(
        find("qoder-cli:side-1")
            .expect("sidechain transcript")
            .is_subagent
    );
    assert!(find("qoder-ide:shared-1").is_none());
    let archived = find("qoder-ide:archived-1").expect("archived row");
    assert_eq!(archived.model.as_deref(), Some("qwen3-max"));
    assert_eq!(archived.context_percent, Some(20.0));
    assert!(find("qoder-ide:deleted-1").is_none());
}

#[test]
fn only_a_skill_file_under_a_skills_folder_names_a_skill() {
    assert_eq!(
        skill_name("/repo/.claude/skills/but/SKILL.md").as_deref(),
        Some("but")
    );
    for other in [
        "/work/notes/SKILL.md",
        "/repo/skills/alpha/README.md",
        "/repo/skills/SKILL.md.bak",
    ] {
        assert_eq!(skill_name(other), None, "{other}");
    }
}
