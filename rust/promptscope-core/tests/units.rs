//! Unit-level edges for the public modules: small tables, fallbacks, ordering,
//! redaction, text shapes, report fitting and live states.

use chrono::{TimeZone, Utc};
use promptscope_core::contract::JSONText;
use promptscope_core::environment::{LibraryRoots, PromptscopeEnvironment};
use promptscope_core::json::{
    compact_len, consider_heavy, content_text, count, double, epoch_millis, int,
    parse_catalog_skills, percent, sorted_document, string_value, CatalogPattern,
};
use promptscope_core::live::{
    sort_sessions, state_of, LiveEntry, LiveSession, LiveSnapshot, LiveState, ACTIVE_WINDOW_MS,
    IDLE_AFTER_MS, RECENT_MS, STALL_AFTER_MS, STARTING_MS,
};
use promptscope_core::log::{format_record, redact, Level, LogConfig};
use promptscope_core::models::{
    AgentSource, ByteFormat, HeavyResult, McpMeasure, NamedBytes, ReportText, SessionDigest,
    SessionRef, SessionReport, SkillMeasure, Slice, SliceKind, ToolMeasure,
};
use promptscope_core::order::StableOrder;
use promptscope_core::report_json::ReportJSON;
use promptscope_core::text::{
    agents_md, clean_query, clock_millis, dates_parse, for_each_line, mcp_servers, percent_decode,
    preview, read_text, sections, skill_name, skill_origin, skill_paths, skills, tail, user_query,
    JsonFile, Paths, SkillFiles, TrailLabel,
};
use promptscope_core::zstd::{LogText, ZstdCommand};
use promptscope_core::PromptscopeDispatch;
use serde_json::{json, Value};
use std::path::Path;

fn sample_ref() -> SessionRef {
    SessionRef {
        id: "pi:x".into(),
        source: AgentSource::Pi,
        session_id: "x".into(),
        title: "Sample".into(),
        cwd: "/work/app".into(),
        model: Some("m".into()),
        agent: Some("a".into()),
        created_at: None,
        updated_at: Some(Utc.timestamp_millis_opt(1_700_000_000_000).unwrap()),
        locator: "/tmp/session.jsonl".into(),
        transcript_bytes: 10,
        is_subagent: false,
        is_temporary: false,
        context_percent: Some(1.5),
        fingerprint: "f".into(),
    }
}

#[test]
fn environment_roots_under_and_live_directories() {
    let dir = tempfile::tempdir().unwrap();
    let roots = LibraryRoots::under(dir.path());
    assert_eq!(roots.grok, dir.path().join(".grok"));
    assert_eq!(roots.kiro, dir.path().join(".kiro"));
    assert_eq!(roots.omp, dir.path().join(".omp"));
    assert_eq!(roots.pi, dir.path().join(".pi"));
    assert_eq!(roots.devin, dir.path().join(".local/share/devin"));
    assert_eq!(roots.dsh, dir.path().join(".dsh"));
    assert_eq!(roots.claude, dir.path().join(".claude"));
    assert_eq!(roots.codex, dir.path().join(".codex"));
    assert_eq!(roots.cursor, dir.path().join(".cursor"));
    assert_eq!(roots.qoder, dir.path().join(".qoder"));
    assert_eq!(
        roots.qoder_ide,
        dir.path()
            .join("Library/Application Support/com.qoder.app.stable")
    );

    let before = Utc::now();
    let environment = PromptscopeEnvironment::new(roots.clone(), dir.path().join("skill"));
    assert_eq!(environment.roots, roots);
    assert_eq!(environment.skill_directory, dir.path().join("skill"));
    assert!(environment.now >= before);
    let scan = roots.scan();
    assert!(scan.sessions.is_empty());
    assert_eq!(scan.notes.len(), 11);
    let live = PromptscopeEnvironment::live();
    assert!(live.roots.grok.ends_with(".grok"));
    assert!(live.skill_directory.ends_with(".agents/skills/promptscope"));
}

#[test]
fn order_is_total_and_deterministic() {
    let mut tools = vec![
        ToolMeasure {
            name: "b".into(),
            definition_bytes: 5,
            calls: 2,
            result_bytes: 10,
        },
        ToolMeasure {
            name: "a".into(),
            definition_bytes: 50,
            calls: 2,
            result_bytes: 10,
        },
        ToolMeasure {
            name: "c".into(),
            definition_bytes: 0,
            calls: 3,
            result_bytes: 1,
        },
    ];
    let names = |list: Vec<ToolMeasure>| list.into_iter().map(|tool| tool.name).collect::<Vec<_>>();
    assert_eq!(
        names(StableOrder::tools_by_calls(tools.clone())),
        ["c", "a", "b"]
    );
    assert_eq!(
        names(StableOrder::tools_by_weight(tools.clone())),
        ["a", "b", "c"]
    );
    assert_eq!(
        names(StableOrder::tools_by_results(tools.clone())),
        ["a", "b", "c"]
    );
    assert_eq!(
        names(StableOrder::tools_by_calls_name(tools.clone())),
        ["c", "a", "b"]
    );
    tools.clear();
    assert!(names(StableOrder::tools_by_calls(tools)).is_empty());

    let skill = |name: &str, catalog: i64, reads: i64| SkillMeasure {
        name: name.into(),
        catalog_bytes: catalog,
        summary: String::new(),
        path: None,
        origin: "unknown".into(),
        disk_bytes: None,
        read_count: reads,
    };
    let list = vec![skill("b", 5, 1), skill("a", 5, 1), skill("c", 9, 0)];
    let catalog: Vec<String> = StableOrder::skills_by_catalog(list.clone())
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert_eq!(catalog, ["c", "a", "b"]);
    let reads: Vec<String> = StableOrder::skills_by_reads(list)
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert_eq!(reads, ["a", "b", "c"]);

    let mcp = |name: &str, bytes: i64| McpMeasure::new(name, bytes);
    let ordered: Vec<String> =
        StableOrder::mcp_by_catalog(vec![mcp("z", 4), mcp("a", 4), mcp("m", 9)])
            .into_iter()
            .map(|row| row.name)
            .collect();
    assert_eq!(ordered, ["m", "a", "z"]);

    let heavy = StableOrder::heavy(
        vec![("b".into(), 10), ("a".into(), 10), ("c".into(), 30)],
        2,
    );
    assert_eq!(
        heavy,
        vec![
            HeavyResult {
                rank: 1,
                tool: "c".into(),
                bytes: 30
            },
            HeavyResult {
                rank: 2,
                tool: "a".into(),
                bytes: 10
            }
        ]
    );
}

#[test]
fn byte_formats_and_plain_report_sections() {
    assert_eq!(ByteFormat::bytes(0), "0 B");
    assert_eq!(ByteFormat::bytes(2048), "2.0 KB");
    assert_eq!(ByteFormat::bytes(3 * 1024 * 1024), "3.0 MB");
    assert_eq!(ByteFormat::tokens(400), "~100");
    assert_eq!(ByteFormat::tokens(4_000_000), "~1.00M");
    assert_eq!(ByteFormat::tokens(40_000_000), "~10.00M");
    assert_eq!(ByteFormat::exact_tokens(999), "999");
    assert_eq!(ByteFormat::exact_tokens(1_500), "1.5k");
    assert_eq!(ByteFormat::exact_tokens(2_000_000), "2.00M");
    assert_eq!(ByteFormat::percent(1, 0), "0%");
    assert_eq!(ByteFormat::percent(1, 3), "33%");

    let mut report = SessionReport::empty(sample_ref(), "note one");
    report.truncated = false;
    report.standing = vec![
        Slice::new(SliceKind::System, 400),
        Slice::new(SliceKind::Skills, 40),
        Slice::new(SliceKind::Mcp, 40),
        Slice::new(SliceKind::Rules, 40),
        Slice::new(SliceKind::ToolDefs, 40),
        Slice::new(SliceKind::User, 40),
        Slice::new(SliceKind::Assistant, 40),
        Slice::new(SliceKind::ToolResult, 40),
        Slice::new(SliceKind::Reasoning, 40),
        Slice::new(SliceKind::Steering, 40),
        Slice::new(SliceKind::Other, 40),
    ];
    report.sections = vec![promptscope_core::SectionMeasure::new("one", 10, "body")];
    report.skills = vec![
        SkillMeasure {
            name: "found".into(),
            catalog_bytes: 1000,
            summary: "s".into(),
            path: Some("/skills/found/SKILL.md".into()),
            origin: "user".into(),
            disk_bytes: Some(2048),
            read_count: 2,
        },
        SkillMeasure {
            name: "gone".into(),
            catalog_bytes: 1000,
            summary: String::new(),
            path: None,
            origin: "unknown".into(),
            disk_bytes: None,
            read_count: 0,
        },
    ];
    report.mcp = vec![
        McpMeasure {
            name: "counted".into(),
            catalog_bytes: 100,
            tool_count: Some(3),
            status: "connected".into(),
            tools: vec![],
            blurb: String::new(),
        },
        McpMeasure {
            name: "uncounted".into(),
            catalog_bytes: 100,
            tool_count: None,
            status: "unknown".into(),
            tools: vec![],
            blurb: String::new(),
        },
    ];
    report.tools = vec![ToolMeasure {
        name: "Read".into(),
        definition_bytes: 10,
        calls: 1,
        result_bytes: 20,
    }];
    report.trajectory = vec![
        promptscope_core::TrajectoryEntry::new(0, None, 1, "tool", "Read"),
        promptscope_core::TrajectoryEntry::new(1, Some(5), 1, "assistant", "hi"),
    ];
    report.steering = vec![NamedBytes::new("CLAUDE.md", 100)];
    report.context_percent = Some(42.5);
    report.context_window = Some(200_000);
    report.prompt_tokens = Some(1234);
    let text = ReportText::plain(&report);
    for needle in [
        "Skill trong prompt",
        "disk ~512",
        "file not found",
        "MCP trong prompt",
        "3 tools",
        "tools ?",
        "Tool",
        "Trajectory  2 events  0 failed  timed",
        "Steering",
        "Recorded context: 42.5% / 200000 token",
        "Recorded input tokens: 1234",
        "note one",
        "Rules & user info",
    ] {
        assert!(text.contains(needle), "{needle}\n{text}");
    }
    report.context_window = None;
    report.context_percent = Some(5.0);
    report.trajectory = vec![promptscope_core::TrajectoryEntry::new(
        0, None, 1, "tool", "Read",
    )];
    let text = ReportText::plain(&report);
    assert!(text.contains("Recorded context: 5.0%\n"));
    assert!(text.contains("no clock"));
}

#[test]
fn models_slices_named_folders_and_digest() {
    for kind in SliceKind::ALL {
        assert!(!kind.raw().is_empty());
        assert!(!kind.label().is_empty());
    }
    let slice = Slice::new(SliceKind::System, 12);
    assert_eq!(slice.to_value(), json!({"kind": "system", "bytes": 12}));
    assert!(
        Slice::non_empty(vec![
            Slice::new(SliceKind::System, 0),
            Slice::new(SliceKind::User, 3)
        ])
        .len()
            == 1
    );

    let named = NamedBytes::new("n", 5);
    assert_eq!(named.detail, "");
    assert_eq!(named.to_value()["name"], "n");
    let detailed = NamedBytes::with_detail("n", 5, "d");
    assert_eq!(detailed.to_value()["detail"], "d");

    let mut reference = sample_ref();
    assert_eq!(reference.folder(), Path::new("/tmp"));
    reference.locator = "/tmp/session.json".into();
    assert_eq!(reference.folder(), Path::new("/tmp"));
    reference.locator = "/tmp/folder".into();
    assert_eq!(reference.folder(), Path::new("/tmp/folder"));
    let value = reference.to_value();
    assert_eq!(value["id"], "pi:x");
    assert_eq!(value["contextPercent"], 1.5);
    assert!(!reference.is_noise());
    reference.is_subagent = true;
    assert!(reference.is_noise());

    // close_entry guards
    let mut entries = vec![promptscope_core::TrajectoryEntry::new(
        0,
        Some(10),
        1,
        "tool",
        "x",
    )];
    promptscope_core::close_entry(&mut entries, None, Some(20), 5, true);
    promptscope_core::close_entry(&mut entries, Some(9), Some(20), 5, true);
    promptscope_core::close_entry(&mut entries, Some(0), Some(10), 5, true);
    assert_eq!(entries[0].bytes, 5);
    assert!(entries[0].failed);
    assert_eq!(entries[0].duration_ms, None);
    promptscope_core::close_entry(&mut entries, Some(0), Some(30), 1, false);
    assert_eq!(entries[0].duration_ms, Some(20));

    let digest = SessionDigest {
        id: "pi:x".into(),
        fingerprint: "f".into(),
        standing: vec![Slice::new(SliceKind::System, 8)],
        transcript_bytes: 10,
        skills: vec![],
        mcp: vec![],
        context_percent: Some(2.0),
        context_window: Some(1000),
        prompt_tokens: Some(7),
    };
    assert_eq!(digest.standing_bytes(), 8);
    assert!(!digest.id.is_empty());
}

#[test]
fn agent_source_parse_and_json_helpers() {
    for source in AgentSource::ALL {
        assert_eq!(AgentSource::parse(source.raw()), Some(source));
        assert!(!source.label().is_empty());
        let value = source.capabilities().to_value();
        assert!(value.is_object());
    }
    assert_eq!(AgentSource::parse("nope"), None);

    assert_eq!(int(Some(&json!(4))), Some(4));
    assert_eq!(int(Some(&json!(4.9))), Some(4));
    assert_eq!(int(Some(&json!("4"))), None);
    assert_eq!(int(None), None);
    assert_eq!(count(Some(&json!(-1))), None);
    assert_eq!(count(Some(&json!(1.0e18))), Some(1 << 53));
    assert_eq!(percent(Some(&json!(-0.5))), None);
    assert_eq!(percent(Some(&json!(0.5))), Some(0.5));
    assert_eq!(double(Some(&json!(1.5))), Some(1.5));
    assert_eq!(double(Some(&json!("x"))), None);
    assert_eq!(string_value(None), "");
    assert_eq!(string_value(Some(&json!("x"))), "x");
    assert_eq!(string_value(Some(&json!({"a/b": 1}))).len(), 10);
    assert!(string_value(Some(&json!({"a/b": 1}))).contains("\\/"));
    assert_eq!(content_text(None), "");
    assert_eq!(content_text(Some(&json!("x"))), "x");
    assert_eq!(
        content_text(Some(&json!(["a", {"text": "b"}, {"text": 1}]))),
        "a\nb"
    );
    assert_eq!(content_text(Some(&json!({"text": "b"}))), "");
    assert_eq!(epoch_millis(Some(&json!(1_000))), None);
    assert_eq!(
        epoch_millis(Some(&json!(1_700_000_000_000i64))),
        Some(1_700_000_000_000)
    );
    assert_eq!(compact_len(&json!({"p": "a/b"})), 12);
    assert_eq!(
        sorted_document(&json!({"b": [1.0, 1.5], "a": {"c": 2}})),
        "{\"a\":{\"c\":2},\"b\":[1,1.5]}"
    );

    let mut heavy = Vec::new();
    consider_heavy(&mut heavy, "zero", 0);
    for index in 0..10 {
        consider_heavy(&mut heavy, &format!("t{index}"), index + 1);
    }
    assert_eq!(heavy.len(), 8);
    assert_eq!(heavy[0].0, "t9");

    let bold = "# Skills\n- **alpha**: first\n  more\n- **alpha**: second longer\n- **bad**:\n- **nocolon** text\n- **x**\n  : late\n";
    let parsed = parse_catalog_skills(bold, CatalogPattern::Bold, "dev");
    let names: Vec<&str> = parsed.iter().map(|skill| skill.name.as_str()).collect();
    assert_eq!(names, ["alpha", "bad", "x"]);
    assert!(parsed[0].catalog_bytes > 0);

    let backtick =
        "  - `one`: first\n      line\n- `two`\n- `x`: y\n- `s p`: bad\n- `   `: empty\n";
    let parsed = parse_catalog_skills(backtick, CatalogPattern::Backtick, "dsh");
    let names: Vec<&str> = parsed.iter().map(|skill| skill.name.as_str()).collect();
    assert_eq!(names, ["one", "x", "s p"]);
}

#[test]
fn json_file_and_line_readers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("value.json");
    std::fs::write(&path, "{\"a\":1}").unwrap();
    assert!(JsonFile::object(&path, 100).is_some());
    assert!(JsonFile::object(&path, 1).is_none());
    assert!(JsonFile::object(&dir.path().join("missing"), 100).is_none());
    std::fs::write(&path, "[1,2]").unwrap();
    assert!(JsonFile::object(&path, 100).is_none());
    std::fs::write(&path, "nope").unwrap();
    assert!(JsonFile::object(&path, 100).is_none());
    assert!(JsonFile::line_object("[1]").is_none());
    assert!(JsonFile::line_object("{\"a\":1}").is_some());
    assert!(JsonFile::line_object("nope").is_none());

    let lines = dir.path().join("lines.txt");
    std::fs::write(&lines, "a\nb\nc").unwrap();
    let mut seen = Vec::new();
    let truncated = for_each_line(&lines, 100, |line| {
        seen.push(line.to_string());
        true
    });
    assert!(!truncated);
    assert_eq!(seen, ["a", "b", "c"]);
    let mut stopped = Vec::new();
    let truncated = for_each_line(&lines, 100, |line| {
        stopped.push(line.to_string());
        false
    });
    assert!(!truncated);
    assert_eq!(stopped, ["a"]);
    assert!(!for_each_line(&dir.path().join("missing"), 100, |_| true));
    assert_eq!(read_text(&lines, 100), ("a\nb\nc".to_string(), false));
    assert_eq!(tail(&lines, 2), "\nc");
    assert_eq!(tail(&lines, 0), "");
    assert_eq!(tail(&dir.path().join("missing"), 10), "");
    assert_eq!(read_text(&dir.path().join("missing"), 10).0, "");
    assert!(for_each_line(&lines, 0, |_| true));
}

#[test]
fn clocks_dates_preview_and_queries() {
    assert_eq!(clock_millis(None), None);
    assert_eq!(
        clock_millis(Some(&json!("2026-10-20T10:00:00Z"))),
        Some(
            Utc.with_ymd_and_hms(2026, 10, 20, 10, 0, 0)
                .unwrap()
                .timestamp_millis()
        )
    );
    assert_eq!(
        clock_millis(Some(&json!("1700000000000"))),
        Some(1_700_000_000_000)
    );
    assert_eq!(
        clock_millis(Some(&json!("1700000000"))),
        Some(1_700_000_000_000)
    );
    assert_eq!(clock_millis(Some(&json!("1000"))), None);
    assert_eq!(clock_millis(Some(&json!("bad"))), None);
    assert_eq!(
        clock_millis(Some(&json!(1_700_000_000i64))),
        Some(1_700_000_000_000)
    );
    assert_eq!(
        clock_millis(Some(&json!(1_700_000_000_000.5f64))),
        Some(1_700_000_000_000)
    );
    assert_eq!(clock_millis(Some(&json!(true))), None);

    assert_eq!(dates_parse(""), None);
    assert_eq!(
        dates_parse("2026-10-20"),
        Some(Utc.with_ymd_and_hms(2026, 10, 20, 0, 0, 0).unwrap())
    );
    assert!(dates_parse("2026-10-20T10:00:00.123Z").is_some());
    assert!(dates_parse("2026-10-20T10:00:00Z").is_some());
    assert!(dates_parse("2026-10-20T10:00:00+07:00").is_some());
    assert!(dates_parse("2026-10-20 10:00").is_none());

    assert_eq!(preview("  a   b  ", 10), "a b");
    assert_eq!(preview("abcdef", 3), "ab…");
    assert_eq!(user_query("no tag"), None);
    assert_eq!(
        user_query("x<user_query>hello</user_query>y").as_deref(),
        Some("hello")
    );
    assert_eq!(
        user_query(&format!("<user_query>{}</user_query>", "x".repeat(10)))
            .unwrap()
            .len(),
        10
    );
    assert_eq!(
        user_query(&format!("<user_query>{}", "y".repeat(600)))
            .unwrap()
            .len(),
        500
    );

    assert_eq!(
        clean_query("<environment_context>x</environment_context> hello").as_deref(),
        Some("hello")
    );
    assert_eq!(clean_query("<system-reminder>only</system-reminder>"), None);
    assert_eq!(clean_query("<command-name>x</command-name>"), None);
    assert_eq!(clean_query("<local-command-x>"), None);
    assert_eq!(clean_query("<bash-input>x"), None);
    assert_eq!(
        clean_query("Caveat: The messages below were generated"),
        None
    );
    assert_eq!(
        clean_query("# AGENTS.md instructions for /w\n<INSTRUCTIONS>x</INSTRUCTIONS> real")
            .as_deref(),
        Some("real")
    );
    assert_eq!(
        agents_md("# AGENTS.md instructions for /w\n<INSTRUCTIONS>x</INSTRUCTIONS> after"),
        Some("# AGENTS.md instructions for /w\n<INSTRUCTIONS>x</INSTRUCTIONS>")
    );
    assert_eq!(agents_md("other"), None);
    assert_eq!(agents_md("# AGENTS.md instructions for /w\nno end"), None);
}

#[test]
fn sections_skills_mcp_and_paths() {
    let text = "preamble line\n<one>\ninside\n<two>\ninner\n</two>\n</one>\n<unclosed>\nrest\n";
    let found = sections(text);
    let names: Vec<&str> = found.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["preamble", "one", "unclosed"]);
    assert_eq!(
        found[1].bytes as usize,
        "<one>\ninside\n<two>\ninner\n</two>\n</one>\n".len()
    );
    assert_eq!(found[1].preview, "inside <two> inner </two>");
    let weird = sections("<1bad>\nx\n</1bad>\n<a b='c'>\ny\n</a>\n<self/>\nnot a tag\n");
    assert!(weird.iter().any(|s| s.name == "a"));
    assert!(sections("").is_empty());
    assert!(sections("<a>\n").iter().any(|s| s.name == "a"));
    assert!(sections("plain").iter().any(|s| s.name == "preamble"));

    let catalog = "skills are available:\n- alpha: does things\n  Use when: you need alpha\n  Absolute path: /home/u/.claude/skills/alpha/SKILL.md\n- beta: second\n- bad name: ignored\n- gamma: last\nnext paragraph\n";
    let list = skills(catalog);
    let names: Vec<&str> = list.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["alpha", "beta", "gamma"]);
    assert!(list[0].summary.contains("you need alpha"));
    assert_eq!(list[0].origin, "user");
    assert_eq!(
        list[0].path.as_deref(),
        Some("/home/u/.claude/skills/alpha/SKILL.md")
    );
    assert!(skills("nothing").is_empty());
    let malformed = skills("skills are available:\n- : empty\n- no colon\n- bad name: x\n");
    assert!(malformed.is_empty(), "{malformed:?}");
    let trailing = skills("skills are available:\n- trailing:");
    assert_eq!(trailing.len(), 1);
    assert_eq!(trailing[0].name, "trailing");

    let mcp = "MCP servers connected:\n- files (2 tools): reads files\n  second line\n- authy (auth): needs login\nfailed to connect:\n- offline (1 tool): gone\n- bare\n";
    let servers = mcp_servers(mcp);
    let info: Vec<(&str, &str, Option<i64>)> = servers
        .iter()
        .map(|s| (s.name.as_str(), s.status.as_str(), s.tool_count))
        .collect();
    assert_eq!(
        info,
        vec![
            ("files", "connected", Some(2)),
            ("authy", "auth", None),
            ("offline", "failed", Some(1))
        ]
    );
    assert!(servers[0].blurb.contains("reads files second line"));
    assert!(mcp_servers("no servers").is_empty());
    assert!(mcp_servers("MCP servers connected:\n- no paren\n- (1 tool): x\n").is_empty());

    assert!(Paths::is_temporary("/tmp/x"));
    assert!(Paths::is_temporary("/private/tmp/x"));
    assert!(Paths::is_temporary("/var/folders/x"));
    assert!(Paths::is_temporary("/private/var/folders/x"));
    assert!(!Paths::is_temporary("/work"));
    assert_eq!(Paths::short("/work/app"), "app");
    assert_eq!(Paths::short("/work/app/"), "app");
    assert_eq!(Paths::short(""), "");
    assert_eq!(Paths::short("/"), "/");
    assert_eq!(Paths::short("/work/my%20app"), "my app");
    assert_eq!(percent_decode("%zz%2"), "%zz%2");
    assert_eq!(percent_decode("%FF"), "\u{FFFD}");
    assert_eq!(percent_decode("a%2Fb"), "a/b");

    assert_eq!(
        skill_paths("read /a/skills/x/SKILL.md and \\/b\\/skills\\/y\\/SKILL.md then SKILL.md"),
        vec![
            "/a/skills/x/SKILL.md".to_string(),
            "/b/skills/y/SKILL.md".to_string()
        ]
    );
    assert!(skill_paths("SKILL.md").is_empty());
    assert_eq!(skill_name("/a/skills/x/SKILL.md").as_deref(), Some("x"));
    assert_eq!(skill_name("/a/skills/bad name/SKILL.md"), None);
    assert_eq!(skill_name("/a/other/SKILL.md"), None);
    assert_eq!(skill_name("SKILL.md"), None);
    assert_eq!(skill_origin(None), "unknown");
    assert_eq!(
        skill_origin(Some("/a/bundled/skills/x/SKILL.md")),
        "bundled"
    );
    assert_eq!(skill_origin(Some("/a/.grok/bundled/x")), "bundled");
    for root in [
        ".grok",
        ".kiro",
        ".agents",
        ".pi/agent",
        ".omp/agent",
        ".config/devin",
        ".claude",
        ".codex",
        ".cursor",
        ".qoder",
    ] {
        assert_eq!(
            skill_origin(Some(&format!("/home/u/{root}/skills/x/SKILL.md"))),
            "user",
            "{root}"
        );
    }
    assert_eq!(
        skill_origin(Some("/project/.claude/skills/x/SKILL.md")),
        "user"
    );
    assert_eq!(skill_origin(Some("/project/skills/x/SKILL.md")), "project");

    let dir = tempfile::tempdir().unwrap();
    assert_eq!(SkillFiles::disk_bytes(None), None);
    assert_eq!(SkillFiles::disk_bytes(Some("")), None);
    assert_eq!(SkillFiles::disk_bytes(Some("/no/such/file")), None);
    let file = dir.path().join("SKILL.md");
    std::fs::write(&file, "body").unwrap();
    assert_eq!(
        SkillFiles::disk_bytes(Some(file.to_str().unwrap())),
        Some(4)
    );
    assert_eq!(
        SkillFiles::disk_bytes(Some(&format!("file://{}", file.to_str().unwrap()))),
        Some(4)
    );
    assert_eq!(
        SkillFiles::disk_bytes(Some(dir.path().to_str().unwrap())),
        Some(4)
    );
    let empty_dir = tempfile::tempdir().unwrap();
    assert_eq!(
        SkillFiles::disk_bytes(Some(empty_dir.path().to_str().unwrap())),
        None
    );
}

#[test]
fn trail_labels_and_failure_detection() {
    assert_eq!(TrailLabel::tool("Read", None, None), "Read");
    assert_eq!(
        TrailLabel::tool("Read", Some(&json!({"path": "/a/b"})), None),
        "Read · /a/b"
    );
    assert_eq!(
        TrailLabel::tool("Read", Some(&json!("{\"file_path\":\"/x\"}")), None),
        "Read · /x"
    );
    assert_eq!(
        TrailLabel::tool("Read", Some(&json!("not json")), None),
        "Read"
    );
    assert_eq!(
        TrailLabel::tool("T", Some(&json!({"name": "n"})), Some("intent")),
        "T · intent"
    );
    assert_eq!(TrailLabel::tool("T", Some(&json!({"name": ""})), None), "T");
    assert_eq!(TrailLabel::tool("T", Some(&json!(true)), None), "T");

    assert!(!TrailLabel::is_subagent("output_file"));
    assert!(!TrailLabel::is_subagent("result"));
    assert!(TrailLabel::is_subagent("SubAgent"));
    assert!(TrailLabel::is_subagent("task"));
    assert!(TrailLabel::is_subagent("workflow"));
    assert!(!TrailLabel::is_subagent("Read"));

    assert!(TrailLabel::looks_failed("Tool rejected: no"));
    assert!(TrailLabel::looks_failed("Error: bad"));
    assert!(TrailLabel::looks_failed("Failed to run"));
    assert!(TrailLabel::looks_failed("validation failed"));
    assert!(!TrailLabel::looks_failed(&format!(
        "{} validation failed",
        "x".repeat(600)
    )));
    assert!(TrailLabel::looks_failed(&format!(
        "{}Exit code: 2",
        "x".repeat(100)
    )));
    assert!(TrailLabel::looks_failed("Exit code: -1"));
    assert!(!TrailLabel::looks_failed("Exit code: 0"));
    assert!(!TrailLabel::looks_failed("Exit code: "));
    assert!(!TrailLabel::looks_failed("ok"));
}

#[test]
fn trailer_redaction_cases() {
    let cases = [
        ("token: 'quoted value' next", "token: '*** value' next"),
        ("token = \"a b\"", "token = \"a b\""),
        ("token : x", "token : x"),
        ("token=Bearer abc.def", "token=***"),
        ("password=Basic dXNlcg==", "password=***"),
        ("secret: Token abc", "secret: ***"),
        ("api-key=x", "api-key=***"),
        ("x-api-key: y", "x-api-key: ***"),
        ("token=\"\"", "token=\"\""),
        ("x_token=abc", "x_token=abc"),
        ("xoxb-abcdefgh12345678", "***"),
        ("ghp_short", "ghp_short"),
        ("AKIAABCDEFGH12345678", "***"),
        ("github_pat_abcdefgh12345678", "***"),
        ("cookie: a=b; c=d", "cookie: ***; c=d"),
    ];
    for (input, expected) in cases {
        assert_eq!(redact(input), expected, "{input}");
    }
    assert!(redact(&format!("prefix token={}", "a".repeat(10))).ends_with("***"));
    assert!(format_record(Level::Error, "t", "line").contains(" ERROR t: line"));
    assert!(format_record(Level::Off, "t", "x").contains("OFF"));
    assert!(format_record(Level::Off, "t", "x").contains(" t: x"));
}

#[test]
fn log_config_resolution_edges() {
    let env = |pairs: &[(&str, &str)]| {
        let map: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |key: &str| map.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
    };
    let args = |items: &[&str]| items.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    for (text, level) in [
        ("off", Level::Off),
        ("none", Level::Off),
        ("0", Level::Off),
        ("error", Level::Error),
        ("warn", Level::Warn),
        ("warning", Level::Warn),
        ("info", Level::Info),
        ("debug", Level::Debug),
        ("trace", Level::Trace),
        (" DEBUG ", Level::Debug),
    ] {
        assert_eq!(Level::parse(text), Some(level), "{text}");
    }
    assert_eq!(Level::parse("loud"), None);
    assert_eq!(Level::Off.label(), "OFF");
    assert_eq!(Level::Error.label(), "ERROR");
    assert_eq!(Level::Warn.label(), "WARN");
    assert_eq!(Level::Info.label(), "INFO");
    assert_eq!(Level::Debug.label(), "DEBUG");
    assert_eq!(Level::Trace.label(), "TRACE");

    assert!(LogConfig::resolve(&args(&["--log-level="]), &env(&[])).is_err());
    assert!(LogConfig::resolve(&args(&["--log-file="]), &env(&[])).is_err());
    assert!(LogConfig::resolve(&args(&["--log-file"]), &env(&[])).is_err());
    assert!(LogConfig::resolve(&args(&["--log-level", "-v"]), &env(&[])).is_err());
    let (config, rest) =
        LogConfig::resolve(&args(&["--log-file=x.log", "--verbose", "scan"]), &env(&[])).unwrap();
    assert_eq!(config.file, Some("x.log".into()));
    assert_eq!(config.level, Level::Info);
    assert_eq!(rest, args(&["scan"]));
    let (config, _) = LogConfig::resolve(
        &args(&["scan"]),
        &env(&[("PROMPTSCOPE_LOG", "  "), ("PROMPTSCOPE_DEBUG", "yes")]),
    )
    .unwrap();
    assert_eq!(config.level, Level::Debug);
    let (config, _) =
        LogConfig::resolve(&args(&["scan"]), &env(&[("PROMPTSCOPE_LOG_FILE", "  ")])).unwrap();
    assert_eq!(config.file, None);
    let (config, _) =
        LogConfig::resolve(&args(&["-v", "-v", "-v", "-v", "scan"]), &env(&[])).unwrap();
    assert_eq!(config.level, Level::Trace);
    let (config, rest) = LogConfig::resolve(&args(&["--debug=x", "scan"]), &env(&[])).unwrap();
    assert_eq!(config.level, Level::Off);
    assert_eq!(rest, args(&["--debug=x", "scan"]));
}

#[test]
fn report_json_modes_fit_and_redact() {
    let report = SessionReport::empty(sample_ref(), "note");
    let payload = ReportJSON::payload(&report);
    for key in ReportJSON::SECTION_KEYS {
        assert!(payload.get(key).is_some(), "{key}");
    }
    let summary = ReportJSON::summary(&report);
    assert_eq!(summary["standingBytes"], 0);
    assert_eq!(summary["contextPercent"], Value::Null);
    assert_eq!(summary["counts"]["entries"], 0);

    let redacted = ReportJSON::redacted(&json!({
        "sections": [{"preview": "secret"}, "plain"],
        "skills": "not an array",
        "entries": [{"label": "x"}, null],
    }));
    assert_eq!(redacted["sections"][0]["preview"], Value::Null);
    assert_eq!(redacted["sections"][1], "plain");
    assert_eq!(redacted["skills"], json!([]));
    assert_eq!(redacted["entries"][0]["label"], Value::Null);
    assert_eq!(redacted["entries"][1], Value::Null);

    let selected = ReportJSON::selecting(&payload, &["standing".into(), "missing".into()]);
    assert_eq!(selected["missing"], json!([]));
    assert_eq!(selected["standing"], json!([]));

    let small = ReportJSON::fitted(&payload, 50);
    assert_eq!(small["truncated"], true);
    let fitted = ReportJSON::fitted(
        &json!({"entries": [1], "notes": ["a"], "truncated": false}),
        1,
    );
    assert_eq!(fitted["truncated"], true);
    let same = ReportJSON::fitted(&payload, 10_000);
    assert_eq!(same, payload);
}

#[test]
fn live_state_names_ranks_and_aging() {
    let states = [
        LiveState::Unknown,
        LiveState::Starting,
        LiveState::Waiting,
        LiveState::Working,
        LiveState::Idle,
        LiveState::Stalled,
        LiveState::Error,
    ];
    assert_eq!(
        states.iter().map(|s| s.raw()).collect::<Vec<_>>(),
        ["unknown", "starting", "waiting", "working", "idle", "stalled", "error"]
    );
    assert_eq!(
        states.iter().map(|s| s.rank()).collect::<Vec<_>>(),
        [6, 3, 4, 2, 5, 1, 0]
    );
    let open = LiveEntry {
        turn: 1,
        kind: "user".into(),
        label: String::new(),
        at: Some(0),
        duration_ms: None,
        failed: false,
        tokens: None,
    };
    for kind in [
        "tool",
        "user",
        "reasoning",
        "subagent",
        "compaction",
        "retry",
    ] {
        let mut entry = open.clone();
        entry.kind = kind.into();
        assert_eq!(
            state_of(Some(&entry), Some(RECENT_MS)),
            LiveState::Working,
            "{kind}"
        );
        assert_eq!(
            state_of(Some(&entry), Some(STALL_AFTER_MS)),
            LiveState::Stalled,
            "{kind}"
        );
    }
    let mut aborted = open.clone();
    aborted.kind = "aborted".into();
    assert_eq!(
        state_of(Some(&aborted), Some(RECENT_MS)),
        LiveState::Working
    );
    assert_eq!(
        state_of(Some(&aborted), Some(RECENT_MS + 1)),
        LiveState::Waiting
    );

    let entry = LiveEntry {
        turn: 2,
        kind: "tool".into(),
        label: "Read".into(),
        at: Some(1_000),
        duration_ms: Some(50),
        failed: false,
        tokens: Some(3),
    };
    let mut reference = sample_ref();
    reference.updated_at = None;
    let mut report = SessionReport::empty(reference, "");
    report.trajectory = vec![promptscope_core::TrajectoryEntry::new(
        0,
        Some(1_000),
        2,
        "assistant",
        "hi",
    )];
    let session = LiveSession::from_report(&report, 2_000);
    assert_eq!(session.turn, 2);
    assert_eq!(session.idle_ms, Some(1_000));
    assert_eq!(session.state, LiveState::Working);
    assert!(!session.is_idle());
    assert_eq!(session.to_value()["state"], "working");
    let later = session.at(1_000 + RECENT_MS + 1);
    assert_eq!(later.state, LiveState::Waiting);
    let mut idle = later.clone();
    idle.state = LiveState::Idle;
    assert!(idle.is_idle());
    assert_eq!(entry.to_value()["durationMs"], 50);
    assert_eq!(entry.to_value()["label"], "Read");

    let mut sessions = vec![
        LiveSession {
            id: "b".into(),
            ..session.clone()
        },
        LiveSession {
            id: "a".into(),
            ..session.clone()
        },
        LiveSession {
            id: "c".into(),
            idle_ms: None,
            ..session.clone()
        },
    ];
    sessions[0].state = LiveState::Waiting;
    sessions[1].state = LiveState::Waiting;
    sessions[2].state = LiveState::Waiting;
    sessions[0].idle_ms = Some(5);
    sessions[1].idle_ms = Some(5);
    sort_sessions(&mut sessions);
    let ids: Vec<&str> = sessions.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["a", "b", "c"]);

    let snapshot = LiveSnapshot::new(1, 5, false, ACTIVE_WINDOW_MS, vec![session], vec![]);
    assert_eq!(snapshot.to_value()["idleAfterMs"], IDLE_AFTER_MS);
    assert_eq!(snapshot.to_value()["stallAfterMs"], STALL_AFTER_MS);
    assert_eq!(STARTING_MS, 60_000);
    assert_eq!(ACTIVE_WINDOW_MS, 30 * 60 * 1000);
}

#[test]
fn zstd_notes_and_missing_inputs() {
    let full = LogText {
        text: "x".into(),
        truncated: true,
        partial: true,
    };
    let notes = full.notes(1024 * 1024);
    assert_eq!(notes.len(), 2);
    assert!(notes[0].contains("1 MB"));
    assert!(LogText {
        text: String::new(),
        truncated: false,
        partial: false
    }
    .notes(1024)
    .is_empty());
    assert!(
        LogText {
            text: String::new(),
            truncated: true,
            partial: false
        }
        .notes(1024 * 1024)
        .len()
            == 1
    );
    assert!(
        LogText {
            text: String::new(),
            truncated: false,
            partial: true
        }
        .notes(1024)
        .len()
            == 1
    );

    let dir = tempfile::tempdir().unwrap();
    assert!(ZstdCommand::inflate(&dir.path().join("missing.zst"), 1024).is_none());
    assert!(ZstdCommand::inflate(&dir.path().join("missing.zst"), 0).is_none());
    assert!(ZstdCommand::inflate(&dir.path().join("missing.zst"), -5).is_none());
}

#[test]
fn contract_helpers_and_text_errors() {
    assert!(PromptscopeDispatch::root_help().contains("usage:"));
    assert!(PromptscopeDispatch::version_help().contains("version"));
    assert!(PromptscopeDispatch::schema_help().contains("schema"));
    assert!(PromptscopeDispatch::api_help().contains("api"));
    assert!(PromptscopeDispatch::report_help().contains("report"));
    assert!(PromptscopeDispatch::scan_help().contains("scan"));
    assert!(PromptscopeDispatch::watch_help().contains("watch"));
    assert!(PromptscopeDispatch::sessions_help().contains("sessions"));
    assert!(PromptscopeDispatch::sessions_list_help().contains("source"));
    assert!(PromptscopeDispatch::sessions_show_help().contains("id"));
    assert!(PromptscopeDispatch::skill_help().contains("skill"));
    assert!(PromptscopeDispatch::update_help().contains("update"));
    assert!(PromptscopeDispatch::source_list().contains("qoder-cli"));
    assert_eq!(
        JSONText::error("usage", 2, "bad", None),
        "{\"error\":{\"code\":\"usage\",\"exit\":2,\"message\":\"bad\"}}"
    );
    assert_eq!(
        JSONText::error_lines("bad", Some("hint")),
        "promptscope: bad\nhint: hint\n"
    );
    assert_eq!(JSONText::error_lines("bad", None), "promptscope: bad\n");
    assert_eq!(
        JSONText::document(&json!({"b": 1, "a": 2})),
        "{\"a\":2,\"b\":1}"
    );
    assert_eq!(JSONText::string("a\"b"), "\"a\\\"b\"");
    for code in [2, 3, 4, 5, 6, 7, 8, 99] {
        let action = PromptscopeDispatch::finish(code, "m", None, true);
        if let promptscope_core::Action::Exit {
            code: got,
            stdout,
            stderr,
        } = action
        {
            assert_eq!(got, code);
            assert!(stderr.is_empty());
            assert!(stdout.contains("\"exit\":"));
        } else {
            panic!("finish must exit");
        }
    }
    let again = PromptscopeDispatch::usage("m", "h", false);
    if let promptscope_core::Action::Exit {
        code,
        stdout,
        stderr,
    } = again
    {
        assert_eq!(code, 2);
        assert!(stdout.is_empty());
        assert!(stderr.ends_with("hint: h\n"));
    }
}
