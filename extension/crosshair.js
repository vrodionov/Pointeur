// The Squarelight crosshair: shown while aiming the first corner of a selection, and
// left at that corner (the anchor) until the selection is drawn. It is the cursor
// theme's own crosshair (the one the mouse selection shows), drawn by Pointeur: while
// the presenter points the real cursor is hidden, and slideshows hide it too.
// See docs/ARCHITECTURE.md §8. SPDX-License-Identifier: Apache-2.0

import Clutter from 'gi://Clutter';
import Cogl from 'gi://Cogl';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import St from 'gi://St';

import * as Main from 'resource:///org/gnome/shell/ui/main.js';

const CURSOR_NAME = 'crosshair';
const XCURSOR_IMAGE = 0xfffd0002;

/** The cursor file `name` of `theme` (or its usual fallbacks), or null. */
function findCursor(theme, name) {
    const dirs = [
        GLib.build_filenamev([GLib.get_home_dir(), '.icons']),
        GLib.build_filenamev([GLib.get_user_data_dir(), 'icons']),
        ...GLib.get_system_data_dirs().map(d => GLib.build_filenamev([d, 'icons'])),
    ];
    for (const t of [theme, 'Adwaita', 'default']) {
        for (const dir of dirs) {
            const path = GLib.build_filenamev([dir, t, 'cursors', name]);
            if (GLib.file_test(path, GLib.FileTest.EXISTS))
                return path;
        }
    }
    return null;
}

/**
 * Reads the image nearest `wanted` pixels (the smallest at least that big, else the
 * largest) from an Xcursor file: {size, width, height, xhot, yhot, pixels}. Pixels are
 * premultiplied ARGB words, little-endian: BGRA bytes.
 */
function readXcursor(path, wanted) {
    const [, data] = GLib.file_get_contents(path);
    const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
    if (String.fromCharCode(...data.slice(0, 4)) !== 'Xcur')
        throw new Error(`${path}: not an Xcursor file`);
    const count = view.getUint32(12, true);
    const images = [];
    for (let i = 0; i < count; i++) {
        const entry = 16 + i * 12;
        if (view.getUint32(entry, true) === XCURSOR_IMAGE)
            images.push({size: view.getUint32(entry + 4, true), pos: view.getUint32(entry + 8, true)});
    }
    if (!images.length)
        throw new Error(`${path}: no images`);
    images.sort((a, b) => a.size - b.size);
    const {size, pos} = images.find(im => im.size >= wanted) ?? images[images.length - 1];
    const [width, height, xhot, yhot] = [16, 20, 24, 28].map(o => view.getUint32(pos + o, true));
    const start = pos + 36;
    return {size, width, height, xhot, yhot, pixels: data.slice(start, start + width * height * 4)};
}

export class Crosshair {
    constructor() {
        this._interface = new Gio.Settings({schema_id: 'org.gnome.desktop.interface'});
        this._hot = [0, 0];
        this._actor = new Clutter.Actor({
            name: 'pointeurCrosshair',
            reactive: false,
            visible: false,
        });
        Main.layoutManager.addTopChrome(this._actor);
        this._load();
        this._interface.connectObject(
            'changed::cursor-theme', () => this._load(),
            'changed::cursor-size', () => this._load(),
            this);
    }

    get visible() {
        return this._actor.visible;
    }

    /** Puts its hotspot at (x, y), stage coordinates. */
    moveTo(x, y) {
        this._actor.set_position(Math.round(x - this._hot[0]), Math.round(y - this._hot[1]));
    }

    show() {
        this._actor.show();
        this._actor.get_parent()?.set_child_above_sibling(this._actor, null);
    }

    hide() {
        this._actor.hide();
    }

    destroy() {
        this._interface.disconnectObject(this);
        Main.layoutManager.removeChrome(this._actor);
        this._actor.destroy();
    }

    // The theme's crosshair at the cursor size, sharp on the most scaled monitor.
    _load() {
        const size = this._interface.get_int('cursor-size') || 24;
        const scale = Math.max(1, ...Main.layoutManager.monitors.map(m => m.geometry_scale ?? 1));
        try {
            const path = findCursor(this._interface.get_string('cursor-theme'), CURSOR_NAME);
            if (!path)
                throw new Error(`no "${CURSOR_NAME}" cursor in the cursor theme`);
            const image = readXcursor(path, Math.ceil(size * scale));
            const content = St.ImageContent.new_with_preferred_size(image.width, image.height);
            content.set_bytes(
                global.stage.context.get_backend().get_cogl_context(),
                new GLib.Bytes(image.pixels),
                Cogl.PixelFormat.BGRA_8888_PRE,
                image.width, image.height, image.width * 4);
            // Logical size: the theme's nominal size maps to `size`.
            const k = size / image.size;
            this._actor.destroy_all_children();
            this._actor.set_content(content);
            this._actor.set_size(image.width * k, image.height * k);
            this._hot = [image.xhot * k, image.yhot * k];
        } catch (e) {
            console.warn(`Pointeur: can't load the crosshair cursor: ${e.message}`);
            // A plain white cross with a dark outline instead.
            this._actor.set_content(null);
            this._actor.destroy_all_children();
            this._actor.set_size(size, size);
            const style = 'background-color: white; border: 1px solid rgba(0, 0, 0, 0.85);';
            const t = 4, c = Math.round(size / 2) - t / 2;
            this._actor.add_child(new St.Widget({style, x: c, y: 0, width: t, height: size}));
            this._actor.add_child(new St.Widget({style, x: 0, y: c, width: size, height: t}));
            this._hot = [size / 2, size / 2];
        }
    }
}
