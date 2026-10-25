//! Test doubles shared by the desktop crate's unit tests.

// FakePlatform is shared by later tasks' tests; not every helper is used yet.
#![allow(dead_code)]

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use futures_util::stream;
use tokio::sync::mpsc;
use worklens_core::BoxFuture;
use worklens_core::secret::Secret;
use worklens_platform::{
    BoxStream, Capabilities, CaptureError, CaptureRequest, CapturedFrame, Keystore, KeystoreError,
    MemoryKeystore, Platform, PlatformEvent, SecretItem, TrayAction, TrayState,
};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A [`MemoryKeystore`] that counts `set` calls and yields inside `get`, so
/// two unserialised callers would both see an empty keystore.
#[derive(Default)]
pub struct CountingKeystore {
    inner: MemoryKeystore,
    sets: AtomicUsize,
}

impl CountingKeystore {
    pub fn sets(&self) -> usize {
        self.sets.load(Ordering::SeqCst)
    }
    pub fn inner(&self) -> &MemoryKeystore {
        &self.inner
    }
}

impl Keystore for CountingKeystore {
    fn get(
        &self,
        item: SecretItem,
    ) -> BoxFuture<'_, Result<Option<Secret<Vec<u8>>>, KeystoreError>> {
        Box::pin(async move {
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
        self.sets.fetch_add(1, Ordering::SeqCst);
        self.inner.set(item, value)
    }
    fn delete(&self, item: SecretItem) -> BoxFuture<'_, Result<(), KeystoreError>> {
        self.inner.delete(item)
    }
}

/// A scriptable [`Platform`]: events and tray actions come from the
/// senders, calls are recorded, results are queued.
pub struct FakePlatform {
    event_tx: mpsc::UnboundedSender<PlatformEvent>,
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
            event_tx,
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
        }
    }

    /// Sends an event down the `events()` stream.
    pub fn send_event(&self, e: PlatformEvent) {
        let _ = self.event_tx.send(e);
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
        drain(lock(&self.event_rx).take())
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
    fn set_tray<'a>(&'a self, state: &'a TrayState) -> BoxFuture<'a, ()> {
        lock(&self.tray_states).push(state.clone());
        Box::pin(async {})
    }
    fn tray_actions(&self) -> BoxStream<'static, TrayAction> {
        drain(lock(&self.tray_rx).take())
    }
    fn relink(&self) -> BoxFuture<'_, ()> {
        self.relinks.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {})
    }
}
