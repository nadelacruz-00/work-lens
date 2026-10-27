//! The notice center: which conditions are active, each change pushed to the
//! webview with a growing `seq`. `map` turns session notices into
//! conditions, `sources` owns the launch checks and the timers, `disk` the
//! free-space probe.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use crate::ui::{UiEvent, UiSink};

pub mod disk;
pub mod map;
pub mod sources;

/// A notice condition. Declaration order is priority (R19, picking first).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Condition {
    Picking,
    KeystoreLocked,
    DiskFull,
    Extension,
    HelperOutdated,
    /// No browser listener (no or an unsafe `XDG_RUNTIME_DIR`, or the bind
    /// failed): browser windows cannot be authorised.
    BrowserLink,
    ApiKey,
    CreditsExhausted,
    SpendingCap,
    FramesWaiting,
    CaptureCap,
    FramesLost,
}

/// What a notice needs besides its condition.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum NoticePayload {
    None,
    Extension {
        /// "gone" | "not_paired" | "too_old" | "unsupported"
        state: &'static str,
        need: Option<u32>,
        found: Option<u32>,
    },
    ApiKey {
        /// "missing" | "rejected"
        state: &'static str,
    },
    FramesWaiting {
        count: usize,
    },
    FramesLost {
        from: String,
        to: String,
        /// "crash" | "encryption"
        cause: &'static str,
    },
}

impl NoticePayload {
    /// An `Extension` payload without versions.
    pub fn extension(state: &'static str) -> Self {
        Self::Extension {
            state,
            need: None,
            found: None,
        }
    }
}

/// One set or clear, as pushed to the webview.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct NoticeChange {
    pub seq: u64,
    pub id: Condition,
    pub active: bool,
    pub payload: NoticePayload,
}

/// Every active notice, in priority order, as of `seq`.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct NoticeSnapshot {
    pub seq: u64,
    pub active: Vec<NoticeChange>,
}

#[derive(Default)]
struct State {
    seq: u64,
    /// Active conditions with their payload and the seq that set them.
    active: BTreeMap<Condition, (u64, NoticePayload)>,
}

/// Active notices. A set with the payload already shown, or a clear of an
/// inactive condition, changes nothing and emits nothing; every change bumps
/// `seq` and is emitted under the lock, so events leave in `seq` order.
pub struct NoticeCenter {
    ui: Arc<dyn UiSink>,
    state: Mutex<State>,
}

impl NoticeCenter {
    pub fn new(ui: Arc<dyn UiSink>) -> Self {
        Self {
            ui,
            state: Mutex::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Activates `id` with `payload`; whether anything changed.
    pub fn set(&self, id: Condition, payload: NoticePayload) -> bool {
        let mut st = self.lock();
        if st.active.get(&id).is_some_and(|(_, p)| *p == payload) {
            return false;
        }
        st.seq += 1;
        let seq = st.seq;
        st.active.insert(id, (seq, payload.clone()));
        tracing::info!(notice = ?id, seq, "notice set");
        self.ui.emit(UiEvent::Notice(NoticeChange {
            seq,
            id,
            active: true,
            payload,
        }));
        true
    }

    /// Deactivates `id`; whether it was active.
    pub fn clear(&self, id: Condition) -> bool {
        let mut st = self.lock();
        if st.active.remove(&id).is_none() {
            return false;
        }
        st.seq += 1;
        let seq = st.seq;
        tracing::info!(notice = ?id, seq, "notice cleared");
        self.ui.emit(UiEvent::Notice(NoticeChange {
            seq,
            id,
            active: false,
            payload: NoticePayload::None,
        }));
        true
    }

    pub fn is_active(&self, id: Condition) -> bool {
        self.lock().active.contains_key(&id)
    }

    /// The payload `id` is active with.
    pub fn payload(&self, id: Condition) -> Option<NoticePayload> {
        self.lock().active.get(&id).map(|(_, p)| p.clone())
    }

    pub fn snapshot(&self) -> NoticeSnapshot {
        let st = self.lock();
        NoticeSnapshot {
            seq: st.seq,
            active: st
                .active
                .iter()
                .map(|(id, (seq, payload))| NoticeChange {
                    seq: *seq,
                    id: *id,
                    active: true,
                    payload: payload.clone(),
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::RecordingSink;

    #[test]
    fn set_and_clear_emit_changes_in_seq_order_and_dedupe() {
        let sink = Arc::new(RecordingSink::default());
        let center = NoticeCenter::new(sink.clone());
        assert!(center.set(Condition::FramesLost, NoticePayload::None));
        assert!(center.set(Condition::Extension, NoticePayload::extension("gone")));
        assert!(!center.set(Condition::Extension, NoticePayload::extension("gone")));
        assert!(center.set(Condition::Extension, NoticePayload::extension("not_paired")));
        assert!(center.clear(Condition::FramesLost));
        assert!(!center.clear(Condition::FramesLost));
        let seqs: Vec<(u64, bool)> = sink.notices().iter().map(|n| (n.seq, n.active)).collect();
        assert_eq!(seqs, vec![(1, true), (2, true), (3, true), (4, false)]);
        let snap = center.snapshot();
        assert_eq!(snap.seq, 4);
        assert_eq!(snap.active.len(), 1);
        assert_eq!(snap.active[0].id, Condition::Extension);
        assert_eq!(
            snap.active[0].payload,
            NoticePayload::extension("not_paired")
        );
        assert!(center.is_active(Condition::Extension));
        assert!(!center.is_active(Condition::FramesLost));
    }

    #[test]
    fn payload_json_is_tagged_camel_case() {
        let json = serde_json::to_value(NoticeChange {
            seq: 1,
            id: Condition::HelperOutdated,
            active: true,
            payload: NoticePayload::Extension {
                state: "too_old",
                need: Some(3),
                found: Some(2),
            },
        })
        .expect("json");
        assert_eq!(
            json,
            serde_json::json!({"seq": 1, "id": "helper_outdated", "active": true,
                "payload": {"kind": "extension", "state": "too_old", "need": 3, "found": 2}})
        );
    }
}
