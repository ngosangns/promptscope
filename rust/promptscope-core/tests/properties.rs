//! Properties of the pure rules: flags and time spans, the live state table, the
//! orders, the size fit, the text parsers and the log redaction. See
//! `formal/README.md` for the map.

mod support;

use promptscope_core::commands::parse_command;
use promptscope_core::json::consider_heavy;
use promptscope_core::live::{self, state_of, LiveEntry};
use promptscope_core::log::redact;
use promptscope_core::order::StableOrder;
use promptscope_core::report_json::ReportJSON;
use promptscope_core::text::{
    clean_query, clock_millis, mcp_servers, percent_decode, preview, sections, skill_name,
    skill_paths, skills,
};
use promptscope_core::{
    close_entry, Action, LiveState, PromptscopeDispatch, ToolMeasure, TrajectoryEntry,
};
use proptest::prelude::*;
use serde_json::{json, Value};
use support::Lab;

fn config(quick: u32) -> ProptestConfig {
    let deep = std::env::var_os("FORMAL_DEEP").is_some();
    ProptestConfig {
        cases: if deep { quick * 40 } else { quick },
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

// ------------------------------------------------------------ flags and spans

fn argument() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("--json".to_string()),
        Just("--".to_string()),
        Just("--since".to_string()),
        Just("--limit".to_string()),
        Just("--source".to_string()),
        Just("--section".to_string()),
        Just("--max-bytes".to_string()),
        Just("--summary".to_string()),
        Just("--interval".to_string()),
        Just("--once".to_string()),
        Just("pi:x".to_string()),
        "[0-9]{1,25}[dhms]?",
        "--(since|limit|interval|max-bytes)=[0-9]{0,25}(ms|[dhms])?",
        "\\PC{0,12}",
    ]
}

/// Spans at and past what a clock can hold.
#[test]
fn a_span_past_the_clock_is_refused() {
    let lab = Lab::new();
    let environment = lab.env();
    for span in [
        "0m",
        "525600000m",
        "9999999999999m",
        "999999999999999d",
        "9223372036854775807m",
        "99999999999999999999d",
    ] {
        for command in [vec!["sessions", "list"], vec!["watch", "--once"]] {
            let mut argv: Vec<String> = command.iter().map(|part| part.to_string()).collect();
            argv.extend(["--since".into(), span.into()]);
            let answer = PromptscopeDispatch::dispatch(&argv, "0.0.0-dev", &environment);
            if let Action::Exit { code, .. } = answer {
                assert!([0, 2].contains(&code), "{span}: {code}");
            }
        }
    }
}

proptest! {
    #![proptest_config(config(400))]

    /// No argument list makes a command crash: a span or number too large for
    /// the clock is refused like any other bad value.
    #[test]
    fn any_arguments_end_in_an_answer(
        command in prop_oneof![
            Just(vec!["sessions", "list"]),
            Just(vec!["sessions", "show"]),
            Just(vec!["report"]),
            Just(vec!["watch"]),
            Just(vec!["scan"]),
            Just(vec!["api"]),
        ],
        rest in prop::collection::vec(argument(), 0..5),
    ) {
        let lab = Lab::new();
        let environment = lab.env();
        let mut argv: Vec<String> = command.iter().map(|part| part.to_string()).collect();
        argv.extend(rest);
        match PromptscopeDispatch::dispatch(&argv, "0.0.0-dev", &environment) {
            Action::Exit { code, .. } => prop_assert!([0, 2, 3, 4, 5].contains(&code), "{argv:?}: {code}"),
            Action::Watch(_) => {}
            Action::Update(_) => prop_assert!(false, "{argv:?} reached the updater"),
        }
    }

    /// A value given once is read back; twice is refused.
    #[test]
    fn a_value_flag_is_taken_once(value in "[a-z0-9]{1,8}", inline in any::<bool>()) {
        let one: Vec<String> = if inline {
            vec![format!("--limit={value}")]
        } else {
            vec!["--limit".into(), value.clone()]
        };
        let parsed = parse_command(&one, &[], &["limit"], &[]);
        prop_assert_eq!(parsed.values.get("limit"), Some(&value));
        prop_assert!(parsed.problem.is_none());
        let two = [one.clone(), one].concat();
        prop_assert!(parse_command(&two, &[], &["limit"], &[]).problem.is_some());
    }
}

// ------------------------------------------------------------ live state table

/// Every kind, both duration forms, both failure forms, and every boundary.
#[test]
fn the_live_state_is_the_documented_table() {
    let kinds = [
        "user",
        "reasoning",
        "assistant",
        "tool",
        "subagent",
        "compaction",
        "approval",
        "retry",
        "error",
        "job",
        "notice",
    ];
    let edges = [
        live::RECENT_MS,
        live::STARTING_MS,
        live::STALL_AFTER_MS,
        live::IDLE_AFTER_MS,
    ];
    let mut idles: Vec<Option<i64>> = vec![None, Some(0)];
    for edge in edges {
        idles.extend([Some(edge - 1), Some(edge), Some(edge + 1)]);
    }
    for idle in idles {
        let empty = match idle {
            None => LiveState::Unknown,
            Some(ms) if ms >= 15 * 60_000 => LiveState::Idle,
            Some(ms) if ms <= 60_000 => LiveState::Starting,
            Some(_) => LiveState::Waiting,
        };
        assert_eq!(state_of(None, idle), empty, "empty {idle:?}");
        for kind in kinds {
            for duration_ms in [None, Some(5)] {
                for failed in [false, true] {
                    let last = LiveEntry {
                        turn: 1,
                        kind: kind.into(),
                        label: String::new(),
                        at: Some(0),
                        duration_ms,
                        failed,
                        tokens: None,
                    };
                    let open = (kind == "tool" && duration_ms.is_none())
                        || ["user", "reasoning", "subagent", "compaction", "retry"].contains(&kind);
                    let age = idle.unwrap_or(i64::MAX);
                    let want = if failed || kind == "error" {
                        LiveState::Error
                    } else if open && age >= 5 * 60_000 {
                        LiveState::Stalled
                    } else if age >= 15 * 60_000 {
                        LiveState::Idle
                    } else if open || age <= 15_000 {
                        LiveState::Working
                    } else {
                        LiveState::Waiting
                    };
                    assert_eq!(
                        state_of(Some(&last), idle),
                        want,
                        "{kind} {duration_ms:?} failed={failed} idle={idle:?}"
                    );
                }
            }
        }
    }
}

// ------------------------------------------------------------ orders and sums

fn tool() -> impl Strategy<Value = ToolMeasure> {
    ("[ab]{1,3}", 0i64..3, 0i64..3, 0i64..3).prop_map(|(name, def, calls, result)| ToolMeasure {
        name,
        definition_bytes: def,
        calls,
        result_bytes: result,
    })
}

type Sort = fn(Vec<ToolMeasure>) -> Vec<ToolMeasure>;

proptest! {
    #![proptest_config(config(200))]

    /// The arrays come from hash maps: the order must not depend on the order
    /// they arrive in. Names are the map keys, so they are unique.
    #[test]
    fn tool_orders_ignore_the_arrival_order(
        tools in prop::collection::vec(tool(), 0..8),
        seed in any::<u64>(),
    ) {
        let mut seen = std::collections::HashSet::new();
        let tools: Vec<ToolMeasure> =
            tools.into_iter().filter(|tool| seen.insert(tool.name.clone())).collect();
        let mut shuffled = tools.clone();
        let mut state = seed;
        for at in (1..shuffled.len()).rev() {
            state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            shuffled.swap(at, (state >> 33) as usize % (at + 1));
        }
        for sort in [
            StableOrder::tools_by_calls as Sort,
            StableOrder::tools_by_weight,
            StableOrder::tools_by_results,
            StableOrder::tools_by_calls_name,
        ] {
            prop_assert_eq!(sort(tools.clone()), sort(shuffled.clone()));
        }
    }

    /// Keeping eight as they come gives the same sizes as sorting them all.
    #[test]
    fn the_heaviest_results_are_the_largest(sizes in prop::collection::vec(-2i64..50, 0..40)) {
        let mut kept = Vec::new();
        for (at, size) in sizes.iter().enumerate() {
            consider_heavy(&mut kept, &at.to_string(), *size);
        }
        let mut want: Vec<i64> = sizes.iter().copied().filter(|size| *size > 0).collect();
        want.sort_by(|a, b| b.cmp(a));
        want.truncate(8);
        prop_assert_eq!(kept.iter().map(|row| row.1).collect::<Vec<_>>(), want);
    }

    /// Closing adds bytes, keeps the longest span, and a failure stays.
    #[test]
    fn closing_an_entry_only_adds(
        start in prop::option::of(0i64..6),
        closes in prop::collection::vec((prop::option::of(0i64..6), 0i64..100, any::<bool>()), 0..5),
    ) {
        let mut entries = vec![TrajectoryEntry::new(0, start, 1, "tool", "t")];
        for (at, bytes, failed) in &closes {
            close_entry(&mut entries, Some(0), *at, *bytes, *failed);
        }
        close_entry(&mut entries, Some(9), Some(1), 1, true);
        close_entry(&mut entries, None, Some(1), 1, true);
        let entry = &entries[0];
        prop_assert_eq!(entry.bytes, closes.iter().map(|close| close.1).sum::<i64>());
        prop_assert_eq!(entry.failed, closes.iter().any(|close| close.2));
        let spans = closes
            .iter()
            .filter_map(|close| Some(close.0? - start?))
            .filter(|span| *span > 0);
        prop_assert_eq!(entry.duration_ms, spans.max());
    }
}

// ------------------------------------------------------------ size fit

fn row() -> impl Strategy<Value = Value> {
    "[a-z é/]{0,12}".prop_map(|text| json!({ "label": text, "bytes": 1 }))
}

fn document() -> impl Strategy<Value = Value> {
    let list = || prop::collection::vec(row(), 0..12);
    (list(), list(), list(), list(), list()).prop_map(|(entries, turns, tools, notes, standing)| {
        json!({
            "entries": entries, "turns": turns, "tools": tools, "notes": notes,
            "standing": standing, "contextPercent": 1.5, "promptTokens": null, "truncated": false,
        })
    })
}

fn size(value: &Value) -> usize {
    serde_json::to_string(value).unwrap().len()
}

/// The rule of `--max-bytes`, written the slow and obvious way: while too big,
/// drop the last item of the longest list, ties going to the first in order.
fn fitted_slowly(mut document: Value, max: usize) -> Value {
    if size(&document) <= max {
        return document;
    }
    document["truncated"] = Value::Bool(true);
    let order = [
        "entries",
        "turns",
        "heavy",
        "tools",
        "sections",
        "skills",
        "mcp",
        "steering",
        "notes",
        "transcript",
        "standing",
    ];
    while size(&document) > max {
        let mut choice = None;
        let mut length = 0;
        for key in order {
            if let Some(list) = document.get(key).and_then(Value::as_array) {
                if list.len() > length {
                    choice = Some(key);
                    length = list.len();
                }
            }
        }
        let Some(key) = choice else { break };
        document[key].as_array_mut().unwrap().pop();
    }
    document
}

proptest! {
    #![proptest_config(config(300))]

    #[test]
    fn the_fit_drops_exactly_what_it_must(document in document(), max in 1usize..1500) {
        let got = ReportJSON::fitted(&document, max);
        prop_assert_eq!(&got, &fitted_slowly(document.clone(), max));
        // It fits, or there is nothing left to drop.
        let empty = ["entries", "turns", "tools", "notes", "standing"]
            .iter()
            .all(|key| got[*key].as_array().unwrap().is_empty());
        prop_assert!(size(&got) <= max || empty);
    }
}

/// A long session must be fitted in one pass, not by writing the whole
/// document again for every item dropped.
#[test]
fn fitting_a_long_session_is_quick() {
    let entries: Vec<Value> = (0..20_000)
        .map(|at| json!({ "label": "a tool call with a label", "turn": at }))
        .collect();
    let document = json!({ "entries": entries, "truncated": false });
    let started = std::time::Instant::now();
    let got = ReportJSON::fitted(&document, 2_000);
    assert!(size(&got) <= 2_000);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

// ------------------------------------------------------------ text parsers

fn markup() -> impl Strategy<Value = String> {
    let part = prop_oneof![
        Just("<a>".to_string()),
        Just("</a>".to_string()),
        Just("<b x=1>".to_string()),
        Just("</b>".to_string()),
        Just("<br/>".to_string()),
        // Tags on lines of their own, which is what makes a section.
        Just("\n<a>\n".to_string()),
        Just("\n</a>\n".to_string()),
        Just("\n".to_string()),
        Just(" ".to_string()),
        "[a-z é<>/]{0,6}",
    ];
    prop::collection::vec(part, 0..30).prop_map(|parts| parts.concat())
}

proptest! {
    #![proptest_config(config(400))]

    /// The sections of a system prompt are parts of it: together they hold every
    /// byte, apart from a preamble of blanks only.
    #[test]
    fn prompt_sections_hold_every_byte_once(text in markup()) {
        let found = sections(&text);
        let total: i64 = found.iter().map(|section| section.bytes).sum();
        prop_assert!(total <= text.len() as i64, "{total} > {}: {text:?}", text.len());
        if found.iter().any(|section| section.name == "preamble") || total == 0 && text.trim().is_empty() {
            prop_assert_eq!(total, if text.trim().is_empty() { 0 } else { text.len() as i64 });
        } else {
            let blank = text.len() as i64 - total;
            prop_assert!(blank <= text.chars().filter(|c| c.is_whitespace()).map(char::len_utf8).sum::<usize>() as i64);
        }
    }

    /// No text makes a parser crash, and a catalog never claims more bytes than it has.
    #[test]
    fn parsers_take_any_text(
        text in "(\\PC|\\n|- |: |\\(|\\)|tools|<user_query>|</user_query>|skills are available|MCP servers|SKILL\\.md|/skills/|<system-reminder>|</system-reminder>|%){0,60}",
        limit in 0usize..20,
    ) {
        for measured in [
            skills(&text).iter().map(|skill| skill.catalog_bytes).sum::<i64>(),
            mcp_servers(&text).iter().map(|server| server.catalog_bytes).sum::<i64>(),
        ] {
            prop_assert!(measured <= text.len() as i64);
        }
        for path in skill_paths(&text) {
            let _ = skill_name(&path);
        }
        let shown = preview(&text, limit);
        prop_assert!(shown.chars().count() <= limit.max(1));
        let _ = percent_decode(&text);
        if let Some(query) = clean_query(&text) {
            prop_assert!(!query.is_empty() && query.chars().count() <= 200);
        }
        let _ = clock_millis(Some(&Value::String(text)));
    }

    /// Encoding every byte and decoding gives the text back.
    #[test]
    fn percent_decoding_undoes_encoding(text in "\\PC{0,20}") {
        let encoded: String = text.bytes().map(|byte| format!("%{byte:02X}")).collect();
        prop_assert_eq!(percent_decode(&encoded), text);
    }

    /// Seconds, milliseconds and ISO text of one instant read the same.
    #[test]
    fn one_instant_reads_the_same_in_every_form(seconds in 1_000_000_001i64..4_000_000_000) {
        let millis = seconds * 1000;
        let iso = chrono::DateTime::from_timestamp(seconds, 0).unwrap().to_rfc3339();
        // A fraction of a second is dropped, as a number or as text.
        let fraction = seconds as f64 + 0.5;
        for value in [
            json!(seconds),
            json!(millis),
            json!(seconds.to_string()),
            json!(iso),
            json!(fraction),
            json!(fraction.to_string()),
        ] {
            prop_assert_eq!(clock_millis(Some(&value)), Some(millis), "{}", value);
        }
    }
}

// ------------------------------------------------------------ log redaction

proptest! {
    #![proptest_config(config(600))]

    /// A credential after a known key never reaches the log, in any of the
    /// shapes a command line, header or JSON writes it.
    #[test]
    fn a_secret_after_a_key_is_masked(
        key in prop_oneof![
            Just("token"), Just("Authorization"), Just("password"), Just("api_key"),
            Just("secret"), Just("cookie"), Just("GITHUB_TOKEN"), Just("x-api-key"),
        ],
        shape in 0usize..5,
        secret in "zq[a-zA-Z0-9é]{4,16}zq",
        before in "[a-z é]{0,8}",
    ) {
        let text = match shape {
            0 => format!("{before} {key}={secret} end"),
            1 => format!("{before} {key}: {secret} end"),
            2 => format!("{before} {{\"{key}\":\"{secret}\"}}"),
            3 => format!("{before} --{key}={secret}"),
            _ => format!("{before} {key}: Bearer {secret}"),
        };
        let shown = redact(&text);
        prop_assert!(!shown.contains(&secret), "{text} -> {shown}");
    }

    #[test]
    fn redaction_takes_any_text(
        text in "(\\PC|token|password|secret|=|:|\"| |Bearer |sk-|ghp_|é){0,30}",
    ) {
        let shown = redact(&text);
        prop_assert!(shown.len() <= text.len() + 3 * text.len());
    }

    /// Words that only look like a key stay readable.
    #[test]
    fn ordinary_words_are_kept(text in "(tokens|secretary|passwords|cookies| |[0-9]){0,12}") {
        prop_assert_eq!(redact(&text), text);
    }
}

// ------------------------------------------------------------ skill files

/// Install, then any damage to the installed files, is reported as exactly that
/// drift; installing again repairs what install owns.
#[test]
fn skill_check_reports_the_drift_and_install_repairs_it() {
    let lab = Lab::new();
    let environment = lab.env();
    let dest = lab.path("skills-here");
    let run = |args: &[&str]| {
        let argv: Vec<String> = args
            .iter()
            .map(|arg| arg.to_string())
            .chain(["--json".into(), "--dest".into(), dest.display().to_string()])
            .collect();
        match PromptscopeDispatch::dispatch(&argv, "0.0.0-dev", &environment) {
            Action::Exit { code, stdout, .. } => (
                code,
                serde_json::from_str::<Value>(&stdout).unwrap_or(Value::Null),
            ),
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(run(&["skill", "check"]).0, 3);
    assert_eq!(run(&["skill", "install", "--dry-run"]).0, 0);
    assert!(!dest.exists(), "a dry run writes nothing");
    let (_, installed) = run(&["skill", "install"]);
    let name = installed["files"][0].as_str().unwrap().to_string();
    assert_eq!(run(&["skill", "check"]).0, 0);
    // A file cut short, gone, or an extra one, as a killed install leaves them.
    std::fs::write(dest.join(&name), "half").unwrap();
    std::fs::write(dest.join("mine.txt"), "keep").unwrap();
    let (code, report) = run(&["skill", "check"]);
    assert_eq!(code, 8);
    assert_eq!(report["different"], json!([name]));
    assert_eq!(report["extra"], json!(["mine.txt"]));
    std::fs::remove_file(dest.join(&name)).unwrap();
    assert_eq!(run(&["skill", "check"]).1["missing"], json!([name]));
    assert_eq!(run(&["skill", "install"]).0, 0);
    assert_eq!(
        std::fs::read_to_string(dest.join("mine.txt")).unwrap(),
        "keep"
    );
    assert_eq!(run(&["skill", "check"]).1["different"], json!([]));
}
