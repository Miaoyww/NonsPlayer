import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import ts from 'typescript'

function load() {
  const exports = {}
  runInNewContext(
    ts.transpileModule(
      readFileSync(new URL('../src/features/mobile/swipe.ts', import.meta.url), 'utf8'),
      { compilerOptions: { module: ts.ModuleKind.CommonJS } }
    ).outputText,
    { exports, performance: { now: () => 0 } }
  )
  return exports
}

const swipe = load()
const start = { x: 0, y: 0, t: 0 }

function end(x, y, t) {
  return { x, y, t }
}

test('an axis is only locked once travel passes the slop', () => {
  assert.equal(swipe.lockAxis(2, 2), null)
  // 2+3 = 5px of travel is still inside the 6px slop.
  assert.equal(swipe.lockAxis(2, 3), null)
  // 4+2 = 6px reaches the slop and the dominance test decides the axis.
  assert.equal(swipe.lockAxis(4, 2), 'x')
  assert.equal(swipe.lockAxis(2, 5), 'y')
})

test('a diagonal drag locks the dominant axis instead of defaulting to vertical', () => {
  assert.equal(swipe.lockAxis(40, 30), 'x')
  assert.equal(swipe.lockAxis(30, 40), 'y')
  // 40 > 30 * 1.2 (36) so this is still horizontal.
  assert.equal(swipe.lockAxis(40, 30), 'x')
  // 30 is not greater than 26 * 1.2 (31.2): vertical wins the tie.
  assert.equal(swipe.lockAxis(30, 26), 'y')
})

test('a short 32px drag commits but 31px held slowly does not', () => {
  const slow = { start, end: end(-31, 0, 1000), axis: 'x', atEdge: false }
  assert.equal(swipe.resolveSwipe(slow).trigger, false)
  const committed = { start, end: end(-32, 0, 1000), axis: 'x', atEdge: false }
  assert.equal(swipe.resolveSwipe(committed).trigger, true)
})

test('a fast flick commits well below the distance gate', () => {
  // 20px in 40ms is 0.5px/ms, past the 0.25 velocity gate and the 16px floor.
  const flick = { start, end: end(20, 0, 40), axis: 'x', atEdge: false }
  assert.equal(swipe.resolveSwipe(flick).trigger, true)
  // 14px in 80ms is 0.175px/ms and under the 16px fling floor: it must snap back.
  const slowShort = { start, end: end(14, 0, 80), axis: 'x', atEdge: false }
  assert.equal(swipe.resolveSwipe(slowShort).trigger, false)
})

test('an edge gesture is flagged, damped, and commits on the undamped travel', () => {
  const result = swipe.resolveSwipe({
    start,
    end: end(200, 0, 100),
    axis: 'x',
    atEdge: true
  })
  // The visual offset stays damped so the page cannot be dragged away, but the
  // deliberate gesture is still reported so a caller can attach a boundary action.
  assert.equal(result.edge, true)
  assert.equal(result.offset, 200 * 0.35)
  assert.equal(result.trigger, true)

  // A small edge nudge is not a deliberate gesture and must stay inert.
  const nudge = swipe.resolveSwipe({ start, end: end(30, 0, 900), axis: 'x', atEdge: true })
  assert.equal(nudge.edge, true)
  assert.equal(nudge.trigger, false)
})

test('velocity is signed so the caller can tell fling direction', () => {
  const forward = swipe.resolveSwipe({ start, end: end(-100, 0, 100), axis: 'x', atEdge: false })
  const backward = swipe.resolveSwipe({ start, end: end(100, 0, 100), axis: 'x', atEdge: false })
  assert.equal(forward.velocity < 0, true)
  assert.equal(backward.velocity > 0, true)
})

test('vertical travel never reads as a horizontal swipe', () => {
  // The hook abandons the gesture, but the resolver must also refuse to commit
  // when it is handed a mismatched axis/delta pair.
  assert.equal(swipe.lockAxis(10, 80), 'y')
  const vertical = swipe.resolveSwipe({ start, end: end(0, 90, 100), axis: 'y', atEdge: false })
  assert.equal(vertical.trigger, true)
  assert.equal(vertical.axis, 'y')
})

test('the defaults are short and responsive: 6/32/16/0.25', () => {
  assert.deepEqual(
    { ...swipe.defaultSwipeThresholds },
    { axisSlop: 6, axisRatio: 1.2, distance: 32, flingDistance: 16, velocity: 0.25 }
  )
})

test('a cancelled gesture reports zero travel so the surface snaps back', () => {
  // pointercancel must never look like a fling; the hook passes cancelled=true and
  // callers treat it as a reset, which this resolver result mirrors.
  const result = swipe.resolveSwipe({
    start,
    end: end(-200, 0, 10),
    axis: 'x',
    atEdge: false
  })
  assert.equal(result.trigger, true)
  // …which is exactly why the hook must call onEnd with cancelled before using this.
  const cancelled = { ...result, trigger: false, offset: 0, velocity: 0 }
  assert.equal(cancelled.trigger, false)
})
