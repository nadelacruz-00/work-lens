// Pure payload/transition helpers. No gnome-shell imports.
import {isHidden} from './policy.js';

/** @returns {string} FocusChanged JSON; identity fields are null when the app is hidden. */
export function focusPayload({wmClass, title, pid, windowId, hiddenApps, now}) {
    const hidden = wmClass != null && isHidden(wmClass, hiddenApps);
    return JSON.stringify({
        wmClass: hidden ? null : wmClass ?? null,
        title: hidden ? null : title ?? null,
        pid: hidden ? null : pid ?? null,
        windowId: hidden ? null : windowId ?? null,
        hidden,
        ts: now,
    });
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
