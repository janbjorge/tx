//! Times that the store stamps, as Unix milliseconds. 0 means unknown.

/// `at_ms` as UTC ISO 8601 to the second, or `-` when the time is unknown.
#[must_use]
pub fn utc_text(at_ms: u64) -> String {
    if at_ms == 0 {
        return "-".to_string();
    }
    let secs = at_ms / 1000;
    let (year, month, day) = civil_from_days(secs / 86_400);
    let rest = secs % 86_400;
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// The date `days` after 1970-01-01, by Howard Hinnant's `civil_from_days`.
fn civil_from_days(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + u64::from(month <= 2), month, day)
}

#[cfg(test)]
mod tests {
    use super::utc_text;

    #[test]
    fn utc_text_prints_iso_utc_and_a_dash_for_an_unknown_time() {
        assert_eq!(utc_text(0), "-");
        assert_eq!(utc_text(1), "1970-01-01T00:00:00Z");
        assert_eq!(utc_text(951_782_400_000), "2000-02-29T00:00:00Z");
        assert_eq!(utc_text(1_797_762_595_123), "2026-12-20T10:29:55Z");
    }
}
