//! Layered virtual filesystem for resolving Wallpaper Engine scene assets at runtime:
//! 1. Scene `scene.pkg` archive (if present)
//! 2. Loose scene wallpaper directory (if present)
//! 3. User's local Steam Wallpaper Engine `assets/` directory (auto-detected or `--we-assets`)
//!
//! Never bundles or copies WE stock assets; reads strictly from the user's installation at runtime.

use std::fs;
use std::path::{Path, PathBuf};

use frame_pkg::PkgArchive;
use frame_scene::resolve_we_assets_dir;

use crate::error::{RenderError, Result};

/// Layered read-only virtual asset resolver for a Wallpaper Engine scene.
pub struct SceneAssetSource {
    pkg: Option<PkgArchive>,
    scene_dir: Option<PathBuf>,
    we_assets_dir: Option<PathBuf>,
    property_overrides: std::collections::BTreeMap<String, serde_json::Value>,
}

impl SceneAssetSource {
    /// Opens a scene directory (containing `scene.pkg`, `<project.file>.pkg` such as `gifscene.pkg`,
    /// or loose `scene.json`) or a direct `.pkg` file.
    ///
    /// Automatically detects the user's local Steam Wallpaper Engine `assets/` directory
    /// unless overridden by `we_assets_override`.
    pub fn open(scene_path: &Path, we_assets_override: Option<&Path>) -> Result<Self> {
        let mut pkg = None;
        let scene_dir = if scene_path.is_dir() {
            if let Some(pkg_path) = find_scene_pkg_in_dir(scene_path) {
                pkg = Some(open_scene_pkg(scene_path, &pkg_path).map_err(|e| {
                    RenderError::SceneAsset(format!("open {}: {e}", pkg_path.display()))
                })?);
            }
            Some(scene_path.to_path_buf())
        } else if scene_path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pkg"))
        {
            pkg = Some(
                PkgArchive::open(scene_path)
                    .map_err(|e| RenderError::SceneAsset(format!("open pkg: {e}")))?,
            );
            scene_path.parent().map(Path::to_path_buf)
        } else {
            scene_path.parent().map(Path::to_path_buf)
        };

        let we_assets_dir = resolve_we_assets_dir(we_assets_override);
        Ok(Self {
            pkg,
            scene_dir,
            we_assets_dir,
            property_overrides: std::collections::BTreeMap::new(),
        })
    }

    /// Constructs a `SceneAssetSource` directly from components (useful for synthetic unit tests).
    #[must_use]
    pub const fn from_parts(
        pkg: Option<PkgArchive>,
        scene_dir: Option<PathBuf>,
        we_assets_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            pkg,
            scene_dir,
            we_assets_dir,
            property_overrides: std::collections::BTreeMap::new(),
        }
    }

    /// Applies persistent or UI-edited `project.json` user property overrides on top of defaults.
    #[must_use]
    pub fn with_user_property_overrides(
        mut self,
        overrides: std::collections::BTreeMap<String, serde_json::Value>,
    ) -> Self {
        self.property_overrides = overrides;
        self
    }

    /// Returns the resolved user Wallpaper Engine `assets/` directory, if found.
    #[must_use]
    pub fn we_assets_dir(&self) -> Option<&Path> {
        self.we_assets_dir.as_deref()
    }

    /// Loads default user property values from `project.json` merged with any runtime overrides.
    #[must_use]
    pub fn load_user_property_defaults(
        &self,
    ) -> std::collections::BTreeMap<String, serde_json::Value> {
        let mut props = std::collections::BTreeMap::new();
        if let Some(dir) = &self.scene_dir
            && let Ok(proj) = frame_scene::WallpaperProject::load_from_dir(dir)
        {
            for (k, prop) in proj.all_properties() {
                if !prop.value.is_null() {
                    props.insert(k.clone(), prop.value.clone());
                }
            }
        }
        for (k, v) in &self.property_overrides {
            props.insert(k.clone(), v.clone());
        }
        props
    }

    /// Reads raw bytes for a virtual path (e.g. `"scene.json"`, `"materials/bg.tex"`).
    ///
    /// Rejects path traversal segments (`..`) to prevent escaping the scene or WE asset roots.
    #[must_use]
    pub fn read_bytes(&self, virtual_path: &str) -> Option<Vec<u8>> {
        let norm = normalize_virtual_path(virtual_path)?;

        // 1. Scene .pkg archive (case-insensitive match as Windows/WE paths can vary in case).
        if let Some(pkg) = &self.pkg {
            if let Some(bytes) = pkg.get_bytes(&norm) {
                return Some(bytes.to_vec());
            }
            if let Some(entry) = pkg
                .entries()
                .iter()
                .find(|e| e.normalized_path.eq_ignore_ascii_case(&norm))
            {
                return Some(pkg.entry_bytes(entry).to_vec());
            }
        }

        // 2. Loose scene directory.
        if let Some(dir) = &self.scene_dir
            && let Some(bytes) = read_scene_file(dir, &norm)
        {
            return Some(bytes);
        }

        // 3. User's local Steam WE assets/ directory.
        if let Some(we_dir) = &self.we_assets_dir
            && let Some(full) = find_asset_file(we_dir, &norm)
            && let Ok(bytes) = fs::read(&full)
        {
            return Some(bytes);
        }

        None
    }

    /// Reads a UTF-8 text asset (strips optional UTF-8 BOM).
    #[must_use]
    pub fn read_text(&self, virtual_path: &str) -> Option<String> {
        let bytes = self.read_bytes(virtual_path)?;
        let s = String::from_utf8_lossy(&bytes);
        Some(s.trim_start_matches('\u{feff}').to_string())
    }

    /// Reads the root scene JSON document, honoring `project.json`'s `"file"` field
    /// when it specifies a custom `.json` filename (e.g. `"fantasticcar.json"`), and
    /// falling back to `"scene.json"`.
    #[must_use]
    pub fn read_scene_json(&self) -> Option<String> {
        if let Some(dir) = &self.scene_dir
            && let Ok(proj) = frame_scene::WallpaperProject::load_from_dir(dir)
        {
            let file_trimmed = proj.file.trim();
            if file_trimmed.to_ascii_lowercase().ends_with(".json")
                && let Some(text) = self.read_text(file_trimmed)
            {
                return Some(text);
            }
        }
        if let Some(text) = self.read_text("scene.json") {
            return Some(text);
        }
        // Fallback: if a custom-named .pkg (e.g. `gifscene.pkg`) contains a root-level scene `.json`
        // (such as `gifscene.json`), load it when `project.json` was missing or didn't match.
        if let Some(pkg) = &self.pkg {
            for entry in pkg.entries() {
                let p = entry.normalized_path.as_str();
                if !p.contains('/')
                    && p.to_ascii_lowercase().ends_with(".json")
                    && !p.eq_ignore_ascii_case("project.json")
                    && let Some(text) = self.read_text(p)
                {
                    return Some(text);
                }
            }
        }
        None
    }

    /// Resolves a shader `#include "..."` path against `shaders/`, top-level asset roots,
    /// and effect-local `effects/<name>/shaders/` directories (e.g. `effects/fluidsimulation_cursor.h`).
    #[must_use]
    pub fn read_shader_include(&self, include_name: &str) -> Option<String> {
        let clean = include_name.trim().replace('\\', "/");
        for candidate in [format!("shaders/{clean}"), clean.clone()] {
            if let Some(text) = self.read_text(&candidate) {
                return Some(text);
            }
        }
        if let Some(we_dir) = &self.we_assets_dir
            && let Some(clean) = normalize_virtual_path(&clean)
        {
            let effects_root = we_dir.join("effects");
            if let Ok(entries) = fs::read_dir(&effects_root) {
                for entry in entries.flatten() {
                    let cand = entry.path().join("shaders").join(&clean);
                    if cand.is_file()
                        && let Ok(text) = fs::read_to_string(&cand)
                    {
                        return Some(text.trim_start_matches('\u{feff}').to_string());
                    }
                }
            }
        }
        None
    }

    /// Returns true if the wallpaper's own `.pkg` archive or loose scene directory provides
    /// a custom `shaders/<name>.{vert,frag}` override (ignoring global WE stock `assets/shaders/`).
    #[must_use]
    pub fn has_project_shader(&self, shader_name: &str) -> bool {
        let base = shader_name
            .trim()
            .replace('\\', "/")
            .trim_start_matches('/')
            .trim_end_matches(".vert")
            .trim_end_matches(".frag")
            .to_string();
        if base.is_empty() {
            return false;
        }
        let candidates = [
            format!("shaders/{base}"),
            format!("shaders/effects/{base}"),
            base,
        ];
        for prefix in candidates {
            let v = format!("{prefix}.vert");
            let f = format!("{prefix}.frag");
            let in_pkg = self.pkg.as_ref().is_some_and(|p| {
                let has_v = p.get_bytes(&v).is_some()
                    || p.entries()
                        .iter()
                        .any(|e| e.normalized_path.eq_ignore_ascii_case(&v));
                let has_f = p.get_bytes(&f).is_some()
                    || p.entries()
                        .iter()
                        .any(|e| e.normalized_path.eq_ignore_ascii_case(&f));
                has_v && has_f
            });
            if in_pkg {
                return true;
            }
            if let Some(dir) = &self.scene_dir
                && find_scene_file(dir, &v).is_some()
                && find_scene_file(dir, &f).is_some()
            {
                return true;
            }
        }
        false
    }

    /// Resolves a WE shader pair (`<name>.vert` and `<name>.frag`).
    ///
    /// Handles stock names like `"genericimage2"` (`shaders/genericimage2.{vert,frag}`),
    /// effect shaders like `"effects/shine_cast"`, and custom workshop shaders.
    #[must_use]
    pub fn read_shader_pair(&self, shader_name: &str) -> Option<(String, String)> {
        let clean = shader_name.trim().replace('\\', "/");
        let base = clean
            .strip_suffix(".vert")
            .or_else(|| clean.strip_suffix(".frag"))
            .unwrap_or(&clean);

        let candidates = [
            format!("shaders/{base}"),
            base.to_string(),
            format!("effects/{base}"),
        ];
        for prefix in candidates {
            let vert_path = format!("{prefix}.vert");
            let frag_path = format!("{prefix}.frag");
            if let (Some(v), Some(f)) = (self.read_text(&vert_path), self.read_text(&frag_path)) {
                return Some((v, f));
            }
        }

        // Also search `effects/<effect_name>/shaders/<base>.{vert,frag}` inside WE assets.
        if let Some(we_dir) = &self.we_assets_dir
            && let Some(base) = normalize_virtual_path(base)
        {
            let effects_root = we_dir.join("effects");
            if let Ok(entries) = fs::read_dir(&effects_root) {
                for entry in entries.flatten() {
                    let eff_shaders = entry.path().join("shaders");
                    let v = eff_shaders.join(format!("{base}.vert"));
                    let f = eff_shaders.join(format!("{base}.frag"));
                    if v.is_file()
                        && f.is_file()
                        && let (Ok(vs), Ok(fs)) = (fs::read_to_string(v), fs::read_to_string(f))
                    {
                        return Some((
                            vs.trim_start_matches('\u{feff}').to_string(),
                            fs.trim_start_matches('\u{feff}').to_string(),
                        ));
                    }
                }
            }
        }

        None
    }

    /// Resolves a material JSON referenced by an effect pass, checking the scene `.pkg`
    /// first and then the effect's directory inside Steam WE `assets/` (e.g.
    /// `effects/shine/materials/effects/shine_cast.json`).
    #[must_use]
    pub fn read_effect_material_text(&self, effect_file: &str, mat_path: &str) -> Option<String> {
        if let Some(txt) = self.read_text(mat_path) {
            return Some(txt);
        }
        let eff_norm = normalize_virtual_path(effect_file)?;
        if let Some((eff_dir, _)) = eff_norm.rsplit_once('/') {
            let scoped = format!("{eff_dir}/{mat_path}");
            if let Some(txt) = self.read_text(&scoped) {
                return Some(txt);
            }
        }
        None
    }

    /// Resolves a `.tex` texture referenced by a material pass (e.g. `"bg"` -> `"materials/bg.tex"`).
    ///
    /// Preserves meaningful leading/trailing spaces in texture stems (e.g. `"FPE Sunny School Day "`
    /// -> `"materials/FPE Sunny School Day .tex"`), falling back to a trimmed lookup if needed.
    #[must_use]
    pub fn read_texture_bytes(&self, tex_ref: &str) -> Option<(String, Vec<u8>)> {
        texture_candidates(tex_ref)
            .into_iter()
            .find_map(|candidate| self.read_bytes(&candidate).map(|bytes| (candidate, bytes)))
    }

    /// Resolves a `.tex` texture reference to the first virtual path that exists without reading
    /// its bytes, so callers can deduplicate references and stream payloads one at a time.
    #[must_use]
    pub fn resolve_texture_path(&self, tex_ref: &str) -> Option<String> {
        texture_candidates(tex_ref)
            .into_iter()
            .find(|candidate| self.has_bytes(candidate))
    }

    /// Returns whether `virtual_path` is servable from the `.pkg`, scene directory, or WE assets
    /// directory, mirroring [`Self::read_bytes`] without copying any payload.
    pub(crate) fn has_bytes(&self, virtual_path: &str) -> bool {
        let Some(norm) = normalize_virtual_path(virtual_path) else {
            return false;
        };
        if let Some(pkg) = &self.pkg
            && (pkg.get_bytes(&norm).is_some()
                || pkg
                    .entries()
                    .iter()
                    .any(|e| e.normalized_path.eq_ignore_ascii_case(&norm)))
        {
            return true;
        }
        if let Some(dir) = &self.scene_dir
            && find_scene_file(dir, &norm).is_some()
        {
            return true;
        }
        if let Some(dir) = &self.we_assets_dir
            && find_asset_file(dir, &norm).is_some()
        {
            return true;
        }
        false
    }
}

/// Builds the ordered candidate virtual paths for a `.tex` reference, preserving meaningful
/// leading/trailing spaces in texture stems.
fn texture_candidates(tex_ref: &str) -> Vec<String> {
    let raw = tex_ref
        .trim_matches(|c| matches!(c, '\r' | '\n' | '\t'))
        .replace('\\', "/");
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with("_rt_") || trimmed.starts_with("_alias_") {
        return Vec::new();
    }
    let mut variants = Vec::with_capacity(2);
    variants.push(raw.as_str());
    if trimmed != raw.as_str() {
        variants.push(trimmed);
    }
    let mut candidates = Vec::with_capacity(8);
    for v in variants {
        if v.to_ascii_lowercase().ends_with(".tex") {
            candidates.push(v.to_string());
            if !v.to_ascii_lowercase().starts_with("materials/") {
                candidates.push(format!("materials/{v}"));
            }
        } else {
            candidates.push(format!("materials/{v}.tex"));
            candidates.push(format!("{v}.tex"));
            candidates.push(v.to_string());
        }
    }
    candidates
}

/// A [`find_asset_file`] in the wallpaper's own folder: a symlink must not lead out of it.
fn find_scene_file(scene_dir: &Path, relative: &str) -> Option<PathBuf> {
    find_asset_file(scene_dir, relative).filter(|p| frame_scene::is_inside_dir(scene_dir, p))
}

/// Reads a [`find_scene_file`]. On macOS the file is checked after it is opened, so it cannot be
/// swapped for a symlink that leads out of `scene_dir` between the check and the read.
fn read_scene_file(scene_dir: &Path, relative: &str) -> Option<Vec<u8>> {
    #[cfg(target_os = "macos")]
    {
        let full = find_asset_file(scene_dir, relative)?;
        frame_scene::read_inside_dir(scene_dir, &full).ok()
    }
    #[cfg(not(target_os = "macos"))]
    {
        fs::read(find_scene_file(scene_dir, relative)?).ok()
    }
}

/// Opens a `.pkg` found by [`find_scene_pkg_in_dir`]; on macOS it is read as in
/// [`read_scene_file`].
fn open_scene_pkg(scene_dir: &Path, pkg_path: &Path) -> std::result::Result<PkgArchive, String> {
    #[cfg(target_os = "macos")]
    {
        let bytes = frame_scene::read_inside_dir(scene_dir, pkg_path).map_err(|e| e.to_string())?;
        PkgArchive::from_bytes(bytes).map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = scene_dir;
        PkgArchive::open(pkg_path).map_err(|e| e.to_string())
    }
}

/// Resolve virtual WE asset filenames without changing the native scene or Steam root path.
fn find_asset_file(root: &Path, relative: &str) -> Option<PathBuf> {
    let exact = root.join(relative);
    if exact.is_file() {
        return Some(exact);
    }

    #[cfg(target_os = "linux")]
    {
        // WE assets were authored on case-insensitive Windows filesystems. Only inspect
        // the immediate directory when an exact component is missing; reject ambiguity.
        let normalized = normalize_virtual_path(relative)?;
        let mut path = root.to_path_buf();
        for component in normalized.split('/') {
            let exact = path.join(component);
            if exact.exists() {
                path = exact;
                continue;
            }
            let mut matches = fs::read_dir(&path).ok()?.flatten().filter(|entry| {
                entry
                    .file_name()
                    .as_encoded_bytes()
                    .eq_ignore_ascii_case(component.as_bytes())
            });
            let matched = matches.next()?.path();
            if matches.next().is_some() {
                return None;
            }
            path = matched;
        }
        path.is_file().then_some(path)
    }
    #[cfg(not(target_os = "linux"))]
    None
}

/// A file in the scene folder that is not a symlink leading out of it.
fn is_scene_pkg_file(scene_dir: &Path, path: &Path) -> bool {
    path.is_file() && frame_scene::is_inside_dir(scene_dir, path)
}

/// Finds the `.pkg` archive inside a scene wallpaper directory.
///
/// Wallpaper Engine templates and custom scenes often name their package after `project.json`'s
/// `"file"` entry (e.g. `"file": "gifscene.json"` -> `gifscene.pkg`) rather than `scene.pkg`.
fn find_scene_pkg_in_dir(scene_dir: &Path) -> Option<PathBuf> {
    if let Ok(proj) = frame_scene::WallpaperProject::load_from_dir(scene_dir) {
        let trimmed = proj.file.trim();
        if !trimmed.is_empty() {
            let p = Path::new(trimmed);
            if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pkg")) {
                // `file` is scene data: it must not leave the scene folder.
                if let Some(inside) = normalize_virtual_path(trimmed)
                    && let candidate = scene_dir.join(inside)
                    && is_scene_pkg_file(scene_dir, &candidate)
                {
                    return Some(candidate);
                }
            }
            if let Some(stem) = p.file_stem() {
                let mut pkg_name = stem.to_os_string();
                pkg_name.push(".pkg");
                let candidate = scene_dir.join(pkg_name);
                if is_scene_pkg_file(scene_dir, &candidate) {
                    return Some(candidate);
                }
            }
        }
    }
    let default_pkg = scene_dir.join("scene.pkg");
    if is_scene_pkg_file(scene_dir, &default_pkg) {
        return Some(default_pkg);
    }
    let mut pkgs: Vec<PathBuf> = fs::read_dir(scene_dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pkg"))
                && is_scene_pkg_file(scene_dir, p)
        })
        .collect();
    pkgs.sort();
    pkgs.into_iter().next()
}

/// Normalizes a virtual scene path to forward slashes and rejects directory traversal (`..`).
///
/// Preserves spaces in filenames/stems (e.g. `materials/My Layer .tex`).
pub(crate) fn normalize_virtual_path(path: &str) -> Option<String> {
    let replaced = path
        .trim_matches(|c| matches!(c, '\r' | '\n' | '\t'))
        .replace('\\', "/");
    let stripped = replaced.trim_start_matches('/');
    if stripped.trim().is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    for seg in stripped.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." || seg.contains(':') {
            return None;
        }
        parts.push(seg);
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use frame_pkg::build_synthetic_pkg;

    #[test]
    fn scene_data_cannot_reach_files_outside_its_roots() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let root = std::env::temp_dir().join(format!("frame_rust_escape_{unique}"));
        let we = root.join("we");
        let scene = root.join("scene");
        fs::create_dir_all(we.join("effects/x/shaders")).unwrap();
        fs::create_dir_all(&scene).unwrap();
        for name in ["secret.h", "secret.vert", "secret.frag"] {
            fs::write(root.join(name), "SECRET").unwrap();
        }
        fs::write(root.join("other.pkg"), "SECRET").unwrap();

        let src = SceneAssetSource::from_parts(None, Some(scene.clone()), Some(we));
        let absolute = root.join("secret.h");
        assert_eq!(src.read_shader_include(&absolute.to_string_lossy()), None);
        assert_eq!(src.read_shader_include("../../../../secret.h"), None);
        assert_eq!(src.read_shader_pair("../../../../secret"), None);
        assert_eq!(
            src.read_shader_pair(&root.join("secret").to_string_lossy()),
            None
        );

        fs::write(
            scene.join("project.json"),
            r#"{"title":"t","type":"scene","file":"../other.pkg"}"#,
        )
        .unwrap();
        assert_eq!(find_scene_pkg_in_dir(&scene), None);
        fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn scene_folder_symlinks_cannot_leave_the_folder() {
        use std::os::unix::fs::symlink;
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let root = std::env::temp_dir().join(format!("frame_rust_symlink_{unique}"));
        let scene = root.join("scene");
        fs::create_dir_all(scene.join("materials")).unwrap();
        fs::write(root.join("secret.tex"), "SECRET").unwrap();
        fs::write(scene.join("materials/own.tex"), "OWN").unwrap();
        symlink(root.join("secret.tex"), scene.join("materials/out.tex")).unwrap();
        symlink(
            scene.join("materials/own.tex"),
            scene.join("materials/in.tex"),
        )
        .unwrap();
        let pkg = build_synthetic_pkg("PKGV0002", &[("scene.json", br#"{"objects":[]}"#)]);
        fs::write(root.join("other.pkg"), pkg).unwrap();
        symlink(root.join("other.pkg"), scene.join("scene.pkg")).unwrap();

        let src = SceneAssetSource::from_parts(None, Some(scene.clone()), None);
        let out = src.read_bytes("materials/out.tex");
        let out_resolved = src.resolve_texture_path("out");
        let inside = src.read_bytes("materials/in.tex");
        let pkg = find_scene_pkg_in_dir(&scene);
        fs::remove_dir_all(&root).unwrap();

        assert_eq!(out, None);
        assert_eq!(out_resolved, None);
        assert_eq!(inside.as_deref(), Some(b"OWN".as_slice()));
        assert_eq!(pkg, None);
    }

    #[test]
    fn resolves_pkg_over_scene_dir_and_blocks_traversal() {
        let pkg_bytes = build_synthetic_pkg(
            "PKGV0002",
            &[
                ("scene.json", br#"{"objects":[]}"#),
                ("materials/bg.tex", b"TEXDATA"),
            ],
        );
        let pkg = PkgArchive::from_bytes(pkg_bytes).unwrap();
        let src = SceneAssetSource::from_parts(Some(pkg), None, None);

        assert_eq!(
            src.read_text("scene.json").as_deref(),
            Some(r#"{"objects":[]}"#)
        );
        assert_eq!(
            src.read_text("SCENE.JSON").as_deref(),
            Some(r#"{"objects":[]}"#)
        );
        let (path, bytes) = src.read_texture_bytes("bg").unwrap();
        assert_eq!(path, "materials/bg.tex");
        assert_eq!(bytes, b"TEXDATA");
        assert_eq!(
            src.resolve_texture_path("bg").as_deref(),
            Some("materials/bg.tex")
        );
        assert_eq!(src.resolve_texture_path("missing"), None);
        assert_eq!(src.resolve_texture_path("../secret"), None);
        assert!(src.read_bytes("../secret.txt").is_none());
        assert!(src.read_bytes("C:/Windows/win.ini").is_none());
    }

    #[test]
    fn opens_custom_named_pkg_matching_project_json_file() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("frame_rust_gifscene_{unique}"));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("project.json"),
            r#"{"title":"Cable Car","type":"scene","file":"gifscene.json"}"#,
        )
        .unwrap();
        let pkg_bytes = build_synthetic_pkg("PKGV0002", &[("gifscene.json", br#"{"objects":[]}"#)]);
        fs::write(dir.join("gifscene.pkg"), pkg_bytes).unwrap();

        let src = SceneAssetSource::open(&dir, None).expect("open custom gifscene.pkg");
        assert_eq!(src.read_scene_json().as_deref(), Some(r#"{"objects":[]}"#));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn preserves_trailing_spaces_in_texture_and_model_filenames() {
        let pkg_bytes = build_synthetic_pkg(
            "PKGV0002",
            &[
                (
                    "models/Layer Name .json",
                    br#"{"material":"materials/Layer Name .json"}"#,
                ),
                ("materials/Layer Name .tex", b"SPACEDTEX"),
            ],
        );
        let pkg = PkgArchive::from_bytes(pkg_bytes).unwrap();
        let src = SceneAssetSource::from_parts(Some(pkg), None, None);

        assert!(src.read_text("models/Layer Name .json").is_some());
        let (path, bytes) = src
            .read_texture_bytes("Layer Name ")
            .expect("trailing space in texture stem must resolve");
        assert_eq!(path, "materials/Layer Name .tex");
        assert_eq!(bytes, b"SPACEDTEX");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn loose_assets_match_case_insensitively_without_discarding_exact_paths() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("frame_rust_case_{unique}"));
        fs::create_dir(&dir).unwrap();
        fs::create_dir(dir.join("Materials")).unwrap();
        fs::create_dir(dir.join("Shaders")).unwrap();
        fs::write(dir.join("Materials/Wall Tile.tex"), b"original").unwrap();
        fs::write(dir.join("Shaders/Custom.vert"), b"vertex").unwrap();
        fs::write(dir.join("Shaders/Custom.frag"), b"fragment").unwrap();
        let src = SceneAssetSource::from_parts(None, Some(dir.clone()), None);
        let original = src.read_texture_bytes("wall tile");
        let custom_shader = src.has_project_shader("custom");
        let pair = src.read_shader_pair("custom");

        fs::write(dir.join("Materials/wall tile.tex"), b"other").unwrap();
        let exact = src.read_bytes("Materials/Wall Tile.tex");
        let ambiguous = src.read_bytes("materials/WALL TILE.tex");
        let _ = fs::remove_dir_all(dir);

        assert_eq!(
            original,
            Some(("materials/wall tile.tex".into(), b"original".to_vec()))
        );
        assert!(custom_shader);
        assert_eq!(pair, Some(("vertex".into(), "fragment".into())));
        assert_eq!(exact, Some(b"original".to_vec()));
        assert_eq!(ambiguous, None);
    }
}
