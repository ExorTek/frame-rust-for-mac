//! Workspace automation tasks (`cargo xtask <command>`).

use std::env;
use std::process::{Command, ExitCode};

mod macos_dev;
mod sync;

fn main() -> ExitCode {
    let task = env::args().nth(1).unwrap_or_else(|| "ci".to_string());
    let result = match task.as_str() {
        "fmt" => run_cargo(&["fmt", "--all"]),
        "fmt-check" => run_cargo(&["fmt", "--all", "--", "--check"]),
        "clippy" => run_clippy(),
        "clippy-x86" => run_clippy_x86(),
        "test" => run_tests(),
        "ci" | "check" => run_ci(),
        "check-removed" => sync::check_removed(),
        "check-platform" => sync::check_platform(),
        "sync-upstream" => sync::sync_upstream(&env::args().skip(2).collect::<Vec<_>>()),
        "dev" => macos_dev::run_dev(env::args().skip(2).collect()),
        "help" | "--help" | "-h" => {
            print_help();
            Ok(())
        }
        other => {
            eprintln!("Unknown xtask command: {other}");
            print_help();
            Err(())
        }
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(()) => ExitCode::FAILURE,
    }
}

fn run_ci() -> Result<(), ()> {
    sync::check_removed()?;
    sync::check_platform()?;
    run_cargo(&["fmt", "--all", "--", "--check"])?;
    run_clippy()?;
    run_clippy_x86()?;
    run_tests()
}

/// The release DMG is universal, so the Intel half must build too (ADR 0007). Needs
/// `rustup target add x86_64-apple-darwin`.
fn run_clippy_x86() -> Result<(), ()> {
    run_cargo(&[
        "clippy",
        "--locked",
        "--workspace",
        "--all-targets",
        "--target",
        "x86_64-apple-darwin",
        "--",
        "-D",
        "warnings",
    ])
}

fn run_clippy() -> Result<(), ()> {
    let mut args = vec!["clippy"];
    append_package_selection(&mut args);
    args.extend(["--all-targets", "--", "-D", "warnings"]);
    run_cargo(&args)
}

fn run_tests() -> Result<(), ()> {
    let mut args = vec!["test"];
    append_package_selection(&mut args);
    run_cargo(&args)
}

fn append_package_selection(args: &mut Vec<&str>) {
    args.extend(["--locked", "--workspace"]);
}

fn run_cargo(args: &[&str]) -> Result<(), ()> {
    let cargo = env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    eprintln!("> {cargo} {}", args.join(" "));
    let status = Command::new(cargo).args(args).status().map_err(|err| {
        eprintln!("Failed to run cargo: {err}");
    })?;
    if status.success() { Ok(()) } else { Err(()) }
}

fn print_help() {
    eprintln!(
        "Usage: cargo xtask <command>\n\n\
         Commands:\n  \
           fmt        Run `cargo fmt --all`\n  \
           fmt-check  Verify formatting without modifying files\n  \
           clippy     Run strict Clippy on the workspace (--locked)\n  \
           test       Run tests for the workspace (--locked)\n  \
           clippy-x86 Strict Clippy for x86_64-apple-darwin (the Intel half of the DMG)\n  \
           ci         Run check-removed, check-platform, fmt-check, clippy, clippy-x86 and test (default)\n  \
           check-removed  Fail while a path from xtask/removed-paths.txt is tracked\n  \
           check-platform  Fail while code is gated on the target operating system (ADR 0009)\n  \
           sync-upstream [<ref>]  Merge <ref> (default upstream/main) for a sync PR (ADR 0009)\n  \
           check      Alias for ci\n  \
           dev        Rebuild and restart frame-ui on Rust changes, UI assets live"
    );
}
