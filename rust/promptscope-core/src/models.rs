use chrono::{DateTime, Utc};
use serde_json::{json, Map, Value};

/// A source of local sessions. Array order is the order the text output and
/// `scan.bySource` use. New sources append; ids never change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AgentSource {
    Grok,
    KiroIde,
    KiroCli,
    Omp,
    Pi,
    Devin,
    Dsh,
    ClaudeCode,
    Codex,
    Cursor,
    QoderIde,
    QoderCli,
}

impl AgentSource {
    pub const ALL: [AgentSource; 12] = [
        AgentSource::Grok,
        AgentSource::KiroIde,
        AgentSource::KiroCli,
        AgentSource::Omp,
        AgentSource::Pi,
        AgentSource::Devin,
        AgentSource::Dsh,
        AgentSource::ClaudeCode,
        AgentSource::Codex,
        AgentSource::Cursor,
        AgentSource::QoderIde,
        AgentSource::QoderCli,
    ];

    pub fn raw(self) -> &'static str {
        match self {
            AgentSource::Grok => "grok",
            AgentSource::KiroIde => "kiro-ide",
            AgentSource::KiroCli => "kiro-cli",
            AgentSource::Omp => "omp",
            AgentSource::Pi => "pi",
            AgentSource::Devin => "devin",
            AgentSource::Dsh => "dsh",
            AgentSource::ClaudeCode => "claude-code",
            AgentSource::Codex => "codex",
            AgentSource::Cursor => "cursor",
            AgentSource::QoderIde => "qoder-ide",
            AgentSource::QoderCli => "qoder-cli",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            AgentSource::Grok => "Grok",
            AgentSource::KiroIde => "Kiro",
            AgentSource::KiroCli => "Kiro CLI",
            AgentSource::Omp => "OMP",
            AgentSource::Pi => "Pi",
            AgentSource::Devin => "Devin",
            AgentSource::Dsh => "DSH",
            AgentSource::ClaudeCode => "Claude Code",
            AgentSource::Codex => "Codex",
            AgentSource::Cursor => "Cursor",
            AgentSource::QoderIde => "Qoder IDE",
            AgentSource::QoderCli => "Qoder CLI",
        }
    }

    pub fn parse(text: &str) -> Option<AgentSource> {
        AgentSource::ALL
            .into_iter()
            .find(|source| source.raw() == text)
    }

    /// What the provider's logs can answer. The shared API publishes this so an
    /// agent can tell an absent value from an unsupported one.
    pub fn capabilities(self) -> ProviderCapabilities {
        match self {
            AgentSource::Grok => ProviderCapabilities {
                system_prompt: true,
                standing_prompt: true,
                prompt_tokens: false,
                context_window: false,
                skills: true,
                mcp: true,
                tool_definitions: true,
                trajectory: true,
                trajectory_clock: true,
                subagents: true,
                steering: false,
            },
            AgentSource::KiroIde => ProviderCapabilities {
                system_prompt: false,
                standing_prompt: true,
                prompt_tokens: false,
                context_window: false,
                skills: true,
                mcp: false,
                tool_definitions: false,
                trajectory: true,
                trajectory_clock: true,
                subagents: true,
                steering: true,
            },
            AgentSource::KiroCli => ProviderCapabilities {
                system_prompt: false,
                standing_prompt: false,
                prompt_tokens: false,
                context_window: true,
                skills: true,
                mcp: false,
                tool_definitions: false,
                trajectory: true,
                trajectory_clock: true,
                subagents: true,
                steering: false,
            },
            AgentSource::Omp => ProviderCapabilities {
                system_prompt: false,
                standing_prompt: false,
                prompt_tokens: true,
                context_window: true,
                skills: false,
                mcp: false,
                tool_definitions: false,
                trajectory: true,
                trajectory_clock: true,
                subagents: true,
                steering: false,
            },
            AgentSource::Pi => ProviderCapabilities {
                system_prompt: true,
                standing_prompt: true,
                prompt_tokens: true,
                context_window: true,
                skills: true,
                mcp: true,
                tool_definitions: true,
                trajectory: true,
                trajectory_clock: true,
                subagents: true,
                steering: true,
            },
            AgentSource::Devin => ProviderCapabilities {
                system_prompt: true,
                standing_prompt: true,
                prompt_tokens: true,
                context_window: false,
                skills: true,
                mcp: true,
                tool_definitions: true,
                trajectory: true,
                trajectory_clock: true,
                subagents: true,
                steering: false,
            },
            AgentSource::Dsh => ProviderCapabilities {
                system_prompt: true,
                standing_prompt: true,
                prompt_tokens: true,
                context_window: true,
                skills: true,
                mcp: true,
                tool_definitions: true,
                trajectory: true,
                trajectory_clock: true,
                subagents: true,
                steering: false,
            },
            AgentSource::ClaudeCode => ProviderCapabilities {
                system_prompt: false,
                standing_prompt: true,
                prompt_tokens: true,
                context_window: false,
                skills: true,
                mcp: true,
                tool_definitions: false,
                trajectory: true,
                trajectory_clock: true,
                subagents: true,
                steering: false,
            },
            AgentSource::Codex => ProviderCapabilities {
                system_prompt: true,
                standing_prompt: true,
                prompt_tokens: true,
                context_window: true,
                skills: true,
                mcp: true,
                tool_definitions: false,
                trajectory: true,
                trajectory_clock: true,
                subagents: true,
                steering: false,
            },
            AgentSource::Cursor => ProviderCapabilities {
                system_prompt: false,
                standing_prompt: false,
                prompt_tokens: false,
                context_window: false,
                skills: true,
                mcp: true,
                tool_definitions: false,
                trajectory: true,
                trajectory_clock: false,
                subagents: false,
                steering: false,
            },
            AgentSource::QoderIde => ProviderCapabilities {
                system_prompt: true,
                standing_prompt: true,
                prompt_tokens: false,
                context_window: true,
                skills: true,
                mcp: true,
                tool_definitions: true,
                trajectory: true,
                trajectory_clock: true,
                subagents: true,
                steering: false,
            },
            AgentSource::QoderCli => ProviderCapabilities {
                system_prompt: false,
                standing_prompt: false,
                prompt_tokens: false,
                context_window: true,
                skills: true,
                mcp: true,
                tool_definitions: false,
                trajectory: true,
                trajectory_clock: true,
                subagents: true,
                steering: false,
            },
        }
    }

    pub fn storage(self) -> &'static str {
        match self {
            AgentSource::Grok => "~/.grok/sessions/<group>/<session>",
            AgentSource::KiroIde => "~/.kiro/sessions/<workspace>/sess_*",
            AgentSource::KiroCli => "~/.kiro/sessions/cli/<session>.json + .jsonl",
            AgentSource::Omp => "~/.omp/agent/sessions/<group>/*.jsonl",
            AgentSource::Pi => "~/.pi/agent/sessions/<group>/*.jsonl",
            AgentSource::Devin => "~/.local/share/devin/cli/transcripts/*.json",
            AgentSource::Dsh => "~/.dsh/sessions/<project>/<session>/session.v4.jsonl[.zstd]",
            AgentSource::ClaudeCode => "~/.claude/projects/<project>/<session>.jsonl",
            AgentSource::Codex => "~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl[.zst]",
            AgentSource::Cursor => "~/.cursor/projects/<project>/agent-transcripts/<id>/<id>.jsonl",
            AgentSource::QoderIde => {
                "~/Library/Application Support/com.qoder.app.stable/main.sqlite (or Qoder/SharedClientCache/cache/db/local.db)"
            }
            AgentSource::QoderCli => "~/.qoder/projects/<project>/<session>.jsonl",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProviderCapabilities {
    pub system_prompt: bool,
    pub standing_prompt: bool,
    pub prompt_tokens: bool,
    pub context_window: bool,
    pub skills: bool,
    pub mcp: bool,
    pub tool_definitions: bool,
    pub trajectory: bool,
    pub trajectory_clock: bool,
    pub subagents: bool,
    pub steering: bool,
}

impl ProviderCapabilities {
    pub fn to_value(self) -> Value {
        json!({
            "systemPrompt": self.system_prompt,
            "standingPrompt": self.standing_prompt,
            "promptTokens": self.prompt_tokens,
            "contextWindow": self.context_window,
            "skills": self.skills,
            "mcp": self.mcp,
            "toolDefinitions": self.tool_definitions,
            "trajectory": self.trajectory,
            "trajectoryClock": self.trajectory_clock,
            "subagents": self.subagents,
            "steering": self.steering,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SliceKind {
    System,
    Skills,
    Mcp,
    Rules,
    ToolDefs,
    User,
    Assistant,
    ToolResult,
    Reasoning,
    Steering,
    Other,
}

impl SliceKind {
    pub const ALL: [SliceKind; 11] = [
        SliceKind::System,
        SliceKind::Skills,
        SliceKind::Mcp,
        SliceKind::Rules,
        SliceKind::ToolDefs,
        SliceKind::User,
        SliceKind::Assistant,
        SliceKind::ToolResult,
        SliceKind::Reasoning,
        SliceKind::Steering,
        SliceKind::Other,
    ];

    pub fn raw(self) -> &'static str {
        match self {
            SliceKind::System => "system",
            SliceKind::Skills => "skills",
            SliceKind::Mcp => "mcp",
            SliceKind::Rules => "rules",
            SliceKind::ToolDefs => "toolDefs",
            SliceKind::User => "user",
            SliceKind::Assistant => "assistant",
            SliceKind::ToolResult => "toolResult",
            SliceKind::Reasoning => "reasoning",
            SliceKind::Steering => "steering",
            SliceKind::Other => "other",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SliceKind::System => "System prompt",
            SliceKind::Skills => "Skill",
            SliceKind::Mcp => "MCP",
            SliceKind::Rules => "Rules & user info",
            SliceKind::ToolDefs => "Tool definitions",
            SliceKind::User => "User",
            SliceKind::Assistant => "Assistant",
            SliceKind::ToolResult => "Tool results",
            SliceKind::Reasoning => "Saved reasoning",
            SliceKind::Steering => "Steering",
            SliceKind::Other => "Other",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slice {
    pub kind: SliceKind,
    pub bytes: i64,
}

impl Slice {
    pub fn new(kind: SliceKind, bytes: i64) -> Self {
        Slice { kind, bytes }
    }

    pub fn to_value(&self) -> Value {
        json!({ "kind": self.kind.raw(), "bytes": self.bytes })
    }

    pub fn pack(map: &std::collections::HashMap<SliceKind, i64>) -> Vec<Slice> {
        SliceKind::ALL
            .into_iter()
            .filter_map(|kind| {
                let bytes = *map.get(&kind)?;
                (bytes > 0).then(|| Slice::new(kind, bytes))
            })
            .collect()
    }

    pub fn non_empty(slices: Vec<Slice>) -> Vec<Slice> {
        slices.into_iter().filter(|slice| slice.bytes > 0).collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedBytes {
    pub name: String,
    pub bytes: i64,
    pub detail: String,
}

impl NamedBytes {
    pub fn new(name: impl Into<String>, bytes: i64) -> Self {
        NamedBytes {
            name: name.into(),
            bytes,
            detail: String::new(),
        }
    }

    pub fn with_detail(name: impl Into<String>, bytes: i64, detail: impl Into<String>) -> Self {
        NamedBytes {
            name: name.into(),
            bytes,
            detail: detail.into(),
        }
    }

    pub fn to_value(&self) -> Value {
        json!({ "name": self.name, "bytes": self.bytes, "detail": self.detail })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionRef {
    pub id: String,
    pub source: AgentSource,
    pub session_id: String,
    pub title: String,
    pub cwd: String,
    pub model: Option<String>,
    pub agent: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
    /// Session directory, or the CLI sidecar JSON file.
    pub locator: String,
    pub transcript_bytes: i64,
    pub is_subagent: bool,
    pub is_temporary: bool,
    pub context_percent: Option<f64>,
    pub fingerprint: String,
}

impl SessionRef {
    pub fn is_noise(&self) -> bool {
        self.is_subagent || self.is_temporary
    }

    pub fn folder(&self) -> std::path::PathBuf {
        let path = std::path::PathBuf::from(&self.locator);
        match path.extension().and_then(|ext| ext.to_str()) {
            Some("json") | Some("jsonl") => path
                .parent()
                .map(std::path::Path::to_path_buf)
                .unwrap_or(path),
            _ => path,
        }
    }

    pub fn to_value(&self) -> Value {
        json!({
            "agent": self.agent.clone().map(Value::String).unwrap_or(Value::Null),
            "contextPercent": self.context_percent.map(Value::from).unwrap_or(Value::Null),
            "createdAt": self.created_at.map(|date| Value::String(crate::text::utc_string(date))).unwrap_or(Value::Null),
            "cwd": self.cwd,
            "id": self.id,
            "isSubagent": self.is_subagent,
            "isTemporary": self.is_temporary,
            "locator": self.locator,
            "model": self.model.clone().map(Value::String).unwrap_or(Value::Null),
            "source": self.source.raw(),
            "title": self.title,
            "transcriptBytes": self.transcript_bytes,
            "updatedAt": self.updated_at.map(|date| Value::String(crate::text::utc_string(date))).unwrap_or(Value::Null),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillMeasure {
    pub name: String,
    pub catalog_bytes: i64,
    pub summary: String,
    pub path: Option<String>,
    pub origin: String,
    pub disk_bytes: Option<i64>,
    pub read_count: i64,
}

impl SkillMeasure {
    pub fn new(name: impl Into<String>, catalog_bytes: i64) -> Self {
        SkillMeasure {
            name: name.into(),
            catalog_bytes,
            summary: String::new(),
            path: None,
            origin: "unknown".into(),
            disk_bytes: None,
            read_count: 0,
        }
    }

    pub fn to_value(&self) -> Value {
        let mut map = Map::new();
        map.insert("name".into(), Value::String(self.name.clone()));
        map.insert("catalogBytes".into(), Value::from(self.catalog_bytes));
        map.insert("summary".into(), Value::String(self.summary.clone()));
        if let Some(path) = &self.path {
            map.insert("path".into(), Value::String(path.clone()));
        }
        map.insert("origin".into(), Value::String(self.origin.clone()));
        if let Some(bytes) = self.disk_bytes {
            map.insert("diskBytes".into(), Value::from(bytes));
        }
        map.insert("readCount".into(), Value::from(self.read_count));
        Value::Object(map)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpMeasure {
    pub name: String,
    pub catalog_bytes: i64,
    pub tool_count: Option<i64>,
    pub status: String,
    pub tools: Vec<String>,
    pub blurb: String,
}

impl McpMeasure {
    pub fn new(name: impl Into<String>, catalog_bytes: i64) -> Self {
        McpMeasure {
            name: name.into(),
            catalog_bytes,
            tool_count: None,
            status: "unknown".into(),
            tools: Vec::new(),
            blurb: String::new(),
        }
    }

    pub fn to_value(&self) -> Value {
        let mut map = Map::new();
        map.insert("name".into(), Value::String(self.name.clone()));
        map.insert("catalogBytes".into(), Value::from(self.catalog_bytes));
        if let Some(count) = self.tool_count {
            map.insert("toolCount".into(), Value::from(count));
        }
        map.insert("status".into(), Value::String(self.status.clone()));
        map.insert(
            "tools".into(),
            Value::Array(self.tools.iter().cloned().map(Value::String).collect()),
        );
        map.insert("blurb".into(), Value::String(self.blurb.clone()));
        Value::Object(map)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolMeasure {
    pub name: String,
    pub definition_bytes: i64,
    pub calls: i64,
    pub result_bytes: i64,
}

impl ToolMeasure {
    pub fn new(name: impl Into<String>) -> Self {
        ToolMeasure {
            name: name.into(),
            definition_bytes: 0,
            calls: 0,
            result_bytes: 0,
        }
    }

    pub fn to_value(&self) -> Value {
        json!({
            "name": self.name,
            "definitionBytes": self.definition_bytes,
            "calls": self.calls,
            "resultBytes": self.result_bytes,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SectionMeasure {
    pub name: String,
    pub bytes: i64,
    pub preview: String,
}

impl SectionMeasure {
    pub fn new(name: impl Into<String>, bytes: i64, preview: impl Into<String>) -> Self {
        SectionMeasure {
            name: name.into(),
            bytes,
            preview: preview.into(),
        }
    }

    pub fn to_value(&self) -> Value {
        json!({ "name": self.name, "bytes": self.bytes, "preview": self.preview })
    }
}

/// One event on the session timeline. `kind` is one of `user`, `reasoning`,
/// `assistant`, `tool`, `compaction`, `subagent`, `approval`, `retry`, `error`,
/// `notice`. Every analyzer fills what its log records and leaves the rest nil.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrajectoryEntry {
    pub index: usize,
    /// Wall clock in milliseconds when the log has one.
    pub at: Option<i64>,
    pub turn: i64,
    pub kind: String,
    pub label: String,
    pub bytes: i64,
    /// Duration in milliseconds, when the log records one.
    pub duration_ms: Option<i64>,
    /// A tool call, request, or turn that ended in an error.
    pub failed: bool,
    /// Prompt tokens the provider recorded for the request this event belongs to.
    pub tokens: Option<i64>,
}

impl TrajectoryEntry {
    pub fn new(
        index: usize,
        at: Option<i64>,
        turn: i64,
        kind: impl Into<String>,
        label: impl Into<String>,
    ) -> Self {
        TrajectoryEntry {
            index,
            at,
            turn,
            kind: kind.into(),
            label: label.into(),
            bytes: 0,
            duration_ms: None,
            failed: false,
            tokens: None,
        }
    }

    pub fn to_value(&self) -> Value {
        let mut map = Map::new();
        map.insert("at".into(), self.at.map(Value::from).unwrap_or(Value::Null));
        map.insert("turn".into(), Value::from(self.turn));
        map.insert("kind".into(), Value::String(self.kind.clone()));
        map.insert("label".into(), Value::String(self.label.clone()));
        map.insert("bytes".into(), Value::from(self.bytes));
        map.insert(
            "durationMs".into(),
            self.duration_ms.map(Value::from).unwrap_or(Value::Null),
        );
        map.insert("failed".into(), Value::Bool(self.failed));
        map.insert(
            "tokens".into(),
            self.tokens.map(Value::from).unwrap_or(Value::Null),
        );
        Value::Object(map)
    }
}

/// Appends an event and returns its index, so a later result can close it.
pub fn add_entry(
    entries: &mut Vec<TrajectoryEntry>,
    at: Option<i64>,
    turn: i64,
    kind: impl Into<String>,
    label: impl Into<String>,
) -> usize {
    let index = entries.len();
    entries.push(TrajectoryEntry::new(index, at, turn, kind, label));
    index
}

/// Closes a tool, approval, or subagent entry: adds the output size, derives the
/// duration from the two clocks, and marks a failure. A zero span is no
/// measurement.
pub fn close_entry(
    entries: &mut [TrajectoryEntry],
    index: Option<usize>,
    at: Option<i64>,
    bytes: i64,
    failed: bool,
) {
    let Some(index) = index else { return };
    let Some(entry) = entries.get_mut(index) else {
        return;
    };
    entry.bytes += bytes;
    if let (Some(start), Some(end)) = (entry.at, at) {
        if end > start {
            entry.duration_ms = Some(entry.duration_ms.unwrap_or(0).max(end - start));
        }
    }
    if failed {
        entry.failed = true;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnMeasure {
    pub index: i64,
    pub preview: String,
    pub user_bytes: i64,
    pub reply_bytes: i64,
}

impl TurnMeasure {
    pub fn to_value(&self) -> Value {
        json!({
            "index": self.index,
            "preview": self.preview,
            "userBytes": self.user_bytes,
            "replyBytes": self.reply_bytes,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeavyResult {
    pub rank: i64,
    pub tool: String,
    pub bytes: i64,
}

impl HeavyResult {
    pub fn to_value(&self) -> Value {
        json!({ "rank": self.rank, "tool": self.tool, "bytes": self.bytes })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionDigest {
    pub id: String,
    pub fingerprint: String,
    pub standing: Vec<Slice>,
    pub transcript_bytes: i64,
    pub skills: Vec<NamedBytes>,
    pub mcp: Vec<NamedBytes>,
    pub context_percent: Option<f64>,
    pub context_window: Option<i64>,
    pub prompt_tokens: Option<i64>,
}

impl SessionDigest {
    pub fn standing_bytes(&self) -> i64 {
        self.standing.iter().map(|slice| slice.bytes).sum()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionReport {
    pub reference: SessionRef,
    pub standing: Vec<Slice>,
    pub transcript: Vec<Slice>,
    pub sections: Vec<SectionMeasure>,
    pub skills: Vec<SkillMeasure>,
    pub mcp: Vec<McpMeasure>,
    pub tools: Vec<ToolMeasure>,
    pub turns: Vec<TurnMeasure>,
    pub trajectory: Vec<TrajectoryEntry>,
    pub heavy: Vec<HeavyResult>,
    pub steering: Vec<NamedBytes>,
    pub context_percent: Option<f64>,
    pub context_window: Option<i64>,
    pub prompt_tokens: Option<i64>,
    pub notes: Vec<String>,
    pub truncated: bool,
}

impl SessionReport {
    pub fn empty(reference: SessionRef, note: impl Into<String>) -> Self {
        SessionReport {
            reference,
            standing: Vec::new(),
            transcript: Vec::new(),
            sections: Vec::new(),
            skills: Vec::new(),
            mcp: Vec::new(),
            tools: Vec::new(),
            turns: Vec::new(),
            trajectory: Vec::new(),
            heavy: Vec::new(),
            steering: Vec::new(),
            context_percent: None,
            context_window: None,
            prompt_tokens: None,
            notes: vec![note.into()],
            truncated: true,
        }
    }

    pub fn standing_bytes(&self) -> i64 {
        self.standing.iter().map(|slice| slice.bytes).sum()
    }

    pub fn transcript_composition_bytes(&self) -> i64 {
        self.transcript.iter().map(|slice| slice.bytes).sum()
    }

    pub fn digest(&self) -> SessionDigest {
        SessionDigest {
            id: self.reference.id.clone(),
            fingerprint: self.reference.fingerprint.clone(),
            standing: self
                .standing
                .iter()
                .filter(|slice| slice.bytes > 0)
                .cloned()
                .collect(),
            transcript_bytes: self.reference.transcript_bytes,
            skills: self
                .skills
                .iter()
                .map(|skill| {
                    NamedBytes::with_detail(&skill.name, skill.catalog_bytes, &skill.origin)
                })
                .collect(),
            mcp: self
                .mcp
                .iter()
                .map(|server| {
                    NamedBytes::with_detail(&server.name, server.catalog_bytes, &server.status)
                })
                .collect(),
            context_percent: self.context_percent.or(self.reference.context_percent),
            context_window: self.context_window,
            prompt_tokens: self.prompt_tokens,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LibraryScan {
    pub sessions: Vec<SessionRef>,
    pub skipped_empty_cli: i64,
    pub notes: Vec<String>,
}

pub struct ByteFormat;

impl ByteFormat {
    pub fn bytes(n: i64) -> String {
        if n < 1024 {
            format!("{n} B")
        } else if n < 1024 * 1024 {
            format!("{:.1} KB", n as f64 / 1024.0)
        } else {
            format!("{:.1} MB", n as f64 / 1024.0 / 1024.0)
        }
    }

    /// Rough stand-in. Providers do not store a tokenizer count in these files.
    pub fn tokens(bytes: i64) -> String {
        let tokens = bytes / 4;
        if tokens < 1000 {
            format!("~{tokens}")
        } else if tokens < 1_000_000 {
            format!("~{:.1}k", tokens as f64 / 1000.0)
        } else {
            format!("~{:.2}M", tokens as f64 / 1_000_000.0)
        }
    }

    pub fn exact_tokens(count: i64) -> String {
        if count < 1000 {
            format!("{count}")
        } else if count < 1_000_000 {
            format!("{:.1}k", count as f64 / 1000.0)
        } else {
            format!("{:.2}M", count as f64 / 1_000_000.0)
        }
    }

    pub fn percent(part: i64, whole: i64) -> String {
        if whole <= 0 {
            return "0%".into();
        }
        format!("{:.0}%", 100.0 * part as f64 / whole as f64)
    }
}

pub struct ReportText;

impl ReportText {
    pub fn plain(report: &SessionReport) -> String {
        let mut lines: Vec<String> = Vec::new();
        let reference = &report.reference;
        lines.push(reference.title.clone());
        lines.push(format!(
            "{}  {}",
            reference.source.label(),
            reference.session_id
        ));
        if !reference.cwd.is_empty() {
            lines.push(reference.cwd.clone());
        }
        let mut meta: Vec<String> = Vec::new();
        if let Some(model) = &reference.model {
            meta.push(model.clone());
        }
        if let Some(agent) = &reference.agent {
            meta.push(agent.clone());
        }
        if !meta.is_empty() {
            lines.push(meta.join("  "));
        }
        lines.push(String::new());
        lines.push(format!(
            "Standing prompt  {} estimated tokens (byte/4)",
            ByteFormat::tokens(report.standing_bytes())
        ));
        for slice in report.standing.iter().filter(|slice| slice.bytes > 0) {
            lines.push(format!(
                "  {}  {}  {}",
                slice.kind.label(),
                ByteFormat::tokens(slice.bytes),
                ByteFormat::percent(slice.bytes, report.standing_bytes())
            ));
        }
        if !report.sections.is_empty() {
            lines.push(String::new());
            lines.push("System prompt".into());
            for section in &report.sections {
                lines.push(format!(
                    "  {}  {}",
                    section.name,
                    ByteFormat::tokens(section.bytes)
                ));
            }
        }
        if !report.skills.is_empty() {
            lines.push(String::new());
            lines.push("Skill trong prompt".into());
            for skill in &report.skills {
                let disk = skill
                    .disk_bytes
                    .map(|bytes| format!("disk {}", ByteFormat::tokens(bytes)))
                    .unwrap_or_else(|| "file not found".into());
                lines.push(format!(
                    "  {}  catalog {}  {}  reads {}  {}",
                    skill.name,
                    ByteFormat::tokens(skill.catalog_bytes),
                    disk,
                    skill.read_count,
                    skill.origin
                ));
            }
        }
        if !report.mcp.is_empty() {
            lines.push(String::new());
            lines.push("MCP trong prompt".into());
            for server in &report.mcp {
                let tools = server
                    .tool_count
                    .map(|count| format!("{count} tools"))
                    .unwrap_or_else(|| "tools ?".into());
                lines.push(format!(
                    "  {}  {}  {}  {}",
                    server.name,
                    ByteFormat::tokens(server.catalog_bytes),
                    server.status,
                    tools
                ));
            }
        }
        if !report.tools.is_empty() {
            lines.push(String::new());
            lines.push("Tool".into());
            for tool in report.tools.iter().take(20) {
                lines.push(format!(
                    "  {}  def {}  calls {}  results {}",
                    tool.name,
                    ByteFormat::tokens(tool.definition_bytes),
                    tool.calls,
                    ByteFormat::tokens(tool.result_bytes)
                ));
            }
        }
        if !report.trajectory.is_empty() {
            let failed = report
                .trajectory
                .iter()
                .filter(|entry| entry.failed)
                .count();
            let timed = report.trajectory.iter().any(|entry| entry.at.is_some());
            lines.push(String::new());
            lines.push(format!(
                "Trajectory  {} events  {} failed  {}  (report … --json lists them)",
                report.trajectory.len(),
                failed,
                if timed { "timed" } else { "no clock" }
            ));
        }
        if !report.steering.is_empty() {
            lines.push(String::new());
            lines.push("Steering".into());
            for doc in &report.steering {
                lines.push(format!("  {}  {}", ByteFormat::tokens(doc.bytes), doc.name));
            }
        }
        if let Some(pct) = report.context_percent {
            let window = report
                .context_window
                .map(|value| format!(" / {value} token"))
                .unwrap_or_default();
            lines.push(String::new());
            lines.push(format!("Recorded context: {pct:.1}%{window}"));
        }
        if let Some(tokens) = report.prompt_tokens {
            lines.push(format!("Recorded input tokens: {tokens}"));
        }
        if !report.notes.is_empty() {
            lines.push(String::new());
            lines.extend(report.notes.iter().cloned());
        }
        lines.join("\n")
    }
}
