// Pure payload/transition helpers. No gnome-shell imports.
import {isHidden, INTERFACE_VERSION} from './policy.js';

const IDLE_MIN_MINUTES = 1;
const IDLE_MAX_MINUTES = 30;
const IDLE_DEFAULT_MINUTES = 5;

/**
 * @returns {string} FocusChanged JSON; identity fields are null when the app is
 *   hidden, and a missing class (or no focused window) counts as hidden. A
 *   non-positive pid (Meta's "unknown") is null.
 */
export function focusPayload({wmClass, title, pid, windowId, hiddenApps, now}) {
    const hidden = isHidden(wmClass, hiddenApps);
    return JSON.stringify({
        wmClass: hidden ? null : wmClass,
        title: hidden ? null : title ?? null,
        pid: hidden || !(pid > 0) ? null : pid,
        windowId: hidden ? null : windowId ?? null,
        hidden,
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
