// Pairing state: one bound D-Bus caller at a time. No gnome-shell imports.

/** Constant-time equality for strings: no early exit on content. */
export function constantTimeEqual(a, b) {
    if (a.length !== b.length)
        return false;
    let diff = 0;
    for (let i = 0; i < a.length; i++)
        diff |= a.charCodeAt(i) ^ b.charCodeAt(i);
    return diff === 0;
}

/**
 * The pair file, `<data dir>/gnome-shell/worklens/pair`, for the XDG user
 * data dir (GLib.get_user_data_dir(): $XDG_DATA_HOME, else ~/.local/share).
 * The app resolves the same path.
 */
export function pairFilePath(userDataDir) {
    return `${userDataDir.replace(/\/+$/, '')}/gnome-shell/worklens/pair`;
}

/** Pair file contents as compared against tokens: trailing whitespace trimmed. */
export function normalizePairFile(text) {
    if (text === null || text === undefined)
        return null;
    return text.replace(/\s+$/, '');
}

export class PairingState {
    #bound = null;
    #token = null;

    /**
     * @param {string} token token supplied by the caller
     * @param {string} senderUniqueName D-Bus unique name of the caller
     * @param {() => (string|null)} readPairFile returns the pair file contents,
     *   or null (or throws) when the file is missing; called on every pair().
     * @returns {{ok: true}|{ok: false, error: 'NotPaired'|'AccessDenied'}}
     */
    pair(token, senderUniqueName, readPairFile) {
        let expected = null;
        try {
            expected = readPairFile();
        } catch (_e) {
            expected = null;
        }
        if (expected === null || expected === undefined)
            return {ok: false, error: 'NotPaired'};
        if (!token || !constantTimeEqual(token, expected))
            return {ok: false, error: 'AccessDenied'};
        this.#bound = senderUniqueName;
        this.#token = token;
        return {ok: true};
    }

    isAllowed(sender) {
        return this.#bound !== null && sender === this.#bound;
    }

    /**
     * Unicast target for every extension signal: the bound unique name, or
     * null while unbound (emit nothing).
     */
    signalDestination() {
        return this.#bound;
    }

    /** The bound sender, presenting the token it paired with. */
    isAuthorized(token, sender) {
        if (!this.isAllowed(sender) || typeof token !== 'string' || token === '')
            return false;
        return constantTimeEqual(token, this.#token);
    }

    /**
     * Call when a bus name vanishes.
     *
     * @returns {boolean} true when the bound caller was released.
     */
    release(sender) {
        if (this.#bound === null || sender !== this.#bound)
            return false;
        this.#bound = null;
        this.#token = null;
        return true;
    }
}
