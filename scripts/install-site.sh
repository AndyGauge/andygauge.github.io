#!/bin/sh
# Download the prebuilt site generator for this machine into bin/, from the
# latest GitHub release (or VERSION=v0.2.0). Used by `make install`; afterwards
# the Makefile runs bin/site instead of compiling with cargo.
#
# REPO picks whose releases to use (default: this repo's `origin`, falling back
# to AndyGauge/andygauge.github.io), so a fork can publish its own.
set -eu

origin=$(git remote get-url origin 2>/dev/null | sed -E 's#(git@github.com:|https://github.com/)##; s#\.git$##') || true
REPO=${REPO:-${origin:-AndyGauge/andygauge.github.io}}
VERSION=${VERSION:-latest}

case "$(uname -s)-$(uname -m)" in
  Linux-x86_64) target=x86_64-unknown-linux-gnu ;;
  Linux-aarch64 | Linux-arm64) target=aarch64-unknown-linux-gnu ;;
  Darwin-x86_64) target=x86_64-apple-darwin ;;
  Darwin-arm64) target=aarch64-apple-darwin ;;
  *)
    echo "No prebuilt generator for $(uname -s) $(uname -m)." >&2
    echo "Windows: download site-x86_64-pc-windows-msvc.zip from https://github.com/$REPO/releases and unzip it into bin/." >&2
    exit 1
    ;;
esac

if [ "$VERSION" = latest ]; then
  base="https://github.com/$REPO/releases/latest/download"
else
  base="https://github.com/$REPO/releases/download/$VERSION"
fi
archive="site-$target.tar.gz"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

echo "Downloading $archive ($VERSION) from $REPO"
curl -fsSL -o "$tmp/$archive" "$base/$archive"
curl -fsSL -o "$tmp/SHA256SUMS" "$base/SHA256SUMS"
expected=$(grep " $archive\$" "$tmp/SHA256SUMS" | cut -d' ' -f1)
if command -v sha256sum >/dev/null; then
  actual=$(sha256sum "$tmp/$archive" | cut -d' ' -f1)
else
  actual=$(shasum -a 256 "$tmp/$archive" | cut -d' ' -f1)
fi
if [ -z "$expected" ] || [ "$expected" != "$actual" ]; then
  echo "Checksum mismatch for $archive" >&2
  exit 1
fi

mkdir -p bin
tar xzf "$tmp/$archive" -C bin
echo "Installed bin/site ($(bin/site --version 2>/dev/null || echo "$VERSION")). Remove bin/ to go back to cargo."
