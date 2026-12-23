//! Headless GN-103 baseline: the work `render()` repeats over a large library.
//!
//! Builds 85,000 synthetic sessions and their digest cache, then times the
//! filter, sidebar, chip, and prompt-tax passes with `Instant`. No window or
//! GPU, so it runs on a display-less box:
//!
//! `cargo test -p promptscope-gpui --release -- --ignored perf_bench_85k --nocapture`

use std::collections::HashMap;
use std::time::Instant;

use crate::scan::{Digest, Named, Session, Slice, prepare_search_keys};
use crate::{
    AGENTS, Derived, Digests, agent_counts, filter_sessions, keeps_session, shown_bytes,
    source_counts_of, standing_tax_of, tax_of, workspace_rows_of,
};

const SESSIONS: usize = 85_000;
const WORKSPACES: usize = 400;
const RUNS: usize = 7;

/// One entry per `AGENTS` id, summing to 100.
const WEIGHTS: &[u32] = &[8, 4, 6, 5, 4, 3, 6, 28, 19, 14, 2, 1];

const WORDS: &[&str] = &[
    "fix",
    "sidebar",
    "gpu",
    "render",
    "session",
    "workspace",
    "search",
    "cache",
    "prompt",
    "scope",
    "replay",
    "lane",
    "toast",
    "settings",
    "panel",
    "list",
    "row",
    "scroll",
    "graph",
    "benchmark",
    "perf",
    "filter",
    "agent",
    "model",
    "tool",
    "error",
    "update",
    "install",
    "conversation",
    "transcript",
    "breakdown",
    "tokens",
    "cost",
    "sync",
    "drive",
    "window",
    "layout",
    "theme",
    "icon",
    "menu",
    "button",
    "input",
    "keyboard",
    "shortcut",
    "query",
    "database",
    "migration",
    "api",
    "client",
    "server",
    "test",
    "release",
    "build",
];

const ORGS: &[&str] = &[
    "ngosangns",
    "acme-labs",
    "northwind",
    "purple-fox",
    "lumen",
    "orbit",
    "riverstone",
    "cyan",
    "atlas-works",
    "tinybird",
    "mosaic",
    "juniper",
    "redwood",
    "meridian",
    "vertex",
    "harbor",
    "kestrel",
    "pixel-forge",
    "summit",
    "basalt",
];

const REPOS: &[&str] = &[
    "ng-flow",
    "hearth",
    "synca",
    "promptscope",
    "gn-drive",
    "gb-gpui",
    "ns-gpui",
    "tabs",
    "date-pickers",
    "sidebar",
    "api-gateway",
    "billing",
    "analytics",
    "auth-service",
    "design-system",
    "docs-site",
    "cli-tools",
    "infra",
    "mobile-app",
    "web-client",
];

const SKILLS: &[&str] = &[
    "codebase-map",
    "gitbutler",
    "threejs",
    "rust-gpui",
    "cloudflare",
    "data-viz",
    "security-review",
    "release-notes",
    "pdf-tools",
    "web-search",
];

const MCPS: &[&str] = &[
    "filesystem",
    "github",
    "playwright",
    "postgres",
    "linear",
    "sentry",
];

const SLICES: &[&str] = &["system", "skills", "mcp", "rules", "toolDefs", "user"];

/// A small deterministic generator, so every run builds the same library.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next() >> 33) as usize % bound.max(1)
    }
}

fn uuid(rng: &mut Rng) -> String {
    format!(
        "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
        rng.next() as u32,
        rng.next() as u16,
        rng.next() as u16,
        rng.next() as u16,
        rng.next() & 0x0000_ffff_ffff_ffff
    )
}

fn weighted_source(rng: &mut Rng) -> &'static str {
    let mut roll = rng.below(100);
    for ((id, _), weight) in AGENTS.iter().zip(WEIGHTS) {
        let weight = *weight as usize;
        if roll < weight {
            return id;
        }
        roll -= weight;
    }
    AGENTS[0].0
}

fn models(source: &str) -> &'static [&'static str] {
    match source {
        "grok" => &["grok-4", "grok-3"],
        "kiro-ide" | "kiro-cli" => &["kiro/gpt-5-6-luna", "kiro/claude-sonnet-4-5"],
        "omp" | "pi" => &["gpt-5.1-codex", "claude-sonnet-4-5"],
        "devin" => &["devin-2", "gpt-5"],
        "dsh" => &["claude-opus-4-1", "gpt-5.1"],
        "claude-code" => &[
            "claude-sonnet-4-5-20250929",
            "claude-opus-4-1",
            "claude-haiku-4-5",
        ],
        "codex" => &["gpt-5.1-codex", "gpt-5-codex-mini", "o4-mini"],
        "cursor" => &[],
        "qoder-cli" | "qoder-ide" => &["claude-sonnet-4-5", "gpt-5.1"],
        _ => &[],
    }
}

fn title(rng: &mut Rng) -> String {
    match rng.below(100) {
        0..=1 => "Untitled".into(),
        2..=3 => uuid(rng),
        4..=5 => format!("session-{}", uuid(rng)),
        _ => {
            let count = 4 + rng.below(7);
            let mut out = String::new();
            for word in 0..count {
                if word > 0 {
                    out.push(' ');
                }
                let pick = WORDS[rng.below(WORDS.len())];
                if word == 0 {
                    let mut chars = pick.chars();
                    if let Some(first) = chars.next() {
                        out.extend(first.to_uppercase());
                        out.push_str(chars.as_str());
                    }
                } else {
                    out.push_str(pick);
                }
            }
            out
        }
    }
}

fn digest(rng: &mut Rng) -> Digest {
    let skill_count = 1 + rng.below(5);
    let mut skills = Vec::with_capacity(skill_count);
    for _ in 0..skill_count {
        skills.push(Named {
            name: SKILLS[rng.below(SKILLS.len())].to_string(),
            bytes: if rng.below(100) < 8 {
                0
            } else {
                400 + rng.below(9_000) as i64
            },
            detail: String::new(),
        });
    }
    let mcp_count = 1 + rng.below(3);
    let mut mcp = Vec::with_capacity(mcp_count);
    for _ in 0..mcp_count {
        mcp.push(Named {
            name: MCPS[rng.below(MCPS.len())].to_string(),
            bytes: 1_000 + rng.below(40_000) as i64,
            detail: String::new(),
        });
    }
    let standing_count = 4 + rng.below(3);
    let mut standing = Vec::with_capacity(standing_count);
    for at in 0..standing_count {
        standing.push(Slice {
            kind: SLICES[(at + rng.below(SLICES.len())) % SLICES.len()].to_string(),
            bytes: 800 + rng.below(90_000) as i64,
        });
    }
    Digest {
        skills,
        mcp,
        standing,
        context_percent: (rng.below(100) < 30).then(|| rng.below(95) as f64 + 0.5),
    }
}

fn workspace_paths() -> Vec<String> {
    let mut out = Vec::with_capacity(WORKSPACES);
    for org in ORGS {
        for repo in REPOS {
            out.push(format!("/home/dev/Github/{org}/{repo}"));
        }
    }
    out
}

/// A deterministic generator, so every run builds the same library. Sized by
/// the caller: the bench asks for all `SESSIONS`, the equivalence tests ask
/// for a small prefix of the same stream.
pub(crate) fn synthetic_library(count: usize) -> (Vec<Session>, HashMap<String, Digest>) {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let workspaces = workspace_paths();
    let now = 1_792_886_400.0_f64;
    let mut sessions = Vec::with_capacity(count);
    let mut digests = HashMap::with_capacity(count * 7 / 10);

    for _ in 0..count {
        let source = weighted_source(&mut rng);
        let session_id = format!("{source}:{}", uuid(&mut rng));
        let model = {
            let choices = models(source);
            if choices.is_empty() {
                String::new()
            } else {
                choices[rng.below(choices.len())].to_string()
            }
        };
        let agent = match source {
            "grok" => "grok".to_string(),
            "dsh" if rng.below(2) == 0 => "careful".to_string(),
            "dsh" => "default".to_string(),
            "devin" => "devin".to_string(),
            _ => String::new(),
        };
        let cwd = if source == "devin" {
            // The scanner records no workspace for Devin transcripts.
            String::new()
        } else {
            workspaces[rng.below(workspaces.len())].clone()
        };
        let bytes = if rng.below(100) < 2 {
            20_000_000 + rng.below(30_000_000) as u64
        } else {
            12_000 + rng.below(2_500_000) as u64
        };
        let age_minutes = rng.below(240 * 24 * 60) as f64;
        let updated = now - age_minutes * 60.0;
        let session = Session {
            id: session_id.clone(),
            source: source.to_string(),
            title: title(&mut rng),
            cwd,
            model,
            agent,
            locator: format!("/home/dev/.{source}/sessions/{}.jsonl", uuid(&mut rng)),
            updated,
            bytes,
            noise: rng.below(100) < 6,
            fingerprint: format!("{bytes}|{updated}"),
            search_key: String::new(),
        };
        if rng.below(100) < 70 {
            digests.insert(session_id, digest(&mut rng));
        }
        sessions.push(session);
    }
    prepare_search_keys(&mut sessions);
    sessions.sort_by(|left, right| right.updated.total_cmp(&left.updated));
    (sessions, digests)
}

/// Warms up once, then prints the median of `RUNS` timed runs.
fn bench<T>(name: &str, mut run: impl FnMut() -> T) -> f64 {
    std::hint::black_box(run());
    let mut samples = Vec::with_capacity(RUNS);
    for _ in 0..RUNS {
        let started = Instant::now();
        let value = run();
        samples.push(started.elapsed().as_secs_f64() * 1000.0);
        std::hint::black_box(value);
    }
    samples.sort_by(f64::total_cmp);
    let median = samples[samples.len() / 2];
    println!("BENCH {name} median_ms={median:.3}");
    median
}

/// The work a cached frame does: read the aggregates the views consume.
fn read_cache(cache: &Derived) -> u64 {
    let mut total = cache.shown_bytes;
    total += cache
        .source_counts
        .values()
        .map(|count| *count as u64)
        .sum::<u64>();
    total += cache
        .agent_breakdown
        .iter()
        .map(|(_, n)| *n as u64)
        .sum::<u64>();
    total += cache
        .workspaces
        .iter()
        .map(|row| row.count as u64)
        .sum::<u64>();
    total += cache
        .standing
        .iter()
        .map(|(_, bytes)| *bytes as u64)
        .sum::<u64>();
    total += cache
        .skills
        .iter()
        .map(|(_, bytes)| *bytes as u64)
        .sum::<u64>();
    total += cache
        .mcp
        .iter()
        .map(|(_, bytes)| *bytes as u64)
        .sum::<u64>();
    total += cache
        .replay_window
        .as_ref()
        .map_or(0, |w| w.indexes.len() as u64);
    total
}

#[test]
#[ignore]
fn perf_bench_85k() {
    let (sessions, map) = synthetic_library(SESSIONS);
    let digests = Digests::new(map, &sessions);
    let shown = filter_sessions(&sessions, "", None, None, true, false, 0.0);
    let shown_gpu = filter_sessions(&sessions, "gpu", None, None, true, false, 0.0);
    eprintln!(
        "bench setup: {} sessions, {} digests, {} workspaces, {} shown, {} match gpu",
        sessions.len(),
        digests.len(),
        workspace_rows_of(&sessions, true).len(),
        shown.len(),
        shown_gpu.len(),
    );

    let refilter_empty = bench("refilter_empty", || {
        filter_sessions(&sessions, "", None, None, true, false, 0.0)
    });
    // A keystroke's filter pass: pre-lowercased session keys, newest first.
    let refilter_gpu = bench("refilter_gpu", || {
        filter_sessions(&sessions, "gpu", None, None, true, false, 0.0)
    });
    bench("search_needle_gpu", || {
        sessions
            .iter()
            .filter(|session| keeps_session(session, "gpu", None, None, true, None, 0.0))
            .count()
    });
    let rows = bench("workspace_rows", || workspace_rows_of(&sessions, true));
    let counts = bench("source_counts", || source_counts_of(&sessions, None, true));
    let standing = bench("standing_tax", || standing_tax_of(&digests, &shown));
    let skills = bench("tax_skills", || tax_of(&digests, &shown, true));
    let mcp = bench("tax_mcp", || tax_of(&digests, &shown, false));
    let agents = bench("agent_counts", || agent_counts(&sessions, true));
    bench("shown_bytes", || shown_bytes(&sessions, &shown));
    bench("replay_window", || {
        crate::replay::ReplayWindow::of(&sessions, &shown, "24h")
    });

    // A filter change or library load fills the whole cache once.
    let cache = Derived::compute(&sessions, &digests, &shown, None, true, false, "24h");
    let refresh = bench("refresh_cache", || {
        Derived::compute(&sessions, &digests, &shown, None, true, false, "24h")
    });
    // A repaint only reads what the views need.
    let per_frame_cached = bench("per_frame_cached", || read_cache(&cache));

    // The uncached frame, kept as the baseline's name for comparison. The
    // standing tax runs twice there (stat card, then the component breakdown).
    let per_frame_recompute =
        refilter_empty + counts + rows + standing * 2.0 + skills + mcp + agents;
    println!("BENCH per_frame_total_ms={per_frame_cached:.3}");
    println!("BENCH per_frame_recompute_ms={per_frame_recompute:.3}");

    eprintln!(
        "bench detail: gpu refilter {refilter_gpu:.3} ms, cache refresh {refresh:.3} ms, sessions {}",
        shown_gpu.len()
    );
}
