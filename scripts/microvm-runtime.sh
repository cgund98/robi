#!/bin/sh
# Fetches the pinned microsandbox runtime (msb + libkrunfw) into
# ~/.robi/microvm/runtime/, for `robi-api` and the TUI in development. The Tauri
# bundle ships the same artifacts.
#
# The tarball is checked against the `checksums.sha256` published with the same
# release, and `runtime.sha256` is written beside the files: the preflight in
# `agent/sandbox/microvm/runtime.rs` refuses a runtime that no longer matches it.
# Robi never downloads a runtime at run time.
#
# MSB_VERSION is the one pin. Change it with the `microsandbox` dependency in
# crates/robi/Cargo.toml, in the same commit.
set -eu

MSB_VERSION="${MSB_VERSION:-0.8.4}"
REPO="superradcompany/microsandbox"
DEST="${MSB_RUNTIME_DIR:-$HOME/.robi/microvm/runtime}"

case "$(uname -s)-$(uname -m)" in
  Darwin-arm64) PLATFORM="darwin-aarch64" ;;
  Linux-x86_64) PLATFORM="linux-x86_64" ;;
  Linux-aarch64 | Linux-arm64) PLATFORM="linux-aarch64" ;;
  *)
    echo "microvm-runtime: no runtime for $(uname -s) $(uname -m) (Intel Macs cannot run it)" >&2
    exit 1
    ;;
esac

ARCHIVE="microsandbox-$PLATFORM.tar.gz"
BASE="https://github.com/$REPO/releases/download/v$MSB_VERSION"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

echo "Fetching $ARCHIVE v$MSB_VERSION"
curl -fsSL -o "$WORK/$ARCHIVE" "$BASE/$ARCHIVE"
curl -fsSL -o "$WORK/checksums.sha256" "$BASE/checksums.sha256"

EXPECTED="$(awk -v name="$ARCHIVE" '$2 == name || $2 == "*" name { print $1 }' "$WORK/checksums.sha256")"
if [ -z "$EXPECTED" ]; then
  echo "microvm-runtime: $ARCHIVE is not in the release's checksums.sha256" >&2
  exit 1
fi
ACTUAL="$(shasum -a 256 "$WORK/$ARCHIVE" | awk '{ print $1 }')"
if [ "$EXPECTED" != "$ACTUAL" ]; then
  echo "microvm-runtime: checksum mismatch for $ARCHIVE" >&2
  echo "  expected $EXPECTED" >&2
  echo "  actual   $ACTUAL" >&2
  exit 1
fi

mkdir -p "$WORK/extract"
tar -xzf "$WORK/$ARCHIVE" -C "$WORK/extract"
MSB="$(find "$WORK/extract" -type f -name msb | head -n 1)"
FW="$(find "$WORK/extract" -type f -name 'libkrunfw*' | sort | head -n 1)"
if [ -z "$MSB" ] || [ -z "$FW" ]; then
  echo "microvm-runtime: the archive holds no msb or libkrunfw" >&2
  exit 1
fi

mkdir -p "$DEST"
chmod 700 "$DEST"
rm -f "$DEST"/msb "$DEST"/msb-robi "$DEST"/libkrunfw* "$DEST"/runtime.sha256
cp "$MSB" "$DEST/msb"
cp "$FW" "$DEST/$(basename "$FW")"
chmod 755 "$DEST/msb"

# The pinned digests of the two files as installed.
( cd "$DEST" && shasum -a 256 msb "$(basename "$FW")" > runtime.sha256 )
echo "Installed msb $MSB_VERSION in $DEST"
cat "$DEST/runtime.sha256"
