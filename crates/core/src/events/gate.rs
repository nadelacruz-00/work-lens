//! The fresh-event browser gate (spec D9, async ordering 4a).
//!
//! Browsers share one app id across profiles and titles collide across
//! profiles, so a focused browser window is denied until proven work: the gate
//! allows it only when an approved work profile's **focus** event with
//! `ts ≥ shell.ts − SKEW_MS` and a matching sanitised title arrives no later
//! than `shell.ts + WAIT_MS`. Older events are never consulted, so a personal
//! window cannot ride an earlier work event. Non-browser windows are allowed
//! unless hidden; hidden and WorkLens's own windows are always denied, and no
//! browser event can change the decision for a non-browser window (spec T2).
//!
//! # Driving the gate (Task 4 `CapturePolicy`, Task 6 `Session`)
//!
//! Everything runs under the session mutex; the gate never sleeps or polls.
//!
//! 1. On every shell focus call [`Gate::decide`]. Act on the answer:
//!    * [`GateDecision::Allow`] → write the row with
//!      [`GateDecision::shell_row`] and hand the decision to the capture
//!      policy (first capture after the settle delay; periodic captures only
//!      while [`GateDecision::periodic_allowed`]).
//!    * [`GateDecision::Deny`] → write the hidden row from `shell_row` (its
//!      `hidden_reason` is the deny reason, the title is dropped); no capture.
//!    * [`GateDecision::Wait`] → write nothing yet (`shell_row` is `None`; the
//!      row keeps the focus timestamp when written later) and arm one timer
//!      for `until_ms`, owned by the pending focus.
//! 2. For every browser event, ingest it with `EventLog::on_browser`; when
//!    `BrowserOutcome::for_gate` holds, call [`Gate::on_browser_event`]. A
//!    `Some(decision)` is a change for the current focus — a pending wait
//!    resolved to Allow, or `Allow { periodic_allowed: false }` after the
//!    allowing profile blurred — and is acted on as in step 1 (rows are
//!    written once per focus; a later change only updates the capture policy).
//! 3. When the timer fires, call [`Gate::decide`] again with the same focus;
//!    at or after `until_ms` it never returns `Wait`, so a timer fires at most
//!    once per focus. A new focus replaces the pending one (cancel its timer).
//!
//! A periodic tick re-checks [`Gate::periodic_allowed`] under the lock.

use std::collections::VecDeque;
use std::sync::Arc;

use super::browser::{BrowserEvent, BrowserKind};
use super::{HiddenReason, MAX_TITLE_BYTES, OWN_APP_ID, ShellFocus};
use crate::rules::browser_title::{is_browser, sanitize_title_pattern};
use crate::time::{Clock, Millis};

/// Clock-skew allowance: an event may be this much older than the focus.
pub const SKEW_MS: Millis = 100;
/// How long the gate waits for a qualifying event after the shell focus.
pub const WAIT_MS: Millis = 500;
/// Titles are compared on up to this many characters.
const MATCH_CHARS: usize = MAX_TITLE_BYTES;
/// Bound on the in-memory buffer of recent browser events.
const MAX_RECENT: usize = 1024;

/// The gate's answer for the focused window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateDecision {
    /// Capture this window. `periodic_allowed` turns false once the allowing
    /// profile reports a blur; the first capture may still have been taken.
    Allow { periodic_allowed: bool },
    /// Never capture; store the shell row hidden with `reason`.
    Deny { reason: HiddenReason },
    /// No answer yet; decide again at `until_ms` unless an event resolves it.
    Wait { until_ms: Millis },
}

impl GateDecision {
    /// Periodic captures may run for the focused window.
    pub fn periodic_allowed(&self) -> bool {
        matches!(
            self,
            Self::Allow {
                periodic_allowed: true
            }
        )
    }

    /// The focus to hand to `EventLog::on_shell_focus`: unchanged on Allow,
    /// hidden with the deny reason on Deny (the log drops its title), and
    /// `None` while waiting.
    pub fn shell_row(&self, shell: &ShellFocus) -> Option<ShellFocus> {
        match *self {
            Self::Allow { .. } => Some(shell.clone()),
            Self::Deny { reason } => Some(ShellFocus {
                hidden: true,
                hidden_reason: Some(reason),
                ..shell.clone()
            }),
            Self::Wait { .. } => None,
        }
    }
}

#[derive(Debug, Clone)]
enum State {
    Pending {
        until_ms: Millis,
    },
    Allowed {
        /// Profile and timestamp of the focus event that allowed a browser
        /// window; `None` for windows that needed no event.
        by: Option<(String, Millis)>,
        periodic: bool,
    },
    Denied(HiddenReason),
}

impl State {
    fn decision(&self) -> GateDecision {
        match self {
            Self::Pending { until_ms } => GateDecision::Wait {
                until_ms: *until_ms,
            },
            Self::Allowed { periodic, .. } => GateDecision::Allow {
                periodic_allowed: *periodic,
            },
            Self::Denied(reason) => GateDecision::Deny { reason: *reason },
        }
    }
}

struct Current {
    shell: ShellFocus,
    state: State,
}

/// A fresh, approved browser event as the gate remembers it.
struct Recent {
    profile: String,
    kind: BrowserKind,
    title: Option<String>,
    ts_ms: Millis,
    arrived_ms: Millis,
    seq: u64,
}

/// Decides, per shell focus, whether the focused window may be captured.
pub struct Gate {
    clock: Arc<dyn Clock>,
    current: Option<Current>,
    recent: VecDeque<Recent>,
    seq: u64,
}

impl Gate {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            current: None,
            recent: VecDeque::new(),
            seq: 0,
        }
    }

    /// Decide for `shell`. Calling again with the same focus returns the
    /// settled decision, or resolves a pending wait: at or after its
    /// `until_ms` the answer is Allow or Deny, never Wait. `helper_connected`
    /// is whether any native host is connected on the IPC socket; with none, a
    /// browser window without a buffered match is denied at once as
    /// `helper_offline`, otherwise as `no_work_signal` after the wait.
    pub fn decide(&mut self, shell: &ShellFocus, helper_connected: bool) -> GateDecision {
        let same = self.current.as_ref().is_some_and(|c| c.shell == *shell);
        if !same {
            let class = shell
                .wm_class
                .as_deref()
                .map(str::trim)
                .filter(|c| !c.is_empty());
            let state = if class == Some(OWN_APP_ID) {
                State::Denied(HiddenReason::SelfApp)
            } else if shell.hidden {
                State::Denied(shell.hidden_reason.unwrap_or(HiddenReason::HiddenApp))
            } else if !class.is_some_and(is_browser) {
                State::Allowed {
                    by: None,
                    periodic: true,
                }
            } else {
                State::Pending {
                    until_ms: shell.ts_ms.saturating_add(WAIT_MS),
                }
            };
            self.current = Some(Current {
                shell: shell.clone(),
                state,
            });
        }
        self.resolve(Some(helper_connected))
    }

    /// Re-evaluate a pending focus. `helper_connected` is `None` when called
    /// on event arrival (the helper is evidently connected, and an expired
    /// wait is left for `decide` to settle).
    fn resolve(&mut self, helper_connected: Option<bool>) -> GateDecision {
        let now = self.clock.now_ms();
        let Some(c) = &self.current else {
            // Unreachable through the public API: decide sets a focus first.
            return GateDecision::Deny {
                reason: HiddenReason::NoWorkSignal,
            };
        };
        let State::Pending { until_ms } = c.state else {
            return c.state.decision();
        };
        let next = if let Some(by) = self.find_match(&c.shell, until_ms) {
            State::Allowed {
                by: Some(by),
                periodic: true,
            }
        } else if helper_connected == Some(false) {
            State::Denied(HiddenReason::HelperOffline)
        } else if helper_connected.is_some() && now >= until_ms {
            State::Denied(HiddenReason::NoWorkSignal)
        } else {
            return GateDecision::Wait { until_ms };
        };
        let d = next.decision();
        if let Some(c) = &mut self.current {
            c.state = next;
        }
        d
    }

    /// The approved profile whose latest event inside the window is a focus
    /// with a title matching the focused browser window.
    fn find_match(&self, shell: &ShellFocus, until_ms: Millis) -> Option<(String, Millis)> {
        let app = shell.wm_class.as_deref().unwrap_or_default().trim();
        let want =
            sanitize_title_pattern(app, shell.title.as_deref().unwrap_or_default(), MATCH_CHARS);
        if want.is_empty() {
            return None;
        }
        let from = shell.ts_ms.saturating_sub(SKEW_MS);
        let mut latest: Vec<&Recent> = Vec::new();
        for r in self
            .recent
            .iter()
            .filter(|r| r.ts_ms >= from && r.arrived_ms <= until_ms)
        {
            match latest.iter_mut().find(|l| l.profile == r.profile) {
                Some(l) if (r.ts_ms, r.seq) > (l.ts_ms, l.seq) => *l = r,
                Some(_) => {}
                None => latest.push(r),
            }
        }
        latest
            .into_iter()
            .filter(|r| r.kind == BrowserKind::Focus)
            .filter(|r| {
                // The extension's tab title is compared as-is (trimmed and cut
                // like the shell side, with no suffix stripping).
                let got =
                    sanitize_title_pattern("", r.title.as_deref().unwrap_or_default(), MATCH_CHARS);
                !got.is_empty() && got == want
            })
            .max_by_key(|r| (r.ts_ms, r.seq))
            .map(|r| (r.profile.clone(), r.ts_ms))
    }

    /// Feed a fresh, approved event (the caller checks
    /// `BrowserOutcome::for_gate`; unapproved, profileless and stale events are
    /// ignored here too). Returns the new decision for the current focus when
    /// it changed: a pending wait resolved to Allow (only if the event arrives
    /// by `until_ms`), or periodic capture stopped by a blur from the profile
    /// that allowed the window.
    pub fn on_browser_event(&mut self, ev: &BrowserEvent) -> Option<GateDecision> {
        let now = self.clock.now_ms();
        let profile = ev.profile.trim();
        if !ev.token_ok || profile.is_empty() || ev.is_stale(now) {
            return None;
        }
        self.seq += 1;
        self.recent.push_back(Recent {
            profile: profile.to_owned(),
            kind: ev.kind,
            title: ev.title.clone(),
            ts_ms: ev.ts_ms,
            arrived_ms: now,
            seq: self.seq,
        });
        let horizon = now.saturating_sub(super::browser::STALE_MS);
        self.recent.retain(|r| r.ts_ms >= horizon);
        while self.recent.len() > MAX_RECENT {
            self.recent.pop_front();
        }

        let state = self.current.as_ref().map(|c| c.state.clone())?;
        match state {
            State::Pending { .. } => {
                let d = self.resolve(None);
                matches!(d, GateDecision::Allow { .. }).then_some(d)
            }
            State::Allowed {
                by: Some((p, since)),
                periodic: true,
            } if ev.kind == BrowserKind::Blur && p == profile && ev.ts_ms >= since => {
                let c = self.current.as_mut()?;
                c.state = State::Allowed {
                    by: Some((p, since)),
                    periodic: false,
                };
                Some(c.state.decision())
            }
            _ => None,
        }
    }

    /// The decision for the current focus, if any.
    pub fn current(&self) -> Option<GateDecision> {
        self.current.as_ref().map(|c| c.state.decision())
    }

    /// Periodic captures may run for the current focus.
    pub fn periodic_allowed(&self) -> bool {
        self.current().is_some_and(|d| d.periodic_allowed())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::browser::{BrowserKind, BrowserOutcome};
    use crate::events::{EventLog, OWN_APP_ID};
    use crate::store::Store;
    use crate::time::FakeClock;

    const T0: Millis = 1_800_000_000_000;
    const WORK: &str = "Work";

    /// Session-shaped driver: every shell focus goes through the gate, rows are
    /// written only once the gate has decided, browser events go through
    /// ingest first and reach the gate only when ingest says so.
    struct H {
        store: Store,
        log: EventLog,
        gate: Gate,
        clock: FakeClock,
        connected: bool,
        focused: Option<ShellFocus>,
        written: bool,
        /// (window id, decision) for every decision the session acted on.
        decisions: Vec<(Option<u64>, GateDecision)>,
    }

    impl H {
        fn new() -> Self {
            let clock = FakeClock::new(T0 - 60_000);
            let store = Store::open_in_memory().unwrap();
            Self {
                log: EventLog::new(Arc::new(clock.clone())),
                gate: Gate::new(Arc::new(clock.clone())),
                store,
                clock,
                connected: true,
                focused: None,
                written: false,
                decisions: Vec::new(),
            }
        }

        /// Deliver a shell focus at `arrive` (≥ its ts).
        fn shell_at(&mut self, f: ShellFocus, arrive: Millis) -> GateDecision {
            self.clock.set_ms(arrive);
            self.focused = Some(f.clone());
            self.written = false;
            let d = self.gate.decide(&f, self.connected);
            self.act(d);
            d
        }

        fn shell(&mut self, f: ShellFocus) -> GateDecision {
            let at = f.ts_ms + 1;
            self.shell_at(f, at)
        }

        /// Deliver a browser event at `arrive` through ingest, then the gate.
        fn browser(&mut self, ev: BrowserEvent, arrive: Millis) -> Option<GateDecision> {
            self.clock.set_ms(arrive);
            let out = self.log.on_browser(&self.store, &ev).unwrap();
            if !out.for_gate() {
                return None;
            }
            let d = self.gate.on_browser_event(&ev);
            if let Some(d) = d {
                self.act(d);
            }
            d
        }

        /// The session's timer fired at `until_ms`: decide again.
        fn expire(&mut self) -> GateDecision {
            let Some((_, GateDecision::Wait { until_ms })) = self.decisions.last().copied() else {
                panic!("not waiting: {:?}", self.decisions.last());
            };
            self.clock.set_ms(until_ms);
            let f = self.focused.clone().unwrap();
            let d = self.gate.decide(&f, self.connected);
            self.act(d);
            d
        }

        fn act(&mut self, d: GateDecision) {
            let f = self.focused.clone().unwrap();
            self.decisions.push((f.window_id, d));
            if self.written {
                return;
            }
            if let Some(row) = d.shell_row(&f) {
                self.log.on_shell_focus(&self.store, &row).unwrap();
                self.written = true;
            }
        }

        /// Capture-authorising decisions for a window.
        fn allows(&self, window: u64) -> usize {
            self.decisions
                .iter()
                .filter(|(w, d)| *w == Some(window) && matches!(d, GateDecision::Allow { .. }))
                .count()
        }

        /// (hidden, hidden_reason, title) of the shell row opened at `ts`.
        fn shell_row(&self, ts: Millis) -> (i64, Option<String>, Option<String>) {
            self.store
                .conn()
                .query_row(
                    "SELECT hidden, hidden_reason, title FROM events
                     WHERE source = 'shell' AND started_at = ?1",
                    [ts],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap()
        }

        fn assert_privacy(&self) {
            let n: i64 = self
                .store
                .conn()
                .query_row(
                    "SELECT count(*) FROM events WHERE hidden = 1 AND (title IS NOT NULL OR url IS NOT NULL)",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 0, "privacy invariant");
        }
    }

    fn win(class: &str, title: &str, id: u64, ts: Millis) -> ShellFocus {
        ShellFocus {
            wm_class: Some(class.into()),
            title: Some(title.into()),
            window_id: Some(id),
            hidden: false,
            hidden_reason: None,
            ts_ms: ts,
        }
    }

    fn firefox(title: &str, id: u64, ts: Millis) -> ShellFocus {
        win("firefox", &format!("{title} — Mozilla Firefox"), id, ts)
    }

    fn focus_ev(profile: &str, title: &str, ts: Millis) -> BrowserEvent {
        BrowserEvent {
            profile: profile.into(),
            token_ok: true,
            kind: BrowserKind::Focus,
            url: Some("https://example.test/x?secret=1".into()),
            title: Some(title.into()),
            ts_ms: ts,
        }
    }

    fn blur_ev(profile: &str, ts: Millis) -> BrowserEvent {
        BrowserEvent {
            profile: profile.into(),
            token_ok: true,
            kind: BrowserKind::Blur,
            url: None,
            title: None,
            ts_ms: ts,
        }
    }

    const WORK_WIN: u64 = 1;
    const PERSONAL_WIN: u64 = 2;

    /// A work "New Tab" window, allowed by its own focus event at +80 ms.
    fn work_new_tab_allowed(h: &mut H, at: Millis) {
        h.shell(firefox("New Tab", WORK_WIN, at));
        h.browser(focus_ev(WORK, "New Tab", at + 80), at + 80);
        assert_eq!(h.allows(WORK_WIN), 1, "{:?}", h.decisions);
    }

    // ---- 4a: personal window right after a work window, both orders ----

    #[test]
    fn order1_blur_at_120ms_personal_window_is_never_allowed() {
        let mut h = H::new();
        work_new_tab_allowed(&mut h, T0 - 3_000);
        let d = h.shell(firefox("New Tab", PERSONAL_WIN, T0));
        assert_eq!(d, GateDecision::Wait { until_ms: T0 + 500 });
        assert_eq!(h.browser(blur_ev(WORK, T0 + 120), T0 + 120), None);
        assert_eq!(
            h.expire(),
            GateDecision::Deny {
                reason: HiddenReason::NoWorkSignal
            }
        );
        assert_eq!(h.allows(PERSONAL_WIN), 0, "{:?}", h.decisions);
        assert_eq!(h.shell_row(T0), (1, Some("no_work_signal".into()), None));
        h.assert_privacy();
    }

    #[test]
    fn order2_blur_at_5ms_personal_window_is_never_allowed() {
        // Blur delivered after the focus decision, and before it (fast host).
        for blur_first in [false, true] {
            let mut h = H::new();
            work_new_tab_allowed(&mut h, T0 - 3_000);
            if blur_first {
                h.browser(blur_ev(WORK, T0 + 5), T0 + 5);
                h.shell_at(firefox("New Tab", PERSONAL_WIN, T0), T0 + 6);
            } else {
                h.shell(firefox("New Tab", PERSONAL_WIN, T0));
                h.browser(blur_ev(WORK, T0 + 5), T0 + 5);
            }
            h.expire();
            assert_eq!(h.allows(PERSONAL_WIN), 0, "{:?}", h.decisions);
            assert_eq!(h.shell_row(T0).1.as_deref(), Some("no_work_signal"));
            h.assert_privacy();
        }
    }

    #[test]
    fn title_collision_old_work_event_never_authorises_a_personal_window() {
        let mut h = H::new();
        work_new_tab_allowed(&mut h, T0 - 2_000);
        // No blur ever arrives; the work event is older than T0 - 100 ms.
        h.shell(firefox("New Tab", PERSONAL_WIN, T0));
        h.expire();
        assert_eq!(h.allows(PERSONAL_WIN), 0);
        assert_eq!(h.shell_row(T0), (1, Some("no_work_signal".into()), None));
        h.assert_privacy();
    }

    #[test]
    fn skew_of_101ms_is_denied_in_both_delivery_orders() {
        for event_first in [true, false] {
            let mut h = H::new();
            let ev = focus_ev(WORK, "Gmail", T0 - 101);
            if event_first {
                h.browser(ev, T0 - 101);
                h.shell(firefox("Gmail", WORK_WIN, T0));
            } else {
                h.shell(firefox("Gmail", WORK_WIN, T0));
                h.browser(ev, T0 + 50);
            }
            h.expire();
            assert_eq!(h.allows(WORK_WIN), 0, "{:?}", h.decisions);
            h.assert_privacy();
        }
    }

    #[test]
    fn helper_absent_denies_at_once_as_helper_offline() {
        let mut h = H::new();
        h.connected = false;
        let d = h.shell(firefox("Gmail", WORK_WIN, T0));
        assert_eq!(
            d,
            GateDecision::Deny {
                reason: HiddenReason::HelperOffline
            }
        );
        assert_eq!(h.shell_row(T0), (1, Some("helper_offline".into()), None));
        h.assert_privacy();
    }

    #[test]
    fn connected_helper_without_an_event_is_no_work_signal_and_late_events_do_not_count() {
        let mut h = H::new();
        h.shell(firefox("Gmail", WORK_WIN, T0));
        // Still waiting just before the deadline.
        h.clock.set_ms(T0 + 499);
        let f = h.focused.clone().unwrap();
        assert_eq!(
            h.gate.decide(&f, true),
            GateDecision::Wait { until_ms: T0 + 500 }
        );
        // A matching event arriving 1 ms after the deadline is late (R18).
        assert_eq!(h.browser(focus_ev(WORK, "Gmail", T0 + 60), T0 + 501), None);
        h.clock.set_ms(T0 + 501);
        let d = h.gate.decide(&f, true);
        h.act(d);
        assert_eq!(
            d,
            GateDecision::Deny {
                reason: HiddenReason::NoWorkSignal
            }
        );
        assert_eq!(h.allows(WORK_WIN), 0);
        h.assert_privacy();
    }

    #[test]
    fn stale_event_is_ignored_by_ingest_and_by_the_gate() {
        let mut h = H::new();
        let old = T0 - 11 * 60_000;
        let ev = focus_ev(WORK, "Gmail", old + 50);
        // Ingest stores it but does not hand it on.
        h.clock.set_ms(T0);
        let out = h.log.on_browser(&h.store, &ev).unwrap();
        assert!(matches!(
            out,
            BrowserOutcome::Stored {
                for_gate: false,
                ..
            }
        ));
        // Even if a caller hands it on, the gate ignores it.
        assert_eq!(h.gate.on_browser_event(&ev), None);
        // A shell focus from the same (old) instant, delivered now.
        h.shell_at(firefox("Gmail", WORK_WIN, old), T0);
        if matches!(h.decisions.last(), Some((_, GateDecision::Wait { .. }))) {
            h.expire();
        }
        assert_eq!(h.allows(WORK_WIN), 0, "{:?}", h.decisions);
        h.assert_privacy();
    }

    #[test]
    fn forged_event_cannot_allow_a_hidden_or_own_non_browser_window() {
        let mut h = H::new();
        let mut vault = win("keepassxc", "Vault", 7, T0);
        vault.hidden = true;
        vault.hidden_reason = Some(HiddenReason::HiddenApp);
        let d = h.shell(vault);
        assert_eq!(
            d,
            GateDecision::Deny {
                reason: HiddenReason::HiddenApp
            }
        );
        assert_eq!(h.browser(focus_ev(WORK, "Vault", T0 + 80), T0 + 80), None);
        assert_eq!(h.allows(7), 0);
        assert_eq!(h.gate.current(), Some(d));

        let own = win(OWN_APP_ID, "WorkLens", 8, T0 + 1_000);
        assert_eq!(
            h.shell(own),
            GateDecision::Deny {
                reason: HiddenReason::SelfApp
            }
        );
        assert_eq!(
            h.browser(focus_ev(WORK, "WorkLens", T0 + 1_050), T0 + 1_050),
            None
        );
        assert_eq!(h.allows(8), 0);
        h.assert_privacy();
    }

    #[test]
    fn unapproved_profile_event_cannot_allow() {
        let mut h = H::new();
        h.shell(firefox("Bank", WORK_WIN, T0));
        let mut ev = focus_ev("Personal", "Bank", T0 + 80);
        ev.token_ok = false;
        assert_eq!(h.browser(ev.clone(), T0 + 80), None);
        // Handed straight to the gate, it is still ignored.
        assert_eq!(h.gate.on_browser_event(&ev), None);
        h.expire();
        assert_eq!(h.allows(WORK_WIN), 0);
        h.assert_privacy();
    }

    #[test]
    fn title_mismatch_and_empty_titles_are_denied() {
        for (shell_title, ev_title) in [("Gmail — Mozilla Firefox", "Inbox"), ("", "")] {
            let mut h = H::new();
            h.shell(win("firefox", shell_title, WORK_WIN, T0));
            h.browser(focus_ev(WORK, ev_title, T0 + 80), T0 + 80);
            h.expire();
            assert_eq!(h.allows(WORK_WIN), 0, "{shell_title:?}");
            h.assert_privacy();
        }
    }

    // ---- positive path ----

    #[test]
    fn work_focus_event_at_80ms_allows_the_work_window() {
        let mut h = H::new();
        let d = h.shell(firefox("Gmail", WORK_WIN, T0));
        assert_eq!(d, GateDecision::Wait { until_ms: T0 + 500 });
        // Re-deciding before the deadline keeps waiting with the same deadline.
        h.clock.set_ms(T0 + 40);
        let f = h.focused.clone().unwrap();
        assert_eq!(
            h.gate.decide(&f, true),
            GateDecision::Wait { until_ms: T0 + 500 }
        );
        let d = h.browser(focus_ev(WORK, "Gmail", T0 + 80), T0 + 80);
        assert_eq!(
            d,
            Some(GateDecision::Allow {
                periodic_allowed: true
            })
        );
        assert!(h.gate.periodic_allowed());
        assert_eq!(h.allows(WORK_WIN), 1);
        assert_eq!(
            h.shell_row(T0),
            (0, None, Some("Gmail — Mozilla Firefox".into()))
        );
        // Re-deciding the same focus returns the settled answer.
        assert_eq!(
            h.gate.decide(&f, true),
            GateDecision::Allow {
                periodic_allowed: true
            }
        );
        h.assert_privacy();
    }

    #[test]
    fn event_buffered_before_the_shell_focus_allows_at_once() {
        let mut h = H::new();
        h.browser(focus_ev(WORK, "Gmail", T0 + 30), T0 + 30);
        let d = h.shell_at(firefox("Gmail", WORK_WIN, T0), T0 + 31);
        assert_eq!(
            d,
            GateDecision::Allow {
                periodic_allowed: true
            }
        );
        h.assert_privacy();
    }

    #[test]
    fn skew_of_100ms_is_allowed_in_both_delivery_orders() {
        for event_first in [true, false] {
            let mut h = H::new();
            let ev = focus_ev(WORK, "Gmail", T0 - 100);
            if event_first {
                h.browser(ev, T0 - 100);
                h.shell(firefox("Gmail", WORK_WIN, T0));
            } else {
                h.shell(firefox("Gmail", WORK_WIN, T0));
                h.browser(ev, T0 + 50);
            }
            assert_eq!(h.allows(WORK_WIN), 1, "{:?}", h.decisions);
            h.assert_privacy();
        }
    }

    #[test]
    fn event_arriving_exactly_at_the_deadline_still_counts() {
        let mut h = H::new();
        h.shell(firefox("Gmail", WORK_WIN, T0));
        h.browser(focus_ev(WORK, "Gmail", T0 + 20), T0 + 500);
        assert_eq!(h.allows(WORK_WIN), 1, "{:?}", h.decisions);
        h.assert_privacy();
    }

    #[test]
    fn blur_from_the_allowing_profile_stops_periodic_capture() {
        let mut h = H::new();
        work_new_tab_allowed(&mut h, T0);
        // A blur from another profile changes nothing.
        assert_eq!(h.browser(blur_ev("Other", T0 + 1_000), T0 + 1_000), None);
        assert!(h.gate.periodic_allowed());
        // A blur older than the allowing event is reordered noise.
        assert_eq!(h.gate.on_browser_event(&blur_ev(WORK, T0 + 79)), None);
        assert!(h.gate.periodic_allowed());
        let d = h.browser(blur_ev(WORK, T0 + 2_000), T0 + 2_000);
        assert_eq!(
            d,
            Some(GateDecision::Allow {
                periodic_allowed: false
            })
        );
        assert!(!h.gate.periodic_allowed());
        let f = h.focused.clone().unwrap();
        assert_eq!(
            h.gate.decide(&f, true),
            GateDecision::Allow {
                periodic_allowed: false
            }
        );
        // A later matching focus does not re-enable it for this focus.
        assert_eq!(
            h.browser(focus_ev(WORK, "New Tab", T0 + 3_000), T0 + 3_000),
            None
        );
        assert!(!h.gate.periodic_allowed());
        h.assert_privacy();
    }

    #[test]
    fn latest_event_per_profile_wins_inside_the_window() {
        // Work focused "Gmail" then blurred, both after the shell focus:
        // the profile's latest word is the blur, so nothing matches.
        let mut h = H::new();
        h.browser(focus_ev(WORK, "Gmail", T0 - 50), T0 - 50);
        h.browser(blur_ev(WORK, T0 - 10), T0 - 10);
        h.shell(firefox("Gmail", WORK_WIN, T0));
        h.expire();
        assert_eq!(h.allows(WORK_WIN), 0, "{:?}", h.decisions);
        h.assert_privacy();
    }

    #[test]
    fn chromium_family_and_zen_titles_match_after_suffix_stripping() {
        for (class, title) in [
            ("google-chrome", "Gmail - Google Chrome"),
            ("chromium", "Gmail - Chromium"),
            ("brave-browser", "Gmail - Brave"),
            ("app.zen_browser.zen", "Gmail — Zen Browser"),
        ] {
            let mut h = H::new();
            h.shell(win(class, title, WORK_WIN, T0));
            h.browser(focus_ev(WORK, "Gmail", T0 + 80), T0 + 80);
            assert_eq!(h.allows(WORK_WIN), 1, "{class}");
            h.assert_privacy();
        }
    }

    #[test]
    fn non_browser_window_is_allowed_without_an_event_and_events_cannot_change_it() {
        let mut h = H::new();
        let d = h.shell(win("org.gnome.Terminal", "Gmail", 9, T0));
        assert_eq!(
            d,
            GateDecision::Allow {
                periodic_allowed: true
            }
        );
        assert_eq!(h.browser(blur_ev(WORK, T0 + 80), T0 + 80), None);
        assert!(h.gate.periodic_allowed());
        h.assert_privacy();
    }

    #[test]
    fn a_new_focus_resets_the_previous_decision() {
        let mut h = H::new();
        work_new_tab_allowed(&mut h, T0);
        // Same window, new title: a fresh decision that needs its own event.
        let d = h.shell(firefox("Inbox", WORK_WIN, T0 + 5_000));
        assert_eq!(
            d,
            GateDecision::Wait {
                until_ms: T0 + 5_500
            }
        );
        assert!(!h.gate.periodic_allowed());
        h.expire();
        assert_eq!(h.allows(WORK_WIN), 1);
        h.assert_privacy();
    }

    // ---- R15: unrecognised browsers fail closed (no event → never Allow) ----

    fn assert_fails_closed(ids: &[&str]) {
        for (i, id) in ids.iter().enumerate() {
            let mut h = H::new();
            let w = 100 + i as u64;
            let d = h.shell(win(id, "Gmail", w, T0));
            assert_eq!(d, GateDecision::Wait { until_ms: T0 + 500 }, "{id}");
            assert_eq!(
                h.expire(),
                GateDecision::Deny {
                    reason: HiddenReason::NoWorkSignal
                },
                "{id}"
            );
            assert_eq!(h.allows(w), 0, "{id}");
            assert_eq!(h.shell_row(T0), (1, Some("no_work_signal".into()), None));
            h.assert_privacy();
        }
    }

    #[test]
    fn firefox_family_fails_closed() {
        assert_fails_closed(&[
            "firefox-esr",
            "org.mozilla.firefox_beta",
            "firefox-developer-edition",
        ]);
    }

    #[test]
    fn chromium_family_fails_closed() {
        assert_fails_closed(&["ungoogled-chromium", "com.github.Eloston.UngoogledChromium"]);
    }

    #[test]
    fn chrome_family_fails_closed() {
        assert_fails_closed(&["com.google.Chrome", "google-chrome-beta"]);
    }

    #[test]
    fn brave_family_fails_closed() {
        assert_fails_closed(&["Brave-Origin", "brave-browser-nightly"]);
    }

    #[test]
    fn edge_family_fails_closed() {
        assert_fails_closed(&["microsoft-edge", "microsoft-edge-dev", "com.microsoft.Edge"]);
    }

    #[test]
    fn vivaldi_family_fails_closed() {
        assert_fails_closed(&["vivaldi-stable", "com.vivaldi.Vivaldi"]);
    }

    #[test]
    fn opera_family_fails_closed() {
        assert_fails_closed(&["opera-beta", "com.opera.Opera"]);
    }

    #[test]
    fn librewolf_family_fails_closed() {
        assert_fails_closed(&["librewolf", "io.gitlab.librewolf-community"]);
    }

    #[test]
    fn zen_family_fails_closed() {
        assert_fails_closed(&["zen-twilight", "zen-alpha"]);
    }

    #[test]
    fn pwa_windows_fail_closed() {
        assert_fails_closed(&[
            "crx_mjoklplbddabcmpepnokjaffbmgbkkgg",
            "chrome-mjoklplbddabcmpepnokjaffbmgbkkgg-Default",
            "brave-mjoklplbddabcmpepnokjaffbmgbkkgg-Default",
            "FFPWA-01HZX8Q4W8K6M2N3P4R5S6T7V8",
        ]);
    }

    #[test]
    fn generic_browser_ids_fail_closed() {
        assert_fails_closed(&["thorium-browser", "mullvad-browser"]);
    }
}
