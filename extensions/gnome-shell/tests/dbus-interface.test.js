import GLib from 'gi://GLib';

import {describe, it, assert} from './harness.js';
import {INTERFACE_XML} from '../lib/dbus-interface.js';

const here = GLib.path_get_dirname(GLib.filename_from_uri(import.meta.url)[0]);

describe('INTERFACE_XML', () => {
    it('is byte-for-byte the canonical dbus.xml', () => {
        const [, bytes] = GLib.file_get_contents(GLib.build_filenamev([here, '..', 'dbus.xml']));
        assert.equal(INTERFACE_XML, new TextDecoder().decode(bytes));
    });

    it('lists GetSettings and SetSettings with the contract signatures', () => {
        assert.ok(INTERFACE_XML.includes(
            '<method name="GetSettings">\n      <arg type="s" direction="in" name="token"/>\n      <arg type="s" direction="out" name="json"/>'));
        assert.ok(INTERFACE_XML.includes(
            '<method name="SetSettings">\n      <arg type="s" direction="in" name="token"/>\n      <arg type="s" direction="in" name="json"/>\n      <arg type="b" direction="out" name="ok"/>'));
    });
});
