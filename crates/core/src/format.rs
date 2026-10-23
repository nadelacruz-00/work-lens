//! Human-readable duration, range and percentage formatting (port of V1 `DurationFormatter`).

use crate::time::Millis;
use chrono::{DateTime, FixedOffset};

/// Formats a duration as `30s`, `5m`, `1h` or `2h 34m`. Negative values clamp to `0s`;
/// fractions of a second, minute or hour truncate.
pub fn format(duration_ms: Millis) -> String {
    let total_secs = duration_ms.max(0) / 1000;
    let hours = total_secs / 3600;
    let minutes = total_secs / 60 % 60;
    if hours == 0 && minutes == 0 {
        format!("{total_secs}s")
    } else if hours == 0 {
        format!("{minutes}m")
    } else if minutes == 0 {
        format!("{hours}h")
    } else {
        format!("{hours}h {minutes}m")
    }
}

/// Formats two instants as `HH:mm - HH:mm` in the given display offset.
/// Instants outside chrono's representable range render as the Unix epoch.
pub fn format_range(start_ms: Millis, end_ms: Millis, offset: FixedOffset) -> String {
    let hhmm = |ms: Millis| {
        DateTime::from_timestamp_millis(ms)
            .unwrap_or(DateTime::UNIX_EPOCH)
            .with_timezone(&offset)
            .format("%H:%M")
            .to_string()
    };
    format!("{} - {}", hhmm(start_ms), hhmm(end_ms))
}

/// `part` as a whole-number percentage of `total`; `0%` when `total` is not positive.
/// Rounds half away from zero, like .NET's `F0`.
pub fn format_percentage(part_ms: Millis, total_ms: Millis) -> String {
    if total_ms <= 0 {
        return "0%".to_string();
    }
    let pct = (part_ms as f64 / total_ms as f64 * 100.0).round() as i64;
    format!("{pct}%")
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: i64 = 1000;
    const M: i64 = 60 * S;
    const H: i64 = 60 * M;

    #[test]
    fn formats_durations_for_humans() {
        let rows = [
            (0, 0, 30, "30s"),
            (0, 5, 0, "5m"),
            (1, 0, 0, "1h"),
            (2, 34, 0, "2h 34m"),
        ];
        for (h, m, s, expected) in rows {
            assert_eq!(format(h * H + m * M + s * S), expected);
        }
    }

    #[test]
    fn negative_durations_are_clamped() {
        assert_eq!(format(-5 * S), "0s");
    }

    #[test]
    fn formats_percentages_of_the_total() {
        assert_eq!(format_percentage(30 * M, 2 * H), "25%");
        assert_eq!(format_percentage(30 * M, 0), "0%");
    }

    #[test]
    fn formats_range_in_the_given_offset() {
        let utc = FixedOffset::east_opt(0).unwrap();
        let plus2 = FixedOffset::east_opt(2 * 3600).unwrap();
        let start = 9 * H + 5 * M;
        let end = 17 * H + 30 * M;
        assert_eq!(format_range(start, end, utc), "09:05 - 17:30");
        assert_eq!(format_range(start, end, plus2), "11:05 - 19:30");
    }

    #[test]
    fn sub_minute_truncates_and_percentage_rounds_half_away() {
        assert_eq!(format(59_999), "59s");
        assert_eq!(format(H + 59 * M + 59 * S), "1h 59m");
        assert_eq!(format_percentage(1, 8), "13%"); // 12.5 -> 13
    }
}
