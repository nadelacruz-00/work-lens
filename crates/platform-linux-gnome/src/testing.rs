//! Test support (feature `test-util`): a private `dbus-daemon` and a fake
//! WorkLens extension that mirrors `extensions/gnome-shell` (pairing against
//! the pair file, one bound caller, unicast signals, re-announce on `Pair`,
//! error names). Never connects to the user's session bus.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};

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
        let mut stdout = BufReader::new(child.stdout.take().expect("dbus-daemon stdout"));
        let mut line = String::new();
        let read = stdout.read_line(&mut line);
        let address = line.trim().to_owned();
        let ours = read.is_ok() && address.starts_with("unix:") && address.contains(dir_str);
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
}

/// A scripted failure for the next call of a method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FakeFailure {
    NoFocus,
    NoCapture,
    BadArgs,
    Timeout,
}

impl FakeFailure {
    fn error(self) -> FakeError {
        match self {
            Self::NoFocus => FakeError::NoFocus("no focused window".into()),
            Self::NoCapture => FakeError::NoCapture("focused window may not be captured".into()),
            Self::BadArgs => FakeError::BadArgs("bad arguments".into()),
            Self::Timeout => FakeError::Timeout("pick timed out".into()),
        }
    }
}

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
    /// Bytes `CaptureFocused` returns.
    pub jpeg: Vec<u8>,
    /// Re-announce `Locked` on `Pair`.
    pub locked: bool,
    /// Re-announce this `FocusChanged` payload on `Pair`.
    pub focus_json: Option<String>,
}

impl FakeOptions {
    pub fn new(pair_file: impl Into<PathBuf>) -> Self {
        Self {
            own_shell_name: true,
            interface_version: 1,
            pair_file: pair_file.into(),
            jpeg: b"\xff\xd8\xff\xe0fake-jpeg\xff\xd9".to_vec(),
            locked: false,
            focus_json: None,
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
    ) -> bool {
        let sender = sender_of(&hdr);
        let (announce, focus) = {
            let mut st = lock(&self.state);
            st.calls.push(FakeCall {
                method: "Pair",
                sender: sender.clone(),
            });
            let expected = std::fs::read_to_string(&st.opts.pair_file)
                .ok()
                .map(|s| s.trim_end().to_owned());
            match expected {
                Some(expected) if !token.is_empty() && token == expected => {}
                _ => return false,
            }
            st.bound = Some((sender.clone(), token));
            (st.opts.locked, st.opts.focus_json.clone())
        };
        // Re-announce state to the new caller once the reply is out.
        let conn = conn.clone();
        tokio::spawn(async move {
            if announce {
                let _ = emit_to(&conn, &sender, signal::LOCKED, None).await;
            }
            if let Some(json) = focus {
                let _ = emit_to(&conn, &sender, signal::FOCUS_CHANGED, Some(&json)).await;
            }
        });
        true
    }

    async fn get_info(&self, #[zbus(header)] hdr: Header<'_>) -> String {
        let mut st = lock(&self.state);
        st.calls.push(FakeCall {
            method: "GetInfo",
            sender: sender_of(&hdr),
        });
        format!(
            r#"{{"version":"fake","interface":{}}}"#,
            st.opts.interface_version
        )
    }

    async fn capture_focused(
        &self,
        token: String,
        _include_cursor: bool,
        scale_percent: u32,
        jpeg_quality: u32,
        #[zbus(header)] hdr: Header<'_>,
    ) -> Result<Vec<u8>, FakeError> {
        let sender = sender_of(&hdr);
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
        if let Some(f) = st.take_failure("CaptureFocused") {
            return Err(f.error());
        }
        Ok(st.opts.jpeg.clone())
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

/// A fake WorkLens extension on its own connection.
pub struct FakeExtension {
    conn: Connection,
    state: Shared,
}

impl FakeExtension {
    /// Exports the interface, then owns `org.gnome.Shell` (unless a
    /// squatter) and the WorkLens name.
    pub async fn start(address: &str, opts: FakeOptions) -> zbus::Result<Self> {
        let own_shell = opts.own_shell_name;
        let state = Arc::new(Mutex::new(FakeState {
            opts,
            bound: None,
            calls: Vec::new(),
            deny_all: false,
            failures: VecDeque::new(),
            pick_result: "org.example.Picked".into(),
            last_status: None,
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
        if own_shell {
            conn.request_name(SHELL_NAME).await?;
        }
        conn.request_name(BUS_NAME).await?;
        Ok(Self { conn, state })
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

    /// Fails the next call of `method` (`"CaptureFocused"` or `"PickWindow"`).
    pub fn fail_next(&self, method: &'static str, failure: FakeFailure) {
        lock(&self.state).failures.push_back((method, failure));
    }

    /// What `PickWindow` returns.
    pub fn set_pick_result(&self, wm_class: &str) {
        lock(&self.state).pick_result = wm_class.to_owned();
    }

    /// The last accepted `SetStatus` `(state, label)`.
    pub fn last_status(&self) -> Option<(String, String)> {
        lock(&self.state).last_status.clone()
    }

    /// Emits `name` (with `arg` for `FocusChanged`/`MenuAction`) to the bound
    /// caller only; emits nothing while unbound, like the extension.
    pub async fn emit(&self, name: &str, arg: Option<&str>) -> zbus::Result<()> {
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
        self.conn.request_name(BUS_NAME).await
    }

    /// Disable then enable: the name is released and re-acquired, and the
    /// binding is lost.
    pub async fn restart(&self) -> zbus::Result<()> {
        self.release_name().await?;
        self.acquire_name().await
    }
}
