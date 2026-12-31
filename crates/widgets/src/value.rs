//! What the sources give, and how it is written out.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

/// Points a graph keeps.
pub const HISTORY: usize = 90;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Number(f64),
    Text(String),
    Bool(bool),
}

/// A decoded picture, straight RGBA.
#[derive(Debug, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// The local date and time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Clock {
    pub year: u16,
    /// 1 to 12.
    pub month: u8,
    /// 1 to 31.
    pub day: u8,
    /// 0 is Monday.
    pub weekday: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

/// Month and day names of the user's language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Names {
    pub months: [String; 12],
    /// As they are written after the number of a day: "31 декабря", where the month is "декабрь".
    pub months_in_dates: [String; 12],
    pub short_months: [String; 12],
    /// Monday first.
    pub days: [String; 7],
    pub short_days: [String; 7],
    /// As a calendar's column heads are written.
    pub shortest_days: [String; 7],
    pub am: String,
    pub pm: String,
}

impl Default for Names {
    fn default() -> Self {
        let words = |list: &str| -> Vec<String> { list.split(' ').map(str::to_string).collect() };
        let twelve = |list| -> [String; 12] { words(list).try_into().unwrap_or_default() };
        let seven = |list| -> [String; 7] { words(list).try_into().unwrap_or_default() };
        let months = twelve(
            "January February March April May June July August September October November December",
        );
        Self {
            months_in_dates: months.clone(),
            months,
            short_months: twelve("Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec"),
            days: seven("Monday Tuesday Wednesday Thursday Friday Saturday Sunday"),
            short_days: seven("Mon Tue Wed Thu Fri Sat Sun"),
            shortest_days: seven("Mo Tu We Th Fr Sa Su"),
            am: "AM".into(),
            pm: "PM".into(),
        }
    }
}

/// Whether a date pattern shows the number of the day, `d` or `dd`, outside of quotes.
fn has_day_number(pattern: &str) -> bool {
    let plain: String = pattern.split('\'').step_by(2).collect::<Vec<_>>().join(" ");
    let mut run = 0;
    for c in plain.chars().chain(Some(' ')) {
        if c == 'd' {
            run += 1;
            continue;
        }
        if matches!(run, 1 | 2) {
            return true;
        }
        run = 0;
    }
    false
}

/// Days of the month `month` (1 to 12) of `year`.
#[must_use]
pub fn days_in_month(year: i32, month: u32) -> u32 {
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    match month {
        4 | 6 | 9 | 11 => 30,
        2 => 28 + u32::from(leap),
        _ => 31,
    }
}

/// Days from 1970-01-01 to a date of the Gregorian calendar.
fn day_number(year: i32, month: u32, day: u32) -> i64 {
    let year = i64::from(year) - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let of_era = year - era * 400;
    let from_march = i64::from((month + 9) % 12);
    let of_year = (153 * from_march + 2) / 5 + i64::from(day) - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

/// `2027-01-31` as a year, month and day that exist.
fn date(text: &str) -> Option<(i32, u32, u32)> {
    let mut parts = text.trim().splitn(3, '-').map(str::parse::<u32>);
    let (year, month, day) = (
        i32::try_from(parts.next()?.ok()?).ok()?,
        parts.next()?.ok()?,
        parts.next()?.ok()?,
    );
    ((1970..=9999).contains(&year)
        && (1..=12).contains(&month)
        && (1..=days_in_month(year, month)).contains(&day))
    .then_some((year, month, day))
}

/// The weekday of a date, 0 for Monday.
#[must_use]
pub fn weekday_of(year: i32, month: u32, day: u32) -> u32 {
    // Sakamoto's method, shifted so that Monday is first.
    const SHIFT: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let year = if month < 3 { year - 1 } else { year };
    let sunday_first = (year + year / 4 - year / 100
        + year / 400
        + SHIFT[(month.clamp(1, 12) - 1) as usize]
        + day as i32)
        .rem_euclid(7);
    (sunday_first as u32 + 6) % 7
}

/// The date `number` days from 1970-01-01.
fn date_of(number: i64) -> (i32, u32, u32) {
    let shifted = number + 719_468;
    let era = shifted.div_euclid(146_097);
    let of_era = shifted.rem_euclid(146_097);
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let from_march = (5 * of_year + 2) / 153;
    let day = (of_year - (153 * from_march + 2) / 5 + 1) as u32;
    let month = if from_march < 10 {
        from_march + 3
    } else {
        from_march - 9
    } as u32;
    (
        (year + era * 400) as i32 + i32::from(month <= 2),
        month,
        day,
    )
}

impl Clock {
    /// The same time `days` later, or earlier when negative.
    #[must_use]
    pub fn moved(&self, days: i32) -> Self {
        let number = day_number(
            i32::from(self.year),
            u32::from(self.month),
            u32::from(self.day),
        ) + i64::from(days.clamp(-4000, 4000));
        let (year, month, day) = date_of(number);
        Self {
            year: u16::try_from(year).unwrap_or(self.year),
            month: month as u8,
            day: day as u8,
            weekday: weekday_of(year, month, day) as u8,
            ..*self
        }
    }

    /// How far the moon is through its month: 0 new, 0.5 full. Good to about half a day.
    fn moon(&self) -> f64 {
        const MONTH: f64 = 29.530_588_853;
        // The new moon of 2000-01-06, 18:14.
        let since = day_number(
            i32::from(self.year),
            u32::from(self.month),
            u32::from(self.day),
        ) as f64
            + f64::from(self.hour) / 24.0
            - 10_962.76;
        (since / MONTH).rem_euclid(1.0)
    }

    /// Writes the time in `pattern`: `HH H hh h mm ss tt dddd ddd dd d MMMM MMM MM M yyyy yy`,
    /// other characters as they are and text in `'quotes'` untouched.
    #[must_use]
    pub fn format(&self, pattern: &str, names: &Names) -> String {
        let mut out = String::new();
        let mut rest = pattern;
        let in_date = has_day_number(pattern);
        let hour12 = (self.hour + 11) % 12 + 1;
        let month = usize::from(self.month.clamp(1, 12) - 1);
        let weekday = usize::from(self.weekday.min(6));
        while let Some(first) = rest.chars().next() {
            if first == '\'' {
                let end = rest[1..].find('\'').map_or(rest.len(), |at| at + 1);
                out.push_str(&rest[1..end]);
                rest = rest.get(end + 1..).unwrap_or("");
                continue;
            }
            let run = rest.chars().take_while(|&c| c == first).count();
            let (used, text) = match (first, run) {
                ('H', 2..) => (2, format!("{:02}", self.hour)),
                ('H', _) => (1, self.hour.to_string()),
                ('h', 2..) => (2, format!("{hour12:02}")),
                ('h', _) => (1, hour12.to_string()),
                ('m', 2..) => (2, format!("{:02}", self.minute)),
                ('s', 2..) => (2, format!("{:02}", self.second)),
                ('t', 2..) => (
                    2,
                    if self.hour < 12 { &names.am } else { &names.pm }.clone(),
                ),
                ('d', 4..) => (4, names.days[weekday].clone()),
                ('d', 3) => (3, names.short_days[weekday].clone()),
                ('d', 2) => (2, format!("{:02}", self.day)),
                ('d', _) => (1, self.day.to_string()),
                // Five for a month beside a day number that is a text of its own.
                ('M', 5..) => (5, names.months_in_dates[month].clone()),
                ('M', 4) if in_date => (4, names.months_in_dates[month].clone()),
                ('M', 4) => (4, names.months[month].clone()),
                ('M', 3) => (3, names.short_months[month].clone()),
                ('M', 2) => (2, format!("{:02}", self.month)),
                ('M', _) => (1, self.month.to_string()),
                ('y', 4..) => (4, self.year.to_string()),
                ('y', 2..) => (2, format!("{:02}", self.year % 100)),
                _ => (first.len_utf8(), first.to_string()),
            };
            out.push_str(&text);
            rest = &rest[used..];
        }
        out
    }

    /// Named numbers of the time, for gauges and clock hands.
    #[must_use]
    pub fn field(&self, name: &str) -> Option<f64> {
        let (h, m, s) = (
            f64::from(self.hour),
            f64::from(self.minute),
            f64::from(self.second),
        );
        Some(match name {
            "hour" => h,
            "minute" => m,
            "second" => s,
            "day" => f64::from(self.day),
            "weekday" => f64::from(self.weekday),
            // One digit each, for clocks with a tube or a wheel for every one.
            "h1" => f64::from(self.hour / 10),
            "h2" => f64::from(self.hour % 10),
            "m1" => f64::from(self.minute / 10),
            "m2" => f64::from(self.minute % 10),
            "s1" => f64::from(self.second / 10),
            "s2" => f64::from(self.second % 10),
            "d1" => f64::from(self.day / 10),
            "d2" => f64::from(self.day % 10),
            "o1" => f64::from(self.month / 10),
            "o2" => f64::from(self.month % 10),
            "moonPhase" => self.moon(),
            "moonLight" => (1.0 - (self.moon() * std::f64::consts::TAU).cos()) * 50.0,
            "month" => f64::from(self.month),
            "year" => f64::from(self.year),
            "hourAngle" => (h % 12.0) * 30.0 + m * 0.5,
            "minuteAngle" => m * 6.0 + s * 0.1,
            "secondAngle" => s * 6.0,
            // Share of the day, the week, the month and the year that has passed, in percent.
            "dayProgress" => (h * 3600.0 + m * 60.0 + s) / 864.0,
            "weekProgress" => (f64::from(self.weekday) * 24.0 + h) / 1.68,
            "monthProgress" => {
                let days = days_in_month(i32::from(self.year), u32::from(self.month));
                f64::from(self.day.saturating_sub(1)) / f64::from(days) * 100.0
            }
            "yearProgress" => {
                let year = i32::from(self.year);
                let before: u32 = (1..u32::from(self.month))
                    .map(|m| days_in_month(year, m))
                    .sum();
                let total: u32 = (1..=12).map(|m| days_in_month(year, m)).sum();
                f64::from(before + u32::from(self.day.saturating_sub(1))) / f64::from(total) * 100.0
            }
            _ => return None,
        })
    }
}

/// The latest reading of every source a widget asks for.
#[derive(Debug, Clone, Default)]
pub struct Values {
    pub clock: Clock,
    pub names: Names,
    fields: BTreeMap<String, Value>,
    history: BTreeMap<String, VecDeque<f32>>,
    /// Loudness of the bands of what plays, low to high, 0 to about 1.
    pub spectrum: Vec<f32>,
    /// Times of the cities a widget's settings name, by the setting's key.
    pub clocks: BTreeMap<String, Clock>,
    /// The app's language, for `word.*`.
    pub language: String,
    /// Cover of the song that plays.
    pub cover: Option<Arc<Picture>>,
    /// The wallpaper behind the widget, for its glass.
    pub backdrop: Option<crate::backdrop::Backdrop>,
}

impl Values {
    pub fn set(&mut self, key: &str, value: Value) {
        self.fields.insert(key.to_string(), value);
    }

    pub fn number(&mut self, key: &str, value: f64) {
        self.set(key, Value::Number(value));
    }

    pub fn text(&mut self, key: &str, value: impl Into<String>) {
        self.set(key, Value::Text(value.into()));
    }

    pub fn flag(&mut self, key: &str, value: bool) {
        self.set(key, Value::Bool(value));
    }

    /// Records a reading for the graphs of `key` too.
    pub fn sample(&mut self, key: &str, value: f64) {
        self.number(key, value);
        let history = self.history.entry(key.to_string()).or_default();
        history.push_back(value as f32);
        while history.len() > HISTORY {
            history.pop_front();
        }
    }

    #[must_use]
    pub fn get(&self, path: &str) -> Option<Value> {
        if let Some(value) = self.fields.get(path) {
            return Some(value.clone());
        }
        let (clock, field) = path.split_once('.')?;
        if clock == "word" {
            return crate::words::word(&self.language, field).map(|w| Value::Text(w.into()));
        }
        self.clock_of(clock)?.field(field).map(Value::Number)
    }

    /// The clock a path names: `time`, `time+2d` (two days on), `week+0` (this week's Monday),
    /// or a city setting's key.
    #[must_use]
    pub fn clock_of(&self, path: &str) -> Option<Clock> {
        if path == "time" {
            return Some(self.clock);
        }
        if let Some(days) = path.strip_prefix("time+").and_then(|d| d.strip_suffix('d')) {
            return days.parse().ok().map(|days| self.clock.moved(days));
        }
        if let Some(day) = path.strip_prefix("week+") {
            let day: i32 = day.parse().ok()?;
            return Some(self.clock.moved(day - i32::from(self.clock.weekday)));
        }
        self.clocks.get(path).copied()
    }

    /// The month a calendar shows, `offset` months from this one.
    pub fn show_month(&mut self, offset: i32) {
        let months = i32::from(self.clock.year) * 12 + i32::from(self.clock.month) - 1 + offset;
        let month = months.rem_euclid(12) as usize;
        self.text("calendar.month", self.names.months[month].clone());
        self.number("calendar.year", f64::from(months.div_euclid(12)));
        self.flag("calendar.current", offset == 0);
    }

    /// What is left until the start of `target` (`2027-01-31`; the next New Year when empty),
    /// as `countdown.*`.
    pub fn count_down(&mut self, target: &str) {
        let asked = if target.trim().is_empty() {
            Some((i32::from(self.clock.year) + 1, 1, 1))
        } else {
            date(target)
        };
        let Some((year, month, day)) = asked else {
            self.flag("countdown.ready", false);
            return;
        };
        let today = day_number(
            i32::from(self.clock.year),
            u32::from(self.clock.month),
            u32::from(self.clock.day),
        );
        let gone = i64::from(self.clock.hour) * 60 + i64::from(self.clock.minute);
        let left = ((day_number(year, month, day) - today) * 1440 - gone).max(0);
        self.flag("countdown.ready", true);
        self.flag("countdown.passed", left == 0);
        self.number("countdown.days", (left / 1440) as f64);
        self.number("countdown.hours", (left % 1440 / 60) as f64);
        self.number("countdown.minutes", (left % 60) as f64);
    }

    /// Drops the values whose path starts with `prefix`.
    pub fn forget(&mut self, prefix: &str) {
        self.fields.retain(|path, _| !path.starts_with(prefix));
    }

    #[must_use]
    pub fn history(&self, key: &str) -> Option<&VecDeque<f32>> {
        self.history.get(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVENING: Clock = Clock {
        year: 2026,
        month: 12,
        day: 27,
        weekday: 6,
        hour: 21,
        minute: 5,
        second: 9,
    };

    #[test]
    fn time_patterns() {
        let names = Names::default();
        for (pattern, text) in [
            ("HH:mm:ss", "21:05:09"),
            ("h:mm tt", "9:05 PM"),
            ("dddd, d MMMM yyyy", "Sunday, 27 December 2026"),
            ("ddd dd MMM yy", "Sun 27 Dec 26"),
            ("'at' HH'h'", "at 21h"),
            ("MM/d", "12/27"),
        ] {
            assert_eq!(EVENING.format(pattern, &names), text, "{pattern}");
        }
    }

    #[test]
    fn dates() {
        assert_eq!(weekday_of(2026, 12, 27), 6);
        assert_eq!(weekday_of(2024, 1, 1), 0);
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2100, 2), 28);
        assert_eq!(EVENING.field("hourAngle"), Some(272.5));
        let digits = ["h1", "h2", "m1", "m2"].map(|d| EVENING.field(d).unwrap() as u8);
        assert_eq!(digits, [EVENING.hour / 10, EVENING.hour % 10, 0, 5]);
    }

    #[test]
    fn history_is_bounded() {
        let mut values = Values::default();
        for i in 0..HISTORY + 10 {
            values.sample("cpu.usage", i as f64);
        }
        assert_eq!(values.history("cpu.usage").unwrap().len(), HISTORY);
        assert_eq!(
            values.get("cpu.usage"),
            Some(Value::Number((HISTORY + 9) as f64))
        );
    }

    #[test]
    fn a_countdown_and_a_shown_month() {
        let mut values = Values {
            clock: Clock {
                year: 2026,
                month: 12,
                day: 27,
                weekday: 6,
                hour: 18,
                minute: 30,
                second: 0,
            },
            ..Values::default()
        };
        values.count_down("2027-01-01");
        assert_eq!(values.get("countdown.days"), Some(Value::Number(4.0)));
        assert_eq!(values.get("countdown.hours"), Some(Value::Number(5.0)));
        assert_eq!(values.get("countdown.minutes"), Some(Value::Number(30.0)));
        values.count_down("2026-02-30");
        assert_eq!(values.get("countdown.ready"), Some(Value::Bool(false)));
        values.count_down("2020-01-01");
        assert_eq!(values.get("countdown.passed"), Some(Value::Bool(true)));
        values.show_month(1);
        assert_eq!(values.get("calendar.year"), Some(Value::Number(2027.0)));
        assert_eq!(
            values.get("calendar.month"),
            Some(Value::Text("January".into()))
        );
    }

    #[test]
    fn moved_days_weeks_and_the_moon() {
        let mut values = Values {
            clock: Clock {
                year: 2026,
                month: 12,
                day: 30,
                weekday: 2,
                hour: 9,
                ..Clock::default()
            },
            ..Values::default()
        };
        let written =
            |path: &str, v: &Values| v.clock_of(path).unwrap().format("d.M.yyyy ddd", &v.names);
        assert_eq!(written("time+3d", &values), "2.1.2027 Sat");
        assert_eq!(written("time+-30d", &values), "30.11.2026 Mon");
        assert_eq!(written("week+0", &values), "28.12.2026 Mon");
        assert_eq!(written("week+6", &values), "3.1.2027 Sun");
        values.clocks.insert(
            "zone1".into(),
            Clock {
                hour: 18,
                ..values.clock
            },
        );
        assert_eq!(values.get("zone1.hour"), Some(Value::Number(18.0)));
        assert!(values.clock_of("time+xd").is_none());
        // Full on 2026-12-24, new on 2027-01-07.
        let full = Clock {
            day: 24,
            hour: 1,
            ..values.clock
        }
        .moon();
        assert!((full - 0.5).abs() < 0.04, "{full}");
    }
}
