//! HTTPS requests through the system `/usr/bin/curl` (no new dependency, system trust store
//! and proxy settings). Only `https://` URLs are accepted, also across redirects.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

const CURL: &str = "/usr/bin/curl";
const USER_AGENT: &str = concat!("frame-rust/", env!("CARGO_PKG_VERSION"), " (Macintosh)");

/// Arguments shared by every request. `url` must already be checked to start with `https://`;
/// it follows `--` so it is never read as an option. `-q` must come first: it stops curl from
/// reading `~/.curlrc`, which could add `--insecure` or a proxy.
fn args(url: &str, timeout: Duration) -> Vec<String> {
    vec![
        "-q".into(),
        "--proto".into(),
        "=https".into(),
        "--proto-redir".into(),
        "=https".into(),
        "--tlsv1.2".into(),
        "--fail".into(),
        "--silent".into(),
        "--show-error".into(),
        "--location".into(),
        "--max-redirs".into(),
        "5".into(),
        "--max-time".into(),
        timeout.as_secs().max(1).to_string(),
        "--user-agent".into(),
        USER_AGENT.into(),
        "--".into(),
        url.into(),
    ]
}

fn check_url(url: &str) -> Result<(), String> {
    if url.starts_with("https://") && !url.chars().any(char::is_whitespace) {
        Ok(())
    } else {
        Err(format!("refusing non-HTTPS URL `{url}`"))
    }
}

/// Returns the response body, refusing bodies larger than `max_bytes`.
pub(crate) fn get(url: &str, max_bytes: u64, timeout: Duration) -> Result<Vec<u8>, String> {
    check_url(url)?;
    let child = Command::new(CURL)
        .args(args(url, timeout))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run {CURL}: {e}"))?;
    read_body(child, url, max_bytes)
}

/// Posts `form_body` as `application/x-www-form-urlencoded` and returns the response body,
/// refusing bodies larger than `max_bytes`. The body goes through stdin, never through argv.
pub(crate) fn post_form(
    url: &str,
    form_body: &str,
    max_bytes: u64,
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    check_url(url)?;
    let mut child = Command::new(CURL)
        .args(post_form_args(url, timeout))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run {CURL}: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        // The body is a short form, far below the pipe buffer; dropping `stdin` sends EOF.
        if let Err(e) = stdin.write_all(form_body.as_bytes()) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("curl write failed: {e}"));
        }
    }
    read_body(child, url, max_bytes)
}

fn post_form_args(url: &str, timeout: Duration) -> Vec<String> {
    let mut args = args(url, timeout);
    let tail = args.split_off(args.len() - 2);
    args.extend(
        [
            "--header",
            "Content-Type: application/x-www-form-urlencoded",
            "--data-binary",
            "@-",
        ]
        .map(String::from),
    );
    args.extend(tail);
    args
}

fn read_body(mut child: std::process::Child, url: &str, max_bytes: u64) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        stdout
            .take(max_bytes + 1)
            .read_to_end(&mut body)
            .map_err(|e| format!("curl read failed: {e}"))?;
    }
    if body.len() as u64 > max_bytes {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!(
            "response from `{url}` is larger than {max_bytes} bytes"
        ));
    }
    finish(child, url)?;
    Ok(body)
}

/// Downloads `url` into the file `dest` (created or replaced). Stops curl and returns
/// `Err("cancelled")` once `cancelled` returns `true`.
pub(crate) fn download(
    url: &str,
    dest: &Path,
    timeout: Duration,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), String> {
    check_url(url)?;
    let mut args = args(url, timeout);
    let tail = args.split_off(args.len() - 2);
    args.push("--output".into());
    args.push(dest.to_string_lossy().into_owned());
    args.extend(tail);
    let mut child = Command::new(CURL)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run {CURL}: {e}"))?;
    // `--silent --show-error` writes one short error line at most, so the stderr pipe cannot fill
    // up while curl runs.
    loop {
        if child
            .try_wait()
            .map_err(|e| format!("curl wait failed: {e}"))?
            .is_some()
        {
            return finish(child, url);
        }
        if cancelled() {
            // Not reaped yet, so the PID is still curl's.
            let _ = child.kill();
            let _ = child.wait();
            return Err("cancelled".to_string());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn finish(mut child: std::process::Child, url: &str) -> Result<(), String> {
    let mut err = String::new();
    if let Some(stderr) = child.stderr.take() {
        let _ = stderr.take(4096).read_to_string(&mut err);
    }
    let status = child.wait().map_err(|e| format!("curl wait failed: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        let err = err.trim();
        Err(if err.is_empty() {
            format!("download of `{url}` failed ({status})")
        } else {
            format!("download of `{url}` failed: {err}")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_urls_are_requested() {
        assert!(check_url("https://steamcommunity.com/workshop/").is_ok());
        assert!(check_url("http://steamcommunity.com/").is_err());
        assert!(check_url("file:///etc/passwd").is_err());
        assert!(check_url("-K/etc/passwd").is_err());
        assert!(check_url("https://a.b/ -o x").is_err());
    }

    #[test]
    fn url_follows_the_end_of_options() {
        let a = args("https://example.com/x", Duration::from_secs(30));
        assert_eq!(a[a.len() - 2], "--");
        assert_eq!(a[a.len() - 1], "https://example.com/x");
        assert!(a.windows(2).any(|w| w == ["--proto-redir", "=https"]));
    }

    #[test]
    fn form_post_reads_the_body_from_stdin() {
        let a = post_form_args("https://example.com/x", Duration::from_secs(30));
        assert_eq!(a[0], "-q");
        assert_eq!(a[a.len() - 2], "--");
        assert_eq!(a[a.len() - 1], "https://example.com/x");
        assert!(a.windows(2).any(|w| w == ["--data-binary", "@-"]));
    }

    #[test]
    fn curlrc_is_never_read() {
        let a = args("https://example.com/x", Duration::from_secs(30));
        assert_eq!(a[0], "-q");
        assert_eq!(a.iter().filter(|s| *s == "-q").count(), 1);
    }
}
