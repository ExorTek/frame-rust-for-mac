//! Weather from Open-Meteo for the city the user types. Free for non-commercial use, data under
//! CC BY 4.0: the app names the source next to the setting.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::Deserialize;

use super::http;
use crate::value::Values;

const REFRESH: Duration = Duration::from_secs(30 * 60);
const RETRY: Duration = Duration::from_secs(2 * 60);
/// Cities kept; one per weather widget is normal.
const MAX_CITIES: usize = 8;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reading {
    pub city: String,
    pub temperature: f64,
    pub feels: f64,
    pub humidity: f64,
    pub wind: f64,
    pub uv: f64,
    pub code: u32,
    pub is_day: bool,
    pub high: f64,
    pub low: f64,
    /// Rise and set today, in minutes from midnight there.
    pub sunrise: u32,
    pub sunset: u32,
    /// Weather code, high and low of today and the days after.
    pub days: Vec<(u32, f64, f64)>,
}

/// The word for a WMO weather code (a key of `words`), and the name of the sign that shows it.
#[must_use]
pub fn describe(code: u32, is_day: bool) -> (&'static str, &'static str) {
    match code {
        0 if is_day => ("clear", "sun"),
        0 => ("clear", "moon"),
        1 | 2 => ("partly", "partly"),
        3 => ("cloudy", "cloudy"),
        45 | 48 => ("fog", "fog"),
        51..=57 => ("drizzle", "rain"),
        61..=67 | 80..=82 => ("rain", "rain"),
        71..=77 | 85 | 86 => ("snow", "snow"),
        95..=99 => ("storm", "storm"),
        _ => ("cloudy", "cloudy"),
    }
}

/// Celsius or Fahrenheit, kilometres or miles an hour, as the widget's `units` setting asks.
pub fn write(reading: Option<&Reading>, imperial: bool, values: &mut Values) {
    let Some(r) = reading else {
        values.flag("weather.ready", false);
        return;
    };
    let degrees = |c: f64| if imperial { c * 9.0 / 5.0 + 32.0 } else { c };
    let speed = |kmh: f64| if imperial { kmh / 1.609_344 } else { kmh };
    let (condition, icon) = describe(r.code, r.is_day);
    values.flag("weather.ready", true);
    values.text("weather.city", r.city.clone());
    values.number("weather.temperature", degrees(r.temperature));
    values.number("weather.feels", degrees(r.feels));
    values.number("weather.high", degrees(r.high));
    values.number("weather.low", degrees(r.low));
    // In one unit whatever the user reads, for scales and colours.
    values.number("weather.celsius", r.temperature);
    values.number("weather.highCelsius", r.high);
    values.number("weather.lowCelsius", r.low);
    values.number("weather.humidity", r.humidity);
    values.number("weather.wind", speed(r.wind));
    values.number("weather.uv", r.uv);
    let word = |values: &Values, key: &str| {
        crate::words::word(&values.language, key)
            .unwrap_or_default()
            .to_string()
    };
    let condition = word(values, condition);
    values.text("weather.condition", condition);
    let clock = |minutes: u32| format!("{:02}:{:02}", minutes / 60, minutes % 60);
    values.text("weather.sunrise", clock(r.sunrise));
    values.text("weather.sunset", clock(r.sunset));
    // Where the sun is on its way, 0 at sunrise and 100 at sunset.
    let now = u32::from(values.clock.hour) * 60 + u32::from(values.clock.minute);
    let way = f64::from(r.sunset.saturating_sub(r.sunrise)).max(1.0);
    let gone = (f64::from(now) - f64::from(r.sunrise)) / way * 100.0;
    values.number("weather.sun", gone.clamp(0.0, 100.0));
    values.flag("weather.daylight", (r.sunrise..=r.sunset).contains(&now));
    for (i, (code, high, low)) in r.days.iter().enumerate() {
        let (condition, icon) = describe(*code, true);
        let condition = word(values, condition);
        values.text(&format!("weather.day{i}.condition"), condition);
        values.text(&format!("weather.day{i}.icon"), icon);
        values.number(&format!("weather.day{i}.high"), degrees(*high));
        values.number(&format!("weather.day{i}.low"), degrees(*low));
        values.number(&format!("weather.day{i}.highCelsius"), *high);
        values.number(&format!("weather.day{i}.lowCelsius"), *low);
    }
    values.text("weather.icon", icon);
    for name in [
        "sun", "moon", "partly", "cloudy", "fog", "rain", "snow", "storm",
    ] {
        values.flag(&format!("weather.is.{name}"), name == icon);
    }
}

#[derive(Default)]
struct City {
    reading: Option<Reading>,
    next: Option<Instant>,
    fetching: bool,
}

/// Readings per city, fetched on their own threads.
#[derive(Default, Clone)]
pub struct Weather {
    cities: Arc<Mutex<HashMap<String, City>>>,
}

impl Weather {
    /// The latest reading for `city`, asking for a new one when it is due.
    #[must_use]
    pub fn reading(&self, city: &str, language: &str) -> Option<Reading> {
        let city = city.trim().to_string();
        if city.is_empty() || city.chars().count() > 80 {
            return None;
        }
        let mut cities = self.cities.lock().unwrap_or_else(PoisonError::into_inner);
        if cities.len() >= MAX_CITIES && !cities.contains_key(&city) {
            return None;
        }
        let entry = cities.entry(city.clone()).or_default();
        let due = entry.next.is_none_or(|at| Instant::now() >= at);
        if due && !entry.fetching {
            entry.fetching = true;
            let shared = Arc::clone(&self.cities);
            let language = language.to_string();
            let spawned = std::thread::Builder::new()
                .name("frame-widget-weather".into())
                .spawn(move || {
                    let fetched = fetch(&city, &language);
                    let mut cities = shared.lock().unwrap_or_else(PoisonError::into_inner);
                    let entry = cities.entry(city).or_default();
                    entry.fetching = false;
                    match fetched {
                        Ok(reading) => {
                            entry.reading = Some(reading);
                            entry.next = Some(Instant::now() + REFRESH);
                        }
                        Err(err) => {
                            tracing::warn!("weather: {err}");
                            entry.next = Some(Instant::now() + RETRY);
                        }
                    }
                });
            if spawned.is_err() {
                entry.fetching = false;
            }
        }
        entry.reading.clone()
    }
}

/// Percent-encodes everything that is not plain.
fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.".contains(&b) {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

#[derive(Deserialize)]
struct Places {
    #[serde(default)]
    results: Vec<PlaceFound>,
}

#[derive(Deserialize)]
struct PlaceFound {
    name: String,
    latitude: f64,
    longitude: f64,
}

#[derive(Deserialize)]
struct Forecast {
    current: Current,
    daily: Daily,
}

#[derive(Deserialize)]
struct Current {
    temperature_2m: f64,
    apparent_temperature: f64,
    relative_humidity_2m: f64,
    wind_speed_10m: f64,
    #[serde(default)]
    uv_index: Option<f64>,
    weather_code: u32,
    is_day: u8,
}

#[derive(Deserialize)]
struct Daily {
    temperature_2m_max: Vec<f64>,
    temperature_2m_min: Vec<f64>,
    #[serde(default)]
    weather_code: Vec<u32>,
    #[serde(default)]
    sunrise: Vec<String>,
    #[serde(default)]
    sunset: Vec<String>,
}

/// The minutes of `2026-12-28T08:21`.
fn minutes_of(moment: Option<&String>) -> Option<u32> {
    let (hour, minute) = moment?.split_once('T')?.1.split_once(':')?;
    Some(hour.parse::<u32>().ok()?.min(23) * 60 + minute.parse::<u32>().ok()?.min(59))
}

fn fetch(city: &str, language: &str) -> Result<Reading, String> {
    let language = language.split(['-', '_']).next().unwrap_or("en");
    let body = http::get(
        "geocoding-api.open-meteo.com",
        &format!(
            "/v1/search?count=1&language={}&name={}",
            encode(language),
            encode(city)
        ),
    )?;
    let places: Places = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
    let place = places
        .results
        .first()
        .ok_or_else(|| format!("no city `{city}`"))?;
    let body = http::get(
        "api.open-meteo.com",
        &format!(
            "/v1/forecast?latitude={:.4}&longitude={:.4}&timezone=auto&forecast_days=6\
             &current=temperature_2m,apparent_temperature,relative_humidity_2m,wind_speed_10m,\
             uv_index,weather_code,is_day&daily=weather_code,temperature_2m_max,\
             temperature_2m_min,sunrise,sunset",
            place.latitude, place.longitude
        ),
    )?;
    parse(&body, &place.name)
}

fn parse(body: &[u8], city: &str) -> Result<Reading, String> {
    let forecast: Forecast = serde_json::from_slice(body).map_err(|e| e.to_string())?;
    let c = forecast.current;
    let daily = &forecast.daily;
    let days = daily
        .weather_code
        .iter()
        .zip(&daily.temperature_2m_max)
        .zip(&daily.temperature_2m_min)
        .map(|((code, high), low)| (*code, *high, *low))
        .collect();
    Ok(Reading {
        city: city.to_string(),
        temperature: c.temperature_2m,
        feels: c.apparent_temperature,
        humidity: c.relative_humidity_2m,
        wind: c.wind_speed_10m,
        uv: c.uv_index.unwrap_or(0.0),
        code: c.weather_code,
        is_day: c.is_day != 0,
        sunrise: minutes_of(daily.sunrise.first()).unwrap_or(360),
        sunset: minutes_of(daily.sunset.first()).unwrap_or(1080),
        days,
        high: forecast
            .daily
            .temperature_2m_max
            .first()
            .copied()
            .unwrap_or(c.temperature_2m),
        low: forecast
            .daily
            .temperature_2m_min
            .first()
            .copied()
            .unwrap_or(c.temperature_2m),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_forecast_is_read_and_shown_in_either_units() {
        let body = br#"{"current":{"temperature_2m":10.0,"apparent_temperature":8.0,
            "relative_humidity_2m":70,"wind_speed_10m":16.09344,"weather_code":61,"is_day":1},
            "daily":{"temperature_2m_max":[12.0,9.5],"temperature_2m_min":[4.0,1.0],
            "weather_code":[61,71],"sunrise":["2026-12-28T08:21","x"],
            "sunset":["2026-12-28T17:41"]}}"#;
        let reading = parse(body, "Ankara").unwrap();
        let mut values = Values::default();
        write(Some(&reading), true, &mut values);
        assert_eq!(
            values.get("weather.temperature"),
            Some(crate::value::Value::Number(50.0))
        );
        assert_eq!(
            values.get("weather.condition"),
            Some(crate::value::Value::Text("Rain".into()))
        );
        assert_eq!(
            values.get("weather.is.rain"),
            Some(crate::value::Value::Bool(true))
        );
        assert_eq!(
            values.get("weather.is.sun"),
            Some(crate::value::Value::Bool(false))
        );
        assert!(
            matches!(values.get("weather.wind"), Some(crate::value::Value::Number(w)) if (w - 10.0).abs() < 1e-9)
        );
        assert_eq!(
            values.get("weather.day1.icon"),
            Some(crate::value::Value::Text("snow".into()))
        );
        assert_eq!(
            values.get("weather.sunrise"),
            Some(crate::value::Value::Text("08:21".into()))
        );
        assert_eq!(encode("İzmir & co"), "%C4%B0zmir%20%26%20co");
    }

    #[test]
    #[ignore = "asks the real service"]
    fn the_service_answers() {
        let reading = fetch("Ankara", "tr-TR").unwrap();
        println!("{reading:?}");
        assert!((-60.0..=60.0).contains(&reading.temperature));
    }
}
