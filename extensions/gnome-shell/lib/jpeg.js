// Pixbuf -> JPEG step of the capture path. Importable outside gnome-shell
// (only GdkPixbuf), so tests/jpeg.itest.js exercises it for real.
import GdkPixbuf from 'gi://GdkPixbuf';

import {scaledSize} from './policy.js';

/**
 * Scales the frame and flattens it onto an opaque white RGB pixbuf in one
 * pass. JPEG has no alpha, and glycin-backed gdk-pixbuf (GNOME 49+) refuses to
 * encode RGBA as JPEG; composite_to_stream returns RGBA.
 *
 * @param {GdkPixbuf.Pixbuf} pixbuf full-size frame (RGB or RGBA)
 * @param {number} scalePercent 10..=100, already validated by capturePlan
 * @param {number} quality 30..=95, already validated by capturePlan
 * @returns {Uint8Array} JPEG bytes
 */
export function encodeJpeg(pixbuf, scalePercent, quality) {
    const srcW = pixbuf.get_width();
    const srcH = pixbuf.get_height();
    const {width, height} = scaledSize(srcW, srcH, scalePercent);
    const flat = GdkPixbuf.Pixbuf.new(GdkPixbuf.Colorspace.RGB, false, 8, width, height);
    flat.fill(0xffffffff);
    pixbuf.composite(flat, 0, 0, width, height, 0, 0, width / srcW, height / srcH,
        GdkPixbuf.InterpType.BILINEAR, 255);
    const [ok, jpeg] = flat.save_to_bufferv('jpeg', ['quality'], [String(quality)]);
    if (!ok || !jpeg?.length)
        throw new Error('JPEG encoding failed');
    return jpeg;
}
