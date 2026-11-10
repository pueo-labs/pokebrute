#!/usr/bin/env bash
# Report pinned inputs that have newer stable releases. Read-only: it never
# edits files, commits, or opens pull requests. Requires curl, gh, and cargo.
# In GitHub Actions each finding is also emitted as a warning annotation.
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

stale=0
report() {
    stale=$((stale + 1))
    echo "outdated: $1"
    if [ -n "${GITHUB_ACTIONS:-}" ]; then echo "::warning title=Outdated::$1"; fi
}
fetch() { curl -fsSL -A "pokebrute-freshness-check" "$@"; }
# Fail on a lookup error instead of reporting an empty version as outdated.
need() { [ -n "$2" ] || { echo "error: could not determine the latest $1" >&2; exit 1; }; }

pinned_rust=$(sed -n 's/^channel = "\(.*\)"/\1/p' rust-toolchain.toml)
stable_rust=$(fetch https://static.rust-lang.org/dist/channel-rust-stable.toml \
    | sed -n '/^\[pkg.rust\]/,/^\[/ s/^version = "\([0-9.]*\) .*/\1/p' | head -1)
need "Rust release" "$stable_rust"
[ "$pinned_rust" = "$stable_rust" ] || report "Rust $pinned_rust -> $stable_rust (rust-toolchain.toml)"

# Exact-pinned direct dependencies: name = "=x.y.z" or { version = "=x.y.z" ... }.
grep -E '^[a-z0-9_-]+ = .*"=[0-9]' Cargo.toml | while read -r line; do
    name=${line%% =*}
    pinned=$(echo "$line" | sed -n 's/.*"=\([0-9][^"]*\)".*/\1/p')
    latest=$(fetch "https://crates.io/api/v1/crates/$name" \
        | grep -o '"max_stable_version":"[^"]*"' | head -1 | cut -d'"' -f4)
    need "$name version" "$latest"
    [ "$pinned" = "$latest" ] || echo "crate $name $pinned -> $latest"
done > "$tmp/crates"
while read -r line; do report "$line (Cargo.toml)"; done < "$tmp/crates"

# Compatible lockfile updates for transitive dependencies.
cargo update --dry-run 2>&1 | grep -E '^ *Updating .* -> ' | sed 's/^ *Updating //' > "$tmp/lock" || true
while read -r line; do report "lockfile $line"; done < "$tmp/lock"

# Actions pinned by SHA with a trailing "# vX.Y.Z" comment.
grep -hoE 'uses: [^@ ]+@[0-9a-f]{40} # v[0-9.]+' .github/workflows/*.yml | sort -u \
    | while read -r _ action _ tag; do
        repo=${action%@*}
        latest=$(gh api "repos/$repo/releases/latest" --jq .tag_name)
        need "$repo release" "$latest"
        [ "$tag" = "$latest" ] || echo "action $repo $tag -> $latest"
    done > "$tmp/actions"
while read -r line; do report "$line (.github/workflows)"; done < "$tmp/actions"

# cargo-deny is a pinned release binary in verify.yml, not a GitHub Action.
pinned_deny=$(sed -n 's/^[[:space:]]*version=\([0-9][0-9.]*\)$/\1/p' .github/workflows/verify.yml | head -1)
need "cargo-deny pin" "$pinned_deny"
latest_deny=$(gh api repos/EmbarkStudios/cargo-deny/releases/latest --jq .tag_name)
need "cargo-deny release" "$latest_deny"
[ "$pinned_deny" = "$latest_deny" ] || report "cargo-deny $pinned_deny -> $latest_deny (.github/workflows/verify.yml)"

pinned_gh=$(sed -n 's/^[[:space:]]*version=\([0-9][0-9.]*\)$/\1/p' .github/workflows/freshness.yml | head -1)
need "gh pin" "$pinned_gh"
latest_gh=$(gh api repos/cli/cli/releases/latest --jq .tag_name)
latest_gh=${latest_gh#v}
need "gh release" "$latest_gh"
[ "$pinned_gh" = "$latest_gh" ] || report "gh $pinned_gh -> $latest_gh (.github/workflows/freshness.yml)"

pinned_mgba=$(sed -n 's/.*mGBA \([0-9][0-9.]*\) declares.*/\1/p' native/CMakeLists.txt)
latest_mgba=$(gh api repos/mgba-emu/mgba/releases/latest --jq .tag_name)
need "mGBA release" "$latest_mgba"
[ "$pinned_mgba" = "$latest_mgba" ] || report "mGBA $pinned_mgba -> $latest_mgba (native/CMakeLists.txt)"

pin() { sed -n "s/^$1=//p" scripts/ci-pins.env; }

pinned_cmake=$(pin CMAKE_VERSION)
latest_cmake=$(gh api repos/Kitware/CMake/releases/latest --jq .tag_name)
latest_cmake=${latest_cmake#v}
need "CMake release" "$latest_cmake"
[ "$pinned_cmake" = "$latest_cmake" ] || report "CMake $pinned_cmake -> $latest_cmake (scripts/ci-pins.env)"

pinned_rustup=$(pin RUSTUP_VERSION)
stable_rustup=$(fetch https://static.rust-lang.org/rustup/release-stable.toml \
    | sed -n "s/^version = '\\([^']*\\)'.*/\\1/p" | head -1)
need "rustup release" "$stable_rustup"
[ "$pinned_rustup" = "$stable_rustup" ] || report "rustup $pinned_rustup -> $stable_rustup (scripts/ci-pins.env)"

pinned_ninja=$(pin NINJA_VERSION)
latest_ninja=$(gh api repos/ninja-build/ninja/releases/latest --jq .tag_name)
latest_ninja=${latest_ninja#v}
need "Ninja release" "$latest_ninja"
[ "$pinned_ninja" = "$latest_ninja" ] || report "Ninja $pinned_ninja -> $latest_ninja (scripts/ci-pins.env)"

pinned_mamba=$(pin MICROMAMBA_VERSION)
latest_mamba=$(gh api repos/mamba-org/micromamba-releases/releases/latest --jq .tag_name)
need "micromamba release" "$latest_mamba"
[ "$pinned_mamba" = "$latest_mamba" ] || report "micromamba $pinned_mamba -> $latest_mamba (scripts/ci-pins.env)"

pinned_llvm=$(pin LLVM_VERSION)
latest_llvm=$(gh api repos/llvm/llvm-project/releases/latest --jq .tag_name)
latest_llvm=${latest_llvm#llvmorg-}
need "LLVM release" "$latest_llvm"
[ "$pinned_llvm" = "$latest_llvm" ] || report "LLVM $pinned_llvm -> $latest_llvm (scripts/ci-pins.env)"

pinned_xwin=$(pin XWIN_VERSION)
latest_xwin=$(gh api repos/Jake-Shadle/xwin/releases/latest --jq .tag_name)
need "xwin release" "$latest_xwin"
[ "$pinned_xwin" = "$latest_xwin" ] || report "xwin $pinned_xwin -> $latest_xwin (scripts/ci-pins.env)"

pinned_zstd=$(pin ZSTD_VERSION)
latest_zstd=$(gh api repos/facebook/zstd/releases/latest --jq .tag_name)
latest_zstd=${latest_zstd#v}
need "zstd release" "$latest_zstd"
[ "$pinned_zstd" = "$latest_zstd" ] || report "zstd $pinned_zstd -> $latest_zstd (scripts/ci-pins.env)"

pinned_vc=$(pin VC14_RUNTIME_VERSION)
latest_vc=$(fetch https://api.anaconda.org/package/conda-forge/vc14_runtime \
    | grep -o '"latest_version":"[^"]*"' | head -1 | cut -d'"' -f4)
need "VC runtime release" "$latest_vc"
[ "$pinned_vc" = "$latest_vc" ] || report "VC runtime $pinned_vc -> $latest_vc (scripts/ci-pins.env)"

echo "freshness check: $stale outdated input(s)"
