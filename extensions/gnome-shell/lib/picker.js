// PickWindow: the next window to take focus within PICK_TIMEOUT_SECONDS is the
// pick. Which focus changes count is lib/policy.js pickCandidate.
import GLib from 'gi://GLib';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

import {pickCandidate, PICK_TIMEOUT_SECONDS} from './policy.js';

const TIMEOUT = {ok: false, error: 'Timeout', message: 'no window was picked'};

export class WindowPicker {
    #pending = null; // {resolve, focusId, timeoutId}

    /** @returns {Promise<{ok: true, value: string}|{ok: false, error: 'Timeout', message: string}>} */
    pick() {
        // A newer pick supersedes an older one; the older caller gets Timeout.
        this.cancel();
        return new Promise(resolve => {
            const pending = {resolve, focusId: 0, timeoutId: 0};
            pending.focusId = global.display.connect('notify::focus-window', () => {
                const wmClass = pickCandidate(global.display.focus_window?.get_wm_class() ?? null);
                if (wmClass !== null)
                    this.#finish(pending, {ok: true, value: wmClass});
            });
            pending.timeoutId = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, PICK_TIMEOUT_SECONDS, () => {
                pending.timeoutId = 0;
                this.#finish(pending, TIMEOUT);
                return GLib.SOURCE_REMOVE;
            });
            this.#pending = pending;
            Main.notify('Click the window to hide',
                'WorkLens will hide the app you pick and never capture it.');
        });
    }

    /** Ends a pending pick with Timeout (also used by disable()). */
    cancel() {
        if (this.#pending)
            this.#finish(this.#pending, TIMEOUT);
    }

    #finish(pending, result) {
        if (this.#pending !== pending)
            return;
        this.#pending = null;
        global.display.disconnect(pending.focusId);
        if (pending.timeoutId)
            GLib.source_remove(pending.timeoutId);
        pending.resolve(result);
    }
}
