//! CSV export of run history (`camoufox auto history --csv`,
//! `auto show-run --csv`). JSON export uses the records' serde form.
//!
//! Times are RFC 3339 in UTC, nested values (outputs, result, event data)
//! are JSON text in one cell, and cells follow RFC 4180: quoted when they
//! hold a comma, a quote or a line break, lines end with CRLF.

use jiff::Timestamp;

use crate::model::{Run, RunEvent};

/// Header of [`runs_csv`].
pub const RUN_COLUMNS: &[&str] = &[
    "id",
    "automation_id",
    "status",
    "trigger",
    "attempt",
    "version",
    "scheduled_for",
    "created_at",
    "started_at",
    "finished_at",
    "duration_ms",
    "persona_id",
    "pinned",
    "error",
    "outputs",
    "result",
];

/// Header of [`events_csv`].
pub const EVENT_COLUMNS: &[&str] = &[
    "run_id",
    "seq",
    "at",
    "kind",
    "level",
    "message",
    "duration_ms",
    "data",
];

/// Runs as CSV, one row each, with a header.
pub fn runs_csv(runs: &[Run]) -> String {
    let mut out = String::new();
    push_row(&mut out, RUN_COLUMNS.iter().map(|c| c.to_string()));
    for r in runs {
        push_row(
            &mut out,
            [
                r.id.clone(),
                r.automation_id.clone(),
                r.status.as_str().to_string(),
                r.trigger.as_str().to_string(),
                r.attempt.to_string(),
                r.version.to_string(),
                time(r.scheduled_for),
                time(Some(r.created_at)),
                time(r.started_at),
                time(r.finished_at),
                r.duration()
                    .filter(|_| r.finished_at.is_some())
                    .map(|d| d.as_millis().max(0).to_string())
                    .unwrap_or_default(),
                r.persona_id.clone().unwrap_or_default(),
                r.pinned.to_string(),
                r.error.clone().unwrap_or_default(),
                if r.outputs.is_empty() {
                    String::new()
                } else {
                    serde_json::Value::Object(r.outputs.clone()).to_string()
                },
                r.result.as_ref().map(|v| v.to_string()).unwrap_or_default(),
            ],
        );
    }
    out
}

/// A run's timeline as CSV, one row per event, with a header.
pub fn events_csv(run_id: &str, events: &[RunEvent]) -> String {
    let mut out = String::new();
    push_row(&mut out, EVENT_COLUMNS.iter().map(|c| c.to_string()));
    for e in events {
        push_row(
            &mut out,
            [
                run_id.to_string(),
                e.seq.to_string(),
                time(Some(e.at)),
                e.kind.as_str().to_string(),
                e.level.as_str().to_string(),
                e.message.clone(),
                e.duration_ms.map(|d| d.to_string()).unwrap_or_default(),
                e.data.as_ref().map(|v| v.to_string()).unwrap_or_default(),
            ],
        );
    }
    out
}

fn time(t: Option<Timestamp>) -> String {
    t.map(|t| t.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
        .unwrap_or_default()
}

fn push_row(out: &mut String, cells: impl IntoIterator<Item = String>) {
    for (i, cell) in cells.into_iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&escape(&cell));
    }
    out.push_str("\r\n");
}

/// Quotes a cell when it needs it (RFC 4180).
pub fn escape(cell: &str) -> std::borrow::Cow<'_, str> {
    if cell.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", cell.replace('"', "\"\"")).into()
    } else {
        cell.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_only_when_needed() {
        assert_eq!(escape("plain"), "plain");
        assert_eq!(escape("a,b"), "\"a,b\"");
        assert_eq!(escape("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(escape("two\nlines"), "\"two\nlines\"");
    }
}
