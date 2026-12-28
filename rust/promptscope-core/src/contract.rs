use crate::assets::EmbeddedSchemas;
use crate::environment::PromptscopeEnvironment;
use crate::json::{sort_value, sorted_document};
use crate::watch::WatchOptions;
use serde_json::{json, Value};

/// `version` and `schema`, plus the help lines for the commands the contract
/// requires to exit 0.
pub enum PromptscopeDispatch {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Exit {
        code: i32,
        stdout: String,
        stderr: String,
    },
    Update(Vec<String>),
    Watch(Box<WatchOptions>),
}

impl PromptscopeDispatch {
    pub const SCHEMA_VERSION: i64 = 1;

    pub fn dispatch(
        arguments: &[String],
        release_version: &str,
        environment: &PromptscopeEnvironment,
    ) -> Action {
        let Some((command, rest)) = arguments.split_first() else {
            return Self::finish(2, "missing command", Some("run: promptscope --help"), false);
        };
        match command.as_str() {
            "--version" | "-V" => Action::Exit {
                code: 0,
                stdout: version_line(release_version),
                stderr: String::new(),
            },
            "--help" | "-h" | "help" => Action::Exit {
                code: 0,
                stdout: format!("{}\n", Self::root_help()),
                stderr: String::new(),
            },
            "version" => Self::version(rest, release_version),
            "schema" => Self::schema(rest),
            "api" => crate::commands::api_command(rest, release_version, environment),
            "update" => {
                if rest.iter().any(|arg| arg == "--help" || arg == "-h") {
                    return Action::Exit {
                        code: 0,
                        stdout: format!("{}\n", Self::update_help()),
                        stderr: String::new(),
                    };
                }
                Action::Update(rest.to_vec())
            }
            "scan" => crate::commands::scan_command(rest, environment),
            "report" => crate::commands::report_command(rest, environment),
            "watch" => crate::commands::watch_command(rest, environment),
            "sessions" => crate::commands::sessions_command(rest, environment),
            "skill" => crate::commands::skill_command(rest, environment),
            other => Self::finish(
                2,
                &format!("unknown command: {other}"),
                Some("run: promptscope --help"),
                arguments.iter().any(|arg| arg == "--json"),
            ),
        }
    }

    pub fn root_help() -> &'static str {
        ROOT_HELP
    }

    pub fn version_help() -> &'static str {
        VERSION_HELP
    }

    pub fn schema_help() -> &'static str {
        SCHEMA_HELP
    }

    pub fn api_help() -> &'static str {
        API_HELP
    }

    pub fn report_help() -> &'static str {
        REPORT_HELP
    }

    pub fn scan_help() -> &'static str {
        SCAN_HELP
    }

    pub fn watch_help() -> &'static str {
        WATCH_HELP
    }

    pub fn sessions_help() -> &'static str {
        SESSIONS_HELP
    }

    pub fn sessions_list_help() -> &'static str {
        SESSIONS_LIST_HELP
    }

    pub fn sessions_show_help() -> &'static str {
        SESSIONS_SHOW_HELP
    }

    pub fn skill_help() -> &'static str {
        SKILL_HELP
    }

    pub fn update_help() -> &'static str {
        UPDATE_HELP
    }

    pub fn source_list() -> &'static str {
        "grok, kiro-ide, kiro-cli, omp, pi, devin, dsh, claude-code, codex, cursor, qoder-ide, or qoder-cli"
    }

    fn version(args: &[String], release_version: &str) -> Action {
        let parsed = split(args);
        if parsed.help {
            return Action::Exit {
                code: 0,
                stdout: format!("{}\n", VERSION_HELP),
                stderr: String::new(),
            };
        }
        if let Some(problem) = parsed.problem {
            return Self::usage(&problem, "run: promptscope version --help", parsed.json);
        }
        if let Some(extra) = parsed.positionals.first() {
            return Self::usage(
                &format!("unexpected argument: {extra}"),
                "run: promptscope version --help",
                parsed.json,
            );
        }
        if parsed.json {
            return Action::Exit {
                code: 0,
                stdout: format!("{}\n", Self::version_json(release_version, None)),
                stderr: String::new(),
            };
        }
        Action::Exit {
            code: 0,
            stdout: version_line(release_version),
            stderr: String::new(),
        }
    }

    fn schema(args: &[String]) -> Action {
        let parsed = split(args);
        if parsed.help {
            return Action::Exit {
                code: 0,
                stdout: format!("{}\n", SCHEMA_HELP),
                stderr: String::new(),
            };
        }
        if let Some(problem) = parsed.problem {
            return Self::usage(&problem, "run: promptscope schema --help", parsed.json);
        }
        let name = if parsed.positionals.is_empty() {
            None
        } else {
            Some(parsed.positionals.join(" "))
        };
        if let Some(name) = &name {
            if !commands().iter().any(|spec| spec.name == name) {
                return Self::usage(
                    &format!("unknown command: {name}"),
                    "run: promptscope schema",
                    parsed.json,
                );
            }
        }
        if !parsed.json {
            let lines: Vec<String> = match &name {
                Some(name) => commands()
                    .into_iter()
                    .filter(|spec| spec.name == name)
                    .map(|spec| spec.line())
                    .collect(),
                None => commands().into_iter().map(|spec| spec.line()).collect(),
            };
            return Action::Exit {
                code: 0,
                stdout: format!("{}\n", lines.join("\n")),
                stderr: String::new(),
            };
        }
        let specs: Vec<CommandSpec> = match &name {
            Some(name) => commands()
                .into_iter()
                .filter(|spec| spec.name == name)
                .collect(),
            None => commands(),
        };
        match Self::json_document(&specs, name.is_none()) {
            Built::Text(text) => Action::Exit {
                code: 0,
                stdout: format!("{text}\n"),
                stderr: String::new(),
            },
            Built::Stop(action) => action,
        }
    }

    /// `version --json`. `commit` is null unless a build stamps one.
    pub fn version_json(release_version: &str, commit: Option<&str>) -> String {
        let commit = commit
            .map(JSONText::string)
            .unwrap_or_else(|| "null".to_string());
        format!(
            "{{\"name\":\"promptscope\",\"version\":{},\"schemaVersion\":{},\"commit\":{commit}}}",
            JSONText::string(release_version),
            Self::SCHEMA_VERSION
        )
    }

    pub fn commands() -> Vec<CommandSpec> {
        commands()
    }

    fn json_document(specs: &[CommandSpec], catalog: bool) -> Built {
        let mut entries = serde_json::Map::new();
        let mut single: Option<Value> = None;
        for spec in specs {
            match entry(spec) {
                Entry::Stop(action) => return Built::Stop(action),
                Entry::Object(object) => {
                    entries.insert(spec.name.to_string(), object.clone());
                    single = Some(object);
                }
            }
        }
        let payload = if catalog {
            let Some(error_schema) = parsed_schema("error") else {
                return Built::Stop(broken_schema("error"));
            };
            json!({
                "name": "promptscope",
                "schemaVersion": Self::SCHEMA_VERSION,
                "commands": entries,
                "error": error_schema,
            })
        } else if let Some(single) = single {
            single
        } else {
            return Built::Stop(broken_schema("catalog"));
        };
        Built::Text(sorted_document(&payload))
    }

    pub fn usage(message: &str, hint: &str, json: bool) -> Action {
        Self::finish(2, message, Some(hint), json)
    }

    pub fn finish(code: i32, message: &str, hint: Option<&str>, json: bool) -> Action {
        let name = match code {
            2 => "usage",
            3 => "unavailable",
            4 => "protocol",
            5 => "failed",
            6 => "needs-confirm",
            7 => "unauthorized",
            8 => "conflict",
            _ => "failed-generic",
        };
        crate::log_warn!("exit", "code={code} kind={name} message={message}");
        if json {
            Action::Exit {
                code,
                stdout: format!("{}\n", JSONText::error(name, code, message, hint)),
                stderr: String::new(),
            }
        } else {
            Action::Exit {
                code,
                stdout: String::new(),
                stderr: JSONText::error_lines(message, hint),
            }
        }
    }
}

pub fn version_line(release_version: &str) -> String {
    format!("promptscope {release_version}\n")
}

enum Built {
    Text(String),
    Stop(Action),
}

pub struct CommandSpec {
    pub name: &'static str,
    pub summary: &'static str,
    pub mutates: bool,
    pub destructive: bool,
    pub flags: &'static [&'static str],
    pub schema_name: Option<&'static str>,
}

impl CommandSpec {
    pub fn tag(&self) -> &'static str {
        if self.destructive {
            "D"
        } else if self.mutates {
            "M"
        } else {
            "R"
        }
    }

    /// Two spaces between the path, the letter and the summary.
    pub fn line(&self) -> String {
        format!("{}  {}  {}", self.name, self.tag(), self.summary)
    }
}

fn commands() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            name: "sessions list",
            summary: "lists sessions on this machine",
            mutates: false,
            destructive: false,
            flags: &[
                "--json",
                "--source",
                "--since",
                "--cwd",
                "--query",
                "--limit",
                "--include-subagents",
                "--include-temporary",
            ],
            schema_name: Some("sessions-list"),
        },
        CommandSpec {
            name: "sessions show",
            summary: "shows one session and its summary",
            mutates: false,
            destructive: false,
            flags: &["--json"],
            schema_name: Some("sessions-show"),
        },
        CommandSpec {
            name: "scan",
            summary: "counts sessions per source",
            mutates: false,
            destructive: false,
            flags: &["--json"],
            schema_name: Some("scan"),
        },
        CommandSpec {
            name: "report",
            summary: "measures one session",
            mutates: false,
            destructive: false,
            flags: &[
                "--json",
                "--section",
                "--summary",
                "--no-text",
                "--max-bytes",
            ],
            schema_name: Some("report"),
        },
        CommandSpec {
            name: "watch",
            summary: "streams live session snapshots",
            mutates: false,
            destructive: false,
            flags: &["--json", "--interval", "--since", "--once"],
            schema_name: Some("watch"),
        },
        CommandSpec {
            name: "update",
            summary: "downloads and installs the latest release",
            mutates: true,
            destructive: false,
            flags: &["--check", "--json", "--force", "--replace-running-app"],
            schema_name: Some("update"),
        },
        CommandSpec {
            name: "skill install",
            summary: "writes the promptscope skill",
            mutates: true,
            destructive: false,
            flags: &["--dest", "--json", "--dry-run"],
            schema_name: Some("skill-install"),
        },
        CommandSpec {
            name: "skill check",
            summary: "compares the installed skill with this binary",
            mutates: false,
            destructive: false,
            flags: &["--dest", "--json"],
            schema_name: Some("skill-check"),
        },
        CommandSpec {
            name: "api",
            summary: "prints the machine-readable agent API",
            mutates: false,
            destructive: false,
            flags: &["--json", "--provider"],
            schema_name: Some("api"),
        },
        CommandSpec {
            name: "version",
            summary: "prints the version and schema version",
            mutates: false,
            destructive: false,
            flags: &["--json"],
            schema_name: Some("version"),
        },
        CommandSpec {
            name: "schema",
            summary: "prints command schemas",
            mutates: false,
            destructive: false,
            flags: &["--json"],
            schema_name: Some("schema"),
        },
    ]
}

enum Entry {
    Object(Value),
    Stop(Action),
}

fn entry(spec: &CommandSpec) -> Entry {
    let output = match spec.schema_name {
        Some(name) => match parsed_schema(name) {
            Some(object) => object,
            None => return Entry::Stop(broken_schema(name)),
        },
        None => Value::Null,
    };
    Entry::Object(json!({
        "summary": spec.summary,
        "mutates": spec.mutates,
        "destructive": spec.destructive,
        "flags": spec.flags,
        "output": output,
    }))
}

pub fn parsed_schema(name: &str) -> Option<Value> {
    let text = EmbeddedSchemas::text(name)?;
    serde_json::from_str(text).ok()
}

fn broken_schema(name: &str) -> Action {
    let message = format!("embedded schema {name} is not valid JSON");
    PromptscopeDispatch::finish(1, &message, None, false)
}

struct Parsed {
    help: bool,
    json: bool,
    positionals: Vec<String>,
    problem: Option<String>,
}

/// `--help` / `-h` wins. A later `--json` still selects the JSON error form.
fn split(args: &[String]) -> Parsed {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        return Parsed {
            help: true,
            json: false,
            positionals: Vec::new(),
            problem: None,
        };
    }
    let mut parsed = Parsed {
        help: false,
        json: args.iter().any(|arg| arg == "--json"),
        positionals: Vec::new(),
        problem: None,
    };
    let mut seen_json = false;
    for arg in args {
        if arg == "--json" {
            if seen_json {
                parsed.problem = Some("duplicate flag: --json".into());
                return parsed;
            }
            seen_json = true;
            continue;
        }
        if arg.starts_with('-') {
            parsed.problem = Some(format!("unknown flag: {arg}"));
            return parsed;
        }
        parsed.positionals.push(arg.clone());
    }
    parsed
}

pub struct JSONText;

impl JSONText {
    pub fn string(value: &str) -> String {
        serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string())
    }

    pub fn error(code: &str, exit: i32, message: &str, hint: Option<&str>) -> String {
        let mut inner = format!(
            "{{\"code\":{},\"exit\":{},\"message\":{}",
            Self::string(code),
            exit,
            Self::string(message)
        );
        if let Some(hint) = hint {
            inner.push_str(&format!(",\"hint\":{}", Self::string(hint)));
        }
        inner.push('}');
        format!("{{\"error\":{inner}}}")
    }

    pub fn error_lines(message: &str, hint: Option<&str>) -> String {
        let mut text = format!("promptscope: {message}\n");
        if let Some(hint) = hint {
            text.push_str(&format!("hint: {hint}\n"));
        }
        text
    }

    pub fn document(object: &Value) -> String {
        let mut copy = object.clone();
        sort_value(&mut copy);
        serde_json::to_string(&copy).unwrap_or_default()
    }
}

const ROOT_HELP: &str = r#"promptscope — measures the prompt of sessions on this machine

usage: promptscope sessions list [--json] [--source S] [--since ISO|7d] [--cwd PATH] [--query TEXT] [--limit N] [--include-subagents] [--include-temporary]
       promptscope sessions show <id> [--json]
       promptscope scan [--json]
       promptscope report <id> | grok|kiro-ide|kiro-cli|omp|pi|devin|dsh|claude-code|codex|cursor|qoder-ide|qoder-cli <path> [--json] [--section NAME] [--summary] [--no-text] [--max-bytes N]
       promptscope watch [--json] [--interval 2s] [--since ISO|30m] [--once]
       promptscope api [--json] [--provider ID]
       promptscope update [--check] [--json] [--force] [--replace-running-app]
       promptscope skill install [--dest DIR] [--json] [--dry-run]
       promptscope skill check [--dest DIR] [--json]
       promptscope version [--json]
       promptscope schema [--json] [<command>]

log options, any command (stderr, off by default; stdout is never touched):
       --debug | -v | -vv | -vvv | --log-level off|error|warn|info|debug|trace | --log-file PATH
       env: PROMPTSCOPE_LOG=LEVEL, PROMPTSCOPE_DEBUG=1, PROMPTSCOPE_LOG_FILE=PATH"#;

const VERSION_HELP: &str = r#"usage: promptscope version [--json]

Prints promptscope X.Y.Z. With --json, prints name, version, schemaVersion and commit."#;

const SCHEMA_HELP: &str = r#"usage: promptscope schema [--json] [<command>]

Lists each command as "path  R|M|D  summary". R is read, M mutates, D is destructive.
With --json, prints the schema catalog, or one command when a name is given."#;

const API_HELP: &str = r#"usage: promptscope api [--json] [--provider ID]

Prints the shared agent API: version, commands with output schemas, the twelve providers with
their capabilities and storage, the report contract, and the exit codes. --provider keeps one.
With --json (the default form for agents), prints one sorted JSON document."#;

const REPORT_HELP: &str = r#"usage: promptscope report <id> [--json] [--section NAME] [--summary] [--no-text] [--max-bytes N]
       promptscope report grok|kiro-ide|kiro-cli|omp|pi|devin|dsh|claude-code|codex|cursor|qoder-ide|qoder-cli <path> [--json] [--section NAME] [--summary] [--no-text] [--max-bytes N]

Measures one session. <id> is source:session, the same id sessions list prints, and is looked up with LibraryScanner.
The two-argument form takes a source and a locator. The source may be a library id such as dsh:<session>; only the part before the colon is used.
With no extra flags, --json prints the object the window reads.
--section NAME (repeatable, or a comma list) prints only those keys.
--summary prints totals: standing bytes, transcript bytes, estimated tokens (standing bytes / 4), context numbers, counts, and the top 5 heavy tool names.
--no-text keeps the full shape and sets free-text fields that can hold transcript, user, or tool content to null.
--max-bytes N truncates JSON arrays so the document fits and sets truncated to true."#;

const SCAN_HELP: &str = r#"usage: promptscope scan [--json]

Counts sessions per source. Without --json the text is unchanged.
--json prints sessions, bySource, skippedEmptyCli, and notes."#;

const WATCH_HELP: &str = r#"usage: promptscope watch [--json] [--interval 2s] [--since ISO|30m] [--once]

Streams one live snapshot per line until stdin closes, so a parent app can stop it by closing
the pipe. --once prints exactly one snapshot and exits 0.
--json prints NDJSON. Without it, each snapshot is a readable block.
--interval accepts ms, s, or m; the minimum is 250ms and the default is 2s.
--since keeps sessions last active at or after that time (default 30m).
States: working, waiting, stalled (open turn, no event for 5m), error, idle (15m), starting, unknown.
Snapshots stop listing a session after --since. A note is printed when a provider root is missing."#;

const SESSIONS_HELP: &str = r#"usage: promptscope sessions list [--json] [--source S] [--since ISO|7d] [--cwd PATH] [--query TEXT] [--limit N] [--include-subagents] [--include-temporary]
       promptscope sessions show <id> [--json]

list prints one line per session, or one JSON document with --json.
Ids match the window: <source>:<session>. Subagents and temporary sessions are hidden unless the matching flag is set.
show prints one row and summary numbers. A missing id exits 3."#;

const SESSIONS_LIST_HELP: &str = r#"usage: promptscope sessions list [--json] [--source S] [--since ISO|7d] [--cwd PATH] [--query TEXT] [--limit N] [--include-subagents] [--include-temporary]

One session per line, newest update first. --json prints the same rows.
Titles are metadata. The transcript is not included.
--since takes an ISO 8601 time or a span such as 7d, 24h, or 30m.
--query matches title, cwd, id, model, and agent. It does not search the transcript."#;

const SESSIONS_SHOW_HELP: &str = r#"usage: promptscope sessions show <id> [--json]

One row plus summary numbers for a session id from sessions list.
Exits 3 when the id is not in the library."#;

const SKILL_HELP: &str = r#"usage: promptscope skill install [--dest DIR] [--json] [--dry-run]
       promptscope skill check [--dest DIR] [--json]

install writes the embedded skill. The default directory is ~/.agents/skills/promptscope.
check compares that directory with the embedded skill. Exit 8 is drift. Exit 3 means the directory is missing."#;

const UPDATE_HELP: &str = r#"usage: promptscope update [--check] [--json] [--force] [--replace-running-app]

Downloads and installs the latest release. This command runs the updater next to the installed binary.
--replace-running-app lets the installed Promptscope window replace its own open app bundle; quit and reopen it to finish."#;
