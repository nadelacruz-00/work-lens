//! Contract tests: `GnomePlatform` against a fake extension on a private
//! `dbus-daemon`. Never touches the user's session bus or real pair file.
#![cfg(target_os = "linux")]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_core::Stream;
use worklens_platform::{
    BoxStream, Capabilities, CaptureError, CaptureRequest, ExtensionSettingsPatch, FocusEvent,
    HiddenReason, LinkStatus as Link, Platform, PlatformEvent, SessionSignal, TrayAction,
    TrayState,
};
use worklens_platform_linux_gnome::introspect::interface_members;
use worklens_platform_linux_gnome::protocol::{
    BUS_NAME, ERROR_PREFIX, INTERFACE, OBJECT_PATH, SHELL_NAME, signal,
};
use worklens_platform_linux_gnome::testing::{
    FakeExtension, FakeFailure, FakeLogin1, FakeOptions, PrivateBus,
};
use worklens_platform_linux_gnome::{BusTarget, GnomeConfig, GnomePlatform, LinkStatus};

const DBUS_XML: &str = include_str!("../../../extensions/gnome-shell/dbus.xml");
const EXISTING: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
const WAIT: Duration = Duration::from_secs(5);
const QUIET: Duration = Duration::from_millis(300);
const FOCUS_A: &str = r#"{"wmClass":"org.example.Editor","title":"notes.md","pid":4242,"windowId":17,"hidden":false,"ts":1761200000000}"#;
const FOCUS_B: &str = r#"{"wmClass":"firefox","title":"Docs","pid":77,"windowId":18,"hidden":false,"ts":1761200001000}"#;
const FOCUS_HIDDEN_SELF: &str = r#"{"wmClass":null,"title":null,"pid":null,"windowId":null,"hidden":true,"hiddenReason":"self","ts":1761200002000}"#;

struct Env {
    bus: PrivateBus,
    _dir: tempfile::TempDir,
    pair: PathBuf,
}

impl Env {
    fn start() -> Option<Self> {
        let bus = PrivateBus::start()?;
        let dir = tempfile::tempdir().unwrap();
        let pair = dir.path().join("share/gnome-shell/worklens/pair");
        Some(Self {
            bus,
            _dir: dir,
            pair,
        })
    }

    fn config(&self) -> GnomeConfig {
        GnomeConfig::new(
            self.pair.clone(),
            BusTarget::Address(self.bus.address().to_owned()),
        )
    }

    /// Like [`Self::connect`], with a short on-demand relink interval.
    async fn connect_with_interval(&self, interval: Duration) -> GnomePlatform {
        let mut config = self.config();
        config.relink_interval = interval;
        GnomePlatform::connect(config).await.unwrap()
    }

    fn opts(&self) -> FakeOptions {
        FakeOptions::new(&self.pair)
    }

    async fn fake(&self) -> FakeExtension {
        FakeExtension::start(self.bus.address(), self.opts())
            .await
            .unwrap()
    }

    async fn connect(&self) -> GnomePlatform {
        GnomePlatform::connect(self.config()).await.unwrap()
    }

    /// Connects, takes the event stream and drains what pairing sends (the
    /// settled link and the extension's re-announced state).
    async fn connect_paired(&self) -> (GnomePlatform, BoxStream<'static, PlatformEvent>) {
        let p = self.connect().await;
        let mut events = p.events();
        assert_link_then_state_only(drain(&mut events).await);
        (p, events)
    }
}

async fn next_item<T>(s: &mut BoxStream<'static, T>) -> Option<T> {
    std::future::poll_fn(|cx| s.as_mut().poll_next(cx)).await
}

async fn next<T: std::fmt::Debug>(s: &mut BoxStream<'static, T>) -> T {
    tokio::time::timeout(WAIT, next_item(s))
        .await
        .expect("timed out waiting for a stream item")
        .expect("stream ended")
}

/// `Link(Paired)`, then the state the fake re-announces by default
/// (unlocked, active, no focus), in that order.
fn assert_link_then_state_only(events: Vec<PlatformEvent>) {
    assert_eq!(
        events,
        [
            PlatformEvent::Link(Link::Paired),
            PlatformEvent::Session(SessionSignal::Unlocked),
            PlatformEvent::Session(SessionSignal::Active),
        ]
    );
}

/// Every item until the stream has been quiet for [`QUIET`].
async fn drain<T>(s: &mut BoxStream<'static, T>) -> Vec<T> {
    let mut items = Vec::new();
    while let Ok(Some(item)) = tokio::time::timeout(QUIET, next_item(s)).await {
        items.push(item);
    }
    items
}

async fn assert_quiet<T: std::fmt::Debug>(s: &mut BoxStream<'static, T>) {
    if let Ok(item) = tokio::time::timeout(QUIET, next_item(s)).await {
        panic!("unexpected stream item {item:?}");
    }
}

async fn wait_until(what: &str, f: impl Fn() -> bool) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while !f() {
        assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn mode(p: &Path) -> u32 {
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

fn focus(json: &str) -> PlatformEvent {
    PlatformEvent::Focus(worklens_platform_linux_gnome::protocol::parse_focus(json).unwrap())
}

const ALL: Capabilities = Capabilities {
    focus: true,
    capture: true,
    picker: true,
};

macro_rules! env_or_skip {
    () => {
        match Env::start() {
            Some(env) => env,
            None => return,
        }
    };
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pair_then_capture_returns_the_fakes_jpeg() {
    let env = env_or_skip!();
    std::fs::create_dir_all(env.pair.parent().unwrap()).unwrap();
    std::fs::write(&env.pair, format!("{EXISTING}\n")).unwrap();
    let fake = env.fake().await;
    let p = env.connect().await;

    assert_eq!(p.status(), LinkStatus::Paired);
    assert_eq!(p.capabilities(), ALL);
    assert_eq!(fake.bound_sender(), p.unique_name());
    let frame = p.capture_focused(CaptureRequest::default()).await.unwrap();
    assert_eq!(frame.jpeg, FakeOptions::new("x").jpeg);
    assert!(frame.captured_at_ms > 1_700_000_000_000);
    // The existing token was reused, not rewritten.
    assert_eq!(
        std::fs::read_to_string(&env.pair).unwrap(),
        format!("{EXISTING}\n")
    );
    let calls: Vec<_> = fake.calls().into_iter().map(|c| c.method).collect();
    assert_eq!(calls, ["GetInfo", "Pair", "CaptureWindow"]);
}

/// S4 final review I1: the capture names its target window; the extension
/// refuses when another window has the focus and reports what it captured.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_capture_for_a_window_round_trips_its_id_and_refuses_another() {
    let env = env_or_skip!();
    let fake = env.fake().await;
    let p = env.connect().await;
    fake.set_focused_window(Some(18));

    let req = CaptureRequest::default().for_window(Some(18));
    let frame = p.capture_focused(req).await.unwrap();
    assert_eq!(frame.window_id, Some(18));
    assert_eq!(frame.jpeg, FakeOptions::new("x").jpeg);
    assert_eq!(fake.last_capture_window(), Some(18));

    // Focus moved to window 17 since the app approved 18: nothing captured.
    fake.set_focused_window(Some(17));
    assert_eq!(p.capture_focused(req).await, Err(CaptureError::NoFocus));

    // No target: whatever is focused, and the reply says which window.
    let any = p.capture_focused(CaptureRequest::default()).await.unwrap();
    assert_eq!(any.window_id, Some(17));
    assert_eq!(fake.last_capture_window(), Some(0));
    assert_eq!(fake.count("CaptureWindow"), 3);
    assert_eq!(fake.count("CaptureFocused"), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn captured_at_is_the_request_time_not_the_reply_time() {
    let env = env_or_skip!();
    let mut opts = env.opts();
    opts.capture_delay = Some(Duration::from_millis(600));
    let _fake = FakeExtension::start(env.bus.address(), opts).await.unwrap();
    let p = env.connect().await;

    let now = || {
        i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis(),
        )
        .unwrap()
    };
    let before = now();
    let frame = p.capture_focused(CaptureRequest::default()).await.unwrap();
    let after = now();
    assert!(after - before >= 600, "the fake held the reply");
    assert!(
        frame.captured_at_ms >= before && frame.captured_at_ms < before + 300,
        "stamped {} ms after the request",
        frame.captured_at_ms - before
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_connection_is_denied_capture() {
    let env = env_or_skip!();
    let fake = env.fake().await;
    let p = env.connect().await;
    assert_eq!(p.status(), LinkStatus::Paired);

    // Even with the right token, a caller other than the bound one is refused.
    let token = std::fs::read_to_string(&env.pair).unwrap();
    let other = env.bus.connect().await.unwrap();
    let errors = [
        other
            .call_method(
                Some(BUS_NAME),
                OBJECT_PATH,
                Some(INTERFACE),
                "CaptureFocused",
                &(token.as_str(), false, 60u32, 70u32),
            )
            .await
            .unwrap_err(),
        other
            .call_method(
                Some(BUS_NAME),
                OBJECT_PATH,
                Some(INTERFACE),
                "CaptureWindow",
                &(token.as_str(), 0u64, false, 60u32, 70u32),
            )
            .await
            .unwrap_err(),
    ];
    for err in errors {
        match err {
            zbus::Error::MethodError(name, _, _) => {
                assert_eq!(name.as_str(), format!("{ERROR_PREFIX}AccessDenied"));
            }
            other => panic!("expected AccessDenied, got {other:?}"),
        }
    }
    // The paired client is unaffected.
    assert!(p.capture_focused(CaptureRequest::default()).await.is_ok());
    assert_eq!(fake.bound_sender(), p.unique_name());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restart_emits_gone_then_back_and_repairs() {
    let env = env_or_skip!();
    let fake = env.fake().await;
    let (p, mut events) = env.connect_paired().await;
    assert_eq!(fake.count("Pair"), 1);

    fake.restart().await.unwrap();
    assert_eq!(next(&mut events).await, PlatformEvent::ExtensionGone);
    assert_eq!(next(&mut events).await, PlatformEvent::ExtensionBack);
    // Back is sent once the link has settled.
    assert_eq!(p.capabilities(), ALL);
    wait_until("re-paired", || {
        fake.count("Pair") == 2 && fake.bound_sender() == p.unique_name()
    })
    .await;
    wait_until("status paired", || p.status() == LinkStatus::Paired).await;
    assert!(p.capture_focused(CaptureRequest::default()).await.is_ok());
    // Exactly one Gone/Back pair, then Link(Paired) and the re-announced
    // state (in either order); no further Pair.
    assert_link_then_state_only(drain(&mut events).await);
    assert_eq!(fake.count("Pair"), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_pair_file_is_created_private_and_pairing_succeeds() {
    let env = env_or_skip!();
    assert!(!env.pair.parent().unwrap().exists());
    let fake = env.fake().await;
    let p = env.connect().await;

    assert_eq!(p.status(), LinkStatus::Paired);
    let token = std::fs::read_to_string(&env.pair).unwrap();
    assert_eq!(token.len(), 64);
    assert!(token.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(mode(&env.pair), 0o600);
    assert_eq!(mode(env.pair.parent().unwrap()), 0o700);
    assert_eq!(fake.bound_sender(), p.unique_name());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interface_zero_is_too_old_and_never_paired() {
    let env = env_or_skip!();
    let mut opts = env.opts();
    opts.interface_version = 0;
    let fake = FakeExtension::start(env.bus.address(), opts).await.unwrap();
    let p = env.connect().await;

    assert_eq!(p.status(), LinkStatus::ExtensionTooOld { found: 0 });
    assert_eq!(p.capabilities(), Capabilities::default());
    assert_eq!(
        p.capture_focused(CaptureRequest::default()).await,
        Err(CaptureError::ExtensionTooOld { need: 2, found: 0 })
    );
    assert_eq!(
        p.pick_window().await,
        Err(CaptureError::ExtensionTooOld { need: 2, found: 0 })
    );
    assert_eq!(fake.count("Pair"), 0);
    assert_eq!(fake.count("CaptureWindow"), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn malformed_focus_is_dropped_and_the_next_valid_one_delivered() {
    let env = env_or_skip!();
    let fake = env.fake().await;
    let (p, mut events) = env.connect_paired().await;

    fake.emit(signal::FOCUS_CHANGED, Some("{not json"))
        .await
        .unwrap();
    fake.emit(signal::FOCUS_CHANGED, Some(r#"{"wmClass":1}"#))
        .await
        .unwrap();
    fake.emit(signal::FOCUS_CHANGED, Some(FOCUS_A))
        .await
        .unwrap();
    assert_eq!(
        next(&mut events).await,
        PlatformEvent::Focus(FocusEvent {
            wm_class: Some("org.example.Editor".into()),
            title: Some("notes.md".into()),
            pid: Some(4242),
            window_id: Some(17),
            hidden: false,
            hidden_reason: None,
            ts_ms: 1_761_200_000_000,
        })
    );
    assert_quiet(&mut events).await;

    // The stream has one consumer; a second call gets a stream that ends.
    let mut again = p.events();
    assert_eq!(
        tokio::time::timeout(WAIT, next_item(&mut again)).await,
        Ok(None)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hidden_focus_arrives_with_its_reason_and_no_identity() {
    let env = env_or_skip!();
    let fake = env.fake().await;
    let (_p, mut events) = env.connect_paired().await;

    fake.emit(signal::FOCUS_CHANGED, Some(FOCUS_HIDDEN_SELF))
        .await
        .unwrap();
    assert_eq!(
        next(&mut events).await,
        PlatformEvent::Focus(FocusEvent {
            wm_class: None,
            title: None,
            pid: None,
            window_id: None,
            hidden: true,
            hidden_reason: Some(HiddenReason::OwnApp),
            ts_ms: 1_761_200_002_000,
        })
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_signals_become_session_events() {
    let env = env_or_skip!();
    let fake = env.fake().await;
    let (_p, mut events) = env.connect_paired().await;

    for (name, expected) in [
        (signal::LOCKED, SessionSignal::Locked),
        (signal::UNLOCKED, SessionSignal::Unlocked),
        (signal::IDLE, SessionSignal::Idle),
        (signal::ACTIVE, SessionSignal::Active),
    ] {
        fake.emit(name, None).await.unwrap();
        assert_eq!(next(&mut events).await, PlatformEvent::Session(expected));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn menu_action_quit_becomes_tray_quit() {
    let env = env_or_skip!();
    let fake = env.fake().await;
    let p = env.connect().await;
    let mut actions = p.tray_actions();

    fake.emit(signal::MENU_ACTION, Some("quit")).await.unwrap();
    assert_eq!(next(&mut actions).await, TrayAction::Quit);
    // Unknown actions are dropped.
    fake.emit(signal::MENU_ACTION, Some("explode"))
        .await
        .unwrap();
    fake.emit(signal::MENU_ACTION, Some("pause_resume"))
        .await
        .unwrap();
    assert_eq!(next(&mut actions).await, TrayAction::PauseResume);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn squatter_never_receives_pair() {
    let env = env_or_skip!();
    // A different connection plays gnome-shell; the squatter owns only the
    // WorkLens name.
    let shell = env.bus.connect().await.unwrap();
    shell.request_name(SHELL_NAME).await.unwrap();
    let mut opts = env.opts();
    opts.own_shell_name = false;
    let squatter = FakeExtension::start(env.bus.address(), opts).await.unwrap();

    let p = env.connect().await;
    let mut events = p.events();
    assert_eq!(next(&mut events).await, PlatformEvent::ExtensionGone);
    assert_eq!(p.status(), LinkStatus::ExtensionGone);
    assert_eq!(
        p.capture_focused(CaptureRequest::default()).await,
        Err(CaptureError::ExtensionGone)
    );
    assert_eq!(p.pick_window().await, Err(CaptureError::ExtensionGone));
    assert!(
        !p.set_tray(&TrayState::Idle).await,
        "never reaches a squatter"
    );
    assert_eq!(squatter.count("Pair"), 0);
    assert!(squatter.calls().is_empty(), "{:?}", squatter.calls());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn squatter_taking_over_never_receives_pair() {
    let env = env_or_skip!();
    let mut opts = env.opts();
    opts.allow_replacement = true;
    let fake = FakeExtension::start(env.bus.address(), opts).await.unwrap();
    let (p, mut events) = env.connect_paired().await;
    assert_eq!(p.status(), LinkStatus::Paired);

    // The squatter replaces the fake as owner of the WorkLens name (one owner
    // change; the fake waits in the queue). It still owns the name when the
    // client checks, so the guard must refuse it: ExtensionGone, no calls.
    let mut opts = env.opts();
    opts.own_shell_name = false;
    opts.replace_existing = true;
    let squatter = FakeExtension::start(env.bus.address(), opts).await.unwrap();
    assert_eq!(next(&mut events).await, PlatformEvent::ExtensionGone);
    assert!(squatter.calls().is_empty(), "{:?}", squatter.calls());
    assert_eq!(
        p.capture_focused(CaptureRequest::default()).await,
        Err(CaptureError::ExtensionGone)
    );

    // The squatter leaves; the queued real extension owns the name again.
    squatter.release_name().await.unwrap();
    assert_eq!(next(&mut events).await, PlatformEvent::ExtensionBack);
    wait_until("re-paired with the real extension", || {
        p.status() == LinkStatus::Paired && fake.bound_sender() == p.unique_name()
    })
    .await;
    assert_link_then_state_only(drain(&mut events).await);
    assert!(squatter.calls().is_empty(), "{:?}", squatter.calls());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn signals_are_unicast_to_the_paired_client_only() {
    let env = env_or_skip!();
    let fake = env.fake().await;
    let (_p, mut events) = env.connect_paired().await;

    // An unpaired observer subscribed to every WorkLens signal.
    let observer = env.bus.connect().await.unwrap();
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface(INTERFACE)
        .unwrap()
        .build();
    let mut seen = zbus::MessageStream::for_match_rule(rule, &observer, None)
        .await
        .unwrap();

    fake.emit(signal::FOCUS_CHANGED, Some(FOCUS_A))
        .await
        .unwrap();
    fake.emit(signal::MENU_ACTION, Some("open")).await.unwrap();
    assert_eq!(next(&mut events).await, focus(FOCUS_A));
    let leaked = tokio::time::timeout(
        QUIET,
        std::future::poll_fn(|cx| std::pin::Pin::new(&mut seen).poll_next(cx)),
    )
    .await;
    assert!(leaked.is_err(), "observer received {leaked:?}");

    // The observer does see a broadcast, so the check above is not vacuous.
    fake.connection()
        .emit_signal(
            None::<&str>,
            OBJECT_PATH,
            INTERFACE,
            signal::FOCUS_CHANGED,
            &(FOCUS_B,),
        )
        .await
        .unwrap();
    let got = tokio::time::timeout(
        WAIT,
        std::future::poll_fn(|cx| std::pin::Pin::new(&mut seen).poll_next(cx)),
    )
    .await
    .expect("observer receives broadcasts")
    .unwrap()
    .unwrap();
    assert_eq!(
        got.header().member().unwrap().as_str(),
        signal::FOCUS_CHANGED
    );
}

/// What pairing re-announces, after the settled link (which comes first).
async fn announced(p: &GnomePlatform) -> Vec<PlatformEvent> {
    let mut events = p.events();
    let mut got = drain(&mut events).await;
    assert_eq!(
        got.first(),
        Some(&PlatformEvent::Link(Link::Paired)),
        "{got:?}"
    );
    got.remove(0);
    got
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn state_announced_right_after_pair_is_received() {
    let env = env_or_skip!();
    let mut opts = env.opts();
    opts.locked = true;
    opts.focus_json = Some(FOCUS_A.into());
    let _fake = FakeExtension::start(env.bus.address(), opts).await.unwrap();
    let p = env.connect().await;

    // Lock and idle state are both stated; no focus while locked.
    assert_eq!(
        announced(&p).await,
        [
            PlatformEvent::Session(SessionSignal::Locked),
            PlatformEvent::Session(SessionSignal::Active),
        ]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unlocked_and_idle_are_announced_too_then_the_focus() {
    let env = env_or_skip!();
    let mut opts = env.opts();
    opts.idle = true;
    opts.focus_json = Some(FOCUS_A.into());
    let _fake = FakeExtension::start(env.bus.address(), opts).await.unwrap();
    let p = env.connect().await;

    assert_eq!(
        announced(&p).await,
        [
            PlatformEvent::Session(SessionSignal::Unlocked),
            PlatformEvent::Session(SessionSignal::Idle),
            focus(FOCUS_A),
        ]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn access_denied_repairs_once_then_retries_once() {
    let env = env_or_skip!();
    let fake = env.fake().await;
    let p = env.connect().await;

    // The extension forgot us: one re-pair, one retry, success.
    fake.unbind();
    assert!(p.capture_focused(CaptureRequest::default()).await.is_ok());
    assert_eq!(fake.count("Pair"), 2);
    assert_eq!(fake.count("CaptureWindow"), 2);

    // Still denied after the re-pair: AccessDenied, no further attempts.
    fake.set_deny_all(true);
    assert_eq!(
        p.capture_focused(CaptureRequest::default()).await,
        Err(CaptureError::AccessDenied)
    );
    assert_eq!(fake.count("Pair"), 3);
    assert_eq!(fake.count("CaptureWindow"), 4);

    assert_eq!(p.pick_window().await, Err(CaptureError::AccessDenied));
    assert_eq!(fake.count("Pair"), 4);
    assert_eq!(fake.count("PickWindow"), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn extension_errors_map_to_capture_errors() {
    let env = env_or_skip!();
    let fake = env.fake().await;
    let p = env.connect().await;
    let req = CaptureRequest::default();

    fake.fail_next("CaptureWindow", FakeFailure::NoCapture);
    assert_eq!(p.capture_focused(req).await, Err(CaptureError::Hidden));
    fake.fail_next("CaptureWindow", FakeFailure::NoFocus);
    assert_eq!(p.capture_focused(req).await, Err(CaptureError::NoFocus));
    fake.fail_next("CaptureWindow", FakeFailure::BadArgs);
    assert!(matches!(
        p.capture_focused(req).await,
        Err(CaptureError::BadArgs(_))
    ));
    fake.fail_next("CaptureWindow", FakeFailure::Failed);
    assert!(matches!(
        p.capture_focused(req).await,
        Err(CaptureError::Backend(_))
    ));
    fake.fail_next("PickWindow", FakeFailure::Failed);
    assert!(matches!(
        p.pick_window().await,
        Err(CaptureError::Backend(_))
    ));
    fake.fail_next("PickWindow", FakeFailure::Timeout);
    assert_eq!(p.pick_window().await, Err(CaptureError::Timeout));
    fake.set_pick_result("org.example.Secret");
    assert_eq!(p.pick_window().await.unwrap(), "org.example.Secret");
    // No re-pair for any of these.
    assert_eq!(fake.count("Pair"), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn out_of_range_requests_never_reach_the_bus() {
    let env = env_or_skip!();
    let fake = env.fake().await;
    let p = env.connect().await;

    for (scale, quality) in [(9, 70), (101, 70), (60, 29), (60, 96)] {
        let req = CaptureRequest {
            include_cursor: false,
            scale_percent: scale,
            jpeg_quality: quality,
            window_id: Some(17),
        };
        assert!(
            matches!(p.capture_focused(req).await, Err(CaptureError::BadArgs(_))),
            "{scale}/{quality}"
        );
    }
    assert_eq!(fake.count("CaptureWindow"), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn set_tray_calls_set_status() {
    let env = env_or_skip!();
    let fake = env.fake().await;
    let p = env.connect().await;

    assert!(
        p.set_tray(&TrayState::Recording {
            label: "Coding".into(),
        })
        .await,
        "delivered"
    );
    assert_eq!(
        fake.last_status(),
        Some(("recording".to_owned(), "Coding".to_owned()))
    );
    assert!(p.set_tray(&TrayState::Degraded).await);
    assert_eq!(
        fake.last_status(),
        Some(("degraded".to_owned(), String::new()))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refused_pair_means_not_paired() {
    let env = env_or_skip!();
    // The fake compares against a file the client never writes.
    let mut opts = env.opts();
    opts.pair_file = env.pair.with_file_name("other-pair");
    let fake = FakeExtension::start(env.bus.address(), opts).await.unwrap();
    let p = env.connect().await;

    assert_eq!(p.status(), LinkStatus::NotPaired);
    assert_eq!(p.capabilities(), Capabilities::default());
    assert_eq!(
        p.capture_focused(CaptureRequest::default()).await,
        Err(CaptureError::NotPaired)
    );
    assert_eq!(p.pick_window().await, Err(CaptureError::NotPaired));
    assert_eq!(fake.count("CaptureWindow"), 0);
    assert!(
        !p.set_tray(&TrayState::Idle).await,
        "not delivered while unpaired: the poll pushes it again"
    );
    assert_eq!(fake.last_status(), None);
    // A refusal (Pair returned false) is not retried on demand.
    assert_eq!(fake.count("Pair"), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn absent_at_start_then_appearing_pairs() {
    let env = env_or_skip!();
    let p = env.connect().await;
    let mut events = p.events();
    assert_eq!(next(&mut events).await, PlatformEvent::ExtensionGone);
    assert_eq!(p.status(), LinkStatus::ExtensionGone);
    assert_eq!(
        p.capture_focused(CaptureRequest::default()).await,
        Err(CaptureError::ExtensionGone)
    );

    let fake = env.fake().await;
    assert_eq!(next(&mut events).await, PlatformEvent::ExtensionBack);
    // Back is sent once the link has settled.
    assert_eq!(p.capabilities(), ALL);
    wait_until("status paired", || p.status() == LinkStatus::Paired).await;
    assert_eq!(fake.bound_sender(), p.unique_name());
    assert!(p.capture_focused(CaptureRequest::default()).await.is_ok());
    // org.gnome.Shell and the WorkLens name appear back to back: one Pair,
    // one Link and no second Back.
    assert_link_then_state_only(drain(&mut events).await);
    assert_eq!(fake.count("Pair"), 1, "{:?}", fake.calls());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fake_introspection_matches_dbus_xml() {
    let env = env_or_skip!();
    let _fake = env.fake().await;
    let conn = env.bus.connect().await.unwrap();
    let proxy = zbus::fdo::IntrospectableProxy::builder(&conn)
        .destination(BUS_NAME)
        .unwrap()
        .path(OBJECT_PATH)
        .unwrap()
        .build()
        .await
        .unwrap();
    let xml = proxy.introspect().await.unwrap();
    let canonical = interface_members(DBUS_XML, INTERFACE);
    assert_eq!(canonical.len(), 14);
    assert_eq!(interface_members(&xml, INTERFACE), canonical);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn signals_from_anyone_but_the_extension_are_ignored() {
    let env = env_or_skip!();
    let fake = env.fake().await;
    let (p, mut events) = env.connect_paired().await;
    let mut actions = p.tray_actions();

    // Another client forges unicast signals straight to us.
    let forger = env.bus.connect().await.unwrap();
    let me = p.unique_name().unwrap();
    forger
        .emit_signal(
            Some(me.as_str()),
            OBJECT_PATH,
            INTERFACE,
            signal::MENU_ACTION,
            &("quit",),
        )
        .await
        .unwrap();
    forger
        .emit_signal(
            Some(me.as_str()),
            OBJECT_PATH,
            INTERFACE,
            signal::FOCUS_CHANGED,
            &(FOCUS_B,),
        )
        .await
        .unwrap();
    forger
        .emit_signal(
            Some(me.as_str()),
            OBJECT_PATH,
            INTERFACE,
            signal::LOCKED,
            &(),
        )
        .await
        .unwrap();

    fake.emit(signal::MENU_ACTION, Some("open")).await.unwrap();
    fake.emit(signal::FOCUS_CHANGED, Some(FOCUS_A))
        .await
        .unwrap();
    assert_eq!(next(&mut actions).await, TrayAction::Open);
    assert_eq!(next(&mut events).await, focus(FOCUS_A));
    assert_quiet(&mut events).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fake_releases_the_binding_when_the_client_leaves() {
    let env = env_or_skip!();
    let fake = env.fake().await;
    let p = env.connect().await;
    assert_eq!(fake.bound_sender(), p.unique_name());

    drop(p);
    wait_until("binding released", || fake.bound_sender().is_none()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dropping_connect_mid_pair_leaves_no_tasks_or_connection() {
    let env = env_or_skip!();
    let mut opts = env.opts();
    // Longer than the test: the Pair reply never arrives while we watch.
    opts.pair_delay = Some(Duration::from_secs(20));
    let fake = FakeExtension::start(env.bus.address(), opts).await.unwrap();

    let connecting = GnomePlatform::connect(env.config());
    tokio::select! {
        r = connecting => panic!("connect finished early: {:?}", r.map(|p| p.status())),
        () = wait_until("Pair sent", || fake.count("Pair") == 1) => {}
    }
    // `connecting` is dropped here, mid-relink.
    let client = fake
        .calls()
        .into_iter()
        .find(|c| c.method == "Pair")
        .unwrap()
        .sender;
    let observer = env.bus.connect().await.unwrap();
    let dbus = zbus::fdo::DBusProxy::new(&observer).await.unwrap();
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let name = zbus::names::BusName::try_from(client.as_str()).unwrap();
        if !dbus.name_has_owner(name).await.unwrap() {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "client connection {client} still on the bus after connect() was dropped"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn forged_name_owner_changed_is_ignored() {
    let env = env_or_skip!();
    let _fake = env.fake().await;
    let (p, mut events) = env.connect_paired().await;

    // Another client claims, unicast to us, that the extension vanished.
    let forger = env.bus.connect().await.unwrap();
    let me = p.unique_name().unwrap();
    forger
        .emit_signal(
            Some(me.as_str()),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "NameOwnerChanged",
            &(BUS_NAME, ":1.0", ""),
        )
        .await
        .unwrap();
    assert_quiet(&mut events).await;
    assert_eq!(p.status(), LinkStatus::Paired);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn transient_pair_failure_is_retried_by_the_next_capture() {
    let env = env_or_skip!();
    let fake = env.fake().await;
    fake.fail_next("Pair", FakeFailure::AccessDenied);
    let p = env.connect().await;
    assert_eq!(p.status(), LinkStatus::NotPaired);
    assert_eq!(fake.count("Pair"), 1);

    assert!(p.capture_focused(CaptureRequest::default()).await.is_ok());
    assert_eq!(p.status(), LinkStatus::Paired);
    assert_eq!(fake.count("Pair"), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn transient_get_info_failure_is_retried_by_the_next_pick() {
    let env = env_or_skip!();
    let fake = env.fake().await;
    fake.fail_next("GetInfo", FakeFailure::BadArgs);
    let p = env.connect().await;
    assert_eq!(p.status(), LinkStatus::NotPaired);
    assert_eq!(fake.count("Pair"), 0);

    assert_eq!(p.pick_window().await.unwrap(), "org.example.Picked");
    assert_eq!(fake.count("GetInfo"), 2);
    assert_eq!(fake.count("Pair"), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn on_demand_relink_is_rate_limited_to_once_per_interval() {
    let env = env_or_skip!();
    let fake = env.fake().await;
    for _ in 0..3 {
        fake.fail_next("Pair", FakeFailure::AccessDenied);
    }
    let interval = Duration::from_millis(1_000);
    let p = env.connect_with_interval(interval).await;
    let req = CaptureRequest::default();

    // First capture retries (and fails again); the next ones within the
    // interval do not.
    assert_eq!(p.capture_focused(req).await, Err(CaptureError::NotPaired));
    assert_eq!(fake.count("Pair"), 2);
    assert_eq!(p.capture_focused(req).await, Err(CaptureError::NotPaired));
    assert_eq!(p.pick_window().await, Err(CaptureError::NotPaired));
    assert_eq!(fake.count("Pair"), 2);

    tokio::time::sleep(interval + Duration::from_millis(100)).await;
    assert_eq!(p.capture_focused(req).await, Err(CaptureError::NotPaired));
    assert_eq!(fake.count("Pair"), 3);
    assert_eq!(fake.count("CaptureWindow"), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_capture_cancelled_mid_relink_leaves_the_link_retryable() {
    let env = env_or_skip!();
    let fake = env.fake().await;
    fake.fail_next("GetInfo", FakeFailure::BadArgs);
    let interval = Duration::from_millis(100);
    let p = env.connect_with_interval(interval).await;
    assert_eq!(p.status(), LinkStatus::NotPaired);
    assert_eq!(fake.count("Pair"), 0);

    // The capture relinks on demand, and is dropped while Pair is pending
    // (a consumer bounding capture latency with a timeout).
    fake.set_pair_delay(Some(Duration::from_millis(1_000)));
    let bounded = tokio::time::timeout(
        Duration::from_millis(300),
        p.capture_focused(CaptureRequest::default()),
    )
    .await;
    assert!(bounded.is_err(), "capture finished early: {bounded:?}");
    assert_eq!(fake.count("Pair"), 1);

    // A later capture relinks again and succeeds.
    fake.set_pair_delay(None);
    tokio::time::sleep(interval + Duration::from_millis(50)).await;
    assert!(p.capture_focused(CaptureRequest::default()).await.is_ok());
    assert_eq!(fake.count("Pair"), 2);
    assert_eq!(p.status(), LinkStatus::Paired);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connecting_reports_the_settled_link() {
    let env = env_or_skip!();
    // Too old.
    let mut opts = env.opts();
    opts.interface_version = 0;
    let old = FakeExtension::start(env.bus.address(), opts).await.unwrap();
    let p = env.connect().await;
    let mut events = p.events();
    assert_eq!(
        next(&mut events).await,
        PlatformEvent::Link(Link::TooOld { need: 2, found: 0 })
    );
    assert_quiet(&mut events).await;
    drop((p, events, old));

    // Refused (the fake compares against a file the client never writes).
    let env = env_or_skip!();
    let mut opts = env.opts();
    opts.pair_file = env.pair.with_file_name("other-pair");
    let _refusing = FakeExtension::start(env.bus.address(), opts).await.unwrap();
    let p = env.connect().await;
    let mut events = p.events();
    assert_eq!(
        next(&mut events).await,
        PlatformEvent::Link(Link::NotPaired)
    );
    assert_quiet(&mut events).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_on_demand_relink_reports_the_link_it_settles_on() {
    let env = env_or_skip!();
    let fake = env.fake().await;
    fake.fail_next("GetInfo", FakeFailure::BadArgs);
    let p = env.connect().await;
    let mut events = p.events();
    assert_eq!(
        next(&mut events).await,
        PlatformEvent::Link(Link::NotPaired)
    );

    assert!(p.capture_focused(CaptureRequest::default()).await.is_ok());
    let got = drain(&mut events).await;
    assert_eq!(
        got.iter()
            .filter(|e| matches!(e, PlatformEvent::Link(_)))
            .collect::<Vec<_>>(),
        [&PlatformEvent::Link(Link::Paired)],
        "{got:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_re_pair_after_access_denied_reports_not_paired() {
    let env = env_or_skip!();
    let fake = env.fake().await;
    let (p, mut events) = env.connect_paired().await;

    fake.unbind();
    fake.fail_next("Pair", FakeFailure::AccessDenied);
    assert_eq!(
        p.capture_focused(CaptureRequest::default()).await,
        Err(CaptureError::NotPaired)
    );
    assert_eq!(
        next(&mut events).await,
        PlatformEvent::Link(Link::NotPaired)
    );
    assert_quiet(&mut events).await;
}

/// A `FocusChanged` payload whose title carries `n`, so a test can tell
/// which emitted event it received.
fn numbered_focus(n: usize) -> String {
    format!(
        r#"{{"wmClass":"org.example.Editor","title":"w{n}","pid":4242,"windowId":17,"hidden":false,"ts":{}}}"#,
        1_761_200_000_000_i64 + n as i64
    )
}

fn focus_titles(events: &[PlatformEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            PlatformEvent::Focus(f) => f.title.clone(),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn liveness_events_survive_a_full_focus_queue() {
    let env = env_or_skip!();
    let fake = env.fake().await;
    // Connected, but nobody consumes events yet.
    let p = env.connect().await;
    assert_eq!(p.status(), LinkStatus::Paired);
    for n in 0..300 {
        fake.emit(signal::FOCUS_CHANGED, Some(&numbered_focus(n)))
            .await
            .unwrap();
    }
    fake.emit(signal::LOCKED, None).await.unwrap();
    // Let the client read everything before the owner goes away.
    tokio::time::sleep(Duration::from_millis(500)).await;
    fake.release_name().await.unwrap();
    wait_until("client noticed the extension left", || {
        p.status() == LinkStatus::ExtensionGone
    })
    .await;

    let mut events = p.events();
    let got = drain(&mut events).await;
    assert!(
        got.contains(&PlatformEvent::Session(SessionSignal::Locked)),
        "Locked was dropped: {} events",
        got.len()
    );
    assert!(
        got.contains(&PlatformEvent::ExtensionGone),
        "ExtensionGone was dropped: {} events",
        got.len()
    );
    assert!(focus_titles(&got).len() <= 256);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn relink_buffer_is_bounded() {
    let env = env_or_skip!();
    let fake = env.fake().await;
    let (p, mut events) = env.connect_paired().await;

    // A relink holds the signals back until its Pair reply arrives; the
    // fake stays bound to us, so it keeps emitting meanwhile.
    fake.set_pair_delay(Some(Duration::from_secs(4)));
    let relinking = {
        let shared = &p;
        async move {
            shared.relink().await;
        }
    };
    let emitting = async {
        wait_until("Pair in flight", || fake.count("Pair") == 2).await;
        for n in 0..600 {
            fake.emit(signal::FOCUS_CHANGED, Some(&numbered_focus(n)))
                .await
                .unwrap();
        }
    };
    tokio::join!(relinking, emitting);

    let got = drain(&mut events).await;
    let titles = focus_titles(&got);
    assert!(titles.len() <= 512, "{} focus events", titles.len());
    assert_eq!(titles.last().map(String::as_str), Some("w599"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn signals_held_from_a_stale_owner_are_discarded() {
    let env = env_or_skip!();
    let mut opts = env.opts();
    opts.allow_replacement = true;
    let a = FakeExtension::start(env.bus.address(), opts).await.unwrap();
    let (p, mut events) = env.connect_paired().await;
    assert_eq!(a.bound_sender(), p.unique_name());

    // B takes the name over; its Pair is slow, so the client's relink holds
    // signals back. A is still connected and bound to us, and keeps emitting.
    let mut opts = env.opts();
    opts.replace_existing = true;
    opts.pair_delay = Some(Duration::from_secs(1));
    let b = FakeExtension::start(env.bus.address(), opts).await.unwrap();
    wait_until("B's Pair in flight", || b.count("Pair") == 1).await;
    for n in 0..3 {
        a.emit(signal::FOCUS_CHANGED, Some(&numbered_focus(n)))
            .await
            .unwrap();
    }
    wait_until("B paired", || b.bound_sender() == p.unique_name()).await;

    let got = drain(&mut events).await;
    assert!(
        focus_titles(&got).is_empty(),
        "stale owner's focus delivered: {got:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prepare_for_sleep_maps_to_sleep_and_wake() {
    let env = env_or_skip!();
    let login = FakeLogin1::start(env.bus.address()).await.unwrap();
    let mut config = env.config();
    config.system_bus = Some(BusTarget::Address(env.bus.address().to_owned()));
    let p = GnomePlatform::connect(config).await.unwrap();
    let mut events = p.events();
    // No extension on this bus: only its absence is reported.
    assert_eq!(drain(&mut events).await, [PlatformEvent::ExtensionGone]);

    login.emit_prepare_for_sleep(true).await.unwrap();
    assert_eq!(
        next(&mut events).await,
        PlatformEvent::Session(SessionSignal::Sleep)
    );
    login.emit_prepare_for_sleep(false).await.unwrap();
    assert_eq!(
        next(&mut events).await,
        PlatformEvent::Session(SessionSignal::Wake)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn relink_repairs_after_not_paired() {
    let env = env_or_skip!();
    // The fake compares against a file that does not hold our token yet.
    let other = env.pair.with_file_name("other-pair");
    let mut opts = env.opts();
    opts.pair_file = other.clone();
    let fake = FakeExtension::start(env.bus.address(), opts).await.unwrap();
    let p = env.connect().await;
    let mut events = p.events();
    assert_eq!(
        next(&mut events).await,
        PlatformEvent::Link(Link::NotPaired)
    );
    assert_eq!(p.status(), LinkStatus::NotPaired);

    // The user fixes the file (here: it now holds the client's token).
    std::fs::copy(&env.pair, &other).unwrap();
    p.relink().await;

    assert_eq!(p.status(), LinkStatus::Paired);
    let got = drain(&mut events).await;
    assert!(got.contains(&PlatformEvent::Link(Link::Paired)), "{got:?}");
    assert!(
        !got.contains(&PlatformEvent::ExtensionGone)
            && !got.contains(&PlatformEvent::ExtensionBack),
        "no name change expected: {got:?}"
    );
    assert_eq!(fake.count("Pair"), 2);
    assert!(p.capture_focused(CaptureRequest::default()).await.is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn get_and_set_extension_settings_round_trip() {
    let env = env_or_skip!();
    let mut opts = env.opts();
    opts.hidden_apps = vec!["org.example.Vault".into()];
    opts.idle_threshold_minutes = 5;
    let fake = FakeExtension::start(env.bus.address(), opts).await.unwrap();
    let p = env.connect().await;

    let got = p.extension_settings().await.unwrap();
    assert_eq!(got.hidden_apps, ["org.example.Vault"]);
    assert_eq!(got.idle_threshold_minutes, 5);

    // A partial patch changes only what it names.
    p.set_extension_settings(&ExtensionSettingsPatch {
        idle_threshold_minutes: Some(12),
        ..Default::default()
    })
    .await
    .unwrap();
    let got = p.extension_settings().await.unwrap();
    assert_eq!(got.hidden_apps, ["org.example.Vault"]);
    assert_eq!(got.idle_threshold_minutes, 12);

    p.set_extension_settings(&ExtensionSettingsPatch {
        hidden_apps: Some(vec!["org.example.Mail".into()]),
        ..Default::default()
    })
    .await
    .unwrap();
    let got = p.extension_settings().await.unwrap();
    assert_eq!(got.hidden_apps, ["org.example.Mail"]);
    assert_eq!(got.idle_threshold_minutes, 12);
    // The fake (the GSettings mirror) holds the same values.
    assert_eq!(fake.settings(), (vec!["org.example.Mail".to_owned()], 12));

    // An out-of-range value is refused by the extension and nothing changes.
    let bad = p
        .set_extension_settings(&ExtensionSettingsPatch {
            idle_threshold_minutes: Some(31),
            ..Default::default()
        })
        .await;
    assert!(matches!(bad, Err(CaptureError::BadArgs(_))), "{bad:?}");
    assert_eq!(fake.settings().1, 12);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_settings_reply_off_the_contract_is_a_backend_error() {
    let env = env_or_skip!();
    let fake = env.fake().await;
    let p = env.connect().await;
    fake.set_settings_reply(Some(r#"{"hiddenApps":[1,2],"idleThresholdMinutes":5}"#));
    assert!(
        matches!(p.extension_settings().await, Err(CaptureError::Backend(_))),
        "unusable settings"
    );
    fake.set_settings_reply(None);
    assert!(p.extension_settings().await.is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_empty_settings_patch_makes_no_call() {
    let env = env_or_skip!();
    let fake = env.fake().await;
    let p = env.connect().await;
    assert!(p.extension_settings().await.is_ok()); // paired
    assert_eq!(
        p.set_extension_settings(&ExtensionSettingsPatch::default())
            .await,
        Ok(())
    );
    assert_eq!(fake.count("SetSettings"), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_idle_threshold_is_accepted_from_1_to_30() {
    let env = env_or_skip!();
    let fake = env.fake().await;
    let p = env.connect().await;
    for (minutes, ok) in [(1, true), (30, true), (31, false), (0, false)] {
        let out = p
            .set_extension_settings(&ExtensionSettingsPatch {
                idle_threshold_minutes: Some(minutes),
                ..Default::default()
            })
            .await;
        assert_eq!(out.is_ok(), ok, "{minutes}: {out:?}");
        if !ok {
            assert!(matches!(out, Err(CaptureError::BadArgs(_))), "{out:?}");
        }
    }
    assert_eq!(fake.settings().1, 30, "the last accepted value");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn settings_calls_need_the_paired_caller() {
    let env = env_or_skip!();
    let fake = env.fake().await;
    let p = env.connect().await;

    // The extension forgot us: one re-pair, one retry, success.
    fake.unbind();
    assert!(p.extension_settings().await.is_ok());
    assert_eq!(fake.count("Pair"), 2);
    assert_eq!(fake.count("GetSettings"), 2);

    // Still denied after the re-pair: AccessDenied, no further attempts, and
    // nothing was written.
    fake.set_deny_all(true);
    assert_eq!(
        p.set_extension_settings(&ExtensionSettingsPatch {
            hidden_apps: Some(vec!["org.example.Mail".into()]),
            ..Default::default()
        })
        .await,
        Err(CaptureError::AccessDenied)
    );
    assert_eq!(fake.count("SetSettings"), 2);
    assert_eq!(
        p.extension_settings().await,
        Err(CaptureError::AccessDenied)
    );
    assert!(fake.settings().0.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v1_extension_reports_too_old() {
    let env = env_or_skip!();
    let mut opts = env.opts();
    opts.interface_version = 1;
    let fake = FakeExtension::start(env.bus.address(), opts).await.unwrap();
    let p = env.connect().await;

    assert_eq!(p.status(), LinkStatus::ExtensionTooOld { found: 1 });
    assert_eq!(
        p.extension_settings().await,
        Err(CaptureError::ExtensionTooOld { need: 2, found: 1 })
    );
    assert_eq!(
        p.set_extension_settings(&ExtensionSettingsPatch::default())
            .await,
        Err(CaptureError::ExtensionTooOld { need: 2, found: 1 })
    );
    assert_eq!(fake.count("Pair"), 0);
    assert_eq!(fake.count("GetSettings"), 0);
    assert_eq!(fake.count("SetSettings"), 0);
}
