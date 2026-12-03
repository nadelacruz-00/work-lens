//! One window screenshot through ScreenCaptureKit (`SCScreenshotManager`,
//! macOS 14). The pixels leave the completion handlers as plain bytes; the
//! JPEG is encoded on a blocking thread.

use std::sync::{Arc, Mutex};

use block2::RcBlock;
use objc2::AllocAnyThread;
use objc2_core_graphics::{CGDataProvider, CGImage};
use objc2_foundation::NSError;
use objc2_screen_capture_kit::{
    SCContentFilter, SCScreenshotManager, SCShareableContent, SCStreamConfiguration,
};
use tokio::sync::oneshot;
use worklens_platform::CaptureError;

use crate::jpeg::scaled_size;

/// Raw 8-bit BGRA pixels of one window.
pub struct Pixels {
    pub width: usize,
    pub height: usize,
    pub stride: usize,
    pub bytes: Vec<u8>,
}

/// `SCStreamErrorUserDeclined`: the Screen Recording permission is missing.
const SC_USER_DECLINED: isize = -3801;
/// `kCVPixelFormatType_32BGRA`.
const BGRA: u32 = u32::from_be_bytes(*b"BGRA");

type Reply = Arc<Mutex<Option<oneshot::Sender<Result<Pixels, CaptureError>>>>>;

fn send(reply: &Reply, result: Result<Pixels, CaptureError>) {
    if let Some(tx) = reply.lock().ok().and_then(|mut g| g.take()) {
        let _ = tx.send(result);
    }
}

fn sc_error(err: *mut NSError) -> CaptureError {
    // SAFETY: null or a live NSError for the length of the handler.
    match unsafe { err.as_ref() } {
        Some(e) if e.code() == SC_USER_DECLINED => CaptureError::AccessDenied,
        Some(e) => CaptureError::Backend(format!("screencapturekit error {}", e.code())),
        None => CaptureError::Backend("screencapturekit gave no result".into()),
    }
}

/// Captures the on-screen window `window_id`, scaled to `scale_percent`.
/// [`CaptureError::NoFocus`] when the window is not on screen.
pub async fn window(
    window_id: u32,
    scale_percent: u32,
    include_cursor: bool,
) -> Result<Pixels, CaptureError> {
    start(window_id, scale_percent, include_cursor)
        .await
        .unwrap_or_else(|_| {
            Err(CaptureError::Backend(
                "screencapturekit dropped the reply".into(),
            ))
        })
}

/// Starts the request. The blocks stay in this function: ScreenCaptureKit
/// copies the blocks it keeps, and the future must stay `Send`.
fn start(
    window_id: u32,
    scale_percent: u32,
    include_cursor: bool,
) -> oneshot::Receiver<Result<Pixels, CaptureError>> {
    let (tx, rx) = oneshot::channel();
    let reply: Reply = Arc::new(Mutex::new(Some(tx)));
    let outer = reply.clone();
    let on_content = RcBlock::new(move |content: *mut SCShareableContent, err: *mut NSError| {
        // SAFETY: null or live for the length of the handler.
        let Some(content) = (unsafe { content.as_ref() }) else {
            send(&outer, Err(sc_error(err)));
            return;
        };
        // SAFETY: plain getters on a live object.
        let found = unsafe { content.windows() }
            .iter()
            .find(|w| unsafe { w.windowID() } == window_id);
        let Some(win) = found else {
            send(&outer, Err(CaptureError::NoFocus));
            return;
        };
        // SAFETY: documented initialiser and setters, macOS 14 or later.
        unsafe {
            let filter =
                SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &win);
            let frame = win.frame();
            let pps = f64::from(filter.pointPixelScale()).max(1.0);
            let (w, h) = scaled_size(
                (frame.size.width * pps).round().max(1.0) as usize,
                (frame.size.height * pps).round().max(1.0) as usize,
                scale_percent,
            );
            let config = SCStreamConfiguration::new();
            config.setWidth(w);
            config.setHeight(h);
            config.setPixelFormat(BGRA);
            config.setShowsCursor(include_cursor);
            config.setIgnoreShadowsSingleWindow(true);
            let on_image = image_handler(outer.clone());
            SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
                &filter,
                &config,
                Some(&on_image),
            );
        }
    });
    // SAFETY: class method with a completion handler.
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            true,
            true,
            &on_content,
        );
    }
    rx
}

fn image_handler(reply: Reply) -> RcBlock<dyn Fn(*mut CGImage, *mut NSError)> {
    RcBlock::new(move |image: *mut CGImage, err: *mut NSError| {
        // SAFETY: null or live for the length of the handler.
        match unsafe { image.as_ref() } {
            Some(img) => send(&reply, pixels(img)),
            None => send(&reply, Err(sc_error(err))),
        }
    })
}

fn pixels(img: &CGImage) -> Result<Pixels, CaptureError> {
    let width = CGImage::width(Some(img));
    let height = CGImage::height(Some(img));
    let stride = CGImage::bytes_per_row(Some(img));
    if CGImage::bits_per_pixel(Some(img)) != 32 {
        return Err(CaptureError::Backend("unexpected pixel format".into()));
    }
    let data = CGImage::data_provider(Some(img))
        .and_then(|p| CGDataProvider::data(Some(&p)))
        .ok_or_else(|| CaptureError::Backend("no pixel data".into()))?;
    Ok(Pixels {
        width,
        height,
        stride,
        bytes: data.to_vec(),
    })
}
