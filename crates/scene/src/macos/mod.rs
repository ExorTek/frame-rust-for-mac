//! Fork-owned scene code (ADR 0014). `project` is compiled on every target because `project.rs`
//! re-exports `MAX_PROJECT_JSON_BYTES` and `is_inside_dir` everywhere; `paths` is macOS only.

#[cfg(target_os = "macos")]
pub mod paths;
pub mod project;
