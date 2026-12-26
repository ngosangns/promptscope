//! Figures checked by hand against made-up logs in the layout each agent writes
//! today. Every case here was wrong once.

mod support;

use promptscope_core::zstd::ZstdCommand;
use promptscope_core::{
    AgentSource, LibraryScanner, SessionAnalyzer, SessionRef, SessionReport, SliceKind,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use support::Lab;

fn standing(report: &SessionReport, kind: SliceKind) -> i64 {
    bytes(&report.standing, kind)
}

fn bytes(slices: &[promptscope_core::Slice], kind: SliceKind) -> i64 {
    slices
        .iter()
        .filter(|slice| slice.kind == kind)
        .map(|slice| slice.bytes)
        .sum()
}

fn scan(lab: &Lab) -> Vec<SessionRef> {
    LibraryScanner::scan(&lab.roots()).sessions
}

fn claude_row(kind: &str, session: &str, side: bool, message: Value) -> Value {
    json!({"type": kind, "sessionId": session, "isSidechain": side, "cwd": "/work/app",
           "timestamp": "2026-10-20T10:00:00.000Z", "message": message})
}

fn claude_reply(input: i64, cached: i64) -> Value {
    json!({"role": "assistant", "model": "claude-x", "content": [{"type": "text", "text": "ok"}],
           "usage": {"input_tokens": input, "cache_read_input_tokens": cached}})
}

/// Claude Code writes the parent's session id into every subagent transcript.
#[test]
fn a_claude_subagent_does_not_take_its_parents_place() {
    let lab = Lab::new();
    lab.write_lines(
        "claude/projects/p/parent.jsonl",
        &[
            claude_row("user", "parent", false, json!({"content": "main task"})),
            claude_row("assistant", "parent", false, claude_reply(10, 90_000)),
        ],
    );
    lab.write_lines(
        "claude/projects/p/parent/subagents/agent-a1.jsonl",
        &[
            claude_row("user", "parent", true, json!({"content": "side task"})),
            claude_row("assistant", "parent", true, claude_reply(5, 1_000)),
        ],
    );
    let mut found: Vec<(String, bool)> = scan(&lab)
        .into_iter()
        .map(|session| (session.id, session.is_subagent))
        .collect();
    found.sort();
    assert_eq!(
        found,
        [
            ("claude-code:agent-a1".to_string(), true),
            ("claude-code:parent".to_string(), false)
        ]
    );
}

/// Older versions wrote the subagent's rows into the main transcript.
#[test]
fn claude_sidechain_rows_do_not_hide_the_session_or_set_its_prompt_size() {
    let lab = Lab::new();
    lab.write_lines(
        "claude/projects/p/main.jsonl",
        &[
            claude_row("user", "main", false, json!({"content": "main task"})),
            claude_row("assistant", "main", false, claude_reply(10, 90_000)),
            claude_row("user", "main", true, json!({"content": "side task"})),
            claude_row("assistant", "main", true, claude_reply(5, 1_000)),
        ],
    );
    let all = scan(&lab);
    assert!(!all[0].is_subagent);
    assert_eq!(SessionAnalyzer::report(&all[0]).prompt_tokens, Some(90_010));
}

fn codex(lab: &Lab, rows: &[Value]) -> SessionRef {
    lab.write_lines("codex/sessions/2026/10/20/rollout-1.jsonl", rows);
    scan(lab).remove(0)
}

fn codex_meta(id: &str, instructions: Value) -> Value {
    json!({"timestamp": "2026-10-20T10:00:00.000Z", "type": "session_meta", "payload": {
        "id": id, "timestamp": "2026-10-20T10:00:00.000Z", "cwd": format!("/work/{id}"),
        "base_instructions": instructions}})
}

fn codex_user(parts: &[&str]) -> Value {
    let parts: Vec<Value> = parts
        .iter()
        .map(|text| json!({"type": "input_text", "text": text}))
        .collect();
    json!({"type": "response_item", "payload": {"type": "message", "role": "user", "content": parts}})
}

/// Codex records `base_instructions` as `{"text": …}`, and a forked rollout
/// carries its parent's `session_meta` after its own.
#[test]
fn codex_counts_its_own_instructions_once_and_keeps_its_own_id() {
    let lab = Lab::new();
    let own = codex(
        &lab,
        &[
            codex_meta("fork", json!({"text": "You are Codex."})),
            codex_meta("origin", json!({"text": "You are Codex."})),
            codex_user(&["fix it"]),
        ],
    );
    assert_eq!(
        (own.id.as_str(), own.cwd.as_str()),
        ("codex:fork", "/work/fork")
    );
    assert_eq!(
        standing(&SessionAnalyzer::report(&own), SliceKind::System),
        "You are Codex.".len() as i64
    );
}

/// AGENTS.md is a user message in the log, but not something the user said.
#[test]
fn codex_agents_md_is_rules_and_not_a_turn() {
    let lab = Lab::new();
    let agents =
        "# AGENTS.md instructions for /work/fork\n\n<INSTRUCTIONS>\nBe brief.\n</INSTRUCTIONS>";
    let context = "<environment_context>\n<cwd>/work</cwd>\n</environment_context>";
    let session = codex(
        &lab,
        &[
            codex_meta("one", json!({"text": "sys"})),
            codex_user(&[agents, context]),
            codex_user(&["fix it"]),
        ],
    );
    assert_eq!(session.title, "fix it");
    let report = SessionAnalyzer::report(&session);
    assert_eq!(report.turns.len(), 1);
    assert_eq!(standing(&report, SliceKind::Rules), agents.len() as i64);
    // What is left of the first message: the newline between the parts and the context.
    assert_eq!(
        bytes(&report.transcript, SliceKind::User),
        (1 + context.len() + "fix it".len()) as i64
    );
}

/// Pi reports fresh, read and written prefix apart. The first request of a
/// session writes nearly all of it.
#[test]
fn pi_prompt_size_includes_the_prefix_written_to_the_cache() {
    let lab = Lab::new();
    lab.write_lines(
        "pi/agent/sessions/w/s.jsonl",
        &[
            json!({"type": "session", "id": "s", "cwd": "/work", "timestamp": "2026-10-20T10:00:00.000Z"}),
            json!({"type": "message", "message": {"role": "user", "content": "hi"}}),
            json!({"type": "message", "message": {"role": "assistant",
                "content": [{"type": "text", "text": "ok"}],
                "usage": {"input": 3, "cacheRead": 0, "cacheWrite": 12_000, "output": 5, "totalTokens": 12_008}}}),
        ],
    );
    let session = scan(&lab).remove(0);
    let report = SessionAnalyzer::report(&session);
    assert_eq!(report.prompt_tokens, Some(12_003));
    assert_eq!(report.trajectory.last().unwrap().tokens, Some(12_003));
    assert_eq!(
        SessionAnalyzer::digest(&session).prompt_tokens,
        Some(12_003)
    );
}

fn pack(path: &Path, text: &str) -> PathBuf {
    std::fs::write(path, text).unwrap();
    let packed = PathBuf::from(format!("{}.zst", path.display()));
    let done = std::process::Command::new("zstd")
        .args(["-q", "-f", "--rm"])
        .arg(path)
        .arg("-o")
        .arg(&packed)
        .status()
        .expect("zstd is installed");
    assert!(done.success());
    packed
}

/// A few kilobytes on disk can hold gigabytes. Reading stops at the cap.
#[test]
fn a_compressed_log_is_read_up_to_a_cap() {
    let lab = Lab::new();
    let line = "a".repeat(999);
    let text = format!("{line}\n").repeat(3000);
    let packed = pack(&lab.path("big.jsonl"), &text);
    let whole = ZstdCommand::inflate(&packed, 3_000_000).unwrap();
    assert_eq!((whole.text.len(), whole.truncated), (3_000_000, false));
    let cut = ZstdCommand::inflate(&packed, 1_000_500).unwrap();
    assert!(cut.truncated);
    assert_eq!(cut.text.len(), 1_000_000, "whole lines only");
}

/// A frame still being written ends in the middle; what is complete counts.
#[test]
fn a_compressed_log_caught_in_a_write_shows_what_is_finished() {
    let lab = Lab::new();
    let mut rows = vec![codex_meta("one", json!({"text": "sys"}))];
    // Text that does not compress away, so half the file is about half the rows.
    let mut seed = 7u64;
    for _ in 0..6000 {
        let mut word = String::new();
        for _ in 0..8 {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            word.push_str(&format!("{seed:016x}"));
        }
        rows.push(codex_user(&[&word]));
    }
    let text = rows
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::create_dir_all(lab.path("codex/sessions/2026")).unwrap();
    let packed = pack(&lab.path("codex/sessions/2026/rollout-1.jsonl"), &text);
    let data = std::fs::read(&packed).unwrap();
    std::fs::write(&packed, &data[..data.len() * 3 / 4]).unwrap();
    let session = scan(&lab).remove(0);
    assert_eq!(session.id, "codex:one");
    let report = SessionAnalyzer::report(&session);
    assert!(
        report.turns.len() > 2000 && report.turns.len() < 6000,
        "{}",
        report.turns.len()
    );
    assert!(report.truncated);
    assert!(
        report
            .notes
            .iter()
            .any(|note| note.contains("still being written")),
        "{:?}",
        report.notes
    );
}

#[test]
fn a_file_that_is_not_compressed_data_is_refused() {
    let lab = Lab::new();
    let path = lab.write("x.jsonl.zst", "not zstd at all");
    assert!(ZstdCommand::inflate(&path, 1000).is_none());
    let _ = AgentSource::ALL;
}
