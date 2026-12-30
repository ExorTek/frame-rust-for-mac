//! Clean-room Steam `libraryfolders.vdf` parser and Wallpaper Engine (`431960`)
//! runtime directory resolution (never bundles WE assets).

use std::path::{Path, PathBuf};

/// Steam App ID for Wallpaper Engine.
pub const WALLPAPER_ENGINE_APP_ID: &str = "431960";

/// Resolved Wallpaper Engine installation and Workshop paths on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WallpaperEnginePaths {
    /// Root Steam library containing Wallpaper Engine.
    pub library_root: PathBuf,
    /// `<library>/steamapps/common/wallpaper_engine`
    pub install_dir: PathBuf,
    /// `<library>/steamapps/common/wallpaper_engine/assets`
    pub assets_dir: PathBuf,
    /// `<library>/steamapps/workshop/content/431960`
    pub workshop_dir: PathBuf,
}

impl WallpaperEnginePaths {
    /// Constructs standard WE subdirectories from a Steam library root path.
    #[must_use]
    pub fn from_library_root(library_root: &Path) -> Self {
        let steamapps = library_root.join("steamapps");
        let install_dir = steamapps.join("common").join("wallpaper_engine");
        let assets_dir = install_dir.join("assets");
        let workshop_dir = steamapps
            .join("workshop")
            .join("content")
            .join(WALLPAPER_ENGINE_APP_ID);
        Self {
            library_root: library_root.to_path_buf(),
            install_dir,
            assets_dir,
            workshop_dir,
        }
    }
}

/// Extracts all library folder paths listed in Valve's `libraryfolders.vdf` text format.
///
/// Supports both modern Steam VDF (`"path" "D:\\SteamLibrary"`) and legacy numeric-key
/// VDF entries, unescaping double backslashes (`\\` -> `\`).
#[must_use]
pub fn parse_steam_library_paths(vdf_content: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for line in vdf_content.lines() {
        let trimmed = line.trim();
        let tokens = extract_quoted_tokens(trimmed);
        #[cfg(target_os = "linux")]
        let is_legacy_path = tokens.len() >= 2
            && tokens[0].parse::<u32>().is_ok()
            && Path::new(&tokens[1]).is_absolute();
        #[cfg(not(target_os = "linux"))]
        let is_legacy_path = false;
        if tokens.len() >= 2 && (tokens[0].eq_ignore_ascii_case("path") || is_legacy_path) {
            let unescaped = tokens[1].replace("\\\\", "\\");
            if !unescaped.is_empty() {
                paths.push(PathBuf::from(unescaped));
            }
        }
    }
    paths
}

fn extract_quoted_tokens(line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '"' {
            let mut buf = String::new();
            while let Some(inner) = chars.next() {
                if inner == '"' {
                    break;
                }
                if inner == '\\'
                    && let Some(&next) = chars.peek()
                {
                    if next == '"' {
                        let _ = chars.next();
                        buf.push('"');
                        continue;
                    }
                    if next == '\\' {
                        let _ = chars.next();
                        buf.push('\\');
                        buf.push('\\');
                        continue;
                    }
                }
                buf.push(inner);
            }
            tokens.push(buf);
        }
    }
    tokens
}

/// Reads a `REG_SZ` string value from the Windows Registry via `RegGetValueW` (read-only,
/// no open handle to leak).
#[cfg(windows)]
fn read_registry_sz(
    root: windows::Win32::System::Registry::HKEY,
    subkey: &str,
    value_name: &str,
) -> Option<String> {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::PCWSTR;

    let subkey_w: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
    let value_w: Vec<u16> = value_name
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut byte_len: u32 = 0;

    // SAFETY: `subkey_w` and `value_w` are NUL-terminated UTF-16 buffers; `pvdata` is `None`
    // so `RegGetValueW` only queries the required byte length into `byte_len`.
    let status = unsafe {
        RegGetValueW(
            root,
            PCWSTR(subkey_w.as_ptr()),
            PCWSTR(value_w.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut byte_len),
        )
    };
    if status != ERROR_SUCCESS || byte_len < 2 {
        return None;
    }

    let word_len = (byte_len as usize).div_ceil(2);
    let mut buf: Vec<u16> = vec![0u16; word_len];
    let mut actual_bytes = (buf.len() * 2) as u32;
    // SAFETY: `buf` has capacity `actual_bytes` bytes and is valid for writes by `RegGetValueW`.
    let status2 = unsafe {
        RegGetValueW(
            root,
            PCWSTR(subkey_w.as_ptr()),
            PCWSTR(value_w.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut actual_bytes),
        )
    };
    if status2 != ERROR_SUCCESS {
        return None;
    }
    let nul_pos = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let s = String::from_utf16_lossy(&buf[..nul_pos]).trim().to_string();
    if s.is_empty() { None } else { Some(s) }
}

/// Discovers Steam installation directories from Windows Registry (`HKCU` and `HKLM`).
#[cfg(windows)]
fn discover_registry_steam_roots() -> Vec<PathBuf> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    let queries = [
        (HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath"),
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\WOW6432Node\Valve\Steam",
            "InstallPath",
        ),
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\Valve\Steam", "InstallPath"),
    ];
    let mut roots = Vec::new();
    for (root, subkey, val) in queries {
        if let Some(raw) = read_registry_sz(root, subkey, val) {
            // Valve's HKCU `SteamPath` often uses forward slashes (`c:/program files (x86)/steam`).
            let normalized = PathBuf::from(raw.replace('/', "\\"));
            if !roots.contains(&normalized) {
                roots.push(normalized);
            }
        }
    }
    roots
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn discover_registry_steam_roots() -> Vec<PathBuf> {
    Vec::new()
}

/// Auto-detects the user's local Steam Wallpaper Engine installation by checking:
///
/// 1. Optional `STEAM_PATH` environment variable,
/// 2. Windows Registry (`HKCU\Software\Valve\Steam\SteamPath`, `HKLM\...\Valve\Steam\InstallPath`),
/// 3. Common default Steam roots across drives `C:`..`G:`, or standard Linux Steam locations.
///
/// Parses `steamapps/libraryfolders.vdf` (and `config/libraryfolders.vdf`) to locate
/// `<library>/steamapps/common/wallpaper_engine/assets` and `workshop/content/431960`.
///
/// Never bundles or redistributes WE assets; reads strictly from the user's own installation.
#[must_use]
pub fn auto_detect_wallpaper_engine_paths() -> Option<WallpaperEnginePaths> {
    resolve_steam_roots(candidate_steam_roots())
}

fn candidate_steam_roots() -> Vec<PathBuf> {
    let mut candidate_steam_roots: Vec<PathBuf> = Vec::new();
    let mut push_unique = |p: PathBuf| {
        if !candidate_steam_roots
            .iter()
            .any(|existing| same_path(existing, &p))
        {
            candidate_steam_roots.push(p);
        }
    };

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    if let Ok(env_root) = std::env::var("STEAM_PATH")
        && !env_root.trim().is_empty()
    {
        push_unique(PathBuf::from(env_root.trim().replace('/', "\\")));
    }
    // macOS paths use `/`; only Windows rewrites separators.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if let Some(env_root) = std::env::var_os("STEAM_PATH").filter(|s| !s.is_empty()) {
        push_unique(PathBuf::from(env_root));
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    for reg_root in discover_registry_steam_roots() {
        push_unique(reg_root);
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    for default_root in [
        r"C:\Program Files (x86)\Steam",
        r"C:\Program Files\Steam",
        r"D:\Steam",
        r"D:\SteamLibrary",
        r"E:\Steam",
        r"E:\SteamLibrary",
        r"F:\Steam",
        r"F:\SteamLibrary",
        r"G:\Steam",
        r"G:\SteamLibrary",
    ] {
        push_unique(PathBuf::from(default_root));
    }

    #[cfg(target_os = "linux")]
    for root in crate::linux_paths::steam_roots() {
        push_unique(root);
    }
    #[cfg(target_os = "macos")]
    for root in crate::macos::paths::steam_roots() {
        push_unique(root);
    }
    candidate_steam_roots
}

fn discover_library_roots(candidate_steam_roots: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut library_roots: Vec<PathBuf> = Vec::new();
    for steam_root in candidate_steam_roots {
        if !steam_root.is_dir() {
            continue;
        }
        for vdf_rel in [
            Path::new("steamapps").join("libraryfolders.vdf"),
            Path::new("config").join("libraryfolders.vdf"),
        ] {
            let vdf_path = steam_root.join(vdf_rel);
            if let Ok(vdf) = std::fs::read_to_string(&vdf_path) {
                for lib in parse_steam_library_paths(&vdf) {
                    if !library_roots.iter().any(|e| same_path(e, &lib)) {
                        library_roots.push(lib);
                    }
                }
            }
        }
        if !library_roots.iter().any(|e| same_path(e, &steam_root)) {
            library_roots.push(steam_root);
        }
    }
    library_roots
}

fn resolve_steam_roots(candidate_steam_roots: Vec<PathBuf>) -> Option<WallpaperEnginePaths> {
    let library_roots = discover_library_roots(candidate_steam_roots);
    for lib in &library_roots {
        let mut paths = WallpaperEnginePaths::from_library_root(lib);
        if paths.assets_dir.is_dir() {
            // If Workshop items live in a different Steam library than the WE binary itself,
            // locate the library that actually holds `steamapps/workshop/content/431960`.
            if !paths.workshop_dir.is_dir() {
                for other_lib in &library_roots {
                    let alt = WallpaperEnginePaths::from_library_root(other_lib);
                    if alt.workshop_dir.is_dir() {
                        paths.workshop_dir = alt.workshop_dir;
                        break;
                    }
                }
            }
            return Some(paths);
        }
    }
    None
}

#[cfg(target_os = "linux")]
pub(crate) fn library_scan_paths(
    explicit_override: Option<&Path>,
) -> (Option<PathBuf>, Option<PathBuf>) {
    // Respect explicit asset overrides, but still discover Workshop content from separate libraries.
    let override_assets = existing_assets_override(explicit_override);
    if let Some(assets) = override_assets {
        return scan_paths_with_assets_override(&assets, candidate_steam_roots());
    }
    if let Some(paths) = auto_detect_wallpaper_engine_paths() {
        (Some(paths.workshop_dir), Some(paths.install_dir))
    } else {
        (None, None)
    }
}

#[cfg(target_os = "linux")]
fn scan_paths_with_assets_override(
    assets: &Path,
    mut roots: Vec<PathBuf>,
) -> (Option<PathBuf>, Option<PathBuf>) {
    let install = assets.parent().map(Path::to_path_buf);
    let library = install
        .as_deref()
        .and_then(Path::parent)
        .filter(|p| p.ends_with("common"))
        .and_then(Path::parent)
        .filter(|p| p.ends_with("steamapps"))
        .and_then(Path::parent);
    let preferred_workshop =
        library.map(|lib| WallpaperEnginePaths::from_library_root(lib).workshop_dir);
    if let Some(root) = library {
        roots.insert(0, root.to_path_buf());
    }
    let workshop = preferred_workshop.filter(|p| p.is_dir()).or_else(|| {
        discover_library_roots(roots)
            .iter()
            .map(|lib| WallpaperEnginePaths::from_library_root(lib).workshop_dir)
            .find(|p| p.is_dir())
    });
    (workshop, install)
}

fn same_path(a: &Path, b: &Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        a == b
    }
    #[cfg(not(target_os = "linux"))]
    {
        a.to_string_lossy()
            .eq_ignore_ascii_case(&b.to_string_lossy())
    }
}

/// Resolves the Wallpaper Engine `assets/` directory using:
/// 1. Explicit caller override (`--we-assets`),
/// 2. `FRAME_WE_ASSETS` environment variable,
/// 3. Automatic Steam library detection via [`auto_detect_wallpaper_engine_paths`].
#[must_use]
pub fn resolve_we_assets_dir(explicit_override: Option<&Path>) -> Option<PathBuf> {
    existing_assets_override(explicit_override)
        .or_else(|| auto_detect_wallpaper_engine_paths().map(|p| p.assets_dir))
}

fn existing_assets_override(explicit_override: Option<&Path>) -> Option<PathBuf> {
    if let Some(dir) = explicit_override
        && dir.is_dir()
    {
        return Some(dir.to_path_buf());
    }
    #[cfg(not(target_os = "linux"))]
    let env_dir = std::env::var("FRAME_WE_ASSETS").ok().map(PathBuf::from);
    #[cfg(target_os = "linux")]
    let env_dir = std::env::var_os("FRAME_WE_ASSETS").map(PathBuf::from);
    env_dir.filter(|p| p.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn resolves_linux_libraries_from_vdf() {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let root = loop {
            let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let dir = std::env::temp_dir()
                .join(format!("frame-rust-steam-test-{}-{n}", std::process::id()));
            match std::fs::create_dir(&dir) {
                Ok(()) => break dir,
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => panic!("failed to create fixture directory: {err}"),
            }
        };
        let steam = root.join("Steam");
        let library = root.join("Library");
        let workshop = root.join("library");
        let we = WallpaperEnginePaths::from_library_root(&library);
        let ws = WallpaperEnginePaths::from_library_root(&workshop);
        std::fs::create_dir_all(steam.join("steamapps")).unwrap();
        std::fs::create_dir_all(&we.assets_dir).unwrap();
        std::fs::create_dir_all(&ws.workshop_dir).unwrap();
        std::fs::write(
            steam.join("steamapps/libraryfolders.vdf"),
            format!(
                "\"libraryfolders\"\n{{\n\"path\" \"{}\"\n\"path\" \"{}\"\n}}",
                library.display(),
                workshop.display()
            ),
        )
        .unwrap();
        let found = resolve_steam_roots(vec![steam.clone()]).unwrap();
        assert_eq!(found.assets_dir, we.assets_dir);
        assert_eq!(found.workshop_dir, ws.workshop_dir);
        let (workshop_dir, install_dir) =
            scan_paths_with_assets_override(&we.assets_dir, vec![steam]);
        assert_eq!(workshop_dir, Some(ws.workshop_dir));
        assert_eq!(install_dir, Some(we.install_dir));
        assert_eq!(
            parse_steam_library_paths(r#""1" "/mnt/Steam Library""#),
            vec![PathBuf::from("/mnt/Steam Library")]
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn parses_modern_libraryfolders_vdf() {
        let sample = r#"
"libraryfolders"
{
	"0"
	{
		"path"		"C:\\Program Files (x86)\\Steam"
		"apps"
		{
			"431960"		"123456789"
		}
	}
	"1"
	{
		"path"		"D:\\Games\\SteamLibrary"
		"apps"
		{
		}
	}
}
"#;
        let libs = parse_steam_library_paths(sample);
        assert_eq!(
            libs,
            vec![
                PathBuf::from(r"C:\Program Files (x86)\Steam"),
                PathBuf::from(r"D:\Games\SteamLibrary"),
            ]
        );
        let we = WallpaperEnginePaths::from_library_root(&libs[0]);
        assert!(
            we.workshop_dir
                .ends_with(Path::new("workshop/content/431960"))
        );
        assert!(
            we.assets_dir
                .ends_with(Path::new("wallpaper_engine/assets"))
        );
    }
}
