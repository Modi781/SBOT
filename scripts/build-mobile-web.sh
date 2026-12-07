#!/usr/bin/env bash
# Build the NSH mobile web bundle served at /m/.
#
# NSH resolution order: $1 or $NSH_BIN, `nsh` on PATH, then the pinned local
# development install at /tmp/sbot-nsh/dist/bin/nsh.
#
# Output: apps/mobile/dist (index.html plus content-hashed assets). The
# precompressed .gz/.br siblings NSH emits are removed because the daemon
# serves the plain files and does not negotiate content encodings.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_DIR="$ROOT/apps/mobile"
OUT_ROOT="$APP_DIR/.nsh/out"
DIST="$APP_DIR/dist"

resolve_nsh() {
  if [[ -n "${1:-}" ]]; then
    printf '%s\n' "$1"
    return 0
  fi
  if [[ -n "${NSH_BIN:-}" ]]; then
    printf '%s\n' "$NSH_BIN"
    return 0
  fi
  if command -v nsh >/dev/null 2>&1; then
    command -v nsh
    return 0
  fi
  if [[ -x /tmp/sbot-nsh/dist/bin/nsh ]]; then
    printf '%s\n' /tmp/sbot-nsh/dist/bin/nsh
    return 0
  fi
  return 1
}

NSH="$(resolve_nsh "${1:-}")" || {
  echo "error: nsh not found; pass it as the first argument, set NSH_BIN, or add it to PATH" >&2
  exit 1
}

if [[ ! -f "$APP_DIR/nsh.json" ]]; then
  echo "error: $APP_DIR/nsh.json is missing" >&2
  exit 1
fi

# nsh resolves bare imports from apps/mobile/node_modules.
if [[ ! -d "$APP_DIR/node_modules/marked" ]]; then
  echo "==> installing app dependencies (npm ci)"
  (cd "$APP_DIR" && npm ci --no-audit --no-fund)
fi

if command -v node >/dev/null 2>&1; then
  node "$ROOT/scripts/gen-nsh-theme.mjs" >/dev/null
fi

echo "nsh: $NSH"
(
  cd "$APP_DIR"
  "$NSH" package --target web
)

# `nsh package` names the output directory after the app; find the directory
# that actually contains index.html rather than assuming a slug.
SOURCE=""
for candidate in "$OUT_ROOT/mobile" "$OUT_ROOT/sbot-mobile" "$OUT_ROOT/sbot"; do
  if [[ -f "$candidate/index.html" ]]; then
    SOURCE="$candidate"
    break
  fi
done
if [[ -z "$SOURCE" ]]; then
  SOURCE="$(find "$OUT_ROOT" -maxdepth 2 -name index.html -printf '%h\n' 2>/dev/null | head -n 1)"
fi
if [[ -z "$SOURCE" || ! -f "$SOURCE/index.html" ]]; then
  echo "error: nsh package did not produce an index.html under $OUT_ROOT" >&2
  exit 1
fi

rm -rf "$DIST"
mkdir -p "$DIST"
cp -a "$SOURCE"/. "$DIST"/

# The daemon returns plain files; precompressed duplicates would only bloat
# the image.
find "$DIST" -type f \( -name '*.gz' -o -name '*.br' \) -delete

if [[ ! -s "$DIST/index.html" ]]; then
  echo "error: $DIST/index.html is empty" >&2
  exit 1
fi

echo "mobile web bundle: $DIST"
echo "serve with: sbotd --mobile-web-dir $DIST"
