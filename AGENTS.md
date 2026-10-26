# Project agent memory

## Orientation

Promptscope measures how Grok, Kiro, OMP, Pi, Devin, DSH, Claude Code, Codex, and Cursor sessions spend their prompt.
The analyzer is an in-process Rust crate. `go/` is only the self-updater. There is no daemon.
The window is `promptscope-gpui` in the sibling repo `ns-gpui`. This repo has no UI.

How the crate and the CLI fit together is described in `ARCHITECTURE.md`.

- `rust/promptscope-core` — models, parsers, library scan, commands, and the agent API. No UI imports. Unit-tested.
- `rust/promptscope-cli` — argv only. `sessions`, `scan`, `report`, `api`, `skill`, `version`, and `schema` run in the core. `update` execs the Go updater.
- `go/cmd/promptscope` — `promptscope update` only. Scan and report stay in Rust.
- `skills/promptscope/SKILL.md` — agent skill. `schemas/v1/` — JSON Schema for every `--json` output. `assets.rs` embeds both with `include_str!`; there is no generated file.
- `Taskfile.yml` is the entry point: `task test`, `task cli:install`, `task release:build`, `task release:publish`.

## Sharp edges

- A digest stops at the first real user query. Overview skill read counts stay 0 until that session is opened and the full report replaces the digest.
- Token figures labeled `~` are `byte / 4`, not the provider tokenizer. Kiro CLI context % × window is a separate number when the sidecar has it. Claude Code and Codex report the provider's recorded input tokens instead.
- Grok does not inline MCP tool schemas. The MCP measure is the server blurb in the reminder.
- Standing skills, MCP, and rules are last-wins. Transcript bytes sum every copy. The system chat line duplicates `system_prompt.txt`; standing uses the file size.
- Empty Kiro CLI transcripts are skipped. `/tmp` and subagent sessions are hidden by default. Nested OMP/Pi jsonl files are subagents.
- Pi stores the standing prompt in `system.sections`. OMP stores only `system-prompt-digest` plus usage (`input`, `contextPercent`, `contextSnapshot.nonMessageTokens`). Devin CLI stores system steps and `tool_definitions` in the ATIF transcript; `prompt_tokens` on the last agent step is the recorded prompt size.
- DSH stores `session.v4.jsonl`, often `.zstd`, under `~/.dsh/sessions`. Only v4 is read. The standing prompt is the rendered `system/message` plus role-tagged `user/message` rows. `delegationDepth > 0` is a subagent. `inputTokens` on the last assistant message is the recorded prompt size. The catalog has no `SKILL.md` path, so disk size and read count stay empty.
- Claude Code does not record the system prompt, `CLAUDE.md`, the context window or tool schemas. `isMeta` and `isCompactSummary` counts go under `Other`; input tokens are `input_tokens + cache_read_input_tokens + cache_creation_input_tokens`. `isSidechain`, `/subagents/`, and `agent-` files are subagents.
- Codex `session_meta.instructions` and `base_instructions` are the system figure; `turn_context.user_instructions` is rules; `turn_context.tools` is the only source of tool definition bytes. `token_count` input already includes the cached prefix, so do not add cache read. `.zst` rollouts go through `zstd.rs` (the `zstd` binary).
- Cursor transcripts have no clock, token count, tool result, model or system prompt. Title/model/update time come from `ai-tracking/ai-code-tracking.db` (read-only, optional). MCP definitions come from the project `mcps/<server>/tools/*.json` cache; `CallDynamicTool` names map to `mcp__server__tool`.
- Trajectory: every analyzer fills `TrajectoryEntry` through the `add_entry`/`close_entry` helpers in `models.rs` and reads clocks through `clock_millis` in `text.rs` (ISO strings, epoch seconds, epoch ms). Kinds: `user reasoning assistant tool subagent compaction approval retry error job notice`. `failed` marks a failed tool/request/turn, `tokens` is the recorded prompt size at that event. `close_entry` ignores a zero span, so a same-instant call/result shows no duration.
- Where each agent's trajectory comes from: Grok `updates.jsonl` (ACP stream; skipped hook rows before parse; falls back to `chat_history.jsonl`, no clock). Kiro IDE `messages.jsonl` (approvals, subagents, credits; tool rows have no duration, replies show the wait since the last event). Kiro CLI `.jsonl` plus the `.json` sidecar: only the prompt and each turn's end are stamped, so events are interpolated inside the turn and flagged in a note. Pi/OMP: Pi stamps messages with the request start, OMP records `duration`/`ttft`/`completedAt` and `tool_execution_start`; compactions, mode/model changes, guard redirects, and `session_exit` are events. Devin: the agent step stamp is the END of the step, so only the step right after a user message has a clean model latency; background waits come from "No output produced after N seconds". DSH: `step/start`→`assistant/message` is the think time; also retries, job settle, compaction summary, turn end reason. Claude: every row is stamped, and a `tool_use` entry is closed by its `tool_result`. Codex: response items are stamped; `context_compacted`, `turn_aborted` and `error` are events. Cursor: no clock at all, so `at` is null.
- Skill names require a path that contains `/skills/` and a real `SKILL.md` segment. `but` is a real GitButler skill, not noise.
- `VERSION` is the release source of truth. `task release:build` tests and writes `dist/`. `task release:publish` and a `v*` tag upload the CLI, the updater, and `SHA256SUMS`. Do not commit `dist/`.
- `promptscope update` is the Go binary next to the versioned CLI (`promptscope-update-X.Y.Z`). It refuses a binary that is not that install, refuses a downgrade, and checks the GitHub asset digest before swapping the symlink. The Rust CLI's `--version` line is `promptscope X.Y.Z`; the build reads `PROMPTSCOPE_RELEASE_VERSION` from the environment (`0.0.0-dev` otherwise).
- Session ids are `<source>:<session>` and match `promptscope-gpui` `scan.rs`. `sessions list` hides subagents and temporary cwds unless asked. `sessions show` and `report <id>` search the full scan. `report <source> <path>` does not look the id up.
- Default `report --json` and `scan` text stay what the window already parses. New report flags are opt-in. Dictionary-backed arrays (tools, skills, MCP, heavy ties) use a total order in `order.rs`.
- `api --json` and `schema --json` are built from the same `contract.rs` tables; adding a provider or a flag means updating the schema file, `api_command` in `commands.rs`, and the capabilities in `models.rs`. `tests/cli.rs` validates the document against `schemas/v1/api.json`.
- Exit codes: 2 usage, 3 missing file or session, 4 unparsable log, 5 failed, 8 skill drift. `--json` errors are one object on stdout. `skill check` drift prints the check object and exits 8.
- Tests use fixtures and temp directories only. Never point a test at a real session home, `~/.agents`, or `~/.local`. `skill install` in a test must pass `--dest`.
