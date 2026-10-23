import {describe, it, assert} from './harness.js';
import {PairingState} from '../lib/pairing.js';

const TOKEN = 'a'.repeat(64);
const file = content => () => content;

describe('PairingState', () => {
    it('accepts the matching token and binds the sender', () => {
        const p = new PairingState();
        assert.deepEqual(p.pair(TOKEN, ':1.5', file(TOKEN)), {ok: true});
        assert.ok(p.isAllowed(':1.5'));
        assert.ok(!p.isAllowed(':1.6'));
    });
    it('rejects a mismatching token', () => {
        const p = new PairingState();
        assert.deepEqual(p.pair('b'.repeat(64), ':1.5', file(TOKEN)), {ok: false, error: 'AccessDenied'});
        assert.ok(!p.isAllowed(':1.5'));
    });
    it('rejects a different-length token', () => {
        const p = new PairingState();
        assert.equal(p.pair(TOKEN + 'a', ':1.5', file(TOKEN)).ok, false);
        assert.equal(p.pair('a', ':1.5', file(TOKEN)).ok, false);
    });
    it('rejects an empty token even if the file is empty', () => {
        const p = new PairingState();
        assert.equal(p.pair('', ':1.5', file('')).ok, false);
        assert.ok(!p.isAllowed(':1.5'));
    });
    it('returns NotPaired when the pair file is missing (null)', () => {
        const p = new PairingState();
        assert.deepEqual(p.pair(TOKEN, ':1.5', file(null)), {ok: false, error: 'NotPaired'});
    });
    it('returns NotPaired when reading the pair file throws', () => {
        const p = new PairingState();
        const r = p.pair(TOKEN, ':1.5', () => { throw new Error('ENOENT'); });
        assert.deepEqual(r, {ok: false, error: 'NotPaired'});
    });
    it('reads the file on every call', () => {
        const p = new PairingState();
        let content = TOKEN;
        const read = () => content;
        assert.equal(p.pair(TOKEN, ':1.5', read).ok, true);
        content = 'c'.repeat(64);
        assert.equal(p.pair(TOKEN, ':1.6', read).ok, false);
        assert.equal(p.pair('c'.repeat(64), ':1.6', read).ok, true);
    });
    it('rebinds to a newer valid caller, dropping the old one', () => {
        const p = new PairingState();
        p.pair(TOKEN, ':1.5', file(TOKEN));
        p.pair(TOKEN, ':1.9', file(TOKEN));
        assert.ok(p.isAllowed(':1.9'));
        assert.ok(!p.isAllowed(':1.5'));
    });
    it('a failed pair does not disturb the existing binding', () => {
        const p = new PairingState();
        p.pair(TOKEN, ':1.5', file(TOKEN));
        p.pair('x'.repeat(64), ':1.9', file(TOKEN));
        assert.ok(p.isAllowed(':1.5'));
    });
    it('release clears the binding when the bound name vanishes', () => {
        const p = new PairingState();
        p.pair(TOKEN, ':1.5', file(TOKEN));
        p.release(':1.6');
        assert.ok(p.isAllowed(':1.5'));
        p.release(':1.5');
        assert.ok(!p.isAllowed(':1.5'));
    });
    it('nothing is allowed before pairing', () => {
        assert.ok(!new PairingState().isAllowed(':1.5'));
        assert.ok(!new PairingState().isAllowed(null));
    });
});
