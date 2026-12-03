#!/usr/bin/env bash
# Critical-path coverage gate (M1-O1).
#
# Critical path: sbot-domain, sbot-store, sbot-policy, sbot-model,
# sbot-protocol and sbot-engine. These crates own the state machines,
# persistence, policy decisions, model gateway contract, wire protocol and
# orchestration. The gate requires >= 70% line coverage over their files.
#
# Excluded from the gate (they have dedicated suites and are mostly adapters):
#   sbot-tools, sbot-channels, sbot-server, sbot-client, sbot-daemon,
#   sbot-relay, sbot-watchdog, sbot-memory, apps/, packages/, xtask/
# `--ignore-filename-regex` also keeps registry/toolchain sources out of the
# report. The package list is explicit so engine-only dependencies are not
# measured by accident.
#
# Usage:
#   scripts/coverage.sh
#   COVERAGE_MIN_LINES=75 scripts/coverage.sh
#
# Environment:
#   COVERAGE_MIN_LINES  minimum line coverage percentage (default 70)
#   COVERAGE_VERBOSE=1  forward extra llvm-cov output (--show-missing-lines etc.)
#
# Requirements:
#   rustup component add llvm-tools-preview
#   cargo install cargo-llvm-cov

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

THRESHOLD="${COVERAGE_MIN_LINES:-70}"

command -v cargo >/dev/null 2>&1 || {
    echo "error: cargo is required" >&2
    exit 2
}

if ! cargo llvm-cov --version >/dev/null 2>&1; then
    echo "error: cargo-llvm-cov is not installed" >&2
    echo "install: rustup component add llvm-tools-preview && cargo install cargo-llvm-cov" >&2
    exit 2
fi

if command -v rustup >/dev/null 2>&1; then
    if ! rustup component list --installed 2>/dev/null | grep -q '^llvm-tools'; then
        echo "error: the llvm-tools-preview component is not installed" >&2
        echo "install: rustup component add llvm-tools-preview" >&2
        exit 2
    fi
fi

PACKAGES=(
    sbot-domain
    sbot-store
    sbot-policy
    sbot-model
    sbot-protocol
    sbot-engine
)

PACKAGE_ARGS=()
for package in "${PACKAGES[@]}"; do
    PACKAGE_ARGS+=(-p "$package")
done

EXCLUDE_REGEX='(^|/)(apps|packages|xtask)/'
EXCLUDE_REGEX+='|/crates/sbot-(tools|channels|server|client|daemon|relay|watchdog|memory)/'
EXCLUDE_REGEX+='|/\.cargo/registry/|/rustlib/'

echo "coverage: critical path = ${PACKAGES[*]}"
echo "coverage: minimum line coverage = ${THRESHOLD}%"
echo "coverage: excluded adapters = sbot-tools, sbot-channels, sbot-server, sbot-client,"
echo "coverage:                     sbot-daemon, sbot-relay, sbot-watchdog, sbot-memory,"
echo "coverage:                     apps/, packages/, xtask/"

EXTRA_ARGS=()
if [[ "${COVERAGE_VERBOSE:-0}" == "1" ]]; then
    EXTRA_ARGS+=(--show-missing-lines)
fi

set +e
cargo llvm-cov \
    "${PACKAGE_ARGS[@]}" \
    --all-targets \
    --ignore-filename-regex "$EXCLUDE_REGEX" \
    --fail-under-lines "$THRESHOLD" \
    "${EXTRA_ARGS[@]}"
status=$?
set -e

if [[ $status -ne 0 ]]; then
    echo "coverage: FAIL — llvm-cov exited with status ${status}; line coverage must be >= ${THRESHOLD}% (see summary above)" >&2
    echo "coverage: add focused tests for uncovered critical-path code; do not lower the threshold" >&2
    exit "$status"
fi

echo "coverage: PASS — critical-path line coverage >= ${THRESHOLD}%"
