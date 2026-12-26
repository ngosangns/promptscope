use crate::models::SkillMeasure;
use crate::text::preview;
use serde_json::{Map, Number, Value};

/// Loose readers for parsed JSON. Every analyzer reads the same untyped shapes.
pub fn int(value: Option<&Value>) -> Option<i64> {
    let value = value?;
    if let Some(number) = value.as_i64() {
        return Some(number);
    }
    value.as_f64().map(|number| number.trunc() as i64)
}

/// A token, byte or window figure from a log. A negative one was not recorded,
/// and one past 2^53 is capped so that adding a few never overflows.
pub fn count(value: Option<&Value>) -> Option<i64> {
    int(value)
        .filter(|number| *number >= 0)
        .map(|number| number.min(1 << 53))
}

/// A share or percentage from a log; a negative one was not recorded.
pub fn percent(value: Option<&Value>) -> Option<f64> {
    double(value).filter(|number| *number >= 0.0)
}

pub fn double(value: Option<&Value>) -> Option<f64> {
    let value = value?;
    value.as_f64()
}

pub fn string_value(value: Option<&Value>) -> String {
    let Some(value) = value else {
        return String::new();
    };
    if let Some(text) = value.as_str() {
        return text.to_string();
    }
    compact_json(value).replace('/', "\\/")
}

/// Message content: a string, or a list of strings and `{text}` parts, joined by newlines.
pub fn content_text(content: Option<&Value>) -> String {
    let Some(content) = content else {
        return String::new();
    };
    if let Some(text) = content.as_str() {
        return text.to_string();
    }
    let Some(parts) = content.as_array() else {
        return String::new();
    };
    parts
        .iter()
        .filter_map(|item| {
            if let Some(text) = item.as_str() {
                return Some(text.to_string());
            }
            item.get("text").and_then(Value::as_str).map(str::to_string)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Epoch milliseconds only; smaller numbers are not timestamps.
pub fn epoch_millis(value: Option<&Value>) -> Option<i64> {
    let number = int(value)?;
    (number > 1_000_000_000_000).then_some(number)
}

pub fn compact_json(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// Foundation's JSONSerialization escapes `/` by default. Tool definition sizes
/// are measured on that encoded form; JSON has no structural slash, so the
/// length is the compact length plus one byte per slash.
pub fn compact_len(value: &Value) -> i64 {
    let text = compact_json(value);
    (text.len() + text.bytes().filter(|byte| *byte == b'/').count()) as i64
}

/// Sort object keys recursively and print without slash escaping.
pub fn sorted_document(value: &Value) -> String {
    let mut copy = value.clone();
    sort_value(&mut copy);
    serde_json::to_string(&copy).unwrap_or_default()
}

pub fn sort_value(value: &mut Value) {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = std::mem::take(map).into_iter().collect();
            entries.sort_by(|left, right| left.0.cmp(&right.0));
            for (_, child) in entries.iter_mut() {
                sort_value(child);
            }
            let sorted: Map<String, Value> = entries.into_iter().collect();
            *map = sorted;
        }
        Value::Array(items) => {
            for item in items {
                sort_value(item);
            }
        }
        Value::Number(number) => {
            if let Some(float) = number.as_f64() {
                if float.is_finite()
                    && float.fract() == 0.0
                    && float >= i64::MIN as f64
                    && float <= i64::MAX as f64
                {
                    *value = Value::Number(Number::from(float as i64));
                }
            }
        }
        _ => {}
    }
}

/// Keep the eight heaviest tool results, largest first.
pub fn consider_heavy(heavy: &mut Vec<(String, i64)>, tool: &str, bytes: i64) {
    if bytes <= 0 {
        return;
    }
    if heavy.len() < 8 || bytes > heavy[heavy.len() - 1].1 {
        heavy.push((tool.to_string(), bytes));
        heavy.sort_by_key(|entry| std::cmp::Reverse(entry.1));
        if heavy.len() > 8 {
            heavy.truncate(8);
        }
    }
}

#[derive(Clone, Copy)]
pub enum CatalogPattern {
    /// Devin: `- **name**: description`
    Bold,
    /// DSH: ``- `name`: description``
    Backtick,
}

/// Catalog rows start at each match and run to the next match.
pub fn parse_catalog_skills(
    text: &str,
    pattern: CatalogPattern,
    origin: &str,
) -> Vec<SkillMeasure> {
    let bytes = text.as_bytes();
    let mut matches: Vec<(usize, String)> = Vec::new();
    let mut line_start = 0usize;
    while line_start <= bytes.len() {
        let mut cursor = line_start;
        while cursor < bytes.len() && (bytes[cursor] == b' ' || bytes[cursor] == b'\t') {
            cursor += 1;
        }
        if cursor + 2 <= bytes.len() && &bytes[cursor..cursor + 2] == b"- " {
            let body = cursor + 2;
            match pattern {
                CatalogPattern::Bold => {
                    if body + 2 <= bytes.len() && &bytes[body..body + 2] == b"**" {
                        if let Some(close_offset) = text[body + 2..].find("**") {
                            let close = body + 2 + close_offset;
                            if close > body + 2 {
                                let after = &text[close + 2..];
                                if after.trim_start().starts_with(':') {
                                    let name = text[body + 2..close].trim();
                                    if !name.is_empty() {
                                        matches.push((line_start, name.to_string()));
                                    }
                                }
                            }
                        }
                    }
                }
                CatalogPattern::Backtick => {
                    if body < bytes.len() && bytes[body] == b'`' {
                        if let Some(close_offset) = text[body + 1..].find('`') {
                            let close = body + 1 + close_offset;
                            if close > body + 1 {
                                let after = &text[close + 1..];
                                if after.trim_start().starts_with(':') {
                                    let name = text[body + 1..close].trim();
                                    if !name.is_empty() {
                                        matches.push((line_start, name.to_string()));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        let Some(newline) = bytes[line_start..].iter().position(|byte| *byte == b'\n') else {
            break;
        };
        line_start += newline + 1;
    }

    let mut order: Vec<String> = Vec::new();
    let mut by_name: std::collections::HashMap<String, SkillMeasure> =
        std::collections::HashMap::new();
    for (index, (start, name)) in matches.iter().enumerate() {
        let end = matches
            .get(index + 1)
            .map(|(next, _)| *next)
            .unwrap_or(text.len());
        let block = &text[*start..end];
        let measure = SkillMeasure {
            name: name.clone(),
            catalog_bytes: block.len() as i64,
            summary: preview(block, 180),
            path: None,
            origin: origin.to_string(),
            disk_bytes: None,
            read_count: 0,
        };
        if let Some(existing) = by_name.get_mut(name) {
            if measure.catalog_bytes > existing.catalog_bytes {
                existing.catalog_bytes = measure.catalog_bytes;
                existing.summary = measure.summary;
            }
        } else {
            order.push(name.clone());
            by_name.insert(name.clone(), measure);
        }
    }
    order
        .into_iter()
        .filter_map(|name| by_name.remove(&name))
        .collect()
}
