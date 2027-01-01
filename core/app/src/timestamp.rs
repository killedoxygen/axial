use time::{OffsetDateTime, UtcDateTime, UtcOffset, format_description::well_known::Rfc3339};

pub(crate) fn parse(text: &str) -> Option<UtcDateTime> {
    // time's Rfc3339 parser accepts an arbitrary byte between the date and time.
    if !matches!(text.as_bytes().get(10), Some(b'T' | b't' | b' ')) {
        return None;
    }
    OffsetDateTime::parse(text, &Rfc3339).ok()?.checked_to_utc()
}

pub(crate) fn now() -> String {
    rfc3339(UtcDateTime::now())
}

/// Milliseconds since 1970.
pub(crate) fn now_ms() -> u64 {
    (UtcDateTime::now().unix_timestamp_nanos().max(0) / 1_000_000) as u64
}

fn seconds(value: UtcDateTime) -> String {
    let (hour, minute, second) = value.as_hms();
    format!("{}T{hour:02}:{minute:02}:{second:02}", value.date())
}

// Stored in UTC, with the fraction in groups of three digits.
pub(crate) fn rfc3339(value: UtcDateTime) -> String {
    let base = seconds(value);
    match value.nanosecond() {
        0 => format!("{base}+00:00"),
        ns if ns % 1_000_000 == 0 => format!("{base}.{:03}+00:00", value.millisecond()),
        ns if ns % 1_000 == 0 => format!("{base}.{:06}+00:00", value.microsecond()),
        ns => format!("{base}.{ns:09}+00:00"),
    }
}

pub(crate) fn millis(value: UtcDateTime) -> String {
    format!("{}.{:03}Z", seconds(value), value.millisecond())
}

/// The time of day at the player's place, from milliseconds since 1970.
pub(crate) fn clock(milliseconds: i64) -> Option<String> {
    let at = OffsetDateTime::from_unix_timestamp(milliseconds / 1000).ok()?;
    let (hour, minute, second) = at
        .checked_to_offset(UtcOffset::local_offset_at(at).ok()?)?
        .to_hms();
    Some(format!("{hour:02}:{minute:02}:{second:02}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_keeps_precision_and_reports_use_utc_milliseconds() {
        for fraction in ["", ".100", ".000010", ".000000010"] {
            let text = format!("2026-02-01T04:05:06{fraction}+00:00");
            assert_eq!(rfc3339(parse(&text).unwrap()), text);
        }
        assert!(parse("2026-01-01X00:00:00Z").is_none());
        assert!(parse("2026-01-01T00:00:00").is_none());
        let offset = parse("2026-01-01T01:02:03.456789+02:00").unwrap();
        assert_eq!(millis(offset), "2025-12-31T23:02:03.456Z");
        assert_eq!(
            millis(parse("2026-01-01T00:00:00Z").unwrap()),
            "2026-01-01T00:00:00.000Z"
        );
    }
}
