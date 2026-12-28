//! The `widget.json` format. Positions and sizes are design units at 96 DPI.

use serde::{Deserialize, Serialize};

/// Largest width or height of a widget, in design units.
pub const MAX_SIZE: f32 = 2048.0;
/// Most elements one widget may have.
pub const MAX_ELEMENTS: usize = 600;

/// One widget, as written in its `widget.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Widget {
    pub name: String,
    pub description: String,
    /// Groups widgets in the gallery: `clock`, `system`, `media`, `calendar`, `weather`, ...
    pub category: String,
    pub author: String,
    /// The family it is drawn like; the library shows a set's widgets together.
    pub set: String,
    /// Its letters stand on the wallpaper itself, with nothing of its own behind them: such
    /// widgets take the colours chosen for all.
    pub on_wallpaper: bool,
    /// Font files of the widget's folder, whose families its texts can name.
    pub fonts: Vec<String>,
    /// Width and height in design units.
    pub size: [f32; 2],
    /// What the user can change, in the order the settings panel lists it.
    pub settings: Vec<Setting>,
    /// Ready-made choices of settings, mostly colours, that the user picks with one click.
    pub palettes: Vec<Palette>,
    /// Drawn in this order, later ones on top.
    pub elements: Vec<Element>,
}

/// Settings that go together.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Palette {
    pub name: String,
    pub values: std::collections::BTreeMap<String, serde_json::Value>,
}

/// One entry of a widget's settings panel, read as `{settings.<key>}`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Setting {
    pub key: String,
    #[serde(default)]
    pub label: String,
    #[serde(flatten)]
    pub kind: SettingKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum SettingKind {
    Color {
        default: String,
    },
    Number {
        default: f64,
        #[serde(default)]
        min: f64,
        #[serde(default = "hundred")]
        max: f64,
        #[serde(default = "one")]
        step: f64,
    },
    Toggle {
        default: bool,
    },
    Choice {
        default: String,
        options: Vec<String>,
    },
    Text {
        default: String,
    },
    Font {
        default: String,
    },
    /// A city; its time is read as `{<key>:HH:mm}`, its name as `{settings.<key>}`.
    City {
        default: String,
    },
}

fn hundred() -> f64 {
    100.0
}

fn one() -> f64 {
    1.0
}

/// One drawn thing, with its box.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Element {
    #[serde(default)]
    pub x: f32,
    #[serde(default)]
    pub y: f32,
    #[serde(default)]
    pub w: f32,
    #[serde(default)]
    pub h: f32,
    /// Drawn only while it holds: `{source.field}`, `!{source.field}`, `{cpu.usage} > 80`,
    /// joined with `&` and `|`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible: Option<String>,
    #[serde(default = "full")]
    pub opacity: f32,
    /// Degrees clockwise about `pivot`; a number or a binding.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "text_or_number"
    )]
    pub rotate: Option<String>,
    /// Point the element turns about, in widget units. Its centre when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pivot: Option<[f32; 2]>,
    /// Moves the element right and down by numbers or sums such as `{disk.usage} * 1.2`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shift: Option<[String; 2]>,
    #[serde(flatten)]
    pub kind: Kind,
}

fn text_or_flag<'de, D: serde::Deserializer<'de>>(from: D) -> Result<String, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Written {
        Flag(bool),
        Text(String),
    }
    Ok(match Written::deserialize(from)? {
        Written::Flag(flag) => if flag { "1 = 1" } else { "" }.to_string(),
        Written::Text(text) => text,
    })
}

fn shadow_size() -> f32 {
    12.0
}

fn symbol_width() -> f32 {
    1.6
}

fn segment() -> f32 {
    4.0
}

fn history() -> u32 {
    crate::value::HISTORY as u32
}

fn yes() -> bool {
    true
}

fn text_or_number<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Option<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Written {
        Text(String),
        Number(f64),
    }
    Ok(
        Option::<Written>::deserialize(from)?.map(|written| match written {
            Written::Text(text) => text,
            Written::Number(number) => number.to_string(),
        }),
    )
}

fn full() -> f32 {
    1.0
}

/// A solid colour or a linear gradient. Colours are `#RRGGBB`, `#RRGGBBAA` or a binding.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Paint {
    Solid(String),
    /// The wallpaper behind, blurred as through frosted glass.
    Glass {
        /// How far it is blurred, in design units.
        glass: f32,
        /// A colour laid over it, by its opacity.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tint: Option<String>,
        /// 1 keeps the colours, more makes them stronger.
        #[serde(default = "glass_saturation")]
        saturation: f32,
        /// The colour of the letters on it: the glass is kept dark or bright enough for them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        letters: Option<String>,
    },
    /// Fine specks, to lie over smooth colours: 0 to 1.
    Grain {
        grain: f32,
    },
    Gradient {
        from: String,
        to: String,
        /// Degrees: 0 runs left to right, 90 top to bottom.
        #[serde(default)]
        angle: f32,
        /// From the middle outwards instead.
        #[serde(default)]
        radial: bool,
        /// Where the middle of a radial one is, as shares of the box; numbers or bindings.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        center: Option<[String; 2]>,
        /// How far a radial one reaches: 1 to the edges of the box.
        #[serde(default = "one_f32")]
        reach: f32,
    },
    /// More than two colours, each at a share (0 to 1) of the way.
    Stops {
        stops: Vec<(f32, String)>,
        #[serde(default)]
        angle: f32,
        #[serde(default)]
        radial: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        center: Option<[String; 2]>,
        #[serde(default = "one_f32")]
        reach: f32,
    },
}

fn glass_saturation() -> f32 {
    1.25
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VerticalAlign {
    Top,
    #[default]
    Middle,
    Bottom,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Weight {
    Thin,
    Light,
    #[default]
    Regular,
    Medium,
    Semibold,
    Bold,
    Black,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Fit {
    #[default]
    Cover,
    Contain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Icon {
    Play,
    Pause,
    /// Play or pause, following what the media player does.
    Toggle,
    Next,
    Previous,
    Left,
    Right,
    /// Nothing drawn: a place to click on a picture of a button.
    None,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpectrumStyle {
    #[default]
    Bars,
    /// Bars cut into lamps `segment` high.
    Blocks,
    /// One flowing line, filled below.
    Wave,
    /// Rays around a circle of `inner` radius.
    Radial,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GraphStyle {
    #[default]
    Line,
    Bars,
}

/// How a calendar marks today.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mark {
    #[default]
    Circle,
    Square,
    Ring,
    Underline,
}

/// What a button does. Widgets cannot run programs or open addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    #[serde(rename = "media.previous")]
    MediaPrevious,
    #[serde(rename = "media.toggle")]
    MediaToggle,
    #[serde(rename = "media.next")]
    MediaNext,
    #[serde(rename = "calendar.previous")]
    CalendarPrevious,
    #[serde(rename = "calendar.next")]
    CalendarNext,
    #[serde(rename = "calendar.today")]
    CalendarToday,
}

impl Action {
    #[must_use]
    pub const fn is_media(self) -> bool {
        matches!(
            self,
            Self::MediaPrevious | Self::MediaToggle | Self::MediaNext
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Kind {
    Rect {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fill: Option<Paint>,
        #[serde(default)]
        radius: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stroke: Option<Paint>,
        #[serde(default = "one_f32")]
        stroke_width: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dash: Option<[f32; 2]>,
        /// A soft shadow of this colour around and below the box.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shadow: Option<Paint>,
        /// How far the shadow reaches.
        #[serde(default = "shadow_size")]
        shadow_size: f32,
    },
    /// A shape in SVG path data, drawn from the box's corner.
    Path {
        d: String,
        /// Size of the drawing the data is in; scaled to the box when given.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        view: Option<[f32; 2]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fill: Option<Paint>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stroke: Option<Paint>,
        #[serde(default = "one_f32")]
        stroke_width: f32,
        /// A soft shadow of this colour, or light when it is bright.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shadow: Option<Paint>,
        #[serde(default = "shadow_size")]
        shadow_size: f32,
        /// How far below the shape the shadow falls.
        #[serde(default)]
        shadow_drop: f32,
    },
    /// A picture by name: the weather's, or one of a small set of signs.
    Symbol {
        name: String,
        #[serde(default = "white")]
        color: Paint,
        /// Width of the lines, in units of a 24 wide drawing.
        #[serde(default = "symbol_width")]
        width: f32,
        #[serde(default)]
        filled: bool,
    },
    /// Marks around a dial, from its rim inwards.
    Ticks {
        count: u32,
        length: f32,
        #[serde(default = "one_f32")]
        width: f32,
        #[serde(default = "white")]
        color: Paint,
        #[serde(default)]
        start: f32,
        #[serde(default = "full_circle")]
        sweep: f32,
        /// Leaves out every so many-th mark, where longer ones go.
        #[serde(default)]
        skip: u32,
        /// How many are lit, as a gauge; all when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<String>,
        #[serde(default = "hundred_f32")]
        max: f32,
        /// The marks past `value`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        track: Option<Paint>,
    },
    /// The circle inscribed in the box.
    Circle {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fill: Option<Paint>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stroke: Option<Paint>,
        #[serde(default = "one_f32")]
        stroke_width: f32,
        /// Length of the dashes and of the gaps between them; a zero length gives dots.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dash: Option<[f32; 2]>,
    },
    /// From the top left of the box to the point `w`, `h` further on.
    Line {
        color: Paint,
        #[serde(default = "one_f32")]
        width: f32,
        /// Rounded ends.
        #[serde(default)]
        round: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dash: Option<[f32; 2]>,
    },
    Text {
        text: String,
        #[serde(default = "text_size")]
        size: f32,
        #[serde(default)]
        weight: Weight,
        /// A font family installed on the system; Segoe UI when empty.
        #[serde(default)]
        font: String,
        #[serde(default = "white")]
        color: Paint,
        #[serde(default)]
        align: Align,
        #[serde(default)]
        valign: VerticalAlign,
        /// Extra space between letters.
        #[serde(default)]
        spacing: f32,
        #[serde(default)]
        uppercase: bool,
        /// Break long text into lines; else it ends in an ellipsis.
        #[serde(default)]
        wrap: bool,
        /// Drawn once behind the letters, a little lower, to stand off bright wallpapers.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shadow: Option<Paint>,
        #[serde(default)]
        italic: bool,
        /// Shrinks the letters until the text fits the box's width.
        #[serde(default)]
        fit: bool,
        /// Distance between the lines of wrapped text, as a share of `size`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line_height: Option<f32>,
        /// Draws only the letters' edges, this wide.
        #[serde(default)]
        outline: f32,
        /// Writes accented Latin letters without their marks, for fonts that lack them.
        #[serde(default)]
        plain: bool,
        /// Light of this colour around the letters.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        glow: Option<Paint>,
        /// How far the light reaches.
        #[serde(default = "shadow_size")]
        glow_size: f32,
    },
    /// Text drawn as a dot matrix, 5x7 dots a character, fitted into the box.
    Matrix {
        text: String,
        #[serde(default = "white")]
        color: Paint,
        /// Dots that are off, drawn when given.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        off: Option<Paint>,
        #[serde(default)]
        align: Align,
    },
    /// An image from the widget's folder, or `{media.cover}`.
    Image {
        source: String,
        #[serde(default)]
        radius: f32,
        #[serde(default)]
        fit: Fit,
        /// Draws the picture in two colours, dark and light.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duotone: Option<[String; 2]>,
    },
    /// An arc gauge.
    Ring {
        value: String,
        #[serde(default = "hundred_f32")]
        max: f32,
        #[serde(default = "ring_thickness")]
        thickness: f32,
        #[serde(default = "white")]
        color: Paint,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        track: Option<Paint>,
        /// Degrees clockwise from twelve o'clock.
        #[serde(default)]
        start: f32,
        #[serde(default = "full_circle")]
        sweep: f32,
        /// Cuts the gauge into pieces.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dash: Option<[f32; 2]>,
        /// Ends cut straight, not round.
        #[serde(default)]
        flat: bool,
    },
    Bar {
        value: String,
        #[serde(default = "hundred_f32")]
        max: f32,
        #[serde(default = "white")]
        color: Paint,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        track: Option<Paint>,
        #[serde(default)]
        radius: f32,
        #[serde(default)]
        vertical: bool,
    },
    /// The recent history of a number, newest on the right.
    Graph {
        /// A source field, such as `cpu.usage`.
        source: String,
        /// The value at the top; the largest of the history when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<f32>,
        /// Without `max`, the top is never below this, so that noise does not fill the graph.
        #[serde(default)]
        floor: f32,
        #[serde(default = "white")]
        color: Paint,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fill: Option<Paint>,
        #[serde(default = "line_width")]
        width: f32,
        #[serde(default)]
        style: GraphStyle,
        /// How many of the latest readings are shown.
        #[serde(default = "history")]
        points: u32,
    },
    /// Bars that move with what the system plays.
    Spectrum {
        #[serde(default = "bars")]
        bars: u32,
        #[serde(default = "gap")]
        gap: f32,
        #[serde(default = "white")]
        color: Paint,
        #[serde(default)]
        radius: f32,
        /// Grow from the middle both ways.
        #[serde(default)]
        mirror: bool,
        #[serde(default)]
        style: SpectrumStyle,
        /// Height of a lamp of `blocks`, and the width of the line of `wave`.
        #[serde(default = "segment")]
        segment: f32,
        /// Lamps that are off, below a `wave`'s line.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        off: Option<Paint>,
        #[serde(default)]
        inner: f32,
    },
    /// The days of a month.
    Calendar {
        #[serde(default = "white")]
        color: Paint,
        /// Weekday names and weekend days.
        #[serde(default = "muted")]
        muted: Paint,
        /// Behind today.
        #[serde(default = "white")]
        accent: Paint,
        /// Today's number.
        #[serde(default = "black")]
        accent_text: Paint,
        #[serde(default = "calendar_size")]
        size: f32,
        /// `true`, or a condition such as `{settings.sunday}`.
        #[serde(default, deserialize_with = "text_or_flag")]
        sunday_first: String,
        #[serde(default)]
        font: String,
        #[serde(default)]
        weight: Weight,
        #[serde(default)]
        mark: Mark,
        /// The row of weekday names.
        #[serde(default = "yes")]
        heads: bool,
        /// Days of the months before and after, drawn when given.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        others: Option<Paint>,
    },
    Button {
        action: Action,
        icon: Icon,
        #[serde(default = "white")]
        color: Paint,
    },
}

fn one_f32() -> f32 {
    1.0
}
fn hundred_f32() -> f32 {
    100.0
}
fn text_size() -> f32 {
    16.0
}
fn ring_thickness() -> f32 {
    6.0
}
fn full_circle() -> f32 {
    360.0
}
fn line_width() -> f32 {
    2.0
}
fn bars() -> u32 {
    32
}
fn gap() -> f32 {
    3.0
}
fn calendar_size() -> f32 {
    13.0
}
fn white() -> Paint {
    Paint::Solid("#ffffff".into())
}
fn muted() -> Paint {
    Paint::Solid("#ffffff73".into())
}
fn black() -> Paint {
    Paint::Solid("#101216".into())
}

/// Writes out elements with `"repeat": { "count", "dx", "dy", "turn", "from" }`: copies moved and
/// turned by a step each, with `{i}` in their texts standing for the copy's number.
fn repeated(elements: Vec<serde_json::Value>) -> Result<Vec<serde_json::Value>, String> {
    use serde_json::Value as Json;
    fn number_in(value: &mut Json, i: i64) {
        match value {
            Json::String(text) if text.contains("{i}") => {
                *text = text.replace("{i}", &i.to_string());
            }
            Json::Array(items) => items.iter_mut().for_each(|item| number_in(item, i)),
            Json::Object(fields) => fields.values_mut().for_each(|item| number_in(item, i)),
            _ => {}
        }
    }
    let mut out = Vec::with_capacity(elements.len());
    for mut element in elements {
        let Some(repeat) = element.as_object_mut().and_then(|e| e.remove("repeat")) else {
            out.push(element);
            continue;
        };
        let read = |key: &str, or: f64| repeat.get(key).and_then(Json::as_f64).unwrap_or(or);
        let count = read("count", 1.0) as usize;
        if count > MAX_ELEMENTS {
            return Err(format!("more than {MAX_ELEMENTS} elements"));
        }
        for k in 0..count {
            let mut copy = element.clone();
            let fields = copy.as_object_mut().ok_or("an element is not an object")?;
            for (key, step) in [("x", "dx"), ("y", "dy")] {
                let at = fields.get(key).and_then(Json::as_f64).unwrap_or(0.0);
                fields.insert(key.into(), (at + read(step, 0.0) * k as f64).into());
            }
            let turn = read("turn", 0.0);
            if turn != 0.0 {
                let at = fields.get("rotate").and_then(Json::as_f64).unwrap_or(0.0);
                fields.insert("rotate".into(), (at + turn * k as f64).into());
            }
            number_in(&mut copy, read("from", 0.0) as i64 + k as i64);
            out.push(copy);
        }
        if out.len() > MAX_ELEMENTS {
            return Err(format!("more than {MAX_ELEMENTS} elements"));
        }
    }
    Ok(out)
}

impl Widget {
    /// Reads and checks a `widget.json`.
    ///
    /// # Errors
    /// What is wrong with it, for the person who wrote it.
    pub fn parse(json: &str) -> Result<Self, String> {
        let mut written: serde_json::Value =
            serde_json::from_str(json).map_err(|e| e.to_string())?;
        if let Some(elements) = written.get_mut("elements").and_then(|e| e.as_array_mut()) {
            *elements = repeated(std::mem::take(elements))?;
        }
        let widget: Self = serde_json::from_value(written).map_err(|e| e.to_string())?;
        if widget.name.trim().is_empty() {
            return Err("the widget has no name".into());
        }
        let fits = |v: f32| v.is_finite() && (1.0..=MAX_SIZE).contains(&v);
        if !widget.size.iter().all(|&v| fits(v)) {
            return Err(format!("size must be between 1 and {MAX_SIZE}"));
        }
        if widget.elements.len() > MAX_ELEMENTS {
            return Err(format!("more than {MAX_ELEMENTS} elements"));
        }
        let mut keys = std::collections::HashSet::new();
        if let Some(twice) = widget
            .settings
            .iter()
            .find(|s| !keys.insert(s.key.as_str()))
        {
            return Err(format!("the setting `{}` is there twice", twice.key));
        }
        let numbers = widget.elements.iter().flat_map(|e| [e.x, e.y, e.w, e.h]);
        if numbers
            .into_iter()
            .any(|v| !v.is_finite() || v.abs() > MAX_SIZE * 2.0)
        {
            return Err("an element is far outside the widget".into());
        }
        Ok(widget)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_widget_is_read_with_defaults_filled_in() {
        let widget = Widget::parse(
            r##"{"name":"Clock","size":[200,100],
            "settings":[{"key":"accent","type":"color","default":"#ff0000"}],
            "elements":[{"type":"text","w":200,"h":100,"text":"{time:HH:mm}"},
                        {"type":"ring","w":10,"h":10,"value":"{cpu.usage}"}]}"##,
        )
        .unwrap();
        assert_eq!(widget.settings[0].key, "accent");
        assert!(matches!(&widget.elements[0].kind, Kind::Text { size, .. } if *size == 16.0));
        assert!(
            matches!(&widget.elements[1].kind, Kind::Ring { max, sweep, .. } if *max == 100.0 && *sweep == 360.0)
        );
        assert_eq!(widget.elements[0].opacity, 1.0);
    }

    #[test]
    fn a_broken_widget_says_why() {
        for (json, word) in [
            (r#"{"size":[10,10]}"#, "name"),
            (r#"{"name":"x","size":[0,10]}"#, "size"),
            (
                r#"{"name":"x","size":[10,10],"elements":[{"type":"movie"}]}"#,
                "movie",
            ),
            (
                r#"{"name":"x","size":[10,10],"elements":[{"type":"button","action":"run","icon":"play"}]}"#,
                "run",
            ),
        ] {
            let error = Widget::parse(json).unwrap_err();
            assert!(error.contains(word), "{json}: {error}");
        }
    }

    #[test]
    fn a_repeated_element_is_written_out() {
        let widget = Widget::parse(
            r##"{"name":"x","size":[100,10],"elements":[
            {"type":"text","x":5,"w":10,"h":10,"text":"{time+{i}d:d}","repeat":{"count":3,"dx":20,"from":-1}},
            {"type":"rect","w":1,"h":1,"repeat":{"count":2,"turn":90}}]}"##,
        )
        .unwrap();
        assert_eq!(widget.elements.len(), 5);
        assert_eq!(widget.elements[2].x, 45.0);
        assert!(
            matches!(&widget.elements[0].kind, Kind::Text { text, .. } if text == "{time+-1d:d}")
        );
        assert_eq!(widget.elements[4].rotate.as_deref(), Some("90"));
    }
}
