import {describe, it, assert} from './harness.js';
import {PairingState, pairFilePath, normalizePairFile} from '../lib/pairing.js';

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

describe('PairingState.isAuthorized', () => {
    it('requires the bound sender and the paired token', () => {
        const p = new PairingState();
        p.pair(TOKEN, ':1.5', file(TOKEN));
        assert.equal(p.isAuthorized(TOKEN, ':1.5'), true);
        assert.equal(p.isAuthorized(TOKEN, ':1.6'), false);
        assert.equal(p.isAuthorized('b'.repeat(64), ':1.5'), false);
        assert.equal(p.isAuthorized('', ':1.5'), false);
        assert.equal(p.isAuthorized(undefined, ':1.5'), false);
    });
    it('nothing is authorised before pairing', () => {
        assert.equal(new PairingState().isAuthorized(TOKEN, ':1.5'), false);
    });
    it('follows a re-pair to the new sender', () => {
        const p = new PairingState();
        p.pair(TOKEN, ':1.5', file(TOKEN));
        p.pair(TOKEN, ':1.9', file(TOKEN));
        assert.equal(p.isAuthorized(TOKEN, ':1.5'), false);
        assert.equal(p.isAuthorized(TOKEN, ':1.9'), true);
    });
    it('is revoked by release', () => {
        const p = new PairingState();
        p.pair(TOKEN, ':1.5', file(TOKEN));
        p.release(':1.5');
        assert.equal(p.isAuthorized(TOKEN, ':1.5'), false);
    });
});

describe('PairingState.release return value', () => {
    it('true only when the bound sender was released', () => {
        const p = new PairingState();
        p.pair(TOKEN, ':1.5', file(TOKEN));
        assert.equal(p.release(':1.6'), false);
        assert.equal(p.release(':1.5'), true);
        assert.equal(p.release(':1.5'), false);
    });
});

describe('pair file', () => {
    it('lives under the user data dir (XDG_DATA_HOME or ~/.local/share)', () => {
        assert.equal(pairFilePath('/home/u/.local/share'), '/home/u/.local/share/gnome-shell/worklens/pair');
        assert.equal(pairFilePath('/data/'), '/data/gnome-shell/worklens/pair');
        assert.equal(pairFilePath('/data//'), '/data/gnome-shell/worklens/pair');
    });
    it('trims trailing whitespace only', () => {
        assert.equal(normalizePairFile(`${TOKEN}\n`), TOKEN);
        assert.equal(normalizePairFile(`${TOKEN} \r\n\t`), TOKEN);
        assert.equal(normalizePairFile(TOKEN), TOKEN);
        assert.equal(normalizePairFile(` ${TOKEN}`), ` ${TOKEN}`);
    });
    it('null stays null', () => {
        assert.equal(normalizePairFile(null), null);
    });
});

describe('PairingState.signalDestination', () => {
    it('null while unbound: emit nothing', () => {
        assert.equal(new PairingState().signalDestination(), null);
    });
    it('a failed pair does not create a destination', () => {
        const p = new PairingState();
        p.pair('x'.repeat(64), ':1.5', file(TOKEN));
        assert.equal(p.signalDestination(), null);
    });
    it('the bound unique name once paired, following re-pairs', () => {
        const p = new PairingState();
        p.pair(TOKEN, ':1.5', file(TOKEN));
        assert.equal(p.signalDestination(), ':1.5');
        p.pair(TOKEN, ':1.9', file(TOKEN));
        assert.equal(p.signalDestination(), ':1.9');
    });
    it('null again after the bound caller is released', () => {
        const p = new PairingState();
        p.pair(TOKEN, ':1.5', file(TOKEN));
        p.release(':1.5');
        assert.equal(p.signalDestination(), null);
    });
});
