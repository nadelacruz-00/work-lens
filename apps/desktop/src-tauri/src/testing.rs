//! Test doubles shared by the desktop crate's unit tests.

// The fakes are shared by later tasks' tests; not every helper is used yet.
#![allow(dead_code)]

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use futures_util::stream;
use tokio::sync::mpsc;
use worklens_core::BoxFuture;
use worklens_core::llm::error::LlmError;
use worklens_core::llm::types::{LlmCompletion, LlmRequest};
use worklens_core::llm::{FakeLlmClient, KeyInfo, LlmClient};
use worklens_core::secret::Secret;
use worklens_core::session::LaunchRecovery;
use worklens_core::settings::AppSettings;
use worklens_core::store::Store;
use worklens_core::time::{FakeClock, FakeTimer, Millis};
use worklens_platform::{
    BoxStream, Capabilities, CaptureError, CaptureRequest, CapturedFrame, ExtensionSettings,
    ExtensionSettingsPatch, Keystore, KeystoreError, MemoryKeystore, Platform, PlatformEvent,
    SecretItem, TrayAction, TrayState,
};

use crate::core::{AppCore, CoreParts, HostLink};
use crate::llm::LlmHandle;
use crate::notices::NoticeChange;
use crate::ui::{PairingState, SessionView, SummaryEvent, UiEvent, UiSink};
use crate::zone::Zone;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A [`MemoryKeystore`] that counts `set` calls and yields inside `get`, so
/// two unserialised callers would both see an empty keystore.
/// `set_locked(true)` makes every call answer `Unavailable` (a locked
/// keyring) until unlocked.
#[derive(Default)]
pub struct CountingKeystore {
    inner: MemoryKeystore,
    sets: AtomicUsize,
    locked: AtomicBool,
    broken: AtomicBool,
    refuses_writes: AtomicBool,
    gets: AtomicUsize,
    /// While true, `get` waits (a keyring that never answers).
    held: tokio::sync::watch::Sender<bool>,
}

impl CountingKeystore {
    /// While held, every `get` waits until released.
    pub fn set_held(&self, held: bool) {
        self.held.send_replace(held);
    }
    /// `get` calls so far (every answer counts, failed ones too).
    pub fn gets(&self) -> usize {
        self.gets.load(Ordering::SeqCst)
    }
    /// While true, `get` answers but `set` fails (a keyring that reads but
    /// cannot store a new item).
    pub fn set_refuses_writes(&self, refuses: bool) {
        self.refuses_writes.store(refuses, Ordering::SeqCst);
    }
    /// Every call answers a backend error (not `Unavailable`) until cleared.
    pub fn set_broken(&self, broken: bool) {
        self.broken.store(broken, Ordering::SeqCst);
    }
    pub fn sets(&self) -> usize {
        self.sets.load(Ordering::SeqCst)
    }
    pub fn inner(&self) -> &MemoryKeystore {
        &self.inner
    }
    pub fn set_locked(&self, locked: bool) {
        self.locked.store(locked, Ordering::SeqCst);
    }
    fn check(&self) -> Result<(), KeystoreError> {
        if self.broken.load(Ordering::SeqCst) {
            return Err(KeystoreError::Backend("fake: broken".into()));
        }
        if self.locked.load(Ordering::SeqCst) {
            Err(KeystoreError::Unavailable("fake: locked".into()))
        } else {
            Ok(())
        }
    }
}

impl Keystore for CountingKeystore {
    fn get(
        &self,
        item: SecretItem,
    ) -> BoxFuture<'_, Result<Option<Secret<Vec<u8>>>, KeystoreError>> {
        Box::pin(async move {
            self.gets.fetch_add(1, Ordering::SeqCst);
            let mut held = self.held.subscribe();
            let _ = held.wait_for(|h| !*h).await;
            self.check()?;
            let found = self.inner.get(item).await;
            tokio::task::yield_now().await;
            found
        })
    }
    fn set<'a>(
        &'a self,
        item: SecretItem,
        value: &'a [u8],
    ) -> BoxFuture<'a, Result<(), KeystoreError>> {
        Box::pin(async move {
            self.check()?;
            if self.refuses_writes.load(Ordering::SeqCst) {
                return Err(KeystoreError::Backend("fake: write refused".into()));
            }
            self.sets.fetch_add(1, Ordering::SeqCst);
            self.inner.set(item, value).await
        })
    }
    fn delete(&self, item: SecretItem) -> BoxFuture<'_, Result<(), KeystoreError>> {
        Box::pin(async move {
            self.check()?;
            self.inner.delete(item).await
        })
    }
}

/// A scriptable [`Platform`]: events and tray actions come from the
/// senders, calls are recorded, results are queued. Unlike a real backend,
/// `events()` can be called again (a relaunched core over the same fake):
/// each call returns a new stream that gets the later `send_event`s, and
/// the previous stream ends.
pub struct FakePlatform {
    event_tx: Mutex<mpsc::UnboundedSender<PlatformEvent>>,
    event_rx: Mutex<Option<mpsc::UnboundedReceiver<PlatformEvent>>>,
    tray_tx: mpsc::UnboundedSender<TrayAction>,
    tray_rx: Mutex<Option<mpsc::UnboundedReceiver<TrayAction>>>,
    requests: Mutex<Vec<CaptureRequest>>,
    captures: Mutex<VecDeque<Result<CapturedFrame, CaptureError>>>,
    tray_states: Mutex<Vec<TrayState>>,
    caps: Mutex<Capabilities>,
    keystore: CountingKeystore,
    relinks: AtomicUsize,
    picks: Mutex<VecDeque<Result<String, CaptureError>>>,
    tray_hangs: AtomicBool,
    tray_refuses: AtomicBool,
    ext_settings: Mutex<ExtensionSettings>,
    settings_patches: Mutex<Vec<ExtensionSettingsPatch>>,
    settings_error: Mutex<Option<CaptureError>>,
    /// Whether a pick adds its class to `hidden_apps` (the extension skips
    /// it when disabled mid-pick).
    pick_writes_list: AtomicBool,
    /// While set, `set_extension_settings` fails (reads still answer).
    writes_fail: AtomicBool,
}

impl Default for FakePlatform {
    fn default() -> Self {
        Self::new()
    }
}

impl FakePlatform {
    pub fn new() -> Self {
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let (tray_tx, tray_rx) = mpsc::unbounded_channel();
        Self {
            event_tx: Mutex::new(event_tx),
            event_rx: Mutex::new(Some(event_rx)),
            tray_tx,
            tray_rx: Mutex::new(Some(tray_rx)),
            requests: Mutex::default(),
            captures: Mutex::default(),
            tray_states: Mutex::default(),
            caps: Mutex::new(Capabilities {
                focus: true,
                capture: true,
                picker: true,
            }),
            keystore: CountingKeystore::default(),
            relinks: AtomicUsize::new(0),
            picks: Mutex::default(),
            tray_hangs: AtomicBool::new(false),
            tray_refuses: AtomicBool::new(false),
            ext_settings: Mutex::new(ExtensionSettings {
                hidden_apps: Vec::new(),
                idle_threshold_minutes: 5,
            }),
            settings_patches: Mutex::default(),
            settings_error: Mutex::new(None),
            pick_writes_list: AtomicBool::new(true),
            writes_fail: AtomicBool::new(false),
        }
    }

    /// Sends an event down the `events()` stream.
    pub fn send_event(&self, e: PlatformEvent) {
        let _ = lock(&self.event_tx).send(e);
    }
    /// Sends an action down the `tray_actions()` stream.
    pub fn send_tray(&self, a: TrayAction) {
        let _ = self.tray_tx.send(a);
    }
    /// Queues the answer of the next `capture_focused`.
    pub fn push_capture(&self, r: Result<CapturedFrame, CaptureError>) {
        lock(&self.captures).push_back(r);
    }
    /// Queues the answer of the next `pick_window`.
    pub fn push_pick(&self, r: Result<String, CaptureError>) {
        lock(&self.picks).push_back(r);
    }
    pub fn set_capabilities(&self, c: Capabilities) {
        *lock(&self.caps) = c;
    }
    /// Every `capture_focused` request, in call order.
    pub fn capture_requests(&self) -> Vec<CaptureRequest> {
        lock(&self.requests).clone()
    }
    /// Every `set_tray` state, in call order.
    pub fn tray_states(&self) -> Vec<TrayState> {
        lock(&self.tray_states).clone()
    }
    /// While true, `set_tray` records the state and never returns (a hung
    /// gnome-shell).
    pub fn set_tray_hangs(&self, hangs: bool) {
        self.tray_hangs.store(hangs, Ordering::SeqCst);
    }
    /// While true, `set_tray` records the state and reports it not
    /// delivered (the extension gone or unpaired).
    pub fn set_tray_refuses(&self, refuses: bool) {
        self.tray_refuses.store(refuses, Ordering::SeqCst);
    }
    /// The in-memory extension settings (what the extension's GSettings
    /// would hold).
    pub fn extension_settings_now(&self) -> ExtensionSettings {
        lock(&self.ext_settings).clone()
    }
    /// Replaces the in-memory extension settings.
    pub fn set_extension_settings_now(&self, s: ExtensionSettings) {
        *lock(&self.ext_settings) = s;
    }
    /// Every `set_extension_settings` patch, in call order.
    pub fn settings_patches(&self) -> Vec<ExtensionSettingsPatch> {
        lock(&self.settings_patches).clone()
    }
    /// While set, `extension_settings` and `set_extension_settings` fail
    /// with this error (a patch is still recorded, never applied).
    pub fn set_settings_error(&self, e: Option<CaptureError>) {
        *lock(&self.settings_error) = e;
    }
    /// Whether a successful pick adds its class to the hidden apps.
    pub fn set_pick_writes_list(&self, writes: bool) {
        self.pick_writes_list.store(writes, Ordering::SeqCst);
    }
    /// While true, `set_extension_settings` fails with a backend error (the
    /// patch is still recorded, never applied).
    pub fn set_settings_writes_fail(&self, fail: bool) {
        self.writes_fail.store(fail, Ordering::SeqCst);
    }
    pub fn relink_count(&self) -> usize {
        self.relinks.load(Ordering::SeqCst)
    }
    pub fn counting_keystore(&self) -> &CountingKeystore {
        &self.keystore
    }
}

fn drain<T: Send + 'static>(rx: Option<mpsc::UnboundedReceiver<T>>) -> BoxStream<'static, T> {
    match rx {
        Some(rx) => Box::pin(stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|v| (v, rx))
        })),
        None => Box::pin(stream::empty()),
    }
}

impl Platform for FakePlatform {
    fn events(&self) -> BoxStream<'static, PlatformEvent> {
        let first = lock(&self.event_rx).take();
        let rx = first.unwrap_or_else(|| {
            let (tx, rx) = mpsc::unbounded_channel();
            *lock(&self.event_tx) = tx;
            rx
        });
        drain(Some(rx))
    }
    fn capture_focused<'a>(
        &'a self,
        req: CaptureRequest,
    ) -> BoxFuture<'a, Result<CapturedFrame, CaptureError>> {
        lock(&self.requests).push(req);
        let next = lock(&self.captures).pop_front();
        Box::pin(async move {
            next.unwrap_or_else(|| Err(CaptureError::Backend("fake: no scripted capture".into())))
        })
    }
    fn pick_window<'a>(&'a self) -> BoxFuture<'a, Result<String, CaptureError>> {
        let next = lock(&self.picks).pop_front();
        // Like the extension: a picked class joins its hidden-apps list.
        if let Some(Ok(class)) = next
            .as_ref()
            .filter(|_| self.pick_writes_list.load(Ordering::SeqCst))
        {
            let mut cur = lock(&self.ext_settings);
            if !cur.hidden_apps.contains(class) {
                cur.hidden_apps.push(class.clone());
            }
        }
        Box::pin(async move {
            next.unwrap_or_else(|| Err(CaptureError::Backend("fake: no scripted pick".into())))
        })
    }
    fn keystore(&self) -> &dyn Keystore {
        &self.keystore
    }
    fn capabilities(&self) -> Capabilities {
        *lock(&self.caps)
    }
    fn set_tray<'a>(&'a self, state: &'a TrayState) -> BoxFuture<'a, bool> {
        lock(&self.tray_states).push(state.clone());
        let hangs = self.tray_hangs.load(Ordering::SeqCst);
        let delivered = !self.tray_refuses.load(Ordering::SeqCst);
        Box::pin(async move {
            if hangs {
                std::future::pending::<()>().await;
            }
            delivered
        })
    }
    fn tray_actions(&self) -> BoxStream<'static, TrayAction> {
        drain(lock(&self.tray_rx).take())
    }
    fn relink(&self) -> BoxFuture<'_, ()> {
        self.relinks.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {})
    }
    fn extension_settings(&self) -> BoxFuture<'_, Result<ExtensionSettings, CaptureError>> {
        let result = match lock(&self.settings_error).clone() {
            Some(e) => Err(e),
            None => Ok(lock(&self.ext_settings).clone()),
        };
        Box::pin(async move { result })
    }
    fn set_extension_settings<'a>(
        &'a self,
        patch: &'a ExtensionSettingsPatch,
    ) -> BoxFuture<'a, Result<(), CaptureError>> {
        lock(&self.settings_patches).push(patch.clone());
        let write_error = self
            .writes_fail
            .load(Ordering::SeqCst)
            .then(|| CaptureError::Backend("fake: write refused".into()));
        let result = match lock(&self.settings_error).clone().or(write_error) {
            Some(e) => Err(e),
            None if patch
                .idle_threshold_minutes
                .is_some_and(|m| !(1..=30).contains(&m)) =>
            {
                // All or nothing, like the extension.
                Err(CaptureError::BadArgs("idleThresholdMinutes".into()))
            }
            None => {
                let mut cur = lock(&self.ext_settings);
                // Same rules as the extension: deduplicated, own app never stored.
                if let Some(apps) = &patch.hidden_apps {
                    let mut list: Vec<String> = Vec::new();
                    for a in apps {
                        if !a.is_empty() && a != "com.nadelacruz.worklens" && !list.contains(a) {
                            list.push(a.clone());
                        }
                    }
                    cur.hidden_apps = list;
                }
                if let Some(m) = patch.idle_threshold_minutes {
                    cur.idle_threshold_minutes = m;
                }
                Ok(())
            }
        };
        Box::pin(async move { result })
    }
}

/// A [`crate::window::WindowControl`] that records its calls. `exits` pairs
/// each exit code with whether the watched core had finished its shutdown
/// at that moment.
#[derive(Default)]
pub struct FakeWindow {
    hides: AtomicUsize,
    shows: AtomicUsize,
    exits: Mutex<Vec<(i32, bool)>>,
    core: Mutex<Option<std::sync::Weak<AppCore>>>,
}

impl FakeWindow {
    /// A window whose exits record `core.is_shut_down()`.
    pub fn watching(core: &Arc<AppCore>) -> Arc<Self> {
        let w = Arc::new(Self::default());
        *lock(&w.core) = Some(Arc::downgrade(core));
        w
    }
    pub fn hides(&self) -> usize {
        self.hides.load(Ordering::SeqCst)
    }
    pub fn shows(&self) -> usize {
        self.shows.load(Ordering::SeqCst)
    }
    /// `(code, shut down before the exit)` per `exit` call.
    pub fn exits(&self) -> Vec<(i32, bool)> {
        lock(&self.exits).clone()
    }
}

impl crate::window::WindowControl for FakeWindow {
    fn hide(&self) -> Result<(), String> {
        self.hides.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn show_and_focus(&self) -> Result<(), String> {
        self.shows.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn exit(&self, code: i32) {
        let shut_down = lock(&self.core)
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .is_some_and(|c| c.is_shut_down());
        lock(&self.exits).push((code, shut_down));
    }
}

/// Records every [`UiEvent`].
#[derive(Default)]
pub struct RecordingSink {
    events: Mutex<Vec<UiEvent>>,
}

impl RecordingSink {
    pub fn events(&self) -> Vec<UiEvent> {
        lock(&self.events).clone()
    }
    pub fn clear(&self) {
        lock(&self.events).clear();
    }
    pub fn notices(&self) -> Vec<NoticeChange> {
        self.events()
            .into_iter()
            .filter_map(|e| match e {
                UiEvent::Notice(n) => Some(n),
                _ => None,
            })
            .collect()
    }
    pub fn sessions(&self) -> Vec<SessionView> {
        self.events()
            .into_iter()
            .filter_map(|e| match e {
                UiEvent::Session(v) => Some(v),
                _ => None,
            })
            .collect()
    }
    pub fn pairings(&self) -> Vec<PairingState> {
        self.events()
            .into_iter()
            .filter_map(|e| match e {
                UiEvent::Pairing(v) => Some(v),
                _ => None,
            })
            .collect()
    }
    pub fn toasts(&self) -> Vec<String> {
        self.events()
            .into_iter()
            .filter_map(|e| match e {
                UiEvent::Toast(t) => Some(t),
                _ => None,
            })
            .collect()
    }
    /// The payloads of every `WindowHidden` event, in order.
    pub fn window_hidden(&self) -> Vec<bool> {
        self.events()
            .into_iter()
            .filter_map(|e| match e {
                UiEvent::WindowHidden(h) => Some(h),
                _ => None,
            })
            .collect()
    }
    pub fn summaries(&self) -> Vec<SummaryEvent> {
        self.events()
            .into_iter()
            .filter_map(|e| match e {
                UiEvent::Summary(v) => Some(v),
                _ => None,
            })
            .collect()
    }
}

impl UiSink for RecordingSink {
    fn emit(&self, event: UiEvent) {
        lock(&self.events).push(event);
    }
}

/// Counts `request_resync` calls.
#[derive(Default)]
pub struct FakeHostLink {
    resyncs: AtomicUsize,
}

impl FakeHostLink {
    pub fn resyncs(&self) -> usize {
        self.resyncs.load(Ordering::SeqCst)
    }
}

impl HostLink for FakeHostLink {
    fn request_resync(&self) {
        self.resyncs.fetch_add(1, Ordering::SeqCst);
    }
}

/// An LLM that never answers (counts the requests it got).
#[derive(Default)]
pub struct NeverLlm {
    requests: AtomicUsize,
}

impl NeverLlm {
    pub fn requests(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }
}

impl LlmClient for NeverLlm {
    fn complete<'a>(
        &'a self,
        _req: &'a LlmRequest,
    ) -> BoxFuture<'a, Result<LlmCompletion, LlmError>> {
        self.requests.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::pending())
    }
    fn key_info<'a>(&'a self) -> BoxFuture<'a, Result<KeyInfo, LlmError>> {
        Box::pin(std::future::pending())
    }
}

/// An LLM that holds every call until [`HeldLlm::release`], then answers
/// from `inner`.
pub struct HeldLlm {
    inner: Arc<FakeLlmClient>,
    held: tokio::sync::watch::Sender<bool>,
}

impl HeldLlm {
    pub fn new(inner: Arc<FakeLlmClient>) -> Self {
        Self {
            inner,
            held: tokio::sync::watch::Sender::new(true),
        }
    }
    pub fn release(&self) {
        self.held.send_replace(false);
    }
}

impl LlmClient for HeldLlm {
    fn complete<'a>(
        &'a self,
        req: &'a LlmRequest,
    ) -> BoxFuture<'a, Result<LlmCompletion, LlmError>> {
        Box::pin(async move {
            let mut held = self.held.subscribe();
            let _ = held.wait_for(|h| !*h).await;
            self.inner.complete(req).await
        })
    }
    fn key_info<'a>(&'a self) -> BoxFuture<'a, Result<KeyInfo, LlmError>> {
        Box::pin(async move { self.inner.key_info().await })
    }
}

/// A 16×16 white JPEG (decodes, so the capture policy keeps it).
pub const WHITE_JPEG: &[u8] = include_bytes!("testdata/white16.jpg");

/// A CLI path that never exists (`TestCore`'s default).
pub fn no_cli() -> std::path::PathBuf {
    std::env::temp_dir()
        .join("worklens-tests-no-such-dir")
        .join("worklens")
}

/// 2027-01-15 08:00:00 UTC.
pub const T0: Millis = 1_800_000_000_000;
pub const MIN: Millis = 60_000;

/// The pieces of a test core before it is built; tweak `parts` (store,
/// platform) first.
pub struct Rig {
    pub parts: CoreParts,
    pub platform: Arc<FakePlatform>,
    pub sink: Arc<RecordingSink>,
    pub llm: Arc<FakeLlmClient>,
    pub clock: FakeClock,
    pub timer: FakeTimer,
    pub host: Arc<FakeHostLink>,
}

impl Rig {
    /// An in-memory store, the [`FakePlatform`], a [`FakeLlmClient`] in the
    /// LLM handle, a fake clock at [`T0`] driving a [`FakeTimer`], UTC.
    pub fn new() -> Self {
        Self::with_platform(Arc::new(FakePlatform::new()))
    }

    pub fn with_platform(platform: Arc<FakePlatform>) -> Self {
        let store = match Store::open_in_memory() {
            Ok(s) => s,
            Err(e) => panic!("in-memory store: {e}"),
        };
        Self::over(store, platform)
    }

    pub fn over(store: Store, platform: Arc<FakePlatform>) -> Self {
        let sink = Arc::new(RecordingSink::default());
        let llm = Arc::new(FakeLlmClient::new());
        let handle = Arc::new(LlmHandle::new());
        handle.set(Some(llm.clone()));
        let clock = FakeClock::new(T0);
        let timer = FakeTimer::new(clock.clone());
        let host = Arc::new(FakeHostLink::default());
        let parts = CoreParts {
            store,
            platform: platform.clone(),
            ui: sink.clone(),
            clock: Arc::new(clock.clone()),
            sleeper: Arc::new(timer.clone()),
            llm: handle,
            settings: AppSettings::default(),
            zone: Zone::Fixed(
                chrono::FixedOffset::east_opt(0).unwrap_or_else(|| panic!("utc offset")),
            ),
            host_link: Some(host.clone()),
        };
        Self {
            parts,
            platform,
            sink,
            llm,
            clock,
            timer,
            host,
        }
    }

    /// Splits off the parts; the rest becomes the test core once built.
    fn split(
        self,
    ) -> (
        CoreParts,
        impl FnOnce((Arc<AppCore>, LaunchRecovery)) -> TestCore,
    ) {
        let Rig {
            parts,
            platform,
            sink,
            llm,
            clock,
            timer,
            host,
        } = self;
        (parts, move |(core, recovery)| {
            // No test may run the real `worklens` CLI: a path that does
            // not exist until a test points it at its own stub.
            core.set_cli_path(no_cli());
            TestCore {
                core,
                recovery,
                platform,
                sink,
                llm,
                clock,
                timer,
                host,
            }
        })
    }

    /// `AppCore::new`.
    pub fn build(self) -> TestCore {
        let (parts, finish) = self.split();
        match AppCore::new(parts) {
            Ok(built) => finish(built),
            Err(e) => panic!("core: {e:?}"),
        }
    }

    /// The launch path (`startup::launch_core`).
    pub async fn launch(self) -> TestCore {
        self.launch_with_disk(None).await
    }

    /// [`Self::launch`] with the disk watch `launch_core` installs.
    pub async fn launch_with_disk(self, disk: Option<crate::notices::disk::DiskWatch>) -> TestCore {
        let (parts, finish) = self.split();
        match crate::startup::launch_core(parts, disk).await {
            Ok(built) => finish(built),
            Err(e) => panic!("launch: {e:?}"),
        }
    }
}

impl Default for Rig {
    fn default() -> Self {
        Self::new()
    }
}

/// A core over fakes, as `Rig` built it.
pub struct TestCore {
    pub core: Arc<AppCore>,
    pub recovery: LaunchRecovery,
    pub platform: Arc<FakePlatform>,
    pub sink: Arc<RecordingSink>,
    pub llm: Arc<FakeLlmClient>,
    pub clock: FakeClock,
    pub timer: FakeTimer,
    pub host: Arc<FakeHostLink>,
}

impl TestCore {
    pub fn build() -> Self {
        Rig::new().build()
    }

    /// The day's shell and manual rows (`events::render_day`, UTC), one
    /// `HH:MM–HH:MM  app  title` line each; open rows end now.
    pub async fn timeline(&self) -> String {
        let clock = self.clock.clone();
        let rendered = self
            .core
            .session
            .with_store(|s| worklens_core::events::render_day(s, None, 0, &clock))
            .await;
        match rendered {
            Ok(t) => t,
            Err(e) => panic!("render_day: {e}"),
        }
    }

    /// Moves the fake clock to `T0 + minutes` without firing timers (as
    /// across a suspend).
    pub fn at_minute(&self, minutes: i64) {
        self.clock.set_ms(T0 + minutes * MIN);
    }
}

/// Polls `cond` (yielding to other tasks, with short real sleeps) for up
/// to 5 s; whether it held.
pub async fn eventually(mut cond: impl FnMut() -> bool) -> bool {
    for _ in 0..500 {
        if cond() {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    cond()
}

/// [`eventually`] for a condition that has to await (a session query).
pub async fn eventually_async<F, Fut>(mut cond: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    for _ in 0..500 {
        if cond().await {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    cond().await
}

/// Lets spawned tasks run until they block.
pub async fn settle() {
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
}

/// A [`DiskProbe`] that answers what it was told (`set_free` / `set_error`).
#[derive(Default)]
pub struct FakeDisk {
    answer: Mutex<Option<u64>>,
    probes: AtomicUsize,
}

impl FakeDisk {
    pub fn with_free(bytes: u64) -> Arc<Self> {
        let d = Arc::new(Self::default());
        d.set_free(bytes);
        d
    }
    pub fn set_free(&self, bytes: u64) {
        *lock(&self.answer) = Some(bytes);
    }
    /// The next probes fail.
    pub fn set_error(&self) {
        *lock(&self.answer) = None;
    }
    pub fn probes(&self) -> usize {
        self.probes.load(Ordering::SeqCst)
    }
}

impl crate::notices::disk::DiskProbe for FakeDisk {
    fn free_bytes(&self, _path: &std::path::Path) -> std::io::Result<u64> {
        self.probes.fetch_add(1, Ordering::SeqCst);
        (*lock(&self.answer)).ok_or_else(|| std::io::Error::other("fake: statvfs failed"))
    }
}

/// A first run over `path` that records one frame and exits with it spilled
/// (the spill is encrypted with `fake`'s keystore key). The relaunch is
/// `Rig::over(Store::open(path), fake)`.
pub async fn record_one_frame_and_exit(path: &std::path::Path, fake: &Arc<FakePlatform>) {
    use worklens_platform::FocusEvent;
    let t = Rig::over(
        match Store::open(path) {
            Ok(s) => s,
            Err(e) => panic!("store: {e}"),
        },
        fake.clone(),
    )
    .build();
    if let Err(e) = crate::commands::session::start_session(&t.core).await {
        panic!("start: {e:?}");
    }
    fake.push_capture(Ok(CapturedFrame {
        jpeg: WHITE_JPEG.to_vec(),
        captured_at_ms: T0 + 1_500,
        window_id: Some(17),
    }));
    let focus = PlatformEvent::Focus(FocusEvent {
        wm_class: Some("code".into()),
        title: Some("main.rs".into()),
        pid: None,
        window_id: Some(17),
        hidden: false,
        hidden_reason: None,
        ts_ms: T0,
    });
    crate::pumps::run_platform_events(t.core.clone(), Box::pin(stream::iter(vec![focus]))).await;
    settle().await;
    t.timer.advance_ms(1_500);
    assert!(eventually(|| fake.capture_requests().len() == 1).await);
    let session = t.core.session.clone();
    assert!(
        eventually_async(|| {
            let session = session.clone();
            async move { session.memory_frames().await == 1 }
        })
        .await,
        "the frame was kept"
    );
    match t.core.session.shutdown().await {
        Ok(1) => {}
        other => panic!("one frame spilled at exit, got {other:?}"),
    }
}

#[cfg(test)]
mod fake_settings_tests {
    use super::*;

    #[tokio::test]
    async fn fake_platform_settings_round_trip_and_reject_atomically() {
        let p = FakePlatform::new();
        assert_eq!(
            p.extension_settings().await.unwrap().idle_threshold_minutes,
            5
        );
        p.set_extension_settings(&ExtensionSettingsPatch {
            hidden_apps: Some(vec![
                "a".into(),
                "a".into(),
                "com.nadelacruz.worklens".into(),
            ]),
            idle_threshold_minutes: Some(9),
        })
        .await
        .unwrap();
        let got = p.extension_settings().await.unwrap();
        assert_eq!(
            (got.hidden_apps, got.idle_threshold_minutes),
            (vec!["a".to_owned()], 9)
        );
        let bad = p
            .set_extension_settings(&ExtensionSettingsPatch {
                hidden_apps: Some(vec!["b".into()]),
                idle_threshold_minutes: Some(0),
            })
            .await;
        assert!(matches!(bad, Err(CaptureError::BadArgs(_))));
        assert_eq!(p.extension_settings_now().hidden_apps, ["a"]);
        assert_eq!(p.settings_patches().len(), 2);
    }
}
