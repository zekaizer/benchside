#!/usr/bin/env bash
# Rebuild vendor/<crate> from its pristine crates.io release plus
# vendor/patches/<crate>/*.patch (applied in name order). The patches are the
# source of truth; vendor/<crate> is committed so builds stay offline.
#
#   tools/vendor.sh [crate...]          regenerate (default: all)
#   tools/vendor.sh --check [crate...]  verify vendor/<crate> matches
#   tools/vendor.sh --pristine DIR crate   unpack the release into DIR, unpatched
#
# Upgrading: bump the version below, regenerate, fix any rejected hunks in the
# patches, and update Cargo.lock.
set -euo pipefail

declare -A VERSION=(
  [nusb]=0.2.9
)
# Release files not kept in vendor/.
DROP=(.cargo_vcs_info.json Cargo.toml.orig Cargo.lock .github .cargo .gitignore)

ROOT=$(cd "$(dirname "$0")/.." && pwd)

unpack() { # crate dir
  local c=$1 dir=$2 v=${VERSION[$1]}
  mkdir -p "$dir"
  curl -sSfL "https://static.crates.io/crates/$c/$c-$v.crate" | tar xz -C "$dir" --strip-components=1
  (cd "$dir" && rm -rf "${DROP[@]}")
}

build() { # crate dir
  unpack "$1" "$2"
  for p in "$ROOT/vendor/patches/$1"/*.patch; do
    [ -e "$p" ] || continue
    git -C "$2" apply --unsafe-paths -p1 "$p" || { echo "patch failed: $p" >&2; return 1; }
  done
}

mode=write
case "${1:-}" in
  --check) mode=check; shift ;;
  --pristine) unpack "$3" "$2"; exit 0 ;;
esac
crates=("$@")
[ ${#crates[@]} -gt 0 ] || crates=("${!VERSION[@]}")

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
status=0
for c in "${crates[@]}"; do
  build "$c" "$tmp/$c"
  if [ $mode = check ]; then
    if diff -r "$tmp/$c" "$ROOT/vendor/$c" >/dev/null; then
      echo "$c ${VERSION[$c]}: matches"
    else
      echo "$c ${VERSION[$c]}: vendor/$c differs from release + patches" >&2
      status=1
    fi
  else
    rm -rf "$ROOT/vendor/$c"
    cp -r "$tmp/$c" "$ROOT/vendor/$c"
    echo "$c ${VERSION[$c]}: written"
  fi
done
exit $status
