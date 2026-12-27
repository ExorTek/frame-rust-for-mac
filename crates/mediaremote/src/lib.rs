//! Now playing from the private `MediaRemote` framework, which Control Center reads too.
//!
//! Since macOS 15.4 `MediaRemote` answers only Apple-signed processes, so the wallpaper worker
//! loads this library into `/usr/bin/perl` and talks to it over pipes (ADR 0003). The library
//! writes one [`protocol`] line per change to stdout, takes transport commands on stdin, and exits
//! when stdin closes. The worker falls back to `AppleScript` when it is missing or stops answering.

pub mod protocol;

#[cfg(target_os = "macos")]
mod host;

/// The entry point perl's `DynaLoader::dl_install_xsub` calls; it never returns. The arguments
/// are perl's interpreter and the calling sub, which are not used.
#[cfg(target_os = "macos")]
#[unsafe(no_mangle)]
pub extern "C" fn frame_mediaremote_run(_perl: *mut std::ffi::c_void, _sub: *mut std::ffi::c_void) {
    std::process::exit(host::run());
}
