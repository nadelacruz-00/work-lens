import {describe, it, assert} from './harness.js';
import {isIsolatedBus} from './bus-guard.js';

// ListNames as seen on this machine's real user bus (/run/user/1000/bus), recorded, not queried.
const REAL_USER_BUS = [
    'org.freedesktop.DBus', ':1.4', 'org.gtk.vfs.Metadata', ':1.0', 'org.freedesktop.systemd1',
    ':1.12', 'org.gtk.vfs.Daemon',
];

describe('isIsolatedBus (allow-list)', () => {
    it('accepts a fresh private bus holding only the bus driver and our own connections', () => {
        assert.equal(isIsolatedBus(['org.freedesktop.DBus', ':1.0'], [':1.0']), true);
        assert.equal(isIsolatedBus(['org.freedesktop.DBus', ':1.0', ':1.1'], [':1.0', ':1.1']), true);
    });
    it('refuses the recorded real user bus', () => {
        assert.equal(isIsolatedBus(REAL_USER_BUS, [':1.12']), false);
    });
    it('refuses a bus with gnome-shell on it', () => {
        assert.equal(isIsolatedBus(['org.freedesktop.DBus', ':1.0', 'org.gnome.Shell'], [':1.0']), false);
    });
    it('refuses a bus with any foreign connection', () => {
        assert.equal(isIsolatedBus(['org.freedesktop.DBus', ':1.0', ':1.7'], [':1.0']), false);
    });
    it('refuses a bus where the WorkLens name is already owned', () => {
        assert.equal(isIsolatedBus(['org.freedesktop.DBus', ':1.0', 'org.gnome.Shell.Extensions.WorkLens'],
            [':1.0']), false);
    });
    it('refuses nonsense input', () => {
        assert.equal(isIsolatedBus([], []), false);
        assert.equal(isIsolatedBus([':1.0'], [':1.0']), false);
        assert.equal(isIsolatedBus(null, [':1.0']), false);
    });
});
