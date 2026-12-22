//! Bounded runs of the system tools (`osascript`, `pgrep`, `lsof`) the macOS monitors need.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

/// Returns stdout, capped at `max_bytes`, of a command that exits successfully. The command is
/// killed after `timeout` or when `stop` is set.
pub fn run(
    program: &str,
    args: &[&str],
    timeout: Duration,
    max_bytes: u64,
    stop: &AtomicBool,
) -> Option<Vec<u8>> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let reader = thread::spawn(move || {
        let mut output = Vec::new();
        stdout.take(max_bytes).read_to_end(&mut output).ok()?;
        Some(output)
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() < timeout && !stop.load(Ordering::Acquire) => {
                thread::sleep(Duration::from_millis(10));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let output = reader.join().ok().flatten();
    output.filter(|_| status.is_some_and(|s| s.success()))
}
