//! Conservation: random conversations written in each agent's log format, and
//! what the analyzer counts compared with what was written. No byte, call or
//! turn may be lost or counted twice.

mod support;

use promptscope_core::{AgentSource, SessionAnalyzer, SessionReport, SliceKind};
use proptest::prelude::*;
use serde_json::{json, Value};
use support::Lab;

#[derive(Clone, Debug)]
enum Step {
    Think(String),
    Text(String),
    Tool { out: String, failed: bool },
}

#[derive(Clone, Debug)]
struct Turn {
    user: String,
    steps: Vec<Step>,
}

fn word() -> impl Strategy<Value = String> {
    "[a-zé đ🦀]{0,12}".prop_map(|text| format!("w{text}w"))
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        word().prop_map(Step::Think),
        word().prop_map(Step::Text),
        (word(), any::<bool>()).prop_map(|(out, failed)| Step::Tool { out, failed }),
    ]
}

fn talk() -> impl Strategy<Value = Vec<Turn>> {
    prop::collection::vec(
        (word(), prop::collection::vec(step(), 0..6))
            .prop_map(|(user, steps)| Turn { user, steps }),
        1..5,
    )
}

const AT: &str = "2026-10-20T10:00:00.000Z";

/// What one format records of a conversation.
struct Format {
    source: AgentSource,
    thinking: bool,
    results: bool,
}

const FORMATS: [Format; 11] = [
    format(AgentSource::Grok, true, true),
    format(AgentSource::KiroIde, false, true),
    format(AgentSource::KiroCli, false, true),
    format(AgentSource::Omp, true, true),
    format(AgentSource::Pi, true, true),
    format(AgentSource::Devin, true, true),
    format(AgentSource::Dsh, true, true),
    format(AgentSource::ClaudeCode, true, true),
    format(AgentSource::Codex, true, true),
    format(AgentSource::Cursor, false, false),
    format(AgentSource::QoderCli, true, true),
];

const fn format(source: AgentSource, thinking: bool, results: bool) -> Format {
    Format {
        source,
        thinking,
        results,
    }
}

/// Writes the conversation and returns the locator, relative to the lab.
fn write(lab: &Lab, source: AgentSource, talk: &[Turn]) -> String {
    let mut rows: Vec<Value> = Vec::new();
    let mut call = 0usize;
    let mut next = || {
        call += 1;
        format!("c{call}")
    };
    match source {
        AgentSource::ClaudeCode | AgentSource::QoderCli => {
            let user = |content: Value| {
                json!({"type": "user", "timestamp": AT, "sessionId": "t", "cwd": "/work",
                       "message": {"role": "user", "content": content}})
            };
            for (at, turn) in talk.iter().enumerate() {
                rows.push(user(json!(turn.user)));
                for (step_at, step) in turn.steps.iter().enumerate() {
                    let id = next();
                    let block = match step {
                        Step::Think(text) => json!({"type": "thinking", "thinking": text}),
                        Step::Text(text) => json!({"type": "text", "text": text}),
                        Step::Tool { .. } => {
                            json!({"type": "tool_use", "id": id, "name": "Read", "input": {}})
                        }
                    };
                    rows.push(
                        json!({"type": "assistant", "timestamp": AT, "sessionId": "t",
                        "message": {"id": format!("m{at}-{step_at}"), "role": "assistant",
                                    "content": [block]}}),
                    );
                    if let Step::Tool { out, failed } = step {
                        rows.push(user(json!([{"type": "tool_result", "tool_use_id": id,
                                               "content": out, "is_error": failed}])));
                    }
                }
            }
            lab.write_lines("t.jsonl", &rows);
            "t.jsonl".into()
        }
        AgentSource::Codex => {
            let item = |payload: Value| json!({"timestamp": AT, "type": "response_item", "payload": payload});
            for turn in talk {
                rows.push(item(json!({"type": "message", "role": "user",
                    "content": [{"type": "input_text", "text": turn.user}]})));
                for step in &turn.steps {
                    match step {
                        Step::Think(text) => rows.push(item(json!({"type": "reasoning",
                            "summary": [{"type": "summary_text", "text": text}]}))),
                        Step::Text(text) => rows.push(item(json!({"type": "message",
                            "role": "assistant", "content": [{"type": "output_text", "text": text}]}))),
                        Step::Tool { out, .. } => {
                            let id = next();
                            rows.push(item(json!({"type": "function_call", "name": "Read",
                                "arguments": "{}", "call_id": id})));
                            rows.push(item(json!({"type": "function_call_output",
                                "call_id": id, "output": out})));
                        }
                    }
                }
            }
            lab.write_lines("rollout-t.jsonl", &rows);
            "rollout-t.jsonl".into()
        }
        AgentSource::Pi | AgentSource::Omp => {
            let message = |message: Value| json!({"type": "message", "message": message});
            for turn in talk {
                rows.push(message(json!({"role": "user",
                    "content": [{"type": "text", "text": turn.user}]})));
                for step in &turn.steps {
                    match step {
                        Step::Think(text) => rows.push(message(json!({"role": "assistant",
                            "content": [{"type": "thinking", "thinking": text}]}))),
                        Step::Text(text) => rows.push(message(json!({"role": "assistant",
                            "content": [{"type": "text", "text": text}]}))),
                        Step::Tool { out, failed } => {
                            let id = next();
                            rows.push(message(json!({"role": "assistant",
                                "content": [{"type": "toolCall", "id": id, "name": "Read", "arguments": {}}]})));
                            rows.push(message(json!({"role": "toolResult", "toolCallId": id,
                                "toolName": "Read", "isError": failed,
                                "content": [{"type": "text", "text": out}]})));
                        }
                    }
                }
            }
            lab.write_lines("t.jsonl", &rows);
            "t.jsonl".into()
        }
        AgentSource::Grok => {
            for turn in talk {
                rows.push(json!({"type": "user",
                    "content": format!("<user_query>{}</user_query>", turn.user)}));
                for step in &turn.steps {
                    match step {
                        Step::Think(text) => {
                            rows.push(json!({"type": "reasoning", "summary": text}))
                        }
                        Step::Text(text) => {
                            rows.push(json!({"type": "assistant", "content": text}))
                        }
                        Step::Tool { out, .. } => {
                            let id = next();
                            rows.push(json!({"type": "assistant", "content": "",
                                "tool_calls": [{"id": id, "name": "Read", "arguments": "{}"}]}));
                            rows.push(
                                json!({"type": "tool_result", "tool_call_id": id, "content": out}),
                            );
                        }
                    }
                }
            }
            lab.write_lines("t/chat_history.jsonl", &rows);
            "t".into()
        }
        AgentSource::KiroIde => {
            let row = |payload: Value| json!({"timestamp": AT, "payload": payload});
            for turn in talk {
                rows.push(row(json!({"type": "user", "content": turn.user})));
                for step in &turn.steps {
                    match step {
                        Step::Think(_) => {}
                        Step::Text(text) => {
                            rows.push(row(json!({"type": "assistant", "content": text})))
                        }
                        Step::Tool { out, failed } => {
                            let id = next();
                            rows.push(row(json!({"type": "tool_call", "toolCallId": id,
                                "toolName": "Read", "args": {}})));
                            rows.push(row(json!({"type": "tool_result", "toolCallId": id,
                                "content": out, "success": !failed})));
                        }
                    }
                }
            }
            lab.write_lines("t/messages.jsonl", &rows);
            "t".into()
        }
        AgentSource::KiroCli => {
            let row =
                |kind: &str, data: Value| json!({"version": "v1", "kind": kind, "data": data});
            for turn in talk {
                rows.push(row(
                    "Prompt",
                    json!({"content": [{"kind": "text", "data": turn.user}]}),
                ));
                for step in &turn.steps {
                    match step {
                        Step::Think(_) => {}
                        Step::Text(text) => rows.push(row(
                            "AssistantMessage",
                            json!({"content": [{"kind": "text", "data": text}]}),
                        )),
                        Step::Tool { out, .. } => {
                            let id = next();
                            rows.push(row(
                                "AssistantMessage",
                                json!({"content": [{"kind": "toolUse",
                                    "data": {"toolUseId": id, "name": "Read", "input": {}}}]}),
                            ));
                            let mut results = serde_json::Map::new();
                            results.insert(id, json!({"result": out}));
                            rows.push(row("ToolResults", json!({"results": results})));
                        }
                    }
                }
            }
            lab.write_json("t.json", &json!({"session_id": "t"}));
            lab.write_lines("t.jsonl", &rows);
            "t.json".into()
        }
        AgentSource::Devin => {
            let mut steps: Vec<Value> = Vec::new();
            for turn in talk {
                steps.push(json!({"source": "user", "message": turn.user, "timestamp": AT}));
                for step in &turn.steps {
                    steps.push(match step {
                        Step::Think(text) => {
                            json!({"source": "agent", "message": "", "reasoning_content": text})
                        }
                        Step::Text(text) => json!({"source": "agent", "message": text}),
                        Step::Tool { out, .. } => {
                            let id = next();
                            json!({"source": "agent", "message": "",
                                "tool_calls": [{"tool_call_id": id, "function_name": "Read", "arguments": {}}],
                                "observation": {"results": [{"source_call_id": id, "content": out}]}})
                        }
                    });
                }
            }
            lab.write_json("t.json", &json!({"session_id": "t", "steps": steps}));
            "t.json".into()
        }
        AgentSource::Dsh => {
            rows.push(json!({"type": "session", "version": 4, "id": "t"}));
            for turn in talk {
                rows.push(json!({"type": "turn/start", "data": {}}));
                rows.push(
                    json!({"type": "user/message", "data": {"source": {"kind": "user"},
                    "content": [{"type": "text", "text": turn.user}]}}),
                );
                for step in &turn.steps {
                    let reply = |part: Value| {
                        json!({"type": "assistant/message",
                               "data": {"message": {"content": [part]}}})
                    };
                    match step {
                        Step::Think(text) => {
                            rows.push(reply(json!({"type": "reasoning", "text": text})))
                        }
                        Step::Text(text) => rows.push(reply(json!({"type": "text", "text": text}))),
                        Step::Tool { out, failed } => {
                            let id = next();
                            rows.push(json!({"type": "tool/call",
                                "data": {"callId": id, "name": "Read", "arguments": "{}"}}));
                            rows.push(json!({"type": "tool/result", "data": {"message":
                                {"toolCallId": id, "isError": failed,
                                 "content": [{"type": "text", "text": out}]}}}));
                        }
                    }
                }
            }
            lab.write_lines("session.v4.jsonl", &rows);
            "session.v4.jsonl".into()
        }
        AgentSource::Cursor => {
            for turn in talk {
                rows.push(json!({"role": "user", "message":
                    {"content": [{"type": "text", "text": turn.user}]}}));
                for step in &turn.steps {
                    let block = match step {
                        Step::Think(_) => continue,
                        Step::Text(text) => json!({"type": "text", "text": text}),
                        Step::Tool { .. } => {
                            json!({"type": "tool_use", "name": "Read", "input": {}})
                        }
                    };
                    rows.push(json!({"role": "assistant", "message": {"content": [block]}}));
                }
            }
            lab.write_lines("t.jsonl", &rows);
            "t.jsonl".into()
        }
        AgentSource::QoderIde => unreachable!("SQLite, covered in analyzers.rs"),
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Count {
    user: i64,
    assistant: i64,
    reasoning: i64,
    results: i64,
    calls: i64,
    tool_results: i64,
    /// `(user bytes, reply bytes)` of each turn.
    turns: Vec<(i64, i64)>,
    heaviest: Option<i64>,
    events: i64,
}

fn written(format: &Format, talk: &[Turn]) -> Count {
    let mut count = Count::default();
    for turn in talk {
        let mut user = turn.user.len() as i64;
        if format.source == AgentSource::Grok {
            user += "<user_query></user_query>".len() as i64;
        }
        let mut reply = 0;
        count.user += user;
        count.events += 1;
        for step in &turn.steps {
            match step {
                Step::Think(text) => {
                    if format.thinking {
                        count.reasoning += text.len() as i64;
                        reply += text.len() as i64;
                        count.events += 1;
                    }
                }
                Step::Text(text) => {
                    count.assistant += text.len() as i64;
                    reply += text.len() as i64;
                    count.events += 1;
                }
                Step::Tool { out, .. } => {
                    count.calls += 1;
                    count.events += 1;
                    if format.results {
                        let size = out.len() as i64;
                        count.results += size;
                        reply += size;
                        count.heaviest = count.heaviest.max(Some(size));
                    }
                }
            }
        }
        count.tool_results = count.results;
        count.turns.push((user, reply));
    }
    count
}

fn counted(format: &Format, report: &SessionReport) -> Count {
    let slice = |kind: SliceKind| {
        report
            .transcript
            .iter()
            .filter(|slice| slice.kind == kind)
            .map(|slice| slice.bytes)
            .sum::<i64>()
    };
    Count {
        user: slice(SliceKind::User),
        assistant: slice(SliceKind::Assistant),
        reasoning: if format.thinking {
            slice(SliceKind::Reasoning)
        } else {
            0
        },
        results: slice(SliceKind::ToolResult),
        calls: report.tools.iter().map(|tool| tool.calls).sum(),
        tool_results: report.tools.iter().map(|tool| tool.result_bytes).sum(),
        turns: report
            .turns
            .iter()
            .map(|turn| (turn.user_bytes, turn.reply_bytes))
            .collect(),
        heaviest: report.heavy.first().map(|item| item.bytes),
        events: report
            .trajectory
            .iter()
            .filter(|entry| {
                matches!(
                    entry.kind.as_str(),
                    "user" | "assistant" | "reasoning" | "tool"
                )
            })
            .count() as i64,
    }
}

fn check(format: &Format, talk: &[Turn]) -> Result<(), TestCaseError> {
    let lab = Lab::new();
    let locator = write(&lab, format.source, talk);
    let report = SessionAnalyzer::report(&lab.reference(format.source, &locator));
    prop_assert_eq!(
        counted(format, &report),
        written(format, talk),
        "{}",
        format.source.raw()
    );
    prop_assert!(!report.truncated);
    for (at, entry) in report.trajectory.iter().enumerate() {
        prop_assert!(entry.index == at, "{}: index", format.source.raw());
    }
    let digest = SessionAnalyzer::digest(&lab.reference(format.source, &locator));
    prop_assert_eq!(digest.standing, report.standing);
    Ok(())
}

fn config() -> ProptestConfig {
    let deep = std::env::var_os("FORMAL_DEEP").is_some();
    ProptestConfig {
        cases: if deep { 2000 } else { 48 },
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

macro_rules! conserves {
    ($($name:ident: $at:expr,)*) => {
        proptest! {
            #![proptest_config(config())]
            $(
                #[test]
                fn $name(talk in talk()) {
                    check(&FORMATS[$at], &talk)?;
                }
            )*
        }
    };
}

conserves! {
    grok_counts_what_was_written: 0,
    kiro_ide_counts_what_was_written: 1,
    kiro_cli_counts_what_was_written: 2,
    omp_counts_what_was_written: 3,
    pi_counts_what_was_written: 4,
    devin_counts_what_was_written: 5,
    dsh_counts_what_was_written: 6,
    claude_counts_what_was_written: 7,
    codex_counts_what_was_written: 8,
    cursor_counts_what_was_written: 9,
    qoder_cli_counts_what_was_written: 10,
}
