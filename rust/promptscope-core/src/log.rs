//! Diagnostic log. Off by default, so a plain run prints exactly what it did
//! before. Records go to stderr and, when asked, to a size-capped file. Nothing
//! here ever writes to stdout, which carries the command output and JSON.
//!
//! Level, highest precedence first: `--log-level`, `--debug` / `-v` / `-vv` /
//! `-vvv`, `PROMPTSCOPE_LOG`, `PROMPTSCOPE_DEBUG`, off. File: `--log-file` or
//! `PROMPTSCOPE_LOG_FILE`. Records never carry transcript text: they name
//! paths, counts, sizes and durations. `redact` still masks credential-shaped
//! values in anything that reaches a record (an argument, an OS error).

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Mutex;

/// A file larger than this moves to `<file>.1` (replacing the older copy) and a
/// fresh file starts, so the log never exceeds about twice this size.
pub const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Off = 0,
    Error = 1,
    Warn = 2,
    Info = 3,
    Debug = 4,
    Trace = 5,
}

impl Level {
    pub fn parse(text: &str) -> Option<Level> {
        match text.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "0" => Some(Level::Off),
            "error" => Some(Level::Error),
            "warn" | "warning" => Some(Level::Warn),
            "info" => Some(Level::Info),
            "debug" => Some(Level::Debug),
            "trace" => Some(Level::Trace),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Level::Off => "OFF",
            Level::Error => "ERROR",
            Level::Warn => "WARN",
            Level::Info => "INFO",
            Level::Debug => "DEBUG",
            Level::Trace => "TRACE",
        }
    }

    fn from_u8(value: u8) -> Level {
        match value {
            1 => Level::Error,
            2 => Level::Warn,
            3 => Level::Info,
            4 => Level::Debug,
            5 => Level::Trace,
            _ => Level::Off,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogConfig {
    pub level: Level,
    pub file: Option<PathBuf>,
    /// Where the level came from, for the first debug record.
    pub source: &'static str,
}

impl Default for LogConfig {
    fn default() -> Self {
        LogConfig {
            level: Level::Off,
            file: None,
            source: "default",
        }
    }
}

impl LogConfig {
    /// Splits the global log flags out of `args` and merges them with the
    /// environment. Returns the remaining arguments for the command. Flags after
    /// a bare `--` are positionals and are left alone. `Err` is a usage message.
    pub fn resolve(
        args: &[String],
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Result<(LogConfig, Vec<String>), String> {
        let mut rest = Vec::with_capacity(args.len());
        let mut flag_level: Option<Level> = None;
        let mut verbose = 0u8;
        let mut debug = false;
        let mut file: Option<PathBuf> = None;
        let mut index = 0usize;
        while index < args.len() {
            let arg = &args[index];
            if arg == "--" {
                rest.extend(args[index..].iter().cloned());
                break;
            }
            let (name, inline) = match arg.strip_prefix("--").and_then(|r| r.split_once('=')) {
                Some((name, value)) => (format!("--{name}"), Some(value.to_string())),
                None => (arg.clone(), None),
            };
            match name.as_str() {
                "--debug" if inline.is_none() => debug = true,
                "--verbose" if inline.is_none() => verbose = verbose.saturating_add(1),
                "-v" | "-vv" | "-vvv" => verbose = verbose.saturating_add(name.len() as u8 - 1),
                "--log-level" | "--log-file" => {
                    let value = match inline {
                        Some(value) => value,
                        None => {
                            index += 1;
                            match args.get(index) {
                                Some(value) if !value.starts_with('-') => value.clone(),
                                _ => return Err(format!("missing value for {name}")),
                            }
                        }
                    };
                    if value.is_empty() {
                        return Err(format!("missing value for {name}"));
                    }
                    if name == "--log-level" {
                        flag_level = Some(Level::parse(&value).ok_or_else(|| {
                            format!("{name} needs off, error, warn, info, debug or trace: {value}")
                        })?);
                    } else {
                        file = Some(PathBuf::from(value));
                    }
                }
                _ => rest.push(arg.clone()),
            }
            index += 1;
        }

        let mut config = LogConfig::default();
        let env_level = env("PROMPTSCOPE_LOG").filter(|v| !v.trim().is_empty());
        if let Some(level) = flag_level {
            config.level = level;
            config.source = "--log-level";
        } else if debug || verbose > 0 {
            let (level, source) = if debug {
                (Level::Debug, "--debug")
            } else {
                match verbose {
                    1 => (Level::Info, "-v"),
                    2 => (Level::Debug, "-vv"),
                    _ => (Level::Trace, "-vvv"),
                }
            };
            config.level = level;
            config.source = source;
        } else if let Some(text) = env_level {
            match Level::parse(&text) {
                Some(level) => {
                    config.level = level;
                    config.source = "PROMPTSCOPE_LOG";
                }
                None => {
                    return Err(format!(
                        "PROMPTSCOPE_LOG needs off, error, warn, info, debug or trace: {text}"
                    ))
                }
            }
        } else if env("PROMPTSCOPE_DEBUG").is_some_and(|v| truthy(&v)) {
            config.level = Level::Debug;
            config.source = "PROMPTSCOPE_DEBUG";
        }
        config.file = file.or_else(|| {
            env("PROMPTSCOPE_LOG_FILE")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from)
        });
        Ok((config, rest))
    }
}

fn truthy(text: &str) -> bool {
    !matches!(
        text.trim().to_ascii_lowercase().as_str(),
        "" | "0" | "false" | "no" | "off"
    )
}

static LEVEL: AtomicU8 = AtomicU8::new(0);
static SINK: Mutex<Option<Sink>> = Mutex::new(None);

struct Sink {
    path: PathBuf,
    file: File,
    written: u64,
}

impl Sink {
    fn open(path: &Path) -> std::io::Result<Sink> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        if size >= MAX_LOG_BYTES {
            rotate(path);
        }
        let file = open_append(path)?;
        let written = file.metadata().map(|m| m.len()).unwrap_or(0);
        Ok(Sink {
            path: path.to_path_buf(),
            file,
            written,
        })
    }

    fn write(&mut self, line: &str) {
        if self.written + line.len() as u64 > MAX_LOG_BYTES {
            rotate(&self.path);
            if let Ok(file) = open_append(&self.path) {
                self.file = file;
                self.written = 0;
            }
        }
        if self.file.write_all(line.as_bytes()).is_ok() {
            self.written += line.len() as u64;
        }
    }
}

fn rotate(path: &Path) {
    let mut name = path.as_os_str().to_os_string();
    name.push(".1");
    let _ = std::fs::rename(path, PathBuf::from(name));
}

fn open_append(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

/// Installs the level and the file. A file that cannot be opened is reported
/// once on stderr and logging continues to stderr only.
pub fn init(config: &LogConfig) {
    LEVEL.store(config.level as u8, Ordering::SeqCst);
    let mut sink = SINK.lock().unwrap_or_else(|e| e.into_inner());
    *sink = None;
    if config.level == Level::Off {
        return;
    }
    if let Some(path) = &config.file {
        match Sink::open(path) {
            Ok(opened) => *sink = Some(opened),
            Err(error) => {
                let _ = writeln!(
                    std::io::stderr(),
                    "promptscope: cannot open log file {}: {}",
                    path.display(),
                    redact(&error.to_string())
                );
            }
        }
    }
}

pub fn level() -> Level {
    Level::from_u8(LEVEL.load(Ordering::Relaxed))
}

pub fn enabled(level_wanted: Level) -> bool {
    level_wanted != Level::Off && level_wanted <= level()
}

/// One line: `2025-01-31T09:30:00.123Z DEBUG scan: message`. Public so tests can
/// check the shape without a global.
pub fn format_record(level: Level, target: &str, message: &str) -> String {
    format!(
        "{} {:<5} {}: {}\n",
        chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ"),
        level.label(),
        target,
        redact(message).replace('\n', "\\n")
    )
}

pub fn write(level_wanted: Level, target: &str, message: &str) {
    if !enabled(level_wanted) {
        return;
    }
    let line = format_record(level_wanted, target, message);
    let _ = std::io::stderr().write_all(line.as_bytes());
    if let Some(sink) = SINK.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        sink.write(&line);
    }
}

#[macro_export]
macro_rules! log_at {
    ($level:expr, $target:expr, $($arg:tt)+) => {
        if $crate::log::enabled($level) {
            $crate::log::write($level, $target, &format!($($arg)+));
        }
    };
}
#[macro_export]
macro_rules! log_error { ($target:expr, $($arg:tt)+) => { $crate::log_at!($crate::log::Level::Error, $target, $($arg)+) }; }
#[macro_export]
macro_rules! log_warn { ($target:expr, $($arg:tt)+) => { $crate::log_at!($crate::log::Level::Warn, $target, $($arg)+) }; }
#[macro_export]
macro_rules! log_info { ($target:expr, $($arg:tt)+) => { $crate::log_at!($crate::log::Level::Info, $target, $($arg)+) }; }
#[macro_export]
macro_rules! log_debug { ($target:expr, $($arg:tt)+) => { $crate::log_at!($crate::log::Level::Debug, $target, $($arg)+) }; }
#[macro_export]
macro_rules! log_trace { ($target:expr, $($arg:tt)+) => { $crate::log_at!($crate::log::Level::Trace, $target, $($arg)+) }; }

const MASK: &str = "***";
const SECRET_KEYS: &[&str] = &[
    "authorization",
    "proxy-authorization",
    "api_key",
    "api-key",
    "apikey",
    "access_token",
    "refresh_token",
    "id_token",
    "token",
    "secret",
    "client_secret",
    "password",
    "passwd",
    "cookie",
    "x-api-key",
];
const SECRET_PREFIXES: &[&str] = &[
    "sk-",
    "ghp_",
    "gho_",
    "ghs_",
    "github_pat_",
    "xoxb-",
    "xoxp-",
    "AKIA",
    "AIza",
];

/// Masks credentials in free text: the value after `Authorization`, `token`,
/// `password`, `api_key` and similar keys (`key=v`, `key: v`, `"key":"v"`,
/// `Bearer v`) and bare tokens with a well-known prefix.
pub fn redact(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut index = 0usize;
    while index < text.len() {
        if !text.is_char_boundary(index) {
            index += 1;
            continue;
        }
        // A key also ends a longer name, as in `GITHUB_TOKEN=`.
        if at_word_start(bytes, index) || bytes[index - 1] == b'_' {
            if let Some(key_len) = SECRET_KEYS
                .iter()
                .find(|key| lower[index..].starts_with(*key))
                .map(|key| key.len())
            {
                let after_key = index + key_len;
                if let Some((value_start, value_end)) = value_span(text, after_key) {
                    out.push_str(&text[index..value_start]);
                    out.push_str(MASK);
                    index = value_end;
                    continue;
                }
            }
        }
        if at_word_start(bytes, index) {
            if let Some(prefix) = SECRET_PREFIXES
                .iter()
                .find(|prefix| text[index..].starts_with(*prefix))
            {
                let end = token_end(text, index + prefix.len());
                if end - index >= prefix.len() + 8 {
                    out.push_str(MASK);
                    index = end;
                    continue;
                }
            }
        }
        let ch = text[index..].chars().next().unwrap_or(' ');
        out.push(ch);
        index += ch.len_utf8();
    }
    out
}

fn at_word_start(bytes: &[u8], index: usize) -> bool {
    index == 0 || !(bytes[index - 1].is_ascii_alphanumeric() || bytes[index - 1] == b'_')
}

fn token_end(text: &str, from: usize) -> usize {
    text[from..]
        .find(|c: char| !(c.is_ascii_alphanumeric() || "-_.~+/=".contains(c)))
        .map(|offset| from + offset)
        .unwrap_or(text.len())
}

/// The span of the secret value after a key, or `None` when the key is not
/// followed by a separator (so a word such as `tokens` or `secretary` is kept).
fn value_span(text: &str, after_key: usize) -> Option<(usize, usize)> {
    let rest = &text[after_key..];
    let separator = rest.find(|c: char| !(c == '"' || c == '\'' || c == ' '))?;
    let lead = &rest[..separator];
    let marker = rest[separator..].chars().next()?;
    if marker != ':' && marker != '=' {
        return None;
    }
    if lead.contains(' ') && !lead.is_empty() {
        return None;
    }
    let mut start = after_key + separator + 1;
    while text[start..].starts_with([' ', '"', '\'']) {
        start += 1;
    }
    let mut end = start;
    let value = &text[start..];
    let scheme = ["Bearer ", "Basic ", "Token "].iter().find(|s| {
        value
            .get(..s.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(s))
    });
    if let Some(scheme) = scheme {
        end += scheme.len();
    }
    let tail = text[end..]
        .find(|c: char| {
            c.is_whitespace()
                || c == '"'
                || c == '\''
                || c == ','
                || c == '&'
                || c == ';'
                || c == '}'
        })
        .map(|offset| end + offset)
        .unwrap_or(text.len());
    (tail > start).then_some((start, tail))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |key| map.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
    }

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    fn resolve(items: &[&str], env: &[(&str, &str)]) -> Result<(LogConfig, Vec<String>), String> {
        LogConfig::resolve(&args(items), &env_of(env))
    }

    #[test]
    fn default_is_off_and_arguments_pass_through() {
        let (config, rest) = resolve(&["scan", "--json"], &[]).unwrap();
        assert_eq!(config.level, Level::Off);
        assert_eq!(config.file, None);
        assert_eq!(rest, args(&["scan", "--json"]));
    }

    #[test]
    fn flags_pick_levels_and_are_removed() {
        let cases: &[(&[&str], Level)] = &[
            (&["--debug", "scan"], Level::Debug),
            (&["scan", "-v"], Level::Info),
            (&["scan", "-vv"], Level::Debug),
            (&["-v", "-v", "-v", "scan"], Level::Trace),
            (&["--verbose", "scan"], Level::Info),
            (&["scan", "--log-level", "warn"], Level::Warn),
            (&["scan", "--log-level=TRACE"], Level::Trace),
        ];
        for (input, level) in cases {
            let (config, rest) = resolve(input, &[]).unwrap();
            assert_eq!(config.level, *level, "{input:?}");
            assert_eq!(rest, args(&["scan"]), "{input:?}");
        }
    }

    #[test]
    fn precedence_is_flag_then_env() {
        let env = [("PROMPTSCOPE_LOG", "error"), ("PROMPTSCOPE_DEBUG", "1")];
        assert_eq!(resolve(&["scan"], &env).unwrap().0.level, Level::Error);
        assert_eq!(
            resolve(&["scan"], &[("PROMPTSCOPE_DEBUG", "1")])
                .unwrap()
                .0
                .level,
            Level::Debug
        );
        assert_eq!(
            resolve(&["scan"], &[("PROMPTSCOPE_DEBUG", "0")])
                .unwrap()
                .0
                .level,
            Level::Off
        );
        assert_eq!(resolve(&["--debug"], &env).unwrap().0.level, Level::Debug);
        let (config, _) = resolve(&["--log-level", "info", "--debug"], &env).unwrap();
        assert_eq!((config.level, config.source), (Level::Info, "--log-level"));
    }

    #[test]
    fn file_comes_from_flag_or_env() {
        let env = [("PROMPTSCOPE_LOG_FILE", "/tmp/env.log")];
        assert_eq!(
            resolve(&["scan"], &env).unwrap().0.file,
            Some(PathBuf::from("/tmp/env.log"))
        );
        let (config, rest) = resolve(&["scan", "--log-file", "/tmp/flag.log"], &env).unwrap();
        assert_eq!(config.file, Some(PathBuf::from("/tmp/flag.log")));
        assert_eq!(rest, args(&["scan"]));
    }

    #[test]
    fn bad_values_are_usage_errors() {
        assert!(resolve(&["--log-level", "loud"], &[]).is_err());
        assert!(resolve(&["--log-level"], &[]).is_err());
        assert!(resolve(&["--log-file"], &[]).is_err());
        assert!(resolve(&["scan"], &[("PROMPTSCOPE_LOG", "loud")]).is_err());
    }

    #[test]
    fn flags_after_double_dash_are_positionals() {
        let (config, rest) = resolve(&["report", "--", "--debug"], &[]).unwrap();
        assert_eq!(config.level, Level::Off);
        assert_eq!(rest, args(&["report", "--", "--debug"]));
    }

    #[test]
    fn redact_masks_credentials_only() {
        let cases = [
            ("Authorization: Bearer abc123.def", "Authorization: ***"),
            ("authorization=Basic dXNlcjpwdw==", "authorization=***"),
            (r#"{"token":"abc","n":1}"#, r#"{"token":"***","n":1}"#),
            ("api_key=zzz&x=1", "api_key=***&x=1"),
            ("password: hunter2 next", "password: *** next"),
            ("pushed ghp_abcdefghij0123456789", "pushed ***"),
            ("key sk-abcdefgh12345678 end", "key *** end"),
            ("tokens counted: 12", "tokens counted: 12"),
            ("secretary=Ann", "secretary=Ann"),
            (
                "path /Users/me/.claude/projects/x.jsonl",
                "path /Users/me/.claude/projects/x.jsonl",
            ),
            ("sk-short", "sk-short"),
            ("héllo token=é1 ok", "héllo token=*** ok"),
        ];
        for (input, expected) in cases {
            assert_eq!(redact(input), expected, "{input}");
        }
    }

    #[test]
    fn record_shape_is_one_redacted_line() {
        let line = format_record(Level::Debug, "scan", "token=abc\nnext");
        assert!(line.ends_with("DEBUG scan: token=***\\nnext\n"), "{line}");
        assert_eq!(line.matches('\n').count(), 1);
    }

    #[test]
    fn file_sink_rotates_at_the_cap() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/promptscope.log");
        let mut sink = Sink::open(&path).unwrap();
        let chunk = "x".repeat(1024 * 1024) + "\n";
        for _ in 0..6 {
            sink.write(&chunk);
        }
        let current = std::fs::metadata(&path).unwrap().len();
        let rotated = std::fs::metadata(dir.path().join("sub/promptscope.log.1"))
            .unwrap()
            .len();
        assert!(current <= MAX_LOG_BYTES && rotated <= MAX_LOG_BYTES);
        assert!(current > 0 && rotated > 0);
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig {
            failure_persistence: None,
            ..Default::default()
        })]

        /// Highest first: `--log-level`, `--debug`, `-v`s, `PROMPTSCOPE_LOG`,
        /// `PROMPTSCOPE_DEBUG`, off.
        #[test]
        fn the_level_comes_from_the_highest_source(
            flag in proptest::option::of(0_usize..6),
            debug in proptest::bool::ANY,
            verbose in 0_usize..5,
            env_level in proptest::option::of(0_usize..6),
            env_debug in proptest::option::of(proptest::bool::ANY),
        ) {
            const LEVELS: [(&str, Level); 6] = [
                ("off", Level::Off),
                ("error", Level::Error),
                ("warn", Level::Warn),
                ("info", Level::Info),
                ("debug", Level::Debug),
                ("trace", Level::Trace),
            ];
            let mut line: Vec<&str> = vec!["scan"];
            line.extend(std::iter::repeat_n("-v", verbose));
            if debug {
                line.push("--debug");
            }
            if let Some(at) = flag {
                line.extend(["--log-level", LEVELS[at].0]);
            }
            let mut env = Vec::new();
            if let Some(at) = env_level {
                env.push(("PROMPTSCOPE_LOG", LEVELS[at].0));
            }
            if let Some(on) = env_debug {
                env.push(("PROMPTSCOPE_DEBUG", if on { "1" } else { "0" }));
            }
            let expected = match (flag, debug, verbose, env_level, env_debug) {
                (Some(at), ..) => LEVELS[at].1,
                (None, true, ..) => Level::Debug,
                (None, false, 1, ..) => Level::Info,
                (None, false, 2, ..) => Level::Debug,
                (None, false, 3.., ..) => Level::Trace,
                (None, false, 0, Some(at), _) => LEVELS[at].1,
                (None, false, 0, None, Some(true)) => Level::Debug,
                (None, false, 0, None, _) => Level::Off,
            };
            let (config, rest) = resolve(&line, &env).unwrap();
            proptest::prop_assert_eq!(config.level, expected);
            proptest::prop_assert_eq!(rest, args(&["scan"]));
        }
    }

    /// The log keeps at most two files of the size limit, the newest lines
    /// with none missing in between, readable by the owner only.
    #[test]
    fn rotation_keeps_the_newest_lines_within_two_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("logs/promptscope.log");
        let older = dir.path().join("logs/promptscope.log.1");
        let chunk = (MAX_LOG_BYTES / 4) as usize;
        let mut written = String::new();
        let mut sink = Sink::open(&path).unwrap();
        for n in 0..24usize {
            // A later run picks the file up where this one left it.
            if n % 7 == 6 {
                sink = Sink::open(&path).unwrap();
            }
            let line = format!("{n:03} {}\n", "x".repeat(chunk / (1 + n % 3)));
            sink.write(&line);
            written.push_str(&line);
            let new = std::fs::read_to_string(&path).unwrap();
            let old = std::fs::read_to_string(&older).unwrap_or_default();
            assert!(new.len() as u64 <= MAX_LOG_BYTES && old.len() as u64 <= MAX_LOG_BYTES);
            assert!(new.ends_with(&line));
            assert!(
                written.ends_with(&(old + &new)),
                "a line went missing at {n}"
            );
        }
        assert!(older.exists(), "nothing rotated");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for file in [&path, &older] {
                let mode = std::fs::metadata(file).unwrap().permissions().mode();
                assert_eq!(mode & 0o077, 0, "{}", file.display());
            }
        }
    }
}
