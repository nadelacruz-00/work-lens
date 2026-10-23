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

#[cfg(any(test, feature = "test-util"))]
pub use fake_timer::FakeTimer;

#[cfg(any(test, feature = "test-util"))]
mod fake_timer {
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
    use std::task::{Context, Poll, Waker};

    use super::{Clock, FakeClock, Millis};
    use crate::BoxFuture;
    use crate::llm::Sleeper;

    /// Deterministic timer for tests: a [`crate::llm::Sleeper`] driven by a
    /// [`FakeClock`]. `sleep_ms(ms)` is due at `clock.now_ms() + ms` measured
    /// when it is called; it completes only once [`FakeTimer::advance_ms`] (or
    /// [`FakeTimer::fire_due`] after a `set_ms`) moves the clock to or past that
    /// instant. Clones share the clock and the pending sleeps, so the code under
    /// test and the test see one time line.
    #[derive(Clone, Default)]
    pub struct FakeTimer {
        clock: FakeClock,
        pending: Arc<Mutex<Vec<FakeSleep>>>,
    }

    /// One registered sleep: its deadline and the slot its future polls.
    struct FakeSleep {
        due_ms: Millis,
        slot: Arc<Mutex<SleepSlot>>,
    }

    #[derive(Default)]
    struct SleepSlot {
        fired: bool,
        waker: Option<Waker>,
    }

    fn lock_ignoring_poison<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
        m.lock().unwrap_or_else(PoisonError::into_inner)
    }

    impl FakeTimer {
        pub fn new(clock: FakeClock) -> Self {
            Self {
                clock,
                pending: Arc::default(),
            }
        }

        /// The clock this timer reads.
        pub fn clock(&self) -> &FakeClock {
            &self.clock
        }

        /// Advances the clock by `delta` and wakes every sleep now due.
        pub fn advance_ms(&self, delta: Millis) {
            self.clock.advance_ms(delta);
            self.fire_due();
        }

        /// Wakes every sleep due at the clock's current time.
        pub fn fire_due(&self) {
            let now = self.clock.now_ms();
            let due: Vec<FakeSleep> = {
                let mut pending = lock_ignoring_poison(&self.pending);
                let (due, rest) = pending.drain(..).partition(|s| s.due_ms <= now);
                *pending = rest;
                due
            };
            for sleep in due {
                let waker = {
                    let mut slot = lock_ignoring_poison(&sleep.slot);
                    slot.fired = true;
                    slot.waker.take()
                };
                if let Some(w) = waker {
                    w.wake();
                }
            }
        }

        /// Sleeps not yet due whose future is still alive (not dropped/aborted).
        pub fn armed(&self) -> usize {
            lock_ignoring_poison(&self.pending)
                .iter()
                .filter(|s| Arc::strong_count(&s.slot) > 1)
                .count()
        }
    }

    struct FakeSleepFuture(Arc<Mutex<SleepSlot>>);

    impl Future for FakeSleepFuture {
        type Output = ();

        fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
            let mut slot = lock_ignoring_poison(&self.0);
            if slot.fired {
                Poll::Ready(())
            } else {
                slot.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }

    impl Sleeper for FakeTimer {
        fn sleep_ms(&self, ms: u64) -> BoxFuture<'_, ()> {
            let now = self.clock.now_ms();
            let due_ms = now.saturating_add(Millis::try_from(ms).unwrap_or(Millis::MAX));
            let slot = Arc::new(Mutex::new(SleepSlot::default()));
            if due_ms <= now {
                lock_ignoring_poison(&slot).fired = true;
            } else {
                lock_ignoring_poison(&self.pending).push(FakeSleep {
                    due_ms,
                    slot: slot.clone(),
                });
            }
            Box::pin(FakeSleepFuture(slot))
        }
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

    /// Longest DST gap searched for the first valid local instant of a day.
    const MAX_GAP_MINUTES: i64 = 180;

    /// Start of `day` in `tz`. Ambiguous midnight: the earlier instant.
    /// Nonexistent midnight (a DST gap at 00:00, as in Chile or Egypt): the
    /// first valid local minute of that date, searched up to 3 hours. Only if
    /// none is found is midnight read as UTC.
    fn local_midnight_ms<Tz: TimeZone>(day: NaiveDate, tz: &Tz) -> Millis {
        let naive = day.and_time(chrono::NaiveTime::MIN);
        (0..=Self::MAX_GAP_MINUTES)
            .find_map(|m| {
                tz.from_local_datetime(&(naive + chrono::Duration::minutes(m)))
                    .earliest()
            })
            .map_or_else(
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

    /// A Chile-like zone: UTC-4 until local midnight of 2026-09-06, when
    /// clocks jump to 01:00 (UTC-3), so that midnight does not exist.
    #[derive(Debug, Clone, Copy)]
    struct MidnightDst;

    const STD: i32 = -4 * 3600;
    const DST: i32 = -3 * 3600;

    fn switch_utc() -> chrono::NaiveDateTime {
        // 2026-09-06T00:00-04:00
        NaiveDate::from_ymd_opt(2026, 9, 6)
            .unwrap()
            .and_hms_opt(4, 0, 0)
            .unwrap()
    }

    fn fixed(secs: i32) -> FixedOffset {
        FixedOffset::east_opt(secs).unwrap()
    }

    impl TimeZone for MidnightDst {
        type Offset = FixedOffset;

        fn from_offset(_: &FixedOffset) -> Self {
            MidnightDst
        }

        fn offset_from_local_date(&self, local: &NaiveDate) -> chrono::LocalResult<FixedOffset> {
            self.offset_from_local_datetime(&local.and_time(chrono::NaiveTime::MIN))
        }

        fn offset_from_local_datetime(
            &self,
            local: &chrono::NaiveDateTime,
        ) -> chrono::LocalResult<FixedOffset> {
            let as_std = *local - chrono::Duration::seconds(i64::from(STD));
            let as_dst = *local - chrono::Duration::seconds(i64::from(DST));
            match (as_std < switch_utc(), as_dst >= switch_utc()) {
                (true, true) => chrono::LocalResult::Ambiguous(fixed(STD), fixed(DST)),
                (true, false) => chrono::LocalResult::Single(fixed(STD)),
                (false, true) => chrono::LocalResult::Single(fixed(DST)),
                (false, false) => chrono::LocalResult::None,
            }
        }

        fn offset_from_utc_date(&self, utc: &NaiveDate) -> FixedOffset {
            self.offset_from_utc_datetime(&utc.and_time(chrono::NaiveTime::MIN))
        }

        fn offset_from_utc_datetime(&self, utc: &chrono::NaiveDateTime) -> FixedOffset {
            fixed(if *utc < switch_utc() { STD } else { DST })
        }
    }

    #[test]
    fn missing_midnight_starts_the_day_at_the_first_valid_local_instant() {
        let d = NaiveDate::from_ymd_opt(2026, 9, 6).unwrap();
        let switch_ms = switch_utc().and_utc().timestamp_millis();
        let r = DayRange::in_zone(d, &MidnightDst);
        // 01:00 local (UTC-3) is the first valid instant: the switch itself.
        assert_eq!(r.start_ms, switch_ms);
        // Next midnight is 2026-09-07T00:00-03:00; the day is 23 hours long.
        assert_eq!(r.end_ms, switch_ms + 23 * 3_600_000);
        // The previous day ends where this one starts and keeps its 24 hours.
        let prev = DayRange::in_zone(d.pred_opt().unwrap(), &MidnightDst);
        assert_eq!(prev.end_ms, r.start_ms);
        assert_eq!(prev.end_ms - prev.start_ms, 24 * 3_600_000);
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

    fn poll_once(fut: &mut crate::BoxFuture<'_, ()>) -> bool {
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        fut.as_mut().poll(&mut cx).is_ready()
    }

    #[test]
    fn fake_timer_sleep_completes_only_once_the_clock_reaches_its_deadline() {
        use crate::llm::Sleeper;
        let timer = FakeTimer::new(FakeClock::new(10_000));
        let mut short = timer.sleep_ms(1_500);
        let mut long = timer.sleep_ms(60_000);
        let mut zero = timer.sleep_ms(0);
        assert!(poll_once(&mut zero), "a zero sleep is ready at once");
        assert!(!poll_once(&mut short));
        assert_eq!(timer.armed(), 2);
        timer.advance_ms(1_499);
        assert!(!poll_once(&mut short));
        timer.advance_ms(1);
        assert!(poll_once(&mut short));
        assert!(!poll_once(&mut long));
        assert_eq!(timer.armed(), 1);
        drop(long);
        assert_eq!(timer.armed(), 0, "a dropped sleep is no longer armed");
        // set_ms + fire_due wakes what is due at the new time.
        let mut next = timer.sleep_ms(500);
        timer.clock().set_ms(20_000);
        timer.fire_due();
        assert!(poll_once(&mut next));
        assert_eq!(timer.clock().now_ms(), 20_000);
    }

    #[test]
    fn system_clock_is_recent() {
        assert!(SystemClock.now_ms() > 1_700_000_000_000);
    }
}
