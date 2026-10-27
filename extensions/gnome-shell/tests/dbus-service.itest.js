// Integration test for lib/dbus-service.js on a private bus it creates itself:
// it spawns its own dbus-daemon (minimal config, no service directories,
// socket in a fresh temp dir) and never uses Gio.DBus.session or the
// environment's bus address. Every connection is opened explicitly to that
// daemon, and the allow-list in bus-guard.js is checked before anything is
// exported. (Gio.TestDBus is not used: its forked watcher is a copy of gjs
// that deadlocks in exit() and lingers holding the parent's stdout.)
//   GIO_USE_VFS=local gjs -m extensions/gnome-shell/tests/dbus-service.itest.js
// Not part of run.js (needs the dbus-daemon binary).
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import System from 'system';

import {WorkLensService} from '../lib/dbus-service.js';
import {INTERFACE_XML} from '../lib/dbus-interface.js';
import {PairingState} from '../lib/pairing.js';
import {BUS_NAME, OBJECT_PATH, INTERFACE_NAME, captureReply} from '../lib/policy.js';
import {isIsolatedBus} from './bus-guard.js';

Gio._promisify(Gio.DBusConnection.prototype, 'call');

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

function connect(address) {
    return Gio.DBusConnection.new_for_address_sync(address,
        Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION,
        null, null);
}

function listNames(conn) {
    return conn.call_sync('org.freedesktop.DBus', '/org/freedesktop/DBus', 'org.freedesktop.DBus',
        'ListNames', null, null, Gio.DBusCallFlags.NONE, -1, null).deepUnpack()[0];
}

function busCall(conn, method, params, replyType) {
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

const ERR = 'org.gnome.Shell.Extensions.WorkLens.Error.';
// Above 2^32, below 2^53: a window id survives the 't' round trip exactly.
const FOCUSED_ID = 2 ** 40 + 5;

async function main(address) {
    const serviceConn = connect(address);
    if (!isIsolatedBus(listNames(serviceConn), [serviceConn.get_unique_name()])) {
        print('refusing to run: the test bus is not isolated');
        return 2;
    }

    const pairing = new PairingState();
    const calls = [];
    const vanished = [];
    let mode = 'normal';
    const service = new WorkLensService(serviceConn, INTERFACE_XML, {
        pair: (sender, token) => {
            calls.push(['pair', sender, token]);
            if (mode === 'throw')
                throw new Error('boom');
            return pairing.pair(token, sender, () => 'good').ok;
        },
        info: () => {
            if (mode === 'throw')
                throw new Error('boom');
            return '{"version":"0.1.0","interface":2}';
        },
        captureFocused: async (sender, token, includeCursor, scale, quality) => {
            calls.push(['capture', sender, token, includeCursor, scale, quality]);
            await sleep(10);
            if (mode === 'throw')
                throw new Error('boom');
            if (!pairing.isAuthorized(token, sender))
                return {ok: false, error: 'AccessDenied', message: 'nope'};
            return {ok: true, value: new Uint8Array([0xff, 0xd8, 0xff, 0xd9])};
        },
        captureWindow: async (sender, token, windowId, includeCursor, scale, quality) => {
            calls.push(['captureWindow', sender, token, windowId, includeCursor, scale, quality]);
            await sleep(10);
            if (mode === 'throw')
                throw new Error('boom');
            if (!pairing.isAuthorized(token, sender))
                return {ok: false, error: 'AccessDenied', message: 'nope'};
            // The focused window is FOCUSED_ID; any other non-zero id is refused.
            if (windowId !== 0 && windowId !== FOCUSED_ID)
                return {ok: false, error: 'NoFocus', message: 'the requested window is not focused'};
            return captureReply(FOCUSED_ID, new Uint8Array([0xff, 0xd8, 0xff, 0xd9]));
        },
        pickWindow: async (_sender, token) => {
            if (mode === 'throw')
                throw new Error('boom');
            if (mode === 'badreply')
                return {ok: true, value: 42};
            return token === 'good' ? {ok: true, value: 'firefox'} : {ok: false, error: 'Timeout', message: 'no pick'};
        },
        setStatus: (sender, token, state, label) => {
            calls.push(['status', sender, token, state, label]);
            if (mode === 'throw')
                throw new Error('boom');
            return state === 'idle' ? {ok: true} : {ok: false, error: 'BadArgs', message: 'state'};
        },
        getSettings: (sender, token) => pairing.isAuthorized(token, sender)
            ? {ok: true, value: '{"hiddenApps":["firefox"],"idleThresholdMinutes":5}'}
            : {ok: false, error: 'AccessDenied', message: 'nope'},
        setSettings: (sender, token, json) => {
            calls.push(['setSettings', sender, token, json]);
            if (!pairing.isAuthorized(token, sender))
                return {ok: false, error: 'AccessDenied', message: 'nope'};
            return json === '{}' ? {ok: true, value: true} : {ok: false, error: 'BadArgs', message: 'bad'};
        },
        nameVanished: name => {
            vanished.push(name);
            pairing.release(name);
        },
    });
    service.start();
    const emit = (signal, arg) => service.emit(pairing.signalDestination(), signal, arg);

    // The app (paired) and an eavesdropper (never paired), each with its own unique name.
    const client = connect(address);
    const other = connect(address);
    const clientName = client.get_unique_name();

    for (let i = 0; i < 50; i++) {
        const [owned] = (await client.call('org.freedesktop.DBus', '/org/freedesktop/DBus', 'org.freedesktop.DBus',
            'NameHasOwner', new GLib.Variant('(s)', [BUS_NAME]), null, Gio.DBusCallFlags.NONE, -1, null)).deepUnpack();
        if (owned)
            break;
        await sleep(20);
    }

    const got = {client: [], other: []};
    for (const [key, conn] of [['client', client], ['other', other]]) {
        conn.signal_subscribe(null, INTERFACE_NAME, null, OBJECT_PATH, null, Gio.DBusSignalFlags.NONE,
            (_c, _s, _p, _i, name, params) => got[key].push([name, params?.deepUnpack() ?? []]));
    }

    // Unbound: nothing is sent to anyone.
    emit('FocusChanged', '{"before":"pair"}');
    await sleep(100);
    check('unbound: no signal reaches anyone', got.client.length === 0 && got.other.length === 0,
        JSON.stringify(got));

    const [ok] = (await busCall(client, 'Pair', new GLib.Variant('(s)', ['good']), '(b)')).deepUnpack();
    check('Pair returns the handler boolean', ok === true);
    check('Pair handler gets the caller unique name', calls[0]?.[1] === clientName, JSON.stringify(calls[0]));
    const [bad] = (await busCall(other, 'Pair', new GLib.Variant('(s)', ['bad']), '(b)')).deepUnpack();
    check('Pair false is returned as false, not an error', bad === false);
    check('a failed Pair keeps the binding', pairing.signalDestination() === clientName);

    const [info] = (await busCall(client, 'GetInfo', null, '(s)')).deepUnpack();
    check('GetInfo returns the JSON', info === '{"version":"0.1.0","interface":2}');

    const [settingsJson] = (await busCall(client, 'GetSettings', new GLib.Variant('(s)', ['good']), '(s)')).deepUnpack();
    check('GetSettings returns the JSON string', settingsJson === '{"hiddenApps":["firefox"],"idleThresholdMinutes":5}',
        settingsJson);
    const [setOk] = (await busCall(client, 'SetSettings', new GLib.Variant('(ss)', ['good', '{}']), '(b)')).deepUnpack();
    check('SetSettings returns the handler boolean', setOk === true);
    const setBad = await remoteError(busCall(client, 'SetSettings', new GLib.Variant('(ss)', ['good', 'x']), '(b)'));
    check('SetSettings maps a BadArgs result', setBad === `${ERR}BadArgs`, String(setBad));
    const getDenied = await remoteError(busCall(other, 'GetSettings', new GLib.Variant('(s)', ['good']), '(s)'));
    check('unpaired caller gets AccessDenied from GetSettings', getDenied === `${ERR}AccessDenied`, String(getDenied));

    const reply = await busCall(client, 'CaptureFocused', new GLib.Variant('(sbuu)', ['good', true, 60, 70]), '(ay)');
    const bytes = reply.get_child_value(0).get_data_as_bytes().toArray();
    check('CaptureFocused returns ay bytes', bytes.length === 4 && bytes[0] === 0xff && bytes[1] === 0xd8);
    const cap = calls.find(c => c[0] === 'capture');
    check('CaptureFocused unpacks sbuu', JSON.stringify(cap?.slice(1)) ===
        JSON.stringify([clientName, 'good', true, 60, 70]), JSON.stringify(cap));

    const capErr = await remoteError(busCall(other, 'CaptureFocused',
        new GLib.Variant('(sbuu)', ['good', false, 60, 70]), '(ay)'));
    check('unpaired caller with the right token gets AccessDenied', capErr === `${ERR}AccessDenied`, String(capErr));

    const winReply = await busCall(client, 'CaptureWindow',
        new GLib.Variant('(stbuu)', ['good', FOCUSED_ID, true, 60, 70]), '(tay)');
    const capturedId = winReply.get_child_value(0).unpack();
    const winBytes = winReply.get_child_value(1).get_data_as_bytes().toArray();
    check('CaptureWindow returns the captured window id', capturedId === FOCUSED_ID, String(capturedId));
    check('CaptureWindow returns ay bytes', winBytes.length === 4 && winBytes[0] === 0xff && winBytes[1] === 0xd8);
    const capWin = calls.find(c => c[0] === 'captureWindow');
    check('CaptureWindow unpacks stbuu', JSON.stringify(capWin?.slice(1)) ===
        JSON.stringify([clientName, 'good', FOCUSED_ID, true, 60, 70]), JSON.stringify(capWin));
    const [anyId] = (await busCall(client, 'CaptureWindow',
        new GLib.Variant('(stbuu)', ['good', 0, false, 60, 70]), '(tay)')).deepUnpack();
    check('CaptureWindow with window id 0 captures the focused window', anyId === FOCUSED_ID, String(anyId));
    const wrongErr = await remoteError(busCall(client, 'CaptureWindow',
        new GLib.Variant('(stbuu)', ['good', FOCUSED_ID + 1, false, 60, 70]), '(tay)'));
    check('CaptureWindow for another window is NoFocus', wrongErr === `${ERR}NoFocus`, String(wrongErr));
    const winDenied = await remoteError(busCall(other, 'CaptureWindow',
        new GLib.Variant('(stbuu)', ['good', FOCUSED_ID, false, 60, 70]), '(tay)'));
    check('CaptureWindow from an unpaired caller is AccessDenied', winDenied === `${ERR}AccessDenied`,
        String(winDenied));

    const [picked] = (await busCall(client, 'PickWindow', new GLib.Variant('(s)', ['good']), '(s)')).deepUnpack();
    check('PickWindow returns the class', picked === 'firefox');
    const pickErr = await remoteError(busCall(client, 'PickWindow', new GLib.Variant('(s)', ['bad']), '(s)'));
    check('PickWindow Timeout error name', pickErr === `${ERR}Timeout`, String(pickErr));

    await busCall(client, 'SetStatus', new GLib.Variant('(sss)', ['good', 'idle', 'Idle']), '()');
    check('SetStatus ok replies empty', calls.some(c => c[0] === 'status' && c[3] === 'idle'));
    const stErr = await remoteError(busCall(client, 'SetStatus', new GLib.Variant('(sss)', ['good', 'x', '']), '()'));
    check('SetStatus BadArgs error name', stErr === `${ERR}BadArgs`, String(stErr));

    // Thrown handlers and unpackable replies still answer, with an error.
    mode = 'throw';
    const thrown = {
        Pair: await remoteError(busCall(client, 'Pair', new GLib.Variant('(s)', ['good']), '(b)')),
        GetInfo: await remoteError(busCall(client, 'GetInfo', null, '(s)')),
        CaptureFocused: await remoteError(busCall(client, 'CaptureFocused',
            new GLib.Variant('(sbuu)', ['good', false, 60, 70]), '(ay)')),
        CaptureWindow: await remoteError(busCall(client, 'CaptureWindow',
            new GLib.Variant('(stbuu)', ['good', 0, false, 60, 70]), '(tay)')),
        PickWindow: await remoteError(busCall(client, 'PickWindow', new GLib.Variant('(s)', ['good']), '(s)')),
        SetStatus: await remoteError(busCall(client, 'SetStatus', new GLib.Variant('(sss)', ['good', 'idle', '']), '()')),
    };
    check('thrown handlers answer with the per-method error', JSON.stringify(thrown) === JSON.stringify({
        Pair: `${ERR}AccessDenied`, GetInfo: `${ERR}BadArgs`, CaptureFocused: `${ERR}Failed`,
        CaptureWindow: `${ERR}Failed`, PickWindow: `${ERR}Failed`, SetStatus: `${ERR}BadArgs`,
    }), JSON.stringify(thrown));
    mode = 'badreply';
    const packErr = await remoteError(busCall(client, 'PickWindow', new GLib.Variant('(s)', ['good']), '(s)'));
    check('an unpackable reply answers BadArgs', packErr === `${ERR}BadArgs`, String(packErr));
    mode = 'normal';

    // Bound: signals go to the paired connection only.
    got.client.length = 0;
    got.other.length = 0;
    emit('FocusChanged', '{"hidden":true}');
    emit('Locked');
    emit('MenuAction', 'quit');
    await sleep(150);
    check('paired connection receives FocusChanged with its string',
        got.client.some(([n, a]) => n === 'FocusChanged' && a[0] === '{"hidden":true}'), JSON.stringify(got.client));
    check('paired connection receives Locked without arguments',
        got.client.some(([n, a]) => n === 'Locked' && a.length === 0));
    check('paired connection receives MenuAction', got.client.some(([n, a]) => n === 'MenuAction' && a[0] === 'quit'));
    check('unpaired connection receives no FocusChanged (or anything else)', got.other.length === 0,
        JSON.stringify(got.other));

    client.close_sync(null);
    for (let i = 0; i < 50 && !vanished.includes(clientName); i++)
        await sleep(20);
    check('nameVanished fires for the caller unique name', vanished.includes(clientName), JSON.stringify(vanished));
    check('after the app leaves, no destination remains', pairing.signalDestination() === null);
    emit('FocusChanged', '{"after":"leave"}');
    await sleep(100);
    check('after the app leaves, nothing is sent', got.other.length === 0, JSON.stringify(got.other));

    service.stop();
    await sleep(100);
    const stillOwned = listNames(other).includes(BUS_NAME);
    check('stop releases the bus name', stillOwned === false);
    other.close_sync(null);
    serviceConn.close_sync(null);

    print(`${passed} passed, ${failed} failed`);
    return failed === 0 ? 0 : 1;
}

const CONFIG = `<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:dir=@DIR@</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*"/>
    <allow receive_sender="*"/>
    <allow own="*"/>
  </policy>
</busconfig>
`;

/** Starts a private dbus-daemon; returns {address, stop}. */
function startPrivateBus() {
    const dir = GLib.dir_make_tmp('worklens-itest-XXXXXX');
    const configPath = GLib.build_filenamev([dir, 'bus.conf']);
    GLib.file_set_contents(configPath, CONFIG.replace('@DIR@', dir));
    const proc = Gio.Subprocess.new(
        ['dbus-daemon', `--config-file=${configPath}`, '--nofork', '--nopidfile', '--print-address=1'],
        Gio.SubprocessFlags.STDOUT_PIPE);
    const out = new Gio.DataInputStream({base_stream: proc.get_stdout_pipe()});
    const [line] = out.read_line_utf8(null);
    if (!line || !line.includes(dir))
        throw new Error(`private dbus-daemon did not report an address in ${dir}: ${line}`);
    return {
        address: line.trim(),
        stop() {
            proc.force_exit();
            proc.wait(null);
            GLib.unlink(configPath);
            const d = Gio.File.new_for_path(dir);
            const children = d.enumerate_children('standard::name', Gio.FileQueryInfoFlags.NONE, null);
            for (let info; (info = children.next_file(null));)
                d.get_child(info.get_name()).delete(null);
            d.delete(null);
        },
    };
}

const bus = startPrivateBus();
const loop = new GLib.MainLoop(null, false);
let code = 1;
main(bus.address).then(c => {
    code = c;
}).catch(e => {
    print(`FAIL uncaught: ${e}\n${e.stack}`);
}).finally(() => loop.quit());
loop.run();
bus.stop();
System.exit(code);
