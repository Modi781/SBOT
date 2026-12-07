#!/usr/bin/env bash
# Build the SBOT GPUI desktop shell and the NSH bundle it embeds.
#
# Usage:
#   scripts/build-desktop.sh [path-to-nsh] [cargo args...]
#
# The optional first argument is a path to the `nsh` binary (it must be an
# executable file). Otherwise `NSH_BIN`, `nsh` on PATH, then the pinned local
# install at /tmp/sbot-nsh/dist/bin/nsh are tried. Every remaining argument is
# forwarded to `cargo build`, e.g. `--release`.
#
# Outputs:
#   apps/desktop/assets/bundle.js      the shared app bundle (`nsh build`)
#   apps/desktop/target/<profile>/sbot-desktop
#
# apps/desktop is its own Cargo workspace, so the root workspace, its lockfile
# and `cargo test --workspace` are untouched.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_DIR="$ROOT/apps/mobile"
DESKTOP_DIR="$ROOT/apps/desktop"
ASSETS_DIR="$DESKTOP_DIR/assets"
SYSLIB_DIR="$DESKTOP_DIR/.syslib"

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

NSH_ARG=""
if [[ $# -gt 0 && -f "$1" && -x "$1" ]]; then
  NSH_ARG="$1"
  shift
fi

NSH="$(resolve_nsh "$NSH_ARG")" || {
  echo "error: nsh not found; pass its path as the first argument, set NSH_BIN, or add it to PATH" >&2
  exit 1
}

if [[ ! -f "$APP_DIR/App.tsx" ]]; then
  echo "error: $APP_DIR/App.tsx is missing" >&2
  exit 1
fi

# nsh resolves bare imports from apps/mobile/node_modules.
if [[ ! -d "$APP_DIR/node_modules/marked" ]]; then
  echo "==> installing app dependencies (npm ci)"
  (cd "$APP_DIR" && npm ci --no-audit --no-fund)
fi

if [[ ! -f "$DESKTOP_DIR/Cargo.toml" ]]; then
  echo "error: $DESKTOP_DIR/Cargo.toml is missing" >&2
  exit 1
fi

echo "nsh: $NSH"
mkdir -p "$ASSETS_DIR"
"$NSH" build "$APP_DIR/App.tsx" --release -o "$ASSETS_DIR"

if [[ ! -s "$ASSETS_DIR/bundle.js" ]]; then
  echo "error: nsh build did not produce a non-empty $ASSETS_DIR/bundle.js" >&2
  exit 1
fi
echo "bundle: $ASSETS_DIR/bundle.js"

# Linking the Linux GPUI backend needs the unversioned development symlinks
# for two X11 add-on libraries. Many distributions ship only the versioned
# runtime objects; provide the names the linker looks for.
mkdir -p "$SYSLIB_DIR"
link_syslib() {
  local name="$1"
  local target="$2"
  if [[ -e "$SYSLIB_DIR/$name" ]]; then
    return 0
  fi
  if [[ -e "$target" ]]; then
    ln -s "$target" "$SYSLIB_DIR/$name"
    echo "syslib: $name -> $target"
  else
    echo "warning: $target not found; skipping $name (cargo build may fail)" >&2
  fi
}

link_syslib libxkbcommon-x11.so /lib/x86_64-linux-gnu/libxkbcommon-x11.so.0
link_syslib libxcb-xkb.so /lib/x86_64-linux-gnu/libxcb-xkb.so.1
# Not always missing, but harmless to provide when only the runtime object is
# installed.
link_syslib libxkbcommon.so /lib/x86_64-linux-gnu/libxkbcommon.so.0

export LIBRARY_PATH="$SYSLIB_DIR${LIBRARY_PATH:+:$LIBRARY_PATH}"
echo "LIBRARY_PATH: $LIBRARY_PATH"

cargo build --manifest-path "$DESKTOP_DIR/Cargo.toml" "$@"

PROFILE=debug
for arg in "$@"; do
  if [[ "$arg" == "--release" ]]; then
    PROFILE=release
  fi
done
BINARY="$DESKTOP_DIR/target/$PROFILE/sbot-desktop"

echo
echo "desktop binary: $BINARY"
echo "run with: SBOT_DESKTOP_URL=http://127.0.0.1:8787 $BINARY"
