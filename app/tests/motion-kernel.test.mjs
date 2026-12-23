import assert from 'node:assert/strict'
import test from 'node:test'
import { GestureArena } from '../src/motion/gesture/arena.ts'
import {
  lockGestureAxis,
  pushGestureSample,
  rubberBand,
  sampleVelocity,
  shouldCommitGesture
} from '../src/motion/gesture/math.ts'
import { OVERLAY_PRIORITY, OverlayStack } from '../src/motion/coordinator/overlay-stack.ts'

test('sampleVelocity uses the recent sliding window instead of whole-gesture average', () => {
  const samples = []
  pushGestureSample(samples, { x: 0, y: 0, t: 0 })
  pushGestureSample(samples, { x: 0, y: 10, t: 500 })
  pushGestureSample(samples, { x: 0, y: 60, t: 540 })
  const v = sampleVelocity(samples, 'y', 60)
  assert.ok(v > 1.0, `expected flick velocity > 1.0 px/ms, got ${v}`)
})

test('lockGestureAxis respects slop and ratio', () => {
  assert.equal(lockGestureAxis(2, 2), null)
  assert.equal(lockGestureAxis(30, 5), 'x')
  assert.equal(lockGestureAxis(5, 30), 'y')
})

test('rubberBand monotonically compresses travel', () => {
  const small = rubberBand(50, 500)
  const big = rubberBand(500, 500)
  assert.ok(small > 0 && small < 50)
  assert.ok(big > small && big < 500)
})

test('shouldCommitGesture supports distance or velocity+flingDistance', () => {
  assert.equal(shouldCommitGesture(40, 0), true)
  assert.equal(shouldCommitGesture(20, 0.5), true)
  assert.equal(shouldCommitGesture(10, 0.5), false)
})

test('GestureArena enforces exclusive ownership per pointer', () => {
  const arena = new GestureArena()
  assert.equal(arena.claim('pager', 1), true)
  assert.equal(arena.claim('drawer', 1), false)
  assert.equal(arena.owns('pager', 1), true)
  arena.release('drawer', 1)
  assert.equal(arena.owns('pager', 1), true)
  arena.release('pager', 1)
  assert.equal(arena.claim('drawer', 1), true)
})

test('OverlayStack arbitrates back presses by priority then LIFO order', () => {
  const stack = new OverlayStack()
  const dismissed = []
  stack.push({
    id: 'drawer',
    priority: OVERLAY_PRIORITY.drawer,
    onDismiss: () => dismissed.push('drawer')
  })
  stack.push({
    id: 'player',
    priority: OVERLAY_PRIORITY.sheet,
    onDismiss: () => dismissed.push('player')
  })
  stack.push({ id: 'eq', priority: OVERLAY_PRIORITY.dialog, onDismiss: () => dismissed.push('eq') })
  stack.push({
    id: 'confirm',
    priority: OVERLAY_PRIORITY.dialog,
    onDismiss: () => dismissed.push('confirm')
  })

  assert.equal(stack.isTop('confirm'), true)
  assert.equal(stack.dismissTop(), true)
  assert.deepEqual(dismissed, ['confirm'])
  stack.remove('confirm')
  assert.equal(stack.dismissTop(), true)
  assert.deepEqual(dismissed, ['confirm', 'eq'])
  stack.remove('eq')
  assert.equal(stack.dismissTop(), true)
  assert.deepEqual(dismissed, ['confirm', 'eq', 'player'])
  stack.remove('player')
  assert.equal(stack.dismissTop(), true)
  assert.deepEqual(dismissed, ['confirm', 'eq', 'player', 'drawer'])
  stack.remove('drawer')
  assert.equal(stack.dismissTop(), false)
})
