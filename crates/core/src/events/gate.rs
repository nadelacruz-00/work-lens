//! The fresh-event browser gate (spec D9, async ordering 4a).
//!
//! ```text
//! BROWSER GATE (per focused browser window):
//!   unknown --fresh work focus event, title match--> allowed
//!   allowed --blur | focus of another profile-------> denied
//!   unknown --500 ms with no matching fresh event---> denied
//!   (fresh = event ts >= shell ts - SKEW_MS; older events are never consulted)
//! ```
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
//!    When a host connects again while the focus is denied as
//!    `helper_offline`, the session ends that focus and replays it dated now
//!    (as on Resume), so the host's resync answer can allow it.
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
use crate::telemetry::counters;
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
            match state {
                State::Allowed { .. } => counters().gate_allowed.inc(),
                State::Denied(_) | State::NoFocus => counters().gate_denied.inc(),
                State::Pending { .. } => {}
            }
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
            counters().gate_allowed.inc();
            State::Allowed {
                by: Some(by),
                periodic: true,
                captured: false,
            }
        } else if helper_connected == Some(false) {
            counters().gate_denied.inc();
            State::Denied(HiddenReason::HelperOffline)
        } else if helper_connected.is_some() && now >= until_ms {
            counters().gate_denied.inc();
            counters().gate_timeout.inc();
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
                    counters().gate_denied.inc();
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
            } => {
                counters().gate_denied.inc();
                c.state = State::Denied(HiddenReason::HelperOffline);
            }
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

    /// An app of browser `family` was hidden: drop the family's buffered
    /// events, so none can authorise a later focus of another window class
    /// of that family. The current decision and the revocable previous set
    /// are left alone.
    pub fn forget_family(&mut self, family: BrowserFamily) {
        self.recent.retain(|r| r.family != Some(family));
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
mod tests;
