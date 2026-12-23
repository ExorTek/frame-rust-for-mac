//! Bounded runs of the system tools (`osascript`, `lsof`) the macOS monitors need.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

/// How often a waiting call looks at the stop flag.
const STOP_CHECK: Duration = Duration::from_millis(100);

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
    let (sender, receiver) = mpsc::channel();
    // Stdout ends when the command exits; the pipe closes when the reader returns, so a command
    // that writes past `max_bytes` gets `SIGPIPE` instead of blocking.
    let reader = thread::spawn(move || {
        let mut output = Vec::new();
        let read = stdout.take(max_bytes).read_to_end(&mut output).is_ok();
        let _ = sender.send(read.then_some(output));
    });
    let deadline = Instant::now() + timeout;
    let output = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || stop.load(Ordering::Acquire) {
            break None;
        }
        match receiver.recv_timeout(left.min(STOP_CHECK)) {
            Ok(output) => break Some(output),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break Some(None),
        }
    };
    let Some(output) = output else {
        let _ = child.kill();
        let _ = child.wait();
        let _ = reader.join();
        return None;
    };
    let status = child.wait().ok();
    let _ = reader.join();
    output.filter(|_| status.is_some_and(|s| s.success()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_of_a_successful_command_is_returned() {
        let stop = AtomicBool::new(false);
        let out = run("/bin/echo", &["hi"], Duration::from_secs(5), 64, &stop);
        assert_eq!(out.as_deref(), Some(&b"hi\n"[..]));
    }

    #[test]
    fn a_failing_command_returns_nothing() {
        let stop = AtomicBool::new(false);
        assert!(run("/usr/bin/false", &[], Duration::from_secs(5), 64, &stop).is_none());
    }

    #[test]
    fn a_slow_command_is_killed_at_the_timeout() {
        let stop = AtomicBool::new(false);
        let started = Instant::now();
        let out = run("/bin/sleep", &["10"], Duration::from_millis(200), 64, &stop);
        assert!(out.is_none());
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn the_stop_flag_kills_the_command() {
        let stop = AtomicBool::new(true);
        let started = Instant::now();
        assert!(run("/bin/sleep", &["10"], Duration::from_secs(30), 64, &stop).is_none());
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
