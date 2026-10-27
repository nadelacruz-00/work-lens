//! The user's time zone: local in the app, fixed in tests.

use chrono::{DateTime, FixedOffset, Local, NaiveDate, TimeZone};
use worklens_core::time::{DayRange, Millis};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    /// The system time zone (DST-aware).
    Local,
    Fixed(FixedOffset),
}

fn at<Tz: TimeZone>(ms: Millis, tz: &Tz) -> DateTime<Tz> {
    DateTime::from_timestamp_millis(ms)
        .unwrap_or(DateTime::UNIX_EPOCH)
        .with_timezone(tz)
}

impl Zone {
    /// The local day containing `now_ms`.
    pub fn today(&self, now_ms: Millis) -> DayRange {
        let date = match self {
            Self::Local => at(now_ms, &Local).date_naive(),
            Self::Fixed(tz) => at(now_ms, tz).date_naive(),
        };
        self.day(date)
    }

    /// Local midnight to local midnight of `date`.
    pub fn day(&self, date: NaiveDate) -> DayRange {
        match self {
            Self::Local => DayRange::in_zone(date, &Local),
            Self::Fixed(tz) => DayRange::in_zone(date, tz),
        }
    }

    /// `ms` as local `HH:MM`.
    pub fn hhmm(&self, ms: Millis) -> String {
        match self {
            Self::Local => at(ms, &Local).format("%H:%M").to_string(),
            Self::Fixed(tz) => at(ms, tz).format("%H:%M").to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2027-01-15 08:00:00 UTC.
    const T0: Millis = 1_800_000_000_000;

    #[test]
    fn fixed_zone_days_and_times_are_local() {
        let plus8 = Zone::Fixed(FixedOffset::east_opt(8 * 3600).expect("offset"));
        // 08:00 UTC is 16:00 at +08:00, still the 15th.
        let today = plus8.today(T0);
        assert_eq!(
            today.day,
            NaiveDate::from_ymd_opt(2027, 1, 15).expect("date")
        );
        assert!(today.contains(T0));
        assert_eq!(today.end_ms - today.start_ms, 86_400_000);
        assert_eq!(plus8.hhmm(T0), "16:00");
        // 20:00 UTC is 04:00 on the 16th at +08:00.
        let late = T0 + 12 * 3_600_000;
        assert_eq!(
            plus8.today(late).day,
            NaiveDate::from_ymd_opt(2027, 1, 16).expect("date")
        );
        assert_eq!(plus8.day(today.day), today);
    }
}
