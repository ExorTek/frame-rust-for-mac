#!/usr/bin/env bash
# Packages frame-rust for macOS: an ad-hoc signed "Frame Rust.app" for the host's architecture
# (arm64 or x86_64), inside a DMG. Releases build one app per architecture with --app-only and
# join them with scripts/merge-universal-macos.sh (ADR 0007).
#
# Usage: scripts/package-macos.sh [--app-only] [--arch arm64|x86_64] [tag]
#   --app-only: stop after the signed app, no DMG.
#   --arch: build for this architecture instead of the host's; an Apple Silicon Mac builds the
#           Intel app with `--target x86_64-apple-darwin` (needs that Rust target installed).
#   tag: v<version>[-suffix], e.g. v3.2.0 or v3.2.0-rc1 (ADR 0010). A suffix marks a prerelease.
#        Defaults to v<workspace version>-dev.
#
# Needs third_party/mpv/macos/{libmpv.2.dylib,licenses/} from scripts/build-libmpv-macos.sh.
# Uses only tools that ship with macOS and Xcode (sips, iconutil, plutil, codesign, hdiutil).
#
# Output: "dist/Frame Rust.app"; without --app-only also dist/frame-rust-<tag>-macos-<arch>.dmg and
# dist/SHA256SUMS-macos.txt
set -euo pipefail

# shellcheck source=lib-macos.sh
source "$(dirname "$0")/lib-macos.sh"

app_only=false
arch="$(uname -m)"
while [[ $# -gt 0 ]]; do
    case "$1" in
        --app-only) app_only=true; shift ;;
        --arch) arch="${2:-}"; shift 2 ;;
        *) break ;;
    esac
done

[[ "$(uname -s)" == Darwin && ( "$arch" == arm64 || "$arch" == x86_64 ) ]] ||
    die "this script packages on macOS for arm64 or x86_64 only"
# Rust names the architectures by their triples.
case "$arch" in
    arm64) triple=aarch64-apple-darwin ;;
    x86_64) triple=x86_64-apple-darwin ;;
esac
for tool in cargo sips iconutil plutil codesign hdiutil lipo otool install_name_tool shasum; do
    command -v "$tool" >/dev/null || die "\`$tool\` not found"
done

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

# The workspace version is the first `version = "..."` under [workspace.package].
cargo_version="$(awk '
    /^\[workspace\.package\]/ { in_section = 1; next }
    /^\[/ { in_section = 0 }
    in_section && $1 == "version" { gsub(/"/, "", $3); print $3; exit }
' Cargo.toml)"
[[ -n "$cargo_version" ]] || die "workspace version not found in Cargo.toml"

tag="${1:-v${cargo_version}-dev}"
tag_re='^v([0-9]+\.[0-9]+\.[0-9]+)(-[0-9A-Za-z]+(\.[0-9A-Za-z]+)*)?$'
[[ "$tag" =~ $tag_re ]] || die "tag \`$tag\` does not match v<x.y.z>[-suffix]"
version="${BASH_REMATCH[1]}"
[[ "$version" == "$cargo_version" ]] ||
    die "tag version $version differs from the workspace version $cargo_version"

mpv_dir="$root/third_party/mpv/macos"
[[ -f "$mpv_dir/libmpv.2.dylib" ]] || die "missing $mpv_dir/libmpv.2.dylib; run scripts/build-libmpv-macos.sh"
[[ -d "$mpv_dir/licenses" ]] || die "missing $mpv_dir/licenses; run scripts/build-libmpv-macos.sh"

echo "==> building release binaries"
# The update check compares releases with the tag this build was packaged from.
FRAME_MAC_TAG="$tag" cargo build --release --locked --target "$triple" \
    -p frame-ui -p frame-tools -p frame-mediaremote
built="target/$triple/release"

dist="$root/dist"
app_name="Frame Rust.app"
app="$dist/$app_name"
contents="$app/Contents"
rm -rf "$app"
mkdir -p "$contents/MacOS" "$contents/Helpers" "$contents/Frameworks" "$contents/Resources"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

echo "==> assembling $app"
cp "$built/frame-ui" "$contents/MacOS/frame-rust"
# The worker stays out of Contents/MacOS, so it does not run as the app itself (ADR 0007).
cp "$built/frame-tools" "$contents/Helpers/frame-tools"
cp "$mpv_dir/libmpv.2.dylib" "$contents/Frameworks/libmpv.2.dylib"
# Loaded into /usr/bin/perl by the worker for now playing (ADR 0003); its id must not name the
# build folder.
cp "$built/libframe_mediaremote.dylib" "$contents/Frameworks/libframe_mediaremote.dylib"
install_name_tool -id @rpath/libframe_mediaremote.dylib "$contents/Frameworks/libframe_mediaremote.dylib"
cp LICENSE "$contents/Resources/LICENSE"
cp THIRD_PARTY_NOTICES.txt "$contents/Resources/THIRD_PARTY_NOTICES.txt"
cp -R "$mpv_dir/licenses" "$contents/Resources/licenses"

# The source logo is 256 px, so the icon set stops at 256.
iconset="$tmp/AppIcon.iconset"
mkdir -p "$iconset"
for size in 16 32 128 256; do
    sips -z "$size" "$size" crates/ui/assets/logo.png --out "$iconset/icon_${size}x${size}.png" >/dev/null
done
for size in 16 128; do
    double=$((size * 2))
    sips -z "$double" "$double" crates/ui/assets/logo.png --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$contents/Resources/AppIcon.icns"

plist="$contents/Info.plist"
cp crates/ui/macos-info.plist "$plist"
plutil -insert CFBundleExecutable -string frame-rust "$plist"
plutil -insert CFBundleIconFile -string AppIcon "$plist"
plutil -insert CFBundlePackageType -string APPL "$plist"
plutil -insert CFBundleShortVersionString -string "$version" "$plist"
plutil -insert CFBundleVersion -string "$version" "$plist"
plutil -insert NSHighResolutionCapable -bool true "$plist"
plutil -lint "$plist" >/dev/null

echo "==> checking binaries"
check_binaries "$app" "$arch"

echo "==> ad-hoc signing"
sign_app "$app"

if [[ "$app_only" == true ]]; then
    echo "==> done"
    echo "$app"
    exit 0
fi

echo "==> creating the DMG"
dmg="$dist/frame-rust-$tag-macos-$arch.dmg"
make_dmg "$app" "$dmg"
(cd "$dist" && shasum -a 256 "$(basename "$dmg")" >SHA256SUMS-macos.txt)

echo "==> done"
echo "$app"
echo "$dmg"
