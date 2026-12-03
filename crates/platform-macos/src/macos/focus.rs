//! What has the focus, read through the Accessibility API, plus the screen
//! lock and idle time. All calls are blocking and safe on any thread.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_foundation::NSString;
use worklens_platform::HiddenReason;

use super::ffi::{self, Cf};
use crate::tracker::{Focus, hidden_reason};

/// AX calls give up after this long, so a hung app cannot stall the sampler.
const AX_TIMEOUT_SECS: f32 = 0.25;

/// Whether this process holds the Accessibility permission.
pub fn trusted() -> bool {
    // SAFETY: no arguments.
    unsafe { ffi::AXIsProcessTrusted() != 0 }
}

/// Whether this process holds the Screen Recording permission. Never prompts.
pub fn can_record() -> bool {
    // SAFETY: no arguments.
    unsafe { ffi::CGPreflightScreenCaptureAccess() }
}

/// Reads the focused app and window.
pub struct Sampler {
    system: Cf,
    own_pid: i32,
}

impl Sampler {
    pub fn new() -> Option<Self> {
        // SAFETY: Create returns +1 or null.
        let system = unsafe { Cf::own(ffi::AXUIElementCreateSystemWide())? };
        // SAFETY: a live AX element. On the system-wide element the timeout
        // applies to every element.
        unsafe { ffi::AXUIElementSetMessagingTimeout(system.as_ptr(), AX_TIMEOUT_SECS) };
        Some(Self {
            system,
            own_pid: std::process::id() as i32,
        })
    }

    /// The focus after the hidden policy. `None` without the Accessibility
    /// permission. Every read failure gives [`Focus::None`]: no window is
    /// then reported or captured (fail closed).
    pub fn focus(&self, hidden_apps: &[String]) -> Option<Focus> {
        if !trusted() {
            return None;
        }
        objc2::rc::autoreleasepool(|_| Some(self.read(hidden_apps)))
    }

    fn read(&self, hidden_apps: &[String]) -> Focus {
        let Some(app) = element(&self.system, "AXFocusedApplication") else {
            return Focus::None;
        };
        let mut pid = 0i32;
        // SAFETY: a live AX element and a valid out pointer.
        if unsafe { ffi::AXUIElementGetPid(app.as_ptr(), &mut pid) } != 0 || pid <= 0 {
            return Focus::None;
        }
        let bundle = bundle_id(pid);
        if let Some(reason) = hidden_reason(bundle.as_deref(), pid == self.own_pid, hidden_apps) {
            return Focus::Hidden(reason);
        }
        let Some(app_id) = bundle else {
            return Focus::Hidden(HiddenReason::NoClass);
        };
        let Some(window) = element(&app, "AXFocusedWindow") else {
            return Focus::None;
        };
        let title = attribute(&window, "AXTitle")
            .and_then(|t| t.string())
            .filter(|t| !t.trim().is_empty());
        let mut id = 0u32;
        // SAFETY: a live AX window element and a valid out pointer.
        let window_id = (unsafe { ffi::_AXUIElementGetWindow(window.as_ptr(), &mut id) } == 0
            && id != 0)
            .then_some(u64::from(id));
        Focus::Visible {
            app: app_id,
            title,
            pid: u32::try_from(pid).ok(),
            window_id,
        }
    }
}

/// An attribute value, owned. `None` on any AX error or no value.
fn attribute(el: &Cf, name: &str) -> Option<Cf> {
    let key = ffi::cf_str(name);
    let mut out: ffi::CFTypeRef = std::ptr::null();
    // SAFETY: a live element, a live key and a valid out pointer. Copy
    // returns +1 on success.
    let err =
        unsafe { ffi::AXUIElementCopyAttributeValue(el.as_ptr(), ffi::str_ptr(&key), &mut out) };
    if err != 0 {
        if !out.is_null() {
            // SAFETY: owned on any return that sets it.
            drop(unsafe { Cf::own(out) });
        }
        return None;
    }
    // SAFETY: +1 from Copy.
    unsafe { Cf::own(out) }
}

/// An attribute that must be an AX element.
fn element(el: &Cf, name: &str) -> Option<Cf> {
    // SAFETY: no arguments.
    let ax = unsafe { ffi::AXUIElementGetTypeID() };
    attribute(el, name).filter(|v| v.type_id() == ax)
}

/// The bundle id of a running app, through `NSRunningApplication`.
fn bundle_id(pid: i32) -> Option<String> {
    // SAFETY: class method with a pid_t argument and an optional object
    // result; `bundleIdentifier` returns an optional NSString.
    unsafe {
        let app: Option<Retained<AnyObject>> = msg_send![
            class!(NSRunningApplication),
            runningApplicationWithProcessIdentifier: pid
        ];
        let id: Option<Retained<NSString>> = msg_send![&*app?, bundleIdentifier];
        Some(id?.to_string()).filter(|s| !s.is_empty())
    }
}

/// Whether the screen is locked or the session is not on the console (fast
/// user switching). No session dictionary (no GUI login) counts as unlocked.
pub fn locked() -> bool {
    // SAFETY: Copy returns +1 or null.
    let Some(dict) = (unsafe { Cf::own(ffi::CGSessionCopyCurrentDictionary()) }) else {
        return false;
    };
    let get = |key: &str| {
        let k = ffi::cf_str(key);
        // SAFETY: a live dictionary and key; Get does not retain.
        unsafe { ffi::CFDictionaryGetValue(dict.as_ptr(), ffi::str_ptr(&k)) }
    };
    let on_console = get("kCGSSessionOnConsoleKey");
    // SAFETY: values from a live dictionary.
    unsafe {
        ffi::cf_true(get("CGSSessionScreenIsLocked"))
            || (!on_console.is_null() && !ffi::cf_true(on_console))
    }
}

/// Seconds since the last keyboard, mouse or trackpad input.
pub fn idle_secs() -> f64 {
    // SAFETY: plain values.
    unsafe {
        ffi::CGEventSourceSecondsSinceLastEventType(
            ffi::COMBINED_SESSION_STATE,
            ffi::ANY_INPUT_EVENT,
        )
    }
}
