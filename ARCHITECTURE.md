# How this repo is built

Promptscope reads local logs and counts bytes. The core is the Rust crate `promptscope-core`. The CLI is `promptscope-cli` and talks to that same core. The window is `promptscope-gpui` in `apps/promptscope-gpui`, a separate Cargo workspace. The CLI workspace has no UI code.

## Dependency direction

```
promptscope-cli     argv, exit, exec of the Go updater     (promptscope-gpui: list and totals)
   │
   ▼
promptscope-core    models, scanner, analyzers, commands, contract, agent API
```

`promptscope-cli` depends on `promptscope-core` and contains only `main.rs`. The core has no UI code. Parsers do not live in the CLI. Session listing uses `LibraryScanner` only. The window links the crate for that scanner and for the prompt totals, which it measures in the background and keeps in memory only. For everything else it calls the installed CLI: `report <source> <path> --json` and `update`. It does not pass `--section`, `--summary`, `--no-text`, or `--max-bytes`. The default JSON object is unchanged. For live sessions the window spawns `promptscope watch --json`, reads its NDJSON snapshots, and closes its stdin to stop it; the stream is not a daemon, and the core derives state from the same reports `report` prints.

`promptscope version` and `promptscope schema` describe the CLI for an agent. `version --json` prints the name, the release version, `schemaVersion` 1 and `commit` (`null` unless a build stamps one). `schema --json` prints a JSON Schema (draft 2020-12) for each command output. `schemas/v1/*.json` is the canonical copy. `assets.rs` embeds those files and `skills/promptscope/SKILL.md` with `include_str!`; the binary does not use a resource bundle or a generated constants file. A failed `--json` command prints `{"error":...}` on stdout and exits with `error.exit` (2 usage, 3 unavailable, 4 protocol, 5 failed, 8 drift). `skill check` drift still prints the check object.

`api --json` is the cross-agent contract: version, commands with their output schemas, the twelve providers with storage and capabilities, the report sections and entry kinds, the privacy fields, and the exit codes. It is built from the same Rust tables as `schema`, so the two cannot drift. `schemas/v1/api.json` describes the document itself.

`commands.rs` resolves a session id through `LibraryScanner`, then calls `SessionAnalyzer::report`. `contract.rs` owns dispatch, `version`, `schema`, help text, and the error envelope. `update` is the one command the CLI does not run: `UpdaterLocator` finds `promptscope-update-X.Y.Z` beside the resolved executable and the CLI execs that Go binary. The Go binary downloads the assets `promptscope-vX.Y.Z-darwin-arm64` and `promptscope-update-vX.Y.Z-darwin-arm64`, checks the GitHub digest, then swaps the `~/.local/bin/promptscope` symlink. The window app is exchanged with the new one in one step (`renamex_np`), so there is always one in place. The updater refuses a running app unless the window passes `--replace-running-app`; the installed window then keeps running the old process until it is reopened.

Each `analyzers/*.rs` file handles one log format and produces the same result (`SessionReport`): `grok`, `kiro` (IDE and CLI), `pi` (also OMP), `devin`, `dsh`, `claude`, `codex`, `cursor`, `qoder_cli`, `qoder_ide`. `scanner.rs` holds the per-source library scan. Adding an agent means adding an analyzer, a scan function, an `AgentSource` variant, its schemas, and a case in `api`.

`log.rs` is the diagnostic log. It is off by default, writes to stderr and an optional size-capped file, never to stdout, and is configured once in `main.rs` from `--debug`/`-v`/`--log-level`/`--log-file` and `PROMPTSCOPE_LOG`/`PROMPTSCOPE_DEBUG`/`PROMPTSCOPE_LOG_FILE`. The global flags are removed from argv before `dispatch`, so command parsing and the JSON contract do not see them.

## Scope

In scope: measuring the standing prompt and transcript of Grok, Kiro IDE, Kiro CLI, OMP, Pi, Devin, DSH, Claude Code, Codex, Cursor, Qoder IDE and Qoder CLI on this machine. Never sending a session anywhere.

Out of scope: UI in `rust/`, a command palette, an extension host, a daemon, collaboration, provider tokenizers (the `~` figure is `byte / 4`), and a second parser inside the CLI.

## GitHub

`ci.yml` runs `cargo fmt --check`, `cargo clippy -- -D warnings`, and `cargo test` in `rust/`, plus `go vet` and `go test`, on Linux and macOS. `scripts/release.sh X.Y.Z` starts `publish.yml`: write `VERSION`, run `ci.yml` on that commit, tag it, and make the draft release with `scripts/release-local.sh` (CLI, updater, `SHA256SUMS`, notes from `CHANGELOG.md`). It then runs `../ns-gpui/scripts/release-app.sh`, which adds the window and publishes. `release.yml` makes the same draft for a `v*` tag pushed by hand.
