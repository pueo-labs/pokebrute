#!/usr/bin/env bash
# Install this job's toolchain under RUNNER_TEMP/ci-tools. Nothing is written
# to the runner user's home or to a system prefix.
# Usage: ci-toolchain.sh rust|native
set -euo pipefail

mode="${1:-}"
if [ "$mode" != "rust" ] && [ "$mode" != "native" ]; then
  echo "usage: ci-toolchain.sh rust|native" >&2
  exit 1
fi
if [ -z "${RUNNER_TEMP:-}" ]; then
  echo "RUNNER_TEMP is not set" >&2
  exit 1
fi

repo=$(cd "$(dirname "$0")/.." && pwd)
# shellcheck disable=SC1091
source "$repo/scripts/ci-pins.env"
root="${RUNNER_TEMP}/ci-tools"
mkdir -p "$root"
# Ignore compiler settings from the runner environment. This job supplies its own.
unset CC CXX CPP AR NM LD RANLIB STRIP AS CFLAGS CXXFLAGS LDFLAGS CPPFLAGS LDFLAGS_LD || true
unset PKG_CONFIG_PATH LD_LIBRARY_PATH LIBRARY_PATH CMAKE_PREFIX_PATH CMAKE_GENERATOR || true
unset CONDA_PREFIX CONDA_BUILD_SYSROOT RUSTFLAGS || true

download() {
  local url=$1 dest=$2 sha=$3
  if [ -f "$dest" ] && sha_ok "$dest" "$sha"; then
    return 0
  fi
  rm -rf "$dest"
  mkdir -p "$(dirname "$dest")"
  curl -fsSL -o "$dest" "$url"
  if ! sha_ok "$dest" "$sha"; then
    echo "checksum mismatch for $dest" >&2
    exit 1
  fi
}

sha_ok() {
  local file=$1 want got
  want=$(printf '%s' "$2" | tr '[:upper:]' '[:lower:]')
  if command -v sha256sum >/dev/null 2>&1; then
    got=$(sha256sum "$file" | awk '{print $1}')
  elif command -v shasum >/dev/null 2>&1; then
    got=$(shasum -a 256 "$file" | awk '{print $1}')
  else
    echo "sha256sum or shasum is required to verify downloads" >&2
    exit 1
  fi
  got=$(printf '%s' "$got" | tr '[:upper:]' '[:lower:]')
  [ "$got" = "$want" ]
}

persist() {
  local name=$1 value
  eval "value=\${$name-}"
  if [ -z "$value" ]; then
    return 0
  fi
  export "$name=$value"
  if [ -n "${GITHUB_ENV:-}" ]; then
    printf '%s=%s\n' "$name" "$value" >> "$GITHUB_ENV"
  fi
}

prepend_path() {
  local dir=$1
  if [ ! -d "$dir" ]; then
    echo "missing toolchain directory $dir" >&2
    exit 1
  fi
  export PATH="$dir:$PATH"
  if [ -n "${GITHUB_PATH:-}" ]; then
    echo "$dir" >> "$GITHUB_PATH"
  fi
}

os=$(uname -s)
arch=$(uname -m)
case "$arch" in
  x86_64|amd64) arch=x86_64 ;;
  aarch64|arm64) arch=aarch64 ;;
  *)
    echo "unsupported CPU architecture $arch" >&2
    exit 1
    ;;
esac

install_rustup() {
  local triple sha init_name archive
  case "$os" in
    Linux)
      triple=x86_64-unknown-linux-gnu
      sha=$RUSTUP_LINUX_SHA256
      init_name=rustup-init
      ;;
    Darwin)
      if [ "$arch" != "aarch64" ]; then
        echo "macOS CI toolchain is pinned for aarch64, not $arch" >&2
        exit 1
      fi
      triple=aarch64-apple-darwin
      sha=$RUSTUP_MACOS_SHA256
      init_name=rustup-init
      ;;
    *)
      echo "unsupported OS $os" >&2
      exit 1
      ;;
  esac
  export RUSTUP_HOME="$root/rustup"
  export CARGO_HOME="$root/cargo"
  mkdir -p "$RUSTUP_HOME" "$CARGO_HOME"
  if [ ! -x "$CARGO_HOME/bin/rustup" ]; then
    archive="$root/${init_name}.download"
    download "https://static.rust-lang.org/rustup/archive/${RUSTUP_VERSION}/${triple}/${init_name}" "$archive" "$sha"
    install -m 0755 "$archive" "$root/rustup-init"
    RUSTUP_INIT_SKIP_PATH_CHECK=yes "$root/rustup-init" -y --no-modify-path --default-toolchain none --profile minimal
  fi
  prepend_path "$CARGO_HOME/bin"
  (cd "$repo" && "$CARGO_HOME/bin/rustup" toolchain install --no-self-update)
  persist RUSTUP_HOME
  persist CARGO_HOME
  echo "rustc: $("$CARGO_HOME/bin/rustc" --version)"
}

install_cmake() {
  local file sha dest archive cmake_bin
  case "$os" in
    Linux)
      file="cmake-${CMAKE_VERSION}-linux-x86_64.tar.gz"
      sha=$CMAKE_LINUX_SHA256
      ;;
    Darwin)
      file="cmake-${CMAKE_VERSION}-macos-universal.tar.gz"
      sha=$CMAKE_MACOS_SHA256
      ;;
    *)
      echo "unsupported OS $os" >&2
      exit 1
      ;;
  esac
  dest="$root/cmake"
  if [ ! -x "$dest/bin/cmake" ] && [ ! -x "$dest/CMake.app/Contents/bin/cmake" ]; then
    archive="$root/$file"
    download "https://github.com/Kitware/CMake/releases/download/v${CMAKE_VERSION}/${file}" "$archive" "$sha"
    rm -rf "$dest"
    mkdir -p "$dest"
    tar -xzf "$archive" -C "$dest" --strip-components=1
  fi
  if [ -x "$dest/bin/cmake" ]; then
    cmake_bin="$dest/bin"
  else
    cmake_bin="$dest/CMake.app/Contents/bin"
  fi
  prepend_path "$cmake_bin"
  echo "cmake: $("$cmake_bin/cmake" --version | head -n 1)"
}

install_ninja() {
  local file sha dest archive
  case "$os" in
    Linux)
      file=ninja-linux.zip
      sha=$NINJA_LINUX_SHA256
      ;;
    Darwin)
      file=ninja-mac.zip
      sha=$NINJA_MACOS_SHA256
      ;;
    *)
      echo "unsupported OS $os" >&2
      exit 1
      ;;
  esac
  dest="$root/ninja"
  if [ ! -x "$dest/ninja" ]; then
    archive="$root/$file"
    download "https://github.com/ninja-build/ninja/releases/download/v${NINJA_VERSION}/${file}" "$archive" "$sha"
    rm -rf "$dest"
    mkdir -p "$dest"
    # cmake extracts zip files, so this does not depend on unzip.
    (cd "$dest" && cmake -E tar xf "$archive")
    chmod +x "$dest/ninja"
  fi
  prepend_path "$dest"
  echo "ninja: $("$dest/ninja" --version)"
}

install_linux_forge() {
  local prefix stamp forge_sha mm_root archive pc module probe name
  prefix="$root/forge"
  stamp="$prefix/.ci-stamp"
  forge_sha=$(check_sha_print "$repo/scripts/ci-linux-forge.txt")
  if [ ! -x "$prefix/bin/pkg-config" ] || [ "$(cat "$stamp" 2>/dev/null || true)" != "$forge_sha" ]; then
    mm_root="$root/micromamba"
    archive="$root/micromamba.tar.bz2"
    download "https://github.com/mamba-org/micromamba-releases/releases/download/${MICROMAMBA_VERSION}/micromamba-linux-64.tar.bz2" \
      "$archive" "$MICROMAMBA_LINUX_ARCHIVE_SHA256"
    rm -rf "$mm_root"
    mkdir -p "$mm_root"
    tar -xjf "$archive" -C "$mm_root"
    if ! sha_ok "$mm_root/bin/micromamba" "$MICROMAMBA_LINUX_SHA256"; then
      echo "checksum mismatch for micromamba" >&2
      exit 1
    fi
    export MAMBA_ROOT_PREFIX="$root/mamba-root"
    rm -rf "$prefix"
    "$mm_root/bin/micromamba" create -y -p "$prefix" -f "$repo/scripts/ci-linux-forge.txt"
    # conda-forge's xorg-fixesproto is 5.0, while xorg-libxfixes 6 requires >= 6.
    # The 6.0 headers ship in xorg-libxfixes. Publish a matching pc version.
    pc="$prefix/lib/pkgconfig/fixesproto.pc"
    if [ ! -f "$pc" ]; then
      echo "linux toolchain is missing fixesproto.pc" >&2
      exit 1
    fi
    sed -i 's/^Version: .*/Version: 6.0/' "$pc"
    printf '%s\n' "$forge_sha" > "$stamp"
  fi
  export CONDA_PREFIX="$prefix"
  # shellcheck disable=SC1091
  source "$prefix/etc/conda/activate.d/activate-binutils_linux-64.sh"
  # shellcheck disable=SC1091
  source "$prefix/etc/conda/activate.d/activate-gcc_linux-64.sh"
  # shellcheck disable=SC1091
  source "$prefix/etc/conda/activate.d/activate-gxx_linux-64.sh"
  prepend_path "$prefix/bin"
  export PKG_CONFIG_PATH="$prefix/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
  export LD_LIBRARY_PATH="$prefix/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
  export LIBRARY_PATH="$prefix/lib${LIBRARY_PATH:+:$LIBRARY_PATH}"
  export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=x86_64-conda-linux-gnu-gcc
  for module in fontconfig alsa libudev x11 xcursor x11-xcb xkbcommon xkbcommon-x11 wayland-client; do
    if ! pkg-config --exists "$module"; then
      echo "pkg-config cannot find $module" >&2
      pkg-config --print-errors --exists "$module" >&2 || true
      exit 1
    fi
  done
  probe="$root/cc-probe.c"
  printf 'int main(void){return 0;}\n' > "$probe"
  "$CC" -o "$root/cc-probe" "$probe"
  "$root/cc-probe"
  rm -f "$root/cc-probe" "$probe"
  echo "cc: $CC ($("$CC" --version | head -n 1))"
  for name in CC CXX CPP AR NM LD RANLIB STRIP AS CFLAGS CXXFLAGS LDFLAGS CPPFLAGS LDFLAGS_LD \
    CONDA_PREFIX CONDA_BUILD_SYSROOT CMAKE_PREFIX_PATH PKG_CONFIG_PATH LD_LIBRARY_PATH \
    LIBRARY_PATH CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER; do
    persist "$name"
  done
}

check_sha_print() {
  local file=$1
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$file" | awk '{print $1}'
  else
    shasum -a 256 "$file" | awk '{print $1}'
  fi
}

install_macos_sdk_compiler() {
  if ! xcrun --find clang >/dev/null 2>&1; then
    echo "the macOS SDK clang is required; CMake and Rust are installed by this job" >&2
    exit 1
  fi
  export CC
  CC=$(xcrun --find clang)
  export CXX
  CXX=$(xcrun --find clang++)
  export SDKROOT
  SDKROOT=$(xcrun --show-sdk-path)
  persist CC
  persist CXX
  persist SDKROOT
  echo "cc: $CC"
  echo "sdk: $SDKROOT"
}

install_rustup
if [ "$mode" = "native" ]; then
  install_cmake
  install_ninja
  export CMAKE_GENERATOR=Ninja
  persist CMAKE_GENERATOR
  case "$os" in
    Linux) install_linux_forge ;;
    Darwin) install_macos_sdk_compiler ;;
    *)
      echo "unsupported OS $os" >&2
      exit 1
      ;;
  esac
fi
