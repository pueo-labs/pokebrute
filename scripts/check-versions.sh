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

# A value must appear as a whole token next to its label: "ABI 4" must not
# pass for ABI 5 because the same line names mGBA 0.10.5. A token ends at a
# non-digit, or at a dot that does not start another number.
end='([^0-9.]|\.([^0-9]|$)|$)'
literal() { printf '%s' "${1//./\\.}"; }
version_re="(^|[^0-9.])$(literal "$version")$end"
abi_re="ABI (version )?$abi$end"
protocol_re="[Pp]rotocol (version )?$protocol$end"
schema_re="[Ss]chema (version )?$schema$end"
toolchain_re="(^|[^0-9.])$(literal "$toolchain")$end"

# Known-bad inputs the patterns must reject, so the check cannot pass drift.
self_test() {
    local pattern="$1" line="$2" want="$3"
    if [[ "$line" =~ $pattern ]]; then got=match; else got=reject; fi
    if [ "$got" != "$want" ]; then
        echo "error: self-test: '$line' should $want against $pattern" >&2
        exit 1
    fi
}
self_test "ABI (version )?5$end" "Pinned GB bridge (ABI 4) mGBA 0.10.5" reject
self_test "ABI (version )?1$end" "Native bridge ABI 14 provides" reject
self_test "ABI (version )?4$end" "Pinned GB bridge (ABI 4) <!-- current:abi -->" match
self_test "ABI (version )?4$end" "ABI version 4." match
self_test "(^|[^0-9.])0\.4\.0$end" "version 0x4y0 is" reject
self_test "(^|[^0-9.])0\.4\.0$end" "version 10.4.0 is" reject
self_test "(^|[^0-9.])0\.4\.0$end" "Version 0.4.0 is a preview" match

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

check_tag "<!-- current:version -->" "$version_re" "package version"
check_tag "<!-- current:abi -->" "$abi_re" "ABI version"
check_tag "<!-- current:protocol -->" "$protocol_re" "worker protocol version"
check_tag "<!-- current:observation_schema -->" "$schema_re" "observation schema version"
check_tag "<!-- current:rust_toolchain -->" "$toolchain_re" "Rust toolchain"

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
