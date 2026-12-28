#!/usr/bin/env bash
# Packages frame-rust for macOS: an ad-hoc signed "Frame Rust.app" inside a DMG, for the host's
# architecture (arm64 or x86_64).
#
# Usage: scripts/package-macos.sh [tag]
#   tag: v<version>[-suffix], e.g. v3.2.0 or v3.2.0-rc1 (ADR 0010). A suffix marks a prerelease.
#        Defaults to v<workspace version>-dev.
#
# Needs third_party/mpv/macos/{libmpv.2.dylib,licenses/} from scripts/build-libmpv-macos.sh.
# Uses only tools that ship with macOS and Xcode (sips, iconutil, plutil, codesign, hdiutil).
#
# Output: "dist/Frame Rust.app", dist/frame-rust-<tag>-macos-<arch>.dmg, dist/SHA256SUMS-macos.txt
set -euo pipefail

die() {
    echo "error: $*" >&2
    exit 1
}

arch="$(uname -m)"
[[ "$(uname -s)" == Darwin && ( "$arch" == arm64 || "$arch" == x86_64 ) ]] ||
    die "this script packages on macOS (arm64 or x86_64) only"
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
FRAME_MAC_TAG="$tag" cargo build --release --locked -p frame-ui -p frame-tools -p frame-mediaremote

dist="$root/dist"
app_name="Frame Rust.app"
app="$dist/$app_name"
contents="$app/Contents"
rm -rf "$app"
mkdir -p "$contents/MacOS" "$contents/Helpers" "$contents/Frameworks" "$contents/Resources"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

echo "==> assembling $app"
cp target/release/frame-ui "$contents/MacOS/frame-rust"
# The worker stays out of Contents/MacOS, so it does not run as the app itself (ADR 0007).
cp target/release/frame-tools "$contents/Helpers/frame-tools"
cp "$mpv_dir/libmpv.2.dylib" "$contents/Frameworks/libmpv.2.dylib"
# Loaded into /usr/bin/perl by the worker for now playing (ADR 0003); its id must not name the
# build folder.
cp target/release/libframe_mediaremote.dylib "$contents/Frameworks/libframe_mediaremote.dylib"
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
for binary in "$contents/MacOS/frame-rust" "$contents/Helpers/frame-tools" "$contents/Frameworks/libmpv.2.dylib" "$contents/Frameworks/libframe_mediaremote.dylib"; do
    archs="$(lipo -archs "$binary")"
    [[ "$archs" == "$arch" ]] || die "$binary has architectures \`$archs\`, expected $arch"
done
for binary in "$contents/MacOS/frame-rust" "$contents/Helpers/frame-tools" "$contents/Frameworks/libframe_mediaremote.dylib"; do
    # libmpv is loaded at runtime, so only system libraries may be linked.
    libs="$(otool -L "$binary")" || die "otool failed on $binary"
    foreign="$(tail -n +2 <<<"$libs" | awk '{ print $1 }' | grep -Ev '^(/usr/lib/|/System/|@rpath/libframe_mediaremote\.dylib$)' || true)"
    [[ -z "$foreign" ]] || die "$binary links non-system libraries: $foreign"
done

echo "==> ad-hoc signing"
codesign --force --sign - --timestamp=none "$contents/Frameworks/libmpv.2.dylib"
codesign --force --sign - --timestamp=none "$contents/Frameworks/libframe_mediaremote.dylib"
codesign --force --sign - --timestamp=none "$contents/Helpers/frame-tools"
codesign --force --sign - --timestamp=none "$app"
codesign --verify --deep --strict "$app"

echo "==> creating the DMG"
dmg="$dist/frame-rust-$tag-macos-$arch.dmg"
staging="$tmp/dmg"
mkdir -p "$staging"
cp -R "$app" "$staging/$app_name"
ln -s /Applications "$staging/Applications"
# hdiutil sometimes fails with "Resource busy" on CI runners; try again.
for attempt in 1 2 3; do
    rm -f "$dmg"
    if hdiutil create -quiet -format UDZO -fs HFS+ -volname "Frame Rust" -srcfolder "$staging" "$dmg"; then
        break
    fi
    [[ "$attempt" -lt 3 ]] || die "hdiutil create failed"
    sleep 5
done

(cd "$dist" && shasum -a 256 "$(basename "$dmg")" >SHA256SUMS-macos.txt)

echo "==> done"
echo "$app"
echo "$dmg"
