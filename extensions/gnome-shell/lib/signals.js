// Pure payload/transition helpers. No gnome-shell imports.
import {hiddenReason, INTERFACE_VERSION} from './policy.js';

const IDLE_MIN_MINUTES = 1;
const IDLE_MAX_MINUTES = 30;
const IDLE_DEFAULT_MINUTES = 5;

/** Trailing debounce for title changes of the focused window. */
export const TITLE_DEBOUNCE_MS = 1000;

/**
 * @returns {string} FocusChanged JSON:
 *   `{wmClass, title, pid, windowId, hidden, hiddenReason?, ts}`. With
 *   `hasFocus: false` (no focused window) every identity field is null and
 *   `hidden` is false. A focused window is hidden when it is the own app, its
 *   app is hidden or it has no class (fail closed; `hasFocus` omitted counts
 *   as focused); hidden nulls the identity fields and adds `hiddenReason`
 *   ('self', 'app' or 'no_class', see policy.js hiddenReason), which is absent
 *   otherwise. A non-positive pid (Meta's "unknown") is null.
 */
export function focusPayload({hasFocus = true, wmClass, title, pid, windowId, hiddenApps, now}) {
    if (hasFocus === false)
        return JSON.stringify({wmClass: null, title: null, pid: null, windowId: null, hidden: false, ts: now});
    const reason = hiddenReason(wmClass, hiddenApps);
    if (reason !== null) {
        return JSON.stringify({
            wmClass: null, title: null, pid: null, windowId: null, hidden: true, hiddenReason: reason, ts: now,
        });
    }
    return JSON.stringify({
        wmClass,
        title: title ?? null,
        pid: pid > 0 ? pid : null,
        windowId: windowId ?? null,
        hidden: false,
        ts: now,
    });
}

/**
 * Whether a FocusChanged payload is worth emitting: never while locked, and
 * not when only `ts` differs from the last one emitted.
 */
export function shouldEmitFocus(prevJson, nextJson, locked) {
    if (locked)
        return false;
    if (prevJson === null || prevJson === undefined)
        return true;
    const {ts: _a, ...prev} = JSON.parse(prevJson);
    const {ts: _b, ...next} = JSON.parse(nextJson);
    return JSON.stringify(prev) !== JSON.stringify(next);
}

/** @returns {'Idle'|'Active'|null} the signal to emit, if any. */
export function idleTransition(prevIdle, idleMs, thresholdMs) {
    const idle = idleMs >= thresholdMs;
    if (idle && !prevIdle)
        return 'Idle';
    if (!idle && prevIdle)
        return 'Active';
    return null;
}

/** GSettings `idle-threshold-minutes` to milliseconds, clamped to 1..=30 minutes. */
export function idleThresholdMs(minutes) {
    const m = Number.isInteger(minutes)
        ? Math.min(IDLE_MAX_MINUTES, Math.max(IDLE_MIN_MINUTES, minutes))
        : IDLE_DEFAULT_MINUTES;
    return m * 60 * 1000;
}

/** GetInfo JSON. */
export function infoJson(versionName) {
    return JSON.stringify({version: versionName, interface: INTERFACE_VERSION});
}

/** Locked when either the session mode or the screen shield reports it. */
export function lockState({sessionLocked, shieldLocked}) {
    return Boolean(sessionLocked || shieldLocked);
}

/** @returns {'Locked'|'Unlocked'|null} the signal to emit, if any. */
export function lockTransition(prevLocked, locked) {
    if (locked && !prevLocked)
        return 'Locked';
    if (!locked && prevLocked)
        return 'Unlocked';
    return null;
}

/**
 * What to re-announce to a caller that has just paired, in order: the lock
 * state (Locked or Unlocked), the idle state (Idle or Active), then the
 * current focus unless locked. Both states are always sent, so a caller that
 * missed a transition while unbound is corrected; callers treat repeats as
 * idempotent.
 */
export function pairAnnouncements({locked, idle}) {
    return {
        signals: [locked ? 'Locked' : 'Unlocked', idle ? 'Idle' : 'Active'],
        focus: !locked,
    };
}

/**
 * The journal line for one capture: size and duration only, never a title or
 * class. Logged with console.log (shown by default in
 * `journalctl /usr/bin/gnome-shell`) so the live check can read capture cost.
 *
 * @param {number} bytes JPEG size
 * @param {number} micros duration in microseconds (GLib monotonic time)
 */
export function captureLogLine(bytes, micros) {
    return `WorkLens: capture ${bytes} B in ${Math.round(micros / 1000)} ms`;
}
