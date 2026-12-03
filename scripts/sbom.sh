#!/usr/bin/env bash
# Generate a CycloneDX SBOM for the workspace.
#
# Usage:
#   scripts/sbom.sh [OUTPUT]
#
# Defaults to <repo>/sbom.cdx.json. Preference order:
#   1. cargo sbom       (cargo-sbom)
#   2. cargo cyclonedx  (cargo-cyclonedx)
#   3. deterministic JSON inventory from `cargo metadata --locked`
#
# Missing optional tools are not an error as long as the metadata fallback
# succeeds. The fallback is marked with "generator": "cargo-metadata-fallback"
# and contains name, version, license and source for every locked package.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

OUTPUT="${1:-$ROOT/sbom.cdx.json}"
GENERATOR=""

command -v cargo >/dev/null 2>&1 || {
    echo "error: cargo is required" >&2
    exit 2
}

if command -v python3 >/dev/null 2>&1; then
    JSON_TOOL="python3"
elif command -v jq >/dev/null 2>&1; then
    JSON_TOOL="jq"
else
    echo "error: python3 or jq is required to validate the SBOM" >&2
    exit 2
fi

count_packages() {
    local file="$1"
    if [[ "$JSON_TOOL" == "python3" ]]; then
        python3 -I -c '
import json
import sys

with open(sys.argv[1], "r", encoding="utf-8") as handle:
    document = json.load(handle)
packages = document.get("components") or document.get("packages") or []
print(len(packages))
' "$file"
    else
        jq -r '(.components // .packages // []) | length' "$file"
    fi
}

valid_sbom() {
    local file="$1"
    [[ -s "$file" ]] || return 1
    local count
    count="$(count_packages "$file" 2>/dev/null)" || return 1
    [[ "$count" =~ ^[0-9]+$ ]] && (( count > 0 ))
}

generate_fallback() {
    local file="$1"
    if [[ "$JSON_TOOL" == "python3" ]]; then
        cargo metadata --format-version 1 --locked |
            python3 -I -c '
import json
import sys

data = json.load(sys.stdin)
packages = []
for package in data.get("packages", []):
    packages.append({
        "type": "library",
        "name": package["name"],
        "version": package["version"],
        "license": package.get("license"),
        "source": package.get("source"),
    })
packages.sort(
    key=lambda package: (
        package["name"],
        package["version"],
        package["source"] or "",
    )
)
document = {
    "bomFormat": "CycloneDX",
    "specVersion": "1.5",
    "version": 1,
    "generator": "cargo-metadata-fallback",
    "packages": packages,
}
json.dump(document, sys.stdout, sort_keys=True, indent=2, ensure_ascii=False)
sys.stdout.write("\n")
' >"$file"
    else
        cargo metadata --format-version 1 --locked |
            jq -S '{
                bomFormat: "CycloneDX",
                specVersion: "1.5",
                version: 1,
                generator: "cargo-metadata-fallback",
                packages: ([
                    .packages[]
                    | {
                        type: "library",
                        name: .name,
                        version: .version,
                        license: .license,
                        source: .source
                    }
                ] | sort_by(.name, .version, (.source // "")))
            }' >"$file"
    fi
}

try_tool() {
    local tool="$1"
    shift
    if cargo "$tool" --version >/dev/null 2>&1; then
        echo "Using cargo $tool" >&2
        if "$@" >/dev/null 2>&1 && valid_sbom "$OUTPUT"; then
            GENERATOR="cargo-$tool"
            return 0
        fi
        echo "warning: cargo $tool did not produce a valid SBOM; falling back" >&2
    fi
    return 1
}

if try_tool sbom cargo sbom --output "$OUTPUT"; then
    :
elif try_tool cyclonedx cargo cyclonedx --format json --output "$OUTPUT"; then
    :
else
    echo "No cargo-sbom/cargo-cyclonedx found; using cargo metadata fallback" >&2
    generate_fallback "$OUTPUT"
    GENERATOR="cargo-metadata-fallback"
    if ! valid_sbom "$OUTPUT"; then
        echo "error: generated SBOM is not valid JSON or contains no packages: $OUTPUT" >&2
        exit 1
    fi
fi

COUNT="$(count_packages "$OUTPUT")"
if ! [[ "$COUNT" =~ ^[0-9]+$ ]] || (( COUNT == 0 )); then
    echo "error: SBOM contains no packages: $OUTPUT" >&2
    exit 1
fi

printf 'SBOM: %s\n' "$OUTPUT"
printf 'Generator: %s\n' "$GENERATOR"
printf 'Packages: %s\n' "$COUNT"
