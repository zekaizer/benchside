#!/usr/bin/env bash
# Build a program to give to others, as one file in target/programs, and beside
# it the licences to give with it. Needs Python 3, and:
#
#   tools/dist.sh linux     x86_64, glibc 2.35 or newer. Needs Docker.
#   tools/dist.sh windows   x86_64. Needs mingw-w64.
#   tools/dist.sh macos     arm64. Only on a Mac.
#
# Fails if the program needs a library that a system may not have, or names a
# path of the user who built it. BENCHSIDE_BUILD_ID names the build where there
# is no git repository.
set -euo pipefail
cd "$(dirname "$0")/.."

die() { echo "dist.sh: $*" >&2; exit 1; }

cargo_home=${CARGO_HOME:-$HOME/.cargo}
sysroot=$(rustc --print sysroot)
BENCHSIDE_BUILD_ID=${BENCHSIDE_BUILD_ID:-$(git describe --always --dirty)}
export BENCHSIDE_BUILD_ID

licenses() { # target, name of the program
  mkdir -p target/programs
  tools/licenses.py "$1" "target/programs/${2%.exe}-licenses.txt"
}

build() { # target
  local us=$'\x1f'
  # Or panics would name the paths of this computer.
  CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$cargo_home=/cargo$us--remap-path-prefix=$sysroot=/rust$us--remap-path-prefix=$PWD=/benchside" \
    cargo build --locked --profile dist --package benchside --target "$1"
}

# A program needs at least the glibc that it was linked with, so this one is
# linked in the oldest supported Ubuntu. The toolchain and the crates are those
# of this computer.
build_linux() { # target
  local image=benchside-dist-linux
  docker build --quiet --tag "$image" - >/dev/null <<'EOF'
FROM ubuntu:22.04
RUN apt-get update && apt-get install -y --no-install-recommends \
    gcc libasound2-dev libc6-dev pkg-config && rm -rf /var/lib/apt/lists/*
EOF
  # Or Docker would make them, as root.
  mkdir -p "$cargo_home/registry" target/linux
  docker run --rm --user "$(id -u):$(id -g)" \
    --volume "$PWD:/benchside" --workdir /benchside \
    --volume "$sysroot:/rust:ro" \
    --tmpfs /cargo:mode=1777 --volume "$cargo_home/registry:/cargo/registry" \
    --env CARGO_HOME=/cargo --env CARGO_TARGET_DIR=target/linux \
    --env BENCHSIDE_BUILD_ID --env PATH=/rust/bin:/usr/bin:/bin \
    "$image" cargo build --locked --profile dist --package benchside --target "$1"
}

case "${1:-}" in
  linux)
    name=benchside-linux-x86_64
    licenses x86_64-unknown-linux-gnu "$name"
    build_linux x86_64-unknown-linux-gnu
    built=target/linux/x86_64-unknown-linux-gnu/dist/benchside
    libraries=$(objdump -p "$built" | awk '/NEEDED/ {print $2}')
    others=$(grep -vxE 'lib(c|m|gcc_s|asound)\.so\.[0-9]+|ld-linux-x86-64\.so\.2' <<<"$libraries" || true)
    ;;
  windows)
    name=benchside-windows-x86_64.exe
    licenses x86_64-pc-windows-gnu "$name"
    build x86_64-pc-windows-gnu
    built=target/x86_64-pc-windows-gnu/dist/benchside.exe
    libraries=$(x86_64-w64-mingw32-objdump -p "$built" | awk '/DLL Name/ {print $3}' | sort -fu)
    # Those of mingw-w64, which Windows does not have.
    others=$(grep -iE '^lib' <<<"$libraries" || true)
    ;;
  macos)
    name=benchside-macos-arm64
    licenses aarch64-apple-darwin "$name"
    build aarch64-apple-darwin
    built=target/aarch64-apple-darwin/dist/benchside
    libraries=$(otool -L "$built" | awk 'NR > 1 {print $1}')
    others=$(grep -vE '^(/System/Library|/usr/lib)/' <<<"$libraries" || true)
    ;;
  *) die "name one of linux, windows, macos" ;;
esac

[ -n "$libraries" ] || die "cannot tell which libraries $built needs"
[ -z "$others" ] || die "$built needs $others"
if LC_ALL=C grep -qaF "$HOME/" "$built"; then
  die "$built names paths in $HOME"
fi
cp "$built" "target/programs/$name"
ls -l "target/programs/$name" "target/programs/${name%.exe}-licenses.txt"
