//! Human durations used in `config()`: `"90s"`, `"5m"`, `"1h30m"`, `"2d"`
//! or a bare number of seconds.

use std::time::Duration;

use camoufox_core::error::{CamoufoxError, Result};

/// Parses `"1h30m"`, `"45s"`, `"500ms"`, `"2d"` or `"30"` (seconds).
pub fn parse_duration(text: &str) -> Result<Duration> {
    let text = text.trim();
    if text.is_empty() {
        return Err(invalid(text));
    }
    if let Ok(seconds) = text.parse::<u64>() {
        return Ok(Duration::from_secs(seconds));
    }
    let mut total = Duration::ZERO;
    let mut number = String::new();
    let mut chars = text.chars().peekable();
    let mut seen_unit = false;
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() {
            number.push(c);
            continue;
        }
        if c.is_whitespace() {
            continue;
        }
        let value: u64 = number.parse().map_err(|_| invalid(text))?;
        number.clear();
        let unit = match c {
            'm' if chars.peek() == Some(&'s') => {
                chars.next();
                Duration::from_millis(value)
            }
            'd' => Duration::from_secs(value * 86_400),
            'h' => Duration::from_secs(value * 3_600),
            'm' => Duration::from_secs(value * 60),
            's' => Duration::from_secs(value),
            _ => return Err(invalid(text)),
        };
        total += unit;
        seen_unit = true;
    }
    if !number.is_empty() || !seen_unit {
        return Err(invalid(text));
    }
    Ok(total)
}

/// Formats a duration the way [`parse_duration`] reads it (`"1h30m"`).
pub fn format_duration(duration: Duration) -> String {
    let mut secs = duration.as_secs();
    if secs == 0 {
        return format!("{}ms", duration.as_millis());
    }
    let mut out = String::new();
    for (unit, size) in [("d", 86_400), ("h", 3_600), ("m", 60), ("s", 1)] {
        if secs >= size {
            out.push_str(&format!("{}{unit}", secs / size));
            secs %= size;
        }
    }
    out
}

fn invalid(text: &str) -> CamoufoxError {
    CamoufoxError::Automation(format!(
        "invalid duration '{text}' (expected e.g. \"30s\", \"5m\", \"1h30m\", \"2d\")"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_units() {
        assert_eq!(parse_duration("30").unwrap(), Duration::from_secs(30));
        assert_eq!(parse_duration("45s").unwrap(), Duration::from_secs(45));
        assert_eq!(parse_duration("5m").unwrap(), Duration::from_secs(300));
        assert_eq!(parse_duration("1h30m").unwrap(), Duration::from_secs(5400));
        assert_eq!(parse_duration("2d").unwrap(), Duration::from_secs(172_800));
        assert_eq!(parse_duration("250ms").unwrap(), Duration::from_millis(250));
        assert_eq!(parse_duration("1m 10s").unwrap(), Duration::from_secs(70));
    }

    #[test]
    fn rejects_garbage() {
        for bad in ["", "m", "10x", "5m3", "abc"] {
            assert!(parse_duration(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn formats_round_trip() {
        for d in [90, 3600, 5400, 86_401] {
            let d = Duration::from_secs(d);
            assert_eq!(parse_duration(&format_duration(d)).unwrap(), d);
        }
    }
}
