// Fragment-shader effects on both supported GNOME versions. GNOME 51 has
// Clutter.ShaderEffect with a static Cogl snippet; GNOME 50 has Shell.GLSLEffect,
// as its own ui/lightbox.js uses (Shell.GLSLEffect is gone in 51). Each effect class is
// made once, when its module loads.
// See docs/ARCHITECTURE.md §8. SPDX-License-Identifier: Apache-2.0

import Clutter from 'gi://Clutter';
import Cogl from 'gi://Cogl';
import GObject from 'gi://GObject';
import Shell from 'gi://Shell';

/**
 * A Clutter effect class drawing the actor with a fragment shader that replaces the
 * fragment's color. Set uniforms with `setUniform(name, count, values)`.
 *
 * @param {string} name a unique name for the class (its GType: Pointeur<name>Effect)
 * @param {string} declarations GLSL declarations (uniforms)
 * @param {string} code GLSL code that sets cogl_color_out
 */
export function shaderEffect(name, declarations, code) {
    const GTypeName = `Pointeur${name}Effect`;
    if (Shell.GLSLEffect) {
        return GObject.registerClass({GTypeName}, class extends Shell.GLSLEffect {
            vfunc_build_pipeline() {
                this.add_glsl_snippet(Cogl.SnippetHook.FRAGMENT, declarations, code, true);
            }

            setUniform(uniform, count, values) {
                this._locations ??= new Map();
                if (!this._locations.has(uniform))
                    this._locations.set(uniform, this.get_uniform_location(uniform));
                this.set_uniform_float(this._locations.get(uniform), count, values);
            }
        });
    }
    return GObject.registerClass({GTypeName}, class extends Clutter.ShaderEffect {
        vfunc_get_static_snippet() {
            const snippet = Cogl.Snippet.new(Cogl.SnippetHook.FRAGMENT, declarations, null);
            snippet.set_replace(code);
            return snippet;
        }

        setUniform(uniform, count, values) {
            this.set_uniform_float(uniform, count, values);
        }
    });
}
