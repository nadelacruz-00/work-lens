// Real GdkPixbuf check of lib/jpeg.js (needs the GdkPixbuf typelib, so it is
// not part of run.js): gjs -m extensions/gnome-shell/tests/jpeg.itest.js
import GdkPixbuf from 'gi://GdkPixbuf';
import GLib from 'gi://GLib';
import System from 'system';

import {describe, it, assert, runAll} from './harness.js';
import {encodeJpeg} from '../lib/jpeg.js';

// composite_to_stream hands back an RGBA pixbuf, so frames default to alpha.
function frame(width, height, alpha = true, rgba = 0x336699ff) {
    const p = GdkPixbuf.Pixbuf.new(GdkPixbuf.Colorspace.RGB, alpha, 8, width, height);
    p.fill(rgba);
    return p;
}

// Deterministic noise over a gradient: enough detail that JPEG quality matters.
function noisyFrame(width, height) {
    const rowstride = width * 3;
    const data = new Uint8Array(rowstride * height);
    let seed = 12345;
    for (let y = 0; y < height; y++) {
        for (let x = 0; x < width; x++) {
            for (let c = 0; c < 3; c++) {
                seed = (seed * 1103515245 + 12345) >>> 0;
                const gradient = ((x + y) * 255 / (width + height)) | 0;
                data[y * rowstride + x * 3 + c] = (gradient + (seed >>> 24)) & 0xff;
            }
        }
    }
    return GdkPixbuf.Pixbuf.new_from_bytes(new GLib.Bytes(data), GdkPixbuf.Colorspace.RGB, false, 8,
        width, height, rowstride);
}

function decode(bytes) {
    const loader = GdkPixbuf.PixbufLoader.new_with_type('jpeg');
    loader.write(bytes);
    loader.close();
    return loader.get_pixbuf();
}

describe('encodeJpeg', () => {
    it('returns JPEG bytes (SOI marker)', () => {
        const jpeg = encodeJpeg(frame(200, 100), 100, 70);
        assert.ok(jpeg instanceof Uint8Array);
        assert.equal(jpeg[0], 0xff);
        assert.equal(jpeg[1], 0xd8);
    });
    it('downscales to scale_percent of the frame', () => {
        const out = decode(encodeJpeg(frame(1920, 1080), 60, 70));
        assert.equal(out.get_width(), 1152);
        assert.equal(out.get_height(), 648);
    });
    it('keeps the size at 100 percent', () => {
        const out = decode(encodeJpeg(frame(321, 123), 100, 95));
        assert.equal(out.get_width(), 321);
        assert.equal(out.get_height(), 123);
    });
    it('accepts an RGB frame too', () => {
        const out = decode(encodeJpeg(frame(40, 30, false), 50, 70));
        assert.equal(out.get_width(), 20);
        assert.equal(out.get_has_alpha(), false);
    });
    it('flattens transparent pixels onto white', () => {
        const out = decode(encodeJpeg(frame(16, 16, true, 0x00000000), 100, 95));
        const px = out.get_pixels();
        assert.ok(px[0] > 240 && px[1] > 240 && px[2] > 240, `got ${px[0]},${px[1]},${px[2]}`);
    });
    it('q95 output is larger than q30 output on a detailed frame', () => {
        const noisy = noisyFrame(128, 96);
        const lo = encodeJpeg(noisy, 100, 30).length;
        const hi = encodeJpeg(noisy, 100, 95).length;
        assert.ok(hi > lo, `q30=${lo} q95=${hi}`);
    });
});

System.exit(runAll() === 0 ? 0 : 1);
