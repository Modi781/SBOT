#!/bin/sh
# SBOT single-host installer.
#
# Installs the sbot and sbotd binaries into a prefix, prepares per-user config
# and data directories, and installs a per-user service (systemd on Linux,
# launchd on macOS) unless --no-service is given.
#
# Safe by default: an existing config file is never overwritten, and the
# installer never removes or rewrites user data. Run with --dry-run first.

set -eu

usage() {
    cat <<'EOF'
Usage: packaging/install.sh [options]

Options:
  --prefix <dir>      Install binaries under <dir>/bin (default: ~/.local)
  --data-dir <dir>    Data directory (default: ~/.local/share/sbot)
  --binary-dir <dir>  Directory containing built sbot/sbotd
                      (default: <repo>/target/release)
  --no-service        Install files only; do not install/start a service
  --dry-run           Print the actions without changing anything
  -h, --help          Show this help

Environment:
  XDG_CONFIG_HOME     Base for the config directory
                      (default config: ~/.config/sbot)
  SBOT_WORKSPACE_ROOT Workspace root passed to sbotd
                      (default: ~/sbot-workspace)
  SBOT_BIND           Listen address for sbotd (default: 127.0.0.1:8787)

The config template is copied to <config-dir>/sbot.toml only if that file does
not exist yet. Provider keys belong in <config-dir>/sbotd.env (mode 0600), not
in the TOML file or the service unit.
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
    # absolute. (Path settings in systemd units do not support quoting.)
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

sed_escape() {
    printf '%s\n' "$1" | sed 's/[\\&|]/\\&/g'
}

xml_escape() {
    printf '%s\n' "$1" | sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g'
}

run() {
    if [ "$DRY_RUN" -eq 1 ]; then
        printf '+ %s\n' "$*"
    else
        "$@"
    fi
}

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
REPO_ROOT=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)

PREFIX="$HOME/.local"
DATA_DIR="$HOME/.local/share/sbot"
BINARY_DIR=""
NO_SERVICE=0
DRY_RUN=0
WORKSPACE_ROOT="${SBOT_WORKSPACE_ROOT:-$HOME/sbot-workspace}"
BIND="${SBOT_BIND:-127.0.0.1:8787}"
CONFIG_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/sbot"
SERVICE_KIND="none"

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
        --binary-dir)
            [ $# -ge 2 ] || fail "--binary-dir requires a directory argument"
            BINARY_DIR=$2
            shift 2
            ;;
        --binary-dir=*)
            BINARY_DIR=${1#*=}
            shift
            ;;
        --no-service)
            NO_SERVICE=1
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

PREFIX=$(normalize_path "$PREFIX")
DATA_DIR=$(normalize_path "$DATA_DIR")
WORKSPACE_ROOT=$(normalize_path "$WORKSPACE_ROOT")
CONFIG_DIR=$(normalize_path "$CONFIG_DIR")
[ -n "$BINARY_DIR" ] || BINARY_DIR="$REPO_ROOT/target/release"
BINARY_DIR=$(normalize_path "$BINARY_DIR")

BIN_DIR="$PREFIX/bin"
CONFIG_FILE="$CONFIG_DIR/sbot.toml"
LOG_DIR="$DATA_DIR/logs"
SBOT_SRC="$BINARY_DIR/sbot"
SBOTD_SRC="$BINARY_DIR/sbotd"
SBOT_BIN="$BIN_DIR/sbot"
SBOTD_BIN="$BIN_DIR/sbotd"
CONFIG_TEMPLATE="$REPO_ROOT/config/sbot.example.toml"
SYSTEMD_TEMPLATE="$SCRIPT_DIR/systemd/sbotd.service"
LAUNCHD_TEMPLATE="$SCRIPT_DIR/launchd/dev.sbot.sbotd.plist"

[ -f "$CONFIG_TEMPLATE" ] || fail "config template missing: $CONFIG_TEMPLATE"
[ -d "$BINARY_DIR" ] || fail "binary directory not found: $BINARY_DIR (run 'cargo build --release' first)"
[ -x "$SBOT_SRC" ] || fail "sbot binary not found or not executable: $SBOT_SRC (run 'cargo build --release' or pass --binary-dir)"
[ -x "$SBOTD_SRC" ] || fail "sbotd binary not found or not executable: $SBOTD_SRC (run 'cargo build --release' or pass --binary-dir)"

render_systemd() {
    src=$1
    dest=$2
    if [ "$DRY_RUN" -eq 1 ]; then
        printf '+ render %s -> %s\n' "$src" "$dest"
        return 0
    fi
    sed \
        -e "s|@@SBOTD_BIN@@|$(sed_escape "$SBOTD_BIN")|g" \
        -e "s|@@CONFIG_FILE@@|$(sed_escape "$CONFIG_FILE")|g" \
        -e "s|@@CONFIG_DIR@@|$(sed_escape "$CONFIG_DIR")|g" \
        -e "s|@@DATA_DIR@@|$(sed_escape "$DATA_DIR")|g" \
        -e "s|@@WORKSPACE_ROOT@@|$(sed_escape "$WORKSPACE_ROOT")|g" \
        -e "s|@@BIND@@|$(sed_escape "$BIND")|g" \
        "$src" >"$dest"
}

render_launchd() {
    src=$1
    dest=$2
    if [ "$DRY_RUN" -eq 1 ]; then
        printf '+ render %s -> %s\n' "$src" "$dest"
        return 0
    fi
    motd=$(xml_escape "$SBOTD_BIN")
    mconfig=$(xml_escape "$CONFIG_FILE")
    mdata=$(xml_escape "$DATA_DIR")
    mworkspace=$(xml_escape "$WORKSPACE_ROOT")
    mbind=$(xml_escape "$BIND")
    sed \
        -e "s|@@SBOTD_BIN@@|$(sed_escape "$motd")|g" \
        -e "s|@@CONFIG_FILE@@|$(sed_escape "$mconfig")|g" \
        -e "s|@@DATA_DIR@@|$(sed_escape "$mdata")|g" \
        -e "s|@@WORKSPACE_ROOT@@|$(sed_escape "$mworkspace")|g" \
        -e "s|@@BIND@@|$(sed_escape "$mbind")|g" \
        "$src" >"$dest"
}

install_systemd_service() {
    unit_dir="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
    unit_file="$unit_dir/sbotd.service"
    say "Installing systemd user unit: $unit_file"
    run mkdir -p "$unit_dir"
    render_systemd "$SYSTEMD_TEMPLATE" "$unit_file"
    run chmod 0644 "$unit_file"
    if [ "$DRY_RUN" -eq 1 ]; then
        printf '+ systemctl --user daemon-reload\n'
        printf '+ systemctl --user enable --now sbotd\n'
        SERVICE_KIND="systemd"
        return
    fi
    if ! systemctl --user daemon-reload; then
        fail "systemctl --user daemon-reload failed; the files are installed, but the user bus is unavailable. Re-run with --no-service or run the unit manually."
    fi
    if ! systemctl --user enable --now sbotd; then
        fail "systemctl --user enable --now sbotd failed; check 'systemctl --user status sbotd' or use --no-service."
    fi
    SERVICE_KIND="systemd"
}

install_launchd_service() {
    agent_dir="$HOME/Library/LaunchAgents"
    plist="$agent_dir/dev.sbot.sbotd.plist"
    domain="gui/$(id -u)"
    say "Installing launchd user agent: $plist"
    run mkdir -p "$agent_dir" "$LOG_DIR"
    render_launchd "$LAUNCHD_TEMPLATE" "$plist"
    run chmod 0644 "$plist"
    if [ "$DRY_RUN" -eq 1 ]; then
        printf '+ launchctl bootout %s %s\n' "$domain" "$plist"
        printf '+ launchctl bootstrap %s %s\n' "$domain" "$plist"
        printf '+ launchctl enable %s/dev.sbot.sbotd\n' "$domain"
        SERVICE_KIND="launchd"
        return
    fi
    launchctl bootout "$domain" "$plist" >/dev/null 2>&1 || true
    if ! launchctl bootstrap "$domain" "$plist"; then
        fail "launchctl bootstrap failed; check the plist and 'launchctl print $domain'. Re-run with --no-service to skip service setup."
    fi
    launchctl enable "$domain/dev.sbot.sbotd" || true
    SERVICE_KIND="launchd"
}

install_service() {
    if [ "$NO_SERVICE" -eq 1 ]; then
        say "Skipping service installation (--no-service)."
        return
    fi

    case "$(uname -s)" in
        Linux)
            if command -v systemctl >/dev/null 2>&1; then
                install_systemd_service
            else
                warn "systemctl not found; skipped systemd service installation. Start sbotd manually or use --no-service."
            fi
            ;;
        Darwin)
            if command -v launchctl >/dev/null 2>&1; then
                install_launchd_service
            else
                warn "launchctl not found; skipped launchd installation. Start sbotd manually or use --no-service."
            fi
            ;;
        *)
            warn "unsupported platform for service install: $(uname -s). Files only; start sbotd manually."
            ;;
    esac
}

say "SBOT installer"
say "  binaries:   $BIN_DIR"
say "  config:     $CONFIG_DIR"
say "  data:       $DATA_DIR"
say "  workspace:  $WORKSPACE_ROOT"
say "  bind:       $BIND"
if [ "$DRY_RUN" -eq 1 ]; then
    say "  mode:       dry-run (no changes)"
fi

run mkdir -p "$BIN_DIR" "$CONFIG_DIR" "$DATA_DIR" "$LOG_DIR" "$WORKSPACE_ROOT"
run chmod 0700 "$CONFIG_DIR" "$DATA_DIR" "$LOG_DIR" "$WORKSPACE_ROOT"

say "Installing binaries"
run install -m 0755 "$SBOT_SRC" "$SBOT_BIN"
run install -m 0755 "$SBOTD_SRC" "$SBOTD_BIN"

if [ -e "$CONFIG_FILE" ] || [ -L "$CONFIG_FILE" ]; then
    say "Keeping existing config: $CONFIG_FILE (never overwritten)"
else
    say "Creating config from template: $CONFIG_FILE"
    run install -m 0600 "$CONFIG_TEMPLATE" "$CONFIG_FILE"
fi

install_service

say ""
say "Installed."
say "  binaries:  $SBOT_BIN, $SBOTD_BIN"
say "  config:    $CONFIG_FILE"
say "  data:      $DATA_DIR (token: $DATA_DIR/local.token)"
say "  logs:      $LOG_DIR"
say "  service:   $SERVICE_KIND"
say ""
say "Next steps:"
if [ "$SERVICE_KIND" = "systemd" ]; then
    say "  1. Check the service: systemctl --user status sbotd"
    say "     Follow logs:      journalctl --user -u sbotd -f"
elif [ "$SERVICE_KIND" = "launchd" ]; then
    say "  1. Check the agent: launchctl list | grep dev.sbot.sbotd"
    say "     Follow logs:     tail -f $LOG_DIR/sbotd.err.log"
else
    say "  1. Start the daemon: $SBOTD_BIN --config $CONFIG_FILE --data-dir $DATA_DIR --workspace-root $WORKSPACE_ROOT"
fi
say "  2. Open http://$BIND and use the token from $DATA_DIR/local.token"
say "  3. Add provider keys to $CONFIG_DIR/sbotd.env (chmod 600), not to sbot.toml"
say "  4. Offline/no-key fallback: sbotd --mock keeps the built-in mock/echo model"
say ""
say "Uninstall: packaging/uninstall.sh (keeps config and data unless --purge is passed)"
