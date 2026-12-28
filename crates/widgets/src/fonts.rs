//! Typefaces that come with the app, all under the SIL Open Font License (`fonts/licenses`).

macro_rules! font {
    ($file:literal) => {
        include_bytes!(concat!("../fonts/", $file)).as_slice()
    };
}

/// Family name and its files.
pub const FAMILIES: &[(&str, &[&[u8]])] = &[
    (
        "Barlow Condensed",
        &[
            font!("BarlowCondensed-Medium.ttf"),
            font!("BarlowCondensed-Bold.ttf"),
        ],
    ),
    ("Big Shoulders Display", &[font!("BigShouldersDisplay.ttf")]),
    ("Bodoni Moda", &[font!("BodoniModa.ttf")]),
    ("Caveat", &[font!("Caveat.ttf")]),
    (
        "Courier Prime",
        &[
            font!("CourierPrime-Regular.ttf"),
            font!("CourierPrime-Bold.ttf"),
        ],
    ),
    (
        "DM Mono",
        &[font!("DMMono-Regular.ttf"), font!("DMMono-Medium.ttf")],
    ),
    ("DSEG7 Classic", &[font!("DSEG7.ttf")]),
    ("DSEG14 Classic", &[font!("DSEG14.ttf")]),
    ("Gruppo", &[font!("Gruppo.ttf")]),
    ("Jost", &[font!("Jost.ttf")]),
    ("Libre Barcode 39", &[font!("LibreBarcode39.ttf")]),
    ("Limelight", &[font!("Limelight.ttf")]),
    ("Megrim", &[font!("Megrim.ttf")]),
    ("Michroma", &[font!("Michroma.ttf")]),
    ("Pixelify Sans", &[font!("PixelifySans.ttf")]),
];

#[must_use]
pub fn files(family: &str) -> Option<&'static [&'static [u8]]> {
    FAMILIES
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(family))
        .map(|(_, files)| *files)
}
