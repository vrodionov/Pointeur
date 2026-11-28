// What the pointer does, as plain data: no GNOME imports, so it can be tested with gjs
// alone (tests/pointing.test.js). See docs/ARCHITECTURE.md §8.
//
// `reduce(state, event, now)` gives the next state (and requests for pointeurd);
// `view(state, monitors)` says what the screen should show for a state. pointer.js
// feeds events in and makes the screen match the view; nothing else decides.
//
// SPDX-License-Identifier: Apache-2.0

// A drag smaller than this (logical pixels, either way) is no selection.
export const MIN_SELECTION = 24;
// The presenter's motion can trail its release by this much (ms): activity that soon
// after an anchor or a region appears doesn't cancel it.
export const RELEASE_GRACE = 150;
// pointer.js waits this long (ms) before reporting activity: a new hold starts with
// the presenter's motion a moment before its press is reported, and a hold started
// by then means the activity was the presenter's.
export const ACTIVITY_GRACE = 200;

// Selection stages, Squarelight "drag to select".
// With the presenter (two holds):
//   idle →(hold) aiming: a crosshair at the pointer →(release) anchored: it stays
//   →(hold) drawing: the region spans from the anchor →(release) selected: it stays
// With the mouse (switched on by hand):
//   mouse-aiming: crosshair, mouse grabbed →(press) mouse-drawing →(release)
//   mouse-selected: the mouse is free, the region stays
const HELD = new Set(['anchored', 'selected']);

/** @returns the state at start: nothing shown. */
export function initialState() {
    return {
        // pointeurd's SpotState: 'off', 'pointing' (the presenter) or 'manual'.
        spot: 'off',
        // Settings.
        mode: 'spotlight',
        dragSelect: false,
        hideCursor: true,
        // Where the pointer is (stage coordinates).
        pointer: [0, 0],
        sel: 'idle',
        anchor: null,
        end: null,
        // When an anchor or a region started staying on screen (ms).
        heldSince: 0,
    };
}

/** An anchor or a region stays on screen between presses. */
export function isHeld(state) {
    return HELD.has(state.sel);
}

// How the pointer works now: 'plain' (follows the pointer), or drag to select with the
// presenter, or with the mouse.
export function flowOf(state) {
    if (state.mode !== 'squarelight' || !state.dragSelect)
        return 'plain';
    return state.spot === 'manual' ? 'mouse' : 'presenter';
}

function bigEnough(state) {
    const {anchor: a, end: e} = state;
    return Boolean(a && e) && Math.abs(e[0] - a[0]) >= MIN_SELECTION &&
        Math.abs(e[1] - a[1]) >= MIN_SELECTION;
}

function idle(state) {
    return {...state, sel: 'idle', anchor: null, end: null};
}

// Entering the stage a switched-on pointer starts in (the spot just turned on, or the
// way of pointing changed while it was on).
function start(state) {
    if (state.spot === 'off')
        return idle(state);
    switch (flowOf(state)) {
    case 'presenter':
        if (state.sel === 'anchored')
            return {...state, sel: 'drawing', end: state.pointer};
        return {...state, sel: 'aiming', anchor: state.pointer, end: null};
    case 'mouse':
        return {...state, sel: 'mouse-aiming', anchor: null, end: null};
    default:
        return idle(state);
    }
}

/**
 * @param {object} state
 * @param {object} event - {type, ...}; `pointer` ([x, y]) may come with any event.
 * @param {number} now - ms
 * @returns {{state: object, requests: string[]}} requests: 'spotOff'
 */
export function reduce(state, event, now) {
    let next = event.pointer ? {...state, pointer: event.pointer} : state;
    const requests = [];
    switch (event.type) {
    case 'spot':
        next = spotChanged(next, event.spot);
        break;
    case 'settings': {
        const before = flowOf(next);
        next = {...next, mode: event.mode, dragSelect: event.dragSelect, hideCursor: event.hideCursor};
        if (flowOf(next) !== before)
            next = start(idle(next));
        break;
    }
    case 'pointer':
        if (next.sel === 'aiming')
            next = {...next, anchor: next.pointer};
        else if (next.sel === 'drawing' || next.sel === 'mouse-drawing')
            next = {...next, end: next.pointer};
        break;
    case 'mouseDown':
        if (next.sel === 'mouse-aiming')
            next = {...next, sel: 'mouse-drawing', anchor: next.pointer, end: next.pointer};
        break;
    case 'mouseUp':
        if (next.sel === 'mouse-drawing') {
            next = bigEnough(next)
                ? {...next, sel: 'mouse-selected'}
                : {...next, sel: 'mouse-aiming', anchor: null, end: null};
        }
        break;
    // A presenter button (top click, Next, Back), the presenter lost, the monitors
    // changed: an anchor or region goes. (A press while the pointer is on is a hold, a
    // 'spot' event.)
    case 'press':
        if (isHeld(next))
            next = idle(next);
        break;
    case 'lost':
    case 'monitors':
        if (next.sel !== 'idle')
            next = start(idle(next));
        break;
    case 'activity':
        // Any input (keys, mouse, touchpad, the presenter's buttons) at `event.at`.
        if (isHeld(next) && next.spot === 'off' && event.at - next.heldSince >= RELEASE_GRACE)
            next = idle(next);
        break;
    case 'escape':
        if (isHeld(next))
            next = idle(next);
        else if (next.spot === 'manual')
            requests.push('spotOff');
        break;
    }
    if (isHeld(next) && !isHeld(state))
        next = {...next, heldSince: now};
    return {state: next, requests};
}

function spotChanged(state, spot) {
    const was = state.spot;
    const next = {...state, spot};
    if (spot === was)
        return next;
    if (spot !== 'off')
        return start(was === 'off' ? next : idle(next));
    // Off: a press ended, or the pointer was switched off.
    switch (state.sel) {
    case 'aiming':
        return state.anchor ? {...next, sel: 'anchored'} : idle(next);
    case 'drawing':
        return bigEnough(state)
            ? {...next, sel: 'selected'}
            : {...next, sel: 'anchored', end: null};
    case 'anchored':
    case 'selected':
        return next;
    default:
        return idle(next);
    }
}

/**
 * What the screen shows for `state`.
 *
 * @param {object} state
 * @param {Array<{x, y, width, height}>} monitors
 * @returns {object} view:
 *   shade: null | {monitor, center: [x, y] stage, half: null (set size) | [hx, hy]}
 *   magnifier, laser: bool (at the pointer); crosshair: null | [x, y]
 *   cursorHidden, keepFocus (windows keep the pointer while it's hidden),
 *   unredirect (disabled), grab (the mouse, for drawing), watchActivity, escBound,
 *   follow (pointer updates wanted)
 */
export function view(state, monitors) {
    const on = state.spot !== 'off';
    const held = isHeld(state);
    const flow = flowOf(state);
    const v = {
        shade: null, magnifier: false, laser: false, crosshair: null,
        cursorHidden: false, keepFocus: false, unredirect: on || held, grab: false,
        watchActivity: held, escBound: state.spot === 'manual' || held, follow: on,
    };
    const at = p => monitorAt(monitors, p);
    const region = () => {
        const m = at(state.anchor);
        if (m < 0 || !state.end)
            return null;
        const {x, y, width, height} = monitors[m];
        const ex = Math.min(Math.max(state.end[0], x), x + width);
        const ey = Math.min(Math.max(state.end[1], y), y + height);
        const [ax, ay] = state.anchor;
        return {monitor: m, center: [(ax + ex) / 2, (ay + ey) / 2],
            half: [Math.abs(ex - ax) / 2, Math.abs(ey - ay) / 2]};
    };
    switch (state.sel) {
    case 'aiming':
    case 'anchored':
        v.crosshair = state.anchor;
        v.cursorHidden = true;
        break;
    case 'drawing':
    case 'selected':
        v.shade = region();
        // Between holds too: a click then cancels and doesn't reach the slideshow.
        v.cursorHidden = true;
        break;
    case 'mouse-aiming':
        v.crosshair = state.pointer;
        v.cursorHidden = true;
        v.grab = true;
        break;
    case 'mouse-drawing':
        v.shade = region();
        v.crosshair = state.pointer;
        v.cursorHidden = true;
        v.grab = true;
        break;
    case 'mouse-selected':
        v.shade = region();
        break;
    default: // idle
        if (on && flow === 'plain') {
            if (state.mode === 'laser') {
                v.laser = true;
            } else {
                const m = at(state.pointer);
                v.shade = m < 0 ? null : {monitor: m, center: state.pointer, half: null};
                v.magnifier = state.mode === 'magnifier' && m >= 0;
            }
            // The laser dot is the cursor; otherwise as set, never by hand.
            v.cursorHidden = state.mode === 'laser' ||
                (state.spot === 'pointing' && state.hideCursor);
        }
    }
    // By hand, the windows keep the pointer while the cursor is hidden (clicks work).
    v.keepFocus = v.cursorHidden && state.spot === 'manual';
    return v;
}

function monitorAt(monitors, p) {
    if (!p)
        return -1;
    const [px, py] = p;
    return monitors.findIndex(m => px >= m.x && px < m.x + m.width && py >= m.y && py < m.y + m.height);
}
