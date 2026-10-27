// Top-bar indicator. What it shows is lib/policy.js trayModel; menu items only
// report MENU_ACTIONS back through `onAction`.
import Gio from 'gi://Gio';
import GObject from 'gi://GObject';
import St from 'gi://St';
import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';

import {trayModel, DEFAULT_STATUS} from './policy.js';

export const WorkLensIndicator = GObject.registerClass(
class WorkLensIndicator extends PanelMenu.Button {
    /**
     * @param {Gio.File} iconsDir the extension's icons/ directory
     * @param {(action: string) => void} onAction receives a MENU_ACTIONS value
     */
    _init(iconsDir, onAction) {
        super._init(0.0, 'WorkLens', false);
        this._iconsDir = iconsDir;

        this._icon = new St.Icon({style_class: 'system-status-icon'});
        this.add_child(this._icon);

        this._labelItem = new PopupMenu.PopupMenuItem('');
        this._labelItem.setSensitive(false);
        this.menu.addMenuItem(this._labelItem);
        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
        this._pauseItem = this.menu.addAction('Pause', () => onAction('pause_resume'));
        this.menu.addAction('Stop & Summarize', () => onAction('stop_summarize'));
        this.menu.addAction('Open WorkLens', () => onAction('open'));
        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
        this.menu.addAction('Quit', () => onAction('quit'));

        this.setStatus(DEFAULT_STATUS.state, DEFAULT_STATUS.label);
    }

    setStatus(state, label) {
        const model = trayModel(state, label);
        // ASSUMPTION: St recolours a Gio.FileIcon whose file name ends in -symbolic.svg.
        this._icon.gicon = new Gio.FileIcon({file: this._iconsDir.get_child(`${model.iconName}.svg`)});
        this._labelItem.label.text = model.label;
        this._pauseItem.label.text = model.pauseLabel;
    }
});
