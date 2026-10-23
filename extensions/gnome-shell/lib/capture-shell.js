// Focused-window capture through GNOME's own window-capture path (the
// compositor actor's texture, composited by Shell.Screenshot), so no portal
// or permission dialog is involved. Callers decide *whether* to capture
// (lib/policy.js capturePlan); this file only turns a Meta.Window into JPEG
// bytes.
import Gio from 'gi://Gio';
import Shell from 'gi://Shell';

import {cursorOffset} from './policy.js';
import {encodeJpeg} from './jpeg.js';

/**
 * @param {Meta.Window} window the focused window, already cleared by capturePlan
 * @param {{includeCursor: boolean, scalePercent: number, quality: number}} opts
 * @returns {Promise<Uint8Array>} JPEG bytes
 */
export async function captureWindowJpeg(window, {includeCursor, scalePercent, quality}) {
    // No module-scope side effects. Idempotent; gnome-shell's screenshot.js
    // has normally done this already.
    Gio._promisify(Shell.Screenshot, 'composite_to_stream');

    const actor = window.get_compositor_private();
    if (!actor)
        throw new Error('window has no compositor actor');

    // Everything up to the first await runs synchronously, so the pixels are
    // those of the window that capturePlan just cleared.
    const texture = actor.paint_to_content(null).get_texture();
    // ASSUMPTION (GNOME 46-50): composite_to_stream's `scale` is the texture
    // scale (GNOME 50 screenshot.js documents it as "The texture scale"), so it
    // gets the actor's resource scale, not scalePercent; we downscale below.
    const bufferScale = actor.get_resource_scale();
    const cursor = includeCursor ? cursorFor(window, bufferScale) : null;

    const stream = Gio.MemoryOutputStream.new_resizable();
    let pixbuf;
    try {
        // Call shape: (texture, x, y, w, h, scale, cursor, cx, cy, cursorScale, stream).
        // ASSUMPTION: cursor_scale 1 with the hotspot and position in texture pixels.
        pixbuf = await Shell.Screenshot.composite_to_stream(
            texture, 0, 0, -1, -1, bufferScale,
            cursor?.texture ?? null, cursor?.x ?? 0, cursor?.y ?? 0, 1,
            stream);
    } finally {
        // The stream receives GNOME's own encoding of the frame; we only want the pixbuf.
        stream.close(null);
    }

    return encodeJpeg(pixbuf, scalePercent, quality);
}

/** Cursor sprite and its position in window-texture pixels, or null. */
function cursorFor(window, bufferScale) {
    const tracker = global.backend.get_cursor_tracker();
    const texture = tracker.get_sprite();
    if (!texture)
        return null;
    const [hotX, hotY] = tracker.get_hot();
    const [pointerX, pointerY] = global.get_pointer();
    // The window texture covers the buffer rect (frame plus client-side shadows).
    const rect = window.get_buffer_rect();
    const at = cursorOffset({
        pointerX, pointerY, hotX, hotY,
        rectX: rect.x, rectY: rect.y, rectWidth: rect.width, rectHeight: rect.height,
        bufferScale,
    });
    return at === null ? null : {texture, x: at.x, y: at.y};
}
