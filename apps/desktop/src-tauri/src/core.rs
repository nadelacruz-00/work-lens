//! `AppCore`: the session and everything the shell keeps beside it.
//!
//! # Locking protocol
//!
//! * `status_gate` (async) serialises "read `Session::status` → update the
//!   cache → emit", so `rev` only grows and `session` events leave in `rev`
//!   order. Order: `status_gate` → the session mutex (inside
//!   `Session::status`) → `status` (std). It is never taken by a code path
//!   that already holds the session mutex.
//! * `pairing_gate` (async) does the same for the pairing lists and
//!   `version`; `settings_gate` (async) serialises `save_settings` (read →
//!   store → replace), taken before the session mutex.
//! * `spend_cap_gate` (async) serialises `check_spend_cap` (read the cap and
//!   this month's spend → pause or resume). Order: `spend_cap_gate` →
//!   `status_gate` → the session mutex; it is never taken while
//!   `status_gate`, `regen_gate` or `settings_gate` is held.
//! * Every std mutex (`status`, `helper`, `last_focus`, `stop`,
//!   `started_at`, `cli`, `sticky_hidden`) is held only for a copy in or out, never across an await,
//!   and never while another of them is taken.
//! * Stop & Summarize runs on its own task; the `stop` slot is occupied
//!   from the command until that task has its outcome, and while it is the
//!   cached phase reads `summarizing` whatever the session says (the session
//!   only turns `summarizing` once the task reaches it).
//! * Regenerate (Report Studio) runs on its own task too; the `regen` slot
//!   (std) holds its token and a done signal. `regen_gate` (async)
//!   serialises "cancel and await the running one → check idle → occupy
//!   the slot", so two quick clicks leave one run. Start and the exit
//!   cancel the running one through its token.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use worklens_core::capture::policy::CaptureConfig;
use worklens_core::eod::drafts;
use worklens_core::events::ShellFocus;
use worklens_core::llm::{LlmClient, RetryPolicy, Sleeper};
use worklens_core::pairing::{self, BrowserProfile};
use worklens_core::rules::browser_title::browser_family;
use worklens_core::session::{
    CancelToken, LaunchRecovery, Pass2Deps, Phase, Session, SessionDeps, SessionError,
    SessionStatus,
};
use worklens_core::settings::{self, AppSettings};
use worklens_core::store::Store;
use worklens_core::time::{Clock, DayRange, Millis};
use worklens_platform::Platform;

use crate::adapter::{KeystoreFrameKeys, PlatformCapturer};
use crate::clipboard::Clipboard;
use crate::error::{CommandError, session_error_code};
use crate::llm::{LlmHandle, SettingsSender};
use crate::notices::disk::DiskWatch;
use crate::notices::{Condition, NoticeCenter, NoticePayload};
use crate::settings::SettingsHandle;
use crate::startup::StartupFailure;
use crate::ui::{PairingState, ProfileView, SessionView, UiEvent, UiSink};
use crate::window::WindowControl;

/// The longest an exit waits for `Session::shutdown`.
pub const SHUTDOWN_CEILING_MS: u64 = 10_000;

/// At most this many profile names are kept in `wrong_browser`.
pub const MAX_WRONG_BROWSER: usize = 20;

/// The browser native hosts (the IPC listener in production).
pub trait HostLink: Send + Sync {
    /// Asks every connected host's extension to re-report its current tab.
    fn request_resync(&self);
}

#[cfg(unix)]
impl HostLink for worklens_platform::ipc::IpcListener {
    fn request_resync(&self) {
        worklens_platform::ipc::IpcListener::request_resync(self);
    }
}

/// What [`AppCore::new`] is built from.
pub struct CoreParts {
    pub store: Store,
    pub platform: Arc<dyn Platform>,
    pub ui: Arc<dyn UiSink>,
    pub clock: Arc<dyn Clock>,
    pub sleeper: Arc<dyn Sleeper>,
    pub llm: Arc<LlmHandle>,
    pub settings: AppSettings,
    pub zone: crate::zone::Zone,
    pub host_link: Option<Arc<dyn HostLink>>,
}

struct StatusCache {
    view: SessionView,
    phase: Phase,
}

struct StopSlot {
    id: u64,
    cancel: CancelToken,
}

struct RegenSlot {
    id: u64,
    cancel: CancelToken,
    /// Turns true when the regenerate's task has finished.
    done: tokio::sync::watch::Receiver<bool>,
}

/// Signals a Regenerate's end to [`AppCore::cancel_regenerate`] waiters.
pub(crate) struct RegenDone(tokio::sync::watch::Sender<bool>);

impl RegenDone {
    pub(crate) fn finish(self) {
        self.0.send_replace(true);
    }
}

/// Completes once the regenerate behind `done` has finished (its task
/// ended or its sender was dropped).
pub(crate) async fn regenerate_finished(mut done: tokio::sync::watch::Receiver<bool>) {
    let _ = done.wait_for(|d| *d).await;
}

#[derive(Default)]
struct Helper {
    /// Live host connections and the browser each one reported.
    live: BTreeMap<u64, String>,
    /// The live connections whose host is another version than the app.
    outdated: BTreeSet<u64>,
    /// A host of another protocol was refused since the last up-to-date
    /// host connected.
    rejected: bool,
    wrong_browser: BTreeSet<String>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Ends a Start's in-flight mark when dropped.
pub(crate) struct StartGuard<'a>(&'a AppCore);

impl Drop for StartGuard<'_> {
    fn drop(&mut self) {
        self.0.starting.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The session and the shell state around it; see the module docs.
pub struct AppCore {
    pub session: Arc<Session>,
    pub platform: Arc<dyn Platform>,
    pub notices: Arc<NoticeCenter>,
    pub ui: Arc<dyn UiSink>,
    pub settings: SettingsHandle,
    pub llm: Arc<LlmHandle>,
    pub sender: Arc<SettingsSender>,
    pub clock: Arc<dyn Clock>,
    pub zone: crate::zone::Zone,
    pub host_link: Option<Arc<dyn HostLink>>,
    pub(crate) sleeper: Arc<dyn Sleeper>,
    /// Capture's frame key source (the session holds the same one).
    pub(crate) frame_keys: Arc<KeystoreFrameKeys>,
    status: Mutex<StatusCache>,
    status_gate: tokio::sync::Mutex<()>,
    started_at: Mutex<Option<Millis>>,
    degraded: AtomicBool,
    linking: AtomicBool,
    helper: Mutex<Helper>,
    last_focus: Mutex<Option<ShellFocus>>,
    stop: Mutex<Option<StopSlot>>,
    next_stop: AtomicU64,
    regen: Mutex<Option<RegenSlot>>,
    next_regen: AtomicU64,
    /// Held from a Regenerate's cancel-and-await of the previous one until
    /// its own slot is taken.
    regen_gate: tokio::sync::Mutex<()>,
    /// Copy for Email's clipboard, once launch installed it.
    clipboard: OnceLock<Arc<dyn Clipboard>>,
    pairing_gate: tokio::sync::Mutex<u64>,
    /// Held across read → store → replace in `save_settings`.
    settings_gate: tokio::sync::Mutex<()>,
    /// Held across a whole `costs::check_spend_cap` (read spend and cap →
    /// pause or resume), so a poll that read the old cap cannot apply it
    /// after a Raise cap's own check.
    pub(crate) spend_cap_gate: tokio::sync::Mutex<()>,
    quitting: AtomicBool,
    /// Start commands in flight (see [`Self::begin_start`]).
    starting: AtomicUsize,
    /// Set once `Session::shutdown` has returned (see [`Self::shutdown_once`]).
    shut_down: AtomicBool,
    /// Bumped by every hide and show of the main window, so a delayed hide
    /// (the first-close toast) is dropped when anything happened meanwhile.
    window_gen: AtomicU64,
    /// The main window, once launch built it (see [`Self::install_window`]).
    window: OnceLock<Arc<dyn WindowControl>>,
    /// Whether the main window is hidden to the tray.
    window_hidden: AtomicBool,
    /// Bumped when the tray host (the extension) pairs again, so the poll
    /// pushes the tray state to it even when unchanged.
    tray_generation: AtomicU64,
    disk_watch: OnceLock<DiskWatch>,
    /// The `worklens` CLI the browser helper runs through
    /// (`helper::cli_path` at launch).
    cli: Mutex<PathBuf>,
    /// Classes picked this session whose write to the extension's hidden
    /// apps failed: kept hidden in core whatever the extension's list says.
    sticky_hidden: Mutex<BTreeSet<String>>,
}

/// Degraded unless the platform reports focus and capture.
fn degraded_from(platform: &dyn Platform) -> bool {
    let caps = platform.capabilities();
    !(caps.focus && caps.capture)
}

fn profile_view(p: &BrowserProfile, supersedes: Option<i64>) -> ProfileView {
    ProfileView {
        id: p.id,
        browser: p.browser.clone(),
        name: p.name.clone(),
        first_seen_ms: p.first_seen,
        supersedes,
        supported: browser_family(&p.browser).is_some(),
    }
}

impl AppCore {
    /// Opens the session (launch recovery included) and builds the core.
    /// A platform without capture at launch (the null platform) is
    /// degraded with the `Extension{unsupported}` notice.
    pub fn new(parts: CoreParts) -> Result<(Arc<AppCore>, LaunchRecovery), StartupFailure> {
        let settings = SettingsHandle::new(parts.settings);
        let sender = Arc::new(SettingsSender::new(
            parts.llm.clone(),
            settings.clone(),
            parts.clock.clone(),
            parts.sleeper.clone(),
        ));
        // Shared with the keystore probe, which checks the same path.
        let frame_keys = Arc::new(KeystoreFrameKeys::new(parts.platform.clone()));
        let mut deps = SessionDeps::new(
            parts.clock.clone(),
            parts.sleeper.clone(),
            Arc::new(PlatformCapturer::new(
                parts.platform.clone(),
                settings.clone(),
            )),
            sender.clone(),
            frame_keys.clone(),
        );
        // The last hidden-apps list, so a hidden browser's events are
        // dropped from launch on (the extension's list replaces it once read).
        deps.hidden_apps = crate::commands::privacy::cached_hidden_apps(&parts.store);
        deps.capture = CaptureConfig::default()
            .with_period_ms(u64::from(settings.get().capture_period_s) * 1000);
        let session = Session::open(parts.store, deps).map_err(|e| {
            tracing::error!(code = session_error_code(&e), "session could not open");
            StartupFailure::Other(e.to_string())
        })?;
        let recovery = *session.recovery();
        let notices = Arc::new(NoticeCenter::new(parts.ui.clone()));
        let degraded = degraded_from(parts.platform.as_ref());
        if !parts.platform.capabilities().capture {
            notices.set(
                Condition::Extension,
                NoticePayload::extension("unsupported"),
            );
        }
        let view = SessionView {
            rev: 1,
            phase: Phase::Idle.as_str(),
            session_id: None,
            started_at_ms: None,
            paused_until_ms: None,
            away: None,
            capture_paused: Vec::new(),
            degraded,
            linking: true,
        };
        let core = Arc::new(AppCore {
            session: Arc::new(session),
            platform: parts.platform,
            notices,
            ui: parts.ui,
            settings,
            llm: parts.llm,
            sender,
            clock: parts.clock,
            zone: parts.zone,
            host_link: parts.host_link,
            sleeper: parts.sleeper,
            frame_keys,
            status: Mutex::new(StatusCache {
                view,
                phase: Phase::Idle,
            }),
            status_gate: tokio::sync::Mutex::new(()),
            started_at: Mutex::new(None),
            degraded: AtomicBool::new(degraded),
            linking: AtomicBool::new(true),
            helper: Mutex::default(),
            last_focus: Mutex::new(None),
            stop: Mutex::new(None),
            next_stop: AtomicU64::new(0),
            regen: Mutex::new(None),
            next_regen: AtomicU64::new(0),
            regen_gate: tokio::sync::Mutex::new(()),
            clipboard: OnceLock::new(),
            pairing_gate: tokio::sync::Mutex::new(0),
            settings_gate: tokio::sync::Mutex::new(()),
            spend_cap_gate: tokio::sync::Mutex::new(()),
            quitting: AtomicBool::new(false),
            starting: AtomicUsize::new(0),
            shut_down: AtomicBool::new(false),
            window_gen: AtomicU64::new(0),
            window: OnceLock::new(),
            window_hidden: AtomicBool::new(false),
            tray_generation: AtomicU64::new(0),
            disk_watch: OnceLock::new(),
            cli: Mutex::new(crate::helper::cli_path()),
            sticky_hidden: Mutex::default(),
        });
        Ok((core, recovery))
    }

    /// Reads `session.status()`; when anything changed, bumps `rev`, caches
    /// and emits the view. Returns the cached view.
    pub async fn refresh_status(&self) -> SessionView {
        let _gate = self.status_gate.lock().await;
        let status = self.session.status().await;
        self.apply_status(&status)
    }

    fn apply_status(&self, st: &SessionStatus) -> SessionView {
        let phase = if self.stop_in_flight() {
            Phase::Summarizing
        } else {
            st.phase
        };
        let started_at_ms = match phase {
            Phase::Idle => None,
            _ => *lock(&self.started_at),
        };
        let mut cache = lock(&self.status);
        let mut next = SessionView {
            rev: cache.view.rev,
            phase: phase.as_str(),
            session_id: st.session_id,
            started_at_ms,
            paused_until_ms: st.paused_until_ms,
            away: st.away.map(|a| a.as_str()),
            capture_paused: st.capture_paused.iter().map(|r| r.as_str()).collect(),
            degraded: self.degraded.load(Ordering::SeqCst),
            linking: self.linking.load(Ordering::SeqCst),
        };
        if next != cache.view {
            next.rev = cache.view.rev.wrapping_add(1);
            cache.view = next.clone();
            cache.phase = phase;
            self.ui.emit(UiEvent::Session(next));
        }
        cache.view.clone()
    }

    /// The last view, without touching the session.
    pub fn cached_status(&self) -> SessionView {
        lock(&self.status).view.clone()
    }

    /// The phase of [`Self::cached_status`].
    pub fn cached_phase(&self) -> Phase {
        lock(&self.status).phase
    }

    /// Re-reads the pairing lists, bumps `version` and emits them.
    pub async fn emit_pairing(&self) -> Result<PairingState, CommandError> {
        let mut version = self.pairing_gate.lock().await;
        let pending = self.session.pending_profiles().await?;
        let approved = self.session.approved_profiles().await?;
        let ignored = self.session.ignored_profiles().await?;
        let ids: Vec<i64> = pending.iter().chain(&ignored).map(|p| p.id).collect();
        let supersedes = self
            .session
            .with_store(|store| {
                ids.iter()
                    .map(|id| pairing::superseded_by(store, *id).map(|s| (*id, s)))
                    .collect::<Result<BTreeMap<i64, Option<i64>>, _>>()
            })
            .await
            .map_err(SessionError::from)?;
        let (connected_browsers, wrong_browser) = {
            let helper = lock(&self.helper);
            let browsers: BTreeSet<String> = helper.live.values().cloned().collect();
            (
                browsers.into_iter().collect(),
                helper.wrong_browser.iter().cloned().collect(),
            )
        };
        *version = version.wrapping_add(1);
        let view = |list: &[BrowserProfile]| -> Vec<ProfileView> {
            list.iter()
                .map(|p| profile_view(p, supersedes.get(&p.id).copied().flatten()))
                .collect()
        };
        let state = PairingState {
            version: *version,
            pending: view(&pending),
            approved: view(&approved),
            ignored: view(&ignored),
            connected_browsers,
            wrong_browser,
        };
        self.ui.emit(UiEvent::Pairing(state.clone()));
        Ok(state)
    }

    /// Applies `f` to a copy of the settings, validates and stores it, then
    /// makes it current. Saves are serialised, so two saves of different
    /// fields both persist.
    pub async fn save_settings(
        &self,
        f: impl FnOnce(&mut AppSettings),
    ) -> Result<AppSettings, CommandError> {
        let _gate = self.settings_gate.lock().await;
        let mut next = self.settings.get();
        f(&mut next);
        self.session
            .with_store(|store| settings::save(store, &next))
            .await?;
        self.settings.replace(next.clone());
        Ok(next)
    }

    /// What pass 2 needs for `day`: the LLM handle, the default retry policy,
    /// the model, fallbacks and never-include list of the settings, and the
    /// Yesterday's Ref override stored for the day (none when it cannot be
    /// read: the finalized reference is sent). Every session of the day.
    pub async fn pass2_deps(&self, day: DayRange, cancel: CancelToken) -> Pass2Deps {
        let s = self.settings.get();
        let client: Arc<dyn LlmClient> = self.llm.clone();
        let yesterday_override = self
            .session
            .with_store(|store| drafts::yesterday_override(store, day.day))
            .await
            .unwrap_or_else(|e| {
                tracing::warn!(error = %e, code = "yesterday_override_unread", "Yesterday's Ref override not read; finalized ref used");
                None
            });
        Pass2Deps {
            client,
            retry: RetryPolicy::default(),
            model: s.model,
            fallback_models: s.fallback_models,
            never_include: s.never_include,
            day,
            cancel,
            yesterday_override,
            sessions: None,
        }
    }

    // ---- shell state used by the pumps and commands ----

    /// Asks the browser hosts to resync (no-op without a listener).
    pub fn request_resync(&self) {
        if let Some(link) = &self.host_link {
            link.request_resync();
        }
    }

    pub fn degraded(&self) -> bool {
        self.degraded.load(Ordering::SeqCst)
    }

    pub(crate) fn set_degraded(&self, degraded: bool) {
        self.degraded.store(degraded, Ordering::SeqCst);
    }

    /// Recomputes `degraded` from the platform's capabilities.
    pub(crate) fn recompute_degraded(&self) {
        self.set_degraded(degraded_from(self.platform.as_ref()));
    }

    /// Ends "Connecting extension…"; whether it was still on.
    pub(crate) fn end_linking(&self) -> bool {
        self.linking.swap(false, Ordering::SeqCst)
    }

    pub(crate) fn remember_focus(&self, focus: ShellFocus) {
        *lock(&self.last_focus) = Some(focus);
    }

    pub(crate) fn last_focus(&self) -> Option<ShellFocus> {
        lock(&self.last_focus).clone()
    }

    pub(crate) fn note_started(&self, at: Millis) {
        *lock(&self.started_at) = Some(at);
    }

    /// A host connection said `hostHello` (`outdated`: another version than
    /// the app); whether any is live now. An up-to-date host ends a
    /// protocol refusal.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) fn helper_connected(&self, conn: u64, browser: String, outdated: bool) -> bool {
        let mut h = lock(&self.helper);
        h.live.insert(conn, browser);
        if outdated {
            h.outdated.insert(conn);
        } else {
            h.rejected = false;
        }
        !h.live.is_empty()
    }

    /// The browsers with a live native-host connection, sorted.
    pub(crate) fn connected_browsers(&self) -> Vec<String> {
        let helper = lock(&self.helper);
        let set: BTreeSet<String> = helper.live.values().cloned().collect();
        set.into_iter().collect()
    }

    /// A host connection ended; whether any is still live.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) fn helper_disconnected(&self, conn: u64) -> bool {
        let mut h = lock(&self.helper);
        h.live.remove(&conn);
        h.outdated.remove(&conn);
        !h.live.is_empty()
    }

    /// A host of another protocol was refused.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) fn helper_rejected(&self) {
        lock(&self.helper).rejected = true;
    }

    /// Whether "Browser helper outdated" holds: an outdated host is
    /// connected, or a refused one has not been replaced by an up-to-date
    /// host.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) fn helper_outdated(&self) -> bool {
        let h = lock(&self.helper);
        h.rejected || !h.outdated.is_empty()
    }

    /// Adds a wrong-browser profile name (at most [`MAX_WRONG_BROWSER`]);
    /// whether the set changed.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) fn note_wrong_browser(&self, profile: String) -> bool {
        let mut h = lock(&self.helper);
        if h.wrong_browser.contains(&profile) || h.wrong_browser.len() >= MAX_WRONG_BROWSER {
            return false;
        }
        h.wrong_browser.insert(profile)
    }

    fn stop_in_flight(&self) -> bool {
        lock(&self.stop).is_some()
    }

    /// Occupies the stop slot with a fresh token; `None` while a Stop runs.
    pub(crate) fn begin_stop(&self) -> Option<(u64, CancelToken)> {
        let mut slot = lock(&self.stop);
        if slot.is_some() {
            return None;
        }
        let id = self.next_stop.fetch_add(1, Ordering::SeqCst);
        let cancel = CancelToken::new();
        *slot = Some(StopSlot {
            id,
            cancel: cancel.clone(),
        });
        Some((id, cancel))
    }

    /// Frees the stop slot of Stop `id`.
    pub(crate) fn end_stop(&self, id: u64) {
        let mut slot = lock(&self.stop);
        if slot.as_ref().is_some_and(|s| s.id == id) {
            *slot = None;
        }
    }

    /// Cancels the running Stop; whether one was running.
    pub(crate) fn cancel_stop(&self) -> bool {
        match lock(&self.stop).as_ref() {
            Some(s) => {
                s.cancel.cancel();
                true
            }
            None => false,
        }
    }

    /// Serialises Regenerate's cancel-await-occupy (see the module docs).
    pub(crate) async fn regen_gate(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.regen_gate.lock().await
    }

    /// Occupies the regenerate slot with a fresh token (the caller holds
    /// [`Self::regen_gate`] and has awaited the previous run).
    pub(crate) fn begin_regenerate(&self) -> (u64, CancelToken, RegenDone) {
        let id = self.next_regen.fetch_add(1, Ordering::SeqCst);
        let cancel = CancelToken::new();
        let (tx, rx) = tokio::sync::watch::channel(false);
        *lock(&self.regen) = Some(RegenSlot {
            id,
            cancel: cancel.clone(),
            done: rx,
        });
        (id, cancel, RegenDone(tx))
    }

    /// [`Self::begin_regenerate`], then `quitting` read again: an exit
    /// whose `cancel_regenerate` ran before the slot was taken saw no run
    /// to cancel, so the slot is freed and `None` returned. `quitting` is
    /// set (SeqCst) before the exit takes the `regen` lock, and read here
    /// after this call took it, so one side always sees the other.
    pub(crate) fn try_begin_regenerate(&self) -> Option<(u64, CancelToken, RegenDone)> {
        let (id, cancel, done) = self.begin_regenerate();
        if self.quitting.load(Ordering::SeqCst) {
            cancel.cancel();
            self.end_regenerate(id);
            done.finish();
            return None;
        }
        Some((id, cancel, done))
    }

    /// Frees the regenerate slot of run `id`.
    pub(crate) fn end_regenerate(&self, id: u64) {
        let mut slot = lock(&self.regen);
        if slot.as_ref().is_some_and(|s| s.id == id) {
            *slot = None;
        }
    }

    /// Cancels the running Regenerate; its done signal to await, or `None`
    /// when none runs.
    pub(crate) fn cancel_regenerate(&self) -> Option<tokio::sync::watch::Receiver<bool>> {
        lock(&self.regen).as_ref().map(|s| {
            s.cancel.cancel();
            s.done.clone()
        })
    }

    /// Whether a Regenerate is running.
    pub fn regenerating(&self) -> bool {
        lock(&self.regen).is_some()
    }

    /// Copy for Email's clipboard; the first install wins.
    pub fn install_clipboard(&self, clipboard: Arc<dyn Clipboard>) {
        let _ = self.clipboard.set(clipboard);
    }

    /// The installed clipboard (`None` before launch installed one).
    pub fn clipboard(&self) -> Option<Arc<dyn Clipboard>> {
        self.clipboard.get().cloned()
    }

    /// See `sticky_hidden`.
    pub(crate) fn sticky_hidden(&self) -> Vec<String> {
        lock(&self.sticky_hidden).iter().cloned().collect()
    }

    pub(crate) fn stick_hidden(&self, class: &str) {
        lock(&self.sticky_hidden).insert(class.to_owned());
    }

    pub(crate) fn unstick_hidden(&self, class: &str) {
        lock(&self.sticky_hidden).remove(class);
    }

    /// The `worklens` CLI for the browser helper commands.
    pub fn cli_path(&self) -> PathBuf {
        lock(&self.cli).clone()
    }

    /// Points the browser helper commands at another CLI (tests: a stub
    /// script in a temp dir, never the real one).
    #[cfg(test)]
    pub(crate) fn set_cli_path(&self, path: PathBuf) {
        *lock(&self.cli) = path;
    }

    /// Where the disk recheck measures; the first install wins.
    pub fn install_disk_watch(&self, watch: DiskWatch) {
        let _ = self.disk_watch.set(watch);
    }

    pub fn disk_watch(&self) -> Option<&DiskWatch> {
        self.disk_watch.get()
    }

    pub fn is_quitting(&self) -> bool {
        self.quitting.load(Ordering::SeqCst)
    }

    /// `quitting` without the shutdown (a test stands in an exit whose
    /// shutdown has not reached the session yet).
    #[cfg(test)]
    pub(crate) fn mark_quitting(&self) {
        self.quitting.store(true, Ordering::SeqCst);
    }

    /// Whether [`Self::shutdown_once`] has finished.
    pub fn is_shut_down(&self) -> bool {
        self.shut_down.load(Ordering::SeqCst)
    }

    /// The app is exiting: sets `quitting` (the poll and the timers end),
    /// cancels a running Stop (its token, for a Stop that has not reached
    /// the session yet; `Session::shutdown` cancels and awaits one that
    /// has) and a running Regenerate (its token; it is awaited before the
    /// session shuts down, so it writes nothing afterwards), then runs
    /// `Session::shutdown` (closes the open rows, spills the
    /// frames held in memory, encrypted), waiting at most
    /// [`SHUTDOWN_CEILING_MS`] (then it logs and gives up, so an exit never
    /// hangs on a keyring or disk that does not answer). Only the first
    /// caller does this and gets `true`; later callers return `false` at
    /// once. A shutdown error is logged by code.
    pub async fn shutdown_once(&self) -> bool {
        if self.quitting.swap(true, Ordering::SeqCst) {
            return false;
        }
        if self.cancel_stop() {
            tracing::info!("exit: Stop & Summarize cancelled");
        }
        let regen = self.cancel_regenerate();
        if regen.is_some() {
            tracing::info!("exit: Regenerate cancelled");
        }
        use futures_util::future::{Either, select};
        let shutdown = std::pin::pin!(async {
            if let Some(done) = regen {
                regenerate_finished(done).await;
            }
            self.session.shutdown().await
        });
        let ceiling = self.sleeper.sleep_ms(SHUTDOWN_CEILING_MS);
        match select(shutdown, ceiling).await {
            Either::Left((Ok(spilled), _)) => tracing::info!(spilled, "session shut down"),
            Either::Left((Err(e), _)) => {
                tracing::error!(code = session_error_code(&e), "shutdown failed");
            }
            Either::Right(_) => tracing::error!(
                code = "shutdown_timeout",
                ceiling_ms = SHUTDOWN_CEILING_MS,
                "shutdown did not finish; exiting anyway"
            ),
        }
        self.shut_down.store(true, Ordering::SeqCst);
        true
    }

    /// Marks a Start as in flight until the guard drops (after the status
    /// cache is refreshed), so a close meanwhile hides instead of quitting.
    pub(crate) fn begin_start(&self) -> StartGuard<'_> {
        self.starting.fetch_add(1, Ordering::SeqCst);
        StartGuard(self)
    }

    /// Whether a Start command is between its first step and its cache
    /// refresh.
    pub fn start_in_flight(&self) -> bool {
        self.starting.load(Ordering::SeqCst) > 0
    }

    /// The current window generation.
    pub(crate) fn window_gen(&self) -> u64 {
        self.window_gen.load(Ordering::SeqCst)
    }

    /// Starts a new window generation (a hide or a show happened).
    pub(crate) fn bump_window_gen(&self) {
        self.window_gen.fetch_add(1, Ordering::SeqCst);
    }

    /// The main window, for the pumps that show it (the tray going away, a
    /// second launch); the first install wins.
    pub fn install_window(&self, win: Arc<dyn WindowControl>) {
        let _ = self.window.set(win);
    }

    pub(crate) fn window(&self) -> Option<&Arc<dyn WindowControl>> {
        self.window.get()
    }

    /// The tray generation (see [`Self::rearm_tray`]).
    pub(crate) fn tray_generation(&self) -> u64 {
        self.tray_generation.load(Ordering::SeqCst)
    }

    /// The tray host paired again and shows its default state: the next
    /// poll pushes the current state whatever was pushed before.
    pub(crate) fn rearm_tray(&self) {
        self.tray_generation.fetch_add(1, Ordering::SeqCst);
    }

    /// Whether the main window is hidden to the tray.
    pub fn window_hidden(&self) -> bool {
        self.window_hidden.load(Ordering::SeqCst)
    }

    pub(crate) fn set_window_hidden(&self, hidden: bool) {
        self.window_hidden.store(hidden, Ordering::SeqCst);
    }

    /// A session error from a pump or command: a full disk raises
    /// `DiskFull` and pauses capture; anything else logs its code only.
    pub(crate) async fn session_error(&self, context: &'static str, e: &SessionError) {
        if e.is_disk_full() {
            crate::notices::map::raise_disk_full(self).await;
        }
        tracing::warn!(context, code = session_error_code(e), "session error");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{T0, TestCore};

    #[tokio::test]
    async fn save_settings_validates_stores_and_applies() {
        let t = TestCore::build();
        let saved = t
            .core
            .save_settings(|s| s.model = "vendor/other".into())
            .await
            .expect("saved");
        assert_eq!(saved.model, "vendor/other");
        assert_eq!(t.core.settings.get().model, "vendor/other");
        let stored = t
            .core
            .session
            .with_store(settings::load)
            .await
            .expect("load");
        assert_eq!(stored.model, "vendor/other");

        let err = t
            .core
            .save_settings(|s| s.capture_period_s = 5)
            .await
            .expect_err("out of range");
        assert_eq!(
            (err.code, err.message.as_str()),
            ("validation", "30 to 300 seconds")
        );
        assert_eq!(t.core.settings.get().capture_period_s, 60, "unchanged");
    }

    #[tokio::test]
    async fn concurrent_saves_of_different_fields_both_persist() {
        use futures_util::FutureExt;
        let t = TestCore::build();
        let core = t.core.clone();
        let mut inner_done = false;
        t.core
            .save_settings(|s| {
                s.model = "vendor/a".into();
                // A second save runs while this one is between its read and
                // its write (it completes here unless it has to wait).
                inner_done = core
                    .save_settings(|s| s.capture_period_s = 120)
                    .now_or_never()
                    .is_some();
            })
            .await
            .expect("outer save");
        if !inner_done {
            t.core
                .save_settings(|s| s.capture_period_s = 120)
                .await
                .expect("inner save, after the outer one");
        }
        let stored = t
            .core
            .session
            .with_store(settings::load)
            .await
            .expect("load");
        assert_eq!(
            (stored.model.as_str(), stored.capture_period_s),
            ("vendor/a", 120),
            "both fields stored"
        );
        let current = t.core.settings.get();
        assert_eq!(
            (current.model.as_str(), current.capture_period_s),
            ("vendor/a", 120)
        );
    }

    #[tokio::test]
    async fn pass2_deps_follow_the_settings() {
        let t = TestCore::build();
        t.core
            .save_settings(|s| {
                s.model = "vendor/main".into();
                s.fallback_models = vec!["vendor/fb".into()];
                s.never_include = vec!["Project Zebra".into()];
            })
            .await
            .expect("saved");
        let day = t.core.zone.today(T0);
        let deps = t.core.pass2_deps(day, CancelToken::new()).await;
        assert_eq!(deps.model, "vendor/main");
        assert_eq!(deps.fallback_models, vec!["vendor/fb".to_string()]);
        assert_eq!(deps.never_include, vec!["Project Zebra".to_string()]);
        assert_eq!(deps.day, day);
        assert_eq!(deps.retry, RetryPolicy::default());
        assert_eq!(deps.yesterday_override, None);
        assert_eq!(deps.sessions, None, "every session of the day");

        t.core
            .session
            .with_store(|s| drafts::set_yesterday_override(s, day.day, "Done: edited"))
            .await
            .expect("override stored");
        let deps = t.core.pass2_deps(day, CancelToken::new()).await;
        assert_eq!(deps.yesterday_override.as_deref(), Some("Done: edited"));
        let next = DayRange::in_zone(day.day.succ_opt().unwrap(), &chrono::Utc);
        let deps = t.core.pass2_deps(next, CancelToken::new()).await;
        assert_eq!(deps.yesterday_override, None, "the override is per day");
    }

    #[tokio::test]
    async fn an_unchanged_status_keeps_its_rev_and_emits_nothing() {
        let t = TestCore::build();
        let first = t.core.refresh_status().await;
        let emitted = t.sink.sessions().len();
        let again = t.core.refresh_status().await;
        assert_eq!(first, again);
        assert_eq!(t.sink.sessions().len(), emitted);
        t.core.end_linking();
        let next = t.core.refresh_status().await;
        assert_eq!(next.rev, first.rev + 1);
        assert_eq!(t.sink.sessions().last(), Some(&next));
        assert_eq!(t.core.cached_phase(), Phase::Idle);
    }
}
