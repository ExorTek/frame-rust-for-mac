//! `{source.field:format}` bindings in the texts, colours and values of a widget.

use std::collections::BTreeSet;

use crate::format::{Element, Icon, Kind, Paint, Widget};
use crate::value::{Value, Values};

/// The parts of a template: plain text, or a path with its format.
fn parts(template: &str) -> Vec<Result<&str, (&str, &str)>> {
    let mut parts = Vec::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}').map(|at| open + at) else {
            break;
        };
        if open > 0 {
            parts.push(Ok(&rest[..open]));
        }
        let inner = &rest[open + 1..close];
        parts.push(Err(inner.split_once(':').unwrap_or((inner, ""))));
        rest = &rest[close + 1..];
    }
    if !rest.is_empty() {
        parts.push(Ok(rest));
    }
    parts
}

/// Writes a number the way `format` asks: `0`, `0.0`, `00`, `bytes`, `rate` or `duration`.
fn number(value: f64, format: &str) -> String {
    let value = if value.is_finite() { value } else { 0.0 };
    match format {
        "bytes" | "rate" => {
            let mut amount = value.max(0.0);
            let mut unit = 0;
            // What would be written as 1000 moves to the next unit.
            while amount >= 999.5 && unit < 4 {
                amount /= 1024.0;
                unit += 1;
            }
            // One decimal where it says something: small figures, and gigabytes under 100.
            let digits = usize::from(unit > 0 && (amount < 10.0 || (unit >= 3 && amount < 100.0)));
            let suffix = ["B", "KB", "MB", "GB", "TB"][unit];
            let per_second = if format == "rate" { "/s" } else { "" };
            format!("{amount:.digits$} {suffix}{per_second}")
        }
        "duration" => {
            let seconds = value.max(0.0) as u64;
            let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
            if h >= 24 {
                format!("{}d {}h", h / 24, h % 24)
            } else if h > 0 {
                format!("{h}:{m:02}:{s:02}")
            } else {
                format!("{m}:{s:02}")
            }
        }
        // As `duration`, by the minute: `3h 42m`, `3d 4h`.
        "uptime" => {
            let minutes = (value.max(0.0) / 60.0) as u64;
            match minutes / 60 {
                0 => format!("{minutes}m"),
                h if h < 24 => format!("{h}h {}m", minutes % 60),
                h => format!("{}d {}h", h / 24, h % 24),
            }
        }
        // A bar of so many characters, for widgets made of text.
        _ if format.starts_with("bar") => {
            let length = format[3..].parse().unwrap_or(10usize).min(60);
            let full = (value.clamp(0.0, 100.0) / 100.0 * length as f64).round() as usize;
            format!(
                "{}{}",
                "\u{2588}".repeat(full),
                "\u{2591}".repeat(length - full)
            )
        }
        // Never rounded up: 99.9 % of a year is not the whole of it.
        "floor" => format!("{}", value.floor() as i64),
        _ => {
            let (whole, decimals) = format.split_once('.').unwrap_or((format, ""));
            let width = whole.len().min(12);
            let precision = decimals.len().min(6);
            if precision > 0 {
                let total = width + precision + 1;
                format!("{value:0total$.precision$}")
            } else {
                format!("{:0width$}", value.round() as i64)
            }
        }
    }
}

fn written(path: &str, format: &str, values: &Values) -> String {
    if let Some(clock) = values.clock_of(path) {
        let pattern = if format.is_empty() { "HH:mm" } else { format };
        return clock.format(pattern, &values.names);
    }
    match values.get(path) {
        Some(Value::Number(n)) => number(n, format),
        Some(Value::Text(text)) => match format {
            "upper" => text.to_uppercase(),
            "lower" => text.to_lowercase(),
            _ => text,
        },
        Some(Value::Bool(flag)) => flag.to_string(),
        // Nothing yet, or no such thing: a dash reads better than the binding.
        None => "–".to_string(),
    }
}

/// `template` with every binding replaced.
#[must_use]
pub fn text(template: &str, values: &Values) -> String {
    parts(template)
        .into_iter()
        .map(|part| match part {
            Ok(plain) => plain.to_string(),
            Err((path, format)) => written(path, format, values),
        })
        .collect()
}

/// `template` in capitals. What the widget's author wrote is English and is cased as such; what
/// comes from the values is cased by `local`, which knows the user's language.
#[must_use]
pub fn capitals(template: &str, values: &Values, local: impl Fn(&str) -> String) -> String {
    parts(template)
        .into_iter()
        .map(|part| match part {
            Ok(plain) => plain.to_uppercase(),
            // Our words, days and months are in the app's language, which need not be Windows'.
            Err((path, format)) if in_our_language(path) => {
                let word = written(path, format, values);
                if values.language.starts_with("tr") {
                    word.replace('i', "İ").to_uppercase()
                } else {
                    word.to_uppercase()
                }
            }
            // A song's name is more often English than not; its own letters tell otherwise.
            Err((path, format)) if path.starts_with("media.") => {
                let name = written(path, format, values);
                if name.contains(['ğ', 'ş', 'ı', 'İ', 'ç', 'ö', 'ü']) {
                    local(&name)
                } else {
                    name.to_uppercase()
                }
            }
            Err((path, format)) => local(&written(path, format, values)),
        })
        .collect()
}

fn in_our_language(path: &str) -> bool {
    path.ends_with(".condition")
        || ["word.", "time", "week", "calendar."]
            .iter()
            .any(|start| path.starts_with(start))
}

/// A number written out or bound, or a sum of them such as `{audio.level} * 90 - 45`; 0 when
/// there is none.
#[must_use]
pub fn value(template: &str, values: &Values) -> f64 {
    let template = template.trim();
    if let [Err((path, _))] = parts(template).as_slice() {
        return number_of(values.get(path));
    }
    let written: String = parts(template)
        .into_iter()
        .map(|part| match part {
            Ok(plain) => plain.to_string(),
            // In brackets, so that a negative reading stays one number.
            Err((path, _)) => format!("({:.6})", number_of(values.get(path))),
        })
        .collect();
    let sum = sum(
        &mut written.chars().filter(|c| !c.is_whitespace()).peekable(),
        0,
    );
    sum.filter(|n| n.is_finite()).unwrap_or(0.0)
}

fn number_of(value: Option<Value>) -> f64 {
    match value {
        Some(Value::Number(n)) if n.is_finite() => n,
        Some(Value::Bool(flag)) => f64::from(u8::from(flag)),
        Some(Value::Text(text)) => text.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

/// Reads `+ - * /` and brackets with the usual order.
fn sum<I: Iterator<Item = char>>(from: &mut std::iter::Peekable<I>, depth: u32) -> Option<f64> {
    fn factor<I: Iterator<Item = char>>(
        from: &mut std::iter::Peekable<I>,
        depth: u32,
    ) -> Option<f64> {
        match from.peek()? {
            '-' => {
                from.next();
                Some(-factor(from, depth)?)
            }
            '(' => {
                from.next();
                let inside = (depth < 16).then(|| sum(from, depth + 1))??;
                (from.next() == Some(')')).then_some(inside)
            }
            _ => {
                let mut digits = String::new();
                while let Some(c) = from.next_if(|c| c.is_ascii_digit() || *c == '.') {
                    digits.push(c);
                }
                digits.parse().ok()
            }
        }
    }
    fn product<I: Iterator<Item = char>>(
        from: &mut std::iter::Peekable<I>,
        depth: u32,
    ) -> Option<f64> {
        let mut left = factor(from, depth)?;
        while let Some(sign) = from.next_if(|c| matches!(c, '*' | '/' | '%')) {
            let right = factor(from, depth)?;
            left = match sign {
                '*' => left * right,
                '%' => left.rem_euclid(right),
                _ => left / right,
            };
        }
        Some(left)
    }
    let mut left = product(from, depth)?;
    while let Some(sign) = from.next_if(|c| matches!(c, '+' | '-')) {
        let right = product(from, depth)?;
        left = if sign == '+' {
            left + right
        } else {
            left - right
        };
    }
    Some(left)
}

/// Whether a condition holds: a binding, one after `!`, or a comparison (`= != > < >= <=`) with a
/// number, a word or another binding, joined with `&` (first) and `|`.
#[must_use]
pub fn holds(condition: &str, values: &Values) -> bool {
    condition
        .split('|')
        .any(|all| all.split('&').all(|one| holds_one(one.trim(), values)))
}

fn holds_one(condition: &str, values: &Values) -> bool {
    // Longer signs first, as `>=` begins like `>`.
    for sign in ["!=", ">=", "<=", "=", ">", "<"] {
        let Some((left, right)) = condition.split_once(sign) else {
            continue;
        };
        let (left, right) = (left.trim(), right.trim());
        let (a, b) = (text(left, values), text(right, values));
        let both = a.trim().parse::<f64>().is_ok() && b.trim().parse::<f64>().is_ok();
        if !both {
            return match sign {
                "=" => a == b,
                "!=" => a != b,
                _ => false,
            };
        }
        let (a, b) = (value(left, values), value(right, values));
        return match sign {
            "=" => (a - b).abs() < 1e-6,
            "!=" => (a - b).abs() >= 1e-6,
            ">=" => a >= b,
            "<=" => a <= b,
            ">" => a > b,
            _ => a < b,
        };
    }
    if let Some(rest) = condition.strip_prefix('!') {
        return !holds_one(rest.trim(), values);
    }
    match parts(condition).as_slice() {
        [Err((path, _))] => match values.get(path) {
            Some(Value::Bool(flag)) => flag,
            Some(Value::Number(n)) => n != 0.0,
            Some(Value::Text(text)) => !text.is_empty(),
            None => false,
        },
        _ => false,
    }
}

/// A colour as red, green, blue and opacity from 0 to 1, from `#RRGGBB`, `#RRGGBBAA` or a binding.
#[must_use]
pub fn color(template: &str, values: &Values) -> [f32; 4] {
    // A binding can stand for the whole colour or be followed by an opacity: `{settings.accent}80`.
    let written = text(template, values);
    let digits = written.trim().trim_start_matches('#');
    let byte = |at: usize| {
        digits
            .get(at..at + 2)
            .and_then(|pair| u8::from_str_radix(pair, 16).ok())
            .map(|v| f32::from(v) / 255.0)
    };
    match (byte(0), byte(2), byte(4)) {
        (Some(r), Some(g), Some(b)) => {
            // `#RRGGBBAA` with a second opacity multiplies the two.
            let first = byte(6).unwrap_or(1.0);
            let second = byte(8).unwrap_or(1.0);
            [r, g, b, first * second]
        }
        _ => [1.0, 1.0, 1.0, 1.0],
    }
}

/// Every string of an element that may hold a binding, but for its condition.
#[must_use]
pub fn templates(element: &Element) -> Vec<&str> {
    let (mut found, paints) = parts_of(element);
    for paint in paints {
        match paint {
            Paint::Solid(color) => found.push(color),
            Paint::Glass { tint, letters, .. } => {
                found.extend(tint.as_deref());
                found.extend(letters.as_deref());
            }
            Paint::Grain { .. } => {}
            Paint::Gradient {
                from, to, center, ..
            } => {
                found.extend([from.as_str(), to.as_str()]);
                found.extend(center.iter().flatten().map(String::as_str));
            }
            Paint::Stops { stops, center, .. } => {
                found.extend(stops.iter().map(|(_, c)| c.as_str()));
                found.extend(center.iter().flatten().map(String::as_str));
            }
        }
    }
    found
}

/// Whether the wallpaper shows through some of the element.
#[must_use]
pub fn has_glass(element: &Element) -> bool {
    let paints = parts_of(element).1;
    paints.iter().any(|p| matches!(p, Paint::Glass { .. }))
}

/// The strings of an element and its paints.
fn parts_of(element: &Element) -> (Vec<&str>, Vec<&Paint>) {
    let mut found: Vec<&str> = element.rotate.iter().map(String::as_str).collect();
    found.extend(element.shift.iter().flatten().map(String::as_str));
    let mut paints: Vec<&Paint> = Vec::new();
    match &element.kind {
        Kind::Rect {
            fill,
            stroke,
            shadow,
            ..
        }
        | Kind::Path {
            fill,
            stroke,
            shadow,
            ..
        } => paints.extend(fill.iter().chain(stroke).chain(shadow)),
        Kind::Circle { fill, stroke, .. } => paints.extend(fill.iter().chain(stroke)),
        Kind::Symbol { name, color, .. } => {
            found.push(name);
            paints.push(color);
        }
        Kind::Ticks {
            color,
            track,
            value,
            ..
        } => {
            found.extend(value.as_deref());
            paints.push(color);
            paints.extend(track);
        }
        Kind::Line { color, .. } | Kind::Button { color, .. } => paints.push(color),
        Kind::Text {
            text,
            color,
            font,
            shadow,
            glow,
            ..
        } => {
            found.push(text);
            found.push(font);
            paints.push(color);
            paints.extend(shadow.iter().chain(glow));
        }
        Kind::Matrix {
            text, color, off, ..
        } => {
            found.push(text);
            paints.push(color);
            paints.extend(off);
        }
        Kind::Image {
            source, duotone, ..
        } => {
            found.push(source);
            found.extend(duotone.iter().flatten().map(String::as_str));
        }
        Kind::Ring {
            value,
            color,
            track,
            ..
        }
        | Kind::Bar {
            value,
            color,
            track,
            ..
        } => {
            found.push(value);
            paints.push(color);
            paints.extend(track);
        }
        Kind::Graph { color, fill, .. } => {
            paints.push(color);
            paints.extend(fill);
        }
        Kind::Spectrum { color, off, .. } => {
            paints.push(color);
            paints.extend(off);
        }
        Kind::Calendar {
            color,
            muted,
            accent,
            accent_text,
            others,
            sunday_first,
            font,
            ..
        } => {
            found.extend([sunday_first.as_str(), font.as_str()]);
            paints.extend([color, muted, accent, accent_text]);
            paints.extend(others);
        }
    }
    (found, paints)
}

/// The paths `widget` reads, such as `cpu.usage`, so that only those are collected.
#[must_use]
pub fn paths(widget: &Widget) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut scan = |template: &str| {
        for part in parts(template) {
            if let Err((path, _)) = part {
                found.insert(path.to_string());
            }
        }
    };
    for element in &widget.elements {
        templates(element)
            .into_iter()
            .chain(element.visible.as_deref())
            .for_each(&mut scan);
        // What an element reads without naming it.
        match &element.kind {
            Kind::Graph { source, .. } => scan(&format!("{{{source}}}")),
            Kind::Spectrum { .. } => scan("{audio.spectrum}"),
            Kind::Calendar { .. } => scan("{time.day}"),
            Kind::Button { action, icon, .. } => {
                // The buttons work only while the player is listened to.
                if action.is_media() {
                    scan("{media.present}");
                }
                if *icon == Icon::Toggle {
                    scan("{media.playing}");
                }
            }
            _ => {}
        }
    }
    found
}

/// The finest step of time a widget shows: a second, or else a minute.
#[must_use]
pub fn shows_seconds(widget: &Widget) -> bool {
    let templates = widget.elements.iter().flat_map(|element| {
        let text = match &element.kind {
            Kind::Text { text, .. } | Kind::Matrix { text, .. } => Some(text.as_str()),
            Kind::Ring { value, .. } | Kind::Bar { value, .. } => Some(value.as_str()),
            _ => None,
        };
        text.into_iter().chain(element.rotate.as_deref())
    });
    templates.flat_map(parts).any(|part| match part {
        Err(("time", pattern)) => pattern.contains("ss"),
        Err((path, _)) => matches!(path, "time.second" | "time.secondAngle"),
        Ok(_) => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::Clock;

    fn values() -> Values {
        let mut values = Values::default();
        values.clock = Clock {
            year: 2026,
            month: 12,
            day: 27,
            weekday: 6,
            hour: 9,
            minute: 5,
            second: 30,
        };
        values.number("cpu.usage", 7.4);
        values.number("network.down", 1_572_864.0);
        values.number("media.position", 75.0);
        values.text("media.title", "Song");
        values.flag("media.playing", false);
        values.text("settings.accent", "#ff8000");
        values
    }

    #[test]
    fn bindings_are_replaced_and_formatted() {
        let v = values();
        assert_eq!(text("{time} · {time:dddd}", &v), "09:05 · Sunday");
        assert_eq!(
            text("CPU {cpu.usage:0}%  {cpu.usage:00.0}", &v),
            "CPU 7%  07.4"
        );
        assert_eq!(text("{network.down:rate}", &v), "1.5 MB/s");
        assert_eq!(
            text("{media.position:duration} {media.title:upper}", &v),
            "1:15 SONG"
        );
        assert_eq!(text("{gpu.usage} {", &v), "– {");
    }

    #[test]
    fn values_conditions_and_colours() {
        let v = values();
        assert_eq!(value("{cpu.usage}", &v), 7.4);
        assert_eq!(value("42", &v), 42.0);
        assert!(!holds("{media.playing}", &v));
        assert!(holds("!{media.playing}", &v));
        assert!(holds("{media.title}", &v));
        assert_eq!(
            color("{settings.accent}", &v),
            [1.0, 128.0 / 255.0, 0.0, 1.0]
        );
        assert_eq!(color("{settings.accent}00", &v)[3], 0.0);
        assert_eq!(color("#000000", &v), [0.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn only_what_a_widget_reads_is_listed() {
        let widget = Widget::parse(
            r##"{"name":"x","size":[10,10],"elements":[
            {"type":"text","text":"{cpu.usage}%","color":"{settings.accent}"},
            {"type":"graph","source":"memory.usage"},
            {"type":"rect","visible":"!{media.playing}"}]}"##,
        )
        .unwrap();
        let paths: Vec<String> = paths(&widget).into_iter().collect();
        assert_eq!(
            paths,
            [
                "cpu.usage",
                "media.playing",
                "memory.usage",
                "settings.accent"
            ]
        );
        assert!(!shows_seconds(&widget));
    }

    #[test]
    fn sizes_durations_and_capitals() {
        assert_eq!(number(999.7 * 1024.0, "rate"), "1.0 MB/s");
        assert_eq!(number(11.7 * 1024.0 * 1024.0 * 1024.0, "bytes"), "11.7 GB");
        assert_eq!(number(540.0 * 1024.0 * 1024.0 * 1024.0, "bytes"), "540 GB");
        assert_eq!(number(12.0 * 1024.0, "bytes"), "12 KB");
        assert_eq!(number(75.0 * 3600.0, "duration"), "3d 3h");
        assert_eq!(number(99.9, "floor"), "99");
        assert_eq!(number(3.0 * 3600.0 + 125.0, "uptime"), "3h 2m");
        let mut values = Values::default();
        values.text("settings.city", "izmir");
        let local = |text: &str| text.replace('i', "İ").to_uppercase();
        assert_eq!(capitals("in {settings.city}", &values, local), "IN İZMİR");
        // English days on a Turkish Windows have no dotted capital.
        values.names.days[usize::from(values.clock.weekday)] = "Friday".into();
        values.language = "en".into();
        assert_eq!(capitals("{time:dddd}", &values, local), "FRIDAY");
        values.names.days[usize::from(values.clock.weekday)] = "Perşembe iki".into();
        values.language = "tr".into();
        assert_eq!(capitals("{time:dddd}", &values, local), "PERŞEMBE İKİ");
    }

    #[test]
    fn sums_and_conditions() {
        let mut values = Values::default();
        values.number("cpu.usage", 40.0);
        values.number("weather.low", -4.0);
        values.text("settings.style", "tall");
        values.flag("media.playing", true);
        assert_eq!(value("{cpu.usage} * 0.9 - 45", &values), -9.0);
        assert_eq!(value("10 - {weather.low} / 2", &values), 12.0);
        assert_eq!(value("(1 + 2) * -3", &values), -9.0);
        assert_eq!(value("1 +", &values), 0.0);
        let yes = |c: &str| holds(c, &values);
        assert!(yes("{cpu.usage} >= 40 & {settings.style} = tall"));
        assert!(!yes("{cpu.usage} > 40"));
        assert!(yes("{cpu.usage} > 90 | {media.playing}"));
        assert!(yes("{settings.style} != wide & !{media.present}"));
        assert_eq!(number(50.0, "bar4"), "\u{2588}\u{2588}\u{2591}\u{2591}");
    }
}
