//! Names of the running processes, read in-process through libproc instead of starting `pgrep`.

use std::collections::HashSet;
use std::ffi::{c_int, c_void};

/// `2 * MAXCOMLEN` from `sys/param.h`, plus the terminating zero.
const NAME_CAPACITY: usize = 2 * 16 + 1;
/// Room for processes started between counting and listing.
const PID_SLACK: usize = 64;

// SAFETY: the signatures match `libproc.h`, which libSystem exports.
unsafe extern "C" {
    /// Writes the IDs of every process into `buffer` (`size` bytes) and returns how many it wrote;
    /// with a null buffer, returns how many there are.
    fn proc_listallpids(buffer: *mut c_void, size: c_int) -> c_int;
    /// Writes the name of `pid` into `buffer` (`size` bytes) and returns its length; 0 on error.
    fn proc_name(pid: c_int, buffer: *mut c_void, size: u32) -> c_int;
}

/// The names of the running processes, as `pgrep -x` matches them.
#[must_use]
pub fn running_names() -> HashSet<String> {
    // SAFETY: a null buffer only asks for the count.
    let count = unsafe { proc_listallpids(std::ptr::null_mut(), 0) };
    let Ok(count) = usize::try_from(count) else {
        return HashSet::new();
    };
    let mut pids: Vec<c_int> = vec![0; count + PID_SLACK];
    let bytes = c_int::try_from(pids.len() * size_of::<c_int>()).unwrap_or(c_int::MAX);
    // SAFETY: `pids` holds `bytes` writable bytes.
    let written = unsafe { proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
    pids.truncate(usize::try_from(written).unwrap_or(0).min(pids.len()));
    pids.into_iter()
        .filter(|&pid| pid > 0)
        .filter_map(name_of)
        .collect()
}

fn name_of(pid: c_int) -> Option<String> {
    let mut buffer = [0_u8; NAME_CAPACITY];
    // SAFETY: `buffer` holds `NAME_CAPACITY` writable bytes.
    let length = unsafe { proc_name(pid, buffer.as_mut_ptr().cast(), NAME_CAPACITY as u32) };
    let length = usize::try_from(length).ok().filter(|&l| l > 0)?;
    Some(String::from_utf8_lossy(buffer.get(..length)?).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_is_listed() {
        let names = running_names();
        let own = name_of(std::process::id() as c_int).expect("own name");
        assert!(names.contains(&own), "{own} not in {} names", names.len());
    }
}
