# Formal checks

What the code must keep true, where each rule lives, and what checks it.

```sh
task formal                  # everything below
formal/check.sh              # TLC only (Java 11+, under a minute; downloads a pinned tla2tools.jar)
FORMAL_DEEP=1 task formal    # many more random cases for conserve.rs and properties.rs
```

CI runs all of it on every pull request except the window tests: the window depends on a
private repository, so run `cargo test --locked` in `apps/promptscope-gpui` on a Mac
before merging a change there.

Only the TLA+ models are checked exhaustively, and only within their bounds. Property
tests and random sequences are samples: they test a rule, they do not prove it. Rows
marked "all cases" enumerate every input of a small domain.

Paths below are relative to `rust/promptscope-core/` unless they start elsewhere.
`conserve`, `properties`, `damaged`, `numbers`, `analyzers` and `cli` are files in `tests/`.

## Order of events, crashes, several actors

| Rule | Code | Checked by |
|---|---|---|
| `watch`: a change waits at most the debounce, a row does not vanish, the view converges | `src/watch.rs` | `watch/Watch.tla`; `follow_tests` |
| `watch`: an event marks its own session and no neighbour; an unknown log asks for a rescan | `src/watch.rs` `drain_events` | `follow_tests`, every ordered pair of events |
| `watch`: the longest-waiting session is read first | `src/watch.rs` `flush_dirty` | `follow_tests` (one case) |
| Update: the command always runs, never goes back | `go/internal/updater` | `update/Update.tla`; `install_property_test.go` |
| Update: a failing stage leaves the old install; the app is exchanged in one step | `go/internal/updater` | `failure_test.go`, `stages_test.go`, `window_test.go` |
| Update: only the current and previous binaries stay | `layout.go` `pruneOldVersions` | `prune_test.go` |
| Window: a finished job ends only itself | `apps/promptscope-gpui` `Jobs` | `window/Window.tla`; all orders of 6 starts and ends |
| Window: the Replay cache keeps the new and the shown report | `replay.rs` `keep_report` | `window/Window.tla`; `replay.rs` tests |
| Window: a load started before a rescan is dropped | `main.rs` (`generation`) | `window/Window.tla` **only**: needs a GPUI window to drive |
| Window: a newer keystroke cancels the queued filter; a new play or pause stops the old loop | `main.rs` `query_job`, `replay.rs` `replay_tick` | nothing: two-line counters inside GPUI timers |
| Window: the live stream restarts with a longer wait; "update needed" never restarts | `live.rs` | `live.rs` tests of `restart_delay` and the exit; the process loop itself needs a window |
| Plugin and window never write a session | parsers, `qoder_ide` opens read-only | `damaged`, `line_tests` (file unchanged); not checked for every provider |

## Counting and merging (nothing lost, nothing twice)

| Rule | Code | Checked by |
|---|---|---|
| Every user, reply, reasoning and result byte written is counted once, per turn; digest and report agree | `src/analyzers/` | `conserve`, random turns in 11 formats. Qoder IDE (SQLite): `analyzers` examples only |
| Token figures, huge and damaged numbers | `src/analyzers/`, `src/models.rs` | `numbers` (examples) |
| Damaged, truncated, compressed logs | `src/text.rs`, `src/zstd.rs` | `damaged`; `line_tests` against a plain split |
| Which sessions are subagents, temporary, or claim one id | `src/scanner.rs` | `numbers`, `analyzers` (examples) |
| Prompt sections hold each byte at most once; parsers take any text | `src/text.rs` | `properties` |
| Clock forms read as one instant | `src/text.rs` `clock_millis` | `properties` |
| Closing an entry adds bytes, keeps the longest span, failure sticks | `src/models.rs` | `properties` |
| Heaviest results and total orders do not depend on hash order | `src/models.rs`, `src/order.rs` | `properties` |
| `report --max-bytes` drops exactly what it must, quickly | `src/report_json.rs` | `properties`, against a slow version |
| Window: library totals equal the separate sums | `main.rs` `tax_*`, `Derived` | `main.rs` tests against the older passes |
| Window: filters, time ranges, missing folders, the Replay range | `main.rs`, `replay.rs` | `main.rs` tests; all libraries of 4 sessions over 5 times for the Replay range |

## Calculations and commands

| Rule | Code | Checked by |
|---|---|---|
| Live state from the last entry and its age | `src/live.rs` `state_of` | `properties`, all kinds at every boundary |
| `sessions list`: filters, newest first, no time last, limit | `src/commands.rs` | `list_tests` |
| Any arguments end in a documented exit code; a huge `--since` is refused | `src/commands.rs` | `properties` |
| A closed pipe is not a crash | `promptscope-cli/src/main.rs` | `promptscope-cli/tests/pipe.rs` |
| `--json` outputs match `schemas/v1` | `src/contract.rs` | `cli` (examples) |
| `skill check` sees drift and `install` repairs it | `src/commands.rs` | `properties` |
| Plugin: durations, context meter, and the two copies of them agree | `plugins/dsh-session-pane` | `formal.test.mjs`: every ms up to 200 s, random inputs |

## Permissions and privacy

| Rule | Code | Checked by |
|---|---|---|
| A secret after a known key never reaches the log | `src/log.rs` `redact` | `properties` (the listed keys and shapes only; redaction is a filter, not a guarantee) |
| Log level precedence | `src/log.rs` | `log.rs` property |
| The log stays within two files, owner-only, no line missing between them | `src/log.rs` | `log.rs` rotation test |
| `watch` sends no user or assistant text | `src/live.rs` | `live.rs` tests (examples by kind) |
| Only this install is updated; the download's digest is checked; the token goes to GitHub only | `go/internal/updater` | `updater_test.go`, `failure_test.go` (examples) |
| `install.sh` installs nothing on a bad or missing checksum; uninstall leaves a foreign link | `install.sh` | `install_script_test.go`, command and updater only. The window app part needs a signed app and is not checked |

## The models

`after.cfg` must pass. Every `before-*.cfg` switches one fix off and must fail, which
keeps the model able to see that fault; `check.sh` fails if one starts passing.

| Model | Faults it guards against (`before-*.cfg`) |
|---|---|
| `watch/Watch.tla` | `debounce-restarts`, `rescan-drops-row`, `rescan-takes-baseline`, `stamp-after-read` |
| `update/Update.tla` | `two-renames`, `stale-release` |
| `window/Window.tla` | `shared-flag`, `evict-any`, `no-generation` |

## What the models do not prove

- The models are written by hand. They match the code only as far as the tests above say.
- `Watch.tla`: one session. The eight-reads-per-tick limit and the 32-session budget for
  logs with no clock are not modelled.
- A change the scan fingerprint does not see **and** that leaves the file's mtime as it was
  is never noticed. The model assumes every write moves the mtime.
- `Update.tla`: two runs, three versions, one binary; no companion, no window app.
- `Window.tla`: three sessions, a cache of two, two rescans, one update job at a time.
  Two loads of one session finishing out of order can show the older of two readings of
  the same file; this is not modelled.
- Death is a process stopping. Power loss and unsynced writes are not covered. The window
  writes `settings.json` in place, so a power cut there would reset three switches.
