import {describe, it, assert} from './harness.js';
import {
    focusPayload, idleTransition, idleThresholdMs, infoJson, lockState, lockTransition, shouldEmitFocus,
    TITLE_DEBOUNCE_MS, pairAnnouncements, captureLogLine,
} from '../lib/signals.js';

describe('focusPayload', () => {
    const base = {wmClass: 'firefox', title: 'Docs', pid: 42, windowId: 7, hiddenApps: [], now: 1700000000000};
    it('visible window carries all fields', () => {
        assert.deepEqual(JSON.parse(focusPayload(base)), {
            wmClass: 'firefox', title: 'Docs', pid: 42, windowId: 7, hidden: false, ts: 1700000000000,
        });
    });
    it('hidden app nulls identity fields but keeps ts, with reason app', () => {
        const o = JSON.parse(focusPayload({...base, hiddenApps: ['firefox']}));
        assert.deepEqual(o, {
            wmClass: null, title: null, pid: null, windowId: null, hidden: true, hiddenReason: 'app',
            ts: 1700000000000,
        });
    });
    it('own app is hidden, with reason self', () => {
        const o = JSON.parse(focusPayload({...base, wmClass: 'com.nadelacruz.worklens'}));
        assert.equal(o.hidden, true);
        assert.equal(o.wmClass, null);
        assert.equal(o.hiddenReason, 'self');
    });
    it('a visible window or no focus carries no hiddenReason', () => {
        assert.equal('hiddenReason' in JSON.parse(focusPayload(base)), false);
        assert.equal('hiddenReason' in JSON.parse(focusPayload({hasFocus: false, hiddenApps: [], now: 1})), false);
    });
    it('no focused window: all null and hidden false', () => {
        const o = JSON.parse(focusPayload({hasFocus: false, hiddenApps: [], now: 1700000000000}));
        assert.deepEqual(o, {wmClass: null, title: null, pid: null, windowId: null, hidden: false, ts: 1700000000000});
    });
    it('no focus ignores any stray window fields', () => {
        const o = JSON.parse(focusPayload({...base, hasFocus: false}));
        assert.deepEqual(o, {wmClass: null, title: null, pid: null, windowId: null, hidden: false, ts: 1700000000000});
    });
    it('hasFocus omitted means focused (fails closed for a missing class)', () => {
        assert.equal(JSON.parse(focusPayload({...base, wmClass: null})).hidden, true);
        assert.equal(JSON.parse(focusPayload({...base, hasFocus: true, wmClass: null})).hidden, true);
    });
    it('an unknown pid (0 or -1 from Meta) is null', () => {
        assert.equal(JSON.parse(focusPayload({...base, pid: 0})).pid, null);
        assert.equal(JSON.parse(focusPayload({...base, pid: -1})).pid, null);
    });
    it('a window without a class fails closed even when it has a title, with reason no_class', () => {
        for (const wmClass of [null, undefined, '']) {
            const o = JSON.parse(focusPayload({...base, wmClass}));
            assert.deepEqual(o, {
                wmClass: null, title: null, pid: null, windowId: null, hidden: true, hiddenReason: 'no_class',
                ts: 1700000000000,
            });
        }
    });
});

describe('idleTransition', () => {
    const T = 300000;
    it('below threshold while active -> null', () => {
        assert.equal(idleTransition(false, 299999, T), null);
    });
    it('at threshold while active -> Idle', () => {
        assert.equal(idleTransition(false, 300000, T), 'Idle');
    });
    it('still idle -> null', () => {
        assert.equal(idleTransition(true, 400000, T), null);
    });
    it('activity after idle -> Active', () => {
        assert.equal(idleTransition(true, 0, T), 'Active');
        assert.equal(idleTransition(true, 299999, T), 'Active');
    });
});

describe('idleThresholdMs', () => {
    it('converts minutes to milliseconds', () => {
        assert.equal(idleThresholdMs(5), 300000);
        assert.equal(idleThresholdMs(1), 60000);
        assert.equal(idleThresholdMs(30), 1800000);
    });
    it('clamps to 1..=30 minutes', () => {
        assert.equal(idleThresholdMs(0), 60000);
        assert.equal(idleThresholdMs(31), 1800000);
    });
    it('falls back to 5 minutes for non-integers', () => {
        assert.equal(idleThresholdMs(NaN), 300000);
        assert.equal(idleThresholdMs(undefined), 300000);
        assert.equal(idleThresholdMs(2.5), 300000);
    });
});

describe('infoJson', () => {
    it('reports version-name and interface 1', () => {
        assert.equal(infoJson('0.1.0'), '{"version":"0.1.0","interface":2}');
    });
});

describe('lockState / lockTransition', () => {
    it('locked when either the session mode or the shield says so', () => {
        assert.equal(lockState({sessionLocked: false, shieldLocked: false}), false);
        assert.equal(lockState({sessionLocked: true, shieldLocked: false}), true);
        assert.equal(lockState({sessionLocked: false, shieldLocked: true}), true);
        assert.equal(lockState({sessionLocked: false, shieldLocked: undefined}), false);
    });
    it('emits only on edges', () => {
        assert.equal(lockTransition(false, true), 'Locked');
        assert.equal(lockTransition(true, false), 'Unlocked');
        assert.equal(lockTransition(true, true), null);
        assert.equal(lockTransition(false, false), null);
    });
});

describe('shouldEmitFocus', () => {
    const a = focusPayload({wmClass: 'firefox', title: 'A', pid: 1, windowId: 2, hiddenApps: [], now: 1});
    const aLater = focusPayload({wmClass: 'firefox', title: 'A', pid: 1, windowId: 2, hiddenApps: [], now: 99});
    const b = focusPayload({wmClass: 'firefox', title: 'B', pid: 1, windowId: 2, hiddenApps: [], now: 99});
    it('emits the first payload', () => {
        assert.equal(shouldEmitFocus(null, a, false), true);
    });
    it('suppresses a payload that differs only in ts', () => {
        assert.equal(shouldEmitFocus(a, aLater, false), false);
    });
    it('emits when any identity field changes', () => {
        assert.equal(shouldEmitFocus(a, b, false), true);
    });
    it('never emits while locked', () => {
        assert.equal(shouldEmitFocus(null, a, true), false);
        assert.equal(shouldEmitFocus(a, b, true), false);
    });
    it('two hidden payloads with the same reason are the same focus', () => {
        const h1 = focusPayload({wmClass: 'x', title: 'one', pid: 1, windowId: 1, hiddenApps: ['x'], now: 1});
        const h2 = focusPayload({wmClass: 'y', title: 'two', pid: 2, windowId: 2, hiddenApps: ['y'], now: 2});
        assert.equal(shouldEmitFocus(h1, h2, false), false);
    });
    it('a hidden app after the own app is a new focus (the reason changed)', () => {
        const own = focusPayload({wmClass: 'com.nadelacruz.worklens', title: 't', pid: 1, windowId: 1,
            hiddenApps: ['x'], now: 1});
        const app = focusPayload({wmClass: 'x', title: 't', pid: 1, windowId: 1, hiddenApps: ['x'], now: 2});
        assert.equal(shouldEmitFocus(own, app, false), true);
    });
});

describe('title debounce', () => {
    it('is a trailing 1000 ms', () => {
        assert.equal(TITLE_DEBOUNCE_MS, 1000);
    });
});

describe('pairAnnouncements', () => {
    it('unlocked and active: Unlocked, Active, then the current focus', () => {
        assert.deepEqual(pairAnnouncements({locked: false, idle: false}),
            {signals: ['Unlocked', 'Active'], focus: true});
    });
    it('locked: Locked, Active, and no focus', () => {
        assert.deepEqual(pairAnnouncements({locked: true, idle: false}),
            {signals: ['Locked', 'Active'], focus: false});
    });
    it('idle: Unlocked, Idle, then focus', () => {
        assert.deepEqual(pairAnnouncements({locked: false, idle: true}),
            {signals: ['Unlocked', 'Idle'], focus: true});
    });
    it('locked and idle: Locked then Idle, no focus', () => {
        assert.deepEqual(pairAnnouncements({locked: true, idle: true}), {signals: ['Locked', 'Idle'], focus: false});
    });
    it('always states both lock and idle, so a re-paired client is corrected', () => {
        for (const locked of [false, true]) {
            for (const idle of [false, true])
                assert.equal(pairAnnouncements({locked, idle}).signals.length, 2);
        }
    });
});

describe('captureLogLine', () => {
    it('reports size and whole milliseconds only', () => {
        assert.equal(captureLogLine(12345, 23456), 'WorkLens: capture 12345 B in 23 ms');
        assert.equal(captureLogLine(1, 499), 'WorkLens: capture 1 B in 0 ms');
        assert.equal(captureLogLine(1, 500), 'WorkLens: capture 1 B in 1 ms');
    });
});
