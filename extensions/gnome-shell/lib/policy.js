// Pure capture policy. No gnome-shell imports.

export const OWN_APP_ID = 'com.nadelacruz.worklens';
export const TRAY_STATES = ['idle', 'recording', 'paused', 'degraded'];
export const MENU_ACTIONS = ['pause_resume', 'stop_summarize', 'open', 'quit'];

export const BUS_NAME = 'org.gnome.Shell.Extensions.WorkLens';
export const OBJECT_PATH = '/org/gnome/Shell/Extensions/WorkLens';
export const INTERFACE_NAME = 'org.gnome.Shell.Extensions.WorkLens';
export const INTERFACE_VERSION = 2;

export const SCALE_MIN = 10;
export const SCALE_MAX = 100;
export const QUALITY_MIN = 30;
export const QUALITY_MAX = 95;

export const PICK_TIMEOUT_SECONDS = 30;

export const IDLE_MINUTES_MIN = 1;
export const IDLE_MINUTES_MAX = 30;

/** Panel state before the app has called SetStatus (or after it left the bus). */
export const DEFAULT_STATUS = Object.freeze({state: 'idle', label: 'WorkLens is not running'});

const STATE_LABELS = {idle: 'Idle', recording: 'Recording', paused: 'Paused', degraded: 'Degraded'};

/** @returns {string} the D-Bus error name for an error such as 'NoFocus'. */
export function dbusErrorName(name) {
    return `${INTERFACE_NAME}.Error.${name}`;
}

/**
 * Why a window must never be captured or reported, or null when it may be.
 * Fails closed: a window without a class is hidden ('no_class'), and the own
 * app is always hidden ('self', even when also listed); otherwise a class in
 * hidden-apps is hidden ('app'). The reason names no window, so it can go in
 * FocusChanged.
 *
 * @returns {'no_class'|'self'|'app'|null}
 */
export function hiddenReason(wmClass, hiddenApps) {
    if (typeof wmClass !== 'string' || wmClass === '')
        return 'no_class';
    if (wmClass === OWN_APP_ID)
        return 'self';
    if ((hiddenApps ?? []).includes(wmClass))
        return 'app';
    return null;
}

/** True when the app must never be captured or reported (see hiddenReason). */
export function isHidden(wmClass, hiddenApps) {
    return hiddenReason(wmClass, hiddenApps) !== null;
}

/**
 * @returns {'ok'|'NoFocus'|'NoCapture'}
 */
export function captureDecision({focusWindow, wmClass, hiddenApps, locked}) {
    if (locked)
        return 'NoCapture';
    if (!focusWindow)
        return 'NoFocus';
    if (isHidden(wmClass, hiddenApps))
        return 'NoCapture';
    return 'ok';
}

/** @returns {string|null} an error string, or null when the arguments are valid. */
export function validateCaptureArgs(scale, quality) {
    if (!Number.isInteger(scale) || scale < SCALE_MIN || scale > SCALE_MAX)
        return `scale_percent must be ${SCALE_MIN}..=${SCALE_MAX}`;
    if (!Number.isInteger(quality) || quality < QUALITY_MIN || quality > QUALITY_MAX)
        return `jpeg_quality must be ${QUALITY_MIN}..=${QUALITY_MAX}`;
    return null;
}

/**
 * Full CaptureFocused / CaptureWindow gate, in order: caller, arguments,
 * lock, focus, the requested window, hidden. `windowId` is the window the
 * app's gate approved (CaptureWindow; 0 or absent = no expectation, as for
 * CaptureFocused): when it is not the focused window (`focusWindowId`) the
 * capture is refused as NoFocus, so a frame of a window the app never
 * approved is never taken.
 *
 * @returns {{ok: true}|{ok: false, error: string, message: string}}
 */
export function capturePlan({
    authorized, scale, quality, focusWindow, wmClass, hiddenApps, locked, windowId = 0, focusWindowId = null,
}) {
    if (!authorized)
        return {ok: false, error: 'AccessDenied', message: 'caller is not paired'};
    const bad = validateCaptureArgs(scale, quality);
    if (bad !== null)
        return {ok: false, error: 'BadArgs', message: bad};
    if (!Number.isInteger(windowId) || windowId < 0)
        return {ok: false, error: 'BadArgs', message: 'window_id must be a non-negative integer'};
    const refused = {ok: false, error: 'NoCapture', message: 'focused window may not be captured'};
    if (locked)
        return refused;
    const decision = captureDecision({focusWindow, wmClass, hiddenApps, locked});
    if (decision === 'NoFocus')
        return {ok: false, error: 'NoFocus', message: 'no focused window'};
    if (windowId !== 0 && focusWindowId !== windowId)
        return {ok: false, error: 'NoFocus', message: 'the requested window is not focused'};
    if (decision === 'NoCapture')
        return refused;
    return {ok: true};
}

/** CaptureWindow's reply: the captured window's id, then the JPEG bytes. */
export function captureReply(windowId, jpeg) {
    return {ok: true, values: [windowId, jpeg]};
}

/** SetStatus gate. @returns {{ok: true}|{ok: false, error: string, message: string}} */
export function statusDecision({authorized, state}) {
    if (!authorized)
        return {ok: false, error: 'AccessDenied', message: 'caller is not paired'};
    if (!TRAY_STATES.includes(state))
        return {ok: false, error: 'BadArgs', message: `state must be one of ${TRAY_STATES.join(', ')}`};
    return {ok: true};
}

/**
 * PickWindow: whether a newly focused window ends the pick.
 *
 * @returns {string|null} the class to return, or null to keep waiting.
 */
export function pickCandidate(wmClass) {
    if (typeof wmClass !== 'string' || wmClass === '' || wmClass === OWN_APP_ID)
        return null;
    return wmClass;
}

/** Output size for a capture scaled to `scalePercent` of the source pixels. */
export function scaledSize(width, height, scalePercent) {
    return {
        width: Math.max(1, Math.round(width * scalePercent / 100)),
        height: Math.max(1, Math.round(height * scalePercent / 100)),
    };
}

/**
 * Cursor position in window-texture pixels, or null when the pointer is not
 * over the window. Pointer and rect are in logical (stage) pixels; the hotspot
 * is in sprite pixels.
 */
export function cursorOffset({pointerX, pointerY, hotX, hotY, rectX, rectY, rectWidth, rectHeight, bufferScale}) {
    const dx = pointerX - rectX;
    const dy = pointerY - rectY;
    if (dx < 0 || dy < 0 || dx >= rectWidth || dy >= rectHeight)
        return null;
    return {
        x: Math.round(dx * bufferScale - hotX),
        y: Math.round(dy * bufferScale - hotY),
    };
}

/** What the panel button shows for a SetStatus state and label. */
export function trayModel(state, label) {
    const s = TRAY_STATES.includes(state) ? state : 'degraded';
    return {
        iconName: `worklens-${s}-symbolic`,
        label: label ? label : STATE_LABELS[s],
        pauseLabel: s === 'paused' ? 'Resume' : 'Pause',
    };
}

/** PickWindow gate: caller first, then no picking on the lock screen. */
export function pickDecision({authorized, locked}) {
    if (!authorized)
        return {ok: false, error: 'AccessDenied', message: 'caller is not paired'};
    if (locked)
        return {ok: false, error: 'NoCapture', message: 'session is locked'};
    return {ok: true};
}

/**
 * hidden-apps after a pick: append once, never remove or reorder, and skip
 * anything pickCandidate would not return.
 *
 * @returns {{list: string[], changed: boolean}} a new list; the input is not mutated
 */
export function addHiddenApp(hiddenApps, wmClass) {
    const list = [...(hiddenApps ?? [])];
    if (pickCandidate(wmClass) === null || list.includes(wmClass))
        return {list, changed: false};
    list.push(wmClass);
    return {list, changed: true};
}

/** GetSettings / SetSettings gate: only the paired caller may read or change settings. */
export function settingsDecision({authorized}) {
    if (!authorized)
        return {ok: false, error: 'AccessDenied', message: 'caller is not paired'};
    return {ok: true};
}

/**
 * Validates a SetSettings patch (`{"hiddenApps"?: string[],
 * "idleThresholdMinutes"?: integer 1..30}`). All or nothing: any bad field
 * rejects the whole patch. hiddenApps is deduplicated in first-seen order,
 * entries pickCandidate rejects (empty, the own app) are dropped, so the own
 * app is never stored. Fields absent from the patch are absent from the result.
 * `current` is the stored state; it is not changed.
 *
 * @returns {{ok: true, hiddenApps?: string[], idleThresholdMinutes?: number}|{ok: false, error: 'BadArgs', message: string}}
 */
export function settingsPatch(_current, patchJson) {
    const bad = message => ({ok: false, error: 'BadArgs', message});
    let patch;
    try {
        patch = JSON.parse(patchJson);
    } catch (_e) {
        return bad('settings patch is not valid JSON');
    }
    if (patch === null || typeof patch !== 'object' || Array.isArray(patch))
        return bad('settings patch must be an object');
    const result = {ok: true};
    if ('hiddenApps' in patch) {
        const apps = patch.hiddenApps;
        if (!Array.isArray(apps) || !apps.every(a => typeof a === 'string'))
            return bad('hiddenApps must be an array of strings');
        result.hiddenApps = [...new Set(apps)].filter(a => pickCandidate(a) !== null);
    }
    if ('idleThresholdMinutes' in patch) {
        const n = patch.idleThresholdMinutes;
        if (!Number.isInteger(n) || n < IDLE_MINUTES_MIN || n > IDLE_MINUTES_MAX)
            return bad(`idleThresholdMinutes must be an integer ${IDLE_MINUTES_MIN}..${IDLE_MINUTES_MAX}`);
        result.idleThresholdMinutes = n;
    }
    return result;
}

/**
 * CaptureFocused when grabbing or encoding the frame failed (a GNOME API or
 * encoder error), as opposed to NoCapture, which is a policy refusal.
 */
export const CAPTURE_FAILED = Object.freeze({ok: false, error: 'Failed', message: 'capture failed'});

const HANDLER_FAILURE = {
    CaptureFocused: 'Failed',
    CaptureWindow: 'Failed',
    PickWindow: 'Failed',
    Pair: 'AccessDenied',
    SetStatus: 'BadArgs',
    GetInfo: 'BadArgs',
    GetSettings: 'Failed',
    SetSettings: 'Failed',
};

/**
 * Error name for a D-Bus call that failed unexpectedly. `phase` is 'handler'
 * (the handler threw) or 'reply' (its result could not be packed).
 *
 * Error names (org.gnome.Shell.Extensions.WorkLens.Error.*):
 * - NoFocus: nothing is focused, or (CaptureWindow) the focused window is
 *   not the one requested.
 * - NoCapture: policy refusal (hidden or own app, no class, locked).
 * - AccessDenied: the caller is not the paired one (checked first).
 * - BadArgs: invalid arguments, or a reply that could not be packed.
 * - Timeout: PickWindow ended without a pick.
 * - Failed: capture, encode or GNOME API failure in CaptureFocused,
 *   CaptureWindow, PickWindow, GetSettings or SetSettings (the handler threw); the app treats it as a
 *   backend error.
 */
export function failureError(method, phase) {
    if (phase === 'reply')
        return 'BadArgs';
    return HANDLER_FAILURE[method] ?? 'AccessDenied';
}
