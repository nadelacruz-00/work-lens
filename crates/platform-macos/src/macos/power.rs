//! Sleep and wake from IOKit, on a thread with its own run loop. A
//! sleep that IOKit asks about is always allowed: WorkLens never delays it.

use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use tokio::sync::mpsc::UnboundedSender;
use worklens_platform::{PlatformEvent, SessionSignal};

use super::ffi;

struct Ctx {
    tx: UnboundedSender<PlatformEvent>,
    root_port: AtomicU32,
    woke: Arc<AtomicBool>,
}

/// Starts the power thread. It runs for the life of the process. `woke` is
/// set on each wake, so the sampler announces the focus again.
pub fn spawn(tx: UnboundedSender<PlatformEvent>, woke: Arc<AtomicBool>) {
    let spawned = std::thread::Builder::new()
        .name("worklens-power".into())
        .spawn(move || run(tx, woke));
    if let Err(e) = spawned {
        tracing::warn!(code = "power_thread_failed", error = %e, "no sleep and wake events");
    }
}

fn run(tx: UnboundedSender<PlatformEvent>, woke: Arc<AtomicBool>) {
    // Leaked on purpose: IOKit keeps the pointer for the life of the process.
    let ctx: &'static Ctx = Box::leak(Box::new(Ctx {
        tx,
        root_port: AtomicU32::new(0),
        woke,
    }));
    let mut port: *mut c_void = std::ptr::null_mut();
    let mut notifier = 0u32;
    // SAFETY: valid out pointers; `ctx` outlives the registration.
    let root = unsafe {
        ffi::IORegisterForSystemPower(
            std::ptr::from_ref(ctx).cast_mut().cast(),
            &mut port,
            callback,
            &mut notifier,
        )
    };
    if root == 0 || port.is_null() {
        tracing::warn!(code = "power_register_failed", "no sleep and wake events");
        return;
    }
    ctx.root_port.store(root, Ordering::SeqCst);
    // SAFETY: the port's source goes on this thread's run loop, which then
    // runs for the life of the thread.
    unsafe {
        let source = ffi::IONotificationPortGetRunLoopSource(port);
        ffi::CFRunLoopAddSource(
            ffi::CFRunLoopGetCurrent(),
            source,
            ffi::kCFRunLoopDefaultMode,
        );
        ffi::CFRunLoopRun();
    }
}

unsafe extern "C" fn callback(refcon: *mut c_void, _service: u32, msg: u32, arg: *mut c_void) {
    // SAFETY: `refcon` is the leaked `Ctx`.
    let ctx = unsafe { &*refcon.cast::<Ctx>() };
    let root = ctx.root_port.load(Ordering::SeqCst);
    match msg {
        ffi::MSG_CAN_SYSTEM_SLEEP => {
            // SAFETY: `arg` is the notification id IOKit passed in.
            unsafe { ffi::IOAllowPowerChange(root, arg as isize) };
        }
        ffi::MSG_SYSTEM_WILL_SLEEP => {
            let _ = ctx.tx.send(PlatformEvent::Session(SessionSignal::Sleep));
            // SAFETY: as above.
            unsafe { ffi::IOAllowPowerChange(root, arg as isize) };
        }
        ffi::MSG_SYSTEM_HAS_POWERED_ON => {
            ctx.woke.store(true, Ordering::SeqCst);
            let _ = ctx.tx.send(PlatformEvent::Session(SessionSignal::Wake));
        }
        _ => {}
    }
}
