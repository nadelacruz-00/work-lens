// D-Bus transport: exports dbus.xml, owns the bus name, hands each call the
// caller's unique name and maps handler results onto D-Bus replies. Every
// decision lives in the handlers (extension.js -> lib/policy.js, lib/pairing.js).
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';

import {BUS_NAME, OBJECT_PATH, dbusErrorName} from './policy.js';

/**
 * Handler results are {ok: true, value?} or {ok: false, error, message}, where
 * `error` is a short name such as 'NoFocus' (see dbusErrorName).
 *
 * @typedef {object} Handlers
 * @property {(sender: string, token: string) => boolean} pair
 * @property {() => string} info
 * @property {(sender, token, includeCursor, scale, quality) => Promise<object>} captureFocused
 * @property {(sender, token) => Promise<object>} pickWindow
 * @property {(sender, token, state, label) => object} setStatus
 * @property {(uniqueName: string) => void} nameVanished
 */
export class WorkLensService {
    #xml;
    #handlers;
    #impl = null;
    #ownerId = 0;
    #nameOwnerSub = 0;

    /**
     * @param {string} interfaceXml contents of dbus.xml
     * @param {Handlers} handlers
     */
    constructor(interfaceXml, handlers) {
        this.#xml = interfaceXml;
        this.#handlers = handlers;
    }

    start() {
        const h = this.#handlers;
        const reply = (invocation, signature, result) => this.#reply(invocation, signature, result);
        // GJS dispatch: `${Method}Async(params, invocation)` receives the
        // invocation, which is where the caller's unique name comes from.
        const dispatch = {
            PairAsync([token], invocation) {
                const ok = h.pair(invocation.get_sender(), token);
                invocation.return_value(new GLib.Variant('(b)', [ok === true]));
            },
            GetInfoAsync(_params, invocation) {
                invocation.return_value(new GLib.Variant('(s)', [h.info()]));
            },
            async CaptureFocusedAsync([token, includeCursor, scale, quality], invocation) {
                reply(invocation, '(ay)',
                    await h.captureFocused(invocation.get_sender(), token, includeCursor, scale, quality));
            },
            async PickWindowAsync([token], invocation) {
                reply(invocation, '(s)', await h.pickWindow(invocation.get_sender(), token));
            },
            SetStatusAsync([token, state, label], invocation) {
                reply(invocation, null, h.setStatus(invocation.get_sender(), token, state, label));
            },
        };

        this.#impl = Gio.DBusExportedObject.wrapJSObject(this.#xml, dispatch);
        this.#impl.export(Gio.DBus.session, OBJECT_PATH);
        this.#ownerId = Gio.bus_own_name_on_connection(
            Gio.DBus.session, BUS_NAME, Gio.BusNameOwnerFlags.NONE,
            null,
            () => console.warn(`WorkLens: lost or could not own ${BUS_NAME}`));

        // The bound caller is released when its unique name leaves the bus.
        this.#nameOwnerSub = Gio.DBus.session.signal_subscribe(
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
            Gio.DBus.session.signal_unsubscribe(this.#nameOwnerSub);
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

    /** Emits a signal from dbus.xml; `arg` is the single string argument, if any. */
    emit(signal, arg = undefined) {
        if (!this.#impl)
            return;
        this.#impl.emit_signal(signal, arg === undefined ? null : new GLib.Variant('(s)', [arg]));
    }

    #reply(invocation, signature, result) {
        if (result?.ok === true) {
            invocation.return_value(signature === null ? null : new GLib.Variant(signature, [result.value]));
            return;
        }
        invocation.return_dbus_error(dbusErrorName(result?.error ?? 'NoCapture'), result?.message ?? '');
    }
}
