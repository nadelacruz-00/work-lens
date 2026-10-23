// Pure capture policy. No gnome-shell imports.

export const OWN_APP_ID = 'com.nadelacruz.worklens';
export const TRAY_STATES = ['idle', 'recording', 'paused', 'degraded'];
export const MENU_ACTIONS = ['pause_resume', 'stop_summarize', 'open', 'quit'];

export const SCALE_MIN = 10;
export const SCALE_MAX = 100;
export const QUALITY_MIN = 30;
export const QUALITY_MAX = 95;

/** True when the app must never be captured or reported (own app is always hidden). */
export function isHidden(wmClass, hiddenApps) {
    return wmClass === OWN_APP_ID || (hiddenApps ?? []).includes(wmClass);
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
