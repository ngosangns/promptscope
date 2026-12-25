#!/usr/bin/env bash
# Test, build the darwin-arm64 CLI, and optionally publish it.
# Usage:
#   ./scripts/release-local.sh           # build only
#   ./scripts/release-local.sh --publish # create/upload the GitHub release for VERSION
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

VER="$(tr -d '[:space:]' < VERSION)"
[[ "$VER" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "VERSION must be X.Y.Z, got '${VER}'" >&2; exit 1; }
if [[ "${GITHUB_REF_TYPE:-}" == "tag" && -n "${GITHUB_REF_NAME:-}" && "${GITHUB_REF_NAME}" != "v${VER}" ]]; then
  echo "tag ${GITHUB_REF_NAME} does not match VERSION ${VER}" >&2
  exit 1
fi

TAG="v${VER}"
CLI_ASSET="promptscope-v${VER}-darwin-arm64"
OUTDIR="${ROOT}/dist"
mkdir -p "$OUTDIR"

echo "Testing updater (version ${VER})..."
(cd go && go vet ./... && go test ./...)

echo "Testing analyzer..."
(cd rust && cargo fmt -p promptscope-core -p promptscope-cli -- --check)
(cd rust && cargo clippy -p promptscope-core -p promptscope-cli --all-targets -- -D warnings)
(cd rust && cargo test -p promptscope-core -p promptscope-cli)

echo "Building CLI..."
# Panic messages carry source paths: keep this machine's folders out of the download.
RUSTFLAGS="--remap-path-prefix=$HOME=/build --remap-path-prefix=$ROOT=/build/promptscope" \
PROMPTSCOPE_RELEASE_VERSION="$VER" cargo build --manifest-path rust/Cargo.toml --release -p promptscope-cli
CLI_BIN="rust/target/release/promptscope"
cp "$CLI_BIN" "${OUTDIR}/${CLI_ASSET}"
chmod +x "${OUTDIR}/${CLI_ASSET}"

if LC_ALL=C grep -aqE "($HOME|$ROOT)/" "${OUTDIR}/${CLI_ASSET}"; then
  echo "the CLI contains paths of this machine" >&2
  exit 1
fi
printed="$("${OUTDIR}/${CLI_ASSET}" --version)"
[[ "$printed" == "promptscope ${VER}" ]] || { echo "CLI printed '${printed}', expected 'promptscope ${VER}'" >&2; exit 1; }
set +e
"${OUTDIR}/${CLI_ASSET}" >/dev/null 2>&1
cli_status=$?
set -e
[[ "$cli_status" -eq 2 ]] || { echo "CLI exit ${cli_status}, expected 2 (usage) for a missing command" >&2; exit 1; }

echo "Building updater..."
UPDATER_ASSET="promptscope-update-v${VER}-darwin-arm64"
(cd go && go build -trimpath -ldflags "-s -w -X main.version=${VER}" -o "${OUTDIR}/${UPDATER_ASSET}" ./cmd/promptscope)
chmod +x "${OUTDIR}/${UPDATER_ASSET}"
printed_updater="$("${OUTDIR}/${UPDATER_ASSET}" --version)"
[[ "$printed_updater" == "promptscope ${VER}" ]] || { echo "updater printed '${printed_updater}'" >&2; exit 1; }

(
  cd "$OUTDIR"
  shasum -a 256 "$CLI_ASSET" "$UPDATER_ASSET" > SHA256SUMS
)
echo "Wrote ${OUTDIR}/${CLI_ASSET}"
cat "${OUTDIR}/SHA256SUMS"

NOTES_FILE="$(mktemp)"
cat > "$NOTES_FILE" <<NOTES
Promptscope ${TAG}

CLI that measures the prompt of Grok, Kiro, OMP, Pi, Devin, DSH, Claude Code, Codex, Cursor, and Qoder sessions on this machine. It never sends a session anywhere.

## CLI

\`\`\`bash
mkdir -p ~/.local/share/promptscope/bin ~/.local/bin
curl -fsSL -o ~/.local/share/promptscope/bin/promptscope-${VER} \\
  "https://github.com/ngosangns/promptscope/releases/download/${TAG}/${CLI_ASSET}"
curl -fsSL -o ~/.local/share/promptscope/bin/promptscope-update-${VER} \\
  "https://github.com/ngosangns/promptscope/releases/download/${TAG}/promptscope-update-v${VER}-darwin-arm64"
chmod 755 ~/.local/share/promptscope/bin/promptscope-${VER} ~/.local/share/promptscope/bin/promptscope-update-${VER}
ln -sfn ../share/promptscope/bin/promptscope-${VER} ~/.local/bin/promptscope
\`\`\`

After the first install, \`promptscope update\` downloads both assets, checks the GitHub digest, then swaps the symlink. A running copy keeps its old inode until the command is launched again.

## Asset

- CLI: \`${CLI_ASSET}\`
- Updater: \`promptscope-update-v${VER}-darwin-arm64\`
- Checksum: \`SHA256SUMS\` (\`shasum -a 256 -c SHA256SUMS\`)
NOTES

if [[ "${1:-}" == "--publish" ]]; then
  # A draft: ns-gpui's scripts/release-app.sh adds the window app and publishes it.
  if gh release view "$TAG" >/dev/null 2>&1; then
    if [[ "$(gh release view "$TAG" --json isDraft --jq .isDraft)" != true ]]; then
      echo "${TAG} is already published; release a new version instead" >&2
      exit 1
    fi
    echo "Release ${TAG} exists; uploading assets..."
    gh release upload "$TAG" \
      "${OUTDIR}/${CLI_ASSET}" \
      "${OUTDIR}/promptscope-update-v${VER}-darwin-arm64" \
      "${OUTDIR}/SHA256SUMS" \
      --clobber
    gh release edit "$TAG" --notes-file "$NOTES_FILE" || true
  else
    echo "Creating release ${TAG}..."
    gh release create "$TAG" \
      "${OUTDIR}/${CLI_ASSET}" \
      "${OUTDIR}/promptscope-update-v${VER}-darwin-arm64" \
      "${OUTDIR}/SHA256SUMS" \
      --draft \
      --target "$(git rev-parse HEAD)" \
      --title "promptscope ${TAG}" \
      --notes-file "$NOTES_FILE"
  fi
  echo "Draft ready: https://github.com/ngosangns/promptscope/releases/tag/${TAG}"
else
  echo "Dry build only. Pass --publish to create GitHub release ${TAG}."
fi
rm -f "$NOTES_FILE"
