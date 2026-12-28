//! Compiles in every widget under `builtin/`, so that adding one is adding a folder.

use std::fmt::Write as _;
use std::path::PathBuf;

fn main() {
    let root = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("set by Cargo"));
    let builtin = root.join("builtin");
    println!("cargo:rerun-if-changed=builtin");
    let mut ids: Vec<String> = std::fs::read_dir(&builtin)
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.path().join("widget.json").is_file())
                .filter_map(|entry| entry.file_name().into_string().ok())
                .collect()
        })
        .unwrap_or_default();
    ids.sort();
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("set by Cargo"));
    let mut list = String::from("pub(crate) const BUILTIN: &[(&str, &str)] = &[\n");
    for id in ids {
        let path = builtin.join(&id).join("widget.json");
        println!("cargo:rerun-if-changed={}", path.display());
        // Without the indentation: a third of the size, and JSON has no line breaks in strings.
        let text = std::fs::read_to_string(&path).expect("readable widget.json");
        let packed: String = text.lines().map(str::trim).collect();
        let to = out.join(format!("{id}.json"));
        std::fs::write(&to, packed).expect("writable out dir");
        let _ = writeln!(
            list,
            "    ({id:?}, include_str!({:?})),",
            to.display().to_string()
        );
    }
    list.push_str("];\n");
    std::fs::write(out.join("builtin.rs"), list).expect("writable out dir");
}
