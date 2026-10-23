import {describe, it, assert} from './harness.js';
import {focusPayload, idleTransition} from '../lib/signals.js';

describe('focusPayload', () => {
    const base = {wmClass: 'firefox', title: 'Docs', pid: 42, windowId: 7, hiddenApps: [], now: 1700000000000};
    it('visible window carries all fields', () => {
        assert.deepEqual(JSON.parse(focusPayload(base)), {
            wmClass: 'firefox', title: 'Docs', pid: 42, windowId: 7, hidden: false, ts: 1700000000000,
        });
    });
    it('hidden app nulls identity fields but keeps ts', () => {
        const o = JSON.parse(focusPayload({...base, hiddenApps: ['firefox']}));
        assert.deepEqual(o, {wmClass: null, title: null, pid: null, windowId: null, hidden: true, ts: 1700000000000});
    });
    it('own app is hidden', () => {
        const o = JSON.parse(focusPayload({...base, wmClass: 'com.nadelacruz.worklens'}));
        assert.equal(o.hidden, true);
        assert.equal(o.wmClass, null);
    });
    it('no focused window yields nulls and hidden false', () => {
        const o = JSON.parse(focusPayload({...base, wmClass: null, title: null, pid: null, windowId: null}));
        assert.deepEqual(o, {wmClass: null, title: null, pid: null, windowId: null, hidden: false, ts: 1700000000000});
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
