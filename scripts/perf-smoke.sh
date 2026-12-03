#!/usr/bin/env bash
# Performance smoke gate: 100k event replay plus the xtask load-bench scenarios.
#
# Usage:
#   scripts/perf-smoke.sh
#   SBOT_SKIP_BUILD=1 scripts/perf-smoke.sh
#   SBOT_EVENTS=10000 SBOT_TRIGGERS=200 scripts/perf-smoke.sh
#
# Environment:
#   SBOT_SKIP_BUILD=1   reuse an existing target/release/xtask
#   SBOT_XTASK_BIN      xtask binary path (default ${CARGO_TARGET_DIR:-target}/release/xtask)
#   SBOT_EVENTS         replay-bench event count (default 100000)
#   SBOT_RUNS           concurrent runs (default 4)
#   SBOT_TRIGGERS       inbound triggers (default 1000)
#   MAX_RUNS_MS         concurrent-run budget (default 10000, xtask)
#   MAX_TRIGGERS_MS     inbound-trigger budget (default 60000, xtask)
#   MAX_APPROVAL_MS     approval end-to-end budget (default 5000, xtask)
#
# load-bench always runs with --enforce: a missed budget exits nonzero. The
# budgets are deliberately generous; see docs/tech/PERFORMANCE.md.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

command -v cargo >/dev/null 2>&1 || {
    echo "error: cargo is required" >&2
    exit 2
}

BIN="${SBOT_XTASK_BIN:-${CARGO_TARGET_DIR:-target}/release/xtask}"
EVENTS="${SBOT_EVENTS:-100000}"
RUNS="${SBOT_RUNS:-4}"
TRIGGERS="${SBOT_TRIGGERS:-1000}"

if [[ "${SBOT_SKIP_BUILD:-0}" != "1" ]]; then
    cargo build --release -p xtask
fi
if [[ ! -x "$BIN" ]]; then
    echo "error: xtask binary not found or not executable: $BIN" >&2
    echo "hint: run without SBOT_SKIP_BUILD or set SBOT_XTASK_BIN" >&2
    exit 2
fi

echo "perf-smoke: replay-bench (${EVENTS} events)"
"$BIN" replay-bench --events "$EVENTS"

echo "perf-smoke: load-bench (${RUNS} runs, ${TRIGGERS} triggers)"
"$BIN" load-bench --runs "$RUNS" --triggers "$TRIGGERS" --enforce

echo "perf-smoke: PASS"
