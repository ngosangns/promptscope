use crate::json::sort_value;
use crate::models::{HeavyResult, SessionReport};
use serde_json::{json, Value};

/// The object `promptscope report <source> <path> --json` prints.
/// The window reads these keys. Schema v1 adds fields only.
pub struct ReportJSON;

impl ReportJSON {
    /// Every list uses the model encoders, so nil optionals stay omitted and the
    /// context numbers and entry clocks are explicit nulls.
    pub fn payload(report: &SessionReport) -> Value {
        json!({
            "standing": report.standing.iter().map(|slice| slice.to_value()).collect::<Vec<_>>(),
            "transcript": report.transcript.iter().map(|slice| slice.to_value()).collect::<Vec<_>>(),
            "sections": report.sections.iter().map(|section| section.to_value()).collect::<Vec<_>>(),
            "skills": report.skills.iter().map(|skill| skill.to_value()).collect::<Vec<_>>(),
            "mcp": report.mcp.iter().map(|server| server.to_value()).collect::<Vec<_>>(),
            "tools": report.tools.iter().map(|tool| tool.to_value()).collect::<Vec<_>>(),
            "turns": report.turns.iter().map(|turn| turn.to_value()).collect::<Vec<_>>(),
            "heavy": report.heavy.iter().map(|item| item.to_value()).collect::<Vec<_>>(),
            "steering": report.steering.iter().map(|doc| doc.to_value()).collect::<Vec<_>>(),
            "notes": report.notes.clone(),
            "contextPercent": report.context_percent.map(Value::from).unwrap_or(Value::Null),
            "contextWindow": report.context_window.map(Value::from).unwrap_or(Value::Null),
            "promptTokens": report.prompt_tokens.map(Value::from).unwrap_or(Value::Null),
            "truncated": report.truncated,
            "entries": report.trajectory.iter().map(|entry| entry.to_value()).collect::<Vec<_>>(),
        })
    }

    /// Keys `--section` accepts. Order here is the text-mode order.
    pub const SECTION_KEYS: [&'static str; 11] = [
        "standing",
        "transcript",
        "sections",
        "skills",
        "mcp",
        "tools",
        "turns",
        "heavy",
        "steering",
        "entries",
        "notes",
    ];

    /// Totals only. `estimatedTokens` is `standingBytes / 4`. Heavy labels are tool names.
    pub fn summary(report: &SessionReport) -> Value {
        let standing = report.standing_bytes();
        let mut heavy: Vec<&HeavyResult> = report.heavy.iter().collect();
        heavy.sort_by(|left, right| {
            right
                .bytes
                .cmp(&left.bytes)
                .then_with(|| left.tool.cmp(&right.tool))
        });
        let heavy: Vec<Value> = heavy
            .into_iter()
            .take(5)
            .map(|item| json!({ "label": item.tool, "bytes": item.bytes }))
            .collect();
        json!({
            "standingBytes": standing,
            "transcriptBytes": report.transcript_composition_bytes(),
            "estimatedTokens": standing / 4,
            "contextPercent": report.context_percent.map(Value::from).unwrap_or(Value::Null),
            "contextWindow": report.context_window.map(Value::from).unwrap_or(Value::Null),
            "promptTokens": report.prompt_tokens.map(Value::from).unwrap_or(Value::Null),
            "counts": {
                "sections": report.sections.len(),
                "skills": report.skills.len(),
                "mcp": report.mcp.len(),
                "tools": report.tools.len(),
                "turns": report.turns.len(),
                "entries": report.trajectory.len(),
            },
            "heavy": heavy,
            "truncated": report.truncated,
        })
    }

    /// Same keys as `payload`. Free-text fields that can carry transcript, user, or tool
    /// content become JSON null. Names, kinds, statuses, and numbers stay.
    pub fn redacted(payload: &Value) -> Value {
        let mut copy = payload.clone();
        for (key, field) in [
            ("sections", "preview"),
            ("skills", "summary"),
            ("mcp", "blurb"),
            ("turns", "preview"),
            ("entries", "label"),
        ] {
            copy[key] = nulling(copy.get(key), field);
        }
        copy
    }

    /// Object with only the requested keys. A key that is not in the payload is `[]`.
    pub fn selecting(payload: &Value, keys: &[String]) -> Value {
        let mut out = serde_json::Map::new();
        for key in keys {
            out.insert(
                key.clone(),
                payload
                    .get(key)
                    .cloned()
                    .unwrap_or_else(|| Value::Array(Vec::new())),
            );
        }
        Value::Object(out)
    }

    /// Drops items from the longest arrays until the document fits. Sets `truncated` when it drops any.
    pub fn fitted(payload: &Value, max_bytes: usize) -> Value {
        let mut payload = payload.clone();
        if encoded_count(&payload) <= max_bytes {
            return payload;
        }
        payload["truncated"] = Value::Bool(true);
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
        // What each item adds to the document, so that dropping one costs no
        // second encoding of everything else.
        let mut lists: Vec<(&str, Vec<usize>)> = order
            .into_iter()
            .filter_map(|key| {
                let list = payload.get(key).and_then(Value::as_array)?;
                Some((key, list.iter().map(encoded_count).collect()))
            })
            .collect();
        let mut total = encoded_count(&payload);
        while total > max_bytes {
            // The longest list; the first in `order` on a tie.
            let mut choice: Option<&mut Vec<usize>> = None;
            let mut length = 0usize;
            for (_, sizes) in &mut lists {
                if sizes.len() > length {
                    length = sizes.len();
                    choice = Some(sizes);
                }
            }
            let Some(sizes) = choice else { break };
            let size = sizes.pop().unwrap_or(0);
            // The item, and the comma before it when it was not alone.
            total = total.saturating_sub(size + usize::from(!sizes.is_empty()));
        }
        for (key, sizes) in lists {
            if let Some(list) = payload.get_mut(key).and_then(Value::as_array_mut) {
                list.truncate(sizes.len());
            }
        }
        payload
    }
}

fn encoded_count(payload: &Value) -> usize {
    let mut copy = payload.clone();
    sort_value(&mut copy);
    serde_json::to_string(&copy)
        .map(|text| text.len())
        .unwrap_or(usize::MAX)
}

fn nulling(value: Option<&Value>, key: &str) -> Value {
    let Some(list) = value.and_then(Value::as_array) else {
        return Value::Array(Vec::new());
    };
    Value::Array(
        list.iter()
            .map(|item| {
                let Some(row) = item.as_object() else {
                    return item.clone();
                };
                let mut row = row.clone();
                row.insert(key.to_string(), Value::Null);
                Value::Object(row)
            })
            .collect(),
    )
}
