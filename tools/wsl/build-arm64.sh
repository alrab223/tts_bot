#!/bin/sh
set -eu
cd -- "$(dirname -- "$0")"
if [ -f "$HOME/.cargo/env" ]; then
    . "$HOME/.cargo/env"
fi

if [ -f INCOMPLETE ]; then
    printf '%s\n' 'Build folder preparation is incomplete.' >&2
    exit 1
fi

mode=${1-}
if [ "$mode" != "" ] && [ "$mode" != "--install-deps" ]; then
    printf '%s\n' 'Usage: sh ./build-arm64.sh [--install-deps]' >&2
    exit 2
fi

arch=$(uname -m)
case "$arch" in
    x86_64|amd64) cross=1 ;;
    aarch64|arm64) cross=0 ;;
    *) printf 'Unsupported build host: %s\n' "$arch" >&2; exit 1 ;;
esac

if [ "$mode" = "--install-deps" ]; then
    if ! command -v apt-get >/dev/null 2>&1; then
        printf '%s\n' '--install-deps requires Ubuntu or Debian apt-get.' >&2
        exit 1
    fi
    if [ "$cross" -eq 1 ]; then
        if ! dpkg --print-foreign-architectures | grep -qx arm64; then
            printf '%s\n' 'Enable arm64 multiarch and configure the arm64 repository first. See README.md.' >&2
            exit 1
        fi
        sudo apt-get update
        sudo apt-get install -y build-essential pkg-config cmake gcc-aarch64-linux-gnu g++-aarch64-linux-gnu libopus-dev:arm64
    else
        sudo apt-get update
        sudo apt-get install -y build-essential pkg-config cmake libopus-dev
    fi
fi

for cmd in rustup cargo pkg-config cmake cc; do
    if ! command -v "$cmd" >/dev/null 2>&1; then
        printf 'Missing command: %s. See README.md.\n' "$cmd" >&2
        exit 1
    fi
done
if [ "$cross" -eq 1 ]; then
    for cmd in aarch64-linux-gnu-gcc aarch64-linux-gnu-g++; do
        if ! command -v "$cmd" >/dev/null 2>&1; then
            printf 'Missing ARM64 cross compiler: %s. See README.md.\n' "$cmd" >&2
            exit 1
        fi
    done
    cross_pkgconfig=/usr/lib/aarch64-linux-gnu/pkgconfig:/usr/share/pkgconfig
    if ! PKG_CONFIG_LIBDIR="$cross_pkgconfig" pkg-config --exists opus; then
        printf '%s\n' 'ARM64 libopus development files not found. See README.md.' >&2
        exit 1
    fi
    export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc
    export CC_aarch64_unknown_linux_gnu=aarch64-linux-gnu-gcc
    export CXX_aarch64_unknown_linux_gnu=aarch64-linux-gnu-g++
    export PKG_CONFIG_ALLOW_CROSS=1
    export PKG_CONFIG_LIBDIR_aarch64_unknown_linux_gnu="$cross_pkgconfig"
else
    if ! pkg-config --exists opus; then
        printf '%s\n' 'libopus development files not found. See README.md.' >&2
        exit 1
    fi
fi

jobs=${BUILD_JOBS:-auto}
if [ "$jobs" = auto ]; then
    jobs=$(nproc)
    if [ "$jobs" -gt 16 ]; then jobs=16; fi
    # Allow roughly 2 GiB per compile job, based on current WSL available memory.
    available_kib=$(awk '/^MemAvailable:/ {print $2; exit}' /proc/meminfo)
    if [ -n "$available_kib" ]; then
        memory_jobs=$((available_kib / 2097152))
        if [ "$memory_jobs" -lt 1 ]; then memory_jobs=1; fi
        if [ "$jobs" -gt "$memory_jobs" ]; then jobs=$memory_jobs; fi
    else
        jobs=2
    fi
fi
case "$jobs" in *[!0-9]*|''|0) printf '%s\n' 'BUILD_JOBS must be a positive integer.' >&2; exit 1 ;; esac
printf 'Cargo parallel jobs: %s\n' "$jobs"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
rustup target add aarch64-unknown-linux-gnu
cargo build --release --locked --target aarch64-unknown-linux-gnu --jobs "$jobs"
printf '\nBuild complete: %s\n' "$CARGO_TARGET_DIR/aarch64-unknown-linux-gnu/release/tts-bot"
printf '%s\n' 'For Windows packaging, pass this file using -BinaryPath. See README.md.'
