// The magnifier: a live, enlarged copy of the windows around the cursor, shown through
// the spot. See docs/ARCHITECTURE.md §8. SPDX-License-Identifier: Apache-2.0
//
// One small actor (the size of the spot) follows the cursor. It holds a Clutter.Clone of
// global.window_group (the windows only: never the spotlight itself or the top bar),
// scaled up around the cursor, and a shader cuts it to a circle. The spotlight's shade
// and ring are drawn above it, so the zoom shows through the hole. Keeping the actor
// spot-sized means the GPU redraws only that square per frame.

import Clutter from 'gi://Clutter';

import * as Main from 'resource:///org/gnome/shell/ui/main.js';

import {shaderEffect} from './shader.js';

// Samples the lens texture (as GNOME Shell's ui/messageList.js does), optionally
// sharpens it, and keeps only the disc. Colors are premultiplied.
//
// Sharpening: an unsharp mask (the pixel minus its 4 neighbors) at a distance of
// u_texel, i.e. as many physical pixels as the zoom factor, since enlarging softens
// edges over about that width. Tuned on captured lens images at 2x: strength 0.35
// visibly crisper text without halos (docs/ARCHITECTURE.md §8).
const MASK_DECLARATIONS = `
uniform sampler2D tex;
uniform vec2 u_size;
uniform float u_radius;
uniform vec2 u_texel;
uniform float u_sharpen;
`;
const MASK_CODE = `
vec2 uv = cogl_tex_coord_in[0].xy;
vec4 c = texture2D(tex, uv);
if (u_sharpen > 0.0) {
  vec4 n = texture2D(tex, uv + vec2(u_texel.x, 0.0)) + texture2D(tex, uv - vec2(u_texel.x, 0.0))
         + texture2D(tex, uv + vec2(0.0, u_texel.y)) + texture2D(tex, uv - vec2(0.0, u_texel.y));
  vec4 s = c + u_sharpen * (4.0 * c - n);
  c = vec4(clamp(s.rgb, 0.0, c.a), c.a);
}
float d = distance(uv * u_size, u_size * 0.5);
cogl_color_out = c * cogl_color_in * (1.0 - smoothstep(u_radius - 1.5, u_radius, d));
`;
const SHARPEN_STRENGTH = 0.35;

const MaskEffect = shaderEffect('MagnifierMask', MASK_DECLARATIONS, MASK_CODE);

export class Magnifier {
    constructor() {
        this._box = new Clutter.Actor({
            name: 'pointeurMagnifier',
            reactive: false,
            visible: false,
            // Essential: the enlarged clone is far bigger than the box. Unclipped, it is
            // painted over the whole screen, and the mask's off-screen buffer is sized to
            // it instead of the box (seen at 1.67x scaling: everything enlarged, the
            // lens showing the normal view).
            clip_to_allocation: true,
        });
        this._clone = new Clutter.Clone({source: global.window_group, reactive: false});
        this._box.add_child(this._clone);
        this._effect = new MaskEffect({name: 'pointeur-magnifier-mask'});
        this._box.add_effect(this._effect);
        Main.layoutManager.addTopChrome(this._box);
    }

    get actor() {
        return this._box;
    }

    get visible() {
        return this._box.visible;
    }

    /**
     * Centers the magnifier on the cursor.
     *
     * @param {number} x - cursor, stage coordinates
     * @param {number} y - cursor, stage coordinates
     * @param {number} radius - spot radius, logical pixels
     * @param {number} factor - magnification, e.g. 2 for 2×
     * @param {boolean} sharpen - apply the sharpening filter
     */
    update(x, y, radius, factor, sharpen) {
        const size = Math.ceil(radius * 2);
        this._box.set_position(Math.round(x - radius), Math.round(y - radius));
        this._box.set_size(size, size);
        // A point p of the stage lands at (offset + factor * p) inside the box; the
        // cursor must land in the middle: offset = radius - factor * cursor.
        this._clone.set_scale(factor, factor);
        this._clone.set_position(radius - factor * x, radius - factor * y);
        this._effect.setUniform('u_size', 2, [size, size]);
        this._effect.setUniform('u_radius', 1, [radius]);
        // The lens is rendered at physical resolution: one texel = 1/(size * scale).
        const texel = factor / (size * (this._box.get_resource_scale() || 1));
        this._effect.setUniform('u_texel', 2, [texel, texel]);
        this._effect.setUniform('u_sharpen', 1, [sharpen ? SHARPEN_STRENGTH : 0]);
        this._effect.queue_repaint();
    }

    show() {
        this._box.show();
    }

    hide() {
        this._box.hide();
    }

    /** Puts the magnifier at the top of its layer; the caller raises the shade above it. */
    raise() {
        this._box.get_parent()?.set_child_above_sibling(this._box, null);
    }

    destroy() {
        Main.layoutManager.removeChrome(this._box);
        this._box.destroy();
    }
}
