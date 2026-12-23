import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import * as React from 'react'
import { createRoot } from 'react-dom/client'
import * as jsxRuntime from 'react/jsx-runtime'
import ts from 'typescript'
import { createJsdomEnv } from './helpers/jsdom-env.mjs'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'

/**
 * Regression for the settings drawer's left-swipe-to-close path: once an axis
 * is locked and the arena is claimed, the pointer must be captured/released,
 * and a window-level pointerup must end the gesture even if pointer capture is
 * unavailable.
 */

const ROOT = new URL('../src/motion/', import.meta.url)

function loadTs(file, requireMap = {}, globals = {}) {
  const exports = {}
  runInNewContext(
    ts.transpileModule(readFileSync(new URL(file, ROOT), 'utf8'), {
      compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX }
    }).outputText,
    { exports, console, ...globals, require: (name) => requireMap[name] }
  )
  return exports
}

const math = loadTs('gesture/math.ts')
const arenaModule = loadTs('gesture/arena.ts')

async function mountGesture({ captureWorks = true } = {}) {
  const env = createJsdomEnv('<div id="root"></div>', { pretendToBeVisual: true })
  const { window, document } = env
  const useGesture = loadTs(
    'gesture/use-gesture.ts',
    {
      react: React,
      './arena': arenaModule,
      './math': math
    },
    { window }
  ).useGesture

  const starts = []
  const moves = []
  const ends = []
  let node
  const captures = []
  const releases = []

  function Harness() {
    const ref = React.useRef(null)
    React.useEffect(() => {
      node = ref.current
      if (!node) return
      node.setPointerCapture = (pointerId) => {
        if (!captureWorks) throw new Error('pointer capture is not available')
        captures.push(pointerId)
      }
      node.releasePointerCapture = (pointerId) => {
        releases.push(pointerId)
      }
    })
    useGesture({
      ownerId: 'test-drawer',
      target: ref,
      axis: 'x',
      onStart: (axis, event) => {
        starts.push({ axis, pointerId: event.pointerId })
      },
      onMove: ({ dx, dy, event }) => {
        moves.push({ dx, dy, pointerId: event.pointerId })
      },
      onEnd: ({ dx, dy, cancelled, event }) => {
        ends.push({ dx, dy, cancelled, pointerId: event.pointerId })
      }
    })
    return React.createElement('div', { ref, 'data-test-gesture': 'true' })
  }

  const root = createRoot(document.getElementById('root'))
  await React.act(async () => root.render(React.createElement(Harness)))
  const target = document.querySelector('[data-test-gesture]')

  const fire = (element, type, x, y, pointerId = 7) => {
    const event = new window.Event(type, { bubbles: true, cancelable: true })
    Object.defineProperties(event, {
      pointerId: { value: pointerId },
      pointerType: { value: 'touch' },
      isPrimary: { value: true },
      clientX: { value: x },
      clientY: { value: y }
    })
    element.dispatchEvent(event)
    return event
  }

  return {
    env,
    window,
    document,
    node,
    target,
    starts,
    moves,
    ends,
    captures,
    releases,
    arena: arenaModule.globalGestureArena,
    fire,
    cleanup: async () => {
      await React.act(async () => root.unmount())
      env.dom.window.close()
    }
  }
}

test('a locked gesture captures the pointer and releases it on pointerup outside the drawer', async () => {
  const gesture = await mountGesture()
  gesture.arena.reset()
  try {
    gesture.fire(gesture.node, 'pointerdown', 200, 100)
    gesture.fire(gesture.node, 'pointermove', 150, 100)

    assert.deepEqual(gesture.starts, [{ axis: 'x', pointerId: 7 }])
    assert.deepEqual(gesture.captures, [7], 'must capture immediately after locking and claiming')
    assert.equal(gesture.arena.owns('test-drawer', 7), true)
    assert.equal(gesture.moves.length, 1)

    // The finger has moved outside the drawer: only the window listener can see this.
    gesture.fire(gesture.document.body, 'pointerup', 80, 100)

    assert.equal(
      gesture.ends.length,
      1,
      'pointerup outside the drawer must still finish the gesture'
    )
    assert.equal(gesture.ends[0].cancelled, false)
    assert.equal(gesture.ends[0].dx, -120)
    assert.deepEqual(gesture.releases, [7], 'must release pointer capture when finishing')
    assert.equal(gesture.arena.current(), null, 'arena ownership must be released with the gesture')
  } finally {
    await gesture.cleanup()
  }
})

test('pointerup on window still finishes the gesture when setPointerCapture is unavailable', async () => {
  const gesture = await mountGesture({ captureWorks: false })
  gesture.arena.reset()
  try {
    gesture.fire(gesture.node, 'pointerdown', 200, 100)
    gesture.fire(gesture.node, 'pointermove', 150, 100)
    assert.equal(gesture.ends.length, 0)
    assert.equal(gesture.arena.owns('test-drawer', 7), true)

    gesture.fire(gesture.window, 'pointerup', 80, 100)

    assert.equal(gesture.ends.length, 1, 'window pointerup is the fallback when capture throws')
    assert.equal(gesture.ends[0].cancelled, false)
    assert.equal(gesture.arena.current(), null)
  } finally {
    await gesture.cleanup()
  }
})

test('pointercancel releases capture and arena ownership', async () => {
  const gesture = await mountGesture()
  gesture.arena.reset()
  try {
    gesture.fire(gesture.node, 'pointerdown', 200, 100)
    gesture.fire(gesture.node, 'pointermove', 160, 100)
    gesture.fire(gesture.document.body, 'pointercancel', 150, 100)

    assert.equal(gesture.ends.length, 1)
    assert.equal(gesture.ends[0].cancelled, true)
    assert.deepEqual(gesture.releases, [7])
    assert.equal(gesture.arena.current(), null)
  } finally {
    await gesture.cleanup()
  }
})

test('a vertical gesture never claims the arena or captures the pointer', async () => {
  const gesture = await mountGesture()
  gesture.arena.reset()
  try {
    gesture.fire(gesture.node, 'pointerdown', 200, 100)
    gesture.fire(gesture.node, 'pointermove', 202, 180)

    assert.equal(gesture.arena.current(), null)
    assert.deepEqual(gesture.captures, [])
    assert.deepEqual(gesture.starts, [])
  } finally {
    await gesture.cleanup()
  }
})
