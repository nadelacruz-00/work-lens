//! The WorkLens extension's D-Bus contract as the client uses it: names, the
//! Rust types of every call and signal body, and the mapping of replies and
//! payloads onto platform types. `extensions/gnome-shell/dbus.xml` is the
//! canonical interface; a test checks these types against it.

use serde::Deserialize;
use worklens_platform::{
    CaptureError, ExtensionSettings, ExtensionSettingsPatch, FocusEvent, HiddenReason,
    SessionSignal, TrayAction, TrayState,
};

/// The extension's well-known bus name.
pub const BUS_NAME: &str = "org.gnome.Shell.Extensions.WorkLens";
/// The object the extension exports.
pub const OBJECT_PATH: &str = "/org/gnome/Shell/Extensions/WorkLens";
/// The extension's interface.
pub const INTERFACE: &str = "org.gnome.Shell.Extensions.WorkLens";
/// gnome-shell's own name; the extension must share its owner (token-theft guard).
pub const SHELL_NAME: &str = "org.gnome.Shell";
/// The interface version this client needs.
pub const INTERFACE_VERSION: u32 = 2;
/// Prefix of the extension's D-Bus error names.
pub const ERROR_PREFIX: &str = "org.gnome.Shell.Extensions.WorkLens.Error.";

/// Method names.
pub mod method {
    pub const PAIR: &str = "Pair";
    pub const GET_INFO: &str = "GetInfo";
    pub const CAPTURE_FOCUSED: &str = "CaptureFocused";
    pub const CAPTURE_WINDOW: &str = "CaptureWindow";
    pub const PICK_WINDOW: &str = "PickWindow";
    pub const SET_STATUS: &str = "SetStatus";
    pub const GET_SETTINGS: &str = "GetSettings";
    pub const SET_SETTINGS: &str = "SetSettings";
}

/// Signal names.
pub mod signal {
    pub const FOCUS_CHANGED: &str = "FocusChanged";
    pub const LOCKED: &str = "Locked";
    pub const UNLOCKED: &str = "Unlocked";
    pub const IDLE: &str = "Idle";
    pub const ACTIVE: &str = "Active";
    pub const MENU_ACTION: &str = "MenuAction";
}

/// Body types of every call and signal. The client sends and decodes exactly
/// these, so their D-Bus signatures are what the XML test compares.
pub mod wire {
    /// `Pair(s token) -> (b ok)`
    pub type PairArgs<'a> = (&'a str,);
    pub type PairReply = bool;
    /// `GetInfo() -> (s json)`
    pub type GetInfoArgs = ();
    pub type GetInfoReply = String;
    /// `CaptureFocused(s token, b include_cursor, u scale_percent, u jpeg_quality) -> (ay jpeg)`
    pub type CaptureArgs<'a> = (&'a str, bool, u32, u32);
    pub type CaptureReply = Vec<u8>;
    /// `CaptureWindow(s token, t window_id, b include_cursor, u scale_percent,
    /// u jpeg_quality) -> (t captured_window_id, ay jpeg)`; `window_id` 0 means
    /// no expectation, otherwise the extension answers `NoFocus` unless that
    /// window has the focus.
    pub type CaptureWindowArgs<'a> = (&'a str, u64, bool, u32, u32);
    pub type CaptureWindowReply = (u64, Vec<u8>);
    /// `PickWindow(s token) -> (s wm_class)`
    pub type PickArgs<'a> = (&'a str,);
    pub type PickReply = String;
    /// `SetStatus(s token, s state, s label)`
    pub type SetStatusArgs<'a> = (&'a str, &'a str, &'a str);
    pub type SetStatusReply = ();
    /// `GetSettings(s token) -> (s json)`
    pub type GetSettingsArgs<'a> = (&'a str,);
    pub type GetSettingsReply = String;
    /// `SetSettings(s token, s json) -> (b ok)`
    pub type SetSettingsArgs<'a> = (&'a str, &'a str);
    pub type SetSettingsReply = bool;
    /// `FocusChanged(s json)` and `MenuAction(s action)`
    pub type StringSignal = (String,);
    /// `Locked()`, `Unlocked()`, `Idle()`, `Active()`
    pub type EmptySignal = ();
}

/// `FocusChanged` JSON: `{"wmClass": string|null, "title": string|null,
/// "pid": number|null, "windowId": number|null, "hidden": bool,
/// "hiddenReason"?: "self"|"app"|"no_class", "ts": <ms since epoch>}`. When
/// hidden, the four identity fields are null and `hiddenReason` says why
/// (own app, hidden app, no class); it is absent otherwise.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FocusPayload {
    wm_class: Option<String>,
    title: Option<String>,
    pid: Option<u32>,
    window_id: Option<u64>,
    hidden: bool,
    #[serde(default)]
    hidden_reason: Option<String>,
    ts: i64,
}

/// `hiddenReason` to a platform reason; `None` for one this build does not know.
fn parse_hidden_reason(reason: Option<&str>) -> Option<HiddenReason> {
    match reason? {
        "self" => Some(HiddenReason::OwnApp),
        "app" => Some(HiddenReason::HiddenApp),
        "no_class" => Some(HiddenReason::NoClass),
        _ => None,
    }
}

/// Parses a `FocusChanged` payload. A hidden window never carries identity,
/// whatever the payload says, and only a hidden one has a reason. `None` when
/// the JSON does not match the contract.
pub fn parse_focus(json: &str) -> Option<FocusEvent> {
    let p: FocusPayload = serde_json::from_str(json).ok()?;
    if p.hidden {
        return Some(FocusEvent {
            wm_class: None,
            title: None,
            pid: None,
            window_id: None,
            hidden: true,
            hidden_reason: parse_hidden_reason(p.hidden_reason.as_deref()),
            ts_ms: p.ts,
        });
    }
    Some(FocusEvent {
        wm_class: p.wm_class,
        title: p.title,
        pid: p.pid,
        window_id: p.window_id,
        hidden: false,
        hidden_reason: None,
        ts_ms: p.ts,
    })
}

/// `GetSettings` JSON: `{"hiddenApps": [string], "idleThresholdMinutes": n}`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SettingsPayload {
    hidden_apps: Vec<String>,
    idle_threshold_minutes: u32,
}

/// Parses a `GetSettings` reply; `None` when it does not match the contract.
pub fn parse_settings(json: &str) -> Option<ExtensionSettings> {
    let p: SettingsPayload = serde_json::from_str(json).ok()?;
    Some(ExtensionSettings {
        hidden_apps: p.hidden_apps,
        idle_threshold_minutes: p.idle_threshold_minutes,
    })
}

/// The `SetSettings` argument: only the fields the patch sets.
pub fn settings_patch_json(patch: &ExtensionSettingsPatch) -> String {
    let mut obj = serde_json::Map::new();
    if let Some(apps) = &patch.hidden_apps {
        obj.insert("hiddenApps".into(), serde_json::json!(apps));
    }
    if let Some(minutes) = patch.idle_threshold_minutes {
        obj.insert("idleThresholdMinutes".into(), serde_json::json!(minutes));
    }
    serde_json::Value::Object(obj).to_string()
}

#[derive(Deserialize)]
struct InfoPayload {
    interface: u32,
}

/// The `interface` field of a `GetInfo` reply, or `None` when it is missing
/// or not a non-negative integer.
pub fn parse_info_interface(json: &str) -> Option<u32> {
    serde_json::from_str::<InfoPayload>(json)
        .ok()
        .map(|i| i.interface)
}

/// Whether an extension reporting `found` is new enough.
pub fn check_interface(found: u32) -> Result<(), CaptureError> {
    if found < INTERFACE_VERSION {
        return Err(CaptureError::ExtensionTooOld {
            need: INTERFACE_VERSION,
            found,
        });
    }
    Ok(())
}

/// `MenuAction` argument to a tray action.
pub fn parse_menu_action(action: &str) -> Option<TrayAction> {
    match action {
        "pause_resume" => Some(TrayAction::PauseResume),
        "stop_summarize" => Some(TrayAction::StopSummarize),
        "open" => Some(TrayAction::Open),
        "quit" => Some(TrayAction::Quit),
        _ => None,
    }
}

/// Session signal for a member name.
pub fn session_signal(member: &str) -> Option<SessionSignal> {
    match member {
        signal::LOCKED => Some(SessionSignal::Locked),
        signal::UNLOCKED => Some(SessionSignal::Unlocked),
        signal::IDLE => Some(SessionSignal::Idle),
        signal::ACTIVE => Some(SessionSignal::Active),
        _ => None,
    }
}

/// `SetStatus` `(state, label)` for a tray state.
pub fn tray_status(state: &TrayState) -> (&'static str, &str) {
    match state {
        TrayState::Idle => ("idle", ""),
        TrayState::Recording { label } => ("recording", label),
        TrayState::Paused { label } => ("paused", label),
        TrayState::Degraded => ("degraded", ""),
    }
}

/// Maps a D-Bus error reply onto a capture error. The extension's errors:
///
/// | Error name     | Meaning                                    | Mapped to      |
/// |----------------|--------------------------------------------|----------------|
/// | `NoFocus`      | no focus, or another window has it         | `NoFocus`      |
/// | `NoCapture`    | refused: hidden or own app, no class, lock | `Hidden`       |
/// | `AccessDenied` | caller not paired (checked first)          | `AccessDenied` |
/// | `BadArgs`      | invalid arguments or an unpackable reply   | `BadArgs`      |
/// | `Timeout`      | `PickWindow` ended without a pick          | `Timeout`      |
/// | `Failed`       | capture, encode or GNOME API failure       | `Backend`      |
pub fn map_error_name(name: &str, message: Option<&str>) -> CaptureError {
    if let Some(short) = name.strip_prefix(ERROR_PREFIX) {
        match short {
            "NoFocus" => return CaptureError::NoFocus,
            "NoCapture" => return CaptureError::Hidden,
            "AccessDenied" => return CaptureError::AccessDenied,
            "BadArgs" => return CaptureError::BadArgs(message.unwrap_or_default().to_owned()),
            "Timeout" => return CaptureError::Timeout,
            "Failed" => {
                return CaptureError::Backend(format!(
                    "extension: {}",
                    message.unwrap_or("failed")
                ));
            }
            _ => {}
        }
    }
    match name {
        "org.freedesktop.DBus.Error.ServiceUnknown"
        | "org.freedesktop.DBus.Error.NameHasNoOwner"
        | "org.freedesktop.DBus.Error.UnknownObject"
        | "org.freedesktop.DBus.Error.Disconnected" => CaptureError::ExtensionGone,
        "org.freedesktop.DBus.Error.NoReply" | "org.freedesktop.DBus.Error.Timeout" => {
            CaptureError::Timeout
        }
        other => CaptureError::Backend(format!("D-Bus error {other}")),
    }
}

/// Maps any zbus failure of a call to the extension. Messages come from the
/// bus or the extension and never contain call arguments.
pub fn map_zbus_error(err: &zbus::Error) -> CaptureError {
    match err {
        zbus::Error::MethodError(name, message, _) => {
            map_error_name(name.as_str(), message.as_deref())
        }
        zbus::Error::FDO(e) => match e.as_ref() {
            zbus::fdo::Error::ServiceUnknown(_)
            | zbus::fdo::Error::NameHasNoOwner(_)
            | zbus::fdo::Error::UnknownObject(_)
            | zbus::fdo::Error::Disconnected(_) => CaptureError::ExtensionGone,
            zbus::fdo::Error::NoReply(_) | zbus::fdo::Error::Timeout(_) => CaptureError::Timeout,
            other => CaptureError::Backend(format!("D-Bus error: {other}")),
        },
        // zbus reports its own method-call timeout as an I/O `TimedOut`.
        zbus::Error::InputOutput(e) if e.kind() == std::io::ErrorKind::TimedOut => {
            CaptureError::Timeout
        }
        zbus::Error::InputOutput(_) => CaptureError::ExtensionGone,
        other => CaptureError::Backend(format!("D-Bus error: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_settings_refuses_replies_off_the_contract() {
        let ok = parse_settings(r#"{"hiddenApps":["org.example.Mail"],"idleThresholdMinutes":5}"#)
            .expect("a valid reply");
        assert_eq!(
            (ok.hidden_apps, ok.idle_threshold_minutes),
            (vec!["org.example.Mail".to_owned()], 5)
        );
        for (what, json) in [
            ("missing hiddenApps", r#"{"idleThresholdMinutes":5}"#),
            ("missing threshold", r#"{"hiddenApps":[]}"#),
            (
                "negative threshold",
                r#"{"hiddenApps":[],"idleThresholdMinutes":-1}"#,
            ),
            (
                "fractional threshold",
                r#"{"hiddenApps":[],"idleThresholdMinutes":1.5}"#,
            ),
            (
                "array of numbers",
                r#"{"hiddenApps":[1,2],"idleThresholdMinutes":5}"#,
            ),
            (
                "hiddenApps a string",
                r#"{"hiddenApps":"org.example.Mail","idleThresholdMinutes":5}"#,
            ),
            ("an array", "[]"),
            ("not JSON", "{"),
        ] {
            assert_eq!(parse_settings(json), None, "{what}");
        }
    }

    #[test]
    fn focus_payload_parses() {
        let ev = parse_focus(
            r#"{"wmClass":"firefox","title":"Docs","pid":42,"windowId":7,"hidden":false,"ts":1700000000000}"#,
        )
        .unwrap();
        assert_eq!(
            ev,
            FocusEvent {
                wm_class: Some("firefox".into()),
                title: Some("Docs".into()),
                pid: Some(42),
                window_id: Some(7),
                hidden: false,
                hidden_reason: None,
                ts_ms: 1_700_000_000_000,
            }
        );
    }

    #[test]
    fn no_focus_payload_parses_with_null_identity() {
        let ev = parse_focus(
            r#"{"wmClass":null,"title":null,"pid":null,"windowId":null,"hidden":false,"ts":5}"#,
        )
        .unwrap();
        assert_eq!(
            (ev.wm_class, ev.title, ev.pid, ev.window_id, ev.hidden),
            (None, None, None, None, false)
        );
    }

    #[test]
    fn hidden_payload_never_carries_identity() {
        let ev = parse_focus(
            r#"{"wmClass":"secret","title":"t","pid":1,"windowId":2,"hidden":true,"hiddenReason":"app","ts":5}"#,
        )
        .unwrap();
        assert_eq!(
            (ev.wm_class, ev.title, ev.pid, ev.window_id, ev.hidden),
            (None, None, None, None, true)
        );
        assert_eq!(ev.hidden_reason, Some(HiddenReason::HiddenApp));
    }

    #[test]
    fn hidden_payloads_carry_their_reason() {
        let reason = |r: &str| {
            parse_focus(&format!(
                r#"{{"wmClass":null,"title":null,"pid":null,"windowId":null,"hidden":true,"hiddenReason":"{r}","ts":5}}"#
            ))
            .unwrap()
        };
        assert_eq!(reason("self").hidden_reason, Some(HiddenReason::OwnApp));
        assert_eq!(reason("app").hidden_reason, Some(HiddenReason::HiddenApp));
        assert_eq!(
            reason("no_class").hidden_reason,
            Some(HiddenReason::NoClass)
        );
        // An unknown reason (a newer extension) stays hidden, reason unknown.
        let ev = reason("later");
        assert_eq!((ev.hidden, ev.hidden_reason), (true, None));
        // No reason at all: still hidden.
        let ev = parse_focus(
            r#"{"wmClass":null,"title":null,"pid":null,"windowId":null,"hidden":true,"ts":5}"#,
        )
        .unwrap();
        assert_eq!((ev.hidden, ev.hidden_reason), (true, None));
    }

    #[test]
    fn a_visible_payload_has_no_hidden_reason() {
        let ev = parse_focus(
            r#"{"wmClass":"a","title":"b","pid":1,"windowId":2,"hidden":false,"hiddenReason":"app","ts":5}"#,
        )
        .unwrap();
        assert_eq!((ev.hidden, ev.hidden_reason), (false, None));
        assert_eq!(ev.wm_class.as_deref(), Some("a"));
    }

    #[test]
    fn malformed_focus_payloads_are_rejected() {
        for bad in [
            "",
            "not json",
            "{}",
            r#"{"wmClass":"a","title":"b","pid":-1,"windowId":1,"hidden":false,"ts":1}"#,
            r#"{"wmClass":"a","title":"b","pid":1,"windowId":1,"hidden":"no","ts":1}"#,
            r#"{"wmClass":"a","title":"b","pid":1,"windowId":1,"hidden":false}"#,
        ] {
            assert!(parse_focus(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn info_interface_parses_and_is_checked() {
        assert_eq!(
            parse_info_interface(r#"{"version":"1.0","interface":1}"#),
            Some(1)
        );
        assert_eq!(parse_info_interface(r#"{"version":"1.0"}"#), None);
        assert_eq!(parse_info_interface("garbage"), None);
        assert_eq!(
            check_interface(0),
            Err(CaptureError::ExtensionTooOld { need: 2, found: 0 })
        );
        assert_eq!(
            check_interface(1),
            Err(CaptureError::ExtensionTooOld { need: 2, found: 1 })
        );
        assert_eq!(check_interface(2), Ok(()));
        assert_eq!(check_interface(3), Ok(()));
    }

    #[test]
    fn menu_actions_map() {
        assert_eq!(
            parse_menu_action("pause_resume"),
            Some(TrayAction::PauseResume)
        );
        assert_eq!(
            parse_menu_action("stop_summarize"),
            Some(TrayAction::StopSummarize)
        );
        assert_eq!(parse_menu_action("open"), Some(TrayAction::Open));
        assert_eq!(parse_menu_action("quit"), Some(TrayAction::Quit));
        assert_eq!(parse_menu_action("Quit"), None);
    }

    #[test]
    fn session_signals_map() {
        assert_eq!(session_signal("Locked"), Some(SessionSignal::Locked));
        assert_eq!(session_signal("Unlocked"), Some(SessionSignal::Unlocked));
        assert_eq!(session_signal("Idle"), Some(SessionSignal::Idle));
        assert_eq!(session_signal("Active"), Some(SessionSignal::Active));
        assert_eq!(session_signal("FocusChanged"), None);
    }

    #[test]
    fn tray_states_map_to_set_status_args() {
        assert_eq!(tray_status(&TrayState::Idle), ("idle", ""));
        assert_eq!(
            tray_status(&TrayState::Recording { label: "r".into() }),
            ("recording", "r")
        );
        assert_eq!(
            tray_status(&TrayState::Paused { label: "p".into() }),
            ("paused", "p")
        );
        assert_eq!(tray_status(&TrayState::Degraded), ("degraded", ""));
    }

    #[test]
    fn extension_error_names_map() {
        let e = |s: &str| map_error_name(&format!("{ERROR_PREFIX}{s}"), Some("m"));
        assert_eq!(e("NoFocus"), CaptureError::NoFocus);
        assert_eq!(e("NoCapture"), CaptureError::Hidden);
        assert_eq!(e("AccessDenied"), CaptureError::AccessDenied);
        assert_eq!(e("BadArgs"), CaptureError::BadArgs("m".into()));
        assert_eq!(e("Timeout"), CaptureError::Timeout);
        // A broken capture is a backend error, never a hidden window.
        assert_eq!(e("Failed"), CaptureError::Backend("extension: m".into()));
        assert!(matches!(e("Other"), CaptureError::Backend(_)));
        assert_eq!(
            map_error_name("org.freedesktop.DBus.Error.ServiceUnknown", None),
            CaptureError::ExtensionGone
        );
        assert_eq!(
            map_error_name("org.freedesktop.DBus.Error.NameHasNoOwner", None),
            CaptureError::ExtensionGone
        );
    }

    #[test]
    fn method_timeout_is_timeout_and_broken_connection_is_gone() {
        let io = |kind| zbus::Error::InputOutput(std::sync::Arc::new(std::io::Error::from(kind)));
        assert_eq!(
            map_zbus_error(&io(std::io::ErrorKind::TimedOut)),
            CaptureError::Timeout
        );
        assert_eq!(
            map_zbus_error(&io(std::io::ErrorKind::BrokenPipe)),
            CaptureError::ExtensionGone
        );
    }
}
