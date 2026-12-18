#!/usr/bin/env bash
# Verify that documentation lines quoting code versions agree with source constants.
# Reads current constants from code and rust-toolchain.toml, and validates lines tagged with:
#   <!-- current:version -->
#   <!-- current:abi -->
#   <!-- current:protocol -->
#   <!-- current:observation_schema -->
#   <!-- current:rust_toolchain -->
set -euo pipefail
cd "$(dirname "$0")/.."

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)
abi=$(sed -n 's/^pub const ABI_VERSION: u32 = \([0-9]*\);/\1/p' src/runtime.rs)
protocol=$(sed -n 's/^pub const VERSION: u32 = \([0-9]*\);/\1/p' src/protocol.rs)
schema=$(sed -n 's/^pub const SCHEMA_VERSION: u32 = \([0-9]*\);/\1/p' src/observation.rs)
toolchain=$(sed -n 's/^channel = "\(.*\)"/\1/p' rust-toolchain.toml)

[ -n "$version" ] || { echo "error: could not read version from Cargo.toml" >&2; exit 1; }
[ -n "$abi" ] || { echo "error: could not read ABI_VERSION from src/runtime.rs" >&2; exit 1; }
[ -n "$protocol" ] || { echo "error: could not read VERSION from src/protocol.rs" >&2; exit 1; }
[ -n "$schema" ] || { echo "error: could not read SCHEMA_VERSION from src/observation.rs" >&2; exit 1; }
[ -n "$toolchain" ] || { echo "error: could not read channel from rust-toolchain.toml" >&2; exit 1; }

tmp_err=$(mktemp)
trap 'rm -f "$tmp_err"' EXIT

check_tag() {
    local tag="$1"
    local expected="$2"
    local label="$3"
    local count=0

    while IFS=: read -r file line content; do
        [ -n "$file" ] || continue
        count=$((count + 1))
        if [[ ! "$content" =~ $expected ]]; then
            echo "error: $file:$line expected $label '$expected', but line is: $content" >&2
            echo "1" >> "$tmp_err"
        fi
    done < <(git grep -n "$tag" -- '*.md' 'docs/*.md' || true)

    if [ "$count" -eq 0 ]; then
        echo "error: no occurrences found for $tag ($label)" >&2
        echo "1" >> "$tmp_err"
    fi
}

check_tag "<!-- current:version -->" "$version" "package version"
check_tag "<!-- current:abi -->" "$abi" "ABI version"
check_tag "<!-- current:protocol -->" "$protocol" "worker protocol version"
check_tag "<!-- current:observation_schema -->" "$schema" "observation schema version"
check_tag "<!-- current:rust_toolchain -->" "$toolchain" "Rust toolchain"

# The agent plugin manifest is JSON and cannot carry a marker comment.
plugin=$(sed -n 's/^  "version": "\(.*\)",/\1/p' agent/.claude-plugin/plugin.json)
if [ "$plugin" != "$version" ]; then
    echo "error: agent/.claude-plugin/plugin.json has version '$plugin', expected '$version'" >&2
    echo "1" >> "$tmp_err"
fi

if [ -s "$tmp_err" ]; then
    echo "Version constants and documentation markers disagree." >&2
    exit 1
fi

echo "Version constants and documentation agree (package $version, ABI $abi, protocol $protocol, schema $schema, toolchain $toolchain)."
