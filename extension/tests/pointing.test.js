// Tests for pointing.js, the pointer's state logic. Run: gjs -m extension/tests/pointing.test.js
// SPDX-License-Identifier: Apache-2.0

import System from 'system';

import {initialState, isHeld, reduce, view, MIN_SELECTION, RELEASE_GRACE} from '../pointing.js';

const MONITORS = [{x: 0, y: 0, width: 1000, height: 800}, {x: 1000, y: 0, width: 1000, height: 800}];
let failures = 0, passed = 0;

function check(name, actual, expected) {
    const a = JSON.stringify(actual), e = JSON.stringify(expected);
    if (a === e) {
        passed++;
    } else {
        failures++;
        print(`FAIL ${name}\n  expected ${e}\n  got      ${a}`);
    }
}

/** Runs events (each [type, fields, at ms]) from `state`; returns the state. */
function run(state, events) {
    let t = 0;
    for (const [type, fields = {}, at] of events) {
        t = at ?? t + 10;
        state = reduce(state, {type, ...fields}, t).state;
    }
    return state;
}

const squarelightDrag = run(initialState(), [
    ['settings', {mode: 'squarelight', dragSelect: true, hideCursor: true}],
]);
const at = (x, y) => ({pointer: [x, y]});

// --- Presenter: aim, anchor, draw, select -------------------------------------------
{
    let s = run(squarelightDrag, [['spot', {spot: 'pointing', ...at(100, 100)}]]);
    check('hold: aiming at the pointer', [s.sel, s.anchor], ['aiming', [100, 100]]);
    check('aiming: crosshair, cursor hidden, no shade',
        (v => [v.crosshair, v.cursorHidden, v.shade])(view(s, MONITORS)), [[100, 100], true, null]);
    s = run(s, [['pointer', at(120, 110)], ['spot', {spot: 'off'}]]);
    check('release: anchored where aimed', [s.sel, s.anchor], ['anchored', [120, 110]]);
    const v = view(s, MONITORS);
    check('anchored: crosshair stays, cursor hidden, watching, Esc bound',
        [v.crosshair, v.cursorHidden, v.watchActivity, v.escBound, v.keepFocus],
        [[120, 110], true, true, true, false]);
    s = run(s, [['spot', {spot: 'pointing'}], ['pointer', at(420, 310)]]);
    check('second hold: drawing from the anchor', [s.sel, s.end], ['drawing', [420, 310]]);
    check('drawing: the region', view(s, MONITORS).shade,
        {monitor: 0, center: [270, 210], half: [150, 100]});
    s = run(s, [['spot', {spot: 'off'}]]);
    check('release: selected', s.sel, 'selected');
    check('selected: shade stays, cursor hidden', (v2 => [v2.shade?.half, v2.cursorHidden])(view(s, MONITORS)),
        [[150, 100], true]);
    s = run(s, [['spot', {spot: 'pointing', ...at(600, 500)}]]);
    check('a hold over a region aims anew', [s.sel, s.anchor, s.end], ['aiming', [600, 500], null]);
}

// --- Presenter: small drags, canceling ---------------------------------------------
{
    const anchored = run(squarelightDrag, [
        ['spot', {spot: 'pointing', ...at(100, 100)}], ['spot', {spot: 'off'}],
    ]);
    let s = run(anchored, [['spot', {spot: 'pointing'}], ['pointer', at(100 + MIN_SELECTION - 1, 300)],
        ['spot', {spot: 'off'}]]);
    check('too small: back to the anchor', [s.sel, s.anchor, s.end], ['anchored', [100, 100], null]);
    check('press cancels', run(anchored, [['press']]).sel, 'idle');
    check('Esc cancels a held anchor locally', reduce(anchored, {type: 'escape'}, 0).requests, []);
    check('lost cancels', run(anchored, [['lost']]).sel, 'idle');
    check('monitors changed cancel', run(anchored, [['monitors']]).sel, 'idle');
    check('another mode cancels', run(anchored, [['settings', {mode: 'spotlight', dragSelect: true, hideCursor: true}]]).sel, 'idle');
}

// --- Activity (keys, mouse, touchpad) -------------------------------------------------
{
    const t0 = 1000;
    let s = reduce(squarelightDrag, {type: 'spot', spot: 'pointing', ...at(50, 50)}, t0).state;
    s = reduce(s, {type: 'spot', spot: 'off'}, t0 + 10).state;
    check('held since the release', s.heldSince, t0 + 10);
    check('activity right after the release is the presenter\'s',
        reduce(s, {type: 'activity', at: t0 + 10 + RELEASE_GRACE - 1}, t0 + 400).state.sel, 'anchored');
    check('later activity cancels',
        reduce(s, {type: 'activity', at: t0 + 10 + RELEASE_GRACE}, t0 + 400).state.sel, 'idle');
    const holding = reduce(s, {type: 'spot', spot: 'pointing'}, t0 + 500).state;
    check('activity during a hold doesn\'t cancel',
        reduce(holding, {type: 'activity', at: t0 + 490}, t0 + 700).state.sel, 'drawing');
}

// --- Mouse (switched on by hand) -----------------------------------------------------
{
    let s = run(squarelightDrag, [['spot', {spot: 'manual', ...at(10, 10)}]]);
    check('by hand: mouse aiming, grab', [s.sel, view(s, MONITORS).grab], ['mouse-aiming', true]);
    s = run(s, [['mouseDown', at(100, 100)], ['pointer', at(110, 105)], ['mouseUp']]);
    check('a tiny drag: aim again', [s.sel, s.anchor], ['mouse-aiming', null]);
    s = run(s, [['mouseDown', at(100, 100)], ['pointer', at(300, 250)]]);
    const d = view(s, MONITORS);
    check('mouse drawing: region, crosshair at the pointer, cursor hidden, grab',
        [d.shade.half, d.crosshair, d.cursorHidden, d.grab], [[100, 75], [300, 250], true, true]);
    s = run(s, [['mouseUp']]);
    const v = view(s, MONITORS);
    check('mouse selected: region stays, cursor back, no grab, not watching',
        [s.sel, v.shade.half, v.cursorHidden, v.grab, v.watchActivity, v.escBound],
        ['mouse-selected', [100, 75], false, false, false, true]);
    check('moving the mouse doesn\'t clear it', run(s, [['pointer', at(900, 700)], ['activity', {at: 99999}]]).sel,
        'mouse-selected');
    check('Esc asks pointeurd to switch off', reduce(s, {type: 'escape'}, 0).requests, ['spotOff']);
    // The API 1 bug: switching off passed through "on, not by hand". With one state,
    // off is off: nothing is left on screen.
    const off = run(s, [['spot', {spot: 'off'}]]);
    const vo = view(off, MONITORS);
    check('switched off: nothing left', [off.sel, vo.crosshair, vo.shade, vo.cursorHidden, vo.escBound],
        ['idle', null, null, false, false]);
    const takeover = run(s, [['spot', {spot: 'pointing', ...at(500, 400)}]]);
    check('a presenter hold takes over', [takeover.sel, takeover.anchor], ['aiming', [500, 400]]);
}

// --- Plain pointing --------------------------------------------------------------------
{
    const plain = mode => run(initialState(), [
        ['settings', {mode, dragSelect: false, hideCursor: true}], ['spot', {spot: 'pointing', ...at(1500, 300)}],
    ]);
    const v = view(plain('spotlight'), MONITORS);
    check('spotlight: shade on the monitor under the pointer, cursor hidden',
        [v.shade, v.cursorHidden, v.keepFocus], [{monitor: 1, center: [1500, 300], half: null}, true, false]);
    check('magnifier', view(plain('magnifier'), MONITORS).magnifier, true);
    const manualLaser = run(plain('laser'), [['spot', {spot: 'manual'}]]);
    const l = view(manualLaser, MONITORS);
    check('laser by hand: dot, cursor hidden, windows keep the pointer',
        [l.laser, l.shade, l.cursorHidden, l.keepFocus], [true, null, true, true]);
    const manualSpot = view(run(plain('spotlight'), [['spot', {spot: 'manual'}]]), MONITORS);
    check('spotlight by hand: cursor shown', manualSpot.cursorHidden, false);
    check('off: nothing', (o => [o.shade, o.unredirect, o.follow])(view(run(plain('spotlight'), [['spot', {spot: 'off'}]]), MONITORS)),
        [null, false, false]);
    check('fixed Squarelight is plain', run(initialState(), [
        ['settings', {mode: 'squarelight', dragSelect: false, hideCursor: true}], ['spot', {spot: 'pointing'}],
    ]).sel, 'idle');
}
check('isHeld', [isHeld({sel: 'anchored'}), isHeld({sel: 'mouse-selected'})], [true, false]);

print(`${passed} passed, ${failures} failed`);
if (failures)
    System.exit(1);
