//! Error types for `frame-video`.

use std::fmt;
use std::path::PathBuf;

/// Errors returned by dynamic `libmpv` loading and video playback operations.
#[derive(Debug)]
pub enum VideoError {
    /// Native video playback is unavailable on this platform.
    UnsupportedPlatform,
    /// No system CA certificate bundle was found, so a stream's TLS certificates cannot be
    /// verified.
    NoCaBundle,
    /// No `libmpv-2.dll` / `mpv-2.dll` binary could be loaded from any candidate path.
    LibraryNotFound {
        /// Ordered list of locations checked.
        searched: Vec<PathBuf>,
        /// Last dynamic loader error message.
        last_error: String,
    },
    /// A required C symbol was missing from the loaded `libmpv` DLL.
    MissingSymbol {
        /// Exported symbol name.
        symbol: &'static str,
        /// Underlying loader error.
        detail: String,
    },
    /// The loaded `libmpv` client API major version is unsupported (requires ABI v2.x).
    UnsupportedApiVersion {
        /// Major version reported by `mpv_client_api_version() >> 16`.
        major: u64,
        /// Minor version reported by `mpv_client_api_version() & 0xFFFF`.
        minor: u64,
    },
    /// `mpv_create()` returned null.
    CreateFailed,
    /// A `libmpv` C API call returned a negative error code.
    MpvApi {
        /// Operation name (e.g., `mpv_set_option_string(vo)`).
        operation: String,
        /// Raw negative mpv error code.
        code: i32,
        /// Human-readable message from `mpv_error_string(code)`.
        message: String,
    },
    /// A string passed to C contained an interior NUL byte.
    InteriorNul(String),
    /// The target video file does not exist on disk.
    MediaFileNotFound(PathBuf),
    /// The named feature has no implementation on this operating system yet.
    Unsupported(&'static str),
    /// Setting up or running the render backend (EGL surface, mpv render context) failed.
    Render(String),
}

impl fmt::Display for VideoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedPlatform => {
                f.write_str("native video playback is unsupported on this platform")
            }
            Self::NoCaBundle => f.write_str(
                "no CA certificate bundle was found, so stream certificates cannot be verified; \
                 install your distribution's `ca-certificates` package",
            ),
            Self::LibraryNotFound {
                searched,
                last_error,
            } => {
                writeln!(f, "Could not load libmpv (`libmpv.2.dylib`).")?;
                writeln!(
                    f,
                    "Build it with `scripts/build-libmpv-macos.sh`, or point `FRAME_MPV_DLL` at an LGPL libmpv."
                )?;
                writeln!(f, "Searched locations:")?;
                for p in searched {
                    writeln!(f, "  - {}", p.display())?;
                }
                write!(f, "Last loader error: {last_error}")
            }
            Self::MissingSymbol { symbol, detail } => {
                write!(
                    f,
                    "Loaded libmpv DLL is missing symbol `{symbol}`: {detail}"
                )
            }
            Self::UnsupportedApiVersion { major, minor } => {
                write!(
                    f,
                    "Unsupported libmpv API version {major}.{minor} (expected 2.x)"
                )
            }
            Self::CreateFailed => write!(f, "mpv_create() returned null"),
            Self::MpvApi {
                operation,
                code,
                message,
            } => write!(f, "libmpv `{operation}` failed (code {code}): {message}"),
            Self::InteriorNul(ctx) => write!(f, "String contained interior NUL byte: {ctx}"),
            Self::MediaFileNotFound(path) => {
                write!(f, "Video media file not found: `{}`", path.display())
            }
            Self::Unsupported(feature) => write!(f, "{feature} is not supported on macOS yet"),
            Self::Render(reason) => write!(f, "Video render backend error: {reason}"),
        }
    }
}

impl std::error::Error for VideoError {}

/// Convenience result alias for `frame-video`.
pub type Result<T> = std::result::Result<T, VideoError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_error_displays_the_reason() {
        assert_eq!(
            VideoError::Render("no EGL".to_owned()).to_string(),
            "Video render backend error: no EGL"
        );
    }
}
