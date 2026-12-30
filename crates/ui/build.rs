fn main() {
    // Embeds the privacy usage strings in the unbundled macOS binary.
    if let Ok(dir) = std::env::var("CARGO_MANIFEST_DIR") {
        println!("cargo:rerun-if-changed=macos-info.plist");
        println!(
            "cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,__info_plist,{dir}/macos-info.plist"
        );
    }
}
