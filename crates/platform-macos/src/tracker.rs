//! The pure focus and session tracker. No OS calls: the sampler feeds it one
//! [`Focus`] per poll plus the lock state, idle seconds and clocks, and it
//! answers the [`PlatformEvent`]s to send. It runs in tests on any OS.
//!
//! The rules match the GNOME extension that came before it:
//!
//! * A window is hidden when its app has no bundle id (fail closed), is
//!   WorkLens itself, or is in the hidden-apps list ([`hidden_reason`]). The
//!   sampler checks this before it reads a title, so a hidden window's title
//!   never enters the process.
//! * A focus event goes out when anything but its time changed. A change of
//!   title alone (a tab switch) waits until the title has been stable for
//!   [`TITLE_DEBOUNCE_MS`] (trailing edge). Every other change goes out at once.
//! * Nothing goes out while locked. Locking forgets the last focus, so the
//!   first poll after unlock announces the focus again.
//! * The first poll announces the lock and idle states, then the focus.
//!
//! ```text
//! FOCUS:  last --(same focus)--> last
//!         last --(app, window or hidden-ness changed)--> emit
//!         last --(title only)--> pending --(stable 1 s)--> emit
//!                                 pending --(changed again)--> pending (restart)
//!   locked: no emit, last = none
//! ```

use worklens_platform::{FocusEvent, HiddenReason, PlatformEvent, SessionSignal};

/// WorkLens's own bundle id (`tauri.conf.json` `identifier`).
pub const OWN_BUNDLE_ID: &str = "com.nadelacruz.worklens";
/// A title-only change waits this long for the title to settle.
pub const TITLE_DEBOUNCE_MS: i64 = 1_000;
/// Idle threshold bounds and default, in minutes.
pub const IDLE_MINUTES_MIN: u32 = 1;
pub const IDLE_MINUTES_MAX: u32 = 30;
pub const IDLE_MINUTES_DEFAULT: u32 = 5;

/// What has the focus, after the hidden policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Focus {
    /// No app or no window has the focus.
    None,
    /// A hidden window: no identity, only the reason.
    Hidden(HiddenReason),
    /// A window that may be reported.
    Visible {
        app: String,
        title: Option<String>,
        pid: Option<u32>,
        window_id: Option<u64>,
    },
}

impl Focus {
    fn event(&self, ts_ms: i64) -> FocusEvent {
        match self {
            Self::None => FocusEvent {
                wm_class: None,
                title: None,
                pid: None,
                window_id: None,
                hidden: false,
                hidden_reason: None,
                ts_ms,
            },
            Self::Hidden(reason) => FocusEvent {
                wm_class: None,
                title: None,
                pid: None,
                window_id: None,
                hidden: true,
                hidden_reason: Some(*reason),
                ts_ms,
            },
            Self::Visible {
                app,
                title,
                pid,
                window_id,
            } => FocusEvent {
                wm_class: Some(app.clone()),
                title: title.clone(),
                pid: *pid,
                window_id: *window_id,
                hidden: false,
                hidden_reason: None,
                ts_ms,
            },
        }
    }

    /// Same app, pid and window: only the title may differ.
    fn same_window(&self, other: &Focus) -> bool {
        match (self, other) {
            (
                Self::Visible {
                    app: a,
                    pid: p,
                    window_id: w,
                    ..
                },
                Self::Visible {
                    app: b,
                    pid: q,
                    window_id: v,
                    ..
                },
            ) => a == b && p == q && w == v,
            _ => false,
        }
    }
}

/// Why an app must never be captured or reported, or `None` when it may be.
/// `own` is true for this process's pid.
pub fn hidden_reason(
    bundle_id: Option<&str>,
    own: bool,
    hidden_apps: &[String],
) -> Option<HiddenReason> {
    let Some(id) = bundle_id.map(str::trim).filter(|id| !id.is_empty()) else {
        return Some(HiddenReason::NoClass);
    };
    if own || id.eq_ignore_ascii_case(OWN_BUNDLE_ID) {
        return Some(HiddenReason::OwnApp);
    }
    if hidden_apps.iter().any(|h| h.eq_ignore_ascii_case(id)) {
        return Some(HiddenReason::HiddenApp);
    }
    None
}

/// The idle threshold in seconds, clamped to 1..=30 minutes.
pub fn idle_threshold_secs(minutes: u32) -> f64 {
    f64::from(minutes.clamp(IDLE_MINUTES_MIN, IDLE_MINUTES_MAX)) * 60.0
}

/// One poll's input.
#[derive(Debug, Clone, PartialEq)]
pub struct Poll {
    /// `None` when the focus cannot be read (no Accessibility permission):
    /// no focus event is sent.
    pub focus: Option<Focus>,
    pub locked: bool,
    /// Seconds since the last user input.
    pub idle_secs: f64,
    pub idle_minutes: u32,
    /// Milliseconds since the Unix epoch.
    pub wall_ms: i64,
}

/// The tracker's state between polls.
#[derive(Debug, Default)]
pub struct Tracker {
    started: bool,
    locked: bool,
    idle: bool,
    last: Option<Focus>,
    pending: Option<(Focus, i64)>,
}

impl Tracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forgets the last focus, so the next poll announces it again (after a
    /// wake). Sleep and wake come from IOKit, not from polls.
    pub fn forget_focus(&mut self) {
        self.last = None;
        self.pending = None;
    }

    /// The events this poll causes, in order: lock, idle, then focus.
    pub fn poll(&mut self, p: &Poll) -> Vec<PlatformEvent> {
        let mut out = Vec::new();

        let idle = p.idle_secs >= idle_threshold_secs(p.idle_minutes);
        if !self.started {
            self.started = true;
            self.locked = p.locked;
            self.idle = idle;
            out.push(PlatformEvent::Session(if p.locked {
                SessionSignal::Locked
            } else {
                SessionSignal::Unlocked
            }));
            out.push(PlatformEvent::Session(if idle {
                SessionSignal::Idle
            } else {
                SessionSignal::Active
            }));
        } else {
            if p.locked != self.locked {
                self.locked = p.locked;
                out.push(PlatformEvent::Session(if p.locked {
                    SessionSignal::Locked
                } else {
                    SessionSignal::Unlocked
                }));
            }
            if idle != self.idle {
                self.idle = idle;
                out.push(PlatformEvent::Session(if idle {
                    SessionSignal::Idle
                } else {
                    SessionSignal::Active
                }));
            }
        }

        if self.locked {
            self.last = None;
            self.pending = None;
            return out;
        }
        if let Some(focus) = &p.focus
            && let Some(event) = self.focus(focus, p.wall_ms)
        {
            out.push(PlatformEvent::Focus(event));
        }
        out
    }

    fn focus(&mut self, focus: &Focus, now: i64) -> Option<FocusEvent> {
        if self.last.as_ref() == Some(focus) {
            self.pending = None;
            return None;
        }
        let title_only = self.last.as_ref().is_some_and(|l| l.same_window(focus));
        if !title_only {
            return Some(self.emit(focus, now));
        }
        match &self.pending {
            Some((f, since)) if f == focus => {
                if now - since >= TITLE_DEBOUNCE_MS {
                    Some(self.emit(focus, now))
                } else {
                    None
                }
            }
            _ => {
                self.pending = Some((focus.clone(), now));
                None
            }
        }
    }

    fn emit(&mut self, focus: &Focus, now: i64) -> FocusEvent {
        self.pending = None;
        self.last = Some(focus.clone());
        focus.event(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visible(app: &str, title: &str, window: u64) -> Focus {
        Focus::Visible {
            app: app.into(),
            title: Some(title.into()),
            pid: Some(42),
            window_id: Some(window),
        }
    }

    fn poll(focus: Option<Focus>, t: i64) -> Poll {
        Poll {
            focus,
            locked: false,
            idle_secs: 0.0,
            idle_minutes: 5,
            wall_ms: t,
        }
    }

    fn focus_events(events: &[PlatformEvent]) -> Vec<FocusEvent> {
        events
            .iter()
            .filter_map(|e| match e {
                PlatformEvent::Focus(f) => Some(f.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn hidden_reasons_fail_closed_and_own_app_wins() {
        let hidden = vec!["com.apple.Notes".to_owned()];
        assert_eq!(
            hidden_reason(None, false, &hidden),
            Some(HiddenReason::NoClass)
        );
        assert_eq!(
            hidden_reason(Some(" "), false, &hidden),
            Some(HiddenReason::NoClass)
        );
        assert_eq!(
            hidden_reason(Some(OWN_BUNDLE_ID), false, &hidden),
            Some(HiddenReason::OwnApp)
        );
        assert_eq!(
            hidden_reason(Some("com.apple.Notes"), true, &hidden),
            Some(HiddenReason::OwnApp)
        );
        assert_eq!(
            hidden_reason(Some("com.apple.notes"), false, &hidden),
            Some(HiddenReason::HiddenApp)
        );
        assert_eq!(
            hidden_reason(Some("com.apple.Terminal"), false, &hidden),
            None
        );
    }

    #[test]
    fn the_first_poll_announces_lock_idle_then_focus() {
        let mut t = Tracker::new();
        let out = t.poll(&poll(Some(visible("a", "x", 1)), 0));
        assert_eq!(out[0], PlatformEvent::Session(SessionSignal::Unlocked));
        assert_eq!(out[1], PlatformEvent::Session(SessionSignal::Active));
        assert!(matches!(out[2], PlatformEvent::Focus(_)));
        assert_eq!(out.len(), 3);
    }

    #[test]
    fn a_repeat_sends_nothing_and_a_new_window_goes_out_at_once() {
        let mut t = Tracker::new();
        t.poll(&poll(Some(visible("a", "x", 1)), 0));
        assert!(t.poll(&poll(Some(visible("a", "x", 1)), 150)).is_empty());
        let out = focus_events(&t.poll(&poll(Some(visible("a", "x", 2)), 300)));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].window_id, Some(2));
        assert_eq!(out[0].ts_ms, 300);
        let out = focus_events(&t.poll(&poll(Some(visible("b", "y", 3)), 450)));
        assert_eq!(out[0].wm_class.as_deref(), Some("b"));
    }

    #[test]
    fn a_title_change_waits_for_a_stable_title() {
        let mut t = Tracker::new();
        t.poll(&poll(Some(visible("a", "x", 1)), 0));
        assert!(t.poll(&poll(Some(visible("a", "y", 1)), 100)).is_empty());
        assert!(t.poll(&poll(Some(visible("a", "y", 1)), 900)).is_empty());
        // Changed again: the wait starts over.
        assert!(t.poll(&poll(Some(visible("a", "z", 1)), 1_000)).is_empty());
        assert!(t.poll(&poll(Some(visible("a", "z", 1)), 1_900)).is_empty());
        let out = focus_events(&t.poll(&poll(Some(visible("a", "z", 1)), 2_000)));
        assert_eq!(out[0].title.as_deref(), Some("z"));
        assert!(t.poll(&poll(Some(visible("a", "z", 1)), 3_500)).is_empty());
    }

    #[test]
    fn a_title_that_returns_cancels_the_pending_change() {
        let mut t = Tracker::new();
        t.poll(&poll(Some(visible("a", "x", 1)), 0));
        assert!(t.poll(&poll(Some(visible("a", "y", 1)), 100)).is_empty());
        assert!(t.poll(&poll(Some(visible("a", "x", 1)), 200)).is_empty());
        assert!(t.poll(&poll(Some(visible("a", "x", 1)), 2_000)).is_empty());
    }

    #[test]
    fn hidden_and_no_focus_carry_no_identity() {
        let mut t = Tracker::new();
        let out = focus_events(&t.poll(&poll(Some(Focus::Hidden(HiddenReason::HiddenApp)), 0)));
        let e = &out[0];
        assert!(e.hidden && e.wm_class.is_none() && e.title.is_none() && e.pid.is_none());
        assert_eq!(e.hidden_reason, Some(HiddenReason::HiddenApp));
        let out = focus_events(&t.poll(&poll(Some(Focus::None), 10)));
        assert!(!out[0].hidden && out[0].wm_class.is_none() && out[0].window_id.is_none());
    }

    #[test]
    fn a_hidden_window_after_a_visible_one_goes_out_at_once() {
        let mut t = Tracker::new();
        t.poll(&poll(Some(visible("a", "x", 1)), 0));
        let out = focus_events(&t.poll(&poll(Some(Focus::Hidden(HiddenReason::OwnApp)), 10)));
        assert!(out[0].hidden);
    }

    #[test]
    fn nothing_goes_out_while_locked_and_unlock_announces_the_focus_again() {
        let mut t = Tracker::new();
        t.poll(&poll(Some(visible("a", "x", 1)), 0));
        let mut locked = poll(Some(visible("a", "x", 1)), 100);
        locked.locked = true;
        assert_eq!(
            t.poll(&locked),
            vec![PlatformEvent::Session(SessionSignal::Locked)]
        );
        locked.focus = Some(visible("b", "y", 2));
        locked.wall_ms = 200;
        assert!(t.poll(&locked).is_empty());
        let out = t.poll(&poll(Some(visible("a", "x", 1)), 300));
        assert_eq!(out[0], PlatformEvent::Session(SessionSignal::Unlocked));
        assert_eq!(focus_events(&out).len(), 1, "focus re-announced");
    }

    #[test]
    fn no_permission_sends_no_focus_but_still_session_signals() {
        let mut t = Tracker::new();
        let out = t.poll(&poll(None, 0));
        assert_eq!(out.len(), 2);
        assert!(focus_events(&out).is_empty());
    }

    #[test]
    fn idle_follows_the_clamped_threshold() {
        let mut t = Tracker::new();
        t.poll(&poll(None, 0));
        let mut p = poll(None, 100);
        p.idle_minutes = 0; // clamped to 1 minute
        p.idle_secs = 59.0;
        assert!(t.poll(&p).is_empty());
        p.idle_secs = 60.0;
        assert_eq!(
            t.poll(&p),
            vec![PlatformEvent::Session(SessionSignal::Idle)]
        );
        assert!(t.poll(&p).is_empty());
        p.idle_secs = 0.5;
        assert_eq!(
            t.poll(&p),
            vec![PlatformEvent::Session(SessionSignal::Active)]
        );
    }

    #[test]
    fn forgetting_the_focus_announces_it_again() {
        let mut t = Tracker::new();
        t.poll(&poll(Some(visible("a", "x", 1)), 0));
        assert!(t.poll(&poll(Some(visible("a", "x", 1)), 100)).is_empty());
        t.forget_focus();
        assert_eq!(
            focus_events(&t.poll(&poll(Some(visible("a", "x", 1)), 200))).len(),
            1
        );
    }
}
