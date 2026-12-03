#!/bin/sh
# SBOT uninstaller.
#
# Stops and removes the per-user service and installed binaries. The config
# directory and data directory are kept unless --purge is given explicitly.

set -eu

usage() {
    cat <<'EOF'
Usage: packaging/uninstall.sh [options]

Options:
  --prefix <dir>      Prefix containing bin/sbot and bin/sbotd
                      (default: ~/.local)
  --data-dir <dir>    Data directory (default: ~/.local/share/sbot)
  --config-dir <dir>  Config directory
                      (default: $XDG_CONFIG_HOME/sbot or ~/.config/sbot)
  --purge             Also delete the config and data directories.
                      The workspace directory is never deleted.
  --dry-run           Print the actions without changing anything
  -h, --help          Show this help

Without --purge, only the service unit/agent and the two binaries are removed.
EOF
}

say() {
    printf '%s\n' "$*"
}

warn() {
    printf 'warning: %s\n' "$*" >&2
}

fail() {
    printf 'error: %s\n' "$*" >&2
    exit 1
}

normalize_path() {
    # Expand a leading ~/ , strip trailing slashes, and make relative paths
    # absolute.
    path=$1
    case "$path" in
        "~") path=$HOME ;;
        "~/"*) path="$HOME/${path#\~/}" ;;
    esac
    path=$(printf '%s\n' "$path" | sed 's|//*|/|g')
    while [ "$path" != "/" ] && [ "${path%/}" != "$path" ]; do
        path=${path%/}
    done
    case "$path" in
        /*) printf '%s\n' "$path" ;;
        *) printf '%s\n' "$(pwd)/$path" ;;
    esac
}

run() {
    if [ "$DRY_RUN" -eq 1 ]; then
        printf '+ %s\n' "$*"
    else
        "$@"
    fi
}

assert_safe_to_purge() {
    case "$1" in
        ""|"/"|"$HOME")
            fail "refusing to purge unsafe path: '$1'"
            ;;
        *"/../"*|*"/.."|*"/./"*|*"/.")
            fail "refusing to purge a path containing . or ..: '$1'"
            ;;
    esac
    # Refuse top-level system directories such as /tmp, /home, /usr, /var.
    # A legitimate SBOT data/config directory has at least two components.
    case "${1#/}" in
        */*) ;;
        *) fail "refusing to purge top-level directory: '$1'" ;;
    esac
}

PREFIX="$HOME/.local"
DATA_DIR="$HOME/.local/share/sbot"
CONFIG_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/sbot"
PURGE=0
DRY_RUN=0

while [ $# -gt 0 ]; do
    case "$1" in
        --prefix)
            [ $# -ge 2 ] || fail "--prefix requires a directory argument"
            PREFIX=$2
            shift 2
            ;;
        --prefix=*)
            PREFIX=${1#*=}
            shift
            ;;
        --data-dir)
            [ $# -ge 2 ] || fail "--data-dir requires a directory argument"
            DATA_DIR=$2
            shift 2
            ;;
        --data-dir=*)
            DATA_DIR=${1#*=}
            shift
            ;;
        --config-dir)
            [ $# -ge 2 ] || fail "--config-dir requires a directory argument"
            CONFIG_DIR=$2
            shift 2
            ;;
        --config-dir=*)
            CONFIG_DIR=${1#*=}
            shift
            ;;
        --purge)
            PURGE=1
            shift
            ;;
        --dry-run)
            DRY_RUN=1
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            fail "unknown option: $1 (use --help)"
            ;;
    esac
done

[ -n "$PREFIX" ] || fail "--prefix must not be empty"
[ -n "$DATA_DIR" ] || fail "--data-dir must not be empty"
[ -n "$CONFIG_DIR" ] || fail "--config-dir must not be empty"

PREFIX=$(normalize_path "$PREFIX")
DATA_DIR=$(normalize_path "$DATA_DIR")
CONFIG_DIR=$(normalize_path "$CONFIG_DIR")

BIN_DIR="$PREFIX/bin"
UNIT_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
UNIT_FILE="$UNIT_DIR/sbotd.service"
PLIST="$HOME/Library/LaunchAgents/dev.sbot.sbotd.plist"

say "SBOT uninstaller"
say "  binaries: $BIN_DIR"
say "  config:   $CONFIG_DIR"
say "  data:     $DATA_DIR"
if [ "$DRY_RUN" -eq 1 ]; then
    say "  mode:     dry-run (no changes)"
fi

case "$(uname -s)" in
    Linux)
        if command -v systemctl >/dev/null 2>&1 && { [ -e "$UNIT_FILE" ] || [ -L "$UNIT_FILE" ] || [ "$DRY_RUN" -eq 1 ]; }; then
            say "Stopping and disabling systemd user service"
            if [ "$DRY_RUN" -eq 1 ]; then
                printf '+ systemctl --user disable --now sbotd\n'
            else
                systemctl --user disable --now sbotd >/dev/null 2>&1 || true
            fi
        fi
        if [ -e "$UNIT_FILE" ] || [ -L "$UNIT_FILE" ]; then
            run rm -f "$UNIT_FILE"
            if [ "$DRY_RUN" -eq 1 ]; then
                printf '+ systemctl --user daemon-reload\n'
            else
                systemctl --user daemon-reload >/dev/null 2>&1 || true
            fi
        fi
        ;;
    Darwin)
        if [ -e "$PLIST" ] || [ -L "$PLIST" ] || [ "$DRY_RUN" -eq 1 ]; then
            domain="gui/$(id -u)"
            say "Stopping and unloading launchd user agent"
            if [ "$DRY_RUN" -eq 1 ]; then
                printf '+ launchctl bootout %s %s\n' "$domain" "$PLIST"
                printf '+ launchctl disable %s/dev.sbot.sbotd\n' "$domain"
                printf '+ rm -f %s\n' "$PLIST"
            else
                launchctl bootout "$domain" "$PLIST" >/dev/null 2>&1 || true
                launchctl disable "$domain/dev.sbot.sbotd" >/dev/null 2>&1 || true
                rm -f "$PLIST"
            fi
        fi
        ;;
esac

if [ -e "$BIN_DIR/sbot" ] || [ -L "$BIN_DIR/sbot" ] || [ -e "$BIN_DIR/sbotd" ] || [ -L "$BIN_DIR/sbotd" ]; then
    say "Removing installed binaries"
    run rm -f "$BIN_DIR/sbot" "$BIN_DIR/sbotd"
else
    say "Installed binaries not found in $BIN_DIR (skipping)"
fi

if [ "$PURGE" -eq 1 ]; then
    assert_safe_to_purge "$DATA_DIR"
    assert_safe_to_purge "$CONFIG_DIR"
    say "Purging config and data"
    run rm -rf "$DATA_DIR" "$CONFIG_DIR"
else
    say "Keeping config and data (pass --purge to delete them):"
    say "  $CONFIG_DIR"
    say "  $DATA_DIR"
fi

say ""
say "Uninstall complete."
if [ "$PURGE" -ne 1 ]; then
    say "Backups, the local token, and the SQLite database remain in $DATA_DIR."
fi
