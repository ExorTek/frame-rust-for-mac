//! Embeds the privacy usage strings in the unbundled macOS binary.

fn main() {
    if let Ok(dir) = std::env::var("CARGO_MANIFEST_DIR") {
        let plist = format!("{dir}/../ui/macos-info.plist");
        println!("cargo:rerun-if-changed={plist}");
        println!("cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,__info_plist,{plist}");
    }
}
