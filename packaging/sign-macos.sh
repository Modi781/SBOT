#!/usr/bin/env bash
# Sign (and optionally notarize) SBOT macOS binaries.
#
# Required:
#   SBOT_MACOS_SIGN_IDENTITY   "Developer ID Application: Name (TEAMID)"
#
# Optional:
#   SBOT_MACOS_NOTARY_PROFILE  notarytool keychain profile created with
#                              `xcrun notarytool store-credentials`
#   SBOT_MACOS_NOTARY_ARCHIVE  output zip path for notarization
#                              (default: dist/sbot-macos.zip)
#
# No secrets belong in this repository. The notary credentials live in the
# login keychain; the signing identity lives in the login keychain too.

set -euo pipefail

usage() {
    cat <<'EOF'
Usage: packaging/sign-macos.sh [binary...]

Defaults to target/release/sbot and target/release/sbotd when no paths are
given. Signs with the hardened runtime and a secure timestamp, then verifies.
When SBOT_MACOS_NOTARY_PROFILE is set, submits a zip to notarytool --wait and
attempts to staple the ticket to each binary before re-creating the archive.

Environment:
  SBOT_MACOS_SIGN_IDENTITY   required codesigning identity
  SBOT_MACOS_NOTARY_PROFILE  optional notarytool keychain profile
  SBOT_MACOS_NOTARY_ARCHIVE  optional output zip (default: dist/sbot-macos.zip)
EOF
}

fail() {
    printf 'error: %s\n' "$*" >&2
    exit 1
}

warn() {
    printf 'warning: %s\n' "$*" >&2
}

case "${1:-}" in
    -h|--help)
        usage
        exit 0
        ;;
esac

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
repo_root=$(CDPATH= cd -- "$script_dir/.." && pwd)

if [ "$#" -eq 0 ]; then
    set -- "$repo_root/target/release/sbot" "$repo_root/target/release/sbotd"
fi

identity=${SBOT_MACOS_SIGN_IDENTITY:-}
[ -n "$identity" ] || fail "SBOT_MACOS_SIGN_IDENTITY is required (run 'security find-identity -v -p codesigning')"

command -v codesign >/dev/null 2>&1 || fail "codesign not found; install Xcode command line tools"
command -v xcrun >/dev/null 2>&1 || fail "xcrun not found; install Xcode command line tools"

for bin in "$@"; do
    [ -f "$bin" ] || fail "binary not found: $bin (run 'cargo build --release' first)"
done

for bin in "$@"; do
    echo "Signing $bin"
    codesign --force --options runtime --timestamp --sign "$identity" "$bin"
done

if [ -n "${SBOT_MACOS_NOTARY_PROFILE:-}" ]; then
    archive=${SBOT_MACOS_NOTARY_ARCHIVE:-"$repo_root/dist/sbot-macos.zip"}
    mkdir -p "$(dirname -- "$archive")"
    staging=$(mktemp -d "${TMPDIR:-/tmp}/sbot-notary.XXXXXX")
    cleanup() {
        rm -rf "$staging"
    }
    trap cleanup EXIT

    for bin in "$@"; do
        cp "$bin" "$staging/"
    done

    echo "Creating notarization archive: $archive"
    ditto -c -k --sequesterRsrc "$staging" "$archive"

    echo "Submitting to Apple notary service (profile: $SBOT_MACOS_NOTARY_PROFILE)"
    xcrun notarytool submit "$archive" \
        --keychain-profile "$SBOT_MACOS_NOTARY_PROFILE" \
        --wait

    for bin in "$@"; do
        # stapler supports bundles, disk images and packages; recent macOS can
        # also staple Mach-O executables. If it cannot, the ticket is still
        # validated online by Gatekeeper, so treat this as a warning.
        if ! xcrun stapler staple "$bin"; then
            warn "could not staple a ticket to $bin; notarization remains valid online"
        fi
    done

    # Refresh the staging copies (stapling changes the binaries) and recreate
    # the archive so it contains the stapled tickets.
    for bin in "$@"; do
        cp "$bin" "$staging/"
    done
    ditto -c -k --sequesterRsrc "$staging" "$archive"
    echo "Notarized archive: $archive"
else
    echo "SBOT_MACOS_NOTARY_PROFILE not set; skipping notarization"
fi

for bin in "$@"; do
    echo "Verifying $bin"
    codesign --verify --strict --verbose=2 "$bin"
    if ! spctl -a -vv "$bin"; then
        warn "spctl assessment failed for $bin; this is expected for unsigned/not-notarized builds and may differ when the file is quarantined"
    fi
done

echo "Signed: $*"
