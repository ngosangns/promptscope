# Formal checks

Two TLA+ models and the property tests that hold the real code to the same rules.

```sh
task formal          # TLC on every config, then the property tests
formal/check.sh      # TLC only (Java 11+, a few seconds; downloads a pinned tla2tools.jar)
```

CI runs `formal/check.sh` and the property tests (`cargo test`, `go test`) on every pull request.

`after.cfg` must pass. Every `before-*.cfg` switches one fix off and must fail, which
keeps the model able to see that fault; `check.sh` fails if one starts passing.

## watch/Watch.tla

Code: `rust/promptscope-core/src/watch.rs`. One session, an agent writing at any time,
filesystem events that may be lost, an analysis that takes time, the sweep and the rescan.

| Rule | Meaning | Old fault (`before-*.cfg`) |
|---|---|---|
| `Prompt` | A change waits at most the debounce, however often the agent writes | `debounce-restarts`: each event restarted the wait, so a streaming session was never re-read |
| `NoVanish` | A published row does not disappear while the session exists | `rescan-drops-row`: a changed session left the snapshot until re-analysis |
| `Converges` | After writes stop, the row shows what is on disk, even with lost events | `rescan-takes-baseline`, `stamp-after-read`: the sweep was told an unread write had been read |

Tied to code by `follow_tests` in `watch.rs`: random writes (with and without an event),
clock steps, sweeps and rescans on the real `Runner`, plus one test per rule.

## update/Update.tla

Code: `go/internal/updater`. Two runs installing over one another, each able to die
between any two filesystem operations, while releases are published.

| Rule | Meaning | Old fault |
|---|---|---|
| `LinkRuns` | The installed command always points at a file | `two-renames`: a reinstall (`--force`) moved the live binary away before renaming the new one in |
| `NoDowngrade` | The installed version never goes back | `stale-release`: a run that asked GitHub earlier installed its older answer over a newer one |

Tied to code by `install_property_test.go`: death after each rename, and random
overlapping runs of the real `Run`.

## Reading a growing log

No model. `line_tests` in `text.rs` compares `for_each_line` (every analyzer reads through
it or `read_text`) with a plain split, for random bytes and caps, and checks the file is
left unchanged.

## Limits

- One session in `Watch.tla`. The eight-analyses-per-tick limit, the 32-session budget for
  logs with no clock, the FSEvents path matching and new-session discovery are not modelled.
- A change the scan fingerprint does not see **and** that leaves the file's mtime as it was
  is never noticed. The models assume every write moves the mtime.
- `Update.tla` has two runs, three versions and one binary. The companion updater and the
  window app are not modelled. The app swap still has two renames: death between them leaves
  `~/Applications/Promptscope.app` missing (the old one stays in a `.promptscope-update-*`
  folder beside it).
- Death is a process stopping. Power loss and unsynced writes are not covered.
- The window (`apps/promptscope-gpui`) has no model: its background loads drop stale answers
  by a generation number, which no test drives.
