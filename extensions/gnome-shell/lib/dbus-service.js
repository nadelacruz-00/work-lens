// D-Bus transport: exports the interface, owns the bus name, hands each call
// the caller's unique name and maps handler results onto D-Bus replies. Every
// decision lives in the handlers (extension.js -> lib/policy.js, lib/pairing.js)
// and in lib/policy.js failureError for unexpected failures.
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';

import {BUS_NAME, OBJECT_PATH, INTERFACE_NAME, dbusErrorName, failureError} from './policy.js';

/**
 * Handler results are {ok: true, value?}, {ok: true, values} (every out
 * argument, in order: CaptureWindow) or {ok: false, error, message}, where
 * `error` is a short name such as 'NoFocus' (see dbusErrorName). Pair returns
 * a boolean and GetInfo a string.
 *
 * @typedef {object} Handlers
 * @property {(sender: string, token: string) => boolean} pair
 * @property {() => string} info
 * @property {(sender, token, includeCursor, scale, quality) => Promise<object>} captureFocused
 * @property {(sender, token, windowId, includeCursor, scale, quality) => Promise<object>} captureWindow
 * @property {(sender, token) => Promise<object>} pickWindow
 * @property {(sender, token, state, label) => object} setStatus
 * @property {(sender, token) => object} getSettings
 * @property {(sender, token, json) => object} setSettings
 * @property {(uniqueName: string) => void} nameVanished
 */
export class WorkLensService {
    #connection;
    #xml;
    #handlers;
    #impl = null;
    #ownerId = 0;
    #nameOwnerSub = 0;

    /**
     * @param {Gio.DBusConnection} connection the bus to serve on (the session bus in gnome-shell)
     * @param {string} interfaceXml introspection XML (lib/dbus-interface.js)
     * @param {Handlers} handlers
     */
    constructor(connection, interfaceXml, handlers) {
        this.#connection = connection;
        this.#xml = interfaceXml;
        this.#handlers = handlers;
    }

    start() {
        const h = this.#handlers;
        const run = (...args) => this.#run(...args);
        // GJS dispatch: `${Method}Async(params, invocation)` receives the
        // invocation, which is where the caller's unique name comes from.
        const dispatch = {
            PairAsync([token], invocation) {
                return run(invocation, 'Pair', '(b)',
                    () => ({ok: true, value: h.pair(invocation.get_sender(), token) === true}));
            },
            GetInfoAsync(_params, invocation) {
                return run(invocation, 'GetInfo', '(s)', () => ({ok: true, value: h.info()}));
            },
            CaptureFocusedAsync([token, includeCursor, scale, quality], invocation) {
                return run(invocation, 'CaptureFocused', '(ay)',
                    () => h.captureFocused(invocation.get_sender(), token, includeCursor, scale, quality));
            },
            CaptureWindowAsync([token, windowId, includeCursor, scale, quality], invocation) {
                return run(invocation, 'CaptureWindow', '(tay)',
                    () => h.captureWindow(invocation.get_sender(), token, windowId, includeCursor, scale, quality));
            },
            PickWindowAsync([token], invocation) {
                return run(invocation, 'PickWindow', '(s)', () => h.pickWindow(invocation.get_sender(), token));
            },
            SetStatusAsync([token, state, label], invocation) {
                return run(invocation, 'SetStatus', null,
                    () => h.setStatus(invocation.get_sender(), token, state, label));
            },
            GetSettingsAsync([token], invocation) {
                return run(invocation, 'GetSettings', '(s)', () => h.getSettings(invocation.get_sender(), token));
            },
            SetSettingsAsync([token, json], invocation) {
                return run(invocation, 'SetSettings', '(b)',
                    () => h.setSettings(invocation.get_sender(), token, json));
            },
        };

        this.#impl = Gio.DBusExportedObject.wrapJSObject(this.#xml, dispatch);
        this.#impl.export(this.#connection, OBJECT_PATH);
        this.#ownerId = Gio.bus_own_name_on_connection(
            this.#connection, BUS_NAME, Gio.BusNameOwnerFlags.NONE,
            null,
            () => console.warn(`WorkLens: lost or could not own ${BUS_NAME}`));

        // The bound caller is released when its unique name leaves the bus.
        this.#nameOwnerSub = this.#connection.signal_subscribe(
            'org.freedesktop.DBus', 'org.freedesktop.DBus', 'NameOwnerChanged',
            '/org/freedesktop/DBus', null, Gio.DBusSignalFlags.NONE,
            (_conn, _sender, _path, _iface, _signal, params) => {
                const [name, , newOwner] = params.deepUnpack();
                if (newOwner === '' && name.startsWith(':'))
                    h.nameVanished(name);
            });
    }

    stop() {
        if (this.#nameOwnerSub) {
            this.#connection.signal_unsubscribe(this.#nameOwnerSub);
            this.#nameOwnerSub = 0;
        }
        if (this.#ownerId) {
            Gio.bus_unown_name(this.#ownerId);
            this.#ownerId = 0;
        }
        if (this.#impl) {
            this.#impl.unexport();
            this.#impl = null;
        }
    }

    /**
     * Sends a signal from the interface to one unique name only. `destination`
     * comes from PairingState.signalDestination(); null sends nothing.
     * `arg` is the single string argument, if any.
     */
    emit(destination, signal, arg = undefined) {
        if (!this.#impl || !destination)
            return;
        try {
            this.#connection.emit_signal(destination, OBJECT_PATH, INTERFACE_NAME, signal,
                arg === undefined ? null : new GLib.Variant('(s)', [arg]));
        } catch (e) {
            console.warn(`WorkLens: emitting ${signal} failed: ${e.message}`);
        }
    }

    /** Always answers the invocation exactly once, with a reply or an error. */
    async #run(invocation, method, signature, handler) {
        const sender = invocation.get_sender();
        let result;
        try {
            result = await handler();
        } catch (e) {
            // Never log arguments: they include the token.
            console.warn(`WorkLens: ${method} from ${sender} failed in handler: ${e.message}`);
            invocation.return_dbus_error(dbusErrorName(failureError(method, 'handler')), `${method} failed`);
            return;
        }
        if (result?.ok !== true) {
            invocation.return_dbus_error(dbusErrorName(result?.error ?? failureError(method, 'handler')),
                result?.message ?? '');
            return;
        }
        let reply;
        try {
            reply = signature === null ? null : new GLib.Variant(signature, result.values ?? [result.value]);
        } catch (e) {
            console.warn(`WorkLens: ${method} from ${sender}: reply could not be packed: ${e.message}`);
            invocation.return_dbus_error(dbusErrorName(failureError(method, 'reply')), `${method} reply invalid`);
            return;
        }
        invocation.return_value(reply);
    }
}
