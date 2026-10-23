import {describe, it, assert} from './harness.js';
import {captureDecision, validateCaptureArgs, TRAY_STATES, MENU_ACTIONS, OWN_APP_ID} from '../lib/policy.js';

const win = {};
const base = {focusWindow: win, wmClass: 'firefox', hiddenApps: [], locked: false};

describe('captureDecision', () => {
    it('ok for a normal focused window', () => {
        assert.equal(captureDecision(base), 'ok');
    });
    it('NoFocus without a focus window', () => {
        assert.equal(captureDecision({...base, focusWindow: null}), 'NoFocus');
    });
    it('own app is always NoCapture', () => {
        assert.equal(captureDecision({...base, wmClass: 'com.nadelacruz.worklens'}), 'NoCapture');
        assert.equal(OWN_APP_ID, 'com.nadelacruz.worklens');
    });
    it('hidden app is NoCapture', () => {
        assert.equal(captureDecision({...base, hiddenApps: ['firefox']}), 'NoCapture');
    });
    it('hiddenApps cannot un-hide the own app', () => {
        assert.equal(captureDecision({...base, wmClass: 'com.nadelacruz.worklens', hiddenApps: []}), 'NoCapture');
    });
    it('locked is NoCapture', () => {
        assert.equal(captureDecision({...base, locked: true}), 'NoCapture');
    });
});

describe('validateCaptureArgs', () => {
    it('scale bounds 10..=100', () => {
        assert.ok(validateCaptureArgs(9, 70) !== null);
        assert.equal(validateCaptureArgs(10, 70), null);
        assert.equal(validateCaptureArgs(100, 70), null);
        assert.ok(validateCaptureArgs(101, 70) !== null);
    });
    it('quality bounds 30..=95', () => {
        assert.ok(validateCaptureArgs(60, 29) !== null);
        assert.equal(validateCaptureArgs(60, 30), null);
        assert.equal(validateCaptureArgs(60, 95), null);
        assert.ok(validateCaptureArgs(60, 96) !== null);
    });
    it('rejects non-integers', () => {
        assert.ok(validateCaptureArgs(60.5, 70) !== null);
        assert.ok(validateCaptureArgs(NaN, 70) !== null);
    });
});

describe('constants', () => {
    it('tray states and menu actions', () => {
        assert.deepEqual(TRAY_STATES, ['idle', 'recording', 'paused', 'degraded']);
        assert.deepEqual(MENU_ACTIONS, ['pause_resume', 'stop_summarize', 'open', 'quit']);
    });
});
