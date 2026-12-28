//! The CLI contract: commands, flags, text, JSON, exit codes, and the embedded
//! schemas. Every fixture lives in a temp directory; no test reads a real home.

mod support;

use promptscope_core::assets::{EmbeddedSchemas, EmbeddedSkill};
use promptscope_core::{
    run_watch, Action, PromptscopeDispatch, PromptscopeEnvironment, WatchOptions,
};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::Path;
use support::{schemas_dir, Lab};

const VERSION: &str = "0.0.0-dev";
const SECRET: &str = "zz-transcript-secret";

fn run(environment: &PromptscopeEnvironment, args: &[&str]) -> (i32, String, String) {
    let argv: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    match PromptscopeDispatch::dispatch(&argv, VERSION, environment) {
        Action::Exit {
            code,
            stdout,
            stderr,
        } => (code, stdout, stderr),
        Action::Update(_) => panic!("{args:?} reached the updater"),
        Action::Watch(_) => panic!("{args:?} reached the live watcher"),
    }
}

fn watch_options(environment: &PromptscopeEnvironment, args: &[&str]) -> WatchOptions {
    let argv: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    match PromptscopeDispatch::dispatch(&argv, VERSION, environment) {
        Action::Watch(options) => *options,
        other => panic!("{args:?} did not reach the watcher: {other:?}"),
    }
}

fn watch_once(environment: &PromptscopeEnvironment, args: &[&str]) -> String {
    let options = watch_options(environment, args);
    let mut out = Vec::new();
    assert_eq!(run_watch(&options, &mut out), 0, "{args:?}");
    String::from_utf8(out).expect("utf-8 snapshot")
}

fn run_ok(environment: &PromptscopeEnvironment, args: &[&str]) -> String {
    let (code, stdout, stderr) = run(environment, args);
    assert_eq!(code, 0, "{args:?}: {stderr}{stdout}");
    assert_eq!(stderr, "", "{args:?}");
    stdout
}

fn object(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|error| panic!("not JSON ({error}): {text}"))
}

fn validate(name: &str, value: &Value) {
    let directory = schemas_dir();
    let schema = EmbeddedSchemas::text(name).unwrap_or_else(|| panic!("missing schema {name}"));
    support::schema::validate(value, schema, &directory)
        .unwrap_or_else(|error| panic!("{name}: {error}"));
}

fn ids(list: &Value) -> Vec<String> {
    list["sessions"]
        .as_array()
        .expect("sessions array")
        .iter()
        .map(|row| row["id"].as_str().expect("session id").to_string())
        .collect()
}

fn sorted(values: Vec<String>) -> Vec<String> {
    let set: BTreeSet<String> = values.into_iter().collect();
    set.into_iter().collect()
}

/// Seven sessions across six providers, one empty Kiro CLI sidecar, and one
/// `/tmp` Grok session. `now` is fixed so `--since` stays deterministic.
fn library() -> (Lab, PromptscopeEnvironment) {
    let lab = Lab::new();

    let grok = "grok/sessions/group/g1";
    lab.write_json(
        &format!("{grok}/summary.json"),
        &json!({
            "generated_title": "Grok title",
            "created_at": "2026-10-20T00:00:00Z",
            "updated_at": "2026-10-21T00:00:00Z",
            "current_model_id": "grok-test",
            "agent_name": "builder",
            "info": {"id": "g1", "cwd": "/work/grok"},
        }),
    );
    lab.write(
        &format!("{grok}/system_prompt.txt"),
        "You are a test agent.\n",
    );
    lab.write_json(
        &format!("{grok}/tool_definitions.json"),
        &json!([
            {"type": "function", "function": {"name": "zeta", "description": "z"}},
            {"type": "function", "function": {"name": "alpha", "description": "aa"}},
        ]),
    );
    lab.write_lines(
        &format!("{grok}/chat_history.jsonl"),
        &[
            json!({"type": "system", "content": "You are a test agent.\n"}),
            json!({"type": "user", "content": format!("<user_query>{SECRET}</user_query>")}),
        ],
    );

    lab.write_json(
        "grok/sessions/group/gt/summary.json",
        &json!({
            "generated_title": "Temp title",
            "updated_at": "2026-10-22T00:00:00Z",
            "info": {"id": "gt", "cwd": "/tmp/scratch"},
        }),
    );
    lab.write_lines(
        "grok/sessions/group/gt/chat_history.jsonl",
        &[json!({"type": "user", "content": "<user_query>temp scratch</user_query>"})],
    );

    lab.write_lines(
        "pi/agent/sessions/proj/p1.jsonl",
        &[
            json!({"type": "session", "id": "p1", "timestamp": "2026-10-19T00:00:00Z", "cwd": "/work/pi"}),
            json!({"type": "message", "message": {"role": "user", "content": [{"type": "text", "text": "read pi skill"}]}}),
            json!({"type": "message", "message": {"role": "assistant",
                "content": [{"type": "text", "text": "done"}],
                "usage": {"input": 100, "cacheRead": 50, "output": 10, "totalTokens": 160}}}),
        ],
    );
    lab.write_lines(
        "pi/agent/sessions/proj/child/psub.jsonl",
        &[
            json!({"type": "session", "id": "psub", "timestamp": "2026-10-19T00:01:00Z", "cwd": "/work/pi"}),
            json!({"type": "message", "message": {"role": "user", "content": [{"type": "text", "text": "sub task"}]}}),
        ],
    );

    lab.write_lines(
        "claude/projects/-work-claude/abcdef.jsonl",
        &[
            json!({"type": "summary", "summary": "Claude title"}),
            json!({"type": "user", "timestamp": "2026-10-18T10:00:00.000Z", "sessionId": "c1", "cwd": "/work/claude",
                   "message": {"role": "user", "content": "hello claude"}}),
            json!({"type": "assistant", "timestamp": "2026-10-18T10:00:01.000Z", "sessionId": "c1", "cwd": "/work/claude",
                   "message": {"role": "assistant", "model": "claude-sonnet-4-5",
                       "usage": {"input_tokens": 10, "cache_read_input_tokens": 90},
                       "content": [{"type": "text", "text": "hi"}]}}),
        ],
    );

    lab.write_lines(
        "codex/sessions/2026/10/20/rollout-x.jsonl",
        &[
            json!({"timestamp": "2026-10-17T09:00:00.000Z", "type": "session_meta", "payload": {
                "id": "x1", "timestamp": "2026-10-17T09:00:00.000Z", "cwd": "/work/codex",
                "model": "gpt-5-codex", "instructions": "You are Codex."}}),
            json!({"timestamp": "2026-10-17T09:00:01.000Z", "type": "response_item", "payload": {
                "type": "message", "role": "user", "content": [{"type": "input_text", "text": "hello codex"}]}}),
            json!({"timestamp": "2026-10-17T09:00:02.000Z", "type": "response_item", "payload": {
                "type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "hi"}]}}),
        ],
    );

    lab.write_lines(
        "cursor/projects/Users-me-app/agent-transcripts/u1/u1.jsonl",
        &[
            json!({"role": "user", "message": {"content": [{"type": "text", "text": "hello cursor"}]}}),
            json!({"role": "assistant", "message": {"content": [{"type": "text", "text": "hi"}]}}),
        ],
    );

    lab.write("kiro/sessions/cli/empty.json", "{}");

    let mut environment = lab.env();
    environment.now = chrono::DateTime::parse_from_rfc3339("2026-10-23T00:00:00Z")
        .expect("fixed clock")
        .with_timezone(&chrono::Utc);
    (lab, environment)
}

#[test]
fn version_and_schema() {
    let (_lab, environment) = library();
    let line = format!("promptscope {VERSION}\n");
    assert_eq!(run_ok(&environment, &["version"]), line);
    assert_eq!(run_ok(&environment, &["--version"]), line);
    assert_eq!(run_ok(&environment, &["-V"]), line);
    assert_eq!(
        run_ok(&environment, &["--version", "--json"]),
        line,
        "the legacy flag stays text"
    );

    let version = object(&run_ok(&environment, &["version", "--json"]));
    validate("version", &version);
    assert_eq!(version["name"], "promptscope");
    assert_eq!(version["version"], VERSION);
    assert_eq!(version["schemaVersion"], 1);
    assert!(version["commit"].is_null());

    let listing = concat!(
        "sessions list  R  lists sessions on this machine\n",
        "sessions show  R  shows one session and its summary\n",
        "scan  R  counts sessions per source\n",
        "report  R  measures one session\n",
        "watch  R  streams live session snapshots\n",
        "update  M  downloads and installs the latest release\n",
        "skill install  M  writes the promptscope skill\n",
        "skill check  R  compares the installed skill with this binary\n",
        "api  R  prints the machine-readable agent API\n",
        "version  R  prints the version and schema version\n",
        "schema  R  prints command schemas\n",
    );
    assert_eq!(run_ok(&environment, &["schema"]), listing);
    assert_eq!(
        run_ok(&environment, &["schema", "report"]),
        "report  R  measures one session\n"
    );

    let catalog = object(&run_ok(&environment, &["schema", "--json"]));
    validate("schema", &catalog);
    let commands = catalog["commands"].as_object().expect("commands");
    assert_eq!(
        commands.keys().cloned().collect::<BTreeSet<_>>(),
        [
            "sessions list",
            "sessions show",
            "scan",
            "report",
            "watch",
            "update",
            "skill install",
            "skill check",
            "api",
            "version",
            "schema",
        ]
        .into_iter()
        .map(str::to_string)
        .collect::<BTreeSet<_>>()
    );
    for (name, file) in [
        ("sessions list", "sessions-list"),
        ("sessions show", "sessions-show"),
        ("scan", "scan"),
        ("report", "report"),
        ("watch", "watch"),
        ("update", "update"),
        ("skill install", "skill-install"),
        ("skill check", "skill-check"),
        ("api", "api"),
        ("version", "version"),
        ("schema", "schema"),
    ] {
        let entry = &commands[name];
        assert_eq!(
            entry["output"],
            object(EmbeddedSchemas::text(file).expect("embedded schema")),
            "{name} output schema"
        );
    }
    assert_eq!(commands["skill install"]["mutates"], true);
    assert_eq!(commands["skill install"]["destructive"], false);
    assert_eq!(
        commands["update"]["flags"],
        json!(["--check", "--json", "--force", "--replace-running-app"])
    );
    assert_eq!(commands["api"]["flags"], json!(["--json", "--provider"]));
    assert_eq!(
        commands["watch"]["flags"],
        json!(["--json", "--interval", "--since", "--once"])
    );
    assert_eq!(
        catalog["error"],
        object(EmbeddedSchemas::text("error").unwrap())
    );

    let one = object(&run_ok(&environment, &["schema", "report", "--json"]));
    assert_eq!(
        one.as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<BTreeSet<_>>(),
        ["summary", "mutates", "destructive", "flags", "output"]
            .into_iter()
            .map(str::to_string)
            .collect::<BTreeSet<_>>()
    );
    let schema_root = object(EmbeddedSchemas::text("schema").unwrap());
    support::schema::validate_with_root(
        &one,
        &schema_root["$defs"]["command"],
        &schema_root,
        &schemas_dir(),
    )
    .expect("command entry");

    let flagged = object(&run_ok(&environment, &["schema", "--json", "version"]));
    let version_output = &flagged["output"];
    support::schema::validate_with_root(&version, version_output, version_output, &schemas_dir())
        .expect("version output schema");
}

#[test]
fn scan_text_and_json() {
    let (_lab, environment) = library();
    let text = run_ok(&environment, &["scan"]);
    assert_eq!(
        text,
        concat!(
            "sessions 7\n",
            "  Grok 2\n",
            "  Kiro 0\n",
            "  Kiro CLI 0\n",
            "  OMP 0\n",
            "  Pi 2\n",
            "  Devin 0\n",
            "  DSH 0\n",
            "  Claude Code 1\n",
            "  Codex 1\n",
            "  Cursor 1\n",
            "  Qoder IDE 0\n",
            "  Qoder CLI 0\n",
            "empty cli skipped 1\n",
        )
    );
    assert!(!text.contains(SECRET));

    let scan = object(&run_ok(&environment, &["scan", "--json"]));
    validate("scan", &scan);
    assert_eq!(scan["sessions"], 7);
    assert_eq!(scan["skippedEmptyCli"], 1);
    assert_eq!(scan["notes"], json!([]));
    let by_source = scan["bySource"].as_object().expect("bySource");
    assert_eq!(by_source.len(), 12);
    assert_eq!(by_source["grok"], 2);
    assert_eq!(by_source["pi"], 2);
    assert_eq!(by_source["claude-code"], 1);
    assert_eq!(by_source["codex"], 1);
    assert_eq!(by_source["cursor"], 1);
    assert_eq!(by_source["kiro-cli"], 0);
}

#[test]
fn sessions_list_filters_and_text() {
    let (_lab, environment) = library();
    let plain = run_ok(&environment, &["sessions", "list"]);
    let lines: Vec<&str> = plain.lines().collect();
    assert_eq!(lines.len(), 5);
    assert!(lines.iter().all(|line| line.split('\t').count() == 6));
    assert!(!plain.contains(SECRET));
    assert!(!plain.contains("pi:psub"));
    assert!(!plain.contains("grok:gt"));

    let all = object(&run_ok(
        &environment,
        &[
            "sessions",
            "list",
            "--json",
            "--include-subagents",
            "--include-temporary",
        ],
    ));
    validate("sessions-list", &all);
    assert_eq!(
        sorted(ids(&all)),
        [
            "claude-code:c1",
            "codex:x1",
            "cursor:u1",
            "grok:g1",
            "grok:gt",
            "pi:p1",
            "pi:psub"
        ]
    );
    assert!(!all.to_string().contains(SECRET));
    for row in all["sessions"].as_array().unwrap() {
        assert!(row["title"].is_string());
    }

    let default_rows = object(&run_ok(&environment, &["sessions", "list", "--json"]));
    assert_eq!(
        sorted(ids(&default_rows)),
        [
            "claude-code:c1",
            "codex:x1",
            "cursor:u1",
            "grok:g1",
            "pi:p1"
        ]
    );

    let one = object(&run_ok(
        &environment,
        &[
            "sessions", "list", "--limit", "1", "--source", "grok", "--json",
        ],
    ));
    assert_eq!(ids(&one), ["grok:g1"]);

    let pi = object(&run_ok(
        &environment,
        &["sessions", "list", "--source", "pi", "--json"],
    ));
    assert_eq!(ids(&pi), ["pi:p1"]);
    let cwd = object(&run_ok(
        &environment,
        &[
            "sessions",
            "list",
            "--cwd",
            "/work/pi",
            "--json",
            "--include-subagents",
        ],
    ));
    assert_eq!(sorted(ids(&cwd)), ["pi:p1", "pi:psub"]);

    let query = object(&run_ok(
        &environment,
        &["sessions", "list", "--query", "gRoK tItLe", "--json"],
    ));
    assert_eq!(ids(&query), ["grok:g1"]);
    let missed = object(&run_ok(
        &environment,
        &[
            "sessions",
            "list",
            "--query",
            SECRET,
            "--json",
            "--include-subagents",
            "--include-temporary",
        ],
    ));
    assert_eq!(missed["sessions"], json!([]));

    let since = object(&run_ok(
        &environment,
        &[
            "sessions",
            "list",
            "--since",
            "1d",
            "--source",
            "grok",
            "--include-temporary",
            "--json",
        ],
    ));
    assert_eq!(ids(&since), ["grok:gt"]);
    let since2 = object(&run_ok(
        &environment,
        &[
            "sessions",
            "list",
            "--since",
            "2d",
            "--source",
            "grok",
            "--include-temporary",
            "--json",
        ],
    ));
    assert_eq!(ids(&since2), ["grok:gt", "grok:g1"]);

    let grok_models = object(&run_ok(
        &environment,
        &["sessions", "list", "--source", "grok", "--json"],
    ));
    let grok = &grok_models["sessions"][0];
    assert_eq!(grok["model"], "grok-test");
    assert_eq!(grok["agent"], "builder");
    assert_eq!(grok["source"], "grok");
    assert_eq!(grok["id"], "grok:g1");

    let claude = object(&run_ok(
        &environment,
        &["sessions", "list", "--source", "claude-code", "--json"],
    ));
    assert_eq!(claude["sessions"][0]["model"], "claude-sonnet-4-5");
    assert_eq!(claude["sessions"][0]["title"], "Claude title");
    let codex = object(&run_ok(
        &environment,
        &["sessions", "list", "--source", "codex", "--json"],
    ));
    assert_eq!(codex["sessions"][0]["model"], "gpt-5-codex");
    let cursor = object(&run_ok(
        &environment,
        &["sessions", "list", "--source", "cursor", "--json"],
    ));
    assert_eq!(cursor["sessions"][0]["title"], "hello cursor");
    assert_eq!(cursor["sessions"][0]["cwd"], "/Users/me/app");

    let empty = object(&run_ok(
        &environment,
        &["sessions", "list", "--query", "nothing matches", "--json"],
    ));
    assert_eq!(empty["sessions"], json!([]));
    assert_eq!(
        run_ok(
            &environment,
            &["sessions", "list", "--query", "nothing matches"]
        ),
        ""
    );
}

#[test]
fn sessions_show() {
    let (_lab, environment) = library();
    let shown = run_ok(&environment, &["sessions", "show", "grok:g1", "--json"]);
    let show = object(&shown);
    validate("sessions-show", &show);
    let session = &show["session"];
    assert_eq!(session["id"], "grok:g1");
    assert_eq!(session["title"], "Grok title");
    assert_eq!(session["cwd"], "/work/grok");
    let summary = &show["summary"];
    assert_eq!(
        summary["estimatedTokens"].as_i64(),
        summary["standingBytes"].as_i64().map(|bytes| bytes / 4)
    );
    assert!(summary["standingBytes"].as_i64().unwrap() > 0);
    assert!(!shown.contains(SECRET));

    let text = run_ok(&environment, &["sessions", "show", "grok:g1"]);
    assert!(text.starts_with("grok:g1\t"));
    assert!(text.contains("Grok title"));
    assert!(!text.contains(SECRET));

    let missing = run(
        &environment,
        &["sessions", "show", "grok:missing", "--json"],
    );
    assert_eq!(missing.0, 3);
    assert_eq!(missing.2, "");
    let error = object(&missing.1);
    validate("error", &error);
    assert_eq!(error["error"]["code"], "unavailable");
    assert_eq!(error["error"]["exit"], 3);

    let usage = run(&environment, &["sessions", "show"]);
    assert_eq!(usage.0, 2);
}

#[test]
fn report_flags() {
    let (lab, environment) = library();
    let grok = lab.path("grok/sessions/group/g1");
    let full_text = run_ok(&environment, &["report", "grok:g1", "--json"]);
    let full = object(&full_text);
    validate("report", &full);
    assert!(full_text.contains(SECRET));
    let keys: BTreeSet<String> = full.as_object().unwrap().keys().cloned().collect();
    assert_eq!(
        keys,
        [
            "standing",
            "transcript",
            "sections",
            "skills",
            "mcp",
            "tools",
            "turns",
            "heavy",
            "steering",
            "notes",
            "contextPercent",
            "contextWindow",
            "promptTokens",
            "truncated",
            "entries",
        ]
        .into_iter()
        .map(str::to_string)
        .collect::<BTreeSet<_>>()
    );
    assert_eq!(full["truncated"], false);
    assert!(!full["entries"].as_array().unwrap().is_empty());
    assert!(full["standing"]
        .as_array()
        .unwrap()
        .iter()
        .any(|slice| slice["kind"] == "system"));

    let by_path = object(&run_ok(
        &environment,
        &["report", "grok", grok.to_str().unwrap(), "--json"],
    ));
    assert_eq!(full, by_path, "id and path agree on the payload");

    let redacted_text = run_ok(&environment, &["report", "grok:g1", "--no-text", "--json"]);
    let redacted = object(&redacted_text);
    validate("report-redacted", &redacted);
    assert!(!redacted_text.contains(SECRET));
    assert!(!redacted_text.contains("Grok title") && !redacted_text.contains("test agent"));
    for entry in redacted["entries"].as_array().unwrap() {
        assert!(entry["label"].is_null());
    }
    for turn in redacted["turns"].as_array().unwrap() {
        assert!(turn["preview"].is_null());
    }
    assert_eq!(
        redacted["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["alpha", "zeta"]
    );

    let summary_text = run_ok(&environment, &["report", "grok:g1", "--summary", "--json"]);
    let summary = object(&summary_text);
    validate("report-summary", &summary);
    assert!(!summary_text.contains(SECRET));
    assert_eq!(
        summary["estimatedTokens"].as_i64(),
        summary["standingBytes"].as_i64().map(|bytes| bytes / 4)
    );

    let section = object(&run_ok(
        &environment,
        &[
            "report",
            "grok:g1",
            "--section",
            "notes,standing",
            "--section",
            "notes",
            "--json",
        ],
    ));
    validate("report-section", &section);
    assert_eq!(
        section
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<BTreeSet<_>>(),
        ["notes", "standing"]
            .into_iter()
            .map(str::to_string)
            .collect::<BTreeSet<_>>()
    );

    let full_size = full_text.trim_end().len();
    let fitted_text = run_ok(
        &environment,
        &["report", "grok:g1", "--json", "--max-bytes", "400"],
    );
    let fitted = object(&fitted_text);
    validate("report", &fitted);
    assert_eq!(fitted["truncated"], true);
    assert!(fitted_text.trim_end().len() <= 400, "{}", fitted_text.len());
    assert!(full_size > 400);

    let plain = run_ok(&environment, &["report", "grok:g1"]);
    assert!(!plain.starts_with('{'));
    assert!(plain.contains("Grok title"));

    let claude_path = lab.path("claude/projects/-work-claude/abcdef.jsonl");
    let claude = object(&run_ok(
        &environment,
        &[
            "report",
            "claude-code",
            claude_path.to_str().unwrap(),
            "--json",
        ],
    ));
    validate("report", &claude);
    assert_eq!(claude["promptTokens"], 100, "input + cache read");

    let codex_path = lab.path("codex/sessions/2026/10/20/rollout-x.jsonl");
    let codex = object(&run_ok(
        &environment,
        &["report", "codex", codex_path.to_str().unwrap(), "--json"],
    ));
    validate("report", &codex);
    assert!(codex["standing"]
        .as_array()
        .unwrap()
        .iter()
        .any(|slice| slice["kind"] == "system"));

    let cursor_path = lab.path("cursor/projects/Users-me-app/agent-transcripts/u1/u1.jsonl");
    let cursor = object(&run_ok(
        &environment,
        &["report", "cursor", cursor_path.to_str().unwrap(), "--json"],
    ));
    validate("report", &cursor);
    assert!(cursor["promptTokens"].is_null());
    assert!(cursor["contextWindow"].is_null());
}

#[test]
fn report_errors() {
    let (lab, environment) = library();
    let missing = std::env::temp_dir().join("promptscope-does-not-exist.json");
    let by_file = run(
        &environment,
        &["report", "devin", missing.to_str().unwrap(), "--json"],
    );
    assert_eq!(by_file.0, 3);
    let error = object(&by_file.1);
    validate("error", &error);
    assert_eq!(error["error"]["code"], "unavailable");

    let text = run(
        &environment,
        &["report", "grok", "/tmp/promptscope-does-not-exist"],
    );
    assert_eq!(text.0, 3);
    assert_eq!(text.1, "");
    assert!(text.2.starts_with("promptscope: session file not found:"));

    let bad = lab.write(
        "claude/projects/-work-claude/bad.jsonl",
        "this is not json\n",
    );
    let protocol = run(
        &environment,
        &["report", "claude-code", bad.to_str().unwrap(), "--json"],
    );
    assert_eq!(protocol.0, 4);
    let error = object(&protocol.1);
    validate("error", &error);
    assert_eq!(error["error"]["code"], "protocol");

    let missing_id = run(&environment, &["report", "grok:missing", "--json"]);
    assert_eq!(missing_id.0, 3);
    let invalid = run(&environment, &["report", "nope:x", "--json"]);
    assert_eq!(invalid.0, 2);
    assert_eq!(object(&invalid.1)["error"]["code"], "usage");

    let both = run(
        &environment,
        &[
            "report",
            "grok:g1",
            "--summary",
            "--section",
            "tools",
            "--json",
        ],
    );
    assert_eq!(both.0, 2);
    let unknown = run(&environment, &["report", "grok:g1", "--section", "nope"]);
    assert_eq!(unknown.0, 2);
    assert!(unknown.2.contains("unknown section: nope"));
    let bad_bytes = run(&environment, &["report", "grok:g1", "--max-bytes", "0"]);
    assert_eq!(bad_bytes.0, 2);

    let usage = run(&environment, &["report"]);
    assert_eq!(usage.0, 2);
    assert_eq!(usage.1, "");
    assert!(usage.2.starts_with("promptscope: missing session"));
}

#[test]
fn skill_install_and_check() {
    let (lab, environment) = library();
    let dest = lab.path("skill-dest");

    let dry = object(&run_ok(
        &environment,
        &[
            "skill",
            "install",
            "--dest",
            dest.to_str().unwrap(),
            "--dry-run",
            "--json",
        ],
    ));
    validate("skill-install", &dry);
    assert_eq!(dry["dryRun"], true);
    assert!(!dest.exists());

    let installed = object(&run_ok(
        &environment,
        &[
            "skill",
            "install",
            "--dest",
            dest.to_str().unwrap(),
            "--json",
        ],
    ));
    validate("skill-install", &installed);
    assert_eq!(installed["dryRun"], false);
    assert_eq!(installed["files"], json!(["SKILL.md"]));
    let on_disk = std::fs::read_to_string(dest.join("SKILL.md")).expect("installed skill");
    assert_eq!(on_disk, EmbeddedSkill::SKILL);

    let check = object(&run_ok(
        &environment,
        &["skill", "check", "--dest", dest.to_str().unwrap(), "--json"],
    ));
    validate("skill-check", &check);
    assert_eq!(check["inSync"], true);

    std::fs::write(dest.join("SKILL.md"), "drift\n").expect("drift");
    std::fs::write(dest.join("extra.txt"), "extra\n").expect("extra");
    let drift = run(
        &environment,
        &["skill", "check", "--dest", dest.to_str().unwrap(), "--json"],
    );
    assert_eq!(drift.0, 8);
    let drift = object(&drift.1);
    validate("skill-check", &drift);
    assert_eq!(drift["inSync"], false);
    assert_eq!(drift["different"], json!(["SKILL.md"]));
    assert_eq!(drift["extra"], json!(["extra.txt"]));

    let missing = run(
        &environment,
        &[
            "skill",
            "check",
            "--dest",
            lab.path("absent").to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(missing.0, 3);
    validate("error", &object(&missing.1));
}

#[test]
fn api_contract() {
    let (_lab, environment) = library();
    let text = run_ok(&environment, &["api", "--json"]);
    let api = object(&text);
    validate("api", &api);
    assert_eq!(api["name"], "promptscope");
    assert_eq!(api["apiVersion"], 1);
    assert_eq!(api["schemaVersion"], 1);
    assert_eq!(api["version"], VERSION);
    assert_eq!(api["commands"].as_object().unwrap().len(), 11);
    assert_eq!(
        api["error"],
        object(EmbeddedSchemas::text("error").unwrap())
    );
    assert!(!text.contains(SECRET));
    assert!(!text.contains("zz-transcript"));

    let providers = api["providers"].as_array().expect("providers");
    assert_eq!(providers.len(), 12);
    assert_eq!(
        providers
            .iter()
            .map(|row| row["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "grok",
            "kiro-ide",
            "kiro-cli",
            "omp",
            "pi",
            "devin",
            "dsh",
            "claude-code",
            "codex",
            "cursor",
            "qoder-ide",
            "qoder-cli",
        ]
    );
    for provider in providers {
        assert_eq!(provider["detected"], true, "{}", provider["id"]);
        assert!(provider["storage"].as_str().unwrap().starts_with("~/"));
    }
    let claude = providers
        .iter()
        .find(|row| row["id"] == "claude-code")
        .unwrap();
    assert_eq!(claude["capabilities"]["standingPrompt"], true);
    assert_eq!(claude["capabilities"]["promptTokens"], true);
    assert_eq!(claude["capabilities"]["systemPrompt"], false);
    let cursor = providers.iter().find(|row| row["id"] == "cursor").unwrap();
    assert_eq!(cursor["capabilities"]["trajectoryClock"], false);
    assert_eq!(cursor["capabilities"]["promptTokens"], false);
    assert_eq!(cursor["capabilities"]["mcp"], true);
    let codex = providers.iter().find(|row| row["id"] == "codex").unwrap();
    assert_eq!(codex["capabilities"]["contextWindow"], true);
    assert_eq!(codex["capabilities"]["systemPrompt"], true);
    let qoder_ide = providers
        .iter()
        .find(|row| row["id"] == "qoder-ide")
        .unwrap();
    assert_eq!(qoder_ide["capabilities"]["systemPrompt"], true);
    assert_eq!(qoder_ide["capabilities"]["toolDefinitions"], true);
    assert_eq!(qoder_ide["capabilities"]["contextWindow"], true);
    assert_eq!(qoder_ide["capabilities"]["promptTokens"], false);
    let qoder_cli = providers
        .iter()
        .find(|row| row["id"] == "qoder-cli")
        .unwrap();
    assert_eq!(qoder_cli["capabilities"]["systemPrompt"], false);
    assert_eq!(qoder_cli["capabilities"]["contextWindow"], true);
    assert_eq!(qoder_cli["capabilities"]["promptTokens"], false);

    assert_eq!(api["report"]["schemaVersion"], 1);
    assert_eq!(api["report"]["sections"].as_array().unwrap().len(), 11);
    assert_eq!(api["report"]["entryKinds"].as_array().unwrap().len(), 11);
    assert_eq!(api["report"]["exitCodes"]["8"], "conflict");
    assert_eq!(api["privacy"]["default"], "metadata");
    assert_eq!(
        api["privacy"]["textFields"],
        json!([
            "sections.preview",
            "skills.summary",
            "mcp.blurb",
            "turns.preview",
            "entries.label",
        ])
    );

    let only = object(&run_ok(
        &environment,
        &["api", "--provider", "codex", "--json"],
    ));
    validate("api", &only);
    assert_eq!(only["providers"].as_array().unwrap().len(), 1);
    assert_eq!(only["providers"][0]["id"], "codex");
    let unknown = run(&environment, &["api", "--provider", "nope", "--json"]);
    assert_eq!(unknown.0, 2);
    assert_eq!(object(&unknown.1)["error"]["code"], "usage");

    let plain = run_ok(&environment, &["api"]);
    assert!(plain.starts_with(&format!("promptscope {VERSION}  api 1  schema 1\n")));
    assert!(plain.contains(
        "claude-code  Claude Code  ~/.claude/projects/<project>/<session>.jsonl  detected"
    ));
    assert!(plain.contains("\n    standing, "));
    assert!(plain.contains("tokens"));
    assert!(!plain.contains(SECRET));
}

#[test]
fn embedded_assets_and_the_skill() {
    let directory = schemas_dir();
    let entries = std::fs::read_dir(&directory).expect("schemas directory");
    let mut names: Vec<String> = Vec::new();
    for entry in entries {
        let path = entry.expect("schema entry").path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let on_disk = std::fs::read_to_string(&path).expect("schema file");
        assert_eq!(
            EmbeddedSchemas::text(&name).unwrap_or_else(|| panic!("embedded {name}")),
            on_disk,
            "{name}: embedded copy differs from schemas/v1/{name}.json"
        );
        let schema = object(&on_disk);
        assert_eq!(
            schema["$schema"],
            "https://json-schema.org/draft/2020-12/schema"
        );
        names.push(name);
    }
    names.sort();
    assert!(!names.is_empty());
    assert!(names.contains(&"api".to_string()));

    let skill_path = support::repo_root().join("skills/promptscope/SKILL.md");
    let skill = std::fs::read_to_string(&skill_path).expect("SKILL.md");
    assert_eq!(skill, EmbeddedSkill::SKILL);
    assert!(skill.split('\n').count() < 150);
    assert!(skill.contains("name: promptscope"));
    assert!(skill.contains("description:"));
    assert!(skill.contains("Claude Code") && skill.contains("Cursor"));

    let catalog = object(&run_ok(&library().1, &["schema", "--json"]));
    let commands = catalog["commands"].as_object().expect("commands");
    for command in commands.keys() {
        assert!(
            skill.contains(&format!("promptscope {command}")),
            "SKILL.md does not document {command}"
        );
    }
    let words = [
        "sessions", "scan", "report", "watch", "api", "update", "skill", "version", "schema",
    ];
    for (index, _) in skill.match_indices("promptscope ") {
        let rest = &skill[index + "promptscope ".len()..];
        let first: String = rest
            .chars()
            .take_while(|character| character.is_ascii_lowercase())
            .collect();
        assert!(
            words.contains(&first.as_str()),
            "unknown command word: {first}"
        );
    }
}

#[test]
fn help_and_usage_errors() {
    let (_lab, environment) = library();
    for args in [
        vec!["--help"],
        vec!["-h"],
        vec!["help"],
        vec!["version", "--help"],
        vec!["schema", "-h"],
        vec!["report", "--help"],
        vec!["report", "grok", "--help"],
        vec!["scan", "--help"],
        vec!["sessions", "--help"],
        vec!["sessions", "list", "--help"],
        vec!["sessions", "show", "-h"],
        vec!["skill", "--help"],
        vec!["skill", "install", "--help"],
        vec!["skill", "check", "-h"],
        vec!["api", "--help"],
        vec!["update", "--help"],
        vec!["update", "-h"],
    ] {
        let (code, stdout, stderr) = run(&environment, &args);
        assert_eq!(code, 0, "{args:?}");
        assert_eq!(stderr, "", "{args:?}");
        assert!(
            stdout.starts_with("usage:") || stdout.starts_with("promptscope"),
            "{args:?}"
        );
    }

    let usage = run(&environment, &["sessions", "list", "--nope", "--json"]);
    assert_eq!(usage.0, 2);
    assert_eq!(usage.2, "");
    let error = object(&usage.1);
    validate("error", &error);
    assert_eq!(error["error"]["code"], "usage");
    assert_eq!(error["error"]["message"], "unknown flag: --nope");

    let plain = run(&environment, &["version", "--nope"]);
    assert_eq!(plain.0, 2);
    assert_eq!(plain.1, "");
    assert_eq!(
        plain.2,
        "promptscope: unknown flag: --nope\nhint: run: promptscope version --help\n"
    );

    let duplicate = run(&environment, &["version", "--json", "--json"]);
    assert_eq!(duplicate.0, 2);
    let duplicate = object(&duplicate.1);
    assert_eq!(duplicate["error"]["message"], "duplicate flag: --json");

    let unknown = run(&environment, &["schema", "nope"]);
    assert_eq!(unknown.0, 2);
    assert_eq!(
        unknown.2,
        "promptscope: unknown command: nope\nhint: run: promptscope schema\n"
    );

    let source = run(
        &environment,
        &["sessions", "list", "--source", "nope", "--json"],
    );
    assert_eq!(source.0, 2);
    assert_eq!(
        object(&source.1)["error"]["message"],
        "unknown source: nope"
    );

    let since = run(&environment, &["sessions", "list", "--since", "later"]);
    assert_eq!(since.0, 2);
    assert!(since
        .2
        .starts_with("promptscope: could not read --since: later"));

    let limit = run(
        &environment,
        &["sessions", "list", "--limit", "0", "--json"],
    );
    assert_eq!(limit.0, 2);
    assert_eq!(
        object(&limit.1)["error"]["message"],
        "--limit needs a positive integer"
    );

    let empty_cwd = run(&environment, &["sessions", "list", "--cwd", "", "--json"]);
    assert_eq!(empty_cwd.0, 2);

    assert_eq!(run(&environment, &[]).0, 2);
    let command = run(&environment, &["nope", "--json"]);
    assert_eq!(command.0, 2);
    assert_eq!(
        object(&command.1)["error"]["message"],
        "unknown command: nope"
    );

    let omitted_hint = object(r#"{"error":{"code":"usage","exit":2,"message":"bad"}}"#);
    validate("error", &omitted_hint);
    let null_hint = object(r#"{"error":{"code":"usage","exit":2,"message":"bad","hint":null}}"#);
    assert!(
        support::schema::validate(
            &null_hint,
            EmbeddedSchemas::text("error").unwrap(),
            Path::new(&schemas_dir()),
        )
        .is_err(),
        "hint is omitted, not null"
    );
}

#[test]
fn watch_once_streams_one_schema_valid_snapshot() {
    let (_lab, environment) = library();

    let text = watch_once(
        &environment,
        &["watch", "--once", "--json", "--since", "7d"],
    );
    let lines: Vec<&str> = text.lines().filter(|line| !line.is_empty()).collect();
    assert_eq!(lines.len(), 1, "one snapshot per line: {text}");
    let snapshot = object(lines[0]);
    validate("watch", &snapshot);
    assert_eq!(snapshot["type"], "snapshot");
    assert_eq!(snapshot["schemaVersion"], 1);
    assert_eq!(snapshot["sequence"], 0);
    assert_eq!(snapshot["initial"], true);
    assert_eq!(snapshot["activeWindowMs"], 7 * 24 * 60 * 60 * 1000);
    assert_eq!(snapshot["idleAfterMs"], 15 * 60 * 1000);
    assert_eq!(snapshot["stallAfterMs"], 5 * 60 * 1000);
    assert!(!text.contains(SECRET));

    let listed = ids(&snapshot);
    assert!(listed.contains(&"grok:g1".to_string()), "{listed:?}");
    assert!(listed.contains(&"pi:p1".to_string()), "{listed:?}");
    assert!(
        !listed.contains(&"pi:psub".to_string()),
        "subagents are not live rows"
    );
    assert!(
        !listed.contains(&"grok:gt".to_string()),
        "temporary sessions are not live rows"
    );

    let rows = snapshot["sessions"].as_array().expect("sessions");
    let grok = rows
        .iter()
        .find(|row| row["id"] == "grok:g1")
        .expect("grok row");
    assert_eq!(grok["source"], "grok");
    assert_eq!(grok["updatedAt"], "2026-10-21T00:00:00Z");
    assert_eq!(grok["idleMs"], 2 * 24 * 60 * 60 * 1000);
    assert_eq!(grok["state"], "stalled");
    assert_eq!(grok["lastEntry"]["kind"], "user");

    let pi = rows
        .iter()
        .find(|row| row["id"] == "pi:p1")
        .expect("pi row");
    assert_eq!(pi["lastEntry"]["kind"], "assistant");
    // Pi records no update time in its header. The clock of the last message
    // counts, not the file's mtime, which a copy or a sync also changes.
    assert_eq!(pi["idleMs"], 4 * 24 * 60 * 60 * 1000);
    assert_eq!(pi["state"], "idle");

    let future = object(
        watch_once(
            &environment,
            &[
                "watch",
                "--once",
                "--json",
                "--since",
                "2027-01-01T00:00:00Z",
            ],
        )
        .trim(),
    );
    assert_eq!(future["sessions"].as_array().unwrap().len(), 0);
    assert_eq!(future["activeWindowMs"], 0);

    let block = watch_once(&environment, &["watch", "--once", "--since", "7d"]);
    assert!(block.starts_with("live sessions "), "{block}");
    assert!(block.contains("Grok title"), "{block}");
    assert!(!block.contains('\u{1b}'), "text mode has no ANSI");
}

#[test]
fn watch_flags_and_usage() {
    let (_lab, environment) = library();

    let help = run_ok(&environment, &["watch", "--help"]);
    assert!(help.starts_with("usage: promptscope watch"));
    assert!(help.contains("--interval"));

    for args in [
        vec!["watch", "extra"],
        vec!["watch", "--interval", "100ms"],
        vec!["watch", "--interval", "fast"],
        vec!["watch", "--interval"],
        vec!["watch", "--since", "someday"],
        vec!["watch", "--nope"],
    ] {
        let (code, _, stderr) = run(&environment, &args);
        assert_eq!(code, 2, "{args:?}: {stderr}");
    }

    let options = watch_options(&environment, &["watch", "--interval", "500ms"]);
    assert_eq!(options.interval, std::time::Duration::from_millis(500));
    assert!(!options.once);
    assert!(!options.json);
    assert_eq!(
        options.since,
        environment.now - chrono::Duration::minutes(30)
    );
    assert!(options.sliding, "the default window follows the clock");
    for (since, sliding) in [("2h", true), ("2026-10-21T00:00:00Z", false)] {
        let options = watch_options(&environment, &["watch", "--since", since]);
        assert_eq!(options.sliding, sliding, "{since}");
    }

    let once = watch_options(
        &environment,
        &["watch", "--once", "--json", "--interval", "3m"],
    );
    assert!(once.once);
    assert!(once.json);
    assert_eq!(once.interval, std::time::Duration::from_secs(180));
}

#[test]
fn huge_since_span_is_a_usage_error_not_a_panic() {
    let (_lab, environment) = library();
    for args in [
        vec!["sessions", "list", "--since", "999999999999999d", "--json"],
        vec!["sessions", "list", "--since", "999999999999999h", "--json"],
        vec!["sessions", "list", "--since", "999999999999999m", "--json"],
        vec!["watch", "--since", "999999999999999d", "--once", "--json"],
    ] {
        let (code, stdout, stderr) = run(&environment, &args);
        assert_eq!(code, 2, "{args:?}: {stdout}{stderr}");
        let error = object(&stdout);
        assert_eq!(error["error"]["code"], "usage", "{args:?}");
    }
}

#[test]
fn flag_parser_edges() {
    let (lab, environment) = library();
    let cases: &[(&[&str], i32, &str)] = &[
        (&["scan", "--json=1"], 2, "--json does not take a value"),
        (&["scan", "--json", "--json"], 2, "duplicate flag: --json"),
        (&["scan", "extra"], 2, "unexpected argument: extra"),
        (&["scan", "--=x", "--json"], 2, "unknown flag: --=x"),
        (&["sessions", "list", "-x"], 2, "unknown flag: -x"),
        (&["sessions", "list", "--"], 0, ""),
        (
            &["sessions", "list", "--", "extra"],
            2,
            "unexpected argument: extra",
        ),
        (
            &["sessions", "list", "--source="],
            2,
            "missing value for --source",
        ),
        (
            &["sessions", "list", "--source"],
            2,
            "missing value for --source",
        ),
        (&["sessions", "list", "--source", "-x"], 2, ""),
        (
            &["sessions", "list", "--source", "pi", "--source", "grok"],
            2,
            "duplicate flag: --source",
        ),
        (&["sessions", "list", "--source=pi", "--json"], 0, ""),
        (&["report", "--section", ",,", "grok:g1"], 2, ""),
        (&["report", "--section", "grok:g1"], 2, ""),
        (
            &["report", "--max-bytes", "x", "grok:g1"],
            2,
            "--max-bytes needs a positive integer",
        ),
        (
            &["report", "--max-bytes", "05", "grok:g1"],
            2,
            "--max-bytes needs a positive integer",
        ),
        (
            &["report", "grok", "a", "b", "--json"],
            2,
            "unexpected argument: b",
        ),
        (
            &["report", "nope", "/tmp/x", "--json"],
            2,
            "session id must look like source:session",
        ),
        (&["report", "grok:g1", "--nope"], 2, "unknown flag: --nope"),
        (
            &["sessions", "nope", "--json"],
            2,
            "unknown command: sessions nope",
        ),
        (&["sessions", "show", "--json"], 2, "missing session id"),
        (
            &["sessions", "show", "grok:g1", "extra"],
            2,
            "unexpected argument: extra",
        ),
        (
            &["sessions", "show", "grok:g1", "--nope"],
            2,
            "unknown flag: --nope",
        ),
        (
            &["skill", "nope", "--json"],
            2,
            "unknown command: skill nope",
        ),
        (
            &["skill", "install", "extra"],
            2,
            "unexpected argument: extra",
        ),
        (&["skill", "install", "--nope"], 2, "unknown flag: --nope"),
        (
            &["skill", "check", "extra"],
            2,
            "unexpected argument: extra",
        ),
        (&["skill", "check", "--nope"], 2, "unknown flag: --nope"),
        (&["api", "extra"], 2, "unexpected argument: extra"),
        (&["api", "--nope"], 2, "unknown flag: --nope"),
        (&["api", "--provider"], 2, "missing value for --provider"),
        (
            &["version", "--json", "extra"],
            2,
            "unexpected argument: extra",
        ),
        (
            &["schema", "--json", "report", "extra"],
            2,
            "unknown command: report extra",
        ),
        (&["schema", "--json", "nope"], 2, "unknown command: nope"),
        (
            &["watch", "--interval", "99999999999999999999m", "--once"],
            2,
            "",
        ),
    ];
    for (args, code, message) in cases {
        let (got, stdout, stderr) = run(&environment, args);
        assert_eq!(got, *code, "{args:?}: {stdout}{stderr}");
        if !message.is_empty() {
            let both = format!("{stdout}{stderr}");
            assert!(both.contains(message), "{args:?}: {both}");
        }
    }
    let short = watch_options(&environment, &["watch", "--interval", "500"]);
    assert_eq!(short.interval, std::time::Duration::from_millis(500));
    let minute = watch_options(&environment, &["watch", "--interval=1m", "--once"]);
    assert_eq!(minute.interval, std::time::Duration::from_secs(60));
    let _ = lab;
}

#[test]
fn relative_and_parent_paths_in_cwd_filter() {
    let (_lab, environment) = library();
    let parent = object(&run_ok(
        &environment,
        &["sessions", "list", "--cwd", "/work/pi/../pi", "--json"],
    ));
    assert_eq!(ids(&parent), ["pi:p1"]);
    let dot = object(&run_ok(
        &environment,
        &["sessions", "list", "--cwd", "./no-such-dir", "--json"],
    ));
    assert_eq!(dot["sessions"], json!([]));
    let current = object(&run_ok(
        &environment,
        &["sessions", "list", "--cwd", ".", "--json"],
    ));
    assert_eq!(current["sessions"], json!([]));
}

#[test]
fn since_spans_units_and_dates() {
    let (_lab, environment) = library();
    for (since, expected) in [
        ("30m", vec![]),
        ("2h", vec![]),
        ("2d", vec!["grok:gt", "grok:g1"]),
        ("2026-10-22T00:00:00Z", vec!["grok:gt"]),
        ("2026-10-21T12:00:00+07:00", vec!["grok:gt"]),
        ("2026-10-21", vec!["grok:gt", "grok:g1"]),
    ] {
        let rows = object(&run_ok(
            &environment,
            &[
                "sessions",
                "list",
                "--since",
                since,
                "--source",
                "grok",
                "--include-temporary",
                "--json",
            ],
        ));
        assert_eq!(ids(&rows), expected, "{since}");
    }
    let bad = run(
        &environment,
        &["sessions", "list", "--since", "1x", "--json"],
    );
    assert_eq!(bad.0, 2);
}

#[test]
fn limit_caps_rows_newest_first() {
    let (_lab, environment) = library();
    let one = object(&run_ok(
        &environment,
        &[
            "sessions",
            "list",
            "--include-temporary",
            "--json",
            "--limit",
            "1",
        ],
    ));
    assert_eq!(ids(&one).len(), 1);
    let two = object(&run_ok(
        &environment,
        &[
            "sessions",
            "list",
            "--include-temporary",
            "--json",
            "--limit",
            "2",
        ],
    ));
    assert_eq!(ids(&two).len(), 2);
    assert_eq!(ids(&two)[0], ids(&one)[0]);
}

#[test]
fn sessions_without_a_clock_sort_last_then_by_id() {
    let (lab, environment) = library();
    let db = lab.path("qoder-ide/main.sqlite");
    let connection = rusqlite::Connection::open(&db).expect("open qoder db");
    for id in ["zz-none", "aa-none", "tie-b", "tie-a"] {
        let (created, updated): (Option<i64>, Option<i64>) = match id {
            "tie-a" | "tie-b" => (Some(1_700_000_000_000), Some(1_700_000_000_000)),
            _ => (None, None),
        };
        connection
            .execute(
                "insert into chat_sessions (session_id, title, cwd, created_at, updated_at) values (?1, ?2, '/work/q', ?3, ?4)",
                rusqlite::params![id, id, created, updated],
            )
            .expect("insert qoder row");
    }
    let rows = object(&run_ok(&environment, &["sessions", "list", "--json"]));
    let listed = ids(&rows);
    let position = |id: &str| {
        listed
            .iter()
            .position(|item| item == &format!("qoder-ide:{id}"))
            .unwrap()
    };
    assert!(position("tie-a") < position("tie-b"));
    assert!(position("tie-b") < position("aa-none"));
    assert!(position("aa-none") < position("zz-none"));
}

#[test]
fn report_text_modes_and_sections() {
    let (_lab, environment) = library();
    let summary = run_ok(&environment, &["report", "grok:g1", "--summary"]);
    assert!(summary.starts_with("Grok title\n"));
    assert!(summary.contains("\nstandingBytes "));

    let all = "standing,transcript,sections,skills,mcp,tools,turns,heavy,steering,entries,notes";
    let text = run_ok(&environment, &["report", "grok:g1", "--section", all]);
    for key in all.split(',') {
        assert!(text.lines().any(|line| line == key), "{key} missing");
    }
    assert!(text.contains("  user "));
    let quiet = run_ok(
        &environment,
        &["report", "grok:g1", "--section", all, "--no-text"],
    );
    assert!(!quiet.contains(SECRET));
    assert!(quiet.lines().any(|line| line == "turns"));
    assert!(quiet.lines().any(|line| line == "entries"));
    assert!(!quiet.contains("<user_query>"));

    let tiny = object(&run_ok(
        &environment,
        &["report", "grok:g1", "--json", "--max-bytes", "10"],
    ));
    assert_eq!(tiny["truncated"], true);
    assert_eq!(tiny["entries"], json!([]));
    assert_eq!(tiny["standing"], json!([]));
}

#[test]
fn scan_with_missing_roots_reports_notes() {
    let lab = Lab::new();
    let environment = PromptscopeEnvironment::new(lab.roots(), lab.path("no-skill"));
    let text = run_ok(&environment, &["scan"]);
    assert!(text.starts_with("sessions 0\n"));
    assert!(text.contains("Not found: "));
    let scan = object(&run_ok(&environment, &["scan", "--json"]));
    validate("scan", &scan);
    assert_eq!(scan["sessions"], 0);
    assert!(!scan["notes"].as_array().unwrap().is_empty());
    let api = run_ok(&environment, &["api"]);
    assert!(api.contains("not found"));
    let api = object(&run_ok(
        &environment,
        &["api", "--provider", "pi", "--json"],
    ));
    assert_eq!(api["providers"][0]["detected"], false);
    let empty = run_ok(&environment, &["sessions", "list"]);
    assert_eq!(empty, "");
}

#[test]
fn skill_text_modes_and_failures() {
    let (lab, environment) = library();
    let dest = environment.skill_directory.clone();
    let dry = run_ok(&environment, &["skill", "install", "--dry-run"]);
    assert!(dry.starts_with("would install promptscope skill at "));
    let installed = run_ok(&environment, &["skill", "install"]);
    assert!(installed.starts_with("installed promptscope skill at "));
    assert!(dest.join("SKILL.md").exists());
    let synced = run_ok(&environment, &["skill", "check"]);
    assert!(synced.starts_with("in sync "));

    std::fs::remove_file(dest.join("SKILL.md")).unwrap();
    std::fs::write(dest.join("sub").with_extension("txt"), "x").ok();
    std::fs::create_dir_all(dest.join("nested")).unwrap();
    std::fs::write(dest.join("nested/extra.md"), "x").unwrap();
    std::fs::write(dest.join(".hidden"), "x").unwrap();
    let drift = run(&environment, &["skill", "check"]);
    assert_eq!(drift.0, 8);
    assert!(drift.1.starts_with("drift "));
    assert!(drift.1.contains("missing SKILL.md"));
    assert!(drift.1.contains("extra nested/extra.md"));
    assert!(!drift.1.contains(".hidden"));

    // A dest that is a regular file cannot hold the skill.
    let blocked = lab.write("blocked", "not a directory");
    let failed = run(
        &environment,
        &[
            "skill",
            "install",
            "--dest",
            blocked.to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(failed.0, 5);
    validate("error", &object(&failed.1));

    let relative = run_ok(
        &environment,
        &[
            "skill",
            "install",
            "--dest",
            "rel-skill",
            "--dry-run",
            "--json",
        ],
    );
    let relative = object(&relative);
    assert!(relative["dest"].as_str().unwrap().ends_with("rel-skill"));
}

#[test]
fn api_provider_text_and_refusals() {
    let (_lab, environment) = library();
    let only = run_ok(&environment, &["api", "--provider", "devin"]);
    assert!(only.contains("devin  Devin"));
    assert!(!only.contains("claude-code  Claude Code"));
    let unknown = run(&environment, &["api", "--provider", "nope"]);
    assert_eq!(unknown.0, 2);
    assert!(unknown.2.contains("unknown source: nope"));
}

#[test]
fn report_by_path_special_sources_and_missing_databases() {
    let (lab, environment) = library();
    let missing_db = lab.path("qoder-ide/missing.sqlite");
    let missing = run(
        &environment,
        &[
            "report",
            "qoder-ide",
            &format!("{}#s1", missing_db.display()),
            "--json",
        ],
    );
    assert_eq!(missing.0, 3, "{}", missing.1);
    assert_eq!(object(&missing.1)["error"]["code"], "unavailable");

    let bad_db = lab.write("qoder-ide/bad.sqlite", "not a database");
    let broken = run(
        &environment,
        &[
            "report",
            "qoder-ide",
            &format!("{}#s1", bad_db.display()),
            "--json",
        ],
    );
    assert_eq!(broken.0, 4, "{}", broken.1);
    assert_eq!(object(&broken.1)["error"]["code"], "protocol");

    let empty = lab.write("claude/projects/p/empty.jsonl", "");
    let ready = run_ok(
        &environment,
        &["report", "claude-code", empty.to_str().unwrap(), "--json"],
    );
    let ready = object(&ready);
    validate("report", &ready);

    let blank = lab.write("claude/projects/p/blank.jsonl", "\n \n");
    let blank_ok = run(
        &environment,
        &["report", "claude-code", blank.to_str().unwrap(), "--json"],
    );
    assert_eq!(blank_ok.0, 0, "{}", blank_ok.1);

    let tex = lab.write("claude/projects/p/note.txt", "not json\n");
    let wrong_ext = run(
        &environment,
        &["report", "claude-code", tex.to_str().unwrap(), "--json"],
    );
    assert_eq!(wrong_ext.0, 4);

    // A directory where a JSONL log belongs is refused, not read as a session.
    let dir = lab.path("claude/projects/p/dir.jsonl");
    std::fs::create_dir_all(&dir).unwrap();
    let dir_ref = run(
        &environment,
        &["report", "claude-code", dir.to_str().unwrap(), "--json"],
    );
    assert_eq!(dir_ref.0, 4);
}

#[test]
fn report_by_path_grok_folder_and_kiro_cli() {
    let (lab, environment) = library();
    let grok = lab.path("grok/sessions/group/g1");
    let report = object(&run_ok(
        &environment,
        &["report", "grok", grok.to_str().unwrap(), "--json"],
    ));
    validate("report", &report);

    let no_log = lab.path("grok/sessions/empty-group/g2");
    std::fs::create_dir_all(&no_log).unwrap();
    let ready = object(&run_ok(
        &environment,
        &["report", "grok", no_log.to_str().unwrap(), "--json"],
    ));
    assert_eq!(ready["turns"], json!([]));

    let grok_dir_missing = lab.path("grok/sessions/group/absent");
    let missing = run(
        &environment,
        &[
            "report",
            "grok",
            grok_dir_missing.to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(missing.0, 3);

    let kiro = lab.write("kiro/sessions/cli/empty.json", "");
    let empty = run(
        &environment,
        &["report", "kiro-cli", kiro.to_str().unwrap(), "--json"],
    );
    assert_eq!(empty.0, 4);

    let kiro_bad = lab.write("kiro/sessions/cli/bad.json", "nope");
    let bad = run(
        &environment,
        &["report", "kiro-cli", kiro_bad.to_str().unwrap(), "--json"],
    );
    assert_eq!(bad.0, 4);

    let dsh_file = lab.write("dsh/sessions/d1/session.v4.jsonl", "not json\n");
    let dsh_bad = run(
        &environment,
        &["report", "dsh", dsh_file.to_str().unwrap(), "--json"],
    );
    assert_eq!(dsh_bad.0, 4);

    let codex_bad = lab.write("codex/sessions/x.jsonl", "not json\n");
    let codex_err = run(
        &environment,
        &["report", "codex", codex_bad.to_str().unwrap(), "--json"],
    );
    assert_eq!(codex_err.0, 4);

    let codex_empty = lab.write("codex/sessions/e.jsonl", "  \n");
    let codex_ok = run(
        &environment,
        &["report", "codex", codex_empty.to_str().unwrap(), "--json"],
    );
    assert_eq!(codex_ok.0, 0, "{}", codex_ok.1);
}

#[test]
fn sessions_show_and_watch_errors_are_plain_text() {
    let (lab, environment) = library();
    let missing = run(&environment, &["sessions", "show", "nope:x"]);
    assert_eq!(missing.0, 3);
    assert_eq!(missing.1, "");
    assert!(missing.2.contains("session not found: nope:x"));
    assert!(missing.2.contains("hint: run: promptscope sessions list"));

    let grok = lab.path("grok/sessions/group/empty");
    std::fs::create_dir_all(&grok).unwrap();
    let bad = run(
        &environment,
        &["sessions", "list", "--source=pi", "--limit=1", "--json"],
    );
    assert_eq!(bad.0, 0);

    let interval = run(&environment, &["watch", "--interval", "abc", "--json"]);
    assert_eq!(interval.0, 2);
    assert_eq!(object(&interval.1)["error"]["code"], "usage");
    let since = run(&environment, &["watch", "--since", "later", "--json"]);
    assert_eq!(since.0, 2);
    let extra = run(&environment, &["watch", "extra", "--json"]);
    assert_eq!(extra.0, 2);
}

#[test]
fn since_span_that_overflows_the_calendar_is_refused() {
    let (_lab, environment) = library();
    for since in ["100000000000000d", "99999999999998d", "999999999999999h"] {
        let (code, stdout, stderr) = run(
            &environment,
            &["sessions", "list", "--since", since, "--json"],
        );
        assert_eq!(code, 2, "{since}: {stdout}{stderr}");
    }
}
