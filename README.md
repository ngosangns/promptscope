<p align="center"><img src="docs/icon.png" alt="Promptscope" width="128"></p>

# Promptscope

Measures what takes up the context of your **Grok**, **Kiro**, **OMP**, **Pi**, **Devin**, **DSH**,
**Claude Code**, **Codex**, **Cursor**, and **Qoder** sessions on this machine — standing prompt (system,
skills, MCP catalog, rules, tools) and transcript size.

It reads local logs only. It never sends a session anywhere.

The measuring code lives in `rust/promptscope-core`. The CLI is `rust/promptscope-cli` (`sessions`, `scan`, `report`, `watch`, `api`, `skill`, `update`). The window is `promptscope-gpui` in `apps/promptscope-gpui`. The window's menu-bar tray reads `promptscope watch`, so keep the installed CLI current. How the layers depend on each other is described in [ARCHITECTURE.md](ARCHITECTURE.md).

## What Promptscope measures

The **standing prompt** is what the model must carry before any conversation content:

| Component | Where Grok gets it |
| --- | --- |
| System prompt | `system_prompt.txt`, split on tags that take a whole line |
| Skills | the catalog block in `chat_history.jsonl` (`skills are available`), plus the size of `SKILL.md` on disk and how many times a tool read that file |
| MCP | the server description block in the system reminder, status from `events.jsonl` |
| Rules and user info | the `<user_rules>` / `<user_info>` messages |
| Tool definitions | `tool_definitions.json` |

Individual MCP tool schemas are **not** part of the prompt. Grok loads them through `search_tool`. The MCP figure here is the server description block.

The **transcript** is the total text in the log (user, assistant, tool results, saved reasoning). Compaction can make the real context smaller than the file.

**Kiro IDE** does not record the full system prompt. The app measures steering files, the `SKILL.md` files the agent read, tool results, and `contextUsage`.

**Kiro CLI** does not store the system prompt. The app reads `context %` and the token window from the sidecar JSON, then splits prompt / assistant / tool in the `.jsonl`. CLI sessions with an empty transcript are skipped.

**Pi** (`~/.pi/agent/sessions`) records the standing prompt in the `system.sections` message: preamble, rules, project context, skill catalog, MCP, and the `toolsAdded` schema.

**OMP** (`~/.omp/agent/sessions`) uses the same JSONL format but does not store the system prompt text, only a `system-prompt-digest`. The app takes input tokens (`input + cacheRead + cacheWrite`, the same for Pi) and `context %` from the usage of the last assistant turn, then counts the `SKILL.md` files that were read. A jsonl file inside the accompanying directory is a subagent.

**Devin CLI** (`~/.local/share/devin/cli/transcripts`) records system steps: identity, MCP catalog, `<available_skills>`, rules, and `tool_definitions`. `prompt_tokens` of the last agent turn is the input token count.

**DSH** (`~/.dsh/sessions`) writes one append-only log, `session.v4.jsonl`, usually compressed as `.zstd`. The standing prompt is the rendered `system/message` plus the role-tagged `user/message` rows: rules, skill catalog, runtime snapshot. The tool schema is in the latest `request/header`. `inputTokens` of the last assistant turn is the input token count. Only v4 is read. Sessions with no turns are skipped, and sessions with `delegationDepth` greater than 0 are skipped or marked as subagents.

**Claude Code** (`~/.claude/projects`) writes one JSONL per session with every message, tool call and tool result, each stamped. It does not record the system prompt, `CLAUDE.md`, the context window or the tool schemas. The standing figure is the injected meta messages (`isMeta`) and compaction summaries (`isCompactSummary`). Input tokens are `input_tokens + cache_read_input_tokens + cache_creation_input_tokens` of the last assistant message. A transcript with only sidechain rows (`isSidechain`) is a subagent, listed under its own file name. Skills come from `Skill` calls and `SKILL.md` paths; MCP servers come from `mcp__server__tool` calls.

**Codex** (`~/.codex/sessions`) writes a rollout JSONL, sometimes `.zst`. The standing prompt is `session_meta.instructions` plus `base_instructions`, the `AGENTS.md` that arrives as `turn_context.user_instructions` or as a marked user message, and the tool schemas in `turn_context.tools`. Only the first `session_meta` counts: a fork copies the ones of the session it came from. `input_tokens` of the last `token_count` event is the recorded prompt size; the cached prefix is already inside it. `model_context_window` gives the context size, so the percent is computed. Function calls, reasoning, tool outputs, compactions, aborts and errors are all read.

**Cursor** (`~/.cursor/projects`) writes `agent-transcripts/<id>/<id>.jsonl` with only `role` and `content`: no timestamps, tool results, model, token counts or system prompt. The app measures the transcript, turns, tool calls, the `SKILL.md` files the agent read, and MCP servers from the project cache (`mcps/<server>/tools/*.json`). The optional `ai-tracking/ai-code-tracking.db` supplies title, model and update time when it has them; the DB is opened read-only and is never required.

**Qoder** has two stores. The CLI (`~/.qoder/projects`) writes a Claude-Code-shaped JSONL per session with messages, tool calls and results, thinking, attachments and `runtime-config`. It records no system prompt and no absolute token counts: `usage.input_tokens` and `output_tokens` are zero, and the only measurement is `context_usage_ratio`, a fraction of `runtime-config.contextWindow` (prompt tokens are derived from the two; if a build ever records real input tokens they win). Streamed assistant rows repeat the same `message.id` and are collapsed before counting. Retries, API errors, aborted replies and recorded credits become trajectory entries and notes, and a transcript counts as a subagent only when every visible row is a sidechain. The IDE (`~/Library/Application Support/com.qoder.app.stable/main.sqlite`) stores the same conversations in SQLite plus a context snapshot whose `percentage` and category shares are populated while every token count is zero (`tokenCountsAvailable` false); when a build populates the section, skill, MCP or tool lists they are measured, and `chat_model_preferences.context_window` supplies a window. Archived rows are still read; deleted rows are skipped. The CLI is authoritative: every JSONL is `qoder-cli`, enriched with the IDE title, model, cwd and percentage; `qoder-ide` lists only sessions that have no JSONL, so no session appears twice. The IDE database is opened read-only.

Tokens marked `~` are `byte / 4`. That is not the model's tokenizer. For Kiro CLI, if the sidecar has a token window, that number is reported separately. Claude Code and Codex report the provider's own input-token number instead.

## Screenshots

The window is `promptscope-gpui` (dark theme, 1440×900). The left sidebar is cropped out of the desktop shots. They show made-up demo sessions.

![Workspace page: prompt components, skills and MCP servers, session list](docs/screenshots/workspace.png)

Workspace page (`demo-app`), opened from the workspace list in the sidebar. Left: sessions and transcript size for the current filters, then what every request carries before the conversation starts (prompt components, skills, MCP servers), summed over the sessions in view. Right: search, the source filter and the sessions of that workspace.

![Session page, Conversation tab](docs/screenshots/conversation.png)

Session page, Conversation tab: a turn with its prompt, then reasoning, assistant text and tool calls in order, each with its offset, duration and token count.

![Session page, Timeline tab](docs/screenshots/timeline.png)

Timeline tab: model, tool and background spans on one time axis, with the prompt breakdown (Standing, Skills, MCP, Tool cost, Notes) below.

![Session page, Tool time tab](docs/screenshots/tool-time.png)

Tool time tab: one row per tool with calls, total time and slowest call in ms, sorted by total time. Tools with failed calls show "· N failed".

![Session page in a 640 × 480 window](docs/screenshots/narrow-session.png)

The same session page in the smallest window: one pane at a time, with a back arrow to the session list.

## Download

darwin-arm64 build: <https://github.com/ngosangns/promptscope/releases/latest>

A release holds `promptscope-vX.Y.Z-darwin-arm64` (the CLI), `promptscope-update-vX.Y.Z-darwin-arm64` (the updater), `promptscope-app-vX.Y.Z-darwin-arm64.zip` (the window) and `SHA256SUMS`. What changed is in [CHANGELOG.md](CHANGELOG.md).

First install. The CLI and the updater go side by side, and `~/.local/bin/promptscope` points at the CLI:

```bash
VER=$(curl -fsSLI -o /dev/null -w '%{url_effective}' https://github.com/ngosangns/promptscope/releases/latest | sed 's#.*/v##')
mkdir -p ~/.local/share/promptscope/bin ~/.local/bin
for name in promptscope promptscope-update; do
  curl -fsSL -o ~/.local/share/promptscope/bin/$name-$VER \
    https://github.com/ngosangns/promptscope/releases/download/v$VER/$name-v$VER-darwin-arm64
  chmod 755 ~/.local/share/promptscope/bin/$name-$VER
done
ln -sfn ../share/promptscope/bin/promptscope-$VER ~/.local/bin/promptscope
```

To update:

```bash
promptscope update --check
promptscope update
```

`promptscope update` only replaces a symlink created by that install. It checks the GitHub `sha256` digest of both the CLI and the updater, runs `--version` on the new build, then renames the file into place. It never overwrites a running inode. It never downgrades; `--force` installs the current version again. To go back to an older version, run the installer below with `NS_INSTALL_TAG=vX.Y.Z` in front of `bash`. `--json` prints the result as JSON. The updater only supports darwin-arm64. A `cargo run` build has no updater next to it and `update` fails with a message saying so. It refuses to replace a running `Promptscope.app`; the window passes `--replace-running-app` from Settings → Updates, which swaps the open app bundle, and asks you to quit and reopen it to use the new version.

## Window app (macOS, Apple silicon)

One command installs `promptscope` and `Promptscope.app` into `~/Applications`, without sudo, after checking both against the release's `SHA256SUMS`:

```bash
curl -fsSL https://raw.githubusercontent.com/ngosangns/promptscope/main/install.sh | bash
curl -fsSL https://raw.githubusercontent.com/ngosangns/promptscope/main/install.sh | bash -s -- --cli-only
```

- **Update:** Settings → Updates in the app checks for and installs the latest release (the command and the app), then you quit and reopen Promptscope to use it. From a terminal, quit the app, then run `promptscope update`.
- **Remove:** end the command with `bash -s -- --uninstall-app` (the app and its window settings) or `bash -s -- --uninstall` (the app and the command). Your promptscope data is kept.
- **Not notarised:** the app is ad hoc signed and Apple has not checked it. macOS warns about files marked as downloaded (quarantine), which a browser does and `curl` does not, so the one-line install opens without the warning. A zip downloaded in a browser is blocked until you allow it in System Settings > Privacy & Security.

## Build and install

Requires macOS, Rust (stable), Go and [Task](https://taskfile.dev). From the repo directory:

```bash
task test          # cargo fmt check + clippy + cargo test (analyzer and CLI), then go vet + go test (updater)
task coverage      # the same suites with line/branch coverage, failing below the floors in scripts/coverage.sh
task cli:install   # release CLI + updater into ~/.local/share/promptscope/bin, symlink ~/.local/bin/promptscope
task cli:build     # release CLI only, built in rust/target/release
```

`task --list` lists every command. To release, add a `## X.Y.Z` section to `CHANGELOG.md` on `main` and run `task release -- X.Y.Z` on a Mac with Apple silicon: GitHub Actions writes `VERSION`, runs the tests, tags and makes a draft release; the Mac adds the window and publishes it. `task release:build` only builds the files into `dist/`.

`VERSION` is the version source of truth; `cli:install` and the release script pass it to the Rust build as `PROMPTSCOPE_RELEASE_VERSION` for that build only.

## CLI

```
promptscope sessions list [--json] [--source S] [--since ISO|7d] [--cwd PATH] [--query TEXT] [--limit N] [--include-subagents] [--include-temporary]
promptscope sessions show <id> [--json]
promptscope scan [--json]
promptscope report <id> [--json] [--section NAME] [--summary] [--no-text] [--max-bytes N]
promptscope report grok|kiro-ide|kiro-cli|omp|pi|devin|dsh|claude-code|codex|cursor|qoder-ide|qoder-cli <path> [--json] [--section NAME] [--summary] [--no-text] [--max-bytes N]
promptscope watch [--json] [--interval 2s] [--since ISO|30m] [--once]
promptscope api [--json] [--provider ID]
promptscope skill install [--dest DIR] [--json] [--dry-run]
promptscope skill check [--dest DIR] [--json]
promptscope update [--check] [--json] [--force] [--replace-running-app]
promptscope version [--json]
promptscope schema [--json] [<command>]
promptscope --version
```

`sessions list` prints one line per session, newest first: id, updated time, source, transcript bytes, cwd, title. The id is `<source>:<session>` (`grok:…`, `kiro-ide:…`, `kiro-cli:…`, `omp:…`, `pi:…`, `devin:…`, `dsh:…`, `claude-code:…`, `codex:…`, `cursor:…`, `qoder-ide:…`, `qoder-cli:…`). Subagents and sessions under `/tmp` or `/var/folders` are hidden unless the matching flag is set. `--query` matches title, cwd, id, model, agent, and source. It does not read transcript text. `--json` prints `{"sessions":[...]}`.

`sessions show <id>` prints that one row plus the same summary numbers as `report --summary`. A missing id exits 3.

`scan` lists how many sessions each source has and prints the notes for sources that were not found. That text is unchanged:

```
sessions 3008
  Grok 1855
  Kiro 74
  Kiro CLI 90
  ...
empty cli skipped 11409
```

`scan --json` prints `{"sessions":N,"bySource":{...},"skippedEmptyCli":N,"notes":[...]}`.

`report` measures one session and prints a plain-text report: standing prompt split by component, system prompt sections, skills, MCP servers, up to 20 tools, a one-line trajectory summary, Kiro steering files, and the context percent when the log has it. `report <id>` looks the id up. `report <source> <path>` does not: a source such as `dsh:<session>` still uses only the part before the colon, and `<path>` is the locator. The window calls that two-argument form.

`report ... --json` with no extra flags writes one object with the keys `standing`, `transcript`, `sections`, `skills`, `mcp`, `tools`, `turns`, `heavy`, `steering`, `notes`, `contextPercent`, `contextWindow`, `promptTokens`, `truncated` and `entries`. Each entry of `entries` is one trajectory event: `at`, `turn`, `kind`, `label`, `bytes`, `durationMs`, `failed`, `tokens`. The window reads this output. That shape is schema v1 and stays as it is.

`--section` (repeatable, or a comma list) returns only those keys. `--summary` returns totals: standing bytes, transcript composition bytes, estimated tokens (`standing bytes / 4`), context numbers, counts, and the top 5 heavy tool labels with byte sizes and no text. `--no-text` keeps the full shape and sets free-text fields that can hold transcript, user, or tool content to null. `--max-bytes N` shortens arrays until the document fits and sets `truncated` to true. Agents should use `--summary` or `--no-text` unless the user asked for transcript text.

`watch` is the live stream the promptscope menu-bar tray reads. It scans once, keeps the index in memory, follows the session roots with FSEvents, and prints one snapshot per line (NDJSON) every `--interval` until stdin closes or the process is terminated. `--once` prints one snapshot and exits. Each session carries `state` (`working`, `waiting`, `stalled`, `error`, `idle`, `starting`, `unknown`), `idleMs`, `lastEntry`, context numbers and the `locator` that `report <source> <locator>` accepts. A session stays in the stream while its last recorded activity is inside `--since` (default 30 minutes). An unfinished turn with no event for 5 minutes is `stalled`; 15 minutes without events is `idle`, and the tray hides idle rows. Message previews are dropped from `lastEntry.label`, so the stream stays metadata. The snapshot is described by `schemas/v1/watch.json`.

`api` is the shared contract for other agents. `api --json` prints one sorted document: `version`, `commands` (flags, mutates, output JSON Schema), `providers` (storage, files, capabilities such as `promptTokens`, `contextWindow`, `trajectoryClock`, `skills`, `mcp`, `turns`), `report` (the v1 sections and trajectory entry kinds), `privacy` (the free-text fields to redact) and `exitCodes`. `--provider ID` keeps one provider. So an agent can ask "does Codex record a context window?" before reporting that field as missing. The document is described by `schemas/v1/api.json`.

`skill install` copies `skills/promptscope/SKILL.md` to `--dest` (default `~/.agents/skills/promptscope`). It mutates that directory. `--dry-run` prints the path and writes nothing. `skill check` compares the installed copy with the bytes embedded in the binary and exits 8 on drift, 3 if the directory is missing. The file in the repository is the source of truth; the build embeds it and `schemas/v1/*.json` with `include_str!`, so there is no generated file to keep in sync.

`version` prints the same line as `--version`. `version --json` prints `name`, `version`, `schemaVersion` and `commit`.

`schema` prints one line per command: the path, `R` (read), `M` (mutates) or `D` (destructive), and a summary. `skill install` and `update` are `M`. `schema --json` prints a JSON Schema (draft 2020-12) for each command's JSON output. The files in `schemas/v1/` are that schema. The CLI embeds the same text. `update --json` is the updater's own object. With `--json`, an error is one `{"error":{"code","exit","message","hint"}}` object on stdout, and the process exit code is `error.exit`: 2 usage, 3 unavailable (missing file or session), 4 unparsable log, 5 failed, 8 skill drift. `skill check` on drift prints the check object, not the error envelope.

## Logging and debugging

Logging is off by default, so a plain run prints exactly what it always did. Turn it on with a flag or an environment variable. Records go to stderr and, with a file, also to that file. `stdout` (text and `--json`) never receives a record, so `promptscope scan --json -vv | jq` stays valid.

| Setting | Effect |
| --- | --- |
| `--debug`, `-vv` | level `debug` |
| `-v`, `--verbose` | level `info` (`-vvv`: `trace`) |
| `--log-level off\|error\|warn\|info\|debug\|trace` | explicit level |
| `--log-file PATH` | also append to `PATH` (mode 0600) |
| `PROMPTSCOPE_LOG=LEVEL` | same as `--log-level` |
| `PROMPTSCOPE_DEBUG=1` | level `debug` (ignored when `PROMPTSCOPE_LOG` is set) |
| `PROMPTSCOPE_LOG_FILE=PATH` | same as `--log-file` |

Precedence: `--log-level`, then `--debug`/`-v`, then `PROMPTSCOPE_LOG`, then `PROMPTSCOPE_DEBUG`. The flags may sit before or after the command. A file over 5 MiB moves to `PATH.1` (replacing the previous copy), so the log stays under about 10 MiB. There is no daemon; for `watch`, which the tray runs for a long time, set `PROMPTSCOPE_LOG_FILE` and read it with `tail -f`. Records name paths, counts, sizes and durations, never transcript text, and credential-shaped values (`Authorization`, `token=`, `password`, `api_key`, `sk-…`, `ghp_…`) are masked as `***`.

```
2025-01-31T09:30:00.123Z DEBUG scan: done sessions=412 skipped_empty_cli=3 notes=2 elapsed_ms=184
2025-01-31T09:30:00.130Z DEBUG report: resolved id=codex:019a locator=/Users/me/.codex/sessions/….jsonl
2025-01-31T09:30:00.171Z WARN  exit: code=3 kind=unavailable message=session not found: codex:nope
```

The path is the session's locator:

| Source | Path |
| --- | --- |
| Grok | `~/.grok/sessions/<encoded cwd>/<id>` (directory) |
| Kiro IDE | `~/.kiro/sessions/<workspace>/sess_<id>` |
| Kiro CLI | `~/.kiro/sessions/cli/<id>.json` (the `.jsonl` transcript sits next to it) |
| OMP | `~/.omp/agent/sessions/<cwd>/<id>.jsonl` |
| Pi | `~/.pi/agent/sessions/<cwd>/<id>.jsonl` |
| Devin | `~/.local/share/devin/cli/transcripts/<name>.json` |
| DSH | `~/.dsh/sessions/<cwd>/<id>/session.v4.jsonl.zstd` |
| Claude Code | `~/.claude/projects/<encoded cwd>/<session>.jsonl` |
| Codex | `~/.codex/sessions/YYYY/MM/DD/rollout-…-<session>.jsonl[.zst]` |
| Cursor | `~/.cursor/projects/<encoded cwd>/agent-transcripts/<id>/<id>.jsonl` |
| Qoder IDE | `~/Library/Application Support/com.qoder.app.stable/main.sqlite#<session>` |
| Qoder CLI | `~/.qoder/projects/<encoded cwd>/<session>.jsonl` |

Without an install, run the crate directly: `cargo run --manifest-path rust/Cargo.toml -p promptscope-cli -- report <source> <path>`.

Sessions under `/tmp` (and `/var/folders`) and subagents are marked as noise; the window hides them by default.

## Development builds with Forge

[Forge](https://github.com/0xtlt/forge) wraps Cargo with its own debug code generator and a build cache shared between projects. It is optional and only used for development: releases, CI, `task test`, `task cli:install` and `task dev:install` keep using Cargo with LLVM.

```bash
task dev:build     # debug build of the window
task dev:run       # run the window from source
task dev:test      # analyzer, CLI and window tests
task dev:clean     # delete the target-forge folders
```

These call `scripts/dev-cargo.sh`, which uses `forge` when it is installed and `cargo` otherwise. Add `-- --release` to pass Cargo flags.

- Setup: install a Forge release into `~/.forge` with `forge` on `PATH`, and the rustup toolchain it was built for (v0.2.3: `rustup toolchain install 1.100.1`). `forge doctor` checks both.
- Forge builds go to `target-forge/`, Cargo builds to `target/`. Do not point both at one folder, and delete the one you are not using to save disk.
- The cache is in `~/.forge/store`. Limit it with `forge store config set --max-size 6G`; clean it with `forge store gc`.
- Back to Cargo: `PROMPTSCOPE_NO_FORGE=1 task dev:build`, or plain `cargo`. `forge build --llvm` keeps the cache but compiles with LLVM.
- Remove Forge: `rm -rf ~/.forge ~/.local/bin/forge`.
- Do not copy a Forge-built binary over an installed app or CLI.

## Window

`promptscope-gpui` lives in `apps/promptscope-gpui`. It indexes the same session directories with its own Rust scanner, and runs the installed `promptscope` CLI for `report <source> <path> --json` when a session is opened and for `update --check --json` / `update`. The CLI must be installed for session pages to work. It is drawn with stock GPUI Kit widgets and links the shared crate `ns-ui` from the `ns-gpui` repo for the theme, tray and dev channel. It needs Rust 1.100 and opens no smaller than 640 × 480. Build it from `apps/promptscope-gpui`:

```bash
cargo run --release                          # run from source
```

`task dev:install` at the repository root installs "Promptscope Dev.app" into `~/Applications`; it needs `ns-gpui` checked out beside this repository. `ns-gpui` is a private repository, so building the window needs access to it. Releases carry it as a zip (see "Window app").

The window's session library does not list Qoder sessions yet; the CLI does.

### Other machines

The picker at the top of the sidebar says which machine the window works on. It always starts on This Mac. **Add Machine…** takes an SSH alias or `user@host` and offers the aliases of `~/.ssh/config`.

- It runs `/usr/bin/ssh` with your own config, keys, agent and known hosts. `ssh <machine>` must already work in Terminal without a password prompt, and its host key must be known: an unknown or changed key is refused, never accepted for you.
- `promptscope` 0.5.1 or newer must be installed there. A missing or older one is refused with a message; nothing is installed or copied.
- There is no server, no open port and no stored password. The list of names is `~/Library/Application Support/ns-apps/machines.json`, shared by Hearth, Synca, Promptscope and GN Drive.
- What works there: the session list, the overview figures, Replay, and every session page. Nothing is written on that machine. A session is read when you open it, so transcripts do not get copied here.
- What stays here: the tray and its popover, Settings, updates, and Reveal in Finder. Workspace folders that no longer exist there are not marked.

Navigation:

- **Sidebar**: a time filter, Overview (all sessions, sessions by agent, prompt components, skills and MCP servers from the cache, scan notes), Replay (the library played back over 6 h, 24 h or 7 d), Settings, then one row per workspace.
- **Workspace page**: stats for the current filters, plus the session list with search and source tabs (All and one per agent). Enter in the search box moves the arrow keys to the list. Rescan is in the page header.
- **Session page**: header (agent, last active, tokens, turns, reveal in Finder, copy, Details), previous/next session, then the tabs Conversation, Timeline, Context, Tool time and Events, with a filter for event kinds, failed events and turns. Below: Prompt breakdown with the tabs Standing, Skills, MCP, Tool cost and Notes.
- **Settings**: Updates (installed version, Check for updates, Install update, Open release page), hide temporary and subagent sessions, hide missing workspaces, close to tray, and light appearance. Escape closes it.

In a narrow window the panes stack and the workspace page gets a Sessions / Overview toggle.

The window reads `~/Library/Application Support/Promptscope/digests.json` if it exists, for the skill and MCP totals in the Overview and Workspace pages. The current CLI does not write that file; without it, opening a session still gives the full report and the totals stay empty.
