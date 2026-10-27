//! `GnomePlatform`: the WorkLens extension's D-Bus client.
//!
//! Lifecycle: on connect, and whenever the extension's name
//! reappears, the client checks that the WorkLens name and `org.gnome.Shell`
//! have the same owner (token-theft guard), asks `GetInfo` for the interface
//! version, ensures the pair file and sends `Pair(token)`. Every token-bearing
//! call goes to the verified unique name, never to the well-known name, so a
//! name changing hands between the check and the call cannot receive the
//! token. Signals are unicast to us by the extension; only signals from the
//! verified owner are accepted. Subscriptions exist before the first `Pair`,
//! because the extension re-announces lock/idle/focus right after it.
//!
//! ```text
//! PAIRING:  unpaired --Pair ok--> bound(unique name)
//!                bound --connection drop | NameOwnerChanged--> unpaired
//!   invalid: a second caller binding while bound gets AccessDenied;
//!            only a newer valid Pair replaces the binding.
//!   (the app re-pairs by itself after a drop; a failed Pair leaves the link
//!   not-paired, which raises the "pairing failed" notice, and a relink is
//!   retried at most once per relink interval when a capture needs it)
//! ```

use std::collections::VecDeque;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::sync::{Notify, mpsc};
use tokio::task::JoinHandle;
use worklens_core::BoxFuture;
use worklens_core::secret::Secret;
use worklens_platform::{
    BoxStream, Capabilities, CaptureError, CaptureRequest, CapturedFrame, ExtensionSettings,
    ExtensionSettingsPatch, Keystore, Platform, PlatformEvent, TrayAction, TrayState,
};
use zbus::names::OwnedUniqueName;
use zbus::{Connection, MatchRule, MessageStream, message::Message};

use crate::SecretServiceKeystore;
use crate::pair_file::{default_pair_file_from_env, ensure_pair_file};
use crate::protocol::{
    self, BUS_NAME, INTERFACE, INTERFACE_VERSION, OBJECT_PATH, SHELL_NAME, method, signal, wire,
};
use crate::sleep;

/// Longer than the extension's 30 s window-pick timeout.
const METHOD_TIMEOUT: Duration = Duration::from_secs(40);
/// Production rate limit of on-demand relinks (from a capture or pick).
pub const DEFAULT_RELINK_INTERVAL: Duration = Duration::from_secs(5);
/// Events buffered for a slow (or not yet attached) consumer.
const QUEUE: usize = 256;
/// Signals held back while a relink runs.
const PENDING_CAP: usize = 512;

/// Which bus to talk to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BusTarget {
    /// The user's session bus (production).
    Session,
    /// The system bus (logind).
    System,
    /// A bus at this address (tests use a private `dbus-daemon`).
    Address(String),
}

/// Where the pair file lives, which bus to use and how often a capture or
/// pick may relink after a transient failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GnomeConfig {
    pub pair_file: PathBuf,
    pub bus: BusTarget,
    /// At most one on-demand relink (from a capture or pick) per interval.
    /// Production uses [`DEFAULT_RELINK_INTERVAL`]; tests shorten it.
    pub relink_interval: Duration,
    /// Where logind lives, for `PrepareForSleep`. `None` (from [`Self::new`])
    /// subscribes to nothing; tests pass the private bus here so nothing
    /// reaches the real system bus.
    pub system_bus: Option<BusTarget>,
}

impl GnomeConfig {
    /// `pair_file` on `bus`, with the production relink interval.
    pub fn new(pair_file: PathBuf, bus: BusTarget) -> Self {
        Self {
            pair_file,
            bus,
            relink_interval: DEFAULT_RELINK_INTERVAL,
            system_bus: None,
        }
    }

    /// Production: the session bus and the default pair file
    /// (`$XDG_DATA_HOME` or `~/.local/share` + `gnome-shell/worklens/pair`).
    /// `None` when neither `XDG_DATA_HOME` nor `HOME` is usable.
    pub fn session_default() -> Option<Self> {
        let mut config = Self::new(default_pair_file_from_env()?, BusTarget::Session);
        config.system_bus = Some(BusTarget::System);
        Some(config)
    }
}

/// Link to the extension as last observed. Once settled it is also reported
/// as [`PlatformEvent::Link`] (gone as `ExtensionGone`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkStatus {
    /// Not on the bus, or its owner is not gnome-shell.
    ExtensionGone,
    /// On the bus with an interface older than this client needs.
    ExtensionTooOld { found: u32 },
    /// On the bus, `Pair` refused or failed.
    NotPaired,
    /// Paired: capture, picker and signals work.
    Paired,
}

impl LinkStatus {
    /// The platform-level link, or `None` when the extension is gone.
    fn settled(self) -> Option<worklens_platform::LinkStatus> {
        use worklens_platform::LinkStatus as Link;
        match self {
            Self::ExtensionGone => None,
            Self::ExtensionTooOld { found } => Some(Link::TooOld {
                need: INTERFACE_VERSION,
                found,
            }),
            Self::NotPaired => Some(Link::NotPaired),
            Self::Paired => Some(Link::Paired),
        }
    }
}

struct State {
    status: LinkStatus,
    /// Verified owner of the WorkLens name (also owns `org.gnome.Shell`).
    owner: Option<OwnedUniqueName>,
    token: Option<Arc<Secret<String>>>,
    /// Presence last reported through events; `None` before the first check.
    present: Option<bool>,
    /// NotPaired because of a transient failure (GetInfo error, pair-file
    /// I/O, Pair error), not a refusal: a capture or pick may relink.
    transient: bool,
    /// Last on-demand relink, for the rate limit.
    last_retry: Option<Instant>,
    /// Link last reported through `PlatformEvent::Link`; `None` while gone.
    reported: Option<worklens_platform::LinkStatus>,
    /// The extension came back; `ExtensionBack` waits for the link to settle.
    back_pending: bool,
}

/// What a token-bearing call needs.
#[derive(Clone)]
struct Session {
    owner: OwnedUniqueName,
    token: Arc<Secret<String>>,
}

/// A bus name changed owner.
struct OwnerChange {
    name: String,
    new_owner: String,
}

struct Shared {
    conn: Connection,
    dbus: zbus::fdo::DBusProxy<'static>,
    pair_file: PathBuf,
    relink_interval: Duration,
    state: Mutex<State>,
    /// Serialises (re)pairing; held across `GetInfo`/`Pair` so captures wait
    /// for a pairing in progress instead of failing.
    relink: tokio::sync::Mutex<()>,
    events: Arc<EventQueue>,
    tray: mpsc::Sender<TrayAction>,
}

impl Drop for Shared {
    fn drop(&mut self) {
        // Ends the event stream once the platform's tasks are gone.
        self.events.close();
    }
}

struct QueueInner {
    items: VecDeque<PlatformEvent>,
    /// A `Focus` was dropped and the queue has not drained since.
    overflowing: bool,
    closed: bool,
    /// The consumer's stream was dropped: nothing is queued any more.
    detached: bool,
}

/// The event queue. Capacity [`QUEUE`], but session and liveness events
/// (`Session`, `ExtensionGone`, `ExtensionBack`, `Link`) are never dropped:
/// when full, the oldest queued `Focus` makes room, and with none queued
/// the event is enqueued anyway. Only `Focus` is ever lost.
pub(crate) struct EventQueue {
    inner: Mutex<QueueInner>,
    notify: Notify,
}

impl EventQueue {
    fn new() -> Self {
        Self {
            inner: Mutex::new(QueueInner {
                items: VecDeque::new(),
                overflowing: false,
                closed: false,
                detached: false,
            }),
            notify: Notify::new(),
        }
    }

    pub(crate) fn push(&self, event: PlatformEvent) {
        let mut q = lock(&self.inner);
        if q.detached {
            return;
        }
        if q.items.len() >= QUEUE
            && let Some(at) = q
                .items
                .iter()
                .position(|e| matches!(e, PlatformEvent::Focus(_)))
        {
            q.items.remove(at);
            self.note_overflow(&mut q);
        }
        // With no Focus queued the event is enqueued anyway: a liveness
        // event is never lost, and the newest Focus is never lost either
        // (the queue then exceeds the cap by at most that one Focus; a later
        // Focus replaces it).
        q.items.push_back(event);
        drop(q);
        self.notify.notify_one();
    }

    /// One warning per overflow streak, never a payload.
    fn note_overflow(&self, q: &mut QueueInner) {
        if !std::mem::replace(&mut q.overflowing, true) {
            tracing::warn!(
                code = "event_queue_full",
                "platform event queue full; dropping the oldest focus events"
            );
        }
    }

    fn pop(&self) -> Option<PlatformEvent> {
        let mut q = lock(&self.inner);
        let item = q.items.pop_front();
        if q.items.len() < QUEUE {
            q.overflowing = false;
        }
        item
    }

    fn close(&self) {
        lock(&self.inner).closed = true;
        self.notify.notify_one();
    }

    fn is_closed(&self) -> bool {
        lock(&self.inner).closed
    }
}

impl Drop for EventStream {
    fn drop(&mut self) {
        let mut q = lock(&self.queue.inner);
        q.detached = true;
        q.items.clear();
    }
}

/// The queue's single consumer.
struct EventStream {
    queue: Arc<EventQueue>,
    wait: Option<Pin<Box<dyn Future<Output = ()> + Send>>>,
}

impl futures_core::Stream for EventStream {
    type Item = PlatformEvent;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<PlatformEvent>> {
        let this = self.get_mut();
        loop {
            if let Some(event) = this.queue.pop() {
                this.wait = None;
                return Poll::Ready(Some(event));
            }
            if this.queue.is_closed() {
                return Poll::Ready(None);
            }
            let queue = this.queue.clone();
            let wait = this
                .wait
                .get_or_insert_with(|| Box::pin(async move { queue.notify.notified().await }));
            // `notify_one` stores a permit, so a push between the pop above
            // and this poll is not missed.
            match wait.as_mut().poll(cx) {
                Poll::Ready(()) => this.wait = None,
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

/// The GNOME backend.
pub struct GnomePlatform {
    shared: Arc<Shared>,
    events: Mutex<bool>,
    tray: Mutex<Option<mpsc::Receiver<TrayAction>>>,
    /// Dropped with the platform, which aborts the tasks.
    _tasks: Tasks,
    keystore: SecretServiceKeystore,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn backend(context: &str, e: impl std::fmt::Display) -> CaptureError {
    CaptureError::Backend(format!("{context}: {e}"))
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

impl GnomePlatform {
    /// Connects to the bus and pairs with the extension when it is present.
    /// Fails only when the bus itself is unreachable; a missing, foreign,
    /// too old or refusing extension is reported through [`Self::status`],
    /// capture errors and `ExtensionGone`/`ExtensionBack` events. Must be
    /// called inside a tokio runtime.
    pub async fn connect(config: GnomeConfig) -> Result<Self, CaptureError> {
        let builder = bus_builder(&config.bus).map_err(|e| backend("D-Bus address", e))?;
        let conn = builder
            .method_timeout(METHOD_TIMEOUT)
            .build()
            .await
            .map_err(|e| backend("D-Bus connect", e))?;
        let dbus = zbus::fdo::DBusProxy::new(&conn)
            .await
            .map_err(|e| backend("D-Bus proxy", e))?;

        // Subscribe before the first Pair: the extension re-announces state
        // right after it, unicast to us.
        let ext_owner = owner_changes(&conn, BUS_NAME).await?;
        let shell_owner = owner_changes(&conn, SHELL_NAME).await?;
        let signals = MessageStream::for_match_rule(
            MatchRule::builder()
                .msg_type(zbus::message::Type::Signal)
                .interface(INTERFACE)
                .and_then(|b| b.path(OBJECT_PATH))
                .map_err(|e| backend("match rule", e))?
                .build(),
            &conn,
            Some(QUEUE),
        )
        .await
        .map_err(|e| backend("D-Bus subscribe", e))?;

        let events = Arc::new(EventQueue::new());
        let system_bus = config.system_bus.clone();
        let (tray_tx, tray_rx) = mpsc::channel(QUEUE);
        let shared = Arc::new(Shared {
            conn,
            dbus,
            pair_file: config.pair_file,
            relink_interval: config.relink_interval,
            state: Mutex::new(State {
                status: LinkStatus::ExtensionGone,
                owner: None,
                token: None,
                present: None,
                transient: false,
                last_retry: None,
                reported: None,
                back_pending: false,
            }),
            relink: tokio::sync::Mutex::new(()),
            events,
            tray: tray_tx,
        });

        // Created before the first spawn: if this future is dropped (say,
        // mid-relink), the guard aborts every task, and with them the last
        // references to the connection.
        let mut tasks = Tasks::default();
        let (control_tx, control_rx) = mpsc::unbounded_channel();
        tasks.spawn(pump_signals(shared.clone(), signals));
        tasks.spawn(forward_owner_changes(ext_owner, control_tx.clone()));
        tasks.spawn(forward_owner_changes(shell_owner, control_tx));
        if let Some(target) = &system_bus
            && let Some((conn, stream)) = sleep::subscribe(target).await
        {
            tasks.spawn(sleep::pump(conn, stream, shared.events.clone()));
        }
        shared.relink().await;
        tasks.spawn(supervise(shared.clone(), control_rx));

        Ok(Self {
            shared,
            events: Mutex::new(false),
            tray: Mutex::new(Some(tray_rx)),
            _tasks: tasks,
            keystore: SecretServiceKeystore::new(),
        })
    }

    /// The current link state.
    pub fn status(&self) -> LinkStatus {
        lock(&self.shared.state).status
    }

    /// This client's unique bus name.
    pub fn unique_name(&self) -> Option<String> {
        self.shared.conn.unique_name().map(|n| n.to_string())
    }
}

/// Background tasks, aborted when dropped.
#[derive(Default)]
struct Tasks(Vec<JoinHandle<()>>);

impl Tasks {
    fn spawn(&mut self, task: impl Future<Output = ()> + Send + 'static) {
        self.0.push(tokio::spawn(task));
    }
}

impl Drop for Tasks {
    fn drop(&mut self) {
        for task in &self.0 {
            task.abort();
        }
    }
}

/// A connection builder for `target`.
pub(crate) fn bus_builder(target: &BusTarget) -> zbus::Result<zbus::connection::Builder<'_>> {
    match target {
        BusTarget::Session => zbus::connection::Builder::session(),
        BusTarget::System => zbus::connection::Builder::system(),
        BusTarget::Address(address) => zbus::connection::Builder::address(address.as_str()),
    }
}

/// A stream of `NameOwnerChanged` for one name.
async fn owner_changes(conn: &Connection, name: &str) -> Result<MessageStream, CaptureError> {
    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender("org.freedesktop.DBus")
        .and_then(|b| b.interface("org.freedesktop.DBus"))
        .and_then(|b| b.member("NameOwnerChanged"))
        .and_then(|b| b.add_arg(name))
        .map_err(|e| backend("match rule", e))?
        .build()
        .to_owned();
    MessageStream::for_match_rule(rule, conn, None)
        .await
        .map_err(|e| backend("D-Bus subscribe", e))
}

/// Polls the stream continuously (a stalled zbus stream blocks the whole
/// connection) and hands owner changes to the supervisor.
async fn forward_owner_changes(
    mut stream: MessageStream,
    control: mpsc::UnboundedSender<OwnerChange>,
) {
    while let Some(msg) = next_message(&mut stream).await {
        let Ok(msg) = msg else { continue };
        if let Ok((name, _old, new_owner)) = msg.body().deserialize::<(String, String, String)>()
            && control.send(OwnerChange { name, new_owner }).is_err()
        {
            return;
        }
    }
}

pub(crate) async fn next_message(stream: &mut MessageStream) -> Option<zbus::Result<Message>> {
    std::future::poll_fn(|cx| futures_core::Stream::poll_next(Pin::new(&mut *stream), cx)).await
}

/// Re-links on every owner change, one at a time.
async fn supervise(shared: Arc<Shared>, mut control: mpsc::UnboundedReceiver<OwnerChange>) {
    while let Some(change) = control.recv().await {
        let action = {
            let st = lock(&shared.state);
            owner_action(
                &change.name,
                &change.new_owner,
                st.status,
                st.owner.as_ref().map(|o| o.as_str()),
            )
        };
        match action {
            OwnerAction::Gone => {
                let _guard = shared.relink.lock().await;
                shared.set_gone();
            }
            OwnerAction::Relink => shared.relink().await,
            OwnerAction::Ignore => {}
        }
    }
}

/// What an owner change of `name` means for the link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OwnerAction {
    Gone,
    Relink,
    Ignore,
}

fn owner_action(
    name: &str,
    new_owner: &str,
    status: LinkStatus,
    owner: Option<&str>,
) -> OwnerAction {
    let unlinked = status == LinkStatus::ExtensionGone;
    if name == BUS_NAME {
        if new_owner.is_empty() {
            OwnerAction::Gone
        } else if status == LinkStatus::Paired && owner == Some(new_owner) {
            // Already paired with this owner, e.g. org.gnome.Shell's change
            // was handled first and paired: no second Pair.
            OwnerAction::Ignore
        } else {
            OwnerAction::Relink
        }
    } else if new_owner.is_empty() != unlinked {
        // org.gnome.Shell appearing while unlinked (the guard may now pass)
        // or vanishing while linked (the guard now fails).
        OwnerAction::Relink
    } else {
        OwnerAction::Ignore
    }
}

/// Turns extension signals from the verified owner into events.
///
/// Reads the stream continuously, but dispatches only while no (re)pairing
/// holds the relink lock: the state the extension re-announces right after
/// `Pair` then follows the `ExtensionBack`/`Link` events of that pairing, and
/// is checked against the owner it settled on.
async fn pump_signals(shared: Arc<Shared>, mut stream: MessageStream) {
    let mut pending: VecDeque<Message> = VecDeque::new();
    // One warning per relink, not per dropped message.
    let mut warned = false;
    loop {
        if pending.is_empty() {
            warned = false;
            match next_message(&mut stream).await {
                Some(Ok(msg)) => pending.push_back(msg),
                Some(Err(_)) => {}
                None => return,
            }
            continue;
        }
        tokio::select! {
            biased;
            _idle = shared.relink.lock() => {
                for msg in pending.drain(..) {
                    shared.dispatch_signal(&msg);
                }
            }
            msg = next_message(&mut stream) => match msg {
                Some(Ok(msg)) => hold(&mut pending, msg, &mut warned),
                Some(Err(_)) => {}
                None => return,
            },
        }
    }
}

/// Holds `msg` for the end of a relink, keeping at most [`PENDING_CAP`]:
/// on overflow the oldest `FocusChanged` goes, else the oldest message that
/// is not a session signal (lock and idle state are kept), else the oldest.
fn hold(pending: &mut VecDeque<Message>, msg: Message, warned: &mut bool) {
    fn member_is(m: &Message, f: impl Fn(&str) -> bool) -> bool {
        m.header().member().is_some_and(|m| f(m.as_str()))
    }
    if pending.len() >= PENDING_CAP {
        let at = pending
            .iter()
            .position(|m| member_is(m, |n| n == signal::FOCUS_CHANGED))
            .or_else(|| {
                pending
                    .iter()
                    .position(|m| member_is(m, |n| protocol::session_signal(n).is_none()))
            })
            .unwrap_or(0);
        pending.remove(at);
        if !std::mem::replace(warned, true) {
            tracing::warn!(
                code = "relink_buffer_overflow",
                "signals held during a relink exceed the buffer; dropping the oldest"
            );
        }
    }
    pending.push_back(msg);
}

impl Shared {
    fn emit(&self, event: PlatformEvent) {
        self.events.push(event);
    }

    fn dispatch_signal(&self, msg: &Message) {
        let hdr = msg.header();
        {
            let st = lock(&self.state);
            let from_owner = matches!((hdr.sender(), &st.owner), (Some(s), Some(o)) if *s == **o);
            if !from_owner {
                return;
            }
        }
        let Some(member) = hdr.member() else { return };
        let member = member.as_str();
        if let Some(session) = protocol::session_signal(member) {
            self.emit(PlatformEvent::Session(session));
            return;
        }
        match member {
            signal::FOCUS_CHANGED => {
                let Ok((json,)) = msg.body().deserialize::<wire::StringSignal>() else {
                    tracing::warn!(
                        code = "focus_bad_signature",
                        "dropping FocusChanged with an unexpected signature"
                    );
                    return;
                };
                match protocol::parse_focus(&json) {
                    Some(focus) => self.emit(PlatformEvent::Focus(focus)),
                    None => {
                        tracing::warn!(
                            len = json.len(),
                            code = "focus_bad_payload",
                            "dropping malformed FocusChanged payload"
                        );
                    }
                }
            }
            signal::MENU_ACTION => {
                let Ok((action,)) = msg.body().deserialize::<wire::StringSignal>() else {
                    tracing::warn!(
                        code = "menu_bad_signature",
                        "dropping MenuAction with an unexpected signature"
                    );
                    return;
                };
                match protocol::parse_menu_action(&action) {
                    Some(a) => {
                        if let Err(mpsc::error::TrySendError::Full(_)) = self.tray.try_send(a) {
                            tracing::warn!(
                                code = "tray_queue_full",
                                "tray action queue full; dropping an action"
                            );
                        }
                    }
                    None => tracing::warn!(
                        len = action.len(),
                        code = "menu_unknown_action",
                        "ignoring unknown MenuAction"
                    ),
                }
            }
            _ => {}
        }
    }

    /// The extension is absent (or not trusted): forget owner and token.
    fn set_gone(&self) {
        let mut st = lock(&self.state);
        st.status = LinkStatus::ExtensionGone;
        st.owner = None;
        st.token = None;
        st.transient = false;
        st.reported = None;
        st.back_pending = false;
        let was = st.present.replace(false);
        drop(st);
        if was != Some(false) {
            self.emit(PlatformEvent::ExtensionGone);
        }
    }

    /// A verified owner is on the bus; not yet paired. `ExtensionBack`, if
    /// due, waits for [`Self::settle`].
    fn set_present(&self, owner: OwnedUniqueName) {
        let mut st = lock(&self.state);
        st.status = LinkStatus::NotPaired;
        st.owner = Some(owner);
        st.token = None;
        st.transient = false;
        if st.present.replace(true) == Some(false) {
            st.back_pending = true;
        }
    }

    /// The link has settled: sends a pending `ExtensionBack`, then `Link`
    /// when the settled status differs from the last one reported.
    fn settle(&self) {
        let mut st = lock(&self.state);
        let back = std::mem::take(&mut st.back_pending);
        let link = st.status.settled().filter(|l| st.reported != Some(*l));
        if link.is_some() {
            st.reported = link;
        }
        drop(st);
        if back {
            self.emit(PlatformEvent::ExtensionBack);
        }
        if let Some(link) = link {
            self.emit(PlatformEvent::Link(link));
        }
    }

    fn set_status(&self, status: LinkStatus, token: Option<Arc<Secret<String>>>) {
        let mut st = lock(&self.state);
        if status == LinkStatus::Paired && st.status != LinkStatus::Paired {
            worklens_core::telemetry::counters().extension_relinks.inc();
        }
        st.status = status;
        st.token = token;
        st.transient = false;
    }

    /// NotPaired after a failure worth retrying on demand.
    fn set_transient_failure(&self) {
        let mut st = lock(&self.state);
        st.status = LinkStatus::NotPaired;
        st.token = None;
        st.transient = true;
    }

    /// Whether a capture or pick should relink now: NotPaired after a
    /// transient failure with an owner known, at most once per interval.
    fn take_retry(&self) -> bool {
        let mut st = lock(&self.state);
        let due = st.status == LinkStatus::NotPaired
            && st.transient
            && st.owner.is_some()
            && st
                .last_retry
                .is_none_or(|t| t.elapsed() >= self.relink_interval);
        if due {
            st.last_retry = Some(Instant::now());
        }
        due
    }

    /// Token-theft guard: the WorkLens name's owner, if it also owns
    /// `org.gnome.Shell`. Anything else is treated as no extension.
    async fn verified_owner(&self) -> Option<OwnedUniqueName> {
        let ext = self
            .dbus
            .get_name_owner(BUS_NAME.try_into().ok()?)
            .await
            .ok()?;
        match self.dbus.get_name_owner(SHELL_NAME.try_into().ok()?).await {
            Ok(shell) if shell == ext => Some(ext),
            _ => {
                tracing::warn!(
                    code = "bus_not_owned",
                    "{BUS_NAME} is not owned by gnome-shell; not pairing and treating the extension as absent"
                );
                None
            }
        }
    }

    async fn call<R>(
        &self,
        owner: &OwnedUniqueName,
        name: &str,
        body: &(impl serde::Serialize + zbus::zvariant::DynamicType),
    ) -> Result<R, CaptureError>
    where
        R: for<'d> serde::Deserialize<'d> + zbus::zvariant::Type,
    {
        let reply = self
            .conn
            .call_method(
                Some(owner.as_str()),
                OBJECT_PATH,
                Some(INTERFACE),
                name,
                body,
            )
            .await
            .map_err(|e| protocol::map_zbus_error(&e))?;
        reply
            .body()
            .deserialize::<R>()
            .map_err(|e| backend(&format!("{name} reply"), e))
    }

    /// Full link check under the relink lock.
    async fn relink(&self) {
        let _guard = self.relink.lock().await;
        self.relink_locked().await;
    }

    /// [`Self::relink`]; the caller holds the relink lock. Cancel-safe: if
    /// the future is dropped before the link settles, the link is left
    /// NotPaired and transient so a later capture or pick relinks again.
    async fn relink_locked(&self) {
        let guard = Unsettled::new(self);
        self.relink_steps().await;
        guard.disarm();
    }

    async fn relink_steps(&self) {
        let Some(owner) = self.verified_owner().await else {
            self.set_gone();
            return;
        };
        self.link_owner(owner).await;
    }

    /// A newly verified `owner`: version check, then `Pair`.
    async fn link_owner(&self, owner: OwnedUniqueName) {
        self.set_present(owner.clone());
        match self
            .call::<wire::GetInfoReply>(&owner, method::GET_INFO, &())
            .await
        {
            Ok(json) => {
                let found = protocol::parse_info_interface(&json).unwrap_or_else(|| {
                    tracing::warn!(
                        code = "info_no_version",
                        "GetInfo reply has no usable interface version"
                    );
                    0
                });
                if protocol::check_interface(found).is_err() {
                    tracing::warn!(
                        found,
                        need = INTERFACE_VERSION,
                        code = "extension_too_old",
                        "WorkLens extension is too old; update it"
                    );
                    self.set_status(LinkStatus::ExtensionTooOld { found }, None);
                    return;
                }
            }
            Err(e) => {
                tracing::warn!(code = "getinfo_failed", "GetInfo failed: {e}");
                self.set_transient_failure();
                return;
            }
        }
        self.pair(&owner).await;
    }

    /// Ensures the pair file and sends `Pair` to `owner`. Caller holds the
    /// relink lock and has verified `owner`.
    async fn pair(&self, owner: &OwnedUniqueName) {
        let token = match ensure_pair_file(&self.pair_file) {
            Ok(token) => Arc::new(token),
            Err(e) => {
                tracing::warn!(kind = ?e.kind(), code = "pair_file_prepare_failed", "could not prepare the pair file");
                self.set_transient_failure();
                return;
            }
        };
        let args: wire::PairArgs<'_> = (token.expose().as_str(),);
        match self
            .call::<wire::PairReply>(owner, method::PAIR, &args)
            .await
        {
            Ok(true) => self.set_status(LinkStatus::Paired, Some(token)),
            Ok(false) => {
                tracing::warn!(code = "pair_refused", "WorkLens extension refused Pair");
                self.set_status(LinkStatus::NotPaired, None);
            }
            Err(e) => {
                tracing::warn!(code = "pair_failed", "Pair failed: {e}");
                self.set_transient_failure();
            }
        }
    }

    /// The current session, waiting for any pairing in progress. With
    /// `retry`, a transient NotPaired first gets one rate-limited relink.
    async fn session(&self, retry: bool) -> Result<Session, CaptureError> {
        let _guard = self.relink.lock().await;
        if retry && self.take_retry() {
            tracing::info!("retrying the WorkLens link after a transient failure");
            self.relink_locked().await;
        }
        self.session_now()
    }

    fn session_now(&self) -> Result<Session, CaptureError> {
        let st = lock(&self.state);
        match (st.status, &st.owner, &st.token) {
            (LinkStatus::Paired, Some(owner), Some(token)) => Ok(Session {
                owner: owner.clone(),
                token: token.clone(),
            }),
            (LinkStatus::ExtensionGone, ..) => Err(CaptureError::ExtensionGone),
            (LinkStatus::ExtensionTooOld { found }, ..) => Err(CaptureError::ExtensionTooOld {
                need: INTERFACE_VERSION,
                found,
            }),
            _ => Err(CaptureError::NotPaired),
        }
    }

    /// After `AccessDenied`: re-verify the owner and pair again.
    async fn repair(&self) -> Result<Session, CaptureError> {
        let _lock = self.relink.lock().await;
        let guard = Unsettled::new(self);
        let Some(owner) = self.verified_owner().await else {
            self.set_gone();
            guard.disarm();
            return Err(CaptureError::ExtensionGone);
        };
        if lock(&self.state).owner.as_ref() == Some(&owner) {
            self.pair(&owner).await;
        } else {
            // A different owner than the one last checked (its owner change
            // not handled yet): its interface version is unknown.
            self.link_owner(owner).await;
        }
        guard.disarm();
        self.session_now()
    }

    /// A relink or re-pair was cancelled before the link settled.
    fn set_unsettled(&self) {
        let mut st = lock(&self.state);
        // Without a verified owner there is nothing to retry; owner changes
        // relink from the supervisor.
        if st.owner.is_some() {
            st.status = LinkStatus::NotPaired;
            st.token = None;
            st.transient = true;
        }
    }

    /// Runs a token-bearing call; on `AccessDenied`, re-pairs once and
    /// retries once. `retry` lets a transient NotPaired relink first
    /// (captures and picks).
    async fn authorized<T, F, Fut>(&self, retry: bool, f: F) -> Result<T, CaptureError>
    where
        F: Fn(Session) -> Fut,
        Fut: Future<Output = Result<T, CaptureError>>,
    {
        let session = self.session(retry).await?;
        match f(session).await {
            Err(CaptureError::AccessDenied) => {
                tracing::warn!(
                    code = "extension_denied",
                    "WorkLens extension denied access; pairing again"
                );
                let session = self.repair().await?;
                f(session).await
            }
            other => other,
        }
    }
}

/// Held while a relink or re-pair awaits the bus; reports the settled link
/// when dropped. Dropped armed (the caller's future was cancelled mid-call),
/// it first marks the link transient so `take_retry` fires again instead of
/// leaving it NotPaired for good.
struct Unsettled<'a> {
    shared: &'a Shared,
    armed: bool,
}

impl<'a> Unsettled<'a> {
    fn new(shared: &'a Shared) -> Self {
        Self {
            shared,
            armed: true,
        }
    }

    /// The link settled (Paired, too old, refused, gone or a transient
    /// failure already recorded): nothing to undo.
    fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for Unsettled<'_> {
    fn drop(&mut self) {
        if self.armed {
            tracing::warn!(
                code = "link_check_cancelled",
                "WorkLens link check cancelled; it will be retried"
            );
            self.shared.set_unsettled();
        }
        self.shared.settle();
    }
}

fn validate(req: &CaptureRequest) -> Result<(), CaptureError> {
    // Fields are public, so `CaptureRequest::new` may have been bypassed.
    CaptureRequest::new(req.include_cursor, req.scale_percent, req.jpeg_quality).map(|_| ())
}

/// A channel receiver as a stream.
struct ChannelStream<T>(mpsc::Receiver<T>);

impl<T> futures_core::Stream for ChannelStream<T> {
    type Item = T;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<T>> {
        self.get_mut().0.poll_recv(cx)
    }
}

/// Hands out the receiver once; later calls get a stream that ends at once.
fn take_stream<T: Send + 'static>(
    slot: &Mutex<Option<mpsc::Receiver<T>>>,
    what: &str,
) -> BoxStream<'static, T> {
    let rx = lock(slot).take().unwrap_or_else(|| {
        tracing::warn!(
            code = "stream_taken",
            "{what} stream already taken; returning an empty stream"
        );
        mpsc::channel(1).1
    });
    Box::pin(ChannelStream(rx))
}

impl Platform for GnomePlatform {
    /// Single consumer: the first call takes the stream.
    fn events(&self) -> BoxStream<'static, PlatformEvent> {
        if std::mem::replace(&mut *lock(&self.events), true) {
            tracing::warn!(
                code = "events_stream_taken",
                "events stream already taken; returning an empty stream"
            );
            return Box::pin(ChannelStream(mpsc::channel(1).1));
        }
        Box::pin(EventStream {
            queue: self.shared.events.clone(),
            wait: None,
        })
    }

    fn relink(&self) -> BoxFuture<'_, ()> {
        Box::pin(self.shared.relink())
    }

    fn capture_focused<'a>(
        &'a self,
        req: CaptureRequest,
    ) -> BoxFuture<'a, Result<CapturedFrame, CaptureError>> {
        Box::pin(async move {
            validate(&req)?;
            let shared = &self.shared;
            let ((captured_id, jpeg), captured_at_ms) = shared
                .authorized(true, |s| async move {
                    // Always CaptureWindow: with a target the extension
                    // refuses unless that window has the focus (0 = none),
                    // and either way it names the window it captured.
                    let args: wire::CaptureWindowArgs<'_> = (
                        s.token.expose().as_str(),
                        req.window_id.unwrap_or(0),
                        req.include_cursor,
                        req.scale_percent,
                        req.jpeg_quality,
                    );
                    // The request time: the extension grabs the pixels as
                    // soon as the call arrives, then encodes, so the reply
                    // can come well after the frame was taken.
                    let requested_at = now_ms();
                    shared
                        .call::<wire::CaptureWindowReply>(&s.owner, method::CAPTURE_WINDOW, &args)
                        .await
                        .map(|reply| (reply, requested_at))
                })
                .await?;
            if jpeg.is_empty() {
                return Err(CaptureError::Backend(
                    "extension returned an empty frame".into(),
                ));
            }
            Ok(CapturedFrame {
                jpeg,
                captured_at_ms,
                // Mutter window ids are never 0.
                window_id: (captured_id != 0).then_some(captured_id),
            })
        })
    }

    fn pick_window<'a>(&'a self) -> BoxFuture<'a, Result<String, CaptureError>> {
        Box::pin(async move {
            let shared = &self.shared;
            shared
                .authorized(true, |s| async move {
                    let args: wire::PickArgs<'_> = (s.token.expose().as_str(),);
                    shared
                        .call::<wire::PickReply>(&s.owner, method::PICK_WINDOW, &args)
                        .await
                })
                .await
        })
    }

    fn extension_settings(&self) -> BoxFuture<'_, Result<ExtensionSettings, CaptureError>> {
        Box::pin(async move {
            let shared = &self.shared;
            let json = shared
                .authorized(true, |s| async move {
                    let args: wire::GetSettingsArgs<'_> = (s.token.expose().as_str(),);
                    shared
                        .call::<wire::GetSettingsReply>(&s.owner, method::GET_SETTINGS, &args)
                        .await
                })
                .await?;
            protocol::parse_settings(&json)
                .ok_or_else(|| CaptureError::Backend("extension returned unusable settings".into()))
        })
    }

    fn set_extension_settings<'a>(
        &'a self,
        patch: &'a ExtensionSettingsPatch,
    ) -> BoxFuture<'a, Result<(), CaptureError>> {
        Box::pin(async move {
            let shared = &self.shared;
            // A patch that sets nothing changes nothing: once the link is
            // usable (a too-old extension still errors), no `SetSettings`.
            let empty = patch.hidden_apps.is_none() && patch.idle_threshold_minutes.is_none();
            let json = protocol::settings_patch_json(patch);
            let json = json.as_str();
            let ok = shared
                .authorized(true, |s| async move {
                    if empty {
                        return Ok(true);
                    }
                    let args: wire::SetSettingsArgs<'_> = (s.token.expose().as_str(), json);
                    shared
                        .call::<wire::SetSettingsReply>(&s.owner, method::SET_SETTINGS, &args)
                        .await
                })
                .await?;
            if ok {
                Ok(())
            } else {
                Err(CaptureError::Backend(
                    "extension refused the settings".into(),
                ))
            }
        })
    }

    fn keystore(&self) -> &dyn Keystore {
        &self.keystore
    }

    fn capabilities(&self) -> Capabilities {
        if self.status() == LinkStatus::Paired {
            Capabilities {
                focus: true,
                capture: true,
                picker: true,
            }
        } else {
            Capabilities::default()
        }
    }

    fn set_tray<'a>(&'a self, state: &'a TrayState) -> BoxFuture<'a, bool> {
        Box::pin(async move {
            let shared = &self.shared;
            let (status, label) = protocol::tray_status(state);
            let result = shared
                .authorized(false, |s| async move {
                    let args: wire::SetStatusArgs<'_> = (s.token.expose().as_str(), status, label);
                    shared
                        .call::<wire::SetStatusReply>(&s.owner, method::SET_STATUS, &args)
                        .await
                })
                .await;
            match result {
                Ok(()) => true,
                Err(
                    e @ (CaptureError::ExtensionGone
                    | CaptureError::ExtensionTooOld { .. }
                    | CaptureError::NotPaired),
                ) => {
                    tracing::debug!("tray not updated: {e}");
                    false
                }
                Err(e) => {
                    tracing::warn!(code = "set_status_failed", "SetStatus failed: {e}");
                    false
                }
            }
        })
    }

    /// Single consumer: the first call takes the stream.
    fn tray_actions(&self) -> BoxStream<'static, TrayAction> {
        take_stream(&self.tray, "tray actions")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use LinkStatus::{ExtensionGone, ExtensionTooOld, NotPaired, Paired};
    use OwnerAction::{Gone, Ignore, Relink};

    fn held(member: &str, n: u32) -> Message {
        Message::signal("/x", "org.example.I", member)
            .unwrap()
            .build(&n)
            .unwrap()
    }

    fn held_n(m: &Message) -> u32 {
        m.body().deserialize::<u32>().unwrap()
    }

    fn held_member(m: &Message) -> String {
        m.header().member().unwrap().to_string()
    }

    fn focus_ev(n: usize) -> PlatformEvent {
        PlatformEvent::Focus(worklens_platform::FocusEvent {
            wm_class: None,
            title: Some(format!("w{n}")),
            pid: None,
            window_id: None,
            hidden: false,
            hidden_reason: None,
            ts_ms: n as i64,
        })
    }

    fn titles(q: &EventQueue) -> Vec<String> {
        lock(&q.inner)
            .items
            .iter()
            .filter_map(|e| match e {
                PlatformEvent::Focus(f) => f.title.clone(),
                _ => None,
            })
            .collect()
    }

    fn queue_len(q: &EventQueue) -> usize {
        lock(&q.inner).items.len()
    }

    #[test]
    fn hold_keeps_the_newest_512_focus_messages() {
        let mut pending = VecDeque::new();
        let mut warned = false;
        for n in 0..600 {
            hold(&mut pending, held(signal::FOCUS_CHANGED, n), &mut warned);
        }
        assert_eq!(pending.len(), 512);
        let kept: Vec<u32> = pending.iter().map(held_n).collect();
        assert_eq!(kept, (88..600).collect::<Vec<_>>());
        assert!(warned);
    }

    #[test]
    fn hold_evicts_the_oldest_focus_before_anything_else() {
        let mut pending = VecDeque::new();
        let mut warned = false;
        hold(&mut pending, held(signal::LOCKED, 0), &mut warned);
        for n in 1..512 {
            hold(&mut pending, held(signal::FOCUS_CHANGED, n), &mut warned);
        }
        hold(&mut pending, held(signal::IDLE, 512), &mut warned);
        assert_eq!(pending.len(), 512);
        assert_eq!(held_n(&pending[0]), 0, "Locked survives");
        assert_eq!(held_n(&pending[1]), 2, "oldest focus (1) went");
    }

    #[test]
    fn hold_without_focus_evicts_the_oldest_non_session_message_first() {
        let mut pending = VecDeque::new();
        let mut warned = false;
        hold(&mut pending, held(signal::LOCKED, 0), &mut warned);
        hold(&mut pending, held(signal::MENU_ACTION, 1), &mut warned);
        for n in 2..512 {
            hold(&mut pending, held(signal::UNLOCKED, n), &mut warned);
        }
        hold(&mut pending, held(signal::ACTIVE, 512), &mut warned);
        assert_eq!(pending.len(), 512);
        assert_eq!(held_member(&pending[0]), signal::LOCKED);
        assert!(
            pending.iter().all(|m| held_n(m) != 1),
            "the MenuAction was evicted, no session signal"
        );
    }

    #[test]
    fn hold_with_only_session_signals_evicts_the_oldest() {
        let mut pending = VecDeque::new();
        let mut warned = false;
        for n in 0..512 {
            hold(&mut pending, held(signal::IDLE, n), &mut warned);
        }
        hold(&mut pending, held(signal::ACTIVE, 512), &mut warned);
        assert_eq!(pending.len(), 512);
        assert_eq!(held_n(&pending[0]), 1);
        assert_eq!(held_n(&pending[511]), 512);
    }

    #[test]
    fn hold_warns_once_per_relink() {
        let mut pending = VecDeque::new();
        let mut warned = false;
        for n in 0..511 {
            hold(&mut pending, held(signal::FOCUS_CHANGED, n), &mut warned);
        }
        assert!(!warned);
        hold(&mut pending, held(signal::FOCUS_CHANGED, 511), &mut warned);
        assert!(!warned, "at the cap, nothing dropped yet");
        hold(&mut pending, held(signal::FOCUS_CHANGED, 512), &mut warned);
        assert!(warned);
        // Later overflows keep the flag (the pump resets it per relink).
        hold(&mut pending, held(signal::FOCUS_CHANGED, 513), &mut warned);
        assert!(warned);
    }

    #[test]
    fn a_full_queue_of_focus_drops_the_oldest_focus() {
        let q = EventQueue::new();
        for n in 0..300 {
            q.push(focus_ev(n));
        }
        assert_eq!(queue_len(&q), 256);
        assert_eq!(
            titles(&q),
            (44..300).map(|n| format!("w{n}")).collect::<Vec<_>>()
        );
    }

    #[test]
    fn link_events_are_never_dropped_and_keep_their_order() {
        use worklens_platform::LinkStatus as L;
        let q = EventQueue::new();
        for n in 0..300 {
            q.push(PlatformEvent::Link(L::TooOld { need: 1, found: n }));
        }
        assert_eq!(queue_len(&q), 300);
        let found: Vec<u32> = lock(&q.inner)
            .items
            .iter()
            .map(|e| match e {
                PlatformEvent::Link(L::TooOld { found, .. }) => *found,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(found, (0..300).collect::<Vec<_>>());
    }

    #[test]
    fn the_newest_focus_is_kept_even_when_only_liveness_events_fill_the_queue() {
        let q = EventQueue::new();
        for _ in 0..256 {
            q.push(PlatformEvent::Session(
                worklens_platform::SessionSignal::Idle,
            ));
        }
        q.push(focus_ev(1));
        assert_eq!(titles(&q), ["w1"]);
        assert_eq!(queue_len(&q), 257);
        // A later Focus replaces the excess one: at most one over the cap.
        q.push(focus_ev(2));
        assert_eq!(titles(&q), ["w2"]);
        assert_eq!(queue_len(&q), 257);
    }

    #[test]
    fn a_dropped_stream_detaches_the_queue() {
        let q = Arc::new(EventQueue::new());
        q.push(focus_ev(0));
        let stream = EventStream {
            queue: q.clone(),
            wait: None,
        };
        drop(stream);
        assert_eq!(queue_len(&q), 0);
        for n in 0..1000 {
            q.push(focus_ev(n));
            q.push(PlatformEvent::ExtensionGone);
        }
        assert_eq!(queue_len(&q), 0, "nothing accumulates without a consumer");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_repair_that_finds_a_new_owner_checks_its_version_before_pairing() {
        use crate::testing::{FakeExtension, FakeOptions, PrivateBus};
        let Some(bus) = PrivateBus::start() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let pair = dir.path().join("worklens/pair");
        let mut opts = FakeOptions::new(&pair);
        opts.interface_version = 0;
        let fake = FakeExtension::start(bus.address(), opts).await.unwrap();
        let p = GnomePlatform::connect(GnomeConfig::new(
            pair,
            BusTarget::Address(bus.address().to_owned()),
        ))
        .await
        .unwrap();
        assert_eq!(p.status(), ExtensionTooOld { found: 0 });
        assert_eq!(fake.count("GetInfo"), 1);

        // As if a capture had been denied by an earlier owner and the
        // supervisor had not yet handled the change to this one.
        {
            let mut st = lock(&p.shared.state);
            st.status = Paired;
            st.owner = Some(OwnedUniqueName::try_from(":1.999").unwrap());
            st.token = Some(Arc::new(Secret::new("stale".to_owned())));
        }
        let repaired = p.shared.repair().await;
        assert_eq!(
            repaired.err(),
            Some(CaptureError::ExtensionTooOld { need: 2, found: 0 })
        );
        assert_eq!(fake.count("GetInfo"), 2);
        assert_eq!(fake.count("Pair"), 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn each_link_that_pairs_counts_one_extension_relink() {
        use crate::testing::{FakeExtension, FakeOptions, PrivateBus};
        use worklens_core::telemetry::counters;
        let Some(bus) = PrivateBus::start() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let pair = dir.path().join("worklens/pair");
        let _fake = FakeExtension::start(bus.address(), FakeOptions::new(&pair))
            .await
            .unwrap();
        let before = counters().extension_relinks.get();
        let p = GnomePlatform::connect(GnomeConfig::new(
            pair,
            BusTarget::Address(bus.address().to_owned()),
        ))
        .await
        .unwrap();
        assert_eq!(p.status(), Paired);
        let linked = counters().extension_relinks.get();
        assert!(linked > before, "the first link counts");
        p.shared.set_transient_failure();
        p.shared.relink().await;
        assert_eq!(p.status(), Paired);
        assert!(
            counters().extension_relinks.get() > linked,
            "a relink counts"
        );
    }

    #[test]
    fn the_production_relink_interval_is_5_s() {
        assert_eq!(DEFAULT_RELINK_INTERVAL, Duration::from_secs(5));
        let c = GnomeConfig::new(PathBuf::from("/p"), BusTarget::Session);
        assert_eq!(c.relink_interval, Duration::from_secs(5));
    }

    #[test]
    fn worklens_name_changes() {
        // Vanished: gone, whatever the state.
        assert_eq!(owner_action(BUS_NAME, "", Paired, Some(":1.5")), Gone);
        assert_eq!(owner_action(BUS_NAME, "", ExtensionGone, None), Gone);
        // The owner we are already paired with: nothing to do (no second Pair).
        assert_eq!(owner_action(BUS_NAME, ":1.5", Paired, Some(":1.5")), Ignore);
        // A new owner, or the same owner while not paired: relink.
        assert_eq!(owner_action(BUS_NAME, ":1.6", Paired, Some(":1.5")), Relink);
        assert_eq!(
            owner_action(BUS_NAME, ":1.5", NotPaired, Some(":1.5")),
            Relink
        );
        assert_eq!(
            owner_action(BUS_NAME, ":1.5", ExtensionTooOld { found: 0 }, Some(":1.5")),
            Relink
        );
        assert_eq!(owner_action(BUS_NAME, ":1.5", ExtensionGone, None), Relink);
    }

    #[test]
    fn shell_name_changes() {
        // Appearing matters only while unlinked (the guard may now pass).
        assert_eq!(
            owner_action(SHELL_NAME, ":1.5", ExtensionGone, None),
            Relink
        );
        assert_eq!(
            owner_action(SHELL_NAME, ":1.5", Paired, Some(":1.5")),
            Ignore
        );
        assert_eq!(
            owner_action(SHELL_NAME, ":1.5", NotPaired, Some(":1.5")),
            Ignore
        );
        // Vanishing while linked: re-check (the guard fails, so we go absent).
        assert_eq!(owner_action(SHELL_NAME, "", Paired, Some(":1.5")), Relink);
        assert_eq!(owner_action(SHELL_NAME, "", ExtensionGone, None), Ignore);
    }
}
