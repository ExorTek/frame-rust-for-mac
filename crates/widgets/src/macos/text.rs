//! Typefaces and text for the renderer: the system's fonts, the app's own and a widget's.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::ptr::{self, NonNull};

use objc2_core_foundation::{
    CFArray, CFAttributedString, CFBoolean, CFData, CFDictionary, CFIndex,
    CFMutableAttributedString, CFNumber, CFRange, CFRetained, CFString, CFType, CGAffineTransform,
    CGFloat, CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{CGAffineTransformIdentity, CGContext, CGGlyph, CGMutablePath, CGPath};
use objc2_core_text::{
    CTFont, CTFontDescriptor, CTFontManagerCopyAvailableFontFamilyNames,
    CTFontManagerCreateFontDescriptorsFromData, CTFontSymbolicTraits, CTFontUIFontType,
    CTFramesetter, CTLine, CTLineTruncationType, CTRun, kCTFontAttributeName,
    kCTFontFamilyNameAttribute, kCTFontSymbolicTrait, kCTFontTraitsAttribute,
    kCTFontVariationAxisIdentifierKey, kCTFontVariationAxisMaximumValueKey,
    kCTFontVariationAxisMinimumValueKey, kCTFontWeightTrait,
    kCTForegroundColorFromContextAttributeName, kCTKernAttributeName,
};

use crate::fonts;
use crate::format::{Align, VerticalAlign, Weight};

/// Four-character OpenType weight axis identifier (`'wght'`).
const WGHT_AXIS: i64 = u32::from_be_bytes(*b"wght") as i64;

/// Synthetic oblique shear (~12 degrees) for fonts that lack an italic cut.
const SYNTHETIC_ITALIC: CGAffineTransform = CGAffineTransform {
    a: 1.0,
    b: 0.0,
    c: 0.2125,
    d: 1.0,
    tx: 0.0,
    ty: 0.0,
};

#[derive(Debug)]
pub struct Error(pub(crate) String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

/// How a text is set.
pub struct Style<'a> {
    pub font: &'a str,
    pub size: f32,
    pub weight: Weight,
    pub italic: bool,
    pub align: Align,
    pub valign: VerticalAlign,
    pub wrap: bool,
    pub fit: bool,
    pub line_height: Option<f32>,
    pub spacing: f32,
}

impl Default for Style<'_> {
    fn default() -> Self {
        Self {
            font: "",
            size: 16.0,
            weight: Weight::Regular,
            italic: false,
            align: Align::Center,
            valign: VerticalAlign::Middle,
            wrap: false,
            fit: false,
            line_height: None,
            spacing: 0.0,
        }
    }
}

/// One loaded font face and the traits Core Text knows it by.
#[derive(Clone)]
struct Face {
    descriptor: CFRetained<CTFontDescriptor>,
    family: String,
    /// Core Text normalized weight (-1.0 to 1.0).
    weight: f64,
    italic: bool,
    /// Minimum and maximum CSS weight if the font has a `'wght'` variation axis.
    wght_axis: Option<(f64, f64)>,
}

/// A laid-out line positioned in top-down widget coordinates relative to the text box's origin.
struct PlacedLine {
    line: CFRetained<CTLine>,
    x: f64,
    baseline_y: f64,
}

/// Text laid out into a box, ready to draw or turn into glyph outlines.
pub struct TextLayout {
    lines: Vec<PlacedLine>,
    /// Measured width of the longest line.
    pub width: f32,
    /// Total height of the laid-out lines.
    pub height: f32,
}

impl TextLayout {
    /// Draws every line using the context's fill colour, flipping locally so Core Text stays upright
    /// in the top-down surface.
    pub fn draw_solid(&self, ctx: &CGContext, x: f32, y: f32, [r, g, b, a]: [f32; 4]) {
        CGContext::save_g_state(Some(ctx));
        CGContext::set_rgb_fill_color(
            Some(ctx),
            f64::from(r),
            f64::from(g),
            f64::from(b),
            f64::from(a),
        );
        for placed in &self.lines {
            CGContext::save_g_state(Some(ctx));
            CGContext::translate_ctm(
                Some(ctx),
                f64::from(x) + placed.x,
                f64::from(y) + placed.baseline_y,
            );
            // Flip locally back to y-up so Core Text places glyphs and diacritics upright.
            CGContext::scale_ctm(Some(ctx), 1.0, -1.0);
            // SAFETY: `CGAffineTransformIdentity` is a static constant from Core Graphics.
            let identity = unsafe { CGAffineTransformIdentity };
            CGContext::set_text_matrix(Some(ctx), identity);
            CGContext::set_text_position(Some(ctx), 0.0, 0.0);
            // SAFETY: `placed.line` is a valid retained `CTLine` and `ctx` is an active context.
            unsafe { placed.line.draw(ctx) };
            CGContext::restore_g_state(Some(ctx));
        }
        CGContext::restore_g_state(Some(ctx));
    }
}

pub struct Typesetter {
    /// The app's bundled families, loaded from compiled-in bytes when first used.
    ours: RefCell<HashMap<&'static str, Vec<Face>>>,
    /// The fonts of the widget being drawn, and those of others drawn before.
    theirs: RefCell<HashMap<PathBuf, Vec<Face>>>,
    /// Installed system families, lowercased name -> canonical family name.
    system_names: HashMap<String, String>,
    /// Cached descriptors of system families queried so far.
    system_faces: RefCell<HashMap<String, Vec<Face>>>,
    folder: RefCell<Option<PathBuf>>,
}

/// Core Text normalized weight (-1.0 to 1.0), matching Apple's `NSFontWeight` scale.
fn ct_weight(weight: Weight) -> f64 {
    match weight {
        Weight::Thin => -0.6,
        Weight::Light => -0.4,
        Weight::Regular => 0.0,
        Weight::Medium => 0.23,
        Weight::Semibold => 0.3,
        Weight::Bold => 0.4,
        Weight::Black => 0.62,
    }
}

/// CSS/OpenType numeric weight (100 to 900) for variable fonts' `'wght'` axis.
fn css_weight(weight: Weight) -> f64 {
    match weight {
        Weight::Thin => 100.0,
        Weight::Light => 300.0,
        Weight::Regular => 400.0,
        Weight::Medium => 500.0,
        Weight::Semibold => 600.0,
        Weight::Bold => 700.0,
        Weight::Black => 900.0,
    }
}

/// Inspects a `CTFontDescriptor` for its family name, traits and optional `'wght'` variation range.
fn inspect_descriptor(descriptor: CFRetained<CTFontDescriptor>) -> Face {
    // SAFETY: `kCTFontFamilyNameAttribute` is a valid Core Text constant.
    let family = unsafe { descriptor.attribute(kCTFontFamilyNameAttribute) }
        .and_then(|v| v.downcast::<CFString>().ok())
        .map(|s| s.to_string())
        .unwrap_or_default();

    let mut weight = 0.0;
    let mut italic = false;
    // SAFETY: `kCTFontTraitsAttribute` is a valid Core Text constant.
    if let Some(traits_val) = unsafe { descriptor.attribute(kCTFontTraitsAttribute) }
        && let Ok(traits) = traits_val.downcast::<CFDictionary>()
    {
        // SAFETY: `traits` is a CF dictionary with CFString keys and CFType values.
        let traits: &CFDictionary<CFString, CFType> = unsafe { traits.cast_unchecked() };
        // SAFETY: `kCTFontWeightTrait` is a valid Core Text static constant.
        let weight_key = unsafe { kCTFontWeightTrait };
        if let Some(w) = traits
            .get(weight_key)
            .and_then(|v| v.downcast::<CFNumber>().ok())
            .and_then(|n| n.as_f64())
        {
            weight = w;
        }
        // SAFETY: `kCTFontSymbolicTrait` is a valid Core Text static constant.
        let sym_key = unsafe { kCTFontSymbolicTrait };
        if let Some(sym) = traits
            .get(sym_key)
            .and_then(|v| v.downcast::<CFNumber>().ok())
            .and_then(|n| n.as_i64())
        {
            italic = (sym as u32 & CTFontSymbolicTraits::TraitItalic.0) != 0;
        }
    }

    // Probe the `'wght'` variation axis once when loading the face.
    // SAFETY: `descriptor` is valid and `ptr::null()` asks for the identity matrix.
    let probe = unsafe { CTFont::with_font_descriptor(&descriptor, 12.0, ptr::null()) };
    let wght_axis = find_wght_axis(&probe);

    Face {
        descriptor,
        family,
        weight,
        italic,
        wght_axis,
    }
}

/// Returns `(min, max)` of a font's `'wght'` variation axis, if it is a variable weight font.
fn find_wght_axis(font: &CTFont) -> Option<(f64, f64)> {
    // SAFETY: `font` is a valid `CTFont`.
    let axes = unsafe { font.variation_axes() }?;
    // SAFETY: `CTFontCopyVariationAxes` returns an array of `CFDictionary` axis descriptions.
    let axes: &CFArray<CFDictionary> = unsafe { axes.cast_unchecked() };
    for axis in axes.iter() {
        // SAFETY: axis dictionary has `CFString` keys and `CFType` values.
        let dict: &CFDictionary<CFString, CFType> = unsafe { axis.cast_unchecked() };
        // SAFETY: Core Text axis key constants are valid static `CFString`s.
        let id = dict
            .get(unsafe { kCTFontVariationAxisIdentifierKey })
            .and_then(|v| v.downcast::<CFNumber>().ok())
            .and_then(|n| n.as_i64());
        if id != Some(WGHT_AXIS) {
            continue;
        }
        // SAFETY: Core Text axis key constants are valid static `CFString`s.
        let min = dict
            .get(unsafe { kCTFontVariationAxisMinimumValueKey })
            .and_then(|v| v.downcast::<CFNumber>().ok())
            .and_then(|n| n.as_f64())?;
        // SAFETY: Core Text axis key constants are valid static `CFString`s.
        let max = dict
            .get(unsafe { kCTFontVariationAxisMaximumValueKey })
            .and_then(|v| v.downcast::<CFNumber>().ok())
            .and_then(|n| n.as_f64())?;
        if max > min {
            return Some((min, max));
        }
    }
    None
}

/// Extracts every `Face` from an array of `CTFontDescriptor`s returned by Core Text.
fn faces_from_array(array: &CFArray) -> Vec<Face> {
    // SAFETY: callers pass arrays documented to hold `CTFontDescriptor` items.
    let descriptors: &CFArray<CTFontDescriptor> = unsafe { array.cast_unchecked() };
    descriptors.iter().map(inspect_descriptor).collect()
}

/// Loads descriptors from in-memory font bytes, process-locally without touching system fonts.
fn load_faces_from_data(data: &CFData) -> Vec<Face> {
    // SAFETY: `data` is a valid `CFData` containing font bytes.
    let array = unsafe { CTFontManagerCreateFontDescriptorsFromData(data) };
    faces_from_array(&array)
}

/// Picks the face closest to `weight` and `italic` and instantiates it at `size`.
fn instantiate(
    faces: &[Face],
    size: f64,
    weight: Weight,
    italic: bool,
) -> Option<CFRetained<CTFont>> {
    let target_ct = ct_weight(weight);
    let best = faces.iter().min_by(|a, b| {
        let score = |f: &Face| {
            let slant_penalty = if f.italic == italic { 0.0 } else { 10.0 };
            let weight_diff = if f.wght_axis.is_some() {
                0.0
            } else {
                (f.weight - target_ct).abs()
            };
            slant_penalty + weight_diff
        };
        score(a).total_cmp(&score(b))
    })?;

    let mut desc = best.descriptor.clone();
    if let Some((min, max)) = best.wght_axis {
        let wanted = css_weight(weight).clamp(min, max);
        let axis_id = CFNumber::new_i64(WGHT_AXIS);
        // SAFETY: `desc` and `axis_id` are valid CF objects.
        desc = unsafe { desc.copy_with_variation(&axis_id, wanted) };
    }

    let matrix = if italic && !best.italic {
        &SYNTHETIC_ITALIC as *const CGAffineTransform
    } else {
        ptr::null()
    };
    // SAFETY: `desc` is valid and `matrix` is either null or points to a valid transform.
    Some(unsafe { CTFont::with_font_descriptor(&desc, size, matrix) })
}

/// Creates the macOS system UI font at `size`, `weight` and `italic`.
fn system_ui_font(size: f64, weight: Weight, italic: bool) -> Result<CFRetained<CTFont>, Error> {
    // SAFETY: `None` requests the system language UI font.
    let base = unsafe { CTFont::new_ui_font_for_language(CTFontUIFontType::System, size, None) }
        .ok_or_else(|| Error("no system UI font".into()))?;

    let weight_num = CFNumber::new_f64(ct_weight(weight));
    let mut trait_keys: Vec<&CFType> = Vec::with_capacity(2);
    let mut trait_vals: Vec<&CFType> = Vec::with_capacity(2);
    // SAFETY: `kCTFontWeightTrait` is a valid static CFString.
    trait_keys.push(unsafe { kCTFontWeightTrait }.as_ref());
    trait_vals.push(weight_num.as_ref());

    let sym_num;
    if italic {
        let mut sym = CTFontSymbolicTraits::TraitItalic.0;
        if matches!(weight, Weight::Bold | Weight::Black) {
            sym |= CTFontSymbolicTraits::TraitBold.0;
        }
        sym_num = CFNumber::new_i64(i64::from(sym));
        // SAFETY: `kCTFontSymbolicTrait` is a valid static CFString.
        trait_keys.push(unsafe { kCTFontSymbolicTrait }.as_ref());
        trait_vals.push(sym_num.as_ref());
    }

    let traits_dict = CFDictionary::<CFType, CFType>::from_slices(&trait_keys, &trait_vals);
    // SAFETY: `kCTFontTraitsAttribute` is a valid static CFString.
    let attrs = CFDictionary::<CFType, CFType>::from_slices(
        &[unsafe { kCTFontTraitsAttribute }.as_ref()],
        &[traits_dict.as_ref()],
    );
    // SAFETY: `attrs` has valid Core Text attribute keys and values.
    let trait_desc = unsafe { CTFontDescriptor::with_attributes(attrs.as_ref()) };
    // SAFETY: `base` and `trait_desc` are valid CF objects.
    let font = unsafe { base.copy_with_attributes(size, ptr::null(), Some(&trait_desc)) };

    if italic {
        // SAFETY: `font` is a valid `CTFont`.
        let has_italic =
            unsafe { font.symbolic_traits() }.contains(CTFontSymbolicTraits::TraitItalic);
        if !has_italic {
            // SAFETY: `font` is a valid `CTFont`.
            if let Some(slanted) = unsafe {
                font.copy_with_symbolic_traits(
                    size,
                    ptr::null(),
                    CTFontSymbolicTraits::TraitItalic,
                    CTFontSymbolicTraits::TraitItalic,
                )
            } {
                return Ok(slanted);
            }
            // SAFETY: `font` is valid and `&SYNTHETIC_ITALIC` points to a valid transform.
            return Ok(unsafe { font.copy_with_attributes(size, &SYNTHETIC_ITALIC, None) });
        }
    }
    Ok(font)
}

/// Whether `font` contains glyphs for every alphanumeric character in `text`.
fn font_covers(font: &CTFont, text: &str) -> bool {
    let utf16: Vec<u16> = text
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| {
            let mut buf = [0u16; 2];
            let slice = c.encode_utf16(&mut buf);
            let len = slice.len();
            [buf[0], buf[1]].into_iter().take(len)
        })
        .collect();
    if utf16.is_empty() {
        return true;
    }
    let mut glyphs = vec![0 as CGGlyph; utf16.len()];
    let Some(chars_ptr) = NonNull::new(utf16.as_ptr().cast_mut()) else {
        return true;
    };
    let Some(glyphs_ptr) = NonNull::new(glyphs.as_mut_ptr()) else {
        return true;
    };
    // SAFETY: `utf16` and `glyphs` both hold `utf16.len()` elements for the duration of the call.
    unsafe { font.glyphs_for_characters(chars_ptr, glyphs_ptr, utf16.len() as CFIndex) }
}

/// Builds a `CFAttributedString` with `font`, context foreground colour and optional inter-letter
/// kerning (omitted on the final character of each line so centred/right alignment stays true).
fn attributed(
    text: &str,
    font: &CTFont,
    kern: f64,
) -> Result<CFRetained<CFAttributedString>, Error> {
    let cf_str = CFString::from_str(text);
    let len = cf_str.length();
    let fg_from_ctx = CFBoolean::new(true);
    // SAFETY: `kCTFontAttributeName` and `kCTForegroundColorFromContextAttributeName` are valid
    // Core Text static keys.
    let base_attrs = CFDictionary::<CFType, CFType>::from_slices(
        &[
            unsafe { kCTFontAttributeName }.as_ref(),
            unsafe { kCTForegroundColorFromContextAttributeName }.as_ref(),
        ],
        &[font.as_ref(), fg_from_ctx.as_ref()],
    );
    // SAFETY: `cf_str` and `base_attrs` are valid CF objects.
    let attr = unsafe { CFAttributedString::new(None, Some(&cf_str), Some(base_attrs.as_ref())) }
        .ok_or_else(|| Error("no attributed string".into()))?;

    if kern == 0.0 || len <= 1 {
        return Ok(attr);
    }

    let mutable = CFMutableAttributedString::new_copy(None, 0, Some(&attr))
        .ok_or_else(|| Error("no mutable attributed string".into()))?;
    let kern_num = CFNumber::new_f64(kern);
    // Apply kerning between letters of each line, never after the last character of a line.
    let mut offset: CFIndex = 0;
    for part in text.split('\n') {
        let part_utf16 = part.encode_utf16().count() as CFIndex;
        let last_utf16 = part.chars().next_back().map_or(0, char::len_utf16) as CFIndex;
        let span = part_utf16 - last_utf16;
        if span > 0 {
            let range = CFRange {
                location: offset,
                length: span,
            };
            // SAFETY: `range` lies within `mutable` and `kCTKernAttributeName` expects a CFNumber.
            unsafe {
                CFMutableAttributedString::set_attribute(
                    Some(&mutable),
                    range,
                    Some(kCTKernAttributeName),
                    Some(kern_num.as_ref()),
                );
            }
        }
        offset += part_utf16 + 1; // +1 for '\n'
    }
    Ok(CFAttributedString::new_copy(None, Some(mutable.as_ref())).unwrap_or(attr))
}

impl Typesetter {
    /// # Errors
    /// Kept as `Result` to mirror the Windows backend.
    pub fn new() -> Result<Self, Error> {
        let mut system_names = HashMap::new();
        for family in installed_families() {
            system_names.entry(family.to_lowercase()).or_insert(family);
        }
        Ok(Self {
            ours: RefCell::default(),
            theirs: RefCell::default(),
            system_names,
            system_faces: RefCell::default(),
            folder: RefCell::default(),
        })
    }

    /// Makes the fonts of a widget's folder known until the next call.
    pub fn use_folder(&self, folder: Option<&Path>, files: &[String]) {
        let folder = folder.filter(|_| !files.is_empty());
        *self.folder.borrow_mut() = folder.map(Path::to_path_buf);
        let Some(folder) = folder else { return };
        self.theirs
            .borrow_mut()
            .entry(folder.to_path_buf())
            .or_insert_with(|| {
                let mut loaded = Vec::new();
                for name in files.iter().take(8) {
                    let Some(path) = crate::library::inside(folder, name) else {
                        continue;
                    };
                    if !path.is_file() {
                        continue;
                    }
                    match std::fs::read(&path) {
                        Ok(bytes) => {
                            let data = CFData::from_bytes(&bytes);
                            loaded.extend(load_faces_from_data(&data));
                        }
                        Err(err) => {
                            tracing::warn!("fonts of {}: {err}", folder.display());
                        }
                    }
                }
                loaded
            });
    }

    /// Forgets the fonts read from folders, whose files may have changed.
    pub fn forget_folders(&self) {
        self.theirs.borrow_mut().clear();
    }

    fn ours(&self, family: &str) -> Option<Vec<Face>> {
        let (name, files) = fonts::FAMILIES
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(family))?;
        let mut cache = self.ours.borrow_mut();
        let faces = cache.entry(name).or_insert_with(|| {
            let mut loaded = Vec::new();
            for bytes in *files {
                let data = CFData::from_static_bytes(bytes);
                loaded.extend(load_faces_from_data(&data));
            }
            loaded
        });
        (!faces.is_empty()).then(|| faces.clone())
    }

    fn system_family(&self, family: &str) -> Option<Vec<Face>> {
        let key = family.to_lowercase();
        // Map Windows' Consolas to macOS's Menlo when Consolas is not installed so terminal
        // block widgets stay monospace.
        let exact = self.system_names.get(&key).or_else(|| {
            (key == "consolas")
                .then(|| self.system_names.get("menlo"))
                .flatten()
        })?;
        let mut cache = self.system_faces.borrow_mut();
        let faces = cache.entry(exact.clone()).or_insert_with(|| {
            let cf_name = CFString::from_str(exact);
            // SAFETY: `kCTFontFamilyNameAttribute` is a valid Core Text static key.
            let attrs = CFDictionary::<CFType, CFType>::from_slices(
                &[unsafe { kCTFontFamilyNameAttribute }.as_ref()],
                &[cf_name.as_ref()],
            );
            // SAFETY: `attrs` holds a valid family-name attribute.
            let query = unsafe { CTFontDescriptor::with_attributes(attrs.as_ref()) };
            // SAFETY: `None` requests matching descriptors across installed system fonts.
            let matched = unsafe { query.matching_font_descriptors(None) };
            match matched {
                Some(array) => faces_from_array(&array)
                    .into_iter()
                    .filter(|f| f.family.eq_ignore_ascii_case(exact))
                    .collect(),
                None => Vec::new(),
            }
        });
        (!faces.is_empty()).then(|| faces.clone())
    }

    /// Finds the faces for `family` across widget folder, bundled app fonts and system fonts.
    fn find_faces(&self, family: &str) -> Option<Vec<Face>> {
        let theirs = self.folder.borrow().as_ref().and_then(|folder| {
            let map = self.theirs.borrow();
            let faces = map.get(folder)?;
            let matched: Vec<Face> = faces
                .iter()
                .filter(|f| f.family.eq_ignore_ascii_case(family))
                .cloned()
                .collect();
            (!matched.is_empty()).then_some(matched)
        });
        theirs
            .or_else(|| self.ours(family))
            .or_else(|| self.system_family(family))
    }

    /// Creates a `CTFont` for `family`, falling back to the system UI font when missing or unable
    /// to write all alphanumeric letters of `text`.
    fn resolve_font(
        &self,
        text: &str,
        family: &str,
        size: f64,
        weight: Weight,
        italic: bool,
    ) -> Result<CFRetained<CTFont>, Error> {
        let asked = family.trim();
        // A word half in one typeface and half in another looks broken, so a family that lacks
        // one of its letters gives way for the whole text.
        if !asked.is_empty()
            && let Some(faces) = self.find_faces(asked)
            && let Some(font) = instantiate(&faces, size, weight, italic)
            && font_covers(&font, text)
        {
            return Ok(font);
        }
        system_ui_font(size, weight, italic)
    }

    /// Lays `text` out in a box of `width` by `height`.
    ///
    /// # Errors
    /// When Core Text cannot create the font or attributed string.
    pub fn layout(
        &self,
        text: &str,
        style: &Style,
        width: f32,
        height: f32,
    ) -> Result<TextLayout, Error> {
        let mut size = style.size.clamp(1.0, 1000.0);
        let mut font = self.resolve_font(
            text,
            style.font,
            f64::from(size),
            style.weight,
            style.italic,
        )?;
        if style.fit && width > 0.0 {
            let kern = f64::from(style.spacing);
            let free = build_layout(text, &font, style, size, kern, 1e5, height, false)?;
            if free.width > width {
                size = (size * width / free.width * 0.995).max(1.0);
                font = self.resolve_font(
                    text,
                    style.font,
                    f64::from(size),
                    style.weight,
                    style.italic,
                )?;
            }
        }
        let kern = f64::from(style.spacing * size / style.size.max(1.0));
        build_layout(text, &font, style, size, kern, width, height, !style.fit)
    }

    /// The edges of a layout's letters as a single `CGPath` in top-down widget coordinates.
    /// When `normalize` is true, overlapping contours of variable fonts are merged so strokes have
    /// no inner crossings.
    #[must_use]
    pub fn edges(
        &self,
        layout: &TextLayout,
        x: f32,
        y: f32,
        normalize: bool,
    ) -> Option<CFRetained<CGPath>> {
        let combined = CGMutablePath::new();
        let mut has_any = false;
        for placed in &layout.lines {
            // SAFETY: `placed.line` is a valid `CTLine`.
            let runs = unsafe { placed.line.glyph_runs() };
            // SAFETY: `CTLineGetGlyphRuns` returns an array of `CTRun`s.
            let runs: &CFArray<CTRun> = unsafe { runs.cast_unchecked() };
            for run in runs.iter() {
                // SAFETY: `run` is a valid `CTRun`.
                let count = unsafe { run.glyph_count() };
                if count <= 0 {
                    continue;
                }
                // SAFETY: `run` is a valid `CTRun` and its attributes dictionary has CFString keys.
                let attrs = unsafe { run.attributes() };
                // SAFETY: run attribute keys are `CFString`, values are `CFType`.
                let attrs: &CFDictionary<CFString, CFType> = unsafe { attrs.cast_unchecked() };
                // SAFETY: `kCTFontAttributeName` is a valid Core Text static key.
                let Some(run_font) = attrs
                    .get(unsafe { kCTFontAttributeName })
                    .and_then(|v| v.downcast::<CTFont>().ok())
                else {
                    continue;
                };

                let len = count as usize;
                let range = CFRange {
                    location: 0,
                    length: count,
                };
                let mut glyphs = vec![0 as CGGlyph; len];
                let mut positions = vec![CGPoint::new(0.0, 0.0); len];
                let Some(glyphs_ptr) = NonNull::new(glyphs.as_mut_ptr()) else {
                    continue;
                };
                let Some(pos_ptr) = NonNull::new(positions.as_mut_ptr()) else {
                    continue;
                };
                // SAFETY: buffers are sized to `count` elements.
                unsafe {
                    run.glyphs(range, glyphs_ptr);
                    run.positions(range, pos_ptr);
                }

                for (glyph, pos) in glyphs.into_iter().zip(positions) {
                    // Transform from y-up glyph space into top-down widget space.
                    let transform = CGAffineTransform {
                        a: 1.0,
                        b: 0.0,
                        c: 0.0,
                        d: -1.0,
                        tx: f64::from(x) + placed.x + pos.x,
                        ty: f64::from(y) + placed.baseline_y - pos.y,
                    };
                    // SAFETY: `run_font` is valid and `transform` points to a valid affine matrix.
                    let glyph_path = unsafe { run_font.path_for_glyph(glyph, &transform) };
                    if let Some(glyph_path) = glyph_path {
                        // SAFETY: `combined` and `glyph_path` are valid paths.
                        unsafe {
                            CGMutablePath::add_path(
                                Some(&combined),
                                ptr::null(),
                                Some(&glyph_path),
                            );
                        }
                        has_any = true;
                    }
                }
            }
        }
        if !has_any {
            return None;
        }
        let path: CFRetained<CGPath> = (&combined).into();
        if normalize {
            // Letters of variable fonts are made of parts that overlap; joined, their inner
            // edges are gone.
            if let Some(clean) = CGPath::new_copy_by_normalizing(Some(&path), false) {
                return Some(clean);
            }
        }
        Some(path)
    }
}

/// Builds `CTLine`s (single/multi-line with optional wrapping or ellipsis truncation) and computes
/// their aligned top-down positions inside `(width, height)`.
#[allow(clippy::too_many_arguments)]
fn build_layout(
    text: &str,
    font: &CTFont,
    style: &Style,
    size: f32,
    kern: f64,
    width: f32,
    height: f32,
    allow_truncate: bool,
) -> Result<TextLayout, Error> {
    let box_w = f64::from(width.max(0.0));
    let box_h = f64::from(height.max(0.0));

    let raw_lines: Vec<CFRetained<CTLine>> = if style.wrap && !style.fit {
        let attr = attributed(text, font, kern)?;
        // SAFETY: `attr` is a valid `CFAttributedString`.
        let framesetter = unsafe { CTFramesetter::with_attributed_string(&attr) };
        let frame_rect = CGRect::new(
            CGPoint::new(0.0, 0.0),
            CGSize::new(box_w.max(1.0), 100_000.0),
        );
        // SAFETY: `ptr::null()` asks for an untransformed rectangle path.
        let frame_path = unsafe { CGPath::with_rect(frame_rect, ptr::null()) };
        // SAFETY: `framesetter` and `frame_path` are valid CF objects.
        let frame = unsafe {
            framesetter.frame(
                CFRange {
                    location: 0,
                    length: 0,
                },
                &frame_path,
                None,
            )
        };
        // SAFETY: `frame` is a valid `CTFrame`.
        let array = unsafe { frame.lines() };
        // SAFETY: `CTFrameGetLines` returns an array of `CTLine` objects.
        let array: &CFArray<CTLine> = unsafe { array.cast_unchecked() };
        array.to_vec()
    } else {
        let mut lines = Vec::new();
        let mut ellipsis: Option<CFRetained<CTLine>> = None;
        for part in text.split('\n') {
            let attr = attributed(part, font, kern)?;
            // SAFETY: `attr` is a valid `CFAttributedString`.
            let mut line = unsafe { CTLine::with_attributed_string(&attr) };
            if allow_truncate && box_w > 0.0 {
                let visible = visible_width(&line);
                if visible > box_w + 0.5 {
                    let token = match &ellipsis {
                        Some(tok) => tok,
                        None => {
                            let tok_attr = attributed("\u{2026}", font, 0.0)?;
                            // SAFETY: `tok_attr` is a valid `CFAttributedString`.
                            let tok = unsafe { CTLine::with_attributed_string(&tok_attr) };
                            ellipsis.insert(tok)
                        }
                    };
                    // SAFETY: `line` and `token` are valid `CTLine` objects.
                    if let Some(trimmed) = unsafe {
                        line.truncated_line(box_w, CTLineTruncationType::End, Some(token))
                    } {
                        line = trimmed;
                    } else if let Some(trimmed) =
                        // SAFETY: `line` is valid and `None` truncates without a token.
                        unsafe {
                            line.truncated_line(box_w, CTLineTruncationType::End, None)
                        }
                    {
                        line = trimmed;
                    }
                }
            }
            lines.push(line);
        }
        lines
    };

    // SAFETY: `font` is a valid `CTFont`.
    let (ascent, descent, leading) =
        unsafe { (font.ascent(), font.descent(), font.leading().max(0.0)) };
    let (line_step, first_baseline) = match style.line_height {
        Some(share) => {
            let step = f64::from(size * share.clamp(0.3, 5.0));
            (step, step * 0.8)
        }
        None => {
            let step = (ascent + descent + leading).max(f64::from(size));
            (step, ascent + leading * 0.5)
        }
    };

    let count = raw_lines.len();
    let total_h = line_step * count as f64;
    let top_y = match style.valign {
        VerticalAlign::Top => 0.0,
        VerticalAlign::Middle => (box_h - total_h) / 2.0,
        VerticalAlign::Bottom => box_h - total_h,
    };

    let flush: CGFloat = match style.align {
        Align::Left => 0.0,
        Align::Center => 0.5,
        Align::Right => 1.0,
    };

    let mut max_w = 0.0f64;
    let mut placed = Vec::with_capacity(count);
    for (i, line) in raw_lines.into_iter().enumerate() {
        let w = visible_width(&line);
        if w > max_w {
            max_w = w;
        }
        // SAFETY: `line` is a valid `CTLine`.
        let x = unsafe { line.pen_offset_for_flush(flush, box_w) };
        let baseline_y = top_y + first_baseline + i as f64 * line_step;
        placed.push(PlacedLine {
            line,
            x,
            baseline_y,
        });
    }

    Ok(TextLayout {
        lines: placed,
        width: max_w as f32,
        height: total_h as f32,
    })
}

/// Typographic width of `line` without trailing whitespace.
fn visible_width(line: &CTLine) -> f64 {
    // SAFETY: `line` is valid and null pointers omit ascent/descent/leading outputs.
    let full =
        unsafe { line.typographic_bounds(ptr::null_mut(), ptr::null_mut(), ptr::null_mut()) };
    // SAFETY: `line` is a valid `CTLine`.
    let trail = unsafe { line.trailing_whitespace_width() };
    (full - trail).max(0.0)
}

/// Names of the families installed on the system, sorted and deduplicated.
#[must_use]
pub fn installed_families() -> Vec<String> {
    // SAFETY: `CTFontManagerCopyAvailableFontFamilyNames` returns a retained array of `CFString`s.
    let array = unsafe { CTFontManagerCopyAvailableFontFamilyNames() };
    // SAFETY: every element in the returned array is a `CFString`.
    let families: &CFArray<CFString> = unsafe { array.cast_unchecked() };
    let mut names: Vec<String> = families.iter().map(|s| s.to_string()).collect();
    names.sort_by_key(|name| name.to_lowercase());
    names.dedup();
    names
}

/// Latin letters without their marks: `ÇARŞAMBA` becomes `CARSAMBA`.
#[must_use]
pub fn without_marks(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            'Ç' | 'Ć' | 'Č' => 'C',
            'ç' | 'ć' | 'č' => 'c',
            'Ğ' => 'G',
            'ğ' => 'g',
            'İ' | 'Í' | 'Ì' | 'Î' | 'Ï' => 'I',
            'ı' | 'í' | 'ì' | 'î' | 'ï' => 'i',
            'Ö' | 'Ó' | 'Ò' | 'Ô' | 'Õ' | 'Ø' => 'O',
            'ö' | 'ó' | 'ò' | 'ô' | 'õ' | 'ø' => 'o',
            'Ş' | 'Š' | 'Ś' => 'S',
            'ş' | 'š' | 'ś' => 's',
            'Ü' | 'Ú' | 'Ù' | 'Û' => 'U',
            'ü' | 'ú' | 'ù' | 'û' => 'u',
            'Á' | 'À' | 'Â' | 'Ä' | 'Ã' | 'Å' => 'A',
            'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' => 'a',
            'É' | 'È' | 'Ê' | 'Ë' | 'Ě' => 'E',
            'é' | 'è' | 'ê' | 'ë' | 'ě' => 'e',
            'Ñ' | 'Ń' | 'Ň' => 'N',
            'ñ' | 'ń' | 'ň' => 'n',
            'Ž' | 'Ź' | 'Ż' => 'Z',
            'ž' | 'ź' | 'ż' => 'z',
            other => other,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macos::surface::Surface;

    #[test]
    fn our_families_are_found_with_their_weights() {
        let set = Typesetter::new().unwrap();
        for (family, _) in fonts::FAMILIES {
            let faces = set.find_faces(family);
            assert!(faces.is_some_and(|f| !f.is_empty()), "{family}");
        }
        for family in ["Big Shoulders Display", "Jost", "Bodoni Moda"] {
            let faces = set.find_faces(family).unwrap();
            let reg = instantiate(&faces, 24.0, Weight::Regular, false).unwrap();
            let bold = instantiate(&faces, 24.0, Weight::Bold, false).unwrap();
            // Variable fonts must differ in their `'wght'` variation dictionary when bold.
            // SAFETY: `reg` and `bold` are valid `CTFont` objects.
            let reg_var = unsafe { reg.variation() };
            // SAFETY: `bold` is a valid `CTFont`.
            let bold_var = unsafe { bold.variation() };
            assert_ne!(reg_var, bold_var, "{family}");
        }
        assert!(installed_families().iter().any(|f| f == "Helvetica"));
        assert_eq!(without_marks("ÇARŞAMBA İğne"), "CARSAMBA Igne");
    }

    #[test]
    fn a_text_is_shrunk_to_its_box() {
        let set = Typesetter::new().unwrap();
        let measure = |fit| {
            let style = Style {
                size: 60.0,
                fit,
                font: "Jost",
                ..Style::default()
            };
            let layout = set
                .layout("a rather long title", &style, 100.0, 80.0)
                .unwrap();
            (layout.width, layout.height)
        };
        let (fitted, height) = measure(true);
        assert!(fitted <= 100.0 && fitted > 85.0, "{fitted}");
        assert!(height < measure(false).1 / 2.0);
    }

    #[test]
    fn upright_t_has_stem_under_its_bar() {
        let set = Typesetter::new().unwrap();
        let surface = Surface::new(64, 64).unwrap();
        let style = Style {
            font: "Jost",
            size: 48.0,
            weight: Weight::Bold,
            align: Align::Center,
            valign: VerticalAlign::Middle,
            ..Style::default()
        };
        let layout = set.layout("T", &style, 64.0, 64.0).unwrap();
        layout.draw_solid(surface.context(), 0.0, 0.0, [0.0, 0.0, 0.0, 1.0]);

        let pixels = surface.pixels();
        // Count opaque dark pixels per row: the crossbar near the top must be wider than the
        // vertical stem beneath it.
        let mut row_counts: Vec<(usize, usize)> = Vec::new();
        for y in 0..64usize {
            let dark = (0..64usize)
                .filter(|&x| pixels[(y * 64 + x) * 4 + 3] > 128)
                .count();
            if dark > 0 {
                row_counts.push((y, dark));
            }
        }
        assert!(row_counts.len() >= 15, "T did not render: {row_counts:?}");
        let top_bar_width = row_counts[..row_counts.len() / 3]
            .iter()
            .map(|&(_, c)| c)
            .max()
            .unwrap();
        let bottom_stem_width = row_counts[row_counts.len() * 2 / 3..]
            .iter()
            .map(|&(_, c)| c)
            .max()
            .unwrap();
        assert!(
            top_bar_width > bottom_stem_width * 2,
            "expected crossbar ({top_bar_width}) above narrower stem ({bottom_stem_width})"
        );
    }
}
