#!/usr/bin/env bash
# Joins an arm64 and an x86_64 "Frame Rust.app" (from scripts/package-macos.sh --app-only) into
# one universal app and DMG (ADR 0007). Every Mach-O is joined with `lipo -create`, everything
# else comes from the arm64 app, then the app is signed again.
#
# Usage: scripts/merge-universal-macos.sh <arm64 app> <x86_64 app> <tag>
#
# Output: "dist/Frame Rust.app", dist/frame-rust-macos-universal.dmg, the same file as
# dist/frame-rust-<tag>-macos-arm64.dmg (the name installs up to v3.5.0 update from), the Intel
# app alone as dist/frame-rust-<tag>-macos-x86_64.dmg, and dist/SHA256SUMS-macos.txt listing all
# three.
set -euo pipefail

# shellcheck source=lib-macos.sh
source "$(dirname "$0")/lib-macos.sh"

[[ "$(uname -s)" == Darwin ]] || die "this script runs on macOS only"
[[ $# -eq 3 ]] || die "usage: $0 <arm64 app> <x86_64 app> <tag>"
arm_app="$1"
x86_app="$2"
tag="$3"
tag_re='^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z]+(\.[0-9A-Za-z]+)*)?$'
[[ "$tag" =~ $tag_re ]] || die "tag \`$tag\` does not match v<x.y.z>[-suffix]"
for tool in codesign hdiutil lipo otool shasum; do
    command -v "$tool" >/dev/null || die "\`$tool\` not found"
done

check_binaries "$arm_app" arm64
check_binaries "$x86_app" x86_64

root="$(cd "$(dirname "$0")/.." && pwd)"
dist="$root/dist"
app="$dist/Frame Rust.app"
mkdir -p "$dist"
# The inputs may live in dist/ too: build the result next to it, then move it in place.
work="$(mktemp -d "$dist/.universal.XXXXXX")"
trap 'rm -rf "$work"' EXIT

echo "==> joining the architectures"
cp -R "$arm_app" "$work/app"
for binary in "${macos_binaries[@]}"; do
    lipo -create "$arm_app/Contents/$binary" "$x86_app/Contents/$binary" \
        -output "$work/app/Contents/$binary"
done
check_binaries "$work/app" "x86_64 arm64"

echo "==> ad-hoc signing"
rm -rf "$app"
mv "$work/app" "$app"
sign_app "$app"

echo "==> creating the DMG"
dmg="$dist/frame-rust-macos-universal.dmg"
legacy="$dist/frame-rust-$tag-macos-arm64.dmg"
intel="$dist/frame-rust-$tag-macos-x86_64.dmg"
make_dmg "$app" "$dmg"
cp "$dmg" "$legacy"
make_dmg "$x86_app" "$intel"
(cd "$dist" && shasum -a 256 "$(basename "$dmg")" "$(basename "$legacy")" "$(basename "$intel")" \
    >SHA256SUMS-macos.txt)

echo "==> done"
echo "$app"
echo "$dmg"
echo "$legacy"
echo "$intel"
