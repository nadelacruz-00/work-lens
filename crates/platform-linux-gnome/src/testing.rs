//! Test support (feature `test-util`): a private `dbus-daemon` and a fake
//! WorkLens extension that mirrors `extensions/gnome-shell` (pairing against
//! the pair file, one bound caller, unicast signals, re-announce of lock,
//! idle and focus state on `Pair`, error names). Never connects to the
//! user's session bus.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use zbus::Connection;
use zbus::message::Header;
use zbus::names::BusName;
use zbus::object_server::SignalEmitter;

use crate::protocol::{BUS_NAME, OBJECT_PATH, SHELL_NAME, signal};

const BUS_CONFIG: &str = r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:dir=@DIR@</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*"/>
    <allow receive_sender="*"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#;

/// How long `dbus-daemon` gets to print its address.
const ADDRESS_TIMEOUT: Duration = Duration::from_secs(10);

/// Reads one line on a helper thread, giving up after `timeout`. On timeout
/// the thread stays blocked until the caller kills the child (EOF).
fn read_first_line(
    stdout: ChildStdout,
    timeout: Duration,
) -> Option<(BufReader<ChildStdout>, String)> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        if reader.read_line(&mut line).is_ok_and(|n| n > 0) {
            let _ = tx.send((reader, line));
        }
    });
    rx.recv_timeout(timeout).ok()
}

/// A private `dbus-daemon` with a minimal config (no service activation),
/// listening in its own temporary directory. Killed on drop.
pub struct PrivateBus {
    child: Child,
    _stdout: BufReader<ChildStdout>,
    address: String,
    _dir: tempfile::TempDir,
}

impl PrivateBus {
    /// Starts the daemon, or returns `None` (with a message on stderr) when
    /// the `dbus-daemon` binary is not installed.
    pub fn start() -> Option<Self> {
        let dir = tempfile::Builder::new()
            .prefix("worklens-bus-")
            .tempdir()
            .expect("create a temporary directory for the private bus");
        let config = dir.path().join("bus.conf");
        let dir_str = dir.path().to_str().expect("temporary directory is UTF-8");
        std::fs::write(&config, BUS_CONFIG.replace("@DIR@", dir_str)).expect("write bus config");
        let spawned = Command::new("dbus-daemon")
            .arg(format!("--config-file={}", config.display()))
            .args(["--nofork", "--nopidfile", "--print-address=1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn();
        let mut child = match spawned {
            Ok(child) => child,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                eprintln!(
                    "skipping: dbus-daemon is not installed (install the dbus-daemon package)"
                );
                return None;
            }
            Err(e) => panic!("could not start dbus-daemon: {e}"),
        };
        let stdout = child.stdout.take().expect("dbus-daemon stdout");
        let Some((stdout, line)) = read_first_line(stdout, ADDRESS_TIMEOUT) else {
            let _ = child.kill();
            let _ = child.wait();
            panic!("private dbus-daemon reported no address within {ADDRESS_TIMEOUT:?}");
        };
        let address = line.trim().to_owned();
        let ours = address.starts_with("unix:") && address.contains(dir_str);
        let session = std::env::var("DBUS_SESSION_BUS_ADDRESS").unwrap_or_default();
        // Never the user's session bus: the address must be inside our directory.
        if !ours || address == session {
            let _ = child.kill();
            let _ = child.wait();
            panic!("private dbus-daemon did not report an address in {dir_str}: {address:?}");
        }
        Some(Self {
            child,
            _stdout: stdout,
            address,
            _dir: dir,
        })
    }

    /// The bus address (`unix:path=<tmpdir>/...`).
    pub fn address(&self) -> &str {
        &self.address
    }

    /// A new client connection to this bus.
    pub async fn connect(&self) -> zbus::Result<Connection> {
        zbus::connection::Builder::address(self.address.as_str())?
            .build()
            .await
    }
}

impl Drop for PrivateBus {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Error replies the fake can send; names match the extension's.
#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.gnome.Shell.Extensions.WorkLens.Error")]
pub enum FakeError {
    #[zbus(error)]
    ZBus(zbus::Error),
    NoFocus(String),
    NoCapture(String),
    AccessDenied(String),
    BadArgs(String),
    Timeout(String),
    Failed(String),
}

/// A scripted failure for the next call of a method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FakeFailure {
    AccessDenied,
    NoFocus,
    NoCapture,
    BadArgs,
    Timeout,
    /// The capture or pick broke (a GNOME API or encoder error).
    Failed,
}

impl FakeFailure {
    fn error(self) -> FakeError {
        match self {
            Self::AccessDenied => FakeError::AccessDenied("handler failed".into()),
            Self::NoFocus => FakeError::NoFocus("no focused window".into()),
            Self::NoCapture => FakeError::NoCapture("focused window may not be captured".into()),
            Self::BadArgs => FakeError::BadArgs("bad arguments".into()),
            Self::Timeout => FakeError::Timeout("pick timed out".into()),
            Self::Failed => FakeError::Failed("capture failed".into()),
        }
    }
}

/// The window id the fake reports as focused unless told otherwise.
pub const FAKE_FOCUSED_WINDOW: u64 = 17;

/// How the fake starts.
#[derive(Debug, Clone)]
pub struct FakeOptions {
    /// Also own `org.gnome.Shell` on the same connection, as gnome-shell does.
    /// `false` makes the fake a squatter.
    pub own_shell_name: bool,
    /// `interface` reported by `GetInfo`.
    pub interface_version: u32,
    /// The pair file the fake compares tokens against.
    pub pair_file: PathBuf,
    /// Bytes `CaptureFocused` and `CaptureWindow` return.
    pub jpeg: Vec<u8>,
    /// The focused window's id (`None`: nothing focused, both captures
    /// answer `NoFocus`). `CaptureWindow` for another non-zero id answers
    /// `NoFocus`, like the extension.
    pub focused_window: Option<u64>,
    /// The session is locked: `Pair` re-announces `Locked` (else `Unlocked`)
    /// and no focus.
    pub locked: bool,
    /// The session is idle: `Pair` re-announces `Idle` (else `Active`).
    pub idle: bool,
    /// The current focus, re-announced on `Pair` while unlocked.
    pub focus_json: Option<String>,
    /// Hold every `Pair` reply this long.
    pub pair_delay: Option<Duration>,
    /// Hold every successful `CaptureFocused` or `CaptureWindow` reply this
    /// long.
    pub capture_delay: Option<Duration>,
    /// Let a later `replace_existing` fake take the WorkLens name over (this
    /// fake then waits in the name's queue and gets it back on release).
    pub allow_replacement: bool,
    /// Take the WorkLens name over from an owner that allows replacement.
    pub replace_existing: bool,
    /// The extension's `hidden-apps` GSettings key at start.
    pub hidden_apps: Vec<String>,
    /// The extension's `idle-threshold-minutes` GSettings key at start.
    pub idle_threshold_minutes: u32,
}

impl FakeOptions {
    fn name_flags(&self) -> enumflags2::BitFlags<zbus::fdo::RequestNameFlags> {
        let mut flags = enumflags2::BitFlags::empty();
        if self.allow_replacement {
            flags |= zbus::fdo::RequestNameFlags::AllowReplacement;
        }
        if self.replace_existing {
            flags |= zbus::fdo::RequestNameFlags::ReplaceExisting;
        }
        flags
    }
}

impl FakeOptions {
    pub fn new(pair_file: impl Into<PathBuf>) -> Self {
        Self {
            own_shell_name: true,
            interface_version: 2,
            pair_file: pair_file.into(),
            jpeg: b"\xff\xd8\xff\xe0fake-jpeg\xff\xd9".to_vec(),
            focused_window: Some(FAKE_FOCUSED_WINDOW),
            locked: false,
            idle: false,
            focus_json: None,
            pair_delay: None,
            capture_delay: None,
            allow_replacement: false,
            replace_existing: false,
            hidden_apps: Vec::new(),
            idle_threshold_minutes: 5,
        }
    }
}

/// One method call the fake received.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeCall {
    pub method: &'static str,
    pub sender: String,
}

struct FakeState {
    opts: FakeOptions,
    bound: Option<(String, String)>,
    calls: Vec<FakeCall>,
    deny_all: bool,
    failures: VecDeque<(&'static str, FakeFailure)>,
    pick_result: String,
    last_status: Option<(String, String)>,
    last_capture: Option<(bool, u32, u32)>,
    last_capture_window: Option<u64>,
    /// Replaces `GetSettings`'s reply (a reply off the contract).
    settings_reply: Option<String>,
}

impl FakeState {
    fn authorized(&self, sender: &str, token: &str) -> bool {
        !self.deny_all
            && !token.is_empty()
            && self
                .bound
                .as_ref()
                .is_some_and(|(s, t)| s == sender && t == token)
    }

    fn take_failure(&mut self, method: &str) -> Option<FakeFailure> {
        let at = self.failures.iter().position(|(m, _)| *m == method)?;
        self.failures.remove(at).map(|(_, f)| f)
    }
}

type Shared = Arc<Mutex<FakeState>>;

fn lock(state: &Shared) -> MutexGuard<'_, FakeState> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

fn sender_of(hdr: &Header<'_>) -> String {
    hdr.sender().map(|s| s.to_string()).unwrap_or_default()
}

/// Sends `name` to `destination` only; mirrors the extension's unicast emit.
async fn emit_to(
    conn: &Connection,
    destination: &str,
    name: &str,
    arg: Option<&str>,
) -> zbus::Result<()> {
    let emitter = SignalEmitter::new(conn, OBJECT_PATH)?
        .set_destination(BusName::try_from(destination.to_owned())?);
    match (name, arg) {
        (signal::FOCUS_CHANGED, Some(a)) => FakeIface::focus_changed(&emitter, a).await,
        (signal::MENU_ACTION, Some(a)) => FakeIface::menu_action(&emitter, a).await,
        (signal::LOCKED, None) => FakeIface::locked(&emitter).await,
        (signal::UNLOCKED, None) => FakeIface::unlocked(&emitter).await,
        (signal::IDLE, None) => FakeIface::idle(&emitter).await,
        (signal::ACTIVE, None) => FakeIface::active(&emitter).await,
        _ => Err(zbus::Error::Failure(format!("unknown signal {name}"))),
    }
}

struct FakeIface {
    state: Shared,
}

#[zbus::interface(name = "org.gnome.Shell.Extensions.WorkLens")]
impl FakeIface {
    async fn pair(
        &self,
        token: String,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> Result<bool, FakeError> {
        let sender = sender_of(&hdr);
        let delay = {
            let mut st = lock(&self.state);
            st.calls.push(FakeCall {
                method: "Pair",
                sender: sender.clone(),
            });
            if let Some(f) = st.take_failure("Pair") {
                return Err(f.error());
            }
            st.opts.pair_delay
        };
        if let Some(delay) = delay {
            tokio::time::sleep(delay).await;
        }
        let (locked, idle, focus) = {
            let mut st = lock(&self.state);
            let expected = std::fs::read_to_string(&st.opts.pair_file)
                .ok()
                .map(|s| s.trim_end().to_owned());
            match expected {
                Some(expected) if !token.is_empty() && token == expected => {}
                _ => return Ok(false),
            }
            st.bound = Some((sender.clone(), token));
            (st.opts.locked, st.opts.idle, st.opts.focus_json.clone())
        };
        // Re-announce state to the new caller once the reply is out, like
        // lib/signals.js pairAnnouncements: lock state, idle state, then the
        // focus unless locked.
        let conn = conn.clone();
        tokio::spawn(async move {
            let lock = if locked {
                signal::LOCKED
            } else {
                signal::UNLOCKED
            };
            let idle = if idle { signal::IDLE } else { signal::ACTIVE };
            let _ = emit_to(&conn, &sender, lock, None).await;
            let _ = emit_to(&conn, &sender, idle, None).await;
            if let (false, Some(json)) = (locked, focus) {
                let _ = emit_to(&conn, &sender, signal::FOCUS_CHANGED, Some(&json)).await;
            }
        });
        Ok(true)
    }

    async fn get_info(&self, #[zbus(header)] hdr: Header<'_>) -> Result<String, FakeError> {
        let mut st = lock(&self.state);
        st.calls.push(FakeCall {
            method: "GetInfo",
            sender: sender_of(&hdr),
        });
        if let Some(f) = st.take_failure("GetInfo") {
            return Err(f.error());
        }
        Ok(format!(
            r#"{{"version":"fake","interface":{}}}"#,
            st.opts.interface_version
        ))
    }

    async fn capture_focused(
        &self,
        token: String,
        include_cursor: bool,
        scale_percent: u32,
        jpeg_quality: u32,
        #[zbus(header)] hdr: Header<'_>,
    ) -> Result<Vec<u8>, FakeError> {
        let sender = sender_of(&hdr);
        let (jpeg, delay) = {
            let mut st = lock(&self.state);
            st.calls.push(FakeCall {
                method: "CaptureFocused",
                sender: sender.clone(),
            });
            if !st.authorized(&sender, &token) {
                return Err(FakeError::AccessDenied("caller is not paired".into()));
            }
            if !(10..=100).contains(&scale_percent) || !(30..=95).contains(&jpeg_quality) {
                return Err(FakeError::BadArgs("out of range".into()));
            }
            st.last_capture = Some((include_cursor, scale_percent, jpeg_quality));
            if let Some(f) = st.take_failure("CaptureFocused") {
                return Err(f.error());
            }
            if st.opts.focused_window.is_none() {
                return Err(FakeFailure::NoFocus.error());
            }
            (st.opts.jpeg.clone(), st.opts.capture_delay)
        };
        if let Some(delay) = delay {
            tokio::time::sleep(delay).await;
        }
        Ok(jpeg)
    }

    async fn capture_window(
        &self,
        token: String,
        window_id: u64,
        include_cursor: bool,
        scale_percent: u32,
        jpeg_quality: u32,
        #[zbus(header)] hdr: Header<'_>,
    ) -> Result<(u64, Vec<u8>), FakeError> {
        let sender = sender_of(&hdr);
        let (captured, jpeg, delay) = {
            let mut st = lock(&self.state);
            st.calls.push(FakeCall {
                method: "CaptureWindow",
                sender: sender.clone(),
            });
            if !st.authorized(&sender, &token) {
                return Err(FakeError::AccessDenied("caller is not paired".into()));
            }
            if !(10..=100).contains(&scale_percent) || !(30..=95).contains(&jpeg_quality) {
                return Err(FakeError::BadArgs("out of range".into()));
            }
            st.last_capture = Some((include_cursor, scale_percent, jpeg_quality));
            st.last_capture_window = Some(window_id);
            if let Some(f) = st.take_failure("CaptureWindow") {
                return Err(f.error());
            }
            // lib/policy.js capturePlan: no focus, or another window focused.
            let Some(focused) = st.opts.focused_window else {
                return Err(FakeFailure::NoFocus.error());
            };
            if window_id != 0 && window_id != focused {
                return Err(FakeError::NoFocus(
                    "the requested window is not focused".into(),
                ));
            }
            (focused, st.opts.jpeg.clone(), st.opts.capture_delay)
        };
        if let Some(delay) = delay {
            tokio::time::sleep(delay).await;
        }
        Ok((captured, jpeg))
    }

    async fn pick_window(
        &self,
        token: String,
        #[zbus(header)] hdr: Header<'_>,
    ) -> Result<String, FakeError> {
        let sender = sender_of(&hdr);
        let mut st = lock(&self.state);
        st.calls.push(FakeCall {
            method: "PickWindow",
            sender: sender.clone(),
        });
        if !st.authorized(&sender, &token) {
            return Err(FakeError::AccessDenied("caller is not paired".into()));
        }
        if let Some(f) = st.take_failure("PickWindow") {
            return Err(f.error());
        }
        Ok(st.pick_result.clone())
    }

    /// lib/policy.js settingsDecision, then the GSettings mirror in `opts`.
    async fn get_settings(
        &self,
        token: String,
        #[zbus(header)] hdr: Header<'_>,
    ) -> Result<String, FakeError> {
        let sender = sender_of(&hdr);
        let mut st = lock(&self.state);
        st.calls.push(FakeCall {
            method: "GetSettings",
            sender: sender.clone(),
        });
        if !st.authorized(&sender, &token) {
            return Err(FakeError::AccessDenied("caller is not paired".into()));
        }
        if let Some(f) = st.take_failure("GetSettings") {
            return Err(f.error());
        }
        if let Some(reply) = &st.settings_reply {
            return Ok(reply.clone());
        }
        Ok(serde_json::json!({
            "hiddenApps": st.opts.hidden_apps,
            "idleThresholdMinutes": st.opts.idle_threshold_minutes,
        })
        .to_string())
    }

    /// Mirrors lib/policy.js settingsPatch: all or nothing, deduplicated,
    /// the own app never stored, threshold 1..=30.
    async fn set_settings(
        &self,
        token: String,
        json: String,
        #[zbus(header)] hdr: Header<'_>,
    ) -> Result<bool, FakeError> {
        let sender = sender_of(&hdr);
        let mut st = lock(&self.state);
        st.calls.push(FakeCall {
            method: "SetSettings",
            sender: sender.clone(),
        });
        if !st.authorized(&sender, &token) {
            return Err(FakeError::AccessDenied("caller is not paired".into()));
        }
        if let Some(f) = st.take_failure("SetSettings") {
            return Err(f.error());
        }
        let bad = |m: &str| FakeError::BadArgs(m.to_owned());
        let patch: serde_json::Value =
            serde_json::from_str(&json).map_err(|_| bad("settings patch is not valid JSON"))?;
        let obj = patch
            .as_object()
            .ok_or_else(|| bad("settings patch must be an object"))?;
        let mut hidden = None;
        if let Some(v) = obj.get("hiddenApps") {
            let arr = v
                .as_array()
                .ok_or_else(|| bad("hiddenApps must be an array of strings"))?;
            let mut list: Vec<String> = Vec::new();
            for item in arr {
                let s = item
                    .as_str()
                    .ok_or_else(|| bad("hiddenApps must be an array of strings"))?;
                if !s.is_empty() && s != "com.nadelacruz.worklens" && !list.iter().any(|x| x == s) {
                    list.push(s.to_owned());
                }
            }
            hidden = Some(list);
        }
        let mut minutes = None;
        if let Some(v) = obj.get("idleThresholdMinutes") {
            let n = v
                .as_u64()
                .filter(|n| (1..=30).contains(n))
                .ok_or_else(|| bad("idleThresholdMinutes must be an integer 1..30"))?;
            minutes = Some(n as u32);
        }
        if let Some(list) = hidden {
            st.opts.hidden_apps = list;
        }
        if let Some(n) = minutes {
            st.opts.idle_threshold_minutes = n;
        }
        Ok(true)
    }

    async fn set_status(
        &self,
        token: String,
        state: String,
        label: String,
        #[zbus(header)] hdr: Header<'_>,
    ) -> Result<(), FakeError> {
        let sender = sender_of(&hdr);
        let mut st = lock(&self.state);
        st.calls.push(FakeCall {
            method: "SetStatus",
            sender: sender.clone(),
        });
        if !st.authorized(&sender, &token) {
            return Err(FakeError::AccessDenied("caller is not paired".into()));
        }
        if !["idle", "recording", "paused", "degraded"].contains(&state.as_str()) {
            return Err(FakeError::BadArgs("unknown state".into()));
        }
        st.last_status = Some((state, label));
        Ok(())
    }

    #[zbus(signal)]
    async fn focus_changed(emitter: &SignalEmitter<'_>, json: &str) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn locked(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn unlocked(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn idle(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn active(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn menu_action(emitter: &SignalEmitter<'_>, action: &str) -> zbus::Result<()>;
}

/// The logind object path and names the fake serves.
const LOGIN1_PATH: &str = "/org/freedesktop/login1";
const LOGIN1_NAME: &str = "org.freedesktop.login1";

struct FakeManager;

#[zbus::interface(name = "org.freedesktop.login1.Manager")]
impl FakeManager {
    #[zbus(signal)]
    async fn prepare_for_sleep(emitter: &SignalEmitter<'_>, start: bool) -> zbus::Result<()>;
}

/// A fake logind (`org.freedesktop.login1`) on its own connection: only the
/// `PrepareForSleep` signal, broadcast. Pass the bus address as
/// `GnomeConfig::system_bus` so the client never reaches the real system bus.
pub struct FakeLogin1 {
    conn: Connection,
}

impl FakeLogin1 {
    /// Exports the manager object and owns the logind name on `address`.
    pub async fn start(address: &str) -> zbus::Result<Self> {
        let conn = zbus::connection::Builder::address(address)?
            .serve_at(LOGIN1_PATH, FakeManager)?
            .name(LOGIN1_NAME)?
            .build()
            .await?;
        Ok(Self { conn })
    }

    /// Broadcasts `PrepareForSleep(sleeping)`.
    pub async fn emit_prepare_for_sleep(&self, sleeping: bool) -> zbus::Result<()> {
        let emitter = SignalEmitter::new(&self.conn, LOGIN1_PATH)?;
        FakeManager::prepare_for_sleep(&emitter, sleeping).await
    }
}

/// A fake WorkLens extension on its own connection.
pub struct FakeExtension {
    conn: Connection,
    state: Shared,
    watcher: tokio::task::JoinHandle<()>,
}

impl Drop for FakeExtension {
    fn drop(&mut self) {
        self.watcher.abort();
    }
}

/// Releases the binding when the bound caller's unique name leaves the bus,
/// like `lib/dbus-service.js` (NameOwnerChanged with an empty new owner).
async fn watch_vanished(state: Shared, mut stream: zbus::MessageStream) {
    while let Some(msg) = std::future::poll_fn(|cx| {
        futures_core::Stream::poll_next(std::pin::Pin::new(&mut stream), cx)
    })
    .await
    {
        let Ok(msg) = msg else { continue };
        let Ok((name, _old, new_owner)) = msg.body().deserialize::<(String, String, String)>()
        else {
            continue;
        };
        if new_owner.is_empty() && name.starts_with(':') {
            let mut st = lock(&state);
            if st.bound.as_ref().is_some_and(|(s, _)| *s == name) {
                st.bound = None;
            }
        }
    }
}

impl FakeExtension {
    /// Exports the interface, then owns `org.gnome.Shell` (unless a
    /// squatter) and the WorkLens name.
    pub async fn start(address: &str, opts: FakeOptions) -> zbus::Result<Self> {
        let own_shell = opts.own_shell_name;
        let flags = opts.name_flags();
        let state = Arc::new(Mutex::new(FakeState {
            opts,
            bound: None,
            calls: Vec::new(),
            deny_all: false,
            failures: VecDeque::new(),
            pick_result: "org.example.Picked".into(),
            last_status: None,
            last_capture: None,
            last_capture_window: None,
            settings_reply: None,
        }));
        let conn = zbus::connection::Builder::address(address)?
            .serve_at(
                OBJECT_PATH,
                FakeIface {
                    state: state.clone(),
                },
            )?
            .build()
            .await?;
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender("org.freedesktop.DBus")?
            .interface("org.freedesktop.DBus")?
            .member("NameOwnerChanged")?
            .build();
        let vanished = zbus::MessageStream::for_match_rule(rule, &conn, None).await?;
        let watcher = tokio::spawn(watch_vanished(state.clone(), vanished));
        if own_shell {
            conn.request_name(SHELL_NAME).await?;
        }
        conn.request_name_with_flags(BUS_NAME, flags).await?;
        Ok(Self {
            conn,
            state,
            watcher,
        })
    }

    /// The fake's unique bus name.
    pub fn unique_name(&self) -> String {
        self.conn
            .unique_name()
            .map(|n| n.to_string())
            .unwrap_or_default()
    }

    /// The fake's connection.
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    /// Every call received so far.
    pub fn calls(&self) -> Vec<FakeCall> {
        lock(&self.state).calls.clone()
    }

    /// How many times `method` was called.
    pub fn count(&self, method: &str) -> usize {
        lock(&self.state)
            .calls
            .iter()
            .filter(|c| c.method == method)
            .count()
    }

    /// The bound caller's unique name.
    pub fn bound_sender(&self) -> Option<String> {
        lock(&self.state).bound.as_ref().map(|(s, _)| s.clone())
    }

    /// Forgets the bound caller (as if another caller had paired).
    pub fn unbind(&self) {
        lock(&self.state).bound = None;
    }

    /// Denies every token-bearing call, even from the bound caller.
    pub fn set_deny_all(&self, deny: bool) {
        lock(&self.state).deny_all = deny;
    }

    /// Fails the next call of `method` (`"Pair"`, `"GetInfo"`,
    /// `"CaptureFocused"`, `"CaptureWindow"`, `"PickWindow"`, `"GetSettings"` or `"SetSettings"`).
    pub fn fail_next(&self, method: &'static str, failure: FakeFailure) {
        lock(&self.state).failures.push_back((method, failure));
    }

    /// Holds every later `Pair` reply this long (`None`: reply at once).
    pub fn set_pair_delay(&self, delay: Option<Duration>) {
        lock(&self.state).opts.pair_delay = delay;
    }

    /// The fake's GSettings mirror: `(hidden-apps, idle-threshold-minutes)`.
    pub fn settings(&self) -> (Vec<String>, u32) {
        let st = lock(&self.state);
        (st.opts.hidden_apps.clone(), st.opts.idle_threshold_minutes)
    }

    /// `GetSettings` answers `reply` verbatim from now on (`None`: the
    /// mirror's values again).
    pub fn set_settings_reply(&self, reply: Option<&str>) {
        lock(&self.state).settings_reply = reply.map(str::to_owned);
    }

    /// What `PickWindow` returns.
    pub fn set_pick_result(&self, wm_class: &str) {
        lock(&self.state).pick_result = wm_class.to_owned();
    }

    /// `(include_cursor, scale_percent, jpeg_quality)` of the last
    /// authorized, in-range `CaptureFocused` or `CaptureWindow`.
    pub fn last_capture_args(&self) -> Option<(bool, u32, u32)> {
        lock(&self.state).last_capture
    }

    /// The `window_id` of the last authorized, in-range `CaptureWindow`.
    pub fn last_capture_window(&self) -> Option<u64> {
        lock(&self.state).last_capture_window
    }

    /// Which window has the focus from now on (`None`: nothing focused).
    pub fn set_focused_window(&self, window_id: Option<u64>) {
        lock(&self.state).opts.focused_window = window_id;
    }

    /// The last accepted `SetStatus` `(state, label)`.
    pub fn last_status(&self) -> Option<(String, String)> {
        lock(&self.state).last_status.clone()
    }

    /// Emits `name` (with `arg` for `FocusChanged`/`MenuAction`) to the bound
    /// caller only; emits nothing while unbound, like the extension. A
    /// `FocusChanged` naming a visible window (or nothing focused) also moves
    /// the fake's focus there, as the extension reports `focus_window`; a
    /// hidden focus leaves it unchanged (script hidden refusals with
    /// [`Self::fail_next`]).
    pub async fn emit(&self, name: &str, arg: Option<&str>) -> zbus::Result<()> {
        if name == signal::FOCUS_CHANGED
            && let Some(focus) = arg.and_then(crate::protocol::parse_focus)
            && !focus.hidden
        {
            lock(&self.state).opts.focused_window = focus.window_id;
        }
        let Some(destination) = self.bound_sender() else {
            return Ok(());
        };
        emit_to(&self.conn, &destination, name, arg).await
    }

    /// Releases the WorkLens name and drops the binding (extension disabled).
    pub async fn release_name(&self) -> zbus::Result<()> {
        self.conn.release_name(BUS_NAME).await?;
        lock(&self.state).bound = None;
        Ok(())
    }

    /// Owns the WorkLens name again (extension re-enabled).
    pub async fn acquire_name(&self) -> zbus::Result<()> {
        let flags = lock(&self.state).opts.name_flags();
        self.conn
            .request_name_with_flags(BUS_NAME, flags)
            .await
            .map(|_| ())
    }

    /// Disable then enable: the name is released and re-acquired, and the
    /// binding is lost.
    pub async fn restart(&self) -> zbus::Result<()> {
        self.release_name().await?;
        self.acquire_name().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_read_gives_up_after_the_timeout() {
        // A child that never prints.
        let mut child = Command::new("sleep")
            .arg("30")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let started = std::time::Instant::now();
        let got = read_first_line(child.stdout.take().unwrap(), Duration::from_millis(200));
        assert!(got.is_none());
        assert!(started.elapsed() < Duration::from_secs(5));
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn address_read_returns_the_first_line() {
        let mut child = Command::new("printf")
            .arg("unix:path=/x\\nmore\\n")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (_, line) = read_first_line(child.stdout.take().unwrap(), ADDRESS_TIMEOUT).unwrap();
        assert_eq!(line, "unix:path=/x\n");
        child.wait().unwrap();
    }
}
