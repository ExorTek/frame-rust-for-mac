//! A small HTTPS GET through the system's `curl`, which follows the proxy set in the environment.
//! The address is one argument of a fixed command line: no shell reads it.

use std::process::{Command, Stdio};

/// Largest answer kept.
const MAX_BYTES: usize = 2 * 1024 * 1024;

/// # Errors
/// When `curl` cannot be started, the server cannot be reached or answers with an error.
pub fn get(host: &str, path: &str) -> Result<Vec<u8>, String> {
    if host.is_empty() || host.contains(['/', '@', ' ']) || !path.starts_with('/') {
        return Err(format!("not an address: {host}{path}"));
    }
    let output = Command::new("/usr/bin/curl")
        .args([
            "--silent",
            "--show-error",
            "--fail",
            "--location",
            "--proto",
            "=https",
            "--max-time",
            "20",
            "--max-filesize",
            &MAX_BYTES.to_string(),
        ])
        .arg(format!("https://{host}{path}"))
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("curl: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    Ok(output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_odd_addresses() {
        assert!(get("evil.example/x", "/").is_err());
        assert!(get("user@host", "/").is_err());
        assert!(get("api.example", "no-slash").is_err());
    }
}
