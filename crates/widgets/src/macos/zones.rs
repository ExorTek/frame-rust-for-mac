//! The Windows time zone keys of `crate::cities`, as the IANA names macOS knows. Each key goes to
//! the zone Unicode CLDR names for it ("001" territory), which keeps the same rules.

/// The IANA name for a Windows zone key.
#[must_use]
pub fn iana(windows_key: &str) -> Option<&'static str> {
    Some(match windows_key {
        "AUS Eastern Standard Time" => "Australia/Sydney",
        "Alaskan Standard Time" => "America/Anchorage",
        "Arab Standard Time" => "Asia/Riyadh",
        "Arabian Standard Time" => "Asia/Dubai",
        "Arabic Standard Time" => "Asia/Baghdad",
        "Argentina Standard Time" => "America/Argentina/Buenos_Aires",
        "Azerbaijan Standard Time" => "Asia/Baku",
        "Bangladesh Standard Time" => "Asia/Dhaka",
        "Central European Standard Time" => "Europe/Warsaw",
        "Central Standard Time (Mexico)" => "America/Mexico_City",
        "Central Standard Time" => "America/Chicago",
        "China Standard Time" => "Asia/Shanghai",
        "E. Africa Standard Time" => "Africa/Nairobi",
        "E. South America Standard Time" => "America/Sao_Paulo",
        "Eastern Standard Time" => "America/New_York",
        "Egypt Standard Time" => "Africa/Cairo",
        "FLE Standard Time" => "Europe/Helsinki",
        "GMT Standard Time" => "Europe/London",
        "GTB Standard Time" => "Europe/Bucharest",
        "Greenwich Standard Time" => "Atlantic/Reykjavik",
        "Hawaiian Standard Time" => "Pacific/Honolulu",
        "India Standard Time" => "Asia/Kolkata",
        "Iran Standard Time" => "Asia/Tehran",
        "Korea Standard Time" => "Asia/Seoul",
        "Morocco Standard Time" => "Africa/Casablanca",
        "Mountain Standard Time" => "America/Denver",
        "New Zealand Standard Time" => "Pacific/Auckland",
        "Pacific SA Standard Time" => "America/Santiago",
        "Pacific Standard Time" => "America/Los_Angeles",
        "Pakistan Standard Time" => "Asia/Karachi",
        "Romance Standard Time" => "Europe/Paris",
        "Russian Standard Time" => "Europe/Moscow",
        "SA Pacific Standard Time" => "America/Bogota",
        "SE Asia Standard Time" => "Asia/Bangkok",
        "Singapore Standard Time" => "Asia/Singapore",
        "South Africa Standard Time" => "Africa/Johannesburg",
        "Taipei Standard Time" => "Asia/Taipei",
        "Tokyo Standard Time" => "Asia/Tokyo",
        "Turkey Standard Time" => "Europe/Istanbul",
        "W. Australia Standard Time" => "Australia/Perth",
        "W. Central Africa Standard Time" => "Africa/Lagos",
        "W. Europe Standard Time" => "Europe/Berlin",
        "West Asia Standard Time" => "Asia/Tashkent",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_city_has_a_zone_macos_knows() {
        for (city, key) in crate::cities::CITIES {
            let name = iana(key).unwrap_or_else(|| panic!("{city}: {key}"));
            let file = std::path::Path::new("/usr/share/zoneinfo").join(name);
            assert!(file.exists(), "{city}: {name}");
        }
    }
}
