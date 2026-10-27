// Entry point: gjs -m extensions/gnome-shell/tests/run.js
// Exits non-zero when any test fails (or a test file fails to load).
import System from 'system';
import {runAll} from './harness.js';
import './pairing.test.js';
import './policy.test.js';
import './signals.test.js';
import './bus-guard.test.js';
import './dbus-interface.test.js';

System.exit(runAll() === 0 ? 0 : 1);
