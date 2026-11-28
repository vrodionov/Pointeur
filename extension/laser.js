// The laser: a small glowing dot that follows the cursor, like a laser pointer's.
// See docs/ARCHITECTURE.md §8. SPDX-License-Identifier: Apache-2.0
//
// One small actor, drawn by a fragment shader: a hot, nearly white core, the dot in
// the laser's color, and (optionally) a soft halo fading out over a few dot radii.
// Nothing else on screen changes.

import St from 'gi://St';

import * as Main from 'resource:///org/gnome/shell/ui/main.js';

import {shaderEffect} from './shader.js';

// Colors are premultiplied.
const DECLARATIONS = `
uniform vec2 u_size;
uniform float u_radius;
uniform vec3 u_color;
uniform float u_glow;
`;
const CODE = `
float d = distance(cogl_tex_coord_in[0].xy * u_size, u_size * 0.5);
float disc = 1.0 - smoothstep(u_radius - 1.0, u_radius + 0.5, d);
float core = exp(-pow(d / (u_radius * 0.5), 2.0));
float halo = u_glow * 0.6 * exp(-pow(max(d - u_radius * 0.5, 0.0) / (u_radius * 1.1), 1.6));
float a = max(disc, halo);
vec3 c = mix(u_color, vec3(1.0), core * 0.6);
cogl_color_out = vec4(c * a, a);
`;

const DotEffect = shaderEffect('Laser', DECLARATIONS, CODE);

const COLORS = {
    red: [1.0, 0.08, 0.05],
    green: [0.15, 1.0, 0.2],
};
// The halo reaches this many dot radii from the center.
const HALO_RADII = 4;

export class Laser {
    constructor() {
        this._actor = new St.Widget({
            name: 'pointeurLaser',
            reactive: false,
            can_focus: false,
            visible: false,
            style: 'background-color: black;',
        });
        this._effect = new DotEffect({name: 'pointeur-laser'});
        this._actor.add_effect(this._effect);
        Main.layoutManager.addTopChrome(this._actor);
        this._radius = 6;
        this.configure(12, 'red', true);
    }

    get visible() {
        return this._actor.visible;
    }

    /**
     * @param {number} size - dot diameter, logical pixels
     * @param {string} color - 'red' or 'green'
     * @param {boolean} glow - draw the halo
     */
    configure(size, color, glow) {
        this._radius = Math.max(size, 2) / 2;
        const box = Math.ceil(this._radius * HALO_RADII * 2);
        this._actor.set_size(box, box);
        this._effect.setUniform('u_size', 2, [box, box]);
        this._effect.setUniform('u_radius', 1, [this._radius]);
        this._effect.setUniform('u_color', 3, COLORS[color] ?? COLORS.red);
        this._effect.setUniform('u_glow', 1, [glow ? 1 : 0]);
        this._effect.queue_repaint();
    }

    /** Centers the dot on the cursor (stage coordinates). */
    update(x, y) {
        const [w, h] = this._actor.get_size();
        this._actor.set_position(Math.round(x - w / 2), Math.round(y - h / 2));
    }

    show() {
        this._actor.show();
        this._actor.get_parent()?.set_child_above_sibling(this._actor, null);
    }

    hide() {
        this._actor.hide();
    }

    destroy() {
        Main.layoutManager.removeChrome(this._actor);
        this._actor.destroy();
    }
}
