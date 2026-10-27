import GLib from 'gi://GLib';

import {describe, it, assert} from './harness.js';
import {INTERFACE_XML} from '../lib/dbus-interface.js';

const here = GLib.path_get_dirname(GLib.filename_from_uri(import.meta.url)[0]);

describe('INTERFACE_XML', () => {
    it('is byte-for-byte the canonical dbus.xml', () => {
        const [, bytes] = GLib.file_get_contents(GLib.build_filenamev([here, '..', 'dbus.xml']));
        assert.equal(INTERFACE_XML, new TextDecoder().decode(bytes));
    });
});
