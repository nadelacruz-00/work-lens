// WorkLens GNOME Shell extension (GNOME 46-50, ESM). This file adapts GNOME
// objects to plain values; every decision is made in lib/pairing.js,
// lib/policy.js and lib/signals.js, which are unit-tested under plain gjs.
import GLib from 'gi://GLib';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

import {PairingState, pairFilePath, normalizePairFile} from './lib/pairing.js';
import {capturePlan, statusDecision, DEFAULT_STATUS} from './lib/policy.js';
import {
    focusPayload, shouldEmitFocus, idleTransition, idleThresholdMs, infoJson, lockState, lockTransition,
} from './lib/signals.js';
import {WorkLensService} from './lib/dbus-service.js';
import {captureWindowJpeg} from './lib/capture-shell.js';
import {WindowPicker} from './lib/picker.js';
import {WorkLensIndicator} from './lib/panel.js';

const DENIED = {ok: false, error: 'AccessDenied', message: 'caller is not paired'};

/** Pair file contents, read fresh on every Pair call; null when missing or unreadable. */
function readPairFile() {
    try {
        const [, bytes] = GLib.file_get_contents(pairFilePath(GLib.get_home_dir()));
        return normalizePairFile(new TextDecoder().decode(bytes));
    } catch (_e) {
        return null;
    }
}

export default class WorkLensExtension extends Extension {
    enable() {
        this._settings = this.getSettings();
        this._pairing = new PairingState();
        this._handlerIds = []; // [object, id]
        this._locked = false;
        this._idle = false;
        this._lastFocusJson = null;
        this._focusWindow = null;
        this._focusWindowIds = [];
        this._idleMonitor = global.backend.get_core_idle_monitor();
        this._idleWatchId = 0;
        this._activeWatchId = 0;

        this._picker = new WindowPicker();
        this._indicator = new WorkLensIndicator(this.dir.get_child('icons'),
            action => this._service?.emit('MenuAction', action));
        Main.panel.addToStatusArea(this.uuid, this._indicator);

        const [, xmlBytes] = this.dir.get_child('dbus.xml').load_contents(null);
        this._service = new WorkLensService(new TextDecoder().decode(xmlBytes), {
            pair: (sender, token) => this._pair(sender, token),
            info: () => infoJson(this.metadata['version-name']),
            captureFocused: (sender, token, cursor, scale, quality) =>
                this._captureFocused(sender, token, cursor, scale, quality),
            pickWindow: (sender, token) => this._pickWindow(sender, token),
            setStatus: (sender, token, state, label) => this._setStatus(sender, token, state, label),
            nameVanished: name => this._nameVanished(name),
        });
        this._service.start();

        this._connect(global.display, 'notify::focus-window', () => this._trackFocusWindow());
        this._connect(this._settings, 'changed::hidden-apps', () => this._emitFocus());
        this._connect(this._settings, 'changed::idle-threshold-minutes', () => this._armIdleWatch());
        this._connect(Main.sessionMode, 'updated', () => this._syncLock());
        // ASSUMPTION: Main.screenShield may be null (no lock screen in this session).
        if (Main.screenShield)
            this._connect(Main.screenShield, 'locked-changed', () => this._syncLock());

        this._armIdleWatch();
        this._syncLock();
        this._trackFocusWindow();
    }

    disable() {
        // Runs on extension disable and gnome-shell shutdown, never on lock
        // (session-modes includes unlock-dialog).
        for (const [obj, id] of this._handlerIds)
            obj.disconnect(id);
        this._handlerIds = [];
        this._untrackFocusWindow();
        this._disarmIdleWatches();
        this._idleMonitor = null;

        this._picker.cancel();
        this._picker = null;
        this._service.stop();
        this._service = null;
        this._indicator.destroy();
        this._indicator = null;

        this._settings = null;
        this._pairing = null;
        this._lastFocusJson = null;
    }

    _connect(obj, signal, handler) {
        this._handlerIds.push([obj, obj.connect(signal, handler)]);
    }

    // --- D-Bus methods -----------------------------------------------------

    _pair(sender, token) {
        const result = this._pairing.pair(token, sender, readPairFile);
        if (!result.ok)
            console.warn(`WorkLens: Pair from ${sender} refused (${result.error})`);
        return result.ok === true;
    }

    _authorized(method, sender, token) {
        if (this._pairing.isAuthorized(token, sender))
            return true;
        console.warn(`WorkLens: ${method} from ${sender} denied: caller is not paired`);
        return false;
    }

    async _captureFocused(sender, token, includeCursor, scale, quality) {
        const win = global.display.focus_window;
        const plan = capturePlan({
            authorized: this._authorized('CaptureFocused', sender, token),
            scale, quality,
            focusWindow: win,
            wmClass: win?.get_wm_class() ?? null,
            hiddenApps: this._settings.get_strv('hidden-apps'),
            locked: this._locked || this._lockedNow(),
        });
        if (!plan.ok)
            return plan;
        try {
            const started = GLib.get_monotonic_time();
            const jpeg = await captureWindowJpeg(win, {includeCursor, scalePercent: scale, quality});
            console.debug(`WorkLens: capture ${jpeg.length} B in ${(GLib.get_monotonic_time() - started) / 1000} ms`);
            return {ok: true, value: jpeg};
        } catch (e) {
            console.warn(`WorkLens: capture failed: ${e.message}`);
            return {ok: false, error: 'NoCapture', message: 'capture failed'};
        }
    }

    _pickWindow(sender, token) {
        if (!this._authorized('PickWindow', sender, token))
            return Promise.resolve(DENIED);
        return this._picker.pick();
    }

    _setStatus(sender, token, state, label) {
        const decision = statusDecision({authorized: this._authorized('SetStatus', sender, token), state});
        if (decision.ok)
            this._indicator.setStatus(state, label);
        return decision;
    }

    _nameVanished(name) {
        if (this._pairing.release(name))
            this._indicator.setStatus(DEFAULT_STATUS.state, DEFAULT_STATUS.label);
    }

    // --- Focus ---------------------------------------------------------------

    _trackFocusWindow() {
        this._untrackFocusWindow();
        const win = global.display.focus_window;
        if (win) {
            this._focusWindow = win;
            // Title and class changes of the focused window are focus changes too
            // (tab switches; apps that set their class after mapping).
            this._focusWindowIds = [
                win.connect('notify::title', () => this._emitFocus()),
                win.connect('notify::wm-class', () => this._emitFocus()),
                win.connect('unmanaging', () => this._untrackFocusWindow()),
            ];
        }
        this._emitFocus();
    }

    _untrackFocusWindow() {
        for (const id of this._focusWindowIds)
            this._focusWindow.disconnect(id);
        this._focusWindowIds = [];
        this._focusWindow = null;
    }

    _emitFocus() {
        const win = global.display.focus_window;
        const json = focusPayload({
            wmClass: win?.get_wm_class() ?? null,
            title: win?.get_title() ?? null,
            pid: win?.get_pid() ?? null,
            windowId: win?.get_id() ?? null,
            hiddenApps: this._settings.get_strv('hidden-apps'),
            now: Date.now(),
        });
        if (!shouldEmitFocus(this._lastFocusJson, json, this._locked))
            return;
        this._lastFocusJson = json;
        this._service.emit('FocusChanged', json);
    }

    // --- Lock ----------------------------------------------------------------

    _lockedNow() {
        return lockState({
            sessionLocked: Main.sessionMode.isLocked,
            shieldLocked: Main.screenShield?.locked,
        });
    }

    _syncLock() {
        const locked = this._lockedNow();
        const signal = lockTransition(this._locked, locked);
        this._locked = locked;
        if (signal === null)
            return;
        this._service.emit(signal);
        // Extension UI must not be reachable on the lock screen.
        if (locked)
            this._indicator.menu.close();
        this._indicator.visible = !locked;
        if (signal === 'Locked') {
            this._picker.cancel();
            // Re-announce focus after unlock so the app can reopen its event.
            this._lastFocusJson = null;
        } else {
            this._emitFocus();
        }
    }

    // --- Idle ----------------------------------------------------------------

    _armIdleWatch() {
        if (this._idleWatchId) {
            this._idleMonitor.remove_watch(this._idleWatchId);
            this._idleWatchId = 0;
        }
        const thresholdMs = idleThresholdMs(this._settings.get_uint('idle-threshold-minutes'));
        // The watch firing means idle time has reached the threshold; the
        // user-active watch firing means it has dropped to zero.
        this._idleWatchId = this._idleMonitor.add_idle_watch(thresholdMs,
            () => this._onIdleTime(thresholdMs, thresholdMs));
    }

    _onIdleTime(idleMs, thresholdMs) {
        const signal = idleTransition(this._idle, idleMs, thresholdMs);
        if (signal === null)
            return;
        this._idle = signal === 'Idle';
        this._service.emit(signal);
        if (signal === 'Idle' && !this._activeWatchId) {
            // One-shot: Mutter removes it after it fires.
            this._activeWatchId = this._idleMonitor.add_user_active_watch(() => {
                this._activeWatchId = 0;
                this._onIdleTime(0, thresholdMs);
            });
        }
    }

    _disarmIdleWatches() {
        if (this._idleWatchId)
            this._idleMonitor.remove_watch(this._idleWatchId);
        if (this._activeWatchId)
            this._idleMonitor.remove_watch(this._activeWatchId);
        this._idleWatchId = 0;
        this._activeWatchId = 0;
    }
}
