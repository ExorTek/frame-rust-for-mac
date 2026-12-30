//! Error types for `frame-desktop-host`.

use std::fmt;

/// Errors returned by desktop host window and display operations.
#[derive(Debug)]
pub enum DesktopHostError {
    /// No active display monitors were enumerated.
    NoMonitorsFound,
    /// A window handle was invalid or null when a non-null handle was required.
    InvalidWindowHandle(&'static str),
    /// The named feature has no implementation on macOS yet.
    Unsupported(&'static str),
    /// AppKit was used from a thread other than the main thread.
    NotMainThread,
}

impl fmt::Display for DesktopHostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoMonitorsFound => write!(f, "No active display monitors found"),
            Self::InvalidWindowHandle(ctx) => write!(f, "Invalid window handle: {ctx}"),
            Self::Unsupported(feature) => write!(f, "{feature} is not supported on macOS yet"),
            Self::NotMainThread => write!(f, "the desktop host must run on the main thread"),
        }
    }
}

impl std::error::Error for DesktopHostError {}

/// Convenience result alias for `frame-desktop-host`.
pub type Result<T> = std::result::Result<T, DesktopHostError>;
