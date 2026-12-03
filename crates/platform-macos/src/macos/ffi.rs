//! The C functions WorkLens calls directly. The binding crates put these
//! behind many cargo features, and a missing feature shows only on a Mac,
//! so the few calls are declared here.

#![allow(non_snake_case, non_upper_case_globals)]

use std::ffi::c_void;
use std::ptr::NonNull;

use objc2_core_foundation::CFString;

pub type CFTypeRef = *const c_void;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    pub fn CFRelease(cf: CFTypeRef);
    pub fn CFGetTypeID(cf: CFTypeRef) -> usize;
    pub fn CFStringGetTypeID() -> usize;
    pub fn CFBooleanGetTypeID() -> usize;
    pub fn CFBooleanGetValue(b: CFTypeRef) -> u8;
    pub fn CFDictionaryGetValue(dict: CFTypeRef, key: CFTypeRef) -> CFTypeRef;
    pub fn CFRunLoopGetCurrent() -> *mut c_void;
    pub fn CFRunLoopAddSource(rl: *mut c_void, source: *mut c_void, mode: CFTypeRef);
    pub fn CFRunLoopRun();
    pub static kCFRunLoopDefaultMode: CFTypeRef;
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    pub fn AXIsProcessTrusted() -> u8;
    pub fn AXUIElementCreateSystemWide() -> CFTypeRef;
    pub fn AXUIElementCopyAttributeValue(
        el: CFTypeRef,
        attr: CFTypeRef,
        out: *mut CFTypeRef,
    ) -> i32;
    pub fn AXUIElementGetPid(el: CFTypeRef, pid: *mut i32) -> i32;
    pub fn AXUIElementSetMessagingTimeout(el: CFTypeRef, secs: f32) -> i32;
    pub fn AXUIElementGetTypeID() -> usize;
    /// Private, but in every macOS release since 10.7. yabai, Hammerspoon
    /// and AltTab depend on it. It is the only link from an AX window to
    /// the CGWindowID that ScreenCaptureKit uses. Without it a window id
    /// would come from matching titles, which cannot tell two windows apart.
    pub fn _AXUIElementGetWindow(el: CFTypeRef, id: *mut u32) -> i32;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    pub fn CGSessionCopyCurrentDictionary() -> CFTypeRef;
    pub fn CGEventSourceSecondsSinceLastEventType(state: i32, event_type: u32) -> f64;
    pub fn CGPreflightScreenCaptureAccess() -> bool;
}

pub type PowerCallback = unsafe extern "C" fn(*mut c_void, u32, u32, *mut c_void);

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    pub fn IORegisterForSystemPower(
        refcon: *mut c_void,
        port: *mut *mut c_void,
        callback: PowerCallback,
        notifier: *mut u32,
    ) -> u32;
    pub fn IOAllowPowerChange(kernel_port: u32, notification_id: isize) -> i32;
    pub fn IONotificationPortGetRunLoopSource(port: *mut c_void) -> *mut c_void;
}

// NSRunningApplication lives in AppKit. The CLI does not link AppKit
// otherwise.
#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {}

/// `kCGEventSourceStateCombinedSessionState`.
pub const COMBINED_SESSION_STATE: i32 = 0;
/// `kCGAnyInputEventType` (`~0`).
pub const ANY_INPUT_EVENT: u32 = u32::MAX;
/// `iokit_common_msg(0x270)`, `(0x280)` and `(0x300)`.
pub const MSG_CAN_SYSTEM_SLEEP: u32 = 0xE000_0270;
pub const MSG_SYSTEM_WILL_SLEEP: u32 = 0xE000_0280;
pub const MSG_SYSTEM_HAS_POWERED_ON: u32 = 0xE000_0300;

/// An owned CF reference (from a Create or Copy call), released on drop.
pub struct Cf(NonNull<c_void>);

// SAFETY: the CF objects held here (AX elements, dictionaries, strings)
// are immutable or thread-safe CF types.
unsafe impl Send for Cf {}

impl Cf {
    /// Takes ownership of `p` (+1 retained); `None` for null.
    ///
    /// # Safety
    /// `p` is null or a CF object the caller owns.
    pub unsafe fn own(p: CFTypeRef) -> Option<Self> {
        NonNull::new(p.cast_mut()).map(Self)
    }

    pub fn as_ptr(&self) -> CFTypeRef {
        self.0.as_ptr().cast_const()
    }

    pub fn type_id(&self) -> usize {
        // SAFETY: a live CF object.
        unsafe { CFGetTypeID(self.as_ptr()) }
    }

    /// The string value, when this is a CFString.
    pub fn string(&self) -> Option<String> {
        // SAFETY: checked to be a CFString before the cast.
        unsafe {
            (self.type_id() == CFStringGetTypeID())
                .then(|| (*self.as_ptr().cast::<CFString>()).to_string())
        }
    }
}

impl Drop for Cf {
    fn drop(&mut self) {
        // SAFETY: owned since `own`.
        unsafe { CFRelease(self.as_ptr()) }
    }
}

/// `true` when `value` (unowned, may be null) is CFBoolean true.
///
/// # Safety
/// `value` is null or a live CF object.
pub unsafe fn cf_true(value: CFTypeRef) -> bool {
    unsafe {
        !value.is_null()
            && CFGetTypeID(value) == CFBooleanGetTypeID()
            && CFBooleanGetValue(value) != 0
    }
}

/// A CFString for `s`, as an unowned pointer while `keep` lives.
pub fn cf_str(s: &str) -> objc2_core_foundation::CFRetained<CFString> {
    CFString::from_str(s)
}

pub fn str_ptr(s: &CFString) -> CFTypeRef {
    (s as *const CFString).cast()
}
