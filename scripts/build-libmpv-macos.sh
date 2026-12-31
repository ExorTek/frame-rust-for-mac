#!/usr/bin/env bash
# Builds the LGPL libmpv that frame-rust loads on macOS, for the host's architecture
# (Apple Silicon or Intel).
#
# Every dependency is linked statically into one libmpv.2.dylib, so the result only needs system
# libraries. Sources are fetched by commit hash. Needs Xcode, meson, ninja and pkgconf, plus nasm
# on Intel.
#
# Output: third_party/mpv/macos/{libmpv.2.dylib,licenses/}
set -euo pipefail

arch="$(uname -m)"
[[ "$(uname -s)" == Darwin && ( "$arch" == arm64 || "$arch" == x86_64 ) ]] || {
    echo "error: this script builds on macOS (arm64 or x86_64) only" >&2
    exit 1
}
tools=(git meson ninja pkg-config xcrun python3)
# FFmpeg and dav1d assemble their x86 code with nasm.
[[ "$arch" != x86_64 ]] || tools+=(nasm)
for tool in "${tools[@]}"; do
    command -v "$tool" >/dev/null || { echo "error: \`$tool\` not found" >&2; exit 1; }
done

root="$(cd "$(dirname "$0")/.." && pwd)"
work="$root/target/libmpv-macos"
src="$work/src"
prefix="$work/prefix"
out="$root/third_party/mpv/macos"
jobs="$(sysctl -n hw.ncpu)"

export MACOSX_DEPLOYMENT_TARGET=14.0
export CFLAGS="-mmacosx-version-min=14.0"
export CXXFLAGS="$CFLAGS" OBJCFLAGS="$CFLAGS" LDFLAGS="$CFLAGS"
# Only our static libraries are visible to pkg-config, never Homebrew's.
export PKG_CONFIG_LIBDIR="$prefix/lib/pkgconfig"
unset PKG_CONFIG_PATH CPATH LIBRARY_PATH

# fetch <name> <repository> <commit>
fetch() {
    local dir="$src/$1"
    if [[ "$(git -C "$dir" rev-parse HEAD 2>/dev/null || true)" != "$3" ]]; then
        rm -rf "$dir"
        git init -q "$dir"
        git -C "$dir" fetch -q --depth 1 "$2" "$3"
        git -C "$dir" checkout -q FETCH_HEAD
    fi
}

# meson_static <name> [options...]
meson_static() {
    local name="$1"
    shift
    rm -rf "$work/build/$name"
    meson setup "$work/build/$name" "$src/$name" --prefix="$prefix" --libdir=lib \
        --buildtype=release --default-library=static --wrap-mode=nodownload "$@"
    meson install -C "$work/build/$name"
}

mkdir -p "$src" "$work/build"
rm -rf "$prefix"

# FreeType 2.14.3 (FTL)
fetch freetype https://github.com/freetype/freetype 0a0221a1347e2f1e07c395263540026e9a0aa7c7
# FriBidi 1.0.18 (LGPL-2.1+)
fetch fribidi https://github.com/fribidi/fribidi 15393e4937aa95bcf865d92143735746aeb654fa
# HarfBuzz 15.2.0 (MIT)
fetch harfbuzz https://github.com/harfbuzz/harfbuzz ed51d202cfd0c29372d3ee056eb0dc715688a410
# libass 0.17.5 (ISC)
fetch libass https://github.com/libass/libass 4a05d8127f525943ebf45fdc6497c9e665947f0d
# dav1d 1.5.5 (BSD-2-Clause)
fetch dav1d https://code.videolan.org/videolan/dav1d.git 6c7bee685677fd997a431302be4fea8ea4017606
# FFmpeg n9.1 (LGPL-2.1+)
fetch ffmpeg https://github.com/FFmpeg/FFmpeg 74e4393595cf2b5857f0da925c4e0dd74ea306e5
# libplacebo v7.387.0 (LGPL-2.1+), submodules pinned by the commit
fetch libplacebo https://github.com/haasn/libplacebo 275f7dea27924cdd34ab2e6c20e448b6bc4fab65
git -C "$src/libplacebo" submodule update -q --init --depth 1
# mpv v0.42.0 (LGPL-2.1+ with -Dgpl=false)
fetch mpv https://github.com/mpv-player/mpv b0841e8c4d156b8403dc1876c4cbd9011eb583f3

# mpv 0.42.0 only compiles its MetalLayer class with Vulkan, but view.swift always names it.
# MetalLayer subclasses CAMetalLayer and the check only reads isOpaque, so use the superclass.
sed -i '' 's/layer as? MetalLayer/layer as? CAMetalLayer/' "$src/mpv/video/out/mac/view.swift"

# FFmpeg copies every attachment of a decoded VideoToolbox picture (an IPC round trip into its
# IOSurface) only to build a colour space from the matrix, primaries and transfer function it has
# just set itself. Build that dictionary from those values instead (ADR 0017). The colour space
# came out equal for BT.601, BT.709, gamma 2.2, PQ, HLG and untagged H.264 and HEVC clips.
git -C "$src/ffmpeg" checkout -q -- .
git -C "$src/ffmpeg" apply <<'PATCH'
diff --git a/libavutil/hwcontext_videotoolbox.c b/libavutil/hwcontext_videotoolbox.c
index 5add409..eaad489 100644
--- a/libavutil/hwcontext_videotoolbox.c
+++ b/libavutil/hwcontext_videotoolbox.c
@@ -634,8 +634,25 @@ static int vt_pixbuf_set_colorspace(void *log_ctx,
 #if (TARGET_OS_OSX && __MAC_OS_X_VERSION_MAX_ALLOWED >= 100800) || \
     (TARGET_OS_IOS && __IPHONE_OS_VERSION_MAX_ALLOWED >= 100000)
     if (__builtin_available(macOS 10.8, iOS 10, *)) {
-        CFDictionaryRef attachments =
-            vt_cv_buffer_copy_attachments(pixbuf, kCVAttachmentMode_ShouldPropagate);
+        // frame-rust: build the dictionary from the values set above instead of copying every
+        // attachment of the buffer, an IPC round trip into its IOSurface per decoded picture.
+        CFMutableDictionaryRef attachments =
+            CFDictionaryCreateMutable(NULL, 4, &kCFTypeDictionaryKeyCallBacks,
+                                      &kCFTypeDictionaryValueCallBacks);
+
+        if (attachments) {
+            if (colormatrix)
+                CFDictionarySetValue(attachments, kCVImageBufferYCbCrMatrixKey, colormatrix);
+            if (colorpri)
+                CFDictionarySetValue(attachments, kCVImageBufferColorPrimariesKey, colorpri);
+            if (colortrc)
+                CFDictionarySetValue(attachments, kCVImageBufferTransferFunctionKey, colortrc);
+            if (gamma != 0) {
+                CFNumberRef gamma_level = CFNumberCreate(NULL, kCFNumberFloat32Type, &gamma);
+                CFDictionarySetValue(attachments, kCVImageBufferGammaLevelKey, gamma_level);
+                CFRelease(gamma_level);
+            }
+        }
 
         if (attachments) {
             colorspace =
PATCH

meson_static freetype -Dharfbuzz=disabled -Dpng=disabled -Dbzip2=disabled -Dbrotli=disabled \
    -Dzlib=system
meson_static fribidi -Ddocs=false -Dtests=false -Dbin=false
meson_static harfbuzz -Dfreetype=enabled -Dglib=disabled -Dgobject=disabled -Dcairo=disabled \
    -Dicu=disabled -Dtests=disabled -Ddocs=disabled -Dutilities=disabled
meson_static libass -Dfontconfig=disabled -Dcoretext=enabled -Dlibunibreak=disabled
meson_static dav1d -Denable_tools=false -Denable_tests=false

# Local files only: no network protocols. No GPL, nonfree or version3 code. The one encoder,
# mjpeg, lets `vo=image` write video thumbnails (`frame-tools video-thumb`).
rm -rf "$work/build/ffmpeg"
mkdir -p "$work/build/ffmpeg"
(
    cd "$work/build/ffmpeg"
    "$src/ffmpeg/configure" --prefix="$prefix" --cc=clang \
        --extra-cflags="$CFLAGS" --extra-ldflags="$LDFLAGS" \
        --enable-static --disable-shared --enable-pic \
        --disable-programs --disable-doc --disable-debug \
        --disable-network --disable-autodetect --disable-avdevice \
        --disable-encoders --enable-encoder=mjpeg --disable-muxers \
        --enable-pthreads --enable-zlib --enable-iconv --enable-libdav1d \
        --enable-videotoolbox --enable-audiotoolbox
    make -j"$jobs"
    make install
)

meson_static libplacebo -Dopengl=enabled -Dvulkan=disabled -Dd3d11=disabled -Dshaderc=disabled \
    -Dglslang=disabled -Dlcms=disabled -Dlibdovi=disabled -Dxxhash=disabled -Dunwind=disabled \
    -Ddemos=false -Dtests=false

# Pull in the static libraries' own dependencies. (--prefer-static would also demand static
# system libraries, which macOS does not have.)
printf '#!/bin/sh\nexec "%s" --static "$@"\n' "$(command -v pkg-config)" >"$work/pkg-config-static"
chmod +x "$work/pkg-config-static"
export PKG_CONFIG="$work/pkg-config-static"

rm -rf "$work/build/mpv"
meson setup "$work/build/mpv" "$src/mpv" --prefix="$prefix" --libdir=lib --buildtype=release \
    --default-library=shared --wrap-mode=nodownload --auto-features=disabled \
    -Dgpl=false -Dlibmpv=true -Dcplayer=false -Dbuild-date=false \
    -Diconv=enabled -Dzlib=enabled \
    -Dcoreaudio=enabled -Dcocoa=enabled -Dswift-build=enabled \
    -Dgl=enabled -Dplain-gl=enabled -Dgl-cocoa=enabled -Dvideotoolbox-gl=enabled
meson install -C "$work/build/mpv"

rm -rf "$out"
mkdir -p "$out/licenses"
dylib="$out/libmpv.2.dylib"
cp "$prefix/lib/libmpv.2.dylib" "$dylib"
install_name_tool -id @rpath/libmpv.2.dylib "$dylib"
strip -x "$dylib"
codesign --force --sign - "$dylib"

cp "$src/mpv/Copyright" "$out/licenses/mpv-Copyright"
cp "$src/mpv/LICENSE.LGPL" "$out/licenses/mpv-LICENSE.LGPL"
cp "$src/ffmpeg/COPYING.LGPLv2.1" "$out/licenses/ffmpeg-COPYING.LGPLv2.1"
cp "$src/libplacebo/LICENSE" "$out/licenses/libplacebo-LICENSE"
cp "$src/libass/COPYING" "$out/licenses/libass-COPYING"
cp "$src/dav1d/COPYING" "$out/licenses/dav1d-COPYING"
cp "$src/freetype/docs/FTL.TXT" "$out/licenses/freetype-FTL.TXT"
cp "$src/fribidi/COPYING" "$out/licenses/fribidi-COPYING"
cp "$src/harfbuzz/COPYING" "$out/licenses/harfbuzz-COPYING"

# Fail loudly if the result is not what we intend to ship.
fail() { echo "error: $1" >&2; exit 1; }
for flag in CONFIG_GPL CONFIG_NONFREE CONFIG_VERSION3; do
    grep -q "#define $flag 0" "$work/build/ffmpeg/config.h" || fail "FFmpeg $flag is not 0"
done
grep -q "#define CONFIG_MJPEG_ENCODER 1" "$work/build/ffmpeg/config_components.h" ||
    fail "FFmpeg has no mjpeg encoder (video thumbnails need it)"
grep -q "#define HAVE_GPL 0" "$work/build/mpv/config.h" || fail "mpv was built with GPL code"
[[ "$(lipo -archs "$dylib")" == "$arch" ]] || fail "dylib is not $arch only"
vtool -show-build "$dylib" | grep -q "minos 14.0" || fail "minimum macOS version is not 14.0"
foreign="$(otool -L "$dylib" | tail -n +3 | awk '{print $1}' | grep -vE '^(/usr/lib/|/System/)' || true)"
[[ -z "$foreign" ]] || fail "non-system dependencies: $foreign"

echo "built $dylib"
