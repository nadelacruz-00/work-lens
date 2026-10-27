import {describe, it, assert} from './harness.js';
import {
    captureDecision, validateCaptureArgs, TRAY_STATES, MENU_ACTIONS, OWN_APP_ID, isHidden,
    BUS_NAME, OBJECT_PATH, INTERFACE_NAME, INTERFACE_VERSION, dbusErrorName, capturePlan, statusDecision,
    pickCandidate, PICK_TIMEOUT_SECONDS, scaledSize, cursorOffset, trayModel, DEFAULT_STATUS,
    pickDecision, addHiddenApp, failureError, hiddenReason, CAPTURE_FAILED, captureReply, settingsPatch, settingsDecision,
} from '../lib/policy.js';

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
    it('a focused window without a class fails closed', () => {
        assert.equal(captureDecision({...base, wmClass: null}), 'NoCapture');
        assert.equal(captureDecision({...base, wmClass: undefined}), 'NoCapture');
        assert.equal(captureDecision({...base, wmClass: ''}), 'NoCapture');
    });
});

describe('isHidden', () => {
    it('missing class is hidden', () => {
        assert.equal(isHidden(null, []), true);
        assert.equal(isHidden(undefined, []), true);
        assert.equal(isHidden('', []), true);
    });
    it('normal class is visible unless listed', () => {
        assert.equal(isHidden('firefox', []), false);
        assert.equal(isHidden('firefox', null), false);
        assert.equal(isHidden('firefox', ['firefox']), true);
    });
});

describe('hiddenReason', () => {
    it('no_class for a missing or empty class', () => {
        for (const c of [null, undefined, ''])
            assert.equal(hiddenReason(c, []), 'no_class');
    });
    it('self for the own app, even when it is also listed', () => {
        assert.equal(hiddenReason('com.nadelacruz.worklens', []), 'self');
        assert.equal(hiddenReason('com.nadelacruz.worklens', ['com.nadelacruz.worklens']), 'self');
    });
    it('app for a class in hidden-apps', () => {
        assert.equal(hiddenReason('firefox', ['firefox']), 'app');
    });
    it('null for a visible window', () => {
        assert.equal(hiddenReason('firefox', []), null);
        assert.equal(hiddenReason('firefox', null), null);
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

describe('D-Bus names', () => {
    it('match the global constraints', () => {
        assert.equal(BUS_NAME, 'org.gnome.Shell.Extensions.WorkLens');
        assert.equal(OBJECT_PATH, '/org/gnome/Shell/Extensions/WorkLens');
        assert.equal(INTERFACE_NAME, 'org.gnome.Shell.Extensions.WorkLens');
        assert.equal(INTERFACE_VERSION, 2);
    });
    it('maps error names onto the interface error namespace', () => {
        for (const n of ['NoFocus', 'NoCapture', 'AccessDenied', 'BadArgs', 'Timeout', 'Failed'])
            assert.equal(dbusErrorName(n), `org.gnome.Shell.Extensions.WorkLens.Error.${n}`);
    });
});

describe('capturePlan', () => {
    const ok = {authorized: true, scale: 60, quality: 70, focusWindow: win, wmClass: 'firefox', hiddenApps: [], locked: false};
    it('ok when everything checks out', () => {
        assert.deepEqual(capturePlan(ok), {ok: true});
    });
    it('AccessDenied comes before every other check', () => {
        const r = capturePlan({...ok, authorized: false, scale: 1, focusWindow: null, locked: true});
        assert.equal(r.ok, false);
        assert.equal(r.error, 'AccessDenied');
    });
    it('BadArgs comes before focus and hidden checks', () => {
        const r = capturePlan({...ok, quality: 99, focusWindow: null});
        assert.equal(r.error, 'BadArgs');
        assert.ok(r.message.includes('jpeg_quality'));
    });
    it('passes captureDecision errors through', () => {
        assert.equal(capturePlan({...ok, focusWindow: null}).error, 'NoFocus');
        assert.equal(capturePlan({...ok, locked: true}).error, 'NoCapture');
        assert.equal(capturePlan({...ok, wmClass: ''}).error, 'NoCapture');
        assert.equal(capturePlan({...ok, hiddenApps: ['firefox']}).error, 'NoCapture');
    });
});

describe('capturePlan with a target window (CaptureWindow)', () => {
    const ok = {authorized: true, scale: 60, quality: 70, focusWindow: win, focusWindowId: 42,
        wmClass: 'firefox', hiddenApps: [], locked: false};
    it('window id 0 means no expectation', () => {
        assert.deepEqual(capturePlan({...ok, windowId: 0}), {ok: true});
        assert.deepEqual(capturePlan({...ok, windowId: 0, focusWindowId: 7}), {ok: true});
    });
    it('the focused window is the requested one', () => {
        assert.deepEqual(capturePlan({...ok, windowId: 42}), {ok: true});
    });
    it('NoFocus when another window has the focus', () => {
        const r = capturePlan({...ok, windowId: 41});
        assert.equal(r.ok, false);
        assert.equal(r.error, 'NoFocus');
    });
    it('NoFocus when the focused window has no id', () => {
        assert.equal(capturePlan({...ok, windowId: 42, focusWindowId: null}).error, 'NoFocus');
    });
    it('NoFocus without a focus window, whatever the id', () => {
        assert.equal(capturePlan({...ok, windowId: 42, focusWindow: null}).error, 'NoFocus');
    });
    it('a mismatch is refused even for a hidden window, still as NoFocus', () => {
        assert.equal(capturePlan({...ok, windowId: 41, hiddenApps: ['firefox']}).error, 'NoFocus');
        assert.equal(capturePlan({...ok, windowId: 42, hiddenApps: ['firefox']}).error, 'NoCapture');
    });
    it('caller, arguments and lock are checked before the window', () => {
        assert.equal(capturePlan({...ok, windowId: 41, authorized: false}).error, 'AccessDenied');
        assert.equal(capturePlan({...ok, windowId: 41, quality: 99}).error, 'BadArgs');
        assert.equal(capturePlan({...ok, windowId: 41, locked: true}).error, 'NoCapture');
    });
    it('BadArgs for a window id that is not a non-negative integer', () => {
        for (const windowId of [-1, 1.5, NaN, '42'])
            assert.equal(capturePlan({...ok, windowId}).error, 'BadArgs', String(windowId));
    });
});

describe('captureReply', () => {
    it('carries the captured window id before the bytes', () => {
        const jpeg = new Uint8Array([0xff, 0xd8]);
        assert.deepEqual(captureReply(42, jpeg), {ok: true, values: [42, jpeg]});
    });
});

describe('statusDecision', () => {
    it('AccessDenied for an unauthorised caller, even with a valid state', () => {
        assert.equal(statusDecision({authorized: false, state: 'idle'}).error, 'AccessDenied');
    });
    it('BadArgs for an unknown state', () => {
        assert.equal(statusDecision({authorized: true, state: 'sleeping'}).error, 'BadArgs');
    });
    it('ok for every tray state', () => {
        for (const state of TRAY_STATES)
            assert.deepEqual(statusDecision({authorized: true, state}), {ok: true});
    });
});

describe('pickCandidate', () => {
    it('returns the class of an ordinary window', () => {
        assert.equal(pickCandidate('firefox'), 'firefox');
    });
    it('ignores windows without a class and WorkLens itself', () => {
        assert.equal(pickCandidate(null), null);
        assert.equal(pickCandidate(undefined), null);
        assert.equal(pickCandidate(''), null);
        assert.equal(pickCandidate(OWN_APP_ID), null);
    });
    it('times out after 30 s', () => {
        assert.equal(PICK_TIMEOUT_SECONDS, 30);
    });
});

describe('scaledSize', () => {
    it('scales by percent, rounding', () => {
        assert.deepEqual(scaledSize(1920, 1080, 60), {width: 1152, height: 648});
        assert.deepEqual(scaledSize(1001, 333, 50), {width: 501, height: 167});
    });
    it('100 percent is the identity', () => {
        assert.deepEqual(scaledSize(800, 600, 100), {width: 800, height: 600});
    });
    it('never returns a zero dimension', () => {
        assert.deepEqual(scaledSize(3, 1, 10), {width: 1, height: 1});
    });
});

describe('cursorOffset', () => {
    const r = {rectX: 100, rectY: 50, rectWidth: 400, rectHeight: 300, hotX: 2, hotY: 3, bufferScale: 1};
    it('null when the pointer is outside the window', () => {
        assert.equal(cursorOffset({...r, pointerX: 99, pointerY: 60}), null);
        assert.equal(cursorOffset({...r, pointerX: 500, pointerY: 60}), null);
        assert.equal(cursorOffset({...r, pointerX: 150, pointerY: 350}), null);
    });
    it('window-relative texture pixels minus the hotspot', () => {
        assert.deepEqual(cursorOffset({...r, pointerX: 150, pointerY: 60}), {x: 48, y: 7});
    });
    it('applies the buffer scale to the window-relative position', () => {
        assert.deepEqual(cursorOffset({...r, bufferScale: 2, pointerX: 150, pointerY: 60}), {x: 98, y: 17});
    });
});

describe('trayModel', () => {
    it('one symbolic icon per state', () => {
        for (const state of TRAY_STATES)
            assert.equal(trayModel(state, 'x').iconName, `worklens-${state}-symbolic`);
    });
    it('Pause unless paused', () => {
        assert.equal(trayModel('recording', '').pauseLabel, 'Pause');
        assert.equal(trayModel('idle', '').pauseLabel, 'Pause');
        assert.equal(trayModel('paused', '').pauseLabel, 'Resume');
    });
    it('uses the label when given, a per-state default otherwise', () => {
        assert.equal(trayModel('recording', 'Recording - 2h 10m').label, 'Recording - 2h 10m');
        assert.equal(trayModel('paused', '').label, 'Paused');
        assert.equal(trayModel('degraded', null).label, 'Degraded');
    });
    it('an unknown state renders as degraded', () => {
        assert.equal(trayModel('bogus', '').iconName, 'worklens-degraded-symbolic');
    });
    it('default status before the app connects', () => {
        assert.deepEqual(DEFAULT_STATUS, {state: 'idle', label: 'WorkLens is not running'});
    });
});

describe('pickDecision', () => {
    it('AccessDenied first', () => {
        assert.equal(pickDecision({authorized: false, locked: true}).error, 'AccessDenied');
    });
    it('NoCapture while locked', () => {
        assert.equal(pickDecision({authorized: true, locked: true}).error, 'NoCapture');
    });
    it('ok otherwise', () => {
        assert.deepEqual(pickDecision({authorized: true, locked: false}), {ok: true});
    });
});

describe('addHiddenApp', () => {
    it('appends a new class', () => {
        assert.deepEqual(addHiddenApp(['a'], 'firefox'), {list: ['a', 'firefox'], changed: true});
        assert.deepEqual(addHiddenApp([], 'firefox'), {list: ['firefox'], changed: true});
    });
    it('no duplicates', () => {
        assert.deepEqual(addHiddenApp(['firefox', 'b'], 'firefox'), {list: ['firefox', 'b'], changed: false});
    });
    it('never removes or reorders', () => {
        const r = addHiddenApp(['z', 'y', 'x'], 'w');
        assert.deepEqual(r.list, ['z', 'y', 'x', 'w']);
    });
    it('ignores what pickCandidate would ignore', () => {
        assert.deepEqual(addHiddenApp(['a'], ''), {list: ['a'], changed: false});
        assert.deepEqual(addHiddenApp(['a'], null), {list: ['a'], changed: false});
        assert.deepEqual(addHiddenApp(['a'], OWN_APP_ID), {list: ['a'], changed: false});
    });
    it('does not mutate its input', () => {
        const input = ['a'];
        addHiddenApp(input, 'b');
        assert.deepEqual(input, ['a']);
    });
    it('treats a null list as empty', () => {
        assert.deepEqual(addHiddenApp(null, 'b'), {list: ['b'], changed: true});
    });
});

describe('CAPTURE_FAILED', () => {
    it('is a Failed result, distinct from the NoCapture policy refusal', () => {
        assert.deepEqual(CAPTURE_FAILED, {ok: false, error: 'Failed', message: 'capture failed'});
    });
});

describe('failureError', () => {
    it('handler exceptions fail closed per method', () => {
        // A capture or pick that broke is Failed, never a policy refusal.
        assert.equal(failureError('CaptureFocused', 'handler'), 'Failed');
        assert.equal(failureError('CaptureWindow', 'handler'), 'Failed');
        assert.equal(failureError('PickWindow', 'handler'), 'Failed');
        assert.equal(failureError('Pair', 'handler'), 'AccessDenied');
        assert.equal(failureError('SetStatus', 'handler'), 'BadArgs');
        assert.equal(failureError('GetInfo', 'handler'), 'BadArgs');
        assert.equal(failureError('GetSettings', 'handler'), 'Failed');
        assert.equal(failureError('SetSettings', 'handler'), 'Failed');
    });
    it('reply packing failures are BadArgs for every method', () => {
        for (const m of ['Pair', 'GetInfo', 'CaptureFocused', 'CaptureWindow', 'PickWindow', 'SetStatus', 'GetSettings', 'SetSettings'])
            assert.equal(failureError(m, 'reply'), 'BadArgs');
    });
    it('unknown methods fail closed', () => {
        assert.equal(failureError('Bogus', 'handler'), 'AccessDenied');
    });
});

describe('settingsPatch', () => {
    const cur = {hiddenApps: ['a'], idleThresholdMinutes: 5};
    const patch = (obj, current = cur) => settingsPatch(current, typeof obj === 'string' ? obj : JSON.stringify(obj));

    it('accepts a hiddenApps-only partial', () => {
        assert.deepEqual(patch({hiddenApps: ['firefox', 'code']}), {ok: true, hiddenApps: ['firefox', 'code']});
    });
    it('accepts a threshold-only partial', () => {
        assert.deepEqual(patch({idleThresholdMinutes: 10}), {ok: true, idleThresholdMinutes: 10});
    });
    it('accepts both, and an empty patch changes nothing', () => {
        assert.deepEqual(patch({hiddenApps: [], idleThresholdMinutes: 1}), {ok: true, hiddenApps: [], idleThresholdMinutes: 1});
        assert.deepEqual(patch({}), {ok: true});
    });
    it('rejects a non-array hiddenApps', () => {
        assert.equal(patch({hiddenApps: 'firefox'}).error, 'BadArgs');
        assert.equal(patch({hiddenApps: null}).error, 'BadArgs');
        assert.equal(patch({hiddenApps: {0: 'a'}}).error, 'BadArgs');
    });
    it('rejects a non-string entry', () => {
        assert.equal(patch({hiddenApps: ['a', 3]}).error, 'BadArgs');
        assert.equal(patch({hiddenApps: [null]}).error, 'BadArgs');
    });
    it('never stores the own app and drops entries pickCandidate rejects', () => {
        assert.deepEqual(patch({hiddenApps: ['a', OWN_APP_ID, '', 'b']}), {ok: true, hiddenApps: ['a', 'b']});
    });
    it('deduplicates keeping first-seen order', () => {
        assert.deepEqual(patch({hiddenApps: ['b', 'a', 'b', 'a']}), {ok: true, hiddenApps: ['b', 'a']});
    });
    it('bounds the threshold to 1..30', () => {
        assert.equal(patch({idleThresholdMinutes: 0}).error, 'BadArgs');
        assert.equal(patch({idleThresholdMinutes: 1}).ok, true);
        assert.equal(patch({idleThresholdMinutes: 30}).ok, true);
        assert.equal(patch({idleThresholdMinutes: 31}).error, 'BadArgs');
        assert.equal(patch({idleThresholdMinutes: -5}).error, 'BadArgs');
    });
    it('rejects a non-integer threshold', () => {
        assert.equal(patch({idleThresholdMinutes: 2.5}).error, 'BadArgs');
        assert.equal(patch({idleThresholdMinutes: '5'}).error, 'BadArgs');
        assert.equal(patch({idleThresholdMinutes: null}).error, 'BadArgs');
    });
    it('rejects invalid JSON and non-objects', () => {
        assert.equal(patch('not json').error, 'BadArgs');
        assert.equal(patch('[1]').error, 'BadArgs');
        assert.equal(patch('null').error, 'BadArgs');
    });
    it('is all or nothing: a bad field rejects the valid one too', () => {
        assert.equal(patch({hiddenApps: ['a'], idleThresholdMinutes: 99}).ok, false);
    });
    it('does not mutate current', () => {
        const c = {hiddenApps: ['a'], idleThresholdMinutes: 5};
        patch({hiddenApps: ['b']}, c);
        assert.deepEqual(c, {hiddenApps: ['a'], idleThresholdMinutes: 5});
    });
});

describe('settingsDecision', () => {
    it('AccessDenied first, then ok', () => {
        assert.equal(settingsDecision({authorized: false}).error, 'AccessDenied');
        assert.deepEqual(settingsDecision({authorized: true}), {ok: true});
    });
});
