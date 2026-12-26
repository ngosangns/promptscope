use crate::models::{McpMeasure, SectionMeasure, SkillMeasure};
use chrono::{DateTime, NaiveDate, SecondsFormat, TimeZone, Utc};
use serde_json::Value;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub fn file_size(path: &Path) -> i64 {
    std::fs::metadata(path)
        .map(|meta| meta.len() as i64)
        .unwrap_or(0)
}

pub fn is_dir(path: &Path) -> bool {
    path.is_dir()
}

/// Read up to `max_bytes`, yielding one line at a time without the newline.
/// Returns true when the file continues past the cap and the reader was not stopped.
pub fn for_each_line<F: FnMut(&str) -> bool>(
    path: &Path,
    max_bytes: i64,
    mut yield_line: F,
) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let max_bytes = max_bytes.max(0) as usize;
    let mut consumed = 0usize;
    let mut truncated = false;
    let mut stopped = false;
    let mut buffer: Vec<u8> = Vec::new();
    while !stopped {
        if consumed == max_bytes {
            // A file exactly at the cap is whole.
            truncated = matches!(file.read(&mut [0u8]), Ok(1));
            break;
        }
        let want = (64 * 1024).min(max_bytes - consumed);
        let mut chunk = vec![0u8; want];
        let read = match file.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(read) => read,
        };
        consumed += read;
        // What was already buffered holds no newline; searching it again on
        // every chunk made one long line take quadratic time.
        let mut seen = buffer.len();
        buffer.extend_from_slice(&chunk[..read]);
        let mut start = 0usize;
        while let Some(offset) = buffer[seen..].iter().position(|byte| *byte == b'\n') {
            let newline = seen + offset;
            let line = String::from_utf8_lossy(&buffer[start..newline]).into_owned();
            start = newline + 1;
            seen = start;
            if !yield_line(&line) {
                stopped = true;
                break;
            }
        }
        if start > 0 {
            buffer.drain(..start);
        }
    }
    if !truncated && !stopped && !buffer.is_empty() {
        let line = String::from_utf8_lossy(&buffer).into_owned();
        yield_line(&line);
    }
    truncated && !stopped
}

/// The last `max_bytes` of a file, for reading a trailing usage record.
pub fn tail(path: &Path, max_bytes: i64) -> String {
    let Ok(mut file) = File::open(path) else {
        return String::new();
    };
    let Ok(end) = file.seek(SeekFrom::End(0)) else {
        return String::new();
    };
    let back = max_bytes.max(0) as u64;
    let start = end.saturating_sub(back);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return String::new();
    }
    let mut data = Vec::new();
    if file.read_to_end(&mut data).is_err() {
        return String::new();
    }
    String::from_utf8_lossy(&data).into_owned()
}

pub fn read_text(path: &Path, max_bytes: i64) -> (String, bool) {
    let mut parts: Vec<String> = Vec::new();
    let truncated = for_each_line(path, max_bytes, |line| {
        parts.push(line.to_string());
        true
    });
    (parts.join("\n"), truncated)
}

pub enum JsonFile {}

impl JsonFile {
    pub fn object(path: &Path, max_bytes: i64) -> Option<Value> {
        if file_size(path) > max_bytes {
            return None;
        }
        let data = std::fs::read(path).ok()?;
        match serde_json::from_slice::<Value>(&data).ok()? {
            Value::Object(object) => Some(Value::Object(object)),
            _ => None,
        }
    }

    pub fn line_object(line: &str) -> Option<Value> {
        match serde_json::from_str::<Value>(line).ok()? {
            value @ Value::Object(_) => Some(value),
            _ => None,
        }
    }
}

/// One reader for every clock the logs use: ISO strings, epoch seconds, epoch milliseconds.
pub fn clock_millis(value: Option<&Value>) -> Option<i64> {
    let value = value?;
    if let Some(text) = value.as_str() {
        if let Some(date) = dates_parse(text) {
            return Some(date.timestamp_millis());
        }
        return text
            .parse::<f64>()
            .ok()
            .and_then(|number| clock_number(number.trunc() as i64));
    }
    if let Some(number) = value.as_i64() {
        return clock_number(number);
    }
    if let Some(number) = value.as_f64() {
        return clock_number(number.trunc() as i64);
    }
    None
}

fn clock_number(value: i64) -> Option<i64> {
    if value > 1_000_000_000_000 {
        Some(value)
    } else if value > 1_000_000_000 {
        Some(value * 1000)
    } else {
        None
    }
}

pub fn dates_parse(value: &str) -> Option<DateTime<Utc>> {
    if value.is_empty() {
        return None;
    }
    if let Ok(date) = DateTime::parse_from_rfc3339(value) {
        return Some(date.with_timezone(&Utc));
    }
    for format in ["%Y-%m-%dT%H:%M:%S%.f%:z", "%Y-%m-%dT%H:%M:%S%:z"] {
        if let Ok(date) = DateTime::parse_from_str(value, format) {
            return Some(date.with_timezone(&Utc));
        }
    }
    for format in ["%Y-%m-%dT%H:%M:%S%.fZ", "%Y-%m-%dT%H:%M:%SZ"] {
        if let Ok(date) = chrono::NaiveDateTime::parse_from_str(value, format) {
            return Some(Utc.from_utc_datetime(&date));
        }
    }
    if let Ok(date) = NaiveDate::parse_from_str(value, "%Y-%m-%d") {
        return Some(Utc.from_utc_datetime(&date.and_hms_opt(0, 0, 0)?));
    }
    None
}

pub fn utc_string(date: DateTime<Utc>) -> String {
    date.to_rfc3339_opts(SecondsFormat::Secs, true)
}

pub fn preview(text: &str, limit: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let count = collapsed.chars().count();
    if count <= limit {
        return collapsed;
    }
    let mut out: String = collapsed.chars().take(limit.saturating_sub(1)).collect();
    out.push('…');
    out
}

pub fn user_query(text: &str) -> Option<String> {
    let open = text.find("<user_query>")?;
    let rest = &text[open + "<user_query>".len()..];
    if let Some(close) = rest.find("</user_query>") {
        return Some(rest[..close].to_string());
    }
    Some(rest.chars().take(500).collect())
}

/// The user text with the harness's injected blocks removed. Codex puts the
/// environment, permissions and AGENTS.md into the first user message; Claude
/// and Cursor place reminders there too. None means there is no real query.
pub fn clean_query(text: &str) -> Option<String> {
    let mut rest = text.to_string();
    for (open, close) in [
        ("<environment_context>", "</environment_context>"),
        ("<user_instructions>", "</user_instructions>"),
        ("<permissions instructions>", "</permissions instructions>"),
        ("<system-reminder>", "</system-reminder>"),
        ("<command-message>", "</command-message>"),
        (AGENTS_MD.0, AGENTS_MD.1),
        ("<turn_aborted>", "</turn_aborted>"),
        ("<subagent_notification>", "</subagent_notification>"),
    ] {
        rest = strip_block(&rest, open, close);
    }
    let trimmed = rest.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("<command-name>")
        || trimmed.starts_with("<local-command")
        || trimmed.starts_with("<bash-input>")
        || trimmed.starts_with("Caveat: The messages below were generated")
    {
        return None;
    }
    Some(preview(trimmed, 200))
}

/// How Codex wraps AGENTS.md in a user message.
const AGENTS_MD: (&str, &str) = ("# AGENTS.md instructions for ", "</INSTRUCTIONS>");

/// The AGENTS.md block at the start of a Codex user message.
pub fn agents_md(text: &str) -> Option<&str> {
    if !text.starts_with(AGENTS_MD.0) {
        return None;
    }
    let end = text.find(AGENTS_MD.1)? + AGENTS_MD.1.len();
    Some(&text[..end])
}

fn strip_block(text: &str, open: &str, close: &str) -> String {
    let mut rest = text.to_string();
    while let Some(start) = rest.find(open) {
        let after = start + open.len();
        let Some(offset) = rest[after..].find(close) else {
            break;
        };
        let end = after + offset + close.len();
        rest.replace_range(start..end, " ");
    }
    rest
}

struct Line<'a> {
    text: &'a str,
    start: usize,
    end: usize,
}

fn lines_with_spans(text: &str) -> Vec<Line<'_>> {
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut cursor = 0usize;
    while cursor < bytes.len() {
        if let Some(offset) = bytes[cursor..].iter().position(|byte| *byte == b'\n') {
            let newline = cursor + offset;
            lines.push(Line {
                text: &text[cursor..newline],
                start: cursor,
                end: newline + 1,
            });
            cursor = newline + 1;
        } else {
            lines.push(Line {
                text: &text[cursor..],
                start: cursor,
                end: bytes.len(),
            });
            break;
        }
    }
    lines
}

pub fn sections(text: &str) -> Vec<SectionMeasure> {
    let lines = lines_with_spans(text);
    let mut measures: Vec<SectionMeasure> = Vec::new();
    let mut covered: Vec<(usize, usize)> = Vec::new();
    let mut depth = 0usize;
    let mut name = String::new();
    let mut section_start: Option<usize> = None;

    for line in &lines {
        let Some(tag) = structural_tag(line.text) else {
            continue;
        };
        if tag.open {
            if depth == 0 {
                name = tag.name;
                section_start = Some(line.start);
            }
            depth += 1;
        } else if depth > 0 {
            depth -= 1;
            if depth == 0 {
                if let Some(start) = section_start {
                    let slice = &text[start..line.end];
                    measures.push(SectionMeasure::new(
                        name.clone(),
                        slice.len() as i64,
                        preview(&section_body(slice, &name), 160),
                    ));
                    covered.push((start, line.end));
                    section_start = None;
                }
            }
        }
    }
    if depth > 0 {
        if let Some(start) = section_start {
            let slice = &text[start..];
            measures.push(SectionMeasure::new(
                name.clone(),
                slice.len() as i64,
                preview(&section_body(slice, &name), 160),
            ));
            covered.push((start, text.len()));
        }
    }

    let mut preamble = String::new();
    let mut walk = 0usize;
    for (start, end) in &covered {
        if walk <= *start {
            preamble.push_str(&text[walk..*start]);
            walk = *end;
        }
    }
    if walk < text.len() {
        preamble.push_str(&text[walk..]);
    }
    if !preamble.trim().is_empty() {
        measures.insert(
            0,
            SectionMeasure::new("preamble", preamble.len() as i64, preview(&preamble, 160)),
        );
    }
    measures
}

fn section_body(slice: &str, name: &str) -> String {
    let mut body = slice.to_string();
    let open_marker = format!("<{name}");
    if let Some(open) = body.find(&open_marker) {
        if let Some(end_offset) = body[open + open_marker.len()..].find('>') {
            let end = open + open_marker.len() + end_offset;
            body.replace_range(open..=end, "");
        }
    }
    body = body.replace(&format!("</{name}>"), "");
    body
}

struct StructuralTag {
    open: bool,
    name: String,
}

fn structural_tag(line: &str) -> Option<StructuralTag> {
    let trimmed = line.trim();
    if !trimmed.starts_with('<') || !trimmed.ends_with('>') || trimmed.contains('\n') {
        return None;
    }
    let mut inner = &trimmed[1..trimmed.len() - 1];
    let open = !inner.starts_with('/');
    if !open {
        inner = &inner[1..];
    }
    if inner.ends_with('/') {
        return None;
    }
    let name = inner.split(' ').next().unwrap_or(inner);
    if !is_tag_name(name) {
        return None;
    }
    Some(StructuralTag {
        open,
        name: name.to_string(),
    })
}

fn is_tag_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_alphabetic() || first == '_') {
        return false;
    }
    name.chars()
        .all(|ch| ch.is_alphanumeric() || ch == '_' || ch == '-')
}

fn is_skill_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|ch| ch.is_alphanumeric() || ch == '-' || ch == '_' || ch == '.')
}

struct SkillHeader {
    name: String,
    desc: String,
}

fn skill_header(line: &str) -> Option<SkillHeader> {
    let rest = line.strip_prefix("- ")?;
    let colon = rest.find(':')?;
    let name = &rest[..colon];
    if !is_skill_name(name) {
        return None;
    }
    Some(SkillHeader {
        name: name.to_string(),
        desc: rest[colon + 1..].trim().to_string(),
    })
}

pub fn skills(text: &str) -> Vec<SkillMeasure> {
    if !text.contains("skills are available") {
        return Vec::new();
    }
    let mut out: Vec<SkillMeasure> = Vec::new();
    let mut bucket: Vec<String> = Vec::new();

    fn flush(out: &mut Vec<SkillMeasure>, bucket: &mut Vec<String>) {
        if let Some(header) = bucket.first().and_then(|line| skill_header(line)) {
            let block = bucket.join("\n");
            let mut path: Option<String> = None;
            let mut summary = header.desc;
            for line in bucket.iter().skip(1) {
                let trimmed = line.trim();
                if let Some(rest) = trimmed.strip_prefix("Absolute path:") {
                    path = Some(rest.trim().to_string());
                } else if let Some(rest) = trimmed.strip_prefix("Use when:") {
                    let when = rest.trim();
                    if !when.is_empty() && summary.chars().count() < 180 {
                        summary = if summary.is_empty() {
                            when.to_string()
                        } else {
                            format!("{summary} {when}")
                        };
                    }
                }
            }
            out.push(SkillMeasure {
                name: header.name,
                catalog_bytes: block.len() as i64,
                summary: preview(&summary, 180),
                path: path.clone(),
                origin: skill_origin(path.as_deref()).to_string(),
                disk_bytes: None,
                read_count: 0,
            });
        }
        bucket.clear();
    }

    for line in text.split('\n') {
        if skill_header(line).is_some() {
            flush(&mut out, &mut bucket);
            bucket.push(line.to_string());
        } else if !bucket.is_empty()
            && (line.is_empty() || line.starts_with(' ') || line.starts_with('\t'))
        {
            bucket.push(line.to_string());
        } else if !bucket.is_empty() {
            flush(&mut out, &mut bucket);
        }
    }
    flush(&mut out, &mut bucket);
    out
}

struct McpHeader {
    name: String,
    tool_count: Option<i64>,
    paren: String,
    blurb: String,
}

fn mcp_header(line: &str) -> Option<McpHeader> {
    let rest = line.strip_prefix("- ")?;
    let open = rest.find('(')?;
    let close_offset = rest[open..].find(')')?;
    let close = open + close_offset;
    let name = rest[..open].trim();
    if !is_skill_name(name) {
        return None;
    }
    let paren = rest[open + 1..close].to_string();
    let after = rest[close + 1..].trim();
    let blurb = after
        .strip_prefix(':')
        .map(|value| value.trim().to_string())
        .unwrap_or_else(|| after.to_string());
    let first = paren
        .split(' ')
        .next()
        .and_then(|value| value.parse::<i64>().ok());
    let counted = if paren.contains("tool") { first } else { None };
    Some(McpHeader {
        name: name.to_string(),
        tool_count: counted,
        paren,
        blurb,
    })
}

pub fn mcp_servers(text: &str) -> Vec<McpMeasure> {
    if !text.contains("MCP servers") {
        return Vec::new();
    }
    let mut out: Vec<McpMeasure> = Vec::new();
    let mut mode: Option<String> = None;
    let mut bucket: Vec<String> = Vec::new();

    fn flush(out: &mut Vec<McpMeasure>, mode: &Option<String>, bucket: &mut Vec<String>) {
        if let Some(header) = bucket.first().and_then(|line| mcp_header(line)) {
            let block = bucket.join("\n");
            let mut blurb = header.blurb;
            for line in bucket.iter().skip(1) {
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    blurb += if blurb.is_empty() { "" } else { " " };
                    blurb.push_str(trimmed);
                }
            }
            let mut status = mode.clone().unwrap_or_else(|| "unknown".into());
            if header.paren.to_lowercase().contains("auth") {
                status = "auth".into();
            }
            out.push(McpMeasure {
                name: header.name,
                catalog_bytes: block.len() as i64,
                tool_count: header.tool_count,
                status,
                tools: Vec::new(),
                blurb: preview(&blurb, 180),
            });
        }
        bucket.clear();
    }

    for line in text.split('\n') {
        let trimmed = line.trim();
        if trimmed.contains("failed to connect") {
            flush(&mut out, &mode, &mut bucket);
            mode = Some("failed".into());
            continue;
        }
        if trimmed.contains("MCP servers connected") {
            flush(&mut out, &mode, &mut bucket);
            mode = Some("connected".into());
            continue;
        }
        if mcp_header(line).is_some() {
            flush(&mut out, &mode, &mut bucket);
            bucket.push(line.to_string());
        } else if !bucket.is_empty()
            && (line.is_empty() || line.starts_with(' ') || line.starts_with('\t'))
        {
            bucket.push(line.to_string());
        } else if !bucket.is_empty() {
            flush(&mut out, &mode, &mut bucket);
        }
    }
    flush(&mut out, &mode, &mut bucket);
    out
}

/// JSON serializers often write `\/`. Skill paths are compared after this fold.
pub fn normalize_slashes(text: &str) -> String {
    text.replace("\\/", "/")
}

pub fn skill_paths(text: &str) -> Vec<String> {
    let text = normalize_slashes(text);
    let bytes = text.as_bytes();
    let marker = b"SKILL.md";
    let mut found = Vec::new();
    let mut search = 0usize;
    while search + marker.len() <= bytes.len() {
        let Some(offset) = find_bytes(&bytes[search..], marker) else {
            break;
        };
        let start_match = search + offset;
        let end = start_match + marker.len();
        let mut start = start_match;
        while start > 0 {
            let previous = text[..start].chars().next_back().unwrap_or(' ');
            if matches!(previous, ' ' | '"' | '\'' | '\n' | '\t' | '(' | ',' | '\\') {
                break;
            }
            start -= previous.len_utf8();
        }
        let path = &text[start..end];
        if path.contains('/') {
            found.push(path.to_string());
        }
        search = end;
    }
    found
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

pub fn skill_name(path: &str) -> Option<String> {
    let normalized = normalize_slashes(path);
    if !normalized.contains("/skills/") {
        return None;
    }
    let parts: Vec<&str> = normalized
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    let index = parts.iter().rposition(|part| *part == "SKILL.md")?;
    if index == 0 {
        return None;
    }
    let name = parts[index - 1].trim_matches('\\');
    if is_skill_name(name) {
        Some(name.to_string())
    } else {
        None
    }
}

pub fn skill_origin(path: Option<&str>) -> &'static str {
    let Some(path) = path else {
        return "unknown";
    };
    if path.contains("/bundled/skills/") || path.contains("/.grok/bundled/") {
        return "bundled";
    }
    if path.contains("/.grok/skills/")
        || path.contains("/.kiro/skills/")
        || path.contains("/.agents/skills/")
        || path.contains("/.pi/agent/skills/")
        || path.contains("/.omp/agent/skills/")
        || path.contains("/.config/devin/skills/")
        || path.contains("/.claude/skills/")
        || path.contains("/.codex/skills/")
        || path.contains("/.cursor/skills/")
        || path.contains("/.qoder/skills/")
    {
        return "user";
    }
    "project"
}

pub struct SkillFiles;

impl SkillFiles {
    pub fn disk_bytes(path: Option<&str>) -> Option<i64> {
        let mut path = path?.to_string();
        if path.is_empty() {
            return None;
        }
        if let Some(rest) = path.strip_prefix("file://") {
            path = percent_decode(rest);
        }
        let path = PathBuf::from(&path);
        if !path.exists() {
            return None;
        }
        let file = if path.is_dir() {
            path.join("SKILL.md")
        } else {
            path
        };
        file.exists().then(|| file_size(&file))
    }
}

pub struct Paths;

impl Paths {
    pub fn is_temporary(cwd: &str) -> bool {
        cwd.starts_with("/tmp")
            || cwd.starts_with("/private/tmp")
            || cwd.starts_with("/var/folders")
            || cwd.starts_with("/private/var/folders")
    }

    pub fn short(cwd: &str) -> String {
        let decoded = percent_decode(cwd);
        let path = Path::new(&decoded);
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("");
        if name.is_empty() {
            decoded
        } else {
            name.to_string()
        }
    }
}

pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
            if let Some(value) = hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                out.push(value);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub struct TrailLabel;

impl TrailLabel {
    const KEYS: [&'static str; 18] = [
        "intent",
        "description",
        "command",
        "cmd",
        "path",
        "file_path",
        "target_file",
        "target_directory",
        "directory",
        "filePath",
        "pattern",
        "query",
        "url",
        "skill",
        "name",
        "title",
        "task",
        "prompt",
    ];

    pub fn tool(name: &str, arguments: Option<&Value>, intent: Option<&str>) -> String {
        let parsed;
        let object = match arguments {
            Some(Value::Object(map)) => Some(map),
            Some(Value::String(text)) => {
                parsed = serde_json::from_str::<Value>(text).ok();
                match parsed.as_ref() {
                    Some(Value::Object(map)) => Some(map),
                    _ => None,
                }
            }
            _ => None,
        };
        let mut hint = intent.unwrap_or("").to_string();
        if hint.is_empty() {
            if let Some(object) = object {
                for key in Self::KEYS {
                    if let Some(Value::String(value)) = object.get(key) {
                        if !value.is_empty() {
                            hint = value.clone();
                            break;
                        }
                    }
                }
            }
        }
        let cleaned = preview(&hint, 70);
        if cleaned.is_empty() {
            name.to_string()
        } else {
            format!("{name} · {cleaned}")
        }
    }

    pub fn is_subagent(name: &str) -> bool {
        let lower = name.to_lowercase();
        if lower.contains("output") || lower.contains("result") {
            return false;
        }
        lower.contains("subagent") || lower == "task" || lower == "workflow"
    }

    /// A failed tool result: an explicit flag, a non-zero exit code at the end, or a rejection notice.
    pub fn looks_failed(text: &str) -> bool {
        if text.starts_with("Tool rejected")
            || text.starts_with("Error:")
            || text.starts_with("Failed to ")
        {
            return true;
        }
        if text.contains("validation failed") && text.chars().count() < 600 {
            return true;
        }
        let tail: String = {
            let chars: Vec<char> = text.chars().collect();
            let start = chars.len().saturating_sub(80);
            chars[start..].iter().collect()
        };
        let Some(position) = tail.rfind("Exit code: ") else {
            return false;
        };
        let rest = &tail[position + "Exit code: ".len()..];
        let code: String = rest
            .chars()
            .take_while(|ch| *ch == '-' || ch.is_ascii_digit())
            .collect();
        !code.is_empty() && code != "0"
    }
}

/// A log may be read while its agent is still appending, at any byte.
#[cfg(test)]
mod line_tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #![proptest_config(ProptestConfig { cases: 256, failure_persistence: None, ..ProptestConfig::default() })]

        /// Against splitting the whole content: every line up to the cap, the
        /// unfinished tail only when the file ends inside the cap, and the file
        /// left as it was.
        #[test]
        fn lines_match_a_plain_split(
            data in prop::collection::vec(prop_oneof![3 => Just(b'\n'), 7 => any::<u8>()], 0..200),
            cap in 0i64..220,
        ) {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("log.jsonl");
            std::fs::write(&path, &data).unwrap();

            let mut got = Vec::new();
            let truncated = for_each_line(&path, cap, |line| {
                got.push(line.to_string());
                true
            });

            let cut = data.len() > cap as usize;
            let read = &data[..data.len().min(cap as usize)];
            let mut want: Vec<String> = read
                .split(|byte| *byte == b'\n')
                .map(|line| String::from_utf8_lossy(line).into_owned())
                .collect();
            // After the last newline: nothing, a line cut by the cap, or a tail.
            if cut || want.last().is_some_and(String::is_empty) {
                want.pop();
            }
            prop_assert_eq!(got, want);
            prop_assert_eq!(truncated, cut);
            prop_assert_eq!(std::fs::read(&path).unwrap(), data);
        }
    }
}
