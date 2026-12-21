import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import * as React from 'react'
import { createRoot } from 'react-dom/client'
import { JSDOM } from 'jsdom'
import ts from 'typescript'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'

/**
 * Drives the REAL recognizer through real DOM pointer events.
 *
 * An earlier version of this file drove the callbacks through a stand-in factory; that
 * is precisely why a broken ref binding (listeners never attached, so swiping did
 * nothing) went unnoticed. Mounting the hook for real makes that impossible to miss.
 */

const compiled = ts.transpileModule(
  readFileSync(new URL('../src/features/mobile/use-swipe-gesture.ts', import.meta.url), 'utf8'),
  { compilerOptions: { module: ts.ModuleKind.CommonJS } }
).outputText

function swipeModule() {
  const exports = {}
  runInNewContext(
    ts.transpileModule(
      readFileSync(new URL('../src/features/mobile/swipe.ts', import.meta.url), 'utf8'),
      { compilerOptions: { module: ts.ModuleKind.CommonJS } }
    ).outputText,
    { exports, performance: { now: () => Date.now() } }
  )
  return exports
}

let clock = 0
const origNow = Date.now

async function mount(options, { android = true } = {}) {
  const dom = new JSDOM('<div id="root"></div>')
  globalThis.window = dom.window
  globalThis.document = dom.window.document
  globalThis.IS_REACT_ACT_ENVIRONMENT = true
  // Freeze the clock so velocity assertions are deterministic.
  Date.now = () => clock

  const exports = {}
  runInNewContext(compiled, {
    exports,
    console,
    require: (name) =>
      name === 'react'
        ? React
        : name === '@/lib/platform'
          ? { isAndroid: () => android }
          : name === './swipe'
            ? swipeModule()
            : undefined
  })

  const events = []
  let api
  // Keep options in a holder so a test can re-render with a different `enabled`
  // value, mirroring navigating back into a swipeable tab root.
  const holder = { options: { axis: 'x', ...options } }
  function Probe() {
    api = exports.useSwipeGesture({
      ...holder.options,
      onStart: () => events.push(['start']),
      onMove: (offset) => events.push(['move', offset]),
      onEnd: (result) => events.push(['end', result])
    })
    return React.createElement('div', { ref: api.ref, id: 'surface' })
  }
  const root = createRoot(dom.window.document.getElementById('root'))
  const render = async () => React.act(async () => root.render(React.createElement(Probe)))
  await render()
  const surface = dom.window.document.getElementById('surface')

  const fire = async (type, x, y) => {
    const event = new dom.window.PointerEvent(type, {
      bubbles: true,
      cancelable: true,
      clientX: x,
      clientY: y,
      pointerId: 1,
      pointerType: 'touch',
      isPrimary: true
    })
    await React.act(async () => surface.dispatchEvent(event))
    return event
  }

  return {
    surface,
    events,
    fire,
    kinds: () => events.map(([kind]) => kind),
    setEnabled: async (value) => {
      holder.options = { ...holder.options, enabled: value }
      await render()
    },
    cleanup: async () => {
      await React.act(async () => root.unmount())
      Date.now = origNow
    }
  }
}

test('a horizontal drag starts, moves and commits after the axis locks', async () => {
  clock = 0
  const app = await mount({})
  try {
    await app.fire('pointerdown', 200, 300)
    clock = 20
    await app.fire('pointermove', 204, 300)
    assert.deepEqual(app.events, [], 'travel inside the slop must not move anything')
    clock = 60
    await app.fire('pointermove', 230, 301)
    clock = 150
    await app.fire('pointerup', 230, 301)
    assert.deepEqual(app.kinds(), ['start', 'move', 'end'])
    assert.deepEqual(app.events[1], ['move', 30])
    assert.equal(app.events[2][1].axis, 'x')
    // 30px in 150ms is a slow 0.2px/ms drag, under the 64px distance gate.
    assert.equal(app.events[2][1].trigger, false)
  } finally {
    await app.cleanup()
  }
})

test('a 64px drag released slowly still commits', async () => {
  clock = 0
  const app = await mount({})
  try {
    await app.fire('pointerdown', 300, 300)
    clock = 20
    await app.fire('pointermove', 236, 300)
    clock = 900
    await app.fire('pointerup', 236, 300)
    assert.equal(app.events.at(-1)[1].trigger, true)
  } finally {
    await app.cleanup()
  }
})

test('a fast flick commits below the distance gate', async () => {
  clock = 0
  const app = await mount({})
  try {
    await app.fire('pointerdown', 300, 300)
    clock = 10
    await app.fire('pointermove', 274, 300)
    clock = 40
    await app.fire('pointerup', 274, 300)
    // 26px in 40ms ≈ 0.65px/ms, past the 0.3 velocity gate and over the 24px floor.
    assert.equal(app.events.at(-1)[1].trigger, true)
  } finally {
    await app.cleanup()
  }
})

test('a vertical drag abandons the horizontal gesture instead of hijacking the list', async () => {
  clock = 0
  const app = await mount({})
  try {
    await app.fire('pointerdown', 300, 200)
    clock = 20
    await app.fire('pointermove', 302, 300)
    clock = 40
    await app.fire('pointermove', 200, 300)
    clock = 60
    await app.fire('pointerup', 200, 300)
    assert.deepEqual(app.events, [], 'a vertical lock must drop the gesture entirely')
  } finally {
    await app.cleanup()
  }
})

test('pointercancel resets without committing', async () => {
  clock = 0
  const app = await mount({})
  try {
    await app.fire('pointerdown', 300, 300)
    clock = 10
    await app.fire('pointermove', 180, 300)
    clock = 20
    await app.fire('pointercancel', 180, 300)
    const end = app.events.at(-1)[1]
    assert.equal(end.cancelled, true)
    assert.equal(end.trigger, false)
    assert.equal(end.offset, 0)
  } finally {
    await app.cleanup()
  }
})

test('the ignore selector hands matching descendants back to their own gestures', async () => {
  clock = 0
  const app = await mount({ ignore: '[data-swipe-ignore]' })
  try {
    // pointerdown resolves the selector against the event target.
    app.surface.setAttribute('data-swipe-ignore', '')
    await app.fire('pointerdown', 300, 300)
    clock = 20
    await app.fire('pointermove', 180, 300)
    clock = 40
    await app.fire('pointerup', 180, 300)
    assert.deepEqual(app.events, [])
  } finally {
    await app.cleanup()
  }
})

test('an edge gesture is damped but still reports a deliberate swipe', async () => {
  clock = 0
  const app = await mount({ isAtEdge: () => true })
  try {
    await app.fire('pointerdown', 300, 300)
    clock = 20
    await app.fire('pointermove', 160, 300)
    clock = 30
    await app.fire('pointerup', 160, 300)
    const end = app.events.at(-1)[1]
    assert.equal(end.edge, true)
    assert.equal(end.trigger, true)
    // The reported offset stays damped so the page cannot be dragged away.
    assert.equal(end.offset, -140 * 0.35)
  } finally {
    await app.cleanup()
  }
})

test('desktop never attaches pointer listeners', async () => {
  clock = 0
  const app = await mount({}, { android: false })
  try {
    await app.fire('pointerdown', 300, 300)
    clock = 20
    await app.fire('pointermove', 120, 300)
    clock = 40
    await app.fire('pointerup', 120, 300)
    assert.deepEqual(app.events, [], 'the Android gate must keep desktop inert')
  } finally {
    await app.cleanup()
  }
})

test('re-enabling the swipe re-binds listeners after returning to a tab root', async () => {
  clock = 0
  // Start disabled, as on a sub-page or with the fullscreen player open.
  const app = await mount({ enabled: false })
  try {
    const swipe = async () => {
      await app.fire('pointerdown', 300, 300)
      clock += 20
      await app.fire('pointermove', 120, 300)
      clock += 20
      await app.fire('pointerup', 120, 300)
    }
    await swipe()
    assert.deepEqual(app.events, [], 'disabled must not attach any listener')

    // Navigate back into a tab root: enabled flips to true.
    await app.setEnabled(true)
    clock += 20
    await swipe()
    assert.deepEqual(app.kinds(), ['start', 'move', 'end'], 'the effect must re-run on enabled')
  } finally {
    await app.cleanup()
  }
})
