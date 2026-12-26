use crate::analyzers::codex::CodexLog;
use crate::analyzers::dsh::DshLog;
use crate::assets::EmbeddedSkill;
use crate::contract::{parsed_schema, Action, PromptscopeDispatch};
use crate::environment::PromptscopeEnvironment;
use crate::json::sort_value;
use crate::models::{AgentSource, LibraryScan, SessionRef, SessionReport, TrajectoryEntry};
use crate::report_json::ReportJSON;
use crate::scanner::SessionAnalyzer;
use crate::text::{dates_parse, file_size, for_each_line, is_dir, utc_string, JsonFile};
use crate::watch::WatchOptions;
use crate::zstd::LogText;
use chrono::{DateTime, Duration, Utc};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::time::Duration as StdDuration;

// ---------------------------------------------------------------- parsing

#[derive(Clone, Debug, Default)]
pub struct ParsedCommand {
    pub help: bool,
    pub json: bool,
    pub bools: HashSet<String>,
    pub values: HashMap<String, String>,
    pub repeated: HashMap<String, Vec<String>>,
    pub positionals: Vec<String>,
    pub problem: Option<String>,
}

/// Accepts `--name value`, `--name=value`, repeats split on commas, and a later
/// `--json` still selects the JSON error form.
pub fn parse_command(
    args: &[String],
    bools: &[&str],
    values: &[&str],
    repeats: &[&str],
) -> ParsedCommand {
    let has_json = args.iter().any(|arg| arg == "--json");
    let finish = |mut parsed: ParsedCommand| {
        if has_json {
            parsed.json = true;
        }
        parsed
    };
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        return finish(ParsedCommand {
            help: true,
            json: has_json,
            ..ParsedCommand::default()
        });
    }
    let mut parsed = ParsedCommand::default();
    let mut index = 0usize;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--" {
            parsed.positionals.extend(args[index + 1..].iter().cloned());
            break;
        }
        if !arg.starts_with('-') {
            parsed.positionals.push(arg.clone());
            index += 1;
            continue;
        }
        let (body, inline) = if let Some(rest) = arg.strip_prefix("--") {
            match rest.split_once('=') {
                Some((name, value)) => (name.to_string(), Some(value.to_string())),
                None => (rest.to_string(), None),
            }
        } else {
            parsed.problem = Some(format!("unknown flag: {arg}"));
            return finish(parsed);
        };
        if body.is_empty() {
            parsed.problem = Some(format!("unknown flag: {arg}"));
            return finish(parsed);
        }
        if bools.contains(&body.as_str()) {
            if inline.is_some() {
                parsed.problem = Some(format!("--{body} does not take a value"));
                return finish(parsed);
            }
            if parsed.bools.contains(&body) {
                parsed.problem = Some(format!("duplicate flag: --{body}"));
                return finish(parsed);
            }
            if body == "json" {
                parsed.json = true;
            }
            parsed.bools.insert(body);
            index += 1;
            continue;
        }
        if values.contains(&body.as_str()) || repeats.contains(&body.as_str()) {
            let raw = match inline {
                Some(value) => value,
                None => {
                    let next = index + 1;
                    match args.get(next) {
                        Some(value) if !value.starts_with('-') => {
                            index += 1;
                            value.clone()
                        }
                        _ => {
                            parsed.problem = Some(format!("missing value for --{body}"));
                            return finish(parsed);
                        }
                    }
                }
            };
            if raw.is_empty() {
                parsed.problem = Some(format!("missing value for --{body}"));
                return finish(parsed);
            }
            if repeats.contains(&body.as_str()) {
                let parts: Vec<String> = raw
                    .split(',')
                    .map(str::trim)
                    .filter(|part| !part.is_empty())
                    .map(str::to_string)
                    .collect();
                if parts.is_empty() {
                    parsed.problem = Some(format!("missing value for --{body}"));
                    return finish(parsed);
                }
                parsed.repeated.entry(body).or_default().extend(parts);
            } else {
                let previous = parsed.values.insert(body.clone(), raw);
                if previous.is_some() {
                    parsed.problem = Some(format!("duplicate flag: --{body}"));
                    return finish(parsed);
                }
            }
            index += 1;
            continue;
        }
        parsed.problem = Some(format!("unknown flag: --{body}"));
        return finish(parsed);
    }
    finish(parsed)
}

fn ok(text: String) -> Action {
    Action::Exit {
        code: 0,
        stdout: text,
        stderr: String::new(),
    }
}

fn json_ok(object: &Value, failure: &str) -> Action {
    let mut copy = object.clone();
    sort_value(&mut copy);
    match serde_json::to_string(&copy) {
        Ok(text) => ok(format!("{text}\n")),
        Err(_) => PromptscopeDispatch::finish(5, failure, None, true),
    }
}

fn usage(message: &str, hint: &str, json: bool) -> Action {
    PromptscopeDispatch::usage(message, hint, json)
}

// ---------------------------------------------------------------- scan

pub fn scan_command(args: &[String], environment: &PromptscopeEnvironment) -> Action {
    let parsed = parse_command(args, &["json"], &[], &[]);
    if parsed.help {
        return ok(format!("{}\n", PromptscopeDispatch::scan_help()));
    }
    if let Some(problem) = parsed.problem {
        return usage(&problem, "run: promptscope scan --help", parsed.json);
    }
    if let Some(extra) = parsed.positionals.first() {
        return usage(
            &format!("unexpected argument: {extra}"),
            "run: promptscope scan --help",
            parsed.json,
        );
    }
    let scan = environment.roots.scan();
    if !parsed.json {
        return ok(scan_text(&scan));
    }
    let mut by_source = Map::new();
    for source in AgentSource::ALL {
        by_source.insert(source.raw().to_string(), Value::from(0));
    }
    for session in &scan.sessions {
        let key = session.source.raw();
        let count = by_source.get(key).and_then(Value::as_i64).unwrap_or(0);
        by_source.insert(key.to_string(), Value::from(count + 1));
    }
    json_ok(
        &json!({
            "sessions": scan.sessions.len(),
            "bySource": by_source,
            "skippedEmptyCli": scan.skipped_empty_cli,
            "notes": scan.notes,
        }),
        "could not write scan",
    )
}

fn scan_text(scan: &LibraryScan) -> String {
    let mut counts: HashMap<AgentSource, usize> = HashMap::new();
    for session in &scan.sessions {
        *counts.entry(session.source).or_insert(0) += 1;
    }
    let mut lines = vec![format!("sessions {}", scan.sessions.len())];
    for source in AgentSource::ALL {
        lines.push(format!(
            "  {} {}",
            source.label(),
            counts.get(&source).copied().unwrap_or(0)
        ));
    }
    lines.push(format!("empty cli skipped {}", scan.skipped_empty_cli));
    lines.extend(scan.notes.iter().cloned());
    format!("{}\n", lines.join("\n"))
}

// ---------------------------------------------------------------- watch

pub fn watch_command(args: &[String], environment: &PromptscopeEnvironment) -> Action {
    let parsed = parse_command(args, &["json", "once"], &["interval", "since"], &[]);
    if parsed.help {
        return ok(format!("{}\n", PromptscopeDispatch::watch_help()));
    }
    if let Some(problem) = parsed.problem {
        return usage(&problem, "run: promptscope watch --help", parsed.json);
    }
    if let Some(extra) = parsed.positionals.first() {
        return usage(
            &format!("unexpected argument: {extra}"),
            "run: promptscope watch --help",
            parsed.json,
        );
    }
    let since = match parsed.values.get("since") {
        Some(text) => match parse_since(text, environment.now) {
            Some(date) => date,
            None => {
                return usage(
                    &format!("--since needs an ISO 8601 time or a span such as 30m: {text}"),
                    "run: promptscope watch --help",
                    parsed.json,
                )
            }
        },
        None => environment.now - Duration::minutes(30),
    };
    let interval = match parsed.values.get("interval") {
        Some(text) => match parse_interval(text) {
            Some(interval) => interval,
            None => {
                return usage(
                    &format!("--interval needs ms, s, or m and at least 250ms: {text}"),
                    "run: promptscope watch --help",
                    parsed.json,
                )
            }
        },
        None => StdDuration::from_secs(2),
    };
    // A span such as `30m` follows the clock; an instant stays put.
    let sliding = !parsed
        .values
        .get("since")
        .is_some_and(|text| dates_parse(text).is_some());
    Action::Watch(Box::new(WatchOptions {
        roots: environment.roots.clone(),
        since,
        sliding,
        interval,
        once: parsed.bools.contains("once"),
        json: parsed.json,
        now: environment.now,
    }))
}

/// `250ms`, `2s`, `1m`, or bare milliseconds.
fn parse_interval(text: &str) -> Option<StdDuration> {
    let text = text.trim();
    let (number, unit_ms) = if let Some(number) = text.strip_suffix("ms") {
        (number, 1u64)
    } else if let Some(number) = text.strip_suffix('s') {
        (number, 1_000)
    } else if let Some(number) = text.strip_suffix('m') {
        (number, 60_000)
    } else {
        (text, 1)
    };
    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let count: u64 = number.parse().ok()?;
    let millis = count.checked_mul(unit_ms)?;
    (millis >= 250).then(|| StdDuration::from_millis(millis))
}

// ---------------------------------------------------------------- sessions

pub fn sessions_command(args: &[String], environment: &PromptscopeEnvironment) -> Action {
    let first = args.first().map(String::as_str);
    if matches!(first, None | Some("--help") | Some("-h") | Some("help")) {
        return ok(format!("{}\n", PromptscopeDispatch::sessions_help()));
    }
    let rest = &args[1..];
    match first.unwrap_or("") {
        "list" => sessions_list(rest, environment),
        "show" => sessions_show(rest, environment),
        other => usage(
            &format!("unknown command: sessions {other}"),
            "run: promptscope sessions --help",
            rest.iter().any(|arg| arg == "--json"),
        ),
    }
}

struct ListOptions {
    source: Option<AgentSource>,
    since: Option<DateTime<Utc>>,
    cwd: Option<String>,
    query: Option<String>,
    limit: Option<usize>,
    include_subagents: bool,
    include_temporary: bool,
}

enum ListBuilt {
    Options(ListOptions),
    Problem(String),
}

impl ListOptions {
    fn make(parsed: &ParsedCommand, now: DateTime<Utc>) -> ListBuilt {
        let mut options = ListOptions {
            source: None,
            since: None,
            cwd: None,
            query: None,
            limit: None,
            include_subagents: parsed.bools.contains("include-subagents"),
            include_temporary: parsed.bools.contains("include-temporary"),
        };
        if let Some(source) = parsed.values.get("source") {
            let Some(parsed_source) = AgentSource::parse(source) else {
                return ListBuilt::Problem(format!("unknown source: {source}"));
            };
            options.source = Some(parsed_source);
        }
        if let Some(since) = parsed.values.get("since") {
            let Some(date) = parse_since(since, now) else {
                return ListBuilt::Problem(format!("could not read --since: {since}"));
            };
            options.since = Some(date);
        }
        if let Some(cwd) = parsed.values.get("cwd") {
            if cwd.is_empty() {
                return ListBuilt::Problem("missing value for --cwd".into());
            }
            options.cwd = Some(cwd.clone());
        }
        if let Some(query) = parsed.values.get("query") {
            if query.is_empty() {
                return ListBuilt::Problem("missing value for --query".into());
            }
            options.query = Some(query.clone());
        }
        if let Some(limit) = parsed.values.get("limit") {
            match limit.parse::<usize>() {
                Ok(number) if number > 0 && format!("{number}") == *limit => {
                    options.limit = Some(number)
                }
                _ => return ListBuilt::Problem("--limit needs a positive integer".into()),
            }
        }
        ListBuilt::Options(options)
    }

    fn apply(&self, sessions: Vec<SessionRef>) -> Vec<SessionRef> {
        let mut rows: Vec<SessionRef> = sessions
            .into_iter()
            .filter(|reference| {
                if reference.is_subagent && !self.include_subagents {
                    return false;
                }
                if reference.is_temporary && !self.include_temporary {
                    return false;
                }
                if let Some(source) = self.source {
                    if reference.source != source {
                        return false;
                    }
                }
                if let Some(since) = self.since {
                    match reference.updated_at {
                        Some(updated) if updated >= since => {}
                        _ => return false,
                    }
                }
                if let Some(cwd) = &self.cwd {
                    if !cwd_matches(&reference.cwd, cwd) {
                        return false;
                    }
                }
                if let Some(query) = &self.query {
                    if !query_matches(reference, query) {
                        return false;
                    }
                }
                true
            })
            .collect();
        rows.sort_by(|left, right| match (left.updated_at, right.updated_at) {
            (Some(l), Some(r)) if l != r => r.cmp(&l),
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (Some(_), None) => std::cmp::Ordering::Less,
            _ => left.id.cmp(&right.id),
        });
        if let Some(limit) = self.limit {
            rows.truncate(limit);
        }
        rows
    }
}

fn standard_path(text: &str) -> PathBuf {
    let path = Path::new(text);
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(path)
    };
    let mut out = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn cwd_matches(cwd: &str, filter: &str) -> bool {
    let left = standard_path(cwd);
    let right = standard_path(filter);
    if left == right {
        return true;
    }
    left.starts_with(&right)
}

fn query_matches(reference: &SessionRef, query: &str) -> bool {
    let haystack = [
        reference.title.clone(),
        reference.cwd.clone(),
        reference.id.clone(),
        reference.model.clone().unwrap_or_default(),
        reference.agent.clone().unwrap_or_default(),
        reference.source.raw().to_string(),
    ]
    .join("\n")
    .to_lowercase();
    haystack.contains(&query.to_lowercase())
}

fn parse_since(text: &str, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let bytes = text.as_bytes();
    if bytes.len() >= 2 {
        let unit = bytes[bytes.len() - 1] as char;
        if "dhm".contains(unit) {
            let number = &text[..text.len() - 1];
            if !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()) {
                let count: i64 = number.parse().ok()?;
                let seconds = match unit {
                    'd' => count.checked_mul(86_400),
                    'h' => count.checked_mul(3_600),
                    'm' => count.checked_mul(60),
                    _ => Some(0),
                }?;
                return Duration::try_seconds(seconds)
                    .and_then(|span| now.checked_sub_signed(span));
            }
        }
    }
    dates_parse(text)
}

fn sessions_list(args: &[String], environment: &PromptscopeEnvironment) -> Action {
    let parsed = parse_command(
        args,
        &["json", "include-subagents", "include-temporary"],
        &["source", "since", "cwd", "query", "limit"],
        &[],
    );
    if parsed.help {
        return ok(format!("{}\n", PromptscopeDispatch::sessions_list_help()));
    }
    if let Some(problem) = parsed.problem {
        return usage(
            &problem,
            "run: promptscope sessions list --help",
            parsed.json,
        );
    }
    if let Some(extra) = parsed.positionals.first() {
        return usage(
            &format!("unexpected argument: {extra}"),
            "run: promptscope sessions list --help",
            parsed.json,
        );
    }
    let options = match ListOptions::make(&parsed, environment.now) {
        ListBuilt::Options(options) => options,
        ListBuilt::Problem(message) => {
            return usage(
                &message,
                "run: promptscope sessions list --help",
                parsed.json,
            )
        }
    };
    let rows = options.apply(environment.roots.scan().sessions);
    if !parsed.json {
        let text = rows.iter().map(session_line).collect::<Vec<_>>().join("\n");
        return ok(if text.is_empty() {
            String::new()
        } else {
            format!("{text}\n")
        });
    }
    let sessions: Vec<Value> = rows.iter().map(SessionRef::to_value).collect();
    json_ok(&json!({ "sessions": sessions }), "could not write sessions")
}

fn sessions_show(args: &[String], environment: &PromptscopeEnvironment) -> Action {
    let parsed = parse_command(args, &["json"], &[], &[]);
    if parsed.help {
        return ok(format!("{}\n", PromptscopeDispatch::sessions_show_help()));
    }
    if let Some(problem) = parsed.problem {
        return usage(
            &problem,
            "run: promptscope sessions show --help",
            parsed.json,
        );
    }
    let Some(id) = parsed.positionals.first() else {
        return usage(
            "missing session id",
            "run: promptscope sessions show --help",
            parsed.json,
        );
    };
    if let Some(extra) = parsed.positionals.get(1) {
        return usage(
            &format!("unexpected argument: {extra}"),
            "run: promptscope sessions show --help",
            parsed.json,
        );
    }
    let reference = environment
        .roots
        .scan()
        .sessions
        .into_iter()
        .find(|reference| reference.id == *id);
    let Some(reference) = reference else {
        return PromptscopeDispatch::finish(
            3,
            &format!("session not found: {id}"),
            Some("run: promptscope sessions list"),
            parsed.json,
        );
    };
    match load_report(&reference) {
        Loaded::Report(report) => {
            let summary = ReportJSON::summary(&report);
            if !parsed.json {
                return ok(show_text(&reference, &summary));
            }
            json_ok(
                &json!({ "session": reference.to_value(), "summary": summary }),
                "could not write session",
            )
        }
        other => other.stop(parsed.json),
    }
}

fn session_line(reference: &SessionRef) -> String {
    let updated = reference
        .updated_at
        .map(utc_string)
        .unwrap_or_else(|| "-".into());
    let cwd = if reference.cwd.is_empty() {
        "-"
    } else {
        &reference.cwd
    };
    let title = reference
        .title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "{}\t{}\t{}\t{}\t{}\t{}",
        reference.id,
        updated,
        reference.source.raw(),
        reference.transcript_bytes,
        cwd,
        title
    )
}

fn show_text(reference: &SessionRef, summary: &Value) -> String {
    format!("{}\n{}", session_line(reference), summary_lines(summary))
}

fn summary_text(report: &SessionReport) -> String {
    let reference = &report.reference;
    format!(
        "{}\n{}\n{}",
        reference.title,
        session_line(reference),
        summary_lines(&ReportJSON::summary(report))
    )
}

fn int_field(value: &Value, key: &str) -> i64 {
    value.get(key).and_then(Value::as_i64).unwrap_or(0)
}

fn maybe_field(value: &Value, key: &str) -> String {
    match value.get(key) {
        None | Some(Value::Null) => "-".into(),
        Some(Value::Number(number)) => number.to_string(),
        _ => "-".into(),
    }
}

fn summary_lines(summary: &Value) -> String {
    let mut lines = vec![
        format!("standingBytes {}", int_field(summary, "standingBytes")),
        format!("transcriptBytes {}", int_field(summary, "transcriptBytes")),
        format!("estimatedTokens {}", int_field(summary, "estimatedTokens")),
        format!("contextPercent {}", maybe_field(summary, "contextPercent")),
        format!("contextWindow {}", maybe_field(summary, "contextWindow")),
        format!("promptTokens {}", maybe_field(summary, "promptTokens")),
    ];
    for key in ["sections", "skills", "mcp", "tools", "turns", "entries"] {
        lines.push(format!(
            "{} {}",
            key,
            summary
                .get("counts")
                .map(|counts| int_field(counts, key))
                .unwrap_or(0)
        ));
    }
    if let Some(heavy) = summary.get("heavy").and_then(Value::as_array) {
        for item in heavy {
            lines.push(format!(
                "heavy {} {}",
                item.get("label").and_then(Value::as_str).unwrap_or(""),
                int_field(item, "bytes")
            ));
        }
    }
    format!("{}\n", lines.join("\n"))
}

fn section_text(report: &SessionReport, keys: &[String], no_text: bool) -> String {
    let mut lines: Vec<String> = Vec::new();
    for key in keys {
        lines.push(key.clone());
        match key.as_str() {
            "standing" => {
                for slice in report.standing.iter().filter(|slice| slice.bytes > 0) {
                    lines.push(format!("  {} {}", slice.kind.raw(), slice.bytes));
                }
            }
            "transcript" => {
                for slice in report.transcript.iter().filter(|slice| slice.bytes > 0) {
                    lines.push(format!("  {} {}", slice.kind.raw(), slice.bytes));
                }
            }
            "sections" => {
                for section in &report.sections {
                    lines.push(format!("  {} {}", section.name, section.bytes));
                }
            }
            "skills" => {
                for skill in &report.skills {
                    lines.push(format!("  {} {}", skill.name, skill.catalog_bytes));
                }
            }
            "mcp" => {
                for server in &report.mcp {
                    lines.push(format!("  {} {}", server.name, server.catalog_bytes));
                }
            }
            "tools" => {
                for tool in &report.tools {
                    lines.push(format!(
                        "  {} {} {} {}",
                        tool.name, tool.definition_bytes, tool.calls, tool.result_bytes
                    ));
                }
            }
            "turns" => {
                for turn in &report.turns {
                    if no_text {
                        lines.push(format!(
                            "  {} {} {}",
                            turn.index, turn.user_bytes, turn.reply_bytes
                        ));
                    } else {
                        lines.push(format!(
                            "  {} {} {} {}",
                            turn.index, turn.preview, turn.user_bytes, turn.reply_bytes
                        ));
                    }
                }
            }
            "heavy" => {
                for item in &report.heavy {
                    lines.push(format!("  {} {}", item.tool, item.bytes));
                }
            }
            "steering" => {
                for item in &report.steering {
                    lines.push(format!("  {} {}", item.name, item.bytes));
                }
            }
            "entries" => {
                if no_text {
                    lines.push(format!("  {}", report.trajectory.len()));
                } else {
                    for entry in &report.trajectory {
                        lines.push(entry_line(entry));
                    }
                }
            }
            "notes" => {
                for note in &report.notes {
                    lines.push(format!("  {note}"));
                }
            }
            _ => {}
        }
    }
    format!("{}\n", lines.join("\n"))
}

fn entry_line(entry: &TrajectoryEntry) -> String {
    format!("  {} {} {}", entry.kind, entry.label, entry.bytes)
}

// ---------------------------------------------------------------- report

enum Loaded {
    Report(Box<SessionReport>),
    InvalidId,
    NotFound(String),
    MissingFile(String),
    Unparsable(String, String),
}

impl Loaded {
    fn stop(self, json: bool) -> Action {
        match self {
            Loaded::Report(_) => {
                PromptscopeDispatch::finish(5, "could not read report", None, json)
            }
            Loaded::InvalidId => usage(
                "session id must look like source:session",
                "run: promptscope report --help",
                json,
            ),
            Loaded::NotFound(id) => PromptscopeDispatch::finish(
                3,
                &format!("session not found: {id}"),
                Some("run: promptscope sessions list"),
                json,
            ),
            Loaded::MissingFile(path) => PromptscopeDispatch::finish(
                3,
                &format!("session file not found: {path}"),
                Some("run: promptscope sessions list"),
                json,
            ),
            Loaded::Unparsable(source, path) => PromptscopeDispatch::finish(
                4,
                &format!("could not parse {source} log: {path}"),
                Some(&format!("the file is not a {source} session log")),
                json,
            ),
        }
    }
}

pub fn report_command(args: &[String], environment: &PromptscopeEnvironment) -> Action {
    let parsed = parse_command(
        args,
        &["json", "summary", "no-text"],
        &["max-bytes"],
        &["section"],
    );
    if parsed.help {
        return ok(format!("{}\n", PromptscopeDispatch::report_help()));
    }
    if let Some(problem) = parsed.problem {
        return usage(&problem, "run: promptscope report --help", parsed.json);
    }
    let mut seen = HashSet::new();
    let sections: Vec<String> = parsed
        .repeated
        .get("section")
        .map(|values| {
            values
                .iter()
                .filter(|value| seen.insert((*value).clone()))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    if parsed.bools.contains("summary") && !sections.is_empty() {
        return usage(
            "use either --summary or --section",
            "run: promptscope report --help",
            parsed.json,
        );
    }
    for name in &sections {
        if !ReportJSON::SECTION_KEYS.contains(&name.as_str()) {
            return usage(
                &format!("unknown section: {name}"),
                &format!("sections: {}", ReportJSON::SECTION_KEYS.join(", ")),
                parsed.json,
            );
        }
    }
    let max_bytes = match parsed.values.get("max-bytes") {
        Some(text) => match text.parse::<usize>() {
            Ok(number) if number > 0 && format!("{number}") == *text => Some(number),
            _ => {
                return usage(
                    "--max-bytes needs a positive integer",
                    "run: promptscope report --help",
                    parsed.json,
                )
            }
        },
        None => None,
    };
    let loaded = match parsed.positionals.len() {
        1 => report_by_id(&parsed.positionals[0], environment),
        2 => report_by_path(&parsed.positionals[0], &parsed.positionals[1]),
        0 => {
            return usage(
                "missing session",
                "run: promptscope report --help",
                parsed.json,
            )
        }
        _ => {
            return usage(
                &format!("unexpected argument: {}", parsed.positionals[2]),
                "run: promptscope report --help",
                parsed.json,
            )
        }
    };
    let report = match loaded {
        Loaded::Report(report) => *report,
        other => return other.stop(parsed.json),
    };
    let summary = parsed.bools.contains("summary");
    let no_text = parsed.bools.contains("no-text");
    if !parsed.json {
        if summary {
            return ok(summary_text(&report));
        }
        if !sections.is_empty() {
            return ok(section_text(&report, &sections, no_text));
        }
        return ok(format!("{}\n", crate::models::ReportText::plain(&report)));
    }
    let mut payload = ReportJSON::payload(&report);
    if no_text && !summary {
        payload = ReportJSON::redacted(&payload);
    }
    let mut document = if summary {
        ReportJSON::summary(&report)
    } else if !sections.is_empty() {
        ReportJSON::selecting(&payload, &sections)
    } else {
        payload
    };
    if let Some(max_bytes) = max_bytes {
        document = ReportJSON::fitted(&document, max_bytes);
    }
    json_ok(&document, "could not write trajectory")
}

fn report_by_id(id: &str, environment: &PromptscopeEnvironment) -> Loaded {
    let source_name = id.split(':').next().unwrap_or("");
    if !id.contains(':') || AgentSource::parse(source_name).is_none() {
        return Loaded::InvalidId;
    }
    let reference = environment
        .roots
        .scan()
        .sessions
        .into_iter()
        .find(|reference| reference.id == id);
    match reference {
        Some(reference) => {
            crate::log_debug!("report", "resolved id={id} locator={}", reference.locator);
            load_report(&reference)
        }
        None => {
            crate::log_warn!("report", "session id not in the library scan: {id}");
            Loaded::NotFound(id.to_string())
        }
    }
}

fn report_by_path(source_arg: &str, path_arg: &str) -> Loaded {
    let source_name = source_arg.split(':').next().unwrap_or(source_arg);
    let Some(source) = AgentSource::parse(source_name) else {
        return Loaded::InvalidId;
    };
    let path_text = if source == AgentSource::QoderIde {
        path_arg
            .rsplit_once('#')
            .map(|(db, _)| db)
            .unwrap_or(path_arg)
    } else {
        path_arg
    };
    let path = standard_path(path_text);
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ide_id = if source == AgentSource::QoderIde {
        path_arg
            .rsplit_once('#')
            .map(|(_, id)| id.to_string())
            .filter(|id| !id.is_empty())
    } else {
        None
    };
    let session_id = ide_id.clone().unwrap_or_else(|| name.clone());
    let locator = match &ide_id {
        Some(id) => format!("{}#{id}", path.display()),
        None => path.to_string_lossy().into_owned(),
    };
    let reference = SessionRef {
        id: format!("{}:cli", source.raw()),
        source,
        session_id,
        title: ide_id.unwrap_or(name),
        cwd: String::new(),
        model: None,
        agent: None,
        created_at: None,
        updated_at: None,
        locator,
        transcript_bytes: 0,
        is_subagent: false,
        is_temporary: false,
        context_percent: None,
        fingerprint: "cli".into(),
    };
    load_report(&reference)
}

fn load_report(reference: &SessionRef) -> Loaded {
    let started = std::time::Instant::now();
    match log_status(reference) {
        LogRead::Ready => {
            let report = SessionAnalyzer::report(reference);
            crate::log_debug!(
                "report",
                "analyzed source={} locator={} elapsed_ms={}",
                reference.source.raw(),
                reference.locator,
                started.elapsed().as_millis()
            );
            Loaded::Report(Box::new(report))
        }
        LogRead::Missing => {
            crate::log_warn!("report", "session file missing: {}", reference.locator);
            Loaded::MissingFile(reference.locator.clone())
        }
        LogRead::Unparsable => {
            crate::log_warn!(
                "report",
                "not a {} session log: {}",
                reference.source.raw(),
                reference.locator
            );
            Loaded::Unparsable(reference.source.raw().into(), reference.locator.clone())
        }
    }
}

enum LogRead {
    Ready,
    Missing,
    Unparsable,
}

fn log_status(reference: &SessionRef) -> LogRead {
    let url = Path::new(&reference.locator);
    match reference.source {
        AgentSource::Grok | AgentSource::KiroIde => {
            if !url.exists() {
                return LogRead::Missing;
            }
            if !is_dir(url) {
                return LogRead::Unparsable;
            }
            let name = if reference.source == AgentSource::Grok {
                "chat_history.jsonl"
            } else {
                "messages.jsonl"
            };
            let log = url.join(name);
            if !log.exists() {
                return LogRead::Ready;
            }
            json_lines(&log)
        }
        AgentSource::KiroCli => {
            if !url.exists() {
                return LogRead::Missing;
            }
            if is_dir(url) || file_size(url) == 0 {
                return LogRead::Unparsable;
            }
            match JsonFile::object(url, i64::MAX) {
                Some(_) => LogRead::Ready,
                None => LogRead::Unparsable,
            }
        }
        AgentSource::Omp
        | AgentSource::Pi
        | AgentSource::ClaudeCode
        | AgentSource::Cursor
        | AgentSource::QoderCli => json_lines(url),
        AgentSource::QoderIde => {
            let Some((db, id)) = reference.locator.rsplit_once('#') else {
                return LogRead::Missing;
            };
            let db = Path::new(db);
            if !db.exists() {
                return LogRead::Missing;
            }
            let Ok(connection) = rusqlite::Connection::open_with_flags(
                db,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            ) else {
                return LogRead::Unparsable;
            };
            match connection.query_row(
                "select 1 from chat_sessions where session_id = ?1",
                [id],
                |row| row.get::<_, i64>(0),
            ) {
                Ok(_) => LogRead::Ready,
                Err(rusqlite::Error::QueryReturnedNoRows) => LogRead::Missing,
                Err(_) => LogRead::Unparsable,
            }
        }
        AgentSource::Devin => {
            if !url.exists() {
                return LogRead::Missing;
            }
            let size = file_size(url);
            if is_dir(url) || size == 0 {
                return LogRead::Unparsable;
            }
            if size > 12 * 1024 * 1024 {
                return LogRead::Ready;
            }
            match JsonFile::object(url, 12 * 1024 * 1024) {
                Some(_) => LogRead::Ready,
                None => LogRead::Unparsable,
            }
        }
        AgentSource::Dsh => {
            if !url.exists() {
                return LogRead::Missing;
            }
            if is_dir(url) {
                return LogRead::Unparsable;
            }
            let Some(LogText { text, .. }) = DshLog::text(url) else {
                return LogRead::Unparsable;
            };
            if text.is_empty() {
                return LogRead::Unparsable;
            }
            if text
                .split('\n')
                .filter(|line| !line.is_empty())
                .any(|line| JsonFile::line_object(line).is_some())
            {
                LogRead::Ready
            } else {
                LogRead::Unparsable
            }
        }
        AgentSource::Codex => {
            if !url.exists() {
                return LogRead::Missing;
            }
            if is_dir(url) {
                return LogRead::Unparsable;
            }
            let Some(LogText { text, .. }) = CodexLog::text(url) else {
                return LogRead::Unparsable;
            };
            if text.trim().is_empty() {
                return LogRead::Ready;
            }
            if text
                .split('\n')
                .filter(|line| !line.trim().is_empty())
                .any(|line| JsonFile::line_object(line).is_some())
            {
                LogRead::Ready
            } else {
                LogRead::Unparsable
            }
        }
    }
}

fn json_lines(url: &Path) -> LogRead {
    if !url.exists() {
        return LogRead::Missing;
    }
    if is_dir(url) {
        return LogRead::Unparsable;
    }
    if file_size(url) == 0 {
        return LogRead::Ready;
    }
    let mut saw_json = false;
    let mut saw_content = false;
    for_each_line(url, 256 * 1024, |line| {
        if line.trim().is_empty() {
            return true;
        }
        saw_content = true;
        if JsonFile::line_object(line).is_some() {
            saw_json = true;
            return false;
        }
        true
    });
    if saw_content && !saw_json {
        return LogRead::Unparsable;
    }
    LogRead::Ready
}

// ---------------------------------------------------------------- skill

struct SkillDiff {
    missing: Vec<String>,
    different: Vec<String>,
    extra: Vec<String>,
}

impl SkillDiff {
    fn in_sync(&self) -> bool {
        self.missing.is_empty() && self.different.is_empty() && self.extra.is_empty()
    }
}

pub fn skill_command(args: &[String], environment: &PromptscopeEnvironment) -> Action {
    let first = args.first().map(String::as_str);
    if matches!(first, None | Some("--help") | Some("-h") | Some("help")) {
        return ok(format!("{}\n", PromptscopeDispatch::skill_help()));
    }
    let rest = &args[1..];
    match first.unwrap_or("") {
        "install" => skill_install(rest, environment),
        "check" => skill_check(rest, environment),
        other => usage(
            &format!("unknown command: skill {other}"),
            "run: promptscope skill --help",
            rest.iter().any(|arg| arg == "--json"),
        ),
    }
}

fn skill_dest(parsed: &ParsedCommand, environment: &PromptscopeEnvironment) -> PathBuf {
    match parsed.values.get("dest") {
        Some(dest) => standard_path(dest),
        None => environment.skill_directory.clone(),
    }
}

fn skill_install(args: &[String], environment: &PromptscopeEnvironment) -> Action {
    let parsed = parse_command(args, &["json", "dry-run"], &["dest"], &[]);
    if parsed.help {
        return ok(format!("{}\n", PromptscopeDispatch::skill_help()));
    }
    if let Some(problem) = parsed.problem {
        return usage(
            &problem,
            "run: promptscope skill install --help",
            parsed.json,
        );
    }
    if let Some(extra) = parsed.positionals.first() {
        return usage(
            &format!("unexpected argument: {extra}"),
            "run: promptscope skill install --help",
            parsed.json,
        );
    }
    let dest = skill_dest(&parsed, environment);
    let dry_run = parsed.bools.contains("dry-run");
    let mut files = EmbeddedSkill::files();
    files.sort_by(|left, right| left.0.cmp(right.0));
    let names: Vec<String> = files.iter().map(|(name, _)| (*name).to_string()).collect();
    if !dry_run {
        if let Err(error) = write_skill(&dest, &files) {
            return PromptscopeDispatch::finish(
                5,
                &format!("could not write skill: {error}"),
                None,
                parsed.json,
            );
        }
    }
    let payload = json!({
        "dest": dest.to_string_lossy(),
        "dryRun": dry_run,
        "files": names,
    });
    if parsed.json {
        return json_ok(&payload, "could not write skill install");
    }
    let verb = if dry_run {
        "would install"
    } else {
        "installed"
    };
    ok(format!(
        "{verb} promptscope skill at {}\n",
        dest.to_string_lossy()
    ))
}

fn write_skill(dest: &Path, files: &[(&str, &str)]) -> std::io::Result<()> {
    std::fs::create_dir_all(dest)?;
    for (name, body) in files {
        let url = dest.join(name);
        if let Some(parent) = url.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&url, body)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&url, std::fs::Permissions::from_mode(0o644))?;
        }
    }
    Ok(())
}

fn skill_check(args: &[String], environment: &PromptscopeEnvironment) -> Action {
    let parsed = parse_command(args, &["json"], &["dest"], &[]);
    if parsed.help {
        return ok(format!("{}\n", PromptscopeDispatch::skill_help()));
    }
    if let Some(problem) = parsed.problem {
        return usage(&problem, "run: promptscope skill check --help", parsed.json);
    }
    if let Some(extra) = parsed.positionals.first() {
        return usage(
            &format!("unexpected argument: {extra}"),
            "run: promptscope skill check --help",
            parsed.json,
        );
    }
    let dest = skill_dest(&parsed, environment);
    if !dest.is_dir() {
        return PromptscopeDispatch::finish(
            3,
            &format!("skill directory is missing: {}", dest.to_string_lossy()),
            Some("run: promptscope skill install"),
            parsed.json,
        );
    }
    let diff = skill_diff(&dest);
    let payload = json!({
        "dest": dest.to_string_lossy(),
        "different": diff.different,
        "extra": diff.extra,
        "inSync": diff.in_sync(),
        "missing": diff.missing,
    });
    if parsed.json {
        let mut copy = payload.clone();
        sort_value(&mut copy);
        let Ok(text) = serde_json::to_string(&copy) else {
            return PromptscopeDispatch::finish(5, "could not write skill check", None, true);
        };
        return Action::Exit {
            code: if diff.in_sync() { 0 } else { 8 },
            stdout: format!("{text}\n"),
            stderr: String::new(),
        };
    }
    if diff.in_sync() {
        return ok(format!("in sync {}\n", dest.to_string_lossy()));
    }
    let mut lines = vec![format!("drift {}", dest.to_string_lossy())];
    for name in &diff.missing {
        lines.push(format!("missing {name}"));
    }
    for name in &diff.different {
        lines.push(format!("different {name}"));
    }
    for name in &diff.extra {
        lines.push(format!("extra {name}"));
    }
    Action::Exit {
        code: 8,
        stdout: format!("{}\n", lines.join("\n")),
        stderr: String::new(),
    }
}

fn skill_diff(dest: &Path) -> SkillDiff {
    let expected = EmbeddedSkill::files();
    let mut missing = Vec::new();
    let mut different = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut names: Vec<&str> = expected.iter().map(|(name, _)| *name).collect();
    names.sort_unstable();
    for name in names {
        let url = dest.join(name);
        let body = std::fs::read_to_string(&url);
        match body {
            Ok(text) => {
                seen.insert(name.to_string());
                let wanted = expected
                    .iter()
                    .find(|(expected_name, _)| *expected_name == name)
                    .map(|(_, body)| *body)
                    .unwrap_or("");
                if text != wanted {
                    different.push(name.to_string());
                }
            }
            Err(_) => missing.push(name.to_string()),
        }
    }
    let mut extra = Vec::new();
    let mut files: Vec<PathBuf> = Vec::new();
    walk_files(dest, &mut files);
    for path in files {
        let Ok(relative) = path.strip_prefix(dest) else {
            continue;
        };
        let name = relative.to_string_lossy().into_owned();
        if seen.contains(&name)
            || expected
                .iter()
                .any(|(expected_name, _)| *expected_name == name)
        {
            continue;
        }
        extra.push(name);
    }
    extra.sort();
    SkillDiff {
        missing,
        different,
        extra,
    }
}

fn walk_files(root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            walk_files(&path, out);
        } else if path.is_file() {
            out.push(path);
        }
    }
}

// ---------------------------------------------------------------- api

pub fn api_command(
    args: &[String],
    release_version: &str,
    environment: &PromptscopeEnvironment,
) -> Action {
    let parsed = parse_command(args, &["json"], &["provider"], &[]);
    if parsed.help {
        return ok(format!("{}\n", PromptscopeDispatch::api_help()));
    }
    if let Some(problem) = parsed.problem {
        return usage(&problem, "run: promptscope api --help", parsed.json);
    }
    if let Some(extra) = parsed.positionals.first() {
        return usage(
            &format!("unexpected argument: {extra}"),
            "run: promptscope api --help",
            parsed.json,
        );
    }
    let only = match parsed.values.get("provider") {
        Some(id) => match AgentSource::parse(id) {
            Some(source) => Some(source),
            None => {
                return usage(
                    &format!("unknown source: {id}"),
                    "run: promptscope api --help",
                    parsed.json,
                )
            }
        },
        None => None,
    };
    let providers: Vec<AgentSource> = match only {
        Some(source) => vec![source],
        None => AgentSource::ALL.to_vec(),
    };
    if !parsed.json {
        return ok(api_text(release_version, environment, &providers));
    }
    let mut commands = Map::new();
    for spec in PromptscopeDispatch::commands() {
        let output = spec
            .schema_name
            .and_then(parsed_schema)
            .unwrap_or(Value::Null);
        commands.insert(
            spec.name.to_string(),
            json!({
                "summary": spec.summary,
                "mutates": spec.mutates,
                "destructive": spec.destructive,
                "flags": spec.flags,
                "output": output,
            }),
        );
    }
    let provider_values: Vec<Value> = providers
        .iter()
        .map(|source| {
            json!({
                "id": source.raw(),
                "label": source.label(),
                "storage": source.storage(),
                "detected": provider_root(&environment.roots, *source).exists(),
                "capabilities": source.capabilities().to_value(),
            })
        })
        .collect();
    let payload = json!({
        "name": "promptscope",
        "apiVersion": PromptscopeDispatch::SCHEMA_VERSION,
        "schemaVersion": PromptscopeDispatch::SCHEMA_VERSION,
        "version": release_version,
        "commands": commands,
        "error": parsed_schema("error").unwrap_or(Value::Null),
        "providers": provider_values,
        "report": {
            "schemaVersion": PromptscopeDispatch::SCHEMA_VERSION,
            "sections": ReportJSON::SECTION_KEYS,
            "entryKinds": [
                "user", "reasoning", "assistant", "tool", "subagent", "compaction",
                "approval", "retry", "error", "job", "notice"
            ],
            "exitCodes": {
                "2": "usage",
                "3": "unavailable",
                "4": "protocol",
                "5": "failed",
                "6": "needs-confirm",
                "7": "unauthorized",
                "8": "conflict",
            },
        },
        "privacy": {
            "default": "metadata",
            "textFields": [
                "sections.preview",
                "skills.summary",
                "mcp.blurb",
                "turns.preview",
                "entries.label",
            ],
        },
    });
    json_ok(&payload, "could not write api")
}

fn provider_root(roots: &crate::environment::LibraryRoots, source: AgentSource) -> PathBuf {
    match source {
        AgentSource::Grok => roots.grok.join("sessions"),
        AgentSource::KiroIde | AgentSource::KiroCli => roots.kiro.join("sessions"),
        AgentSource::Omp => roots.omp.join("agent/sessions"),
        AgentSource::Pi => roots.pi.join("agent/sessions"),
        AgentSource::Devin => roots.devin.join("cli/transcripts"),
        AgentSource::Dsh => roots.dsh.join("sessions"),
        AgentSource::ClaudeCode => roots.claude.join("projects"),
        AgentSource::Codex => roots.codex.join("sessions"),
        AgentSource::Cursor => roots.cursor.join("projects"),
        AgentSource::QoderIde => {
            crate::scanner::qoder_db(&roots.qoder_ide).unwrap_or_else(|| roots.qoder_ide.clone())
        }
        AgentSource::QoderCli => roots.qoder.join("projects"),
    }
}

fn api_text(
    release_version: &str,
    environment: &PromptscopeEnvironment,
    providers: &[AgentSource],
) -> String {
    let mut lines = vec![format!(
        "promptscope {release_version}  api {}  schema {}",
        PromptscopeDispatch::SCHEMA_VERSION,
        PromptscopeDispatch::SCHEMA_VERSION
    )];
    lines.push(String::new());
    lines.push("providers".into());
    for source in providers {
        lines.push(format!(
            "  {}  {}  {}  {}",
            source.raw(),
            source.label(),
            source.storage(),
            if provider_root(&environment.roots, *source).exists() {
                "detected"
            } else {
                "not found"
            }
        ));
        let abilities = source.capabilities();
        let mut available: Vec<&str> = Vec::new();
        if abilities.standing_prompt {
            available.push("standing");
        }
        if abilities.skills {
            available.push("skills");
        }
        if abilities.mcp {
            available.push("mcp");
        }
        if abilities.tool_definitions {
            available.push("toolDefs");
        }
        if abilities.prompt_tokens {
            available.push("tokens");
        }
        if abilities.context_window {
            available.push("contextWindow");
        }
        if abilities.trajectory_clock {
            available.push("clock");
        }
        if abilities.subagents {
            available.push("subagents");
        }
        lines.push(format!("    {}", available.join(", ")));
    }
    lines.push(String::new());
    lines.push("commands".into());
    for spec in PromptscopeDispatch::commands() {
        lines.push(format!("  {}", spec.line()));
    }
    format!("{}\n", lines.join("\n"))
}

#[cfg(test)]
mod list_tests {
    use super::*;
    use proptest::prelude::*;

    fn reference() -> impl Strategy<Value = SessionRef> {
        (
            "[abc]{1,2}",
            prop::option::of(0_i64..5),
            any::<(bool, bool, bool)>(),
            prop::sample::select(vec!["/w", "/w/a", "/wa", "/x"]),
        )
            .prop_map(|(id, at, (subagent, temporary, grok), cwd)| SessionRef {
                id,
                source: if grok {
                    AgentSource::Grok
                } else {
                    AgentSource::Pi
                },
                session_id: String::new(),
                title: String::new(),
                cwd: cwd.into(),
                model: None,
                agent: None,
                created_at: None,
                updated_at: at.and_then(|at| DateTime::from_timestamp(at, 0)),
                locator: String::new(),
                transcript_bytes: 0,
                is_subagent: subagent,
                is_temporary: temporary,
                context_percent: None,
                fingerprint: String::new(),
            })
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

        /// `sessions list`: the filters, then newest first with sessions that
        /// have no time last, then the limit.
        #[test]
        fn the_list_is_the_filtered_sessions_newest_first(
            sessions in prop::collection::vec(reference(), 0..12),
            since in prop::option::of(0_i64..5),
            limit in prop::option::of(1_usize..5),
            cwd in prop::option::of(prop::sample::select(vec!["/w", "/w/", "/w/a/..", "/x"])),
            grok_only in any::<bool>(),
            (include_subagents, include_temporary) in any::<(bool, bool)>(),
        ) {
            let options = ListOptions {
                source: grok_only.then_some(AgentSource::Grok),
                since: since.and_then(|at| DateTime::from_timestamp(at, 0)),
                cwd: cwd.map(String::from),
                query: None,
                limit,
                include_subagents,
                include_temporary,
            };
            let mut expected: Vec<&SessionRef> = sessions
                .iter()
                .filter(|s| include_subagents || !s.is_subagent)
                .filter(|s| include_temporary || !s.is_temporary)
                .filter(|s| !grok_only || s.source == AgentSource::Grok)
                .filter(|s| since.is_none_or(|at| s.updated_at.is_some_and(|u| u.timestamp() >= at)))
                .filter(|s| match cwd {
                    None => true,
                    Some("/x") => s.cwd == "/x",
                    Some(_) => s.cwd == "/w" || s.cwd == "/w/a",
                })
                .collect();
            expected.sort_by_key(|s| {
                (s.updated_at.is_none(), std::cmp::Reverse(s.updated_at), s.id.clone())
            });
            expected.truncate(limit.unwrap_or(usize::MAX));
            let key = |s: &SessionRef| (s.id.clone(), s.updated_at);
            prop_assert_eq!(
                options.apply(sessions.clone()).iter().map(key).collect::<Vec<_>>(),
                expected.into_iter().map(key).collect::<Vec<_>>()
            );
        }
    }
}
