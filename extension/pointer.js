// The pointer on screen: turns what happens (pointeurd's state, presses, the mouse,
// keys, settings, monitors) into events for pointing.js, and makes the screen match
// pointing.js's view of the resulting state. All drawing, the cursor, focus and grabs
// are set here, in one place (_render), from the view: nothing else changes them.
// See docs/ARCHITECTURE.md §8. SPDX-License-Identifier: Apache-2.0

import Clutter from 'gi://Clutter';
import GLib from 'gi://GLib';
import Shell from 'gi://Shell';
import St from 'gi://St';

import * as Main from 'resource:///org/gnome/shell/ui/main.js';

import {Crosshair} from './crosshair.js';
import {Laser} from './laser.js';
import {Magnifier} from './magnifier.js';
import {ACTIVITY_GRACE, initialState, reduce, view} from './pointing.js';
import {Shade} from './shade.js';

const now = () => GLib.get_monotonic_time() / 1000;

export class Pointer {
    /** @param {Gio.Settings} settings */
    constructor(settings) {
        this._settings = settings;
        this._state = initialState();
        this._view = view(this._state, []);
        this._cursorTracker = global.backend.get_cursor_tracker();
        this._seat = global.stage.get_context().get_backend().get_default_seat();
        this._idleMonitor = global.backend.get_core_idle_monitor();
        // What is currently applied (see _render).
        this._applied = {cursorHidden: false, keepFocus: false, unredirect: false, layers: ''};
        this._followId = 0;
        this._activeWatchId = 0;
        this._activityTimerId = 0;
        this._grab = null;
        // Moving the cursor for the presenter: the fractions of a pixel carried over.
        this._remainder = [0, 0];
        /** pointeurd should switch the pointer off (Esc on a pointer shown by hand). */
        this.onSwitchOff = null;
        /** The cancel key (Esc) is wanted or not anymore. */
        this.onEscBoundChanged = null;

        // Created bottom to top: the magnifier under the shade, the dot and crosshair on top.
        this._magnifier = new Magnifier();
        this._shade = new Shade(settings);
        this._laser = new Laser();
        this._crosshair = new Crosshair();

        Main.layoutManager.connectObject('monitors-changed', () => {
            this._shade.rebuild();
            this._dispatch({type: 'monitors'});
        }, this);
        settings.connectObject('changed', () => this._readSettings(), this);
        this._readSettings();
    }

    // Events -----------------------------------------------------------------------------

    /** pointeurd's SpotState: 'off', 'pointing' or 'manual'. */
    setSpot(spot) {
        this._dispatch({type: 'spot', spot});
    }

    /** A presenter button press (pointeurd's Press signal). */
    press() {
        this._dispatch({type: 'press'});
    }

    /** The presenter is gone (unplugged, connection change, asleep), or pointeurd is. */
    lost() {
        this._dispatch({type: 'lost'});
    }

    /** The cancel key. */
    escape() {
        this._dispatch({type: 'escape'});
    }

    /**
     * Moves the cursor by (dx, dy) logical pixels: the presenter's motion while it
     * points, when Pointeur moves the cursor (pointeurd's Motion signal). The cursor
     * stays on the monitors: a step that would leave them stops at the edge of the
     * monitor the cursor is on.
     */
    moveBy(dx, dy) {
        const [px, py] = global.get_pointer();
        let x = px + this._remainder[0] + dx, y = py + this._remainder[1] + dy;
        const monitors = this._shade.monitors;
        const inside = m => x >= m.x && x < m.x + m.width && y >= m.y && y < m.y + m.height;
        if (monitors.length && !monitors.some(inside)) {
            const m = monitors.find(n => px >= n.x && px < n.x + n.width &&
                py >= n.y && py < n.y + n.height) ?? monitors[0];
            x = Math.min(Math.max(x, m.x), m.x + m.width - 1);
            y = Math.min(Math.max(y, m.y), m.y + m.height - 1);
        }
        const nx = Math.round(x), ny = Math.round(y);
        this._remainder = [x - nx, y - ny];
        if (nx !== px || ny !== py)
            this._seat.warp_pointer(nx, ny);
    }

    /** Whether the cancel key (Esc) should be bound. */
    get escBound() {
        return this._view.escBound;
    }

    status() {
        const v = this._view;
        return {
            spot: this._state.spot,
            visible: this._state.spot !== 'off',
            manual: this._state.spot === 'manual',
            mode: this._state.mode,
            selection: this._state.sel,
            anchor: this._state.anchor,
            rect: v.shade?.half ? v.shade : null,
            cursorHiddenByUs: this._applied.cursorHidden,
            focusKept: this._applied.keepFocus,
            unredirectDisabled: this._applied.unredirect,
            crosshairVisible: this._crosshair.visible,
            shadeVisible: this._shade.visible,
            magnifierVisible: this._magnifier.visible,
            laserVisible: this._laser.visible,
            grab: Boolean(this._grab),
            pointerVisible: this._cursorTracker.get_pointer_visible(),
            cursor: global.get_pointer().slice(0, 2),
        };
    }

    destroy() {
        this._dispatch({type: 'spot', spot: 'off'});
        this._dispatch({type: 'lost'});
        Main.layoutManager.disconnectObject(this);
        this._settings.disconnectObject(this);
        this._magnifier.destroy();
        this._shade.destroy();
        this._laser.destroy();
        this._crosshair.destroy();
    }

    _readSettings() {
        const s = this._settings;
        this._laser.configure(s.get_int('laser-size'), s.get_string('laser-color'),
            s.get_boolean('laser-glow'));
        this._zoom = {factor: s.get_double('magnifier-factor'), sharpen: s.get_boolean('magnifier-sharpen')};
        const mode = s.get_string('mode');
        this._dispatch({
            type: 'settings',
            mode: ['magnifier', 'laser', 'squarelight'].includes(mode) ? mode : 'spotlight',
            dragSelect: s.get_string('squarelight-selection') === 'drag',
            hideCursor: s.get_boolean('hide-cursor'),
        });
    }

    _dispatch(event) {
        const [coords] = this._cursorTracker.get_pointer();
        const {state, requests} = reduce(this._state, {pointer: [coords.x, coords.y], ...event}, now());
        this._state = state;
        this._render();
        if (requests.includes('spotOff'))
            this.onSwitchOff?.();
    }

    // Making the screen match the view ---------------------------------------------------

    _render() {
        const was = this._view;
        const v = view(this._state, this._shade.monitors);
        this._view = v;
        const pointer = this._state.pointer;

        // The windows keep the pointer before the cursor hides, and lose it only after
        // it shows again (hiding it otherwise takes the pointer from them).
        if (v.keepFocus)
            this._setKeepFocus(true);
        this._setCursorHidden(v.cursorHidden);
        if (!v.keepFocus)
            this._setKeepFocus(false);
        this._setUnredirect(v.unredirect);
        this._setFollow(v.follow || v.grab);
        this._setGrab(v.grab);
        this._setWatchActivity(v.watchActivity);

        if (v.shade)
            this._shade.show(v.shade.monitor, v.shade.center, v.shade.half);
        else
            this._shade.hide();
        if (v.magnifier && v.shade) {
            this._magnifier.show();
            this._magnifier.update(...pointer, this._shade.radius(v.shade.monitor),
                this._zoom.factor, this._zoom.sharpen);
        } else {
            this._magnifier.hide();
        }
        if (v.laser) {
            this._laser.update(...pointer);
            this._laser.show();
        } else {
            this._laser.hide();
        }
        if (v.crosshair) {
            this._crosshair.moveTo(...v.crosshair);
            this._crosshair.show();
        } else {
            this._crosshair.hide();
        }
        // Stacking, bottom to top: magnifier, shade, dot and crosshair. Redone when the
        // set of layers shown changes.
        const layers = [v.magnifier, v.shade?.monitor ?? -1, v.laser, Boolean(v.crosshair)].join();
        if (layers !== this._applied.layers) {
            this._applied.layers = layers;
            if (v.magnifier)
                this._magnifier.raise();
            this._shade.raise();
            if (v.laser)
                this._laser.show();
            if (v.crosshair)
                this._crosshair.show();
        }

        if (v.escBound !== was.escBound)
            this.onEscBoundChanged?.(v.escBound);
    }

    // Each of these changes only what differs: Mutter's inhibit calls are counted and
    // must stay balanced.

    _setCursorHidden(hidden) {
        if (hidden === this._applied.cursorHidden)
            return;
        if (hidden)
            this._cursorTracker.inhibit_cursor_visibility();
        else
            this._cursorTracker.uninhibit_cursor_visibility();
        this._applied.cursorHidden = hidden;
    }

    // Hiding the cursor also takes the pointer from the windows (no clicks, scrolling or
    // hover reach apps): wanted while the presenter points, not by hand (GNOME's
    // magnifier keeps it the same way).
    _setKeepFocus(keep) {
        if (keep === this._applied.keepFocus)
            return;
        if (keep)
            this._seat.inhibit_unfocus();
        else
            this._seat.uninhibit_unfocus();
        this._applied.keepFocus = keep;
    }

    // Shown over fullscreen windows (slideshows) too.
    _setUnredirect(disabled) {
        if (disabled === this._applied.unredirect)
            return;
        if (disabled)
            global.compositor.disable_unredirect();
        else
            global.compositor.enable_unredirect();
        this._applied.unredirect = disabled;
    }

    _setFollow(on) {
        if (on && !this._followId) {
            this._followId = this._cursorTracker.connect('position-invalidated',
                () => this._dispatch({type: 'pointer'}));
        } else if (!on && this._followId) {
            this._cursorTracker.disconnect(this._followId);
            this._followId = 0;
        }
    }

    // Drawing a region with the mouse: Pointeur holds the mouse meanwhile, as GNOME's
    // screenshot area selection does, so the app below sees no press or drag.
    _setGrab(on) {
        if (on && !this._grab) {
            const actor = new St.Widget({
                name: 'pointeurRegionGrab',
                reactive: true,
                can_focus: true,
                x: 0,
                y: 0,
                width: global.stage.width,
                height: global.stage.height,
            });
            Main.layoutManager.addTopChrome(actor);
            const grab = Main.pushModal(actor, {actionMode: Shell.ActionMode.POPUP});
            this._grab = {grab, actor};
            const primary = event => event.get_button() === Clutter.BUTTON_PRIMARY;
            actor.connect('button-press-event', (_a, event) => {
                if (primary(event))
                    this._dispatch({type: 'mouseDown', pointer: event.get_coords()});
                return Clutter.EVENT_STOP;
            });
            actor.connect('button-release-event', (_a, event) => {
                if (primary(event))
                    this._dispatch({type: 'mouseUp', pointer: event.get_coords()});
                return Clutter.EVENT_STOP;
            });
            actor.connect('key-press-event', (_a, event) => {
                if (event.get_key_symbol() === Clutter.KEY_Escape)
                    this._dispatch({type: 'escape'});
                return Clutter.EVENT_STOP;
            });
        } else if (!on && this._grab) {
            const {grab, actor} = this._grab;
            this._grab = null;
            Main.popModal(grab);
            Main.layoutManager.removeChrome(actor);
            actor.destroy();
        }
    }

    // While an anchor or region stays, any input cancels it. Mutter's idle monitor sees
    // every device (the shell's event hooks don't see pointer input going to windows).
    // Reported ACTIVITY_GRACE late: a hold starting by then was the presenter's motion.
    _setWatchActivity(on) {
        if (on && !this._activeWatchId && !this._activityTimerId) {
            this._activeWatchId = this._idleMonitor.add_user_active_watch(() => {
                this._activeWatchId = 0;
                const at = now();
                this._activityTimerId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, ACTIVITY_GRACE, () => {
                    this._activityTimerId = 0;
                    this._dispatch({type: 'activity', at});
                    return GLib.SOURCE_REMOVE;
                });
            });
        } else if (!on) {
            if (this._activeWatchId)
                this._idleMonitor.remove_watch(this._activeWatchId);
            this._activeWatchId = 0;
            if (this._activityTimerId)
                GLib.source_remove(this._activityTimerId);
            this._activityTimerId = 0;
        }
    }
}
