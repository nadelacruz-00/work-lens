// Real GdkPixbuf check of lib/jpeg.js (needs the GdkPixbuf typelib, so it is
// not part of run.js): gjs -m extensions/gnome-shell/tests/jpeg.itest.js
import GdkPixbuf from 'gi://GdkPixbuf';
import System from 'system';

import {describe, it, assert, runAll} from './harness.js';
import {encodeJpeg} from '../lib/jpeg.js';

// composite_to_stream hands back an RGBA pixbuf, so frames default to alpha.
function frame(width, height, alpha = true, rgba = 0x336699ff) {
    const p = GdkPixbuf.Pixbuf.new(GdkPixbuf.Colorspace.RGB, alpha, 8, width, height);
    p.fill(rgba);
    return p;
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
    it('higher quality is not smaller', () => {
        const solid = frame(64, 64);
        const px = solid.get_pixels();
        const lo = encodeJpeg(solid, 100, 30).length;
        const hi = encodeJpeg(solid, 100, 95).length;
        assert.ok(px.length > 0 && hi >= lo, `q30=${lo} q95=${hi}`);
    });
});

System.exit(runAll() === 0 ? 0 : 1);
