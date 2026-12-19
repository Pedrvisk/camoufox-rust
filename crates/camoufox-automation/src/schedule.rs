//! When an automation runs: cron (with time zone), fixed interval, a
//! single date, or manual only.

use std::str::FromStr;
use std::time::Duration;

use camoufox_core::error::{CamoufoxError, Result};
use jiff::civil::DateTime;
use jiff::tz::{AmbiguousOffset, TimeZone};
use jiff::Timestamp;

use crate::config::AutomationConfig;
use crate::duration::parse_duration;

/// A parsed schedule.
#[derive(Debug, Clone)]
pub enum Schedule {
    /// Only runs when started by hand (`camoufox auto run`, dashboard).
    Manual,
    /// Cron expression evaluated in a time zone.
    Cron {
        /// The parsed expression.
        cron: Box<croner::Cron>,
        /// Time zone the expression is read in.
        tz: TimeZone,
    },
    /// Fixed delay after the previous run ends (or after the automation
    /// was added, for the first run).
    Every(Duration),
    /// One run at this instant.
    Once(Timestamp),
}

impl Schedule {
    /// Builds the schedule from `schedule` / `every` / `once` (at most one).
    pub fn from_config(config: &AutomationConfig) -> Result<Self> {
        let tz = match &config.timezone {
            Some(name) => TimeZone::get(name).map_err(|_| {
                invalid(&format!(
                    "timezone: unknown time zone '{name}' (use an IANA name such as America/Sao_Paulo)"
                ))
            })?,
            None => TimeZone::UTC,
        };
        let set = [&config.schedule, &config.every, &config.once]
            .iter()
            .filter(|v| v.is_some())
            .count();
        if set > 1 {
            return Err(invalid("use only one of schedule, every and once"));
        }
        if let Some(expr) = &config.schedule {
            let cron = croner::Cron::from_str(expr)
                .map_err(|e| invalid(&format!("schedule: invalid cron '{expr}': {e}")))?;
            return Ok(Schedule::Cron {
                cron: Box::new(cron),
                tz,
            });
        }
        if let Some(every) = &config.every {
            let d = parse_duration(every)?;
            if d < Duration::from_secs(1) {
                return Err(invalid("every: must be at least 1s"));
            }
            return Ok(Schedule::Every(d));
        }
        if let Some(once) = &config.once {
            let naive = parse_local(once)?;
            let ambiguous = tz.to_ambiguous_timestamp(naive);
            if matches!(ambiguous.offset(), AmbiguousOffset::Gap { .. }) {
                return Err(invalid(&format!(
                    "once: '{once}' does not exist in {}",
                    tz_name(&tz)
                )));
            }
            // A wall clock time that happens twice runs at the first one.
            let at = ambiguous
                .earlier()
                .map_err(|e| invalid(&format!("once: '{once}': {e}")))?;
            return Ok(Schedule::Once(at));
        }
        Ok(Schedule::Manual)
    }

    /// The first slot strictly after `after`. `last_end` is when the
    /// previous run ended (used by [`Schedule::Every`]).
    pub fn next_after(&self, after: Timestamp, last_end: Option<Timestamp>) -> Option<Timestamp> {
        match self {
            Schedule::Manual => None,
            Schedule::Cron { cron, tz } => cron
                .find_next_occurrence(&after.to_zoned_datetime(tz.clone()), false)
                .ok()
                .map(|t| t.timestamp()),
            Schedule::Every(d) => {
                let base = last_end.unwrap_or(after);
                let next = base.checked_add(*d).ok()?;
                Some(next.max(after))
            }
            Schedule::Once(at) => (*at > after).then_some(*at),
        }
    }

    /// Up to `n` upcoming slots after `after` (for previews).
    pub fn upcoming(&self, after: Timestamp, n: usize) -> Vec<Timestamp> {
        let mut out = Vec::new();
        let mut cursor = after;
        let mut last_end = None;
        while out.len() < n {
            let Some(next) = self.next_after(cursor, last_end) else {
                break;
            };
            out.push(next);
            cursor = next;
            last_end = Some(next);
        }
        out
    }

    /// Slots in `(from, to]` (missed runs), capped at `limit`.
    pub fn slots_between(&self, from: Timestamp, to: Timestamp, limit: usize) -> Vec<Timestamp> {
        match self {
            Schedule::Cron { .. } | Schedule::Once(_) => {
                let mut out = Vec::new();
                let mut cursor = from;
                while out.len() < limit {
                    match self.next_after(cursor, None) {
                        Some(t) if t <= to => {
                            out.push(t);
                            cursor = t;
                        }
                        _ => break,
                    }
                }
                out
            }
            // Intervals count from the end of the last run: at most one
            // run is ever "missed".
            Schedule::Every(d) => match from.checked_add(*d) {
                Ok(due) if due <= to && limit > 0 => vec![due],
                _ => Vec::new(),
            },
            Schedule::Manual => Vec::new(),
        }
    }

    /// Short human description (`cron 0 9 * * * (America/Sao_Paulo)`).
    pub fn describe(&self) -> String {
        match self {
            Schedule::Manual => "manual".into(),
            Schedule::Cron { cron, tz } => format!("cron {} ({})", cron.as_str(), tz_name(tz)),
            Schedule::Every(d) => format!("every {}", crate::duration::format_duration(*d)),
            Schedule::Once(at) => format!("once at {at}"),
        }
    }
}

/// IANA name of a time zone, for messages.
fn tz_name(tz: &TimeZone) -> &str {
    tz.iana_name().unwrap_or("UTC")
}

fn parse_local(text: &str) -> Result<DateTime> {
    for fmt in [
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
    ] {
        if let Ok(t) = DateTime::strptime(fmt, text) {
            return Ok(t);
        }
    }
    Err(invalid(&format!(
        "once: '{text}' is not a date (expected YYYY-MM-DDTHH:MM)"
    )))
}

fn invalid(message: &str) -> CamoufoxError {
    CamoufoxError::Automation(message.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(f: impl FnOnce(&mut AutomationConfig)) -> AutomationConfig {
        let mut c = AutomationConfig::default();
        f(&mut c);
        c
    }

    fn utc(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    #[test]
    fn cron_in_time_zone() {
        let s = Schedule::from_config(&config(|c| {
            c.schedule = Some("0 0 9 * * *".into());
            c.timezone = Some("America/Sao_Paulo".into());
        }))
        .unwrap();
        // 09:00 in São Paulo (UTC-3) is 12:00 UTC.
        let next = s.next_after(utc("2026-12-19T10:00:00Z"), None).unwrap();
        assert_eq!(next, utc("2026-12-19T12:00:00Z"));
        let next = s.next_after(next, None).unwrap();
        assert_eq!(next, utc("2026-12-20T12:00:00Z"));
    }

    #[test]
    fn five_field_cron_works() {
        let s =
            Schedule::from_config(&config(|c| c.schedule = Some("*/15 * * * *".into()))).unwrap();
        let next = s.next_after(utc("2026-12-19T10:07:00Z"), None).unwrap();
        assert_eq!(next, utc("2026-12-19T10:15:00Z"));
    }

    #[test]
    fn dst_gap_and_fold_run_once() {
        // Europe/Berlin: 2027-03-28 02:30 does not exist; 2026-10-25 02:30
        // happens twice.
        let s = Schedule::from_config(&config(|c| {
            c.schedule = Some("0 30 2 * * *".into());
            c.timezone = Some("Europe/Berlin".into());
        }))
        .unwrap();
        let slots = s.slots_between(utc("2026-10-24T12:00:00Z"), utc("2026-10-26T12:00:00Z"), 10);
        assert_eq!(slots.len(), 2, "{slots:?}"); // 25th once, 26th once
        let spring = s.slots_between(utc("2027-03-27T12:00:00Z"), utc("2027-03-29T12:00:00Z"), 10);
        assert!(spring.len() <= 2, "{spring:?}");
        assert!(spring.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn every_counts_from_last_end() {
        let s = Schedule::from_config(&config(|c| c.every = Some("30m".into()))).unwrap();
        let now = utc("2026-12-19T10:00:00Z");
        assert_eq!(
            s.next_after(now, Some(utc("2026-12-19T09:50:00Z")))
                .unwrap(),
            utc("2026-12-19T10:20:00Z")
        );
        // Overdue: run now.
        assert_eq!(
            s.next_after(now, Some(utc("2026-12-19T08:00:00Z")))
                .unwrap(),
            now
        );
    }

    #[test]
    fn once_in_dst_gap_fails_and_fold_takes_first() {
        let gap = Schedule::from_config(&config(|c| {
            c.once = Some("2027-03-28T02:30".into());
            c.timezone = Some("Europe/Berlin".into());
        }));
        let err = gap.unwrap_err().to_string();
        assert!(err.contains("does not exist in Europe/Berlin"), "{err}");
        let fold = Schedule::from_config(&config(|c| {
            c.once = Some("2026-10-25T02:30".into());
            c.timezone = Some("Europe/Berlin".into());
        }))
        .unwrap();
        // First 02:30 is still summer time (UTC+2).
        assert_eq!(
            fold.next_after(utc("2026-10-01T00:00:00Z"), None),
            Some(utc("2026-10-25T00:30:00Z"))
        );
    }

    #[test]
    fn describe_names_the_time_zone() {
        let s = Schedule::from_config(&config(|c| {
            c.schedule = Some("0 9 * * *".into());
            c.timezone = Some("america/sao_paulo".into());
        }))
        .unwrap();
        assert_eq!(s.describe(), "cron 0 9 * * * (America/Sao_Paulo)");
    }

    #[test]
    fn once_in_time_zone() {
        let s = Schedule::from_config(&config(|c| {
            c.once = Some("2027-01-10T09:00".into());
            c.timezone = Some("America/Sao_Paulo".into());
        }))
        .unwrap();
        assert_eq!(
            s.next_after(utc("2027-01-01T00:00:00Z"), None).unwrap(),
            utc("2027-01-10T12:00:00Z")
        );
        assert!(s.next_after(utc("2027-02-01T00:00:00Z"), None).is_none());
    }

    #[test]
    fn upcoming_preview() {
        let s =
            Schedule::from_config(&config(|c| c.schedule = Some("0 0 * * * *".into()))).unwrap();
        let next = s.upcoming(utc("2026-12-19T10:30:00Z"), 3);
        assert_eq!(
            next,
            vec![
                utc("2026-12-19T11:00:00Z"),
                utc("2026-12-19T12:00:00Z"),
                utc("2026-12-19T13:00:00Z")
            ]
        );
    }

    #[test]
    fn missed_slots_are_capped() {
        let s =
            Schedule::from_config(&config(|c| c.schedule = Some("0 * * * * *".into()))).unwrap();
        let slots = s.slots_between(utc("2026-12-19T10:00:00Z"), utc("2026-12-19T11:00:00Z"), 5);
        assert_eq!(slots.len(), 5);
    }
}
#[cfg(test)]
mod five_field_check {
    #[test]
    fn five_fields_start_at_minute() {
        let c = crate::config::AutomationConfig {
            schedule: Some("30 9 * * *".into()),
            ..Default::default()
        };
        let s = c.schedule().unwrap();
        let t: jiff::Timestamp = "2026-12-19T00:00:00Z".parse().unwrap();
        assert_eq!(
            s.next_after(t, None).unwrap().to_string(),
            "2026-12-19T09:30:00Z"
        );
    }
}
