// Integration test for lib/dbus-service.js on a PRIVATE bus only:
//   WORKLENS_PRIVATE_BUS=1 dbus-run-session -- gjs -m extensions/gnome-shell/tests/dbus-service.itest.js
// Refuses to run when gnome-shell owns org.gnome.Shell on the bus (i.e. the
// user's real session bus). Not part of run.js.
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import System from 'system';

import {WorkLensService} from '../lib/dbus-service.js';
import {BUS_NAME, OBJECT_PATH, INTERFACE_NAME} from '../lib/policy.js';

Gio._promisify(Gio.DBusConnection.prototype, 'call');

const here = GLib.path_get_dirname(GLib.filename_from_uri(import.meta.url)[0]);
const xml = new TextDecoder().decode(
    GLib.file_get_contents(GLib.build_filenamev([here, '..', 'dbus.xml']))[1]);

let passed = 0, failed = 0;
function check(name, cond, detail = '') {
    if (cond) {
        passed++;
        print(`ok   ${name}`);
    } else {
        failed++;
        print(`FAIL ${name} ${detail}`);
    }
}

function sleep(ms) {
    return new Promise(r => GLib.timeout_add(GLib.PRIORITY_DEFAULT, ms, () => {
        r();
        return GLib.SOURCE_REMOVE;
    }));
}

async function busCall(conn, method, params, replyType) {
    return conn.call(BUS_NAME, OBJECT_PATH, INTERFACE_NAME, method, params,
        replyType ? new GLib.VariantType(replyType) : null, Gio.DBusCallFlags.NONE, 5000, null);
}

async function remoteError(promise) {
    try {
        await promise;
        return null;
    } catch (e) {
        return Gio.DBusError.get_remote_error(e);
    }
}

/** Refuses anything that looks like the user's real session/user bus. */
function onPrivateBus() {
    if (GLib.getenv('WORKLENS_PRIVATE_BUS') !== '1')
        return false;
    const address = GLib.getenv('DBUS_SESSION_BUS_ADDRESS') ?? '';
    const runtimeDir = GLib.getenv('XDG_RUNTIME_DIR');
    if (address === '' || address.includes('/run/user/') ||
        (runtimeDir && address.includes(`${runtimeDir}/bus`)))
        return false;
    // Checked before anything is exported or owned on the bus.
    const [names] = Gio.DBus.session.call_sync('org.freedesktop.DBus', '/org/freedesktop/DBus',
        'org.freedesktop.DBus', 'ListNames', null, null, Gio.DBusCallFlags.NONE, -1, null).deepUnpack();
    return !names.some(n => n === 'org.gnome.Shell' || n === 'org.freedesktop.systemd1' || n === BUS_NAME);
}

async function main() {
    const bus = Gio.DBus.session;
    if (!onPrivateBus()) {
        print('refusing to run: not on a private bus (use WORKLENS_PRIVATE_BUS=1 dbus-run-session -- ...)');
        return 2;
    }

    const calls = [];
    const vanished = [];
    const service = new WorkLensService(xml, {
        pair: (sender, token) => {
            calls.push(['pair', sender, token]);
            return token === 'good';
        },
        info: () => '{"version":"0.1.0","interface":1}',
        captureFocused: async (sender, token, includeCursor, scale, quality) => {
            calls.push(['capture', sender, token, includeCursor, scale, quality]);
            await sleep(10);
            if (token !== 'good')
                return {ok: false, error: 'AccessDenied', message: 'nope'};
            return {ok: true, value: new Uint8Array([0xff, 0xd8, 0xff, 0xd9])};
        },
        pickWindow: async (_sender, token) => token === 'good'
            ? {ok: true, value: 'firefox'}
            : {ok: false, error: 'Timeout', message: 'no pick'},
        setStatus: (sender, token, state, label) => {
            calls.push(['status', sender, token, state, label]);
            return state === 'idle' ? {ok: true} : {ok: false, error: 'BadArgs', message: 'state'};
        },
        nameVanished: name => vanished.push(name),
    });
    service.start();

    // A second connection, so the caller has its own unique name.
    const address = Gio.dbus_address_get_for_bus_sync(Gio.BusType.SESSION, null);
    const client = Gio.DBusConnection.new_for_address_sync(address,
        Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION,
        null, null);
    const clientName = client.get_unique_name();

    for (let i = 0; i < 50; i++) {
        const [owned] = (await client.call('org.freedesktop.DBus', '/org/freedesktop/DBus', 'org.freedesktop.DBus',
            'NameHasOwner', new GLib.Variant('(s)', [BUS_NAME]), null, Gio.DBusCallFlags.NONE, -1, null)).deepUnpack();
        if (owned)
            break;
        await sleep(20);
    }

    const signals = [];
    client.signal_subscribe(null, INTERFACE_NAME, null, OBJECT_PATH, null, Gio.DBusSignalFlags.NONE,
        (_c, _s, _p, _i, name, params) => signals.push([name, params?.deepUnpack() ?? []]));

    const [ok] = (await busCall(client, 'Pair', new GLib.Variant('(s)', ['good']), '(b)')).deepUnpack();
    check('Pair returns the handler boolean', ok === true);
    check('Pair handler gets the caller unique name', calls[0]?.[1] === clientName,
        JSON.stringify(calls[0]));
    const [bad] = (await busCall(client, 'Pair', new GLib.Variant('(s)', ['bad']), '(b)')).deepUnpack();
    check('Pair false is returned as false, not an error', bad === false);

    const [info] = (await busCall(client, 'GetInfo', null, '(s)')).deepUnpack();
    check('GetInfo returns the JSON', info === '{"version":"0.1.0","interface":1}');

    const reply = await busCall(client, 'CaptureFocused',
        new GLib.Variant('(sbuu)', ['good', true, 60, 70]), '(ay)');
    const bytes = reply.get_child_value(0).get_data_as_bytes().toArray();
    check('CaptureFocused returns ay bytes', bytes.length === 4 && bytes[0] === 0xff && bytes[1] === 0xd8);
    const cap = calls.find(c => c[0] === 'capture');
    check('CaptureFocused unpacks sbuu', JSON.stringify(cap?.slice(1)) ===
        JSON.stringify([clientName, 'good', true, 60, 70]), JSON.stringify(cap));

    const capErr = await remoteError(busCall(client, 'CaptureFocused',
        new GLib.Variant('(sbuu)', ['bad', false, 60, 70]), '(ay)'));
    check('CaptureFocused maps errors to ...Error.<Name>',
        capErr === 'org.gnome.Shell.Extensions.WorkLens.Error.AccessDenied', String(capErr));

    const [picked] = (await busCall(client, 'PickWindow', new GLib.Variant('(s)', ['good']), '(s)')).deepUnpack();
    check('PickWindow returns the class', picked === 'firefox');
    const pickErr = await remoteError(busCall(client, 'PickWindow', new GLib.Variant('(s)', ['bad']), '(s)'));
    check('PickWindow Timeout error name', pickErr === 'org.gnome.Shell.Extensions.WorkLens.Error.Timeout',
        String(pickErr));

    await busCall(client, 'SetStatus', new GLib.Variant('(sss)', ['good', 'idle', 'Idle']), '()');
    check('SetStatus ok replies empty', calls.some(c => c[0] === 'status' && c[3] === 'idle'));
    const stErr = await remoteError(busCall(client, 'SetStatus', new GLib.Variant('(sss)', ['good', 'x', '']), '()'));
    check('SetStatus BadArgs error name', stErr === 'org.gnome.Shell.Extensions.WorkLens.Error.BadArgs',
        String(stErr));

    service.emit('FocusChanged', '{"hidden":true}');
    service.emit('Locked');
    service.emit('MenuAction', 'quit');
    await sleep(100);
    check('FocusChanged carries its string', signals.some(([n, a]) => n === 'FocusChanged' && a[0] === '{"hidden":true}'),
        JSON.stringify(signals));
    check('Locked has no arguments', signals.some(([n, a]) => n === 'Locked' && a.length === 0));
    check('MenuAction carries the action', signals.some(([n, a]) => n === 'MenuAction' && a[0] === 'quit'));

    client.close_sync(null);
    for (let i = 0; i < 50 && !vanished.includes(clientName); i++)
        await sleep(20);
    check('nameVanished fires for the caller unique name', vanished.includes(clientName), JSON.stringify(vanished));

    service.stop();
    await sleep(100);
    const [stillOwned] = bus.call_sync('org.freedesktop.DBus', '/org/freedesktop/DBus', 'org.freedesktop.DBus',
        'NameHasOwner', new GLib.Variant('(s)', [BUS_NAME]), null, Gio.DBusCallFlags.NONE, -1, null).deepUnpack();
    check('stop releases the bus name', stillOwned === false);

    print(`${passed} passed, ${failed} failed`);
    return failed === 0 ? 0 : 1;
}

const loop = new GLib.MainLoop(null, false);
let code = 1;
main().then(c => {
    code = c;
}).catch(e => {
    print(`FAIL uncaught: ${e}\n${e.stack}`);
}).finally(() => loop.quit());
loop.run();
System.exit(code);
