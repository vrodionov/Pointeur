// Pointeur GNOME Shell extension: shows the pointer while pointeurd says so. This file
// connects pointeurd (D-Bus) and the cancel key to the pointer (pointer.js), which
// decides everything on screen. See docs/ARCHITECTURE.md §6 and §8.
// SPDX-License-Identifier: Apache-2.0

import Gio from 'gi://Gio';
import Meta from 'gi://Meta';
import Shell from 'gi://Shell';

import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import {Extension, gettext as _} from 'resource:///org/gnome/shell/extensions/extension.js';

import {Pointer} from './pointer.js';

const API_VERSION = 3;

const DAEMON_NAME = 'net.sevenportals.Pointeur';
const DAEMON_PATH = '/net/sevenportals/Pointeur';
const DaemonProxy = Gio.DBusProxy.makeProxyWrapper(`
<node>
  <interface name="net.sevenportals.Pointeur1">
    <property name="ApiVersion" type="u" access="read"/>
    <property name="SpotState" type="s" access="read"/>
    <method name="SetSpotActive"><arg type="b" name="active" direction="in"/></method>
    <signal name="Press"><arg type="s" name="button"/></signal>
    <signal name="PresenterLost"/>
    <signal name="Motion"><arg type="d" name="dx"/><arg type="d" name="dy"/></signal>
  </interface>
</node>`);

const CANCEL_KEY = 'cancel-spot-shortcut';
const ICON_NAME = 'net.sevenportals.Pointeur-symbolic';

const SHELL_NAME = 'net.sevenportals.Pointeur.Shell';
const SHELL_PATH = '/net/sevenportals/Pointeur/Shell';
const SHELL_IFACE = `
<node>
  <interface name="net.sevenportals.Pointeur.Shell1">
    <property name="ApiVersion" type="u" access="read"/>
    <method name="DebugStatus"><arg type="s" name="json" direction="out"/></method>
  </interface>
</node>`;

export default class PointeurExtension extends Extension {
    enable() {
        this._settings = this.getSettings();
        this._pointer = new Pointer(this._settings);
        this._pointer.onSwitchOff = () => this._proxy?.SetSpotActiveRemote(false, () => {});
        this._pointer.onEscBoundChanged = bound => this._setCancelShortcut(bound);
        this._spot = 'off';
        this._cancelBound = false;
        this._cancellable = new Gio.Cancellable();

        // Tell pointeurd we're here, and which API we speak.
        this._shellObject = Gio.DBusExportedObject.wrapJSObject(SHELL_IFACE, {
            ApiVersion: API_VERSION,
            DebugStatus: () => JSON.stringify({
                daemon: this._proxy?.g_name_owner ?? null,
                daemonApiVersion: this._proxy?.ApiVersion ?? null,
                spot: this._pointer.status(),
            }),
        });
        this._shellObject.export(Gio.DBus.session, SHELL_PATH);
        this._shellNameId = Gio.bus_own_name_on_connection(
            Gio.DBus.session, SHELL_NAME, Gio.BusNameOwnerFlags.NONE, null, null);

        // Follow the daemon. The proxy tracks the name's owner, so pointeurd may start,
        // stop and restart at any time.
        new DaemonProxy(Gio.DBus.session, DAEMON_NAME, DAEMON_PATH, (proxy, error) => {
            if (error) {
                if (!error.matches(Gio.IOErrorEnum, Gio.IOErrorEnum.CANCELLED))
                    console.error(`Pointeur: can't watch ${DAEMON_NAME}: ${error.message}`);
                return;
            }
            this._proxy = proxy;
            this._pressId = proxy.connectSignal('Press', () => this._pointer?.press());
            this._lostId = proxy.connectSignal('PresenterLost', () => this._pointer?.lost());
            // While the presenter points, Pointeur may move the cursor (pointeurd sends
            // the movement; docs/ARCHITECTURE.md §4).
            this._motionId = proxy.connectSignal('Motion',
                (_proxy, _sender, [dx, dy]) => this._pointer?.moveBy(dx, dy));
            proxy.connectObject(
                'g-properties-changed', () => this._sync(),
                'notify::g-name-owner', () => this._sync(),
                this);
            this._sync();
        }, this._cancellable, Gio.DBusProxyFlags.DO_NOT_AUTO_START);
    }

    disable() {
        this._setCancelShortcut(false);
        this._cancellable?.cancel();
        this._cancellable = null;
        for (const id of [this._pressId, this._lostId, this._motionId]) {
            if (id)
                this._proxy?.disconnectSignal(id);
        }
        this._pressId = this._lostId = this._motionId = 0;
        this._proxy?.disconnectObject(this);
        this._proxy = null;
        if (this._shellNameId) {
            Gio.bus_unown_name(this._shellNameId);
            this._shellNameId = 0;
        }
        this._shellObject?.unexport();
        this._shellObject = null;
        this._pointer?.destroy();
        this._pointer = null;
        this._settings = null;
        this._warnedVersion = undefined;
    }

    _sync() {
        const proxy = this._proxy;
        let spot = 'off';
        if (!proxy?.g_name_owner) {
            // pointeurd is gone: never leave anything on screen.
            this._pointer.lost();
        } else if (proxy.ApiVersion !== API_VERSION) {
            const version = proxy.ApiVersion;
            if (this._warnedVersion !== version) {
                console.warn(`Pointeur: pointeurd speaks API ${version}, this extension ${API_VERSION}; ` +
                    'log out and back in after an update');
                this._warnedVersion = version;
            }
            this._pointer.lost();
        } else {
            // "off", "pointing" (the presenter) or "manual" (by hand).
            spot = proxy.SpotState ?? 'off';
        }
        this._pointer.setSpot(spot);
        if (spot === 'manual' && this._spot !== 'manual')
            this._showCancelHint();
        this._spot = spot;
    }

    _showCancelHint() {
        const key = (this._settings.get_strv(CANCEL_KEY)[0] ?? 'Escape')
            .replace(/^Escape$/, 'Esc');
        Main.osdWindowManager.showAll(Gio.ThemedIcon.new(ICON_NAME),
            // Translators: {key} is the key's name, e.g. Esc.
            _('Press {key} to turn off the pointer').replace('{key}', key));
    }

    // A pointer switched on by hand has no timeout, and the user may not hold the
    // remote; a Squarelight selection stays between presses. The cancel key is grabbed
    // only while the pointer wants it (pointer.escBound), so it works normally otherwise.
    _setCancelShortcut(active) {
        if (active === this._cancelBound)
            return;
        if (active) {
            Main.wm.addKeybinding(CANCEL_KEY, this._settings,
                Meta.KeyBindingFlags.IGNORE_AUTOREPEAT,
                Shell.ActionMode.NORMAL | Shell.ActionMode.OVERVIEW | Shell.ActionMode.POPUP,
                () => this._pointer?.escape());
        } else {
            Main.wm.removeKeybinding(CANCEL_KEY);
        }
        this._cancelBound = active;
    }
}
