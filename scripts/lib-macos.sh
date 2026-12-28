# Shared steps of scripts/package-macos.sh and scripts/merge-universal-macos.sh. Sourced, not run.

die() {
    echo "error: $*" >&2
    exit 1
}

# The Mach-O files of the app bundle, relative to "Frame Rust.app/Contents".
macos_binaries=(
    MacOS/frame-rust
    Helpers/frame-tools
    Frameworks/libmpv.2.dylib
    Frameworks/libframe_mediaremote.dylib
)

# check_binaries <app> <archs>: every Mach-O has exactly <archs> (as `lipo -archs` prints them),
# and only libmpv may link more than system libraries (it is loaded at runtime).
check_binaries() {
    local contents="$1/Contents" want="$2" binary archs libs foreign
    for binary in "${macos_binaries[@]}"; do
        archs="$(lipo -archs "$contents/$binary")"
        [[ "$archs" == "$want" ]] || die "$binary has architectures \`$archs\`, expected \`$want\`"
    done
    for binary in MacOS/frame-rust Helpers/frame-tools Frameworks/libframe_mediaremote.dylib; do
        libs="$(otool -L "$contents/$binary")" || die "otool failed on $binary"
        # Header lines end in ":" (one per architecture in a universal file).
        foreign="$(awk '!/:$/ { print $1 }' <<<"$libs" | grep -Ev '^(/usr/lib/|/System/|@rpath/libframe_mediaremote\.dylib$)' || true)"
        [[ -z "$foreign" ]] || die "$binary links non-system libraries: $foreign"
    done
}

# sign_app <app>: ad-hoc signature, inner code first.
sign_app() {
    local app="$1" contents="$1/Contents"
    codesign --force --sign - --timestamp=none "$contents/Frameworks/libmpv.2.dylib"
    codesign --force --sign - --timestamp=none "$contents/Frameworks/libframe_mediaremote.dylib"
    codesign --force --sign - --timestamp=none "$contents/Helpers/frame-tools"
    codesign --force --sign - --timestamp=none "$app"
    codesign --verify --deep --strict "$app"
}

# make_dmg <app> <dmg>: a compressed DMG with the app and an Applications link.
make_dmg() {
    local app="$1" dmg="$2" staging attempt
    staging="$(mktemp -d)"
    cp -R "$app" "$staging/$(basename "$app")"
    ln -s /Applications "$staging/Applications"
    # hdiutil sometimes fails with "Resource busy" on CI runners; try again.
    for attempt in 1 2 3; do
        rm -f "$dmg"
        if hdiutil create -quiet -format UDZO -fs HFS+ -volname "Frame Rust" -srcfolder "$staging" "$dmg"; then
            break
        fi
        [[ "$attempt" -lt 3 ]] || { rm -rf "$staging"; die "hdiutil create failed"; }
        sleep 5
    done
    rm -rf "$staging"
}
