#!/usr/bin/env bash
# Run the Rust and Go suites with coverage and enforce the floors below.
# Needs llvm-cov/llvm-profdata (rustup component llvm-tools-preview) and python3.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
rust_lines=${COVERAGE_RUST_LINES:-90}
rust_branches=${COVERAGE_RUST_BRANCHES:-80}
go_statements=${COVERAGE_GO_STATEMENTS:-88}

find_tool() {
  local name=$1 candidate
  candidate=$(command -v "$name" 2>/dev/null || true)
  if [ -n "$candidate" ] && [ -x "$candidate" ]; then
    printf '%s\n' "$candidate"
    return 0
  fi
  local host
  host=$(rustc -vV | sed -n 's/^host: //p')
  candidate="$(rustc --print sysroot)/lib/rustlib/$host/bin/$name"
  if [ -x "$candidate" ]; then
    printf '%s\n' "$candidate"
    return 0
  fi
  candidate=$(find "${HOME:-/nonexistent}/.rustup/toolchains" -path "*/bin/$name" -type f 2>/dev/null | head -n 1 || true)
  if [ -n "$candidate" ] && [ -x "$candidate" ]; then
    printf '%s\n' "$candidate"
    return 0
  fi
  return 1
}

llvm_cov=$(find_tool llvm-cov || true)
llvm_profdata=$(find_tool llvm-profdata || true)
if [ -z "$llvm_cov" ] || [ -z "$llvm_profdata" ]; then
  echo "coverage: llvm-cov and llvm-profdata are required (rustup component add llvm-tools-preview)" >&2
  exit 2
fi

covdir=$(mktemp -d "${TMPDIR:-/tmp}/promptscope-coverage.XXXXXX")
trap 'rm -rf "$covdir"' EXIT
mkdir -p "$covdir/prof"

export CARGO_INCREMENTAL=0
export CARGO_PROFILE_DEV_DEBUG=1
export CARGO_PROFILE_TEST_DEBUG=1
export RUSTC_BOOTSTRAP=1
export RUSTFLAGS="-Cinstrument-coverage -Zcoverage-options=branch"
export LLVM_PROFILE_FILE="$covdir/prof/%p-%m.profraw"

cd "$root/rust"
cargo test --workspace --no-run --message-format=json > "$covdir/test-artifacts.json" 2> "$covdir/test-build.err"
cargo build --workspace --bins --message-format=json > "$covdir/bin-artifacts.json" 2> "$covdir/bin-build.err"
if ! cargo test --workspace --no-fail-fast > "$covdir/test.log" 2>&1; then
  cat "$covdir/test.log"
  exit 1
fi

python3 - "$covdir" <<'PY'
import json, os, sys
covdir = sys.argv[1]
paths = []
for name in ["test-artifacts.json", "bin-artifacts.json"]:
    with open(os.path.join(covdir, name)) as handle:
        for line in handle:
            try:
                message = json.loads(line)
            except ValueError:
                continue
            if message.get("reason") == "compiler-artifact" and message.get("executable"):
                paths.append(message["executable"])
seen = set()
with open(os.path.join(covdir, "objects.txt"), "w") as out:
    for path in paths:
        if path not in seen:
            seen.add(path)
            out.write(path + "\n")
PY

"$llvm_profdata" merge -sparse "$covdir"/prof/*.profraw -o "$covdir/merged.profdata"
objs=()
while IFS= read -r file; do
  objs+=("-object" "$file")
done < "$covdir/objects.txt"
"$llvm_cov" export "${objs[@]}" -instr-profile="$covdir/merged.profdata" \
  --ignore-filename-regex='\.cargo|rustc|\.rustup' > "$covdir/export.json"

python3 - "$covdir/export.json" "$rust_lines" "$rust_branches" <<'PY'
import json, sys
document = json.load(open(sys.argv[1]))
min_lines = float(sys.argv[2])
min_branches = float(sys.argv[3])
by = {}
for entry in document["data"][0]["files"]:
    name = entry["filename"]
    if "/promptscope" not in name or "/tests/" in name:
        continue
    summary = entry["summary"]
    lines = summary["lines"]
    branches = summary["branches"]
    if "/analyzers/" in name:
        key = "analyzers"
    elif "promptscope-cli" in name:
        key = "cli"
    else:
        key = "core"
    row = by.setdefault(key, [0, 0, 0, 0])
    row[0] += lines["covered"]
    row[1] += lines["count"]
    row[2] += branches["covered"]
    row[3] += branches["count"]
total_lines = sum(row[0] for row in by.values())
all_lines = sum(row[1] for row in by.values())
total_branches = sum(row[2] for row in by.values())
all_branches = sum(row[3] for row in by.values())
for key in sorted(by):
    row = by[key]
    print("%-10s lines %4d/%4d %5.1f%%  branches %4d/%4d %5.1f%%" % (
        key, row[0], row[1], 100.0 * row[0] / max(1, row[1]),
        row[2], row[3], 100.0 * row[2] / max(1, row[3])))
line_pct = 100.0 * total_lines / max(1, all_lines)
branch_pct = 100.0 * total_branches / max(1, all_branches)
print("rust logic lines %.1f%% (floor %.0f%%), branches %.1f%% (floor %.0f%%)" % (
    line_pct, min_lines, branch_pct, min_branches))
if line_pct < min_lines or branch_pct < min_branches:
    sys.exit(1)
PY

cd "$root/go"
go vet ./...
go test ./... -coverprofile="$covdir/go.cov" > "$covdir/go.log" 2>&1 || {
  cat "$covdir/go.log"
  exit 1
}
total=$(go tool cover -func="$covdir/go.cov" | awk '/^total:/ {gsub("%", "", $3); print $3}')
echo "go statements ${total}% (floor ${go_statements}% on macOS; window tests skip elsewhere)"
if [ "$(uname -s)" = "Darwin" ]; then
  awk -v got="$total" -v floor="$go_statements" 'BEGIN { exit !(got >= floor) }' || {
    echo "go coverage below floor" >&2
    exit 1
  }
fi
