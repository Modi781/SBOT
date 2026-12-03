#!/usr/bin/env bash
# Resource-budget smoke gate: cold start and idle RSS of the release daemon.
#
# Usage:
#   scripts/resource-budget.sh
#   ENFORCE=0 MAX_RSS_KB=90000 scripts/resource-budget.sh
#   SBOT_SKIP_BUILD=1 SBOT_PORT=19000 scripts/resource-budget.sh
#
# Environment:
#   SBOT_SKIP_BUILD=1   reuse an existing target/release/sbotd
#   SBOT_PORT           listen port (default 18787)
#   SBOT_BIN            binary path (default ${CARGO_TARGET_DIR:-target}/release/sbotd)
#   ENFORCE             enforce budgets (default 1); 0 only reports
#   MAX_START_MS        cold-start budget (default 2000)
#   MAX_RSS_KB          idle RSS budget in KiB (default 81920 = 80 MiB)
#
# Requires Linux /proc, cargo and curl. On other platforms it prints
# "unsupported" and exits 0 so the measurement can be skipped without failing
# a developer's build.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

if [[ "$(uname -s)" != "Linux" ]]; then
    echo "unsupported: resource budget measurement requires Linux /proc"
    exit 0
fi

command -v cargo >/dev/null 2>&1 || {
    echo "error: cargo is required" >&2
    exit 2
}
command -v curl >/dev/null 2>&1 || {
    echo "error: curl is required" >&2
    exit 2
}

PORT="${SBOT_PORT:-18787}"
BIN="${SBOT_BIN:-${CARGO_TARGET_DIR:-target}/release/sbotd}"
ENFORCE="${ENFORCE:-1}"
MAX_START_MS="${MAX_START_MS:-2000}"
MAX_RSS_KB="${MAX_RSS_KB:-81920}"

if [[ "${SBOT_SKIP_BUILD:-0}" != "1" ]]; then
    cargo build --release -p sbot-daemon
fi
if [[ ! -x "$BIN" ]]; then
    echo "error: daemon binary not found or not executable: $BIN" >&2
    exit 2
fi

TMP_DIR="$(mktemp -d)"
PID=""
cleanup() {
    if [[ -n "$PID" ]] && kill -0 "$PID" 2>/dev/null; then
        kill "$PID" 2>/dev/null || true
        wait "$PID" 2>/dev/null || true
    fi
    rm -rf "$TMP_DIR"
}
trap cleanup EXIT INT TERM

DATA_DIR="$TMP_DIR/data"
WORKSPACE_DIR="$TMP_DIR/ws"
mkdir -p "$DATA_DIR" "$WORKSPACE_DIR"
LOG="$TMP_DIR/daemon.log"

START_MS="$(date +%s%3N)"
"$BIN" \
    --mock \
    --bind "127.0.0.1:$PORT" \
    --data-dir "$DATA_DIR" \
    --workspace-root "$WORKSPACE_DIR" \
    --no-unix-socket \
    >"$LOG" 2>&1 &
PID=$!

STARTUP_MS=""
DEADLINE_MS=$((START_MS + 10000))
while (( $(date +%s%3N) < DEADLINE_MS )); do
    if curl -fsS --max-time 1 "http://127.0.0.1:$PORT/health" >/dev/null 2>&1; then
        STARTUP_MS=$(( $(date +%s%3N) - START_MS ))
        break
    fi
    if ! kill -0 "$PID" 2>/dev/null; then
        echo "error: daemon exited before becoming healthy" >&2
        cat "$LOG" >&2 || true
        exit 1
    fi
    sleep 0.05
done

if [[ -z "$STARTUP_MS" ]]; then
    echo "error: daemon did not become healthy within 10s on port $PORT" >&2
    cat "$LOG" >&2 || true
    exit 1
fi

RSS_KB="$(awk '/^VmRSS:/ { print $2 }' "/proc/$PID/status" 2>/dev/null || true)"
if [[ -z "$RSS_KB" ]]; then
    echo "error: could not read VmRSS from /proc/$PID/status" >&2
    exit 1
fi

printf '{"startup_ms":%s,"rss_kb":%s,"port":%s}\n' "$STARTUP_MS" "$RSS_KB" "$PORT"

if [[ "$ENFORCE" != "1" ]]; then
    echo "SKIP enforcement (ENFORCE=$ENFORCE)"
    exit 0
fi

STATUS=0
if (( STARTUP_MS > MAX_START_MS )); then
    echo "FAIL startup_ms=$STARTUP_MS exceeds MAX_START_MS=$MAX_START_MS"
    STATUS=1
fi
if (( RSS_KB > MAX_RSS_KB )); then
    echo "FAIL rss_kb=$RSS_KB exceeds MAX_RSS_KB=$MAX_RSS_KB"
    STATUS=1
fi
if (( STATUS == 0 )); then
    echo "PASS startup_ms<=$MAX_START_MS rss_kb<=$MAX_RSS_KB"
else
    exit 1
fi
