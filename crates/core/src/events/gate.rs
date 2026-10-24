//! The fresh-event browser gate (spec D9, async ordering 4a).
//!
//! Browsers share one app id across profiles and titles collide across
//! profiles, so a focused browser window is denied until proven work: the gate
//! allows it only when an approved work profile's **focus** event with
//! `ts ≥ shell.ts − SKEW_MS` and a matching sanitised title arrives no later
//! than `shell.ts + WAIT_MS`. Older events are never consulted, so a personal
//! window cannot ride an earlier work event.
//!
//! A profile is bound to its browser family (S5 ruling S2): an event
//! authorises only a window whose app id is of the same [`BrowserFamily`]
//! as the event's `browser`; an event with no or an unmapped browser, or a
//! window of an unmapped browser, never matches. A profile is identified by
//! its browser and name, so same-named profiles of two browsers do not mask
//! or revoke each other. Titles are compared with [`tab_title_matches`],
//! which accepts Firefox's one extra profile segment (ruling S3).
//!
//! Non-browser windows are allowed unless hidden; hidden, classless and
//! WorkLens's own windows are always denied, and no browser event can
//! change the decision for a non-browser window (spec T2).
//!
//! # Driving the gate (Task 4 `CapturePolicy`, Task 6 `Session`)
//!
//! Everything runs under the session mutex; the gate never sleeps or polls.
//!
//! 1. On every shell focus call [`Gate::decide`]. A re-announced identical
//!    focus (same window id, class, title and hidden state) keeps the current
//!    state. Act on the answer:
//!    * [`GateDecision::Allow`] → write the row with
//!      [`GateDecision::shell_row`] and hand the decision to the capture
//!      policy (settle capture; periodic captures only while
//!      [`GateDecision::periodic_allowed`]).
//!    * [`GateDecision::Deny`] → write the hidden row from `shell_row` (its
//!      `hidden_reason` is the deny reason, the title is dropped); no capture.
//!    * [`GateDecision::Wait`] → write nothing yet (`shell_row` is `None`; the
//!      row keeps the focus timestamp when written later) and arm one timer
//!      for `until_ms`, owned by the pending focus.
//!    * [`GateDecision::NoFocus`] → hand `shell_row` to the log (it closes the
//!      open row and opens nothing); no capture.
//! 2. **Settle capture:** when the policy's settle timer fires it re-checks
//!    [`Gate::current`] under the session lock immediately before capturing
//!    and captures only on Allow, then calls [`Gate::on_capture`]. Until then
//!    an Allow can still be revoked (step 3).
//! 3. For every browser event, ingest it with `EventLog::on_browser`; when
//!    `BrowserOutcome::for_gate` holds, call [`Gate::on_browser_event`]. A
//!    `Some(decision)` is a change for the current focus, acted on as in step
//!    1: a pending wait resolved to Allow (write the row now); a revoked Allow
//!    (`Deny`, a blur from the allowing profile before the first capture) →
//!    hide the already written row with `EventLog::hide_shell_row` and cancel
//!    the settle timer; or `Allow { periodic_allowed: false }` → stop
//!    periodic captures.
//! 4. When the wait timer fires, call [`Gate::decide`] again with the same
//!    focus; at or after `until_ms` it never returns `Wait`, so a timer fires at
//!    most once per focus. A new focus replaces the pending one (cancel its
//!    timer).
//! 5. When the last native host disconnects, call
//!    [`Gate::on_helper_disconnected`] and act on a returned change as above
//!    (a Deny before the first capture means: hide the written row), then
//!    drain [`Gate::take_revoked`] (earlier uncaptured event-allowed rows).
//! 6. **Task 6 obligation, earlier rows:** after writing a focus's shell row,
//!    call [`Gate::on_row_written`] with its id. After every
//!    [`Gate::on_browser_event`], drain [`Gate::take_revoked`] and call
//!    `EventLog::hide_shell_row` for each [`RevokedRow`]. A blur can reveal
//!    that a window which already lost focus (uncaptured) was allowed by
//!    another window's in-skew event.
//!
//! A periodic tick re-checks [`Gate::periodic_allowed`] under the lock.

use std::collections::VecDeque;
use std::sync::Arc;

use super::browser::{BrowserEvent, BrowserKind};
use super::{HiddenReason, MAX_TITLE_BYTES, OWN_APP_ID, ShellFocus};
use crate::rules::browser_title::{BrowserFamily, browser_family, is_browser, tab_title_matches};
use crate::time::{Clock, Millis};

/// Clock-skew allowance: an event may be this much older than the focus.
pub const SKEW_MS: Millis = 100;
/// How long the gate waits for a qualifying event after the shell focus.
pub const WAIT_MS: Millis = 500;
/// Blur window of an event-allowed focus that lost focus before its first
/// capture: a blur from the allowing profile dated from the allowing event
/// to `focus ts + REVOKE_SPAN_MS` still revokes its row. Equal to the capture
/// policy's settle delay (1.5 s): a focus kept that long would be captured.
pub const REVOKE_SPAN_MS: Millis = 1_500;
/// Titles are compared on up to this many characters.
const MATCH_CHARS: usize = MAX_TITLE_BYTES;
/// Bound on the in-memory buffer of recent browser events.
const MAX_RECENT: usize = 1024;

/// An extension profile as the gate tells them apart: the browser it
/// reported (trimmed, lower-case; `None` when unknown) and its name.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ProfileKey {
    browser: Option<String>,
    name: String,
}

impl ProfileKey {
    fn new(browser: Option<&str>, name: &str) -> Self {
        Self {
            browser: browser
                .map(|b| b.trim().to_ascii_lowercase())
                .filter(|b| !b.is_empty()),
            name: name.trim().to_owned(),
        }
    }

    fn of(ev: &BrowserEvent) -> Self {
        Self::new(ev.browser.as_deref(), &ev.profile)
    }
}

/// A shell row the session must hide with `EventLog::hide_shell_row`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RevokedRow {
    pub event_id: i64,
    pub reason: HiddenReason,
}

/// The gate's answer for the focused window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateDecision {
    /// Capture this window. `periodic_allowed` turns false when the allowing
    /// profile blurs after the first capture, or the helper disconnects.
    Allow { periodic_allowed: bool },
    /// Never capture; store the shell row hidden with `reason`.
    Deny { reason: HiddenReason },
    /// No answer yet; decide again at `until_ms` unless an event resolves it.
    Wait { until_ms: Millis },
    /// No window is focused (desktop/overview): nothing to capture.
    NoFocus,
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
            // EventLog closes the open row and opens nothing (ruling R1).
            Self::NoFocus => Some(shell.clone()),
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
        by: Option<(ProfileKey, Millis)>,
        periodic: bool,
        /// The caller reported a capture for this focus ([`Gate::on_capture`]).
        captured: bool,
    },
    Denied(HiddenReason),
    NoFocus,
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
            Self::NoFocus => GateDecision::NoFocus,
        }
    }
}

struct Current {
    shell: ShellFocus,
    state: State,
    /// The shell row the session wrote for this focus ([`Gate::on_row_written`]).
    row_id: Option<i64>,
}

/// An event-allowed focus that lost focus before its first capture; its row
/// is revoked if the allowing profile's blur turns up inside its blur window.
struct Previous {
    row_id: i64,
    profile: ProfileKey,
    since: Millis,
    focus_ts: Millis,
}

/// A fresh, approved browser event as the gate remembers it.
struct Recent {
    profile: ProfileKey,
    /// Family of the event's browser; `None` never authorises.
    family: Option<BrowserFamily>,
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
    previous: Vec<Previous>,
    revoked: Vec<RevokedRow>,
    recent: VecDeque<Recent>,
    seq: u64,
}

impl Gate {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            current: None,
            previous: Vec::new(),
            revoked: Vec::new(),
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
        let same = self
            .current
            .as_ref()
            .is_some_and(|c| same_focus(&c.shell, shell));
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
            } else if class.is_none() && shell.window_id.is_none() {
                State::NoFocus
            } else if class.is_none() {
                // A focused window without a class cannot be checked: fail
                // closed (S3's classless rule).
                State::Denied(HiddenReason::NoWorkSignal)
            } else if !class.is_some_and(is_browser) {
                State::Allowed {
                    by: None,
                    periodic: true,
                    captured: false,
                }
            } else {
                State::Pending {
                    until_ms: shell.ts_ms.saturating_add(WAIT_MS),
                }
            };
            self.remember_previous();
            self.current = Some(Current {
                shell: shell.clone(),
                state,
                row_id: None,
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
                captured: false,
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

    /// Keep the outgoing focus while its row could still be revoked.
    fn remember_previous(&mut self) {
        let now = self.clock.now_ms();
        // A blur may arrive up to WAIT_MS after its timestamp.
        self.previous
            .retain(|p| now <= p.focus_ts.saturating_add(REVOKE_SPAN_MS + WAIT_MS));
        if let Some(Current {
            shell,
            state:
                State::Allowed {
                    by: Some((profile, since)),
                    captured: false,
                    ..
                },
            row_id: Some(row_id),
        }) = &self.current
        {
            self.previous.push(Previous {
                row_id: *row_id,
                profile: profile.clone(),
                since: *since,
                focus_ts: shell.ts_ms,
            });
        }
    }

    /// The approved profile whose latest event inside the window is a focus
    /// from the window's browser family with a title matching the focused
    /// browser window.
    fn find_match(&self, shell: &ShellFocus, until_ms: Millis) -> Option<(ProfileKey, Millis)> {
        let app = shell.wm_class.as_deref().unwrap_or_default().trim();
        let window_title = shell.title.as_deref().unwrap_or_default();
        // A window of an unmapped browser cannot be authorised (ruling S2).
        let family = browser_family(app)?;
        let from = shell.ts_ms.saturating_sub(SKEW_MS);
        let mut latest: Vec<&Recent> = Vec::new();
        for r in self
            .recent
            .iter()
            .filter(|r| r.ts_ms >= from && r.ts_ms <= until_ms && r.arrived_ms <= until_ms)
        {
            match latest.iter_mut().find(|l| l.profile == r.profile) {
                Some(l) if (r.ts_ms, r.seq) > (l.ts_ms, l.seq) => *l = r,
                Some(_) => {}
                None => latest.push(r),
            }
        }
        latest
            .into_iter()
            .filter(|r| r.kind == BrowserKind::Focus && r.family == Some(family))
            .filter(|r| {
                // The extension's tab title is compared as-is (trimmed and cut
                // like the shell side, with no suffix stripping).
                tab_title_matches(
                    app,
                    window_title,
                    r.title.as_deref().unwrap_or_default(),
                    MATCH_CHARS,
                )
            })
            .max_by_key(|r| (r.ts_ms, r.seq))
            .map(|r| (r.profile.clone(), r.ts_ms))
    }

    /// Feed a fresh, approved event (the caller checks
    /// `BrowserOutcome::for_gate`; unapproved, profileless, stale and
    /// future-dated events — more than `MAX_FUTURE_MS` past the clock — are
    /// ignored here too). Returns the new decision for the current focus when
    /// it changed:
    /// * a pending wait resolved to Allow (only if the event arrives by
    ///   `until_ms`);
    /// * a blur from the profile that allowed the window, before the first
    ///   capture: the Allow is revoked → `Deny(no_work_signal)` (an in-skew
    ///   work event can belong to the window the user just left, 4a);
    /// * the same blur after the first capture: `Allow { periodic_allowed:
    ///   false }`.
    pub fn on_browser_event(&mut self, ev: &BrowserEvent) -> Option<GateDecision> {
        let now = self.clock.now_ms();
        let profile = ProfileKey::of(ev);
        if !ev.token_ok || profile.name.is_empty() || ev.is_stale(now) || ev.is_future(now) {
            return None;
        }
        self.seq += 1;
        self.recent.push_back(Recent {
            profile: profile.clone(),
            family: ev.browser.as_deref().and_then(browser_family),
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

        if ev.kind == BrowserKind::Blur {
            let (revoked, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.previous)
                .into_iter()
                .partition(|p| {
                    p.profile == profile
                        && ev.ts_ms >= p.since
                        && ev.ts_ms <= p.focus_ts.saturating_add(REVOKE_SPAN_MS)
                });
            self.previous = kept;
            self.revoked.extend(revoked.into_iter().map(|p| RevokedRow {
                event_id: p.row_id,
                reason: HiddenReason::NoWorkSignal,
            }));
        }

        let state = self.current.as_ref().map(|c| c.state.clone())?;
        match state {
            State::Pending { .. } => {
                let d = self.resolve(None);
                matches!(d, GateDecision::Allow { .. }).then_some(d)
            }
            State::Allowed {
                by: Some((p, since)),
                periodic,
                captured,
            } if ev.kind == BrowserKind::Blur && p == profile && ev.ts_ms >= since => {
                let next = if !captured {
                    State::Denied(HiddenReason::NoWorkSignal)
                } else if periodic {
                    State::Allowed {
                        by: Some((p, since)),
                        periodic: false,
                        captured,
                    }
                } else {
                    return None;
                };
                let c = self.current.as_mut()?;
                c.state = next;
                Some(c.state.decision())
            }
            _ => None,
        }
    }

    /// The caller took a capture for the current focus (Task 4 calls this
    /// after the settle capture). From then on a blur from the allowing
    /// profile only stops periodic capture instead of revoking the Allow.
    pub fn on_capture(&mut self) {
        if let Some(Current {
            state: State::Allowed { captured, .. },
            ..
        }) = &mut self.current
        {
            *captured = true;
        }
    }

    /// Every native host disconnected from the IPC socket. A pending browser
    /// focus, or an event-allowed one not yet captured, is denied as
    /// `helper_offline` (no event or blur can arrive to confirm or revoke
    /// it); after the first capture it keeps its Allow but loses periodic
    /// capture. Non-browser windows are unaffected. Earlier event-allowed
    /// focuses still revocable (uncaptured, inside their blur window) are
    /// revoked too, as `helper_offline`: drain [`Gate::take_revoked`].
    /// Returns the changed decision, if any (a Deny after a written row
    /// means: hide it).
    pub fn on_helper_disconnected(&mut self) -> Option<GateDecision> {
        self.revoked
            .extend(self.previous.drain(..).map(|p| RevokedRow {
                event_id: p.row_id,
                reason: HiddenReason::HelperOffline,
            }));
        let c = self.current.as_mut()?;
        match &mut c.state {
            State::Pending { .. }
            | State::Allowed {
                by: Some(_),
                captured: false,
                ..
            } => c.state = State::Denied(HiddenReason::HelperOffline),
            State::Allowed {
                by: Some(_),
                periodic,
                ..
            } if *periodic => *periodic = false,
            _ => return None,
        }
        Some(c.state.decision())
    }

    /// The profile (`browser`, `name`) was revoked or renamed: drop its
    /// buffered events, so none can authorise a later focus, and its
    /// entries in the revocable previous set. The current decision is
    /// left alone.
    pub fn forget_profile(&mut self, browser: &str, name: &str) {
        let key = ProfileKey::new(Some(browser), name);
        self.recent.retain(|r| r.profile != key);
        self.previous.retain(|p| p.profile != key);
    }

    /// The session wrote `event_id` as the shell row of the current focus.
    /// Needed so the row can be revoked after focus has moved on.
    pub fn on_row_written(&mut self, event_id: i64) {
        if let Some(c) = &mut self.current {
            c.row_id = Some(event_id);
        }
    }

    /// Rows of earlier focuses revoked since the last call: an event-allowed
    /// focus that lost focus before its first capture, whose allowing
    /// profile's blur then arrived inside its blur window (see
    /// [`REVOKE_SPAN_MS`]). The session must hide each with
    /// `EventLog::hide_shell_row`.
    pub fn take_revoked(&mut self) -> Vec<RevokedRow> {
        std::mem::take(&mut self.revoked)
    }

    /// The current focus (the one [`Gate::current`] decides for), if any.
    pub fn current_focus(&self) -> Option<&ShellFocus> {
        self.current.as_ref().map(|c| &c.shell)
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

/// A re-announced focus (same window, class, title and hidden state; the
/// timestamp may differ) keeps the gate's current state.
fn same_focus(a: &ShellFocus, b: &ShellFocus) -> bool {
    a.window_id == b.window_id
        && a.wm_class == b.wm_class
        && a.title == b.title
        && a.hidden == b.hidden
        && a.hidden_reason == b.hidden_reason
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::browser::{BrowserKind, BrowserOutcome};
    use crate::events::{EventLog, FocusOutcome, OWN_APP_ID};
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
        /// The shell row written for the current focus.
        row_id: Option<i64>,
        /// Window ids captured at settle time.
        captures: Vec<Option<u64>>,
        /// Earlier rows the gate revoked (already hidden).
        revoked: Vec<RevokedRow>,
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
                row_id: None,
                captures: Vec::new(),
                revoked: Vec::new(),
                decisions: Vec::new(),
            }
        }

        /// Deliver a shell focus at `arrive` (≥ its ts).
        fn shell_at(&mut self, f: ShellFocus, arrive: Millis) -> GateDecision {
            self.clock.set_ms(arrive);
            self.focused = Some(f.clone());
            self.written = false;
            self.row_id = None;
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
            let revoked = self.hide_revoked();
            self.revoked.extend(revoked);
            d
        }

        fn revoked_seen(&self) -> Vec<RevokedRow> {
            self.revoked.clone()
        }

        /// Hide every earlier row the gate revoked (Task 6 obligation).
        fn hide_revoked(&mut self) -> Vec<RevokedRow> {
            let revoked = self.gate.take_revoked();
            for r in &revoked {
                self.log
                    .hide_shell_row(&self.store, r.event_id, r.reason)
                    .unwrap();
            }
            revoked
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
                // A revoked Allow: the row already written must be hidden.
                if let (GateDecision::Deny { reason }, Some(id)) = (d, self.row_id) {
                    self.log.hide_shell_row(&self.store, id, reason).unwrap();
                }
                return;
            }
            if let Some(row) = d.shell_row(&f) {
                let out = self.log.on_shell_focus(&self.store, &row).unwrap();
                self.row_id = match out {
                    FocusOutcome::Opened { event_id, .. } | FocusOutcome::Extended { event_id } => {
                        Some(event_id)
                    }
                    _ => None,
                };
                if let Some(id) = self.row_id {
                    self.gate.on_row_written(id);
                }
                self.written = true;
            }
        }

        /// Task 4's settle timer fired 1.5 s after the focus: under the lock it
        /// re-checks `gate.current()` and captures only on Allow.
        fn settle(&mut self) -> bool {
            let f = self.focused.clone().unwrap();
            self.clock.set_ms(f.ts_ms + 1_500);
            if matches!(self.gate.current(), Some(GateDecision::Allow { .. })) {
                self.gate.on_capture();
                self.captures.push(f.window_id);
                true
            } else {
                false
            }
        }

        fn captures(&self, window: u64) -> usize {
            self.captures.iter().filter(|w| **w == Some(window)).count()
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
            browser: Some("firefox".into()),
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
            browser: Some("firefox".into()),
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
        let d = h.shell_at(firefox("Gmail", WORK_WIN, old), T0);
        assert_eq!(
            d,
            GateDecision::Deny {
                reason: HiddenReason::NoWorkSignal
            }
        );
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
    fn blur_after_the_first_capture_stops_periodic_capture() {
        let mut h = H::new();
        work_new_tab_allowed(&mut h, T0);
        assert!(h.settle());
        // A blur from another profile changes nothing.
        assert_eq!(h.browser(blur_ev("Other", T0 + 1_600), T0 + 1_600), None);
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
        // The captured work row stays visible.
        assert_eq!(h.shell_row(T0).0, 0);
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
            // From the window's own browser (ruling S2).
            h.browser(from(Some(class), focus_ev(WORK, "Gmail", T0 + 80)), T0 + 80);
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

    // ---- fix round 1, item 3: future-dated events ----

    #[test]
    fn future_dated_event_is_ignored_and_a_later_blur_still_stops_periodic() {
        let mut h = H::new();
        h.shell(firefox("New Tab", WORK_WIN, T0));
        // Dated 30 s ahead, handed straight to the gate: ignored.
        h.clock.set_ms(T0 + 50);
        assert_eq!(
            h.gate
                .on_browser_event(&focus_ev(WORK, "New Tab", T0 + 30_000)),
            None
        );
        assert_eq!(
            h.gate.current(),
            Some(GateDecision::Wait { until_ms: T0 + 500 })
        );
        // Through ingest it never reaches the gate either.
        assert_eq!(
            h.browser(focus_ev(WORK, "New Tab", T0 + 30_001), T0 + 60),
            None
        );
        // A genuine event allows; a later blur still stops periodic capture.
        h.browser(focus_ev(WORK, "New Tab", T0 + 80), T0 + 80);
        assert_eq!(h.allows(WORK_WIN), 1);
        assert!(h.settle());
        let d = h.browser(blur_ev(WORK, T0 + 2_000), T0 + 2_000);
        assert_eq!(
            d,
            Some(GateDecision::Allow {
                periodic_allowed: false
            })
        );
        assert!(!h.gate.periodic_allowed());
        h.assert_privacy();
    }

    #[test]
    fn future_dated_work_event_cannot_outrank_the_work_blur() {
        let mut h = H::new();
        h.clock.set_ms(T0 - 2_000);
        assert_eq!(
            h.gate
                .on_browser_event(&focus_ev(WORK, "New Tab", T0 + 30_000)),
            None
        );
        h.shell(firefox("New Tab", PERSONAL_WIN, T0));
        h.browser(blur_ev(WORK, T0 + 5), T0 + 5);
        if matches!(h.gate.current(), Some(GateDecision::Wait { .. })) {
            h.expire();
        }
        assert_eq!(h.allows(PERSONAL_WIN), 0, "{:?}", h.decisions);
        assert_eq!(
            h.gate.current(),
            Some(GateDecision::Deny {
                reason: HiddenReason::NoWorkSignal
            })
        );
        h.assert_privacy();
    }

    #[test]
    fn event_dated_after_the_deadline_does_not_match() {
        let mut h = H::new();
        h.shell(firefox("Gmail", WORK_WIN, T0));
        // Within the 100 ms future tolerance on arrival, but dated after until_ms.
        assert_eq!(h.browser(focus_ev(WORK, "Gmail", T0 + 550), T0 + 480), None);
        h.expire();
        assert_eq!(h.allows(WORK_WIN), 0, "{:?}", h.decisions);
        h.assert_privacy();
    }

    // ---- item 4: in-skew blur before the first capture revokes the Allow ----

    /// A work "New Tab" window focused at T0 - 300 whose focus event is dated
    /// T0 - 50 (inside the personal window's skew allowance).
    fn work_window_with_in_skew_event(h: &mut H, event_arrives: Option<Millis>) {
        h.shell(firefox("New Tab", WORK_WIN, T0 - 300));
        if let Some(at) = event_arrives {
            h.browser(focus_ev(WORK, "New Tab", T0 - 50), at);
        }
    }

    fn assert_personal_never_captured(h: &mut H) {
        assert!(!h.settle(), "settle saw {:?}", h.gate.current());
        assert_eq!(h.captures(PERSONAL_WIN), 0);
        assert_eq!(
            h.gate.current(),
            Some(GateDecision::Deny {
                reason: HiddenReason::NoWorkSignal
            })
        );
        assert_eq!(h.shell_row(T0), (1, Some("no_work_signal".into()), None));
        h.assert_privacy();
    }

    #[test]
    fn in_skew_work_event_with_blur_at_120ms_is_revoked_before_settle() {
        for event_first in [true, false] {
            let mut h = H::new();
            if event_first {
                work_window_with_in_skew_event(&mut h, Some(T0 - 50));
                h.shell(firefox("New Tab", PERSONAL_WIN, T0));
            } else {
                work_window_with_in_skew_event(&mut h, None);
                h.shell(firefox("New Tab", PERSONAL_WIN, T0));
                h.browser(focus_ev(WORK, "New Tab", T0 - 50), T0 + 60);
            }
            let d = h.browser(blur_ev(WORK, T0 + 120), T0 + 120);
            assert_eq!(
                d,
                Some(GateDecision::Deny {
                    reason: HiddenReason::NoWorkSignal
                }),
                "event_first={event_first}"
            );
            assert_personal_never_captured(&mut h);
        }
    }

    #[test]
    fn in_skew_work_event_with_blur_at_5ms_is_never_captured() {
        for blur_first in [false, true] {
            let mut h = H::new();
            work_window_with_in_skew_event(&mut h, Some(T0 - 50));
            if blur_first {
                h.browser(blur_ev(WORK, T0 + 5), T0 + 5);
                h.shell_at(firefox("New Tab", PERSONAL_WIN, T0), T0 + 6);
                h.expire();
            } else {
                h.shell(firefox("New Tab", PERSONAL_WIN, T0));
                h.browser(blur_ev(WORK, T0 + 5), T0 + 5);
            }
            assert_personal_never_captured(&mut h);
        }
    }

    // ---- item 5: identical re-announced focus ----

    #[test]
    fn identical_reannounced_focus_keeps_the_gate_state() {
        let mut h = H::new();
        work_new_tab_allowed(&mut h, T0);
        // Same window, class, title and hidden; only the timestamp differs.
        assert_eq!(
            h.shell(firefox("New Tab", WORK_WIN, T0 + 1_000)),
            GateDecision::Allow {
                periodic_allowed: true
            }
        );
        h.focused = Some(firefox("New Tab", WORK_WIN, T0));
        assert!(h.settle());
        h.browser(blur_ev(WORK, T0 + 2_000), T0 + 2_000);
        assert_eq!(
            h.shell(firefox("New Tab", WORK_WIN, T0 + 3_000)),
            GateDecision::Allow {
                periodic_allowed: false
            }
        );
        // A pending focus keeps its deadline when re-announced.
        assert_eq!(
            h.shell(firefox("Inbox", WORK_WIN, T0 + 5_000)),
            GateDecision::Wait {
                until_ms: T0 + 5_500
            }
        );
        assert_eq!(
            h.shell(firefox("Inbox", WORK_WIN, T0 + 5_200)),
            GateDecision::Wait {
                until_ms: T0 + 5_500
            }
        );
        h.assert_privacy();
    }

    // ---- item 6: helper disconnect and no focus ----

    #[test]
    fn helper_disconnect_after_allow_stops_periodic_capture() {
        let mut h = H::new();
        work_new_tab_allowed(&mut h, T0);
        assert!(h.settle());
        assert_eq!(
            h.gate.on_helper_disconnected(),
            Some(GateDecision::Allow {
                periodic_allowed: false
            })
        );
        assert!(!h.gate.periodic_allowed());
        assert_eq!(h.gate.on_helper_disconnected(), None);
        h.assert_privacy();
    }

    #[test]
    fn helper_disconnect_while_waiting_denies_as_helper_offline() {
        let mut h = H::new();
        h.shell(firefox("Gmail", WORK_WIN, T0));
        h.clock.set_ms(T0 + 100);
        h.connected = false;
        let d = h.gate.on_helper_disconnected();
        assert_eq!(
            d,
            Some(GateDecision::Deny {
                reason: HiddenReason::HelperOffline
            })
        );
        h.act(d.unwrap());
        assert_eq!(h.shell_row(T0), (1, Some("helper_offline".into()), None));
        h.assert_privacy();
    }

    #[test]
    fn helper_disconnect_leaves_non_browser_windows_alone() {
        let mut h = H::new();
        h.shell(win("org.gnome.Terminal", "make", 9, T0));
        assert_eq!(h.gate.on_helper_disconnected(), None);
        assert!(h.gate.periodic_allowed());
        h.assert_privacy();
    }

    #[test]
    fn no_focused_window_is_an_explicit_non_capturing_decision() {
        let mut h = H::new();
        work_new_tab_allowed(&mut h, T0);
        let none = ShellFocus {
            wm_class: None,
            title: None,
            window_id: None,
            hidden: false,
            hidden_reason: None,
            ts_ms: T0 + 1_000,
        };
        let d = h.shell(none);
        assert_eq!(d, GateDecision::NoFocus);
        assert!(!d.periodic_allowed());
        assert_eq!(
            h.browser(focus_ev(WORK, "New Tab", T0 + 1_050), T0 + 1_050),
            None
        );
        assert_eq!(h.gate.on_helper_disconnected(), None);
        assert!(!h.settle());
        // The work row was closed and nothing opened.
        let open: i64 = h
            .store
            .conn()
            .query_row(
                "SELECT count(*) FROM events WHERE source = 'shell' AND ended_at IS NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(open, 0);
        h.assert_privacy();
    }

    // ---- fix round 2 (R17): lookalike ids are ordinary apps ----

    #[test]
    fn lookalike_non_browsers_are_allowed_without_an_event() {
        for (i, id) in [
            "zenity",
            "cooperative",
            "knowledge-base",
            "org.gnome.FileBrowser",
        ]
        .iter()
        .enumerate()
        {
            let mut h = H::new();
            let w = 200 + i as u64;
            assert_eq!(
                h.shell(win(id, "Pick a file", w, T0)),
                GateDecision::Allow {
                    periodic_allowed: true
                },
                "{id}"
            );
            assert_eq!(h.shell_row(T0), (0, None, Some("Pick a file".into())));
            h.assert_privacy();
        }
    }

    // ---- fix round 3 ----

    /// (hidden, hidden_reason, title, app_id) of a row by id.
    fn row_by_id(h: &H, id: i64) -> (i64, Option<String>, Option<String>, Option<String>) {
        h.store
            .conn()
            .query_row(
                "SELECT hidden, hidden_reason, title, app_id FROM events WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap()
    }

    /// A work window W, allowed and captured long before T0, whose tab later
    /// reports an in-skew focus event at T0 - 50; then a personal window P at
    /// T0 is allowed by that event. Returns P's row id.
    fn personal_allowed_by_in_skew_event(h: &mut H) -> i64 {
        work_new_tab_allowed(h, T0 - 3_000);
        assert!(h.settle());
        h.browser(focus_ev(WORK, "New Tab", T0 - 50), T0 - 50);
        let d = h.shell(firefox("New Tab", PERSONAL_WIN, T0));
        assert_eq!(
            d,
            GateDecision::Allow {
                periodic_allowed: true
            }
        );
        h.row_id.unwrap()
    }

    #[test]
    fn work_blur_revokes_a_previous_uncaptured_focus_after_focus_moved() {
        let mut h = H::new();
        let p_row = personal_allowed_by_in_skew_event(&mut h);
        // Focus moves to a terminal before P's settle capture.
        h.shell(win("org.gnome.Terminal", "make", 9, T0 + 60));
        let q_row = h.row_id.unwrap();
        // The work profile's blur (the user left W at T0) arrives late.
        assert_eq!(h.browser(blur_ev(WORK, T0 + 120), T0 + 400), None);
        assert_eq!(
            h.revoked_seen(),
            vec![RevokedRow {
                event_id: p_row,
                reason: HiddenReason::NoWorkSignal
            }]
        );
        assert_eq!(
            row_by_id(&h, p_row),
            (1, Some("no_work_signal".into()), None, None)
        );
        // The terminal (current focus) is untouched.
        assert_eq!(row_by_id(&h, q_row).0, 0);
        assert!(h.gate.periodic_allowed());
        assert_eq!(h.captures(PERSONAL_WIN), 0);
        h.assert_privacy();
    }

    #[test]
    fn work_blur_spares_captured_or_expired_previous_focuses() {
        // Captured before focus moved: the frame exists, nothing to revoke.
        let mut h = H::new();
        let p_row = personal_allowed_by_in_skew_event(&mut h);
        assert!(h.settle());
        h.shell(win("org.gnome.Terminal", "make", 9, T0 + 2_000));
        h.browser(blur_ev(WORK, T0 + 2_100), T0 + 2_100);
        assert!(h.revoked_seen().is_empty());
        assert_eq!(row_by_id(&h, p_row).0, 0);
        h.assert_privacy();

        // Uncaptured, but the blur is dated after P's blur window.
        let mut h = H::new();
        let p_row = personal_allowed_by_in_skew_event(&mut h);
        h.shell(win("org.gnome.Terminal", "make", 9, T0 + 60));
        h.browser(
            blur_ev(WORK, T0 + REVOKE_SPAN_MS + 1),
            T0 + REVOKE_SPAN_MS + 1,
        );
        assert!(h.revoked_seen().is_empty());
        assert_eq!(row_by_id(&h, p_row).0, 0);

        // A blur from another profile never revokes.
        let mut h = H::new();
        let p_row = personal_allowed_by_in_skew_event(&mut h);
        h.shell(win("org.gnome.Terminal", "make", 9, T0 + 60));
        h.browser(blur_ev("Other", T0 + 120), T0 + 120);
        assert!(h.revoked_seen().is_empty());
        assert_eq!(row_by_id(&h, p_row).0, 0);
        h.assert_privacy();
    }

    #[test]
    fn helper_disconnect_before_the_first_capture_revokes_the_allow() {
        let mut h = H::new();
        work_new_tab_allowed(&mut h, T0);
        h.clock.set_ms(T0 + 200);
        h.connected = false;
        let d = h.gate.on_helper_disconnected();
        assert_eq!(
            d,
            Some(GateDecision::Deny {
                reason: HiddenReason::HelperOffline
            })
        );
        h.act(d.unwrap());
        assert!(!h.settle());
        assert_eq!(h.shell_row(T0), (1, Some("helper_offline".into()), None));
        h.assert_privacy();
    }

    #[test]
    fn helper_disconnect_revokes_previous_uncaptured_allows() {
        let mut h = H::new();
        let p_row = personal_allowed_by_in_skew_event(&mut h);
        // Focus moves on before P's settle capture; no blur can arrive once
        // the helper is gone, so P's event-allowed row is revoked.
        h.shell(win("org.gnome.Terminal", "make", 9, T0 + 60));
        let q_row = h.row_id.unwrap();
        h.clock.set_ms(T0 + 200);
        h.connected = false;
        // The terminal (current focus) needs no helper: no change for it.
        assert_eq!(h.gate.on_helper_disconnected(), None);
        let revoked = h.hide_revoked();
        assert_eq!(
            revoked,
            vec![RevokedRow {
                event_id: p_row,
                reason: HiddenReason::HelperOffline
            }]
        );
        assert_eq!(
            row_by_id(&h, p_row),
            (1, Some("helper_offline".into()), None, None)
        );
        assert_eq!(row_by_id(&h, q_row).0, 0);
        assert_eq!(h.captures(PERSONAL_WIN), 0);
        h.assert_privacy();
    }

    #[test]
    fn fused_browser_ids_fail_closed() {
        assert_fails_closed(&[
            "firefoxdeveloperedition",
            "qutebrowser",
            "org.qutebrowser.qutebrowser",
            "torbrowser",
            "tor-browser",
            "org.torproject.torbrowser-launcher",
        ]);
    }

    // ---- S5 ruling S2: a profile authorises only its own browser family ----

    fn from(browser: Option<&str>, ev: BrowserEvent) -> BrowserEvent {
        BrowserEvent {
            browser: browser.map(Into::into),
            ..ev
        }
    }

    const NO_WORK: GateDecision = GateDecision::Deny {
        reason: HiddenReason::NoWorkSignal,
    };

    #[test]
    fn an_event_never_authorises_a_window_of_another_browser_family() {
        // (event browser, window class, window title), same tab title.
        for (browser, class, title) in [
            ("chromium", "firefox", "Gmail — Mozilla Firefox"),
            (
                "google-chrome",
                "org.mozilla.firefox",
                "Gmail — Mozilla Firefox",
            ),
            ("brave", "app.zen_browser.zen", "Gmail — Zen Browser"),
            ("firefox", "chromium", "Gmail - Chromium"),
            ("zen", "google-chrome", "Gmail - Google Chrome"),
            ("librewolf", "brave-browser", "Gmail - Brave"),
            // Every Firefox-based browser is its own family (ruling S9).
            ("zen", "firefox", "Gmail — Mozilla Firefox"),
            ("firefox", "app.zen_browser.zen", "Gmail — Zen Browser"),
            ("librewolf", "firefox", "Gmail — Mozilla Firefox"),
            ("firefox", "librewolf", "Gmail — LibreWolf"),
            // Each Chromium-based browser is its own family.
            ("chrome", "chromium", "Gmail - Chromium"),
            ("brave", "google-chrome", "Gmail - Google Chrome"),
            ("chromium", "brave-browser", "Gmail - Brave"),
        ] {
            let mut h = H::new();
            h.shell(win(class, title, PERSONAL_WIN, T0));
            h.browser(
                from(Some(browser), focus_ev(WORK, "Gmail", T0 + 80)),
                T0 + 80,
            );
            assert_eq!(h.expire(), NO_WORK, "{browser} event, {class} window");
            assert_eq!(h.allows(PERSONAL_WIN), 0, "{browser} event, {class} window");
            h.assert_privacy();
        }
    }

    #[test]
    fn an_event_authorises_a_window_of_its_own_browser_family() {
        for (browser, class, title) in [
            ("firefox", "firefox", "Gmail — Mozilla Firefox"),
            ("firefox", "org.mozilla.firefox", "Gmail — Mozilla Firefox"),
            ("zen", "app.zen_browser.zen", "Gmail — Zen Browser"),
            ("librewolf", "librewolf", "Gmail — LibreWolf"),
            ("chromium", "org.chromium.Chromium", "Gmail - Chromium"),
            ("chrome", "google-chrome", "Gmail - Google Chrome"),
            ("brave", "brave-browser", "Gmail - Brave"),
        ] {
            let mut h = H::new();
            h.shell(win(class, title, WORK_WIN, T0));
            h.browser(
                from(Some(browser), focus_ev(WORK, "Gmail", T0 + 80)),
                T0 + 80,
            );
            assert_eq!(h.allows(WORK_WIN), 1, "{browser} event, {class} window");
        }
    }

    #[test]
    fn an_event_from_an_unknown_browser_never_authorises() {
        for browser in [
            None,
            Some(""),
            Some("thorium-browser"),
            Some("epiphany"),
            Some("chrome-firefox"),
        ] {
            let mut h = H::new();
            h.shell(firefox("Gmail", WORK_WIN, T0));
            let ev = from(browser, focus_ev(WORK, "Gmail", T0 + 80));
            if browser.is_none_or(|b| b.trim().is_empty()) {
                // Ingest rejects these (and pairing never produces them);
                // the gate still fails closed if handed one.
                h.clock.set_ms(T0 + 80);
                assert!(h.log.on_browser(&h.store, &ev).is_err());
                assert_eq!(h.gate.on_browser_event(&ev), None, "{browser:?}");
            } else {
                h.browser(ev, T0 + 80);
            }
            assert_eq!(h.expire(), NO_WORK, "{browser:?}");
            assert_eq!(h.allows(WORK_WIN), 0, "{browser:?}");
            h.assert_privacy();
        }
    }

    #[test]
    fn a_pwa_window_is_never_authorised_even_by_a_matching_event() {
        for (browser, class) in [
            ("chrome", "chrome-mjoklplbddabcmpepnokjaffbmgbkkgg-Default"),
            ("brave", "brave-mjoklplbddabcmpepnokjaffbmgbkkgg-Default"),
            ("chromium", "crx_mjoklplbddabcmpepnokjaffbmgbkkgg"),
            ("firefox", "FFPWA-01HZX8Q4W8K6M2N3P4R5S6T7V8"),
        ] {
            let mut h = H::new();
            h.shell(win(class, "Gmail", WORK_WIN, T0));
            h.browser(
                from(Some(browser), focus_ev(WORK, "Gmail", T0 + 80)),
                T0 + 80,
            );
            assert_eq!(h.expire(), NO_WORK, "{class}");
            assert_eq!(h.allows(WORK_WIN), 0, "{class}");
            h.assert_privacy();
        }
    }

    #[test]
    fn a_window_of_an_unmapped_browser_is_never_authorised() {
        let mut h = H::new();
        h.shell(win("thorium-browser", "Gmail - Thorium", WORK_WIN, T0));
        h.browser(
            from(Some("thorium-browser"), focus_ev(WORK, "Gmail", T0 + 80)),
            T0 + 80,
        );
        assert_eq!(h.expire(), NO_WORK);
    }

    #[test]
    fn same_named_profiles_in_two_browsers_are_different_profiles() {
        // The user left Chrome ("Work") for Firefox ("Work"): Chrome's blur
        // is not the Firefox profile's latest word.
        let mut h = H::new();
        h.browser(focus_ev(WORK, "Docs", T0 - 50), T0 - 50);
        h.browser(from(Some("google-chrome"), blur_ev(WORK, T0 - 10)), T0 - 10);
        h.shell(firefox("Docs", WORK_WIN, T0));
        assert_eq!(h.allows(WORK_WIN), 1, "{:?}", h.decisions);

        // Nor does Chrome's blur revoke an uncaptured Firefox allow.
        let mut h = H::new();
        h.shell(firefox("Docs", WORK_WIN, T0));
        h.browser(focus_ev(WORK, "Docs", T0 + 80), T0 + 80);
        assert_eq!(
            h.browser(
                from(Some("google-chrome"), blur_ev(WORK, T0 + 200)),
                T0 + 200
            ),
            None
        );
        assert!(h.settle(), "{:?}", h.decisions);
        assert_eq!(h.captures(WORK_WIN), 1);
        // The Firefox profile's own blur still stops periodic capture.
        assert_eq!(
            h.browser(blur_ev(WORK, T0 + 1_600), T0 + 1_600),
            Some(GateDecision::Allow {
                periodic_allowed: false
            })
        );
    }

    // ---- S5 ruling S3: Firefox's profile segment in the window title ----

    #[test]
    fn a_firefox_window_showing_its_profile_name_is_allowed_by_its_tab_event() {
        let mut h = H::new();
        h.shell(win(
            "firefox",
            "Gmail — Work — Mozilla Firefox",
            WORK_WIN,
            T0,
        ));
        h.browser(focus_ev(WORK, "Gmail", T0 + 80), T0 + 80);
        assert_eq!(h.allows(WORK_WIN), 1, "{:?}", h.decisions);
        // The same title needs an event of the same family.
        let mut h = H::new();
        h.shell(win(
            "firefox",
            "Gmail — Work — Mozilla Firefox",
            WORK_WIN,
            T0,
        ));
        h.browser(
            from(Some("chromium"), focus_ev(WORK, "Gmail", T0 + 80)),
            T0 + 80,
        );
        assert_eq!(h.expire(), NO_WORK);
        // Two extra segments are not a profile name.
        let mut h = H::new();
        h.shell(win(
            "firefox",
            "Gmail — A — B — Mozilla Firefox",
            WORK_WIN,
            T0,
        ));
        h.browser(focus_ev(WORK, "Gmail", T0 + 80), T0 + 80);
        assert_eq!(h.expire(), NO_WORK);
    }

    #[test]
    fn a_forgotten_profile_neither_authorises_nor_revokes() {
        // A buffered pre-forget focus cannot authorise a window afterwards.
        let mut h = H::new();
        h.browser(focus_ev(WORK, "Docs", T0 - 50), T0 - 50);
        h.browser(focus_ev("Other", "Mail", T0 - 40), T0 - 40);
        h.gate.forget_profile("firefox", WORK);
        h.shell(firefox("Docs", WORK_WIN, T0));
        assert_eq!(h.expire(), NO_WORK);
        // Another profile's buffered events still count.
        h.shell(firefox("Mail", PERSONAL_WIN, T0 + 10));
        assert_eq!(h.allows(PERSONAL_WIN), 1, "{:?}", h.decisions);

        // An uncaptured allow that lost focus is no longer revocable by the
        // forgotten profile: its entry left the previous set.
        let mut h = H::new();
        work_new_tab_allowed(&mut h, T0);
        h.shell(firefox("Elsewhere", PERSONAL_WIN, T0 + 300));
        h.gate.forget_profile(" FireFox ", WORK);
        h.browser(blur_ev(WORK, T0 + 400), T0 + 400);
        assert!(h.revoked_seen().is_empty(), "{:?}", h.revoked_seen());
    }

    #[test]
    fn classless_focused_window_is_denied_as_no_work_signal() {
        let mut h = H::new();
        let f = ShellFocus {
            wm_class: None,
            title: Some("Bank".into()),
            window_id: Some(5),
            hidden: false,
            hidden_reason: None,
            ts_ms: T0,
        };
        let d = h.shell(f);
        assert_eq!(
            d,
            GateDecision::Deny {
                reason: HiddenReason::NoWorkSignal
            }
        );
        assert_eq!(h.browser(focus_ev(WORK, "Bank", T0 + 80), T0 + 80), None);
        assert!(!h.settle());
        assert_eq!(h.shell_row(T0), (1, Some("no_work_signal".into()), None));
        let app: Option<String> = h
            .store
            .conn()
            .query_row(
                "SELECT app_id FROM events WHERE started_at = ?1",
                [T0],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(app, None);
        h.assert_privacy();
    }
}
