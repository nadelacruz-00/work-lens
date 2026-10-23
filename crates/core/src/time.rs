//! Time primitives: epoch milliseconds, clocks and calendar-day ranges.

use chrono::{NaiveDate, TimeZone, Utc};

/// Unix epoch milliseconds, UTC.
pub type Millis = i64;

/// Source of the current time.
pub trait Clock: Send + Sync {
    fn now_ms(&self) -> Millis;
}

/// Wall-clock time.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> Millis {
        Utc::now().timestamp_millis()
    }
}

/// Controllable clock for tests; clones share state.
#[cfg(any(test, feature = "test-util"))]
#[derive(Debug, Clone, Default)]
pub struct FakeClock(std::sync::Arc<std::sync::atomic::AtomicI64>);

#[cfg(any(test, feature = "test-util"))]
impl FakeClock {
    pub fn new(ms: Millis) -> Self {
        Self(std::sync::Arc::new(std::sync::atomic::AtomicI64::new(ms)))
    }

    pub fn set_ms(&self, ms: Millis) {
        self.0.store(ms, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn advance_ms(&self, delta: Millis) {
        self.0.fetch_add(delta, std::sync::atomic::Ordering::SeqCst);
    }
}

#[cfg(any(test, feature = "test-util"))]
impl Clock for FakeClock {
    fn now_ms(&self) -> Millis {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// A calendar day as a half-open `[start_ms, end_ms)` interval.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DayRange {
    pub day: NaiveDate,
    pub start_ms: Millis,
    pub end_ms: Millis,
}

impl DayRange {
    /// Local midnight of `day` to local midnight of the next day in `tz`.
    pub fn in_zone<Tz: TimeZone>(day: NaiveDate, tz: &Tz) -> Self {
        let start_ms = Self::local_midnight_ms(day, tz);
        let end_ms = day.succ_opt().map_or(start_ms + 86_400_000, |next| {
            Self::local_midnight_ms(next, tz)
        });
        Self {
            day,
            start_ms,
            end_ms,
        }
    }

    pub fn contains(&self, ms: Millis) -> bool {
        ms >= self.start_ms && ms < self.end_ms
    }

    fn local_midnight_ms<Tz: TimeZone>(day: NaiveDate, tz: &Tz) -> Millis {
        let naive = day.and_time(chrono::NaiveTime::MIN);
        // Ambiguous midnight: take the earlier. Nonexistent (DST gap): fall back to UTC reading.
        tz.from_local_datetime(&naive).earliest().map_or_else(
            || naive.and_utc().timestamp_millis(),
            |t| t.timestamp_millis(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{FixedOffset, NaiveDate};

    fn day() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 3, 10).unwrap()
    }

    #[test]
    fn in_zone_plus_eight() {
        let tz = FixedOffset::east_opt(8 * 3600).unwrap();
        let r = DayRange::in_zone(day(), &tz);
        // 2026-03-10T00:00+08:00 == 2026-03-09T16:00Z
        let utc_midnight = 1_773_100_800_000; // 2026-03-10T00:00:00Z
        assert_eq!(r.start_ms, utc_midnight - 8 * 3_600_000);
        assert_eq!(r.end_ms - r.start_ms, 86_400_000);
        assert_eq!(r.day, day());
    }

    #[test]
    fn in_zone_minus_five() {
        let tz = FixedOffset::west_opt(5 * 3600).unwrap();
        let r = DayRange::in_zone(day(), &tz);
        let utc_midnight = 1_773_100_800_000;
        assert_eq!(r.start_ms, utc_midnight + 5 * 3_600_000);
        assert_eq!(r.end_ms, r.start_ms + 86_400_000);
    }

    #[test]
    fn contains_is_end_exclusive() {
        let tz = FixedOffset::east_opt(0).unwrap();
        let r = DayRange::in_zone(day(), &tz);
        assert!(r.contains(r.start_ms));
        assert!(r.contains(r.end_ms - 1));
        assert!(!r.contains(r.end_ms));
        assert!(!r.contains(r.start_ms - 1));
    }

    #[test]
    fn fake_clock_set_and_advance_shared_between_clones() {
        let c = FakeClock::new(1_000);
        let c2 = c.clone();
        assert_eq!(c.now_ms(), 1_000);
        c.advance_ms(500);
        assert_eq!(c2.now_ms(), 1_500);
        c2.set_ms(42);
        assert_eq!(c.now_ms(), 42);
    }

    #[test]
    fn system_clock_is_recent() {
        assert!(SystemClock.now_ms() > 1_700_000_000_000);
    }
}
