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

export class PairingState {
    #bound = null;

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
        return {ok: true};
    }

    isAllowed(sender) {
        return this.#bound !== null && sender === this.#bound;
    }

    /** Call when a bus name vanishes. */
    release(sender) {
        if (sender === this.#bound)
            this.#bound = null;
    }
}
