#!/usr/bin/env bash
# Test, build the darwin-arm64 CLI and updater, and optionally put them in the
# draft GitHub release of VERSION. To release, use scripts/release.sh X.Y.Z.
# Usage:
#   ./scripts/release-local.sh           # test and build into dist/
#   ./scripts/release-local.sh --publish # the same, then create or fill the draft
#   --tested                             # CI ran the tests on this commit (publish.yml)
set -euo pipefail
PUBLISH=0
TESTED=0
for arg in "$@"; do
  case "$arg" in
    --publish) PUBLISH=1 ;;
    --tested) TESTED=1 ;;
    *) echo "unknown argument: $arg" >&2; exit 2 ;;
  esac
done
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

if [[ "$TESTED" == 0 ]]; then
  echo "Testing updater (version ${VER})..."
  (cd go && go vet ./... && go test ./...)

  echo "Testing analyzer..."
  (cd rust && cargo fmt -p promptscope-core -p promptscope-cli -- --check)
  (cd rust && cargo clippy -p promptscope-core -p promptscope-cli --all-targets -- -D warnings)
  (cd rust && cargo test -p promptscope-core -p promptscope-cli)
fi

TARGET=aarch64-apple-darwin
is_arm64() { [[ "$(file "$1")" == *"Mach-O 64-bit executable arm64"* ]] && codesign --verify --strict "$1"; }

echo "Building CLI..."
# Panic messages carry source paths: keep this machine's folders out of the download.
RUSTFLAGS="--remap-path-prefix=$HOME=/build --remap-path-prefix=$ROOT=/build/promptscope" \
PROMPTSCOPE_RELEASE_VERSION="$VER" cargo build --manifest-path rust/Cargo.toml --release -p promptscope-cli --target "$TARGET"
CLI_BIN="rust/target/${TARGET}/release/promptscope"
cp "$CLI_BIN" "${OUTDIR}/${CLI_ASSET}"
chmod +x "${OUTDIR}/${CLI_ASSET}"

if LC_ALL=C grep -aqE "($HOME|$ROOT)/" "${OUTDIR}/${CLI_ASSET}"; then
  echo "the CLI contains paths of this machine" >&2
  exit 1
fi
is_arm64 "${OUTDIR}/${CLI_ASSET}" || { echo "the CLI is not a signed arm64 program" >&2; exit 1; }
# An Intel runner builds the files but cannot start them.
if [[ "$(uname -m)" == arm64 ]]; then
  printed="$("${OUTDIR}/${CLI_ASSET}" --version)"
  [[ "$printed" == "promptscope ${VER}" ]] || { echo "CLI printed '${printed}', expected 'promptscope ${VER}'" >&2; exit 1; }
  set +e
  "${OUTDIR}/${CLI_ASSET}" >/dev/null 2>&1
  cli_status=$?
  set -e
  [[ "$cli_status" -eq 2 ]] || { echo "CLI exit ${cli_status}, expected 2 (usage) for a missing command" >&2; exit 1; }
fi

echo "Building updater..."
UPDATER_ASSET="promptscope-update-v${VER}-darwin-arm64"
(cd go && GOOS=darwin GOARCH=arm64 CGO_ENABLED=0 go build -trimpath -ldflags "-s -w -X main.version=${VER}" -o "${OUTDIR}/${UPDATER_ASSET}" ./cmd/promptscope)
chmod +x "${OUTDIR}/${UPDATER_ASSET}"
is_arm64 "${OUTDIR}/${UPDATER_ASSET}" || { echo "the updater is not a signed arm64 program" >&2; exit 1; }
if [[ "$(uname -m)" == arm64 ]]; then
  printed_updater="$("${OUTDIR}/${UPDATER_ASSET}" --version)"
  [[ "$printed_updater" == "promptscope ${VER}" ]] || { echo "updater printed '${printed_updater}'" >&2; exit 1; }
fi

(
  cd "$OUTDIR"
  shasum -a 256 "$CLI_ASSET" "$UPDATER_ASSET" > SHA256SUMS
)
echo "Wrote ${OUTDIR}/${CLI_ASSET}"
cat "${OUTDIR}/SHA256SUMS"

NOTES_FILE="$(mktemp)"
# This version's part of the changelog, then how to get it.
awk -v v="## ${VER}" '$0 == v { on = 1; next } /^## / { on = 0 } on' CHANGELOG.md > "$NOTES_FILE"
if [[ "$PUBLISH" == 1 ]] && ! grep -q '[^[:space:]]' "$NOTES_FILE"; then
  echo "CHANGELOG.md has no '## ${VER}' section" >&2
  exit 1
fi
cat >> "$NOTES_FILE" <<'NOTES'

Install Promptscope (command and Promptscope.app, Apple silicon):
`curl -fsSL https://raw.githubusercontent.com/ngosangns/promptscope/main/install.sh | bash`

Already installed: run `promptscope update` (quit the app first). The app is not notarised by Apple; installing with the command above does not raise the macOS warning.
NOTES

if [[ "$PUBLISH" == 1 ]]; then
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
    gh release edit "$TAG" --notes-file "$NOTES_FILE"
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
