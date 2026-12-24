//! Embeds the privacy usage strings in the unbundled macOS binary.
//! Gives the worker the identity Windows shows for a program. A program without one looks
//! anonymous, to people and to antivirus heuristics.

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos")
        && let Ok(dir) = std::env::var("CARGO_MANIFEST_DIR")
    {
        let plist = format!("{dir}/../ui/macos-info.plist");
        println!("cargo:rerun-if-changed={plist}");
        println!("cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,__info_plist,{plist}");
    }

    #[cfg(target_os = "windows")]
    {
        println!("cargo:rerun-if-changed=../ui/assets/app.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../ui/assets/app.ico");
        res.set("ProductName", "frame-rust");
        res.set("CompanyName", "frame-rust Contributors");
        res.set("FileDescription", "frame-rust wallpaper worker");
        res.set("OriginalFilename", "frame-tools.exe");
        res.set("LegalCopyright", "GPL-3.0-only, frame-rust Contributors");
        if let Err(err) = res.compile() {
            println!("cargo:warning=winresource skipped: {err}");
        }
    }
}
