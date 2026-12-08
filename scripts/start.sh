#!/usr/bin/env bash
# Start SBOT from source: build the daemon, the shared NSH app (phone page and
# desktop bundle), and the GPUI desktop shell, then run `sbotd` and open the
# desktop window.
#
# State lives under .dev/ (gitignored):
#   .dev/data       SQLite, local.token and the daemon log
#   .dev/workspace  workspace root tools may read/write
# Override with SBOT_DATA_DIR and SBOT_WORKSPACE_ROOT.
#
# Phone access:
#   scripts/start.sh --tunnel
#   Then open the desktop "远程配对" screen and scan the QR code.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT_WIN=""
case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*) ROOT_WIN="$(cygpath -w "$ROOT" 2>/dev/null || printf '%s' "$ROOT")" ;;
esac
DEV_DIR="${SBOT_DEV_DIR:-$ROOT/.dev}"
DATA_DIR="${SBOT_DATA_DIR:-$DEV_DIR/data}"
WORKSPACE_ROOT="${SBOT_WORKSPACE_ROOT:-$DEV_DIR/workspace}"
LOG_FILE="$DEV_DIR/sbotd.log"
MOBILE_DIST="$ROOT/apps/mobile/dist"
DESKTOP_ASSETS="$ROOT/apps/desktop/assets"

usage() {
  cat <<'EOF'
Usage: scripts/start.sh [options]

  --release        Build and run release binaries (default: debug).
  --tunnel         Start a Cloudflare Quick Tunnel for phone access.
  --no-mock        Use the configured model providers instead of mock/echo.
  --port <port>    Daemon listen port (default: 8787, or SBOT_PORT).
  --no-build       Skip builds and run the existing binaries/bundles.
  --no-web         Skip the mobile web bundle served at /m/.
  --no-desktop     Start the daemon only; no desktop window.
  --keep-daemon    Leave sbotd running when the desktop window closes.
  -h, --help       Show this help.
EOF
}

PROFILE=debug
RELEASE=0
TUNNEL=0
MOCK=1
PORT="${SBOT_PORT:-8787}"
BUILD=1
WEB=1
DESKTOP=1
KEEP_DAEMON=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --release) RELEASE=1; PROFILE=release; shift ;;
    --tunnel) TUNNEL=1; shift ;;
    --no-mock) MOCK=0; shift ;;
    --port) PORT="${2:?--port needs a value}"; shift 2 ;;
    --port=*) PORT="${1#*=}"; shift ;;
    --no-build) BUILD=0; shift ;;
    --no-web) WEB=0; shift ;;
    --no-desktop) DESKTOP=0; shift ;;
    --keep-daemon) KEEP_DAEMON=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "error: unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
done

if [[ ! "$PORT" =~ ^[0-9]{1,5}$ ]] || ((10#$PORT < 1 || 10#$PORT > 65535)); then
  echo "error: invalid port: $PORT" >&2
  exit 2
fi
PORT="$((10#$PORT))"

if [[ $MOCK -eq 1 ]]; then
  echo "==> mock mode: model providers are disabled; rerun with --no-mock to use OpenCode Go"
fi

# NSH is only needed for the app bundle builds. Resolution order matches the
# other scripts: $NSH_BIN, `nsh` on PATH, the Windows per-user install, then
# the pinned development install used on Linux CI.
resolve_nsh() {
  if [[ -n "${NSH_BIN:-}" ]]; then
    printf '%s\n' "$NSH_BIN"
    return 0
  fi
  if command -v nsh >/dev/null 2>&1; then
    command -v nsh
    return 0
  fi
  local win_nsh
  if [[ -n "${LOCALAPPDATA:-}" ]]; then
    win_nsh="$(cygpath -u "$LOCALAPPDATA" 2>/dev/null || printf '%s' "$LOCALAPPDATA")/nsh/bin/nsh.exe"
    if [[ -x "$win_nsh" ]]; then
      printf '%s\n' "$win_nsh"
      return 0
    fi
  fi
  if [[ -x "$HOME/AppData/Local/nsh/bin/nsh.exe" ]]; then
    printf '%s\n' "$HOME/AppData/Local/nsh/bin/nsh.exe"
    return 0
  fi
  if [[ -x /tmp/sbot-nsh/dist/bin/nsh ]]; then
    printf '%s\n' /tmp/sbot-nsh/dist/bin/nsh
    return 0
  fi
  return 1
}

# Native Windows binaries must receive Windows paths in environment variables;
# MSYS converts command-line arguments but not the environment.
to_native_path() {
  case "$(uname -s)" in
    MINGW*|MSYS*|CYGWIN*) cygpath -w "$1" ;;
    *) printf '%s\n' "$1" ;;
  esac
}

# Stop daemon and desktop instances started from this checkout. Running
# binaries lock their executable files on Windows and also keep the daemon
# port busy, so they must be gone before building or launching a new run.
stop_existing_instances() {
  local stopped=0
  case "$(uname -s)" in
    MINGW*|MSYS*|CYGWIN*)
      local winpid command
      while IFS=$'\t' read -r winpid command; do
        case "$command" in
          *sbotd*|*sbot-desktop*) ;;
          *) continue ;;
        esac
        if [[ "$command" != *"/target/"* && "$command" != *"\\target\\"* ]]; then
          continue
        fi
        if [[ "$command" == *"$ROOT"* ]] || [[ -n "$ROOT_WIN" && "$command" == *"$ROOT_WIN"* ]]; then
          echo "==> stopping old SBOT instance (pid $winpid)"
          taskkill //T //F //PID "$winpid" >/dev/null 2>&1 || true
          stopped=1
        fi
      done < <(ps -W 2>/dev/null | awk 'NF >= 8 { winpid=$4; cmd=$8; for (i=9;i<=NF;i++) cmd=cmd" "$i; print winpid "\t" cmd }')
      ;;
    *)
      local pid args
      while read -r pid args; do
        case "$args" in
          "$ROOT"/target/*/sbotd*|"$ROOT"/apps/desktop/target/*/sbot-desktop*) ;;
          *) continue ;;
        esac
        echo "==> stopping old SBOT instance (pid $pid)"
        if command -v pgrep >/dev/null 2>&1; then
          local child
          for child in $(pgrep -P "$pid" 2>/dev/null || true); do
            kill "$child" 2>/dev/null || true
          done
        fi
        kill "$pid" 2>/dev/null || true
        stopped=1
      done < <(ps -eo pid=,args= 2>/dev/null)
      ;;
  esac

  if [[ $stopped -eq 1 ]]; then
    # Let the OS release executable handles before cargo tries to relink.
    for _ in $(seq 1 20); do
      if command -v curl >/dev/null 2>&1 &&
        ! curl -fsS --max-time 1 "http://127.0.0.1:$PORT/health" >/dev/null 2>&1; then
        break
      fi
      sleep 0.1
    done
    sleep 0.3
  fi
}

case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*) EXE_SUFFIX=".exe" ;;
  *) EXE_SUFFIX="" ;;
esac
DAEMON_BIN="$ROOT/target/$PROFILE/sbotd$EXE_SUFFIX"
DESKTOP_BIN="$ROOT/apps/desktop/target/$PROFILE/sbot-desktop$EXE_SUFFIX"

stop_existing_instances

if [[ $BUILD -eq 1 ]]; then
  if [[ $WEB -eq 1 || $DESKTOP -eq 1 ]]; then
    NSH="$(resolve_nsh)" || {
      echo "error: nsh not found; set NSH_BIN or add nsh to PATH" >&2
      echo "       Windows: powershell -c \"irm https://nsh.dev/install.ps1 | iex\"" >&2
      exit 1
    }
  fi

  cargo_args=()
  if [[ $RELEASE -eq 1 ]]; then
    cargo_args+=(--release)
  fi

  echo "==> building sbotd ($PROFILE)"
  cargo build -p sbot-daemon --bin sbotd ${cargo_args[@]+"${cargo_args[@]}"}

  if [[ ! -d "$ROOT/apps/mobile/node_modules/marked" ]]; then
    echo "==> installing mobile app dependencies (npm ci)"
    (cd "$ROOT/apps/mobile" && npm ci --no-audit --no-fund)
  fi

  if [[ $WEB -eq 1 ]]; then
    echo "==> building the /m/ mobile web bundle"
    "$ROOT/scripts/build-mobile-web.sh" "$NSH"
  fi

  if [[ $DESKTOP -eq 1 ]]; then
    echo "==> building the GPUI desktop shell ($PROFILE)"
    if [[ "$(uname -s)" == "Linux" ]]; then
      # build-desktop.sh also creates the .syslib link names needed by the
      # Linux GPUI backend.
      "$ROOT/scripts/build-desktop.sh" "$NSH" ${cargo_args[@]+"${cargo_args[@]}"}
    else
      "$NSH" build "$ROOT/apps/mobile/App.tsx" --release -o "$DESKTOP_ASSETS"
      cargo build --manifest-path "$ROOT/apps/desktop/Cargo.toml" \
        ${cargo_args[@]+"${cargo_args[@]}"}
    fi
  fi
fi

[[ -x "$DAEMON_BIN" ]] || {
  echo "error: $DAEMON_BIN is missing; rerun without --no-build" >&2
  exit 1
}
if [[ $DESKTOP -eq 1 && ! -x "$DESKTOP_BIN" ]]; then
  echo "error: $DESKTOP_BIN is missing; rerun without --no-build" >&2
  exit 1
fi
if [[ $WEB -eq 1 && ! -f "$MOBILE_DIST/index.html" ]]; then
  echo "error: $MOBILE_DIST/index.html is missing; rerun without --no-web/--no-build" >&2
  exit 1
fi
if [[ $DESKTOP -eq 1 && ! -f "$DESKTOP_ASSETS/bundle.js" ]]; then
  echo "error: $DESKTOP_ASSETS/bundle.js is missing; rerun without --no-build" >&2
  exit 1
fi

BASE="http://127.0.0.1:$PORT"

# Refuse to start a second daemon on the same port: it would fail to bind and
# the desktop would silently attach to the older instance anyway.
if curl -fsS --max-time 1 "$BASE/health" >/dev/null 2>&1; then
  echo "error: something is already listening on $BASE" >&2
  echo "       stop the running sbotd, or rerun with --port <port>" >&2
  exit 1
fi

mkdir -p "$DATA_DIR" "$WORKSPACE_ROOT" "$DEV_DIR"
LOG_OFFSET=0
if [[ -f "$LOG_FILE" ]]; then
  LOG_OFFSET="$(wc -c <"$LOG_FILE")"
fi
printf '\n=== sbotd start %s ===\n' "$(date -u '+%Y-%m-%dT%H:%M:%SZ')" >>"$LOG_FILE"

daemon_args=(
  --bind "127.0.0.1:$PORT"
  --data-dir "$DATA_DIR"
  --workspace-root "$WORKSPACE_ROOT"
)
[[ $MOCK -eq 1 ]] && daemon_args+=(--mock)
[[ $TUNNEL -eq 1 ]] && daemon_args+=(--tunnel)
[[ $WEB -eq 1 ]] && daemon_args+=(--mobile-web-dir "$MOBILE_DIST")

DAEMON_PID=""
CLEANED=0
# Stop sbotd together with any tunnel child. On Windows the tunnel is a native
# child process; terminating only the daemon would leave the public tunnel
# running. On Unix, kill children first because they are reparented once the
# daemon exits.
stop_daemon() {
  case "$(uname -s)" in
    MINGW*|MSYS*|CYGWIN*)
      local winpid
      winpid="$(ps -W 2>/dev/null | awk -v pid="$DAEMON_PID" '$1 == pid { print $4; exit }')"
      if [[ -n "$winpid" ]]; then
        taskkill //T //F //PID "$winpid" >/dev/null 2>&1 || true
      else
        kill "$DAEMON_PID" 2>/dev/null || true
      fi
      ;;
    *)
      if command -v pgrep >/dev/null 2>&1; then
        for child in $(pgrep -P "$DAEMON_PID" 2>/dev/null || true); do
          kill "$child" 2>/dev/null || true
        done
      fi
      kill "$DAEMON_PID" 2>/dev/null || true
      ;;
  esac
}
cleanup() {
  # A second signal can arrive while this runs (notably on Windows, where an
  # interrupt reaches the whole console group); make cleanup idempotent and
  # remove the traps so the pending signal cannot abort it with a bare exit.
  [[ $CLEANED -eq 0 ]] || return 0
  CLEANED=1
  trap - INT TERM EXIT
  [[ -n "$DAEMON_PID" ]] || return 0
  if ! kill -0 "$DAEMON_PID" 2>/dev/null; then
    return 0
  fi
  if [[ $KEEP_DAEMON -eq 1 ]]; then
    echo "sbotd is still running (pid $DAEMON_PID); stop it with: kill $DAEMON_PID"
    return 0
  fi
  stop_daemon
  for _ in $(seq 1 20); do
    kill -0 "$DAEMON_PID" 2>/dev/null || break
    sleep 0.1
  done
  kill -9 "$DAEMON_PID" 2>/dev/null || true
  wait "$DAEMON_PID" 2>/dev/null || true
}
signal_exit() {
  cleanup
  exit "$1"
}
trap cleanup EXIT
trap 'signal_exit 130' INT
trap 'signal_exit 143' TERM

echo "==> starting sbotd (log: $LOG_FILE)"
"$DAEMON_BIN" "${daemon_args[@]}" >>"$LOG_FILE" 2>&1 &
DAEMON_PID=$!

ready=0
for _ in $(seq 1 120); do
  if ! kill -0 "$DAEMON_PID" 2>/dev/null; then
    echo "error: sbotd exited during startup" >&2
    tail -n 40 "$LOG_FILE" >&2 || true
    exit 1
  fi
  if command -v curl >/dev/null 2>&1; then
    if curl -fsS --max-time 1 "$BASE/health" >/dev/null 2>&1; then
      ready=1
      break
    fi
  else
    # curl is not guaranteed on minimal images; the token file is written
    # before the HTTP listener, so a short fixed wait is the fallback.
    sleep 2
    ready=1
    break
  fi
  sleep 0.5
done

if [[ $ready -ne 1 ]]; then
  echo "error: sbotd did not become healthy within 60s" >&2
  tail -n 40 "$LOG_FILE" >&2 || true
  exit 1
fi

TUNNEL_URL=""
if [[ $TUNNEL -eq 1 ]]; then
  # Only inspect this run's log lines: an older run may have left a now-dead
  # trycloudflare URL in the same file.
  TUNNEL_URL="$(tail -c +$((LOG_OFFSET + 1)) "$LOG_FILE" | grep -o 'https://[A-Za-z0-9][A-Za-z0-9.-]*\.trycloudflare\.com' | tail -n 1 || true)"
fi

echo
echo "SBOT is running"
echo "  daemon  : $BASE"
if [[ $WEB -eq 1 ]]; then
  echo "  mobile  : $BASE/m/"
fi
if [[ -n "$TUNNEL_URL" ]]; then
  echo "  remote  : $TUNNEL_URL/m/"
  echo "  phone   : scan the QR code on the desktop 远程配对 screen"
elif [[ $TUNNEL -eq 1 ]]; then
  echo "  remote  : tunnel URL not found in the log yet (see $LOG_FILE)"
fi
echo "  data    : $DATA_DIR"
if [[ $MOCK -eq 1 ]]; then
  echo "  model   : mock/echo (rerun with --no-mock for real providers)"
else
  echo "  model   : configured providers"
fi
echo "  log     : $LOG_FILE"
echo

if [[ $DESKTOP -eq 1 ]]; then
  echo "==> opening the desktop window"
  export SBOT_DESKTOP_URL="$BASE"
  export SBOT_DATA_DIR="$(to_native_path "$DATA_DIR")"
  export SBOT_NSH_BUNDLE="$(to_native_path "$DESKTOP_ASSETS/bundle.js")"
  desktop_status=0
  "$DESKTOP_BIN" || desktop_status=$?
  if [[ $desktop_status -ne 0 ]]; then
    echo "desktop exited with status $desktop_status" >&2
    exit "$desktop_status"
  fi
else
  echo "==> daemon only; press Ctrl+C to stop"
  # Poll instead of blocking in `wait`: on Windows/MSYS a native child wait
  # does not let bash run the signal traps above.
  while kill -0 "$DAEMON_PID" 2>/dev/null; do
    sleep 1
  done
  daemon_status=0
  wait "$DAEMON_PID" || daemon_status=$?
  if [[ $daemon_status -ne 0 ]]; then
    echo "sbotd exited with status $daemon_status" >&2
    tail -n 20 "$LOG_FILE" >&2 || true
    exit "$daemon_status"
  fi
fi
