// The shade: the screen dimmed around a hole (a disc, or a rectangle for Squarelight),
// with an optional border. One full-monitor actor per monitor, drawn with a fragment
// shader; only one is shown at a time. It reads its own look from the settings
// (<mode>-size, -dimming, -border...) and puts the hole where pointer.js says.
// See docs/ARCHITECTURE.md §8. SPDX-License-Identifier: Apache-2.0

import St from 'gi://St';

import * as Main from 'resource:///org/gnome/shell/ui/main.js';

import {shaderEffect} from './shader.js';

// Cogl fragment snippet, as in GNOME Shell's ui/lightbox.js. Colors are premultiplied.
const DECLARATIONS = `
uniform vec2 u_size;
uniform vec2 u_center;
uniform float u_radius;
uniform vec2 u_half;
uniform float u_rect;
uniform vec4 u_shade;
uniform vec4 u_border;
uniform float u_border_width;
`;
const CODE = `
vec2 p = cogl_tex_coord_in[0].xy * u_size;
// Signed distance to the hole's edge (negative inside): a disc of u_radius, or a
// rectangle of half-size u_half (Squarelight).
float d;
if (u_rect > 0.5) {
  vec2 q = abs(p - u_center) - u_half;
  d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0);
} else {
  d = distance(p, u_center) - u_radius;
}
vec4 color = u_shade * smoothstep(-1.0, 1.0, d);
if (u_border_width > 0.0) {
  float half_w = u_border_width * 0.5;
  float ring = 1.0 - smoothstep(half_w - 1.0, half_w + 1.0, abs(d - half_w));
  color = mix(color, u_border, ring);
}
cogl_color_out = color;
`;

const ShadeEffect = shaderEffect('Shade', DECLARATIONS, CODE);

/** '#rrggbb' → [r, g, b] in 0..1; `fallback` on bad input. */
export function parseColor(text, fallback) {
    const m = /^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i.exec(text ?? '');
    return m ? m.slice(1).map(h => parseInt(h, 16) / 255) : fallback;
}

/** 'w:h' → w / h; 16:9 on bad input. */
function parseAspect(text) {
    const m = /^(\d+):(\d+)$/.exec(text ?? '');
    return m && Number(m[2]) > 0 ? Number(m[1]) / Number(m[2]) : 16 / 9;
}

function premultiplied([r, g, b], alpha) {
    return [r * alpha, g * alpha, b * alpha, alpha];
}

export class Shade {
    /** @param {Gio.Settings} settings */
    constructor(settings) {
        this._settings = settings;
        this._actors = [];
        this._shown = -1;
        this._look = null;
        this.rebuild();
        settings.connectObject('changed', () => this._applyLook(), this);
    }

    /** Monitor geometries, by index: [{x, y, width, height}]. */
    get monitors() {
        return this._actors.map(({monitor: {x, y, width, height}}) => ({x, y, width, height}));
    }

    get visible() {
        return this._shown >= 0;
    }

    /** One actor per monitor, after the monitors changed. */
    rebuild() {
        this.hide();
        this._destroyActors();
        for (const monitor of Main.layoutManager.monitors) {
            const actor = new St.Widget({
                name: `pointeurShade${monitor.index}`,
                reactive: false,
                can_focus: false,
                style: 'background-color: black;',
                visible: false,
                x: monitor.x,
                y: monitor.y,
                width: monitor.width,
                height: monitor.height,
            });
            const effect = new ShadeEffect({name: 'pointeur-shade'});
            actor.add_effect(effect);
            effect.setUniform('u_size', 2, [monitor.width, monitor.height]);
            Main.layoutManager.addTopChrome(actor);
            this._actors.push({actor, effect, monitor});
        }
        this._applyLook();
    }

    /** Radius of the disc on monitor `index` (the magnifier's lens matches it). */
    radius(index) {
        const monitor = this._actors[index]?.monitor;
        return monitor ? monitor.height * this._look.size / 2 : 0;
    }

    /**
     * Shows the hole on monitor `index`, centered at `center` (stage coordinates):
     * of the set size, or of half-size `half` ([hx, hy]: a drawn Squarelight region).
     */
    show(index, center, half = null) {
        const entry = this._actors[index];
        if (!entry)
            return;
        if (index !== this._shown) {
            this._actors[this._shown]?.actor.hide();
            entry.actor.show();
            this._shown = index;
        }
        const {effect, monitor} = entry;
        effect.setUniform('u_center', 2, [center[0] - monitor.x, center[1] - monitor.y]);
        effect.setUniform('u_half', 2, half ?? this._halfSize(monitor));
        effect.queue_repaint();
    }

    hide() {
        this._actors[this._shown]?.actor.hide();
        this._shown = -1;
    }

    /** To the top of the chrome (above the magnifier). */
    raise() {
        const actor = this._actors[this._shown]?.actor;
        actor?.get_parent()?.set_child_above_sibling(actor, null);
    }

    destroy() {
        this._settings.disconnectObject(this);
        this._destroyActors();
    }

    _destroyActors() {
        for (const {actor} of this._actors) {
            Main.layoutManager.removeChrome(actor);
            actor.destroy();
        }
        this._actors = [];
        this._shown = -1;
    }

    // Each mode has its own look: <mode>-size, <mode>-dimming, ... The laser has no
    // shade (spotlight keys fill the unused uniforms).
    _applyLook() {
        const s = this._settings;
        const mode = ['magnifier', 'squarelight'].includes(s.get_string('mode'))
            ? s.get_string('mode') : 'spotlight';
        const k = name => `${mode}-${name}`;
        this._look = {
            size: s.get_int(k('size')) / 100,
            aspect: parseAspect(s.get_string('squarelight-aspect')),
            rect: mode === 'squarelight',
        };
        const shade = premultiplied(
            parseColor(s.get_string(k('dimming-color')), [0, 0, 0]), s.get_double(k('dimming')));
        const border = premultiplied(parseColor(s.get_string(k('border-color')), [0.45, 0.82, 0.09]), 1);
        const borderWidth = s.get_boolean(k('border')) ? s.get_int(k('border-width')) : 0;
        for (const {effect, monitor} of this._actors) {
            effect.setUniform('u_radius', 1, [monitor.height * this._look.size / 2]);
            effect.setUniform('u_rect', 1, [this._look.rect ? 1 : 0]);
            effect.setUniform('u_shade', 4, shade);
            effect.setUniform('u_border', 4, border);
            effect.setUniform('u_border_width', 1, [borderWidth]);
            effect.queue_repaint();
        }
    }

    // Squarelight's set size is the width, as a share of the screen width; the height
    // follows from the aspect. (A height-based size would make a 4:1 strip too short to
    // span a table row.)
    _halfSize(monitor) {
        const width = monitor.width * this._look.size;
        return [width / 2, width / this._look.aspect / 2];
    }
}
