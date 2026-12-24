fn main() {
    // Embeds the privacy usage strings in the unbundled macOS binary.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos")
        && let Ok(dir) = std::env::var("CARGO_MANIFEST_DIR")
    {
        println!("cargo:rerun-if-changed=macos-info.plist");
        println!(
            "cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,__info_plist,{dir}/macos-info.plist"
        );
    }

    #[cfg(target_os = "windows")]
    {
        println!("cargo:rerun-if-changed=assets/app.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/app.ico");
        res.set("ProductName", "frame-rust");
        res.set("CompanyName", "frame-rust Contributors");
        res.set("OriginalFilename", "frame-rust.exe");
        res.set("LegalCopyright", "GPL-3.0-only, frame-rust Contributors");
        res.set(
            "FileDescription",
            "frame-rust — Windows Live Wallpaper Engine",
        );
        if let Err(err) = res.compile() {
            println!("cargo:warning=winresource skipped: {err}");
        }
    }
}
