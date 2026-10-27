// WorkLens GNOME Shell extension (GNOME 46-50, ESM). This file adapts GNOME
// objects to plain values; every decision is made in lib/pairing.js,
// lib/policy.js and lib/signals.js, which are unit-tested under plain gjs.
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

import {PairingState, pairFilePath, normalizePairFile} from './lib/pairing.js';
import {
    capturePlan, captureReply, statusDecision, pickDecision, addHiddenApp, settingsDecision, settingsPatch, DEFAULT_STATUS, CAPTURE_FAILED,
} from './lib/policy.js';
import {
    focusPayload, shouldEmitFocus, idleTransition, idleThresholdMs, infoJson, lockState, lockTransition,
    pairAnnouncements, TITLE_DEBOUNCE_MS, captureLogLine,
} from './lib/signals.js';
import {INTERFACE_XML} from './lib/dbus-interface.js';
import {WorkLensService} from './lib/dbus-service.js';
import {captureWindowJpeg} from './lib/capture-shell.js';
import {WindowPicker} from './lib/picker.js';
import {WorkLensIndicator} from './lib/panel.js';

/** Pair file contents, read fresh on every Pair call; null when missing or unreadable. */
function readPairFile() {
    try {
        const [, bytes] = GLib.file_get_contents(pairFilePath(GLib.get_user_data_dir()));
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
        this._titleTimeoutId = 0;
        this._announceId = 0;
        this._idleMonitor = global.backend.get_core_idle_monitor();
        this._idleWatchId = 0;
        this._activeWatchId = 0;
        this._picker = new WindowPicker();

        // The service exists before any UI that can emit through it.
        this._service = new WorkLensService(Gio.DBus.session, INTERFACE_XML, {
            pair: (sender, token) => this._pair(sender, token),
            info: () => infoJson(this.metadata['version-name']),
            captureFocused: (sender, token, cursor, scale, quality) =>
                this._captureFocused(sender, token, cursor, scale, quality),
            captureWindow: (sender, token, windowId, cursor, scale, quality) =>
                this._captureWindow(sender, token, windowId, cursor, scale, quality),
            pickWindow: (sender, token) => this._pickWindow(sender, token),
            setStatus: (sender, token, state, label) => this._setStatus(sender, token, state, label),
            getSettings: (sender, token) => this._getSettings(sender, token),
            setSettings: (sender, token, json) => this._setSettings(sender, token, json),
            nameVanished: name => this._nameVanished(name),
        });
        this._service.start();

        this._indicator = new WorkLensIndicator(this.dir.get_child('icons'),
            action => this._emit('MenuAction', action));
        Main.panel.addToStatusArea(this.uuid, this._indicator);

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
        if (this._announceId) {
            GLib.source_remove(this._announceId);
            this._announceId = 0;
        }

        this._picker.cancel();
        this._picker = null;
        this._indicator.destroy();
        this._indicator = null;
        this._service.stop();
        this._service = null;

        this._settings = null;
        this._pairing = null;
        this._lastFocusJson = null;
    }

    _connect(obj, signal, handler) {
        this._handlerIds.push([obj, obj.connect(signal, handler)]);
    }

    /** Every signal is unicast to the paired caller; nothing is sent while unbound. */
    _emit(signal, arg = undefined) {
        this._service?.emit(this._pairing?.signalDestination() ?? null, signal, arg);
    }

    // --- D-Bus methods -----------------------------------------------------

    _pair(sender, token) {
        const result = this._pairing.pair(token, sender, readPairFile);
        if (!result.ok) {
            console.warn(`WorkLens: Pair from ${sender} refused (${result.error})`);
            return false;
        }
        // Re-announce state to the (new) caller once the Pair reply has gone out.
        if (!this._announceId) {
            this._announceId = GLib.idle_add(GLib.PRIORITY_DEFAULT, () => {
                this._announceId = 0;
                const {signals, focus} = pairAnnouncements({locked: this._locked, idle: this._idle});
                for (const signal of signals)
                    this._emit(signal);
                this._lastFocusJson = null;
                if (focus)
                    this._emitFocus();
                return GLib.SOURCE_REMOVE;
            });
        }
        return true;
    }

    _authorized(method, sender, token) {
        if (this._pairing.isAuthorized(token, sender))
            return true;
        console.warn(`WorkLens: ${method} from ${sender} denied: caller is not paired`);
        return false;
    }

    async _captureFocused(sender, token, includeCursor, scale, quality) {
        const shot = await this._capture('CaptureFocused', sender, token, 0, includeCursor, scale, quality);
        return shot.ok ? {ok: true, value: shot.jpeg} : shot;
    }

    async _captureWindow(sender, token, windowId, includeCursor, scale, quality) {
        const shot = await this._capture('CaptureWindow', sender, token, windowId, includeCursor, scale, quality);
        return shot.ok ? captureReply(shot.windowId, shot.jpeg) : shot;
    }

    /** Captures the focused window; with a non-zero windowId only if it is that window. */
    async _capture(method, sender, token, windowId, includeCursor, scale, quality) {
        const win = global.display.focus_window;
        const plan = capturePlan({
            authorized: this._authorized(method, sender, token),
            scale, quality, windowId,
            focusWindow: win,
            focusWindowId: win?.get_id() ?? null,
            wmClass: win?.get_wm_class() ?? null,
            hiddenApps: this._settings.get_strv('hidden-apps'),
            locked: this._locked || this._lockedNow(),
        });
        if (!plan.ok)
            return plan;
        try {
            const started = GLib.get_monotonic_time();
            const capturedId = win.get_id();
            const jpeg = await captureWindowJpeg(win, {includeCursor, scalePercent: scale, quality});
            console.log(captureLogLine(jpeg.length, GLib.get_monotonic_time() - started));
            return {ok: true, jpeg, windowId: capturedId};
        } catch (e) {
            console.warn(`WorkLens: capture failed: ${e.message}`);
            return CAPTURE_FAILED;
        }
    }

    async _pickWindow(sender, token) {
        const decision = pickDecision({
            authorized: this._authorized('PickWindow', sender, token),
            locked: this._locked || this._lockedNow(),
        });
        if (!decision.ok)
            return decision;
        const result = await this._picker.pick();
        // Disabled while waiting: still report the pick, but there is nothing to write to.
        if (result.ok && this._settings) {
            const {list, changed} = addHiddenApp(this._settings.get_strv('hidden-apps'), result.value);
            if (changed)
                this._settings.set_strv('hidden-apps', list);
        }
        return result;
    }

    _setStatus(sender, token, state, label) {
        const decision = statusDecision({authorized: this._authorized('SetStatus', sender, token), state});
        if (decision.ok)
            this._indicator?.setStatus(state, label);
        return decision;
    }

    _currentSettings() {
        return {
            hiddenApps: this._settings.get_strv('hidden-apps'),
            idleThresholdMinutes: this._settings.get_uint('idle-threshold-minutes'),
        };
    }

    _getSettings(sender, token) {
        const decision = settingsDecision({authorized: this._authorized('GetSettings', sender, token)});
        if (!decision.ok)
            return decision;
        return {ok: true, value: JSON.stringify(this._currentSettings())};
    }

    /**
     * Writes to GSettings; the `changed::` handlers connected in enable()
     * re-evaluate hidden-ness and re-arm the idle watch, so a change is live
     * at once, with no restart.
     */
    _setSettings(sender, token, json) {
        const decision = settingsDecision({authorized: this._authorized('SetSettings', sender, token)});
        if (!decision.ok)
            return decision;
        const patch = settingsPatch(this._currentSettings(), json);
        if (!patch.ok)
            return patch;
        if (patch.hiddenApps !== undefined)
            this._settings.set_strv('hidden-apps', patch.hiddenApps);
        if (patch.idleThresholdMinutes !== undefined)
            this._settings.set_uint('idle-threshold-minutes', patch.idleThresholdMinutes);
        return {ok: true, value: true};
    }

    _nameVanished(name) {
        if (this._pairing.release(name))
            this._indicator?.setStatus(DEFAULT_STATUS.state, DEFAULT_STATUS.label);
    }

    // --- Focus ---------------------------------------------------------------

    _trackFocusWindow() {
        this._untrackFocusWindow();
        const win = global.display.focus_window;
        if (win) {
            this._focusWindow = win;
            this._focusWindowIds = [
                // Title changes (tab switches) are debounced, trailing edge.
                win.connect('notify::title', () => this._scheduleTitleEmit()),
                // A class appearing late changes hidden-ness: emit at once.
                win.connect('notify::wm-class', () => this._emitFocus()),
                win.connect('unmanaging', () => this._untrackFocusWindow()),
            ];
        }
        // Focus switches emit immediately.
        this._emitFocus();
    }

    _untrackFocusWindow() {
        this._cancelTitleEmit();
        for (const id of this._focusWindowIds)
            this._focusWindow.disconnect(id);
        this._focusWindowIds = [];
        this._focusWindow = null;
    }

    _scheduleTitleEmit() {
        this._cancelTitleEmit();
        this._titleTimeoutId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, TITLE_DEBOUNCE_MS, () => {
            this._titleTimeoutId = 0;
            this._emitFocus();
            return GLib.SOURCE_REMOVE;
        });
    }

    _cancelTitleEmit() {
        if (this._titleTimeoutId) {
            GLib.source_remove(this._titleTimeoutId);
            this._titleTimeoutId = 0;
        }
    }

    _emitFocus() {
        // Nothing to send while unbound; Pair re-announces focus.
        if (!this._pairing?.signalDestination())
            return;
        const win = global.display.focus_window;
        const json = focusPayload({
            hasFocus: Boolean(win),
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
        this._emit('FocusChanged', json);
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
        this._emit(signal);
        // Extension UI must not be reachable on the lock screen.
        if (locked)
            this._indicator.menu.close();
        this._indicator.visible = !locked;
        if (signal === 'Locked') {
            // An in-flight pick must not complete on the lock screen.
            this._picker.cancel();
            this._cancelTitleEmit();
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
        this._emit(signal);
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
