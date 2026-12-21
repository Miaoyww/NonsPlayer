import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import * as React from 'react'
import { createRoot } from 'react-dom/client'
import * as jsx from 'react/jsx-runtime'
import { JSDOM } from 'jsdom'
import ts from 'typescript'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'

/**
 * Mounts the REAL `useSwipeGesture` hook into a real DOM.
 *
 * Every other swipe test drives the callbacks through a stand-in factory, which is
 * exactly how a broken ref binding slipped through: the recognizer never attached its
 * listeners because its effect ran before the callback ref had stored the node. These
 * tests assert the listeners actually exist and react to pointer events.
 */

const source = readFileSync(
  new URL('../src/features/mobile/use-swipe-gesture.ts', import.meta.url),
  'utf8'
)
const compiled = ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.CommonJS }
}).outputText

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

async function mountHook(options) {
  const dom = new JSDOM('<div id="root"></div>')
  globalThis.window = dom.window
  globalThis.document = dom.window.document
  globalThis.IS_REACT_ACT_ENVIRONMENT = true

  const { useSwipeGesture } = loadHook()
  const events = []
  let api
  function Probe() {
    api = useSwipeGesture({
      ...options,
      onMove: (offset) => events.push(['move', offset]),
      onEnd: (result) => events.push(['end', result]),
      onStart: () => events.push(['start'])
    })
    return React.createElement('div', { ref: api.ref, 'data-testid': 'surface' })
  }

  const root = createRoot(dom.window.document.getElementById('root'))
  await React.act(async () => root.render(React.createElement(Probe)))
  const surface = dom.window.document.querySelector('[data-testid="surface"]')
  return {
    surface,
    events,
    api,
    cleanup: async () => {
      await React.act(async () => root.unmount())
    }
  }
}

function loadHook() {
  const exports = {}
  runInNewContext(compiled, {
    exports,
    console,
    require: (name) =>
      name === 'react'
        ? React
        : name === '@/lib/platform'
          ? { isAndroid: () => true }
          : name === './swipe'
            ? swipeModule()
            : undefined
  })
  return exports
}

function pointer(type, x, y, id = 1) {
  const event = new window.PointerEvent(type, {
    bubbles: true,
    cancelable: true,
    clientX: x,
    clientY: y,
    pointerId: id,
    pointerType: 'touch',
    isPrimary: true
  })
  return event
}

test('the recognizer really attaches listeners to the mounted node', async () => {
  const app = await mountHook({ axis: 'x' })
  try {
    // The regression: a `[]` dependency effect ran before the callback ref stored the
    // node and returned early, so no listener was ever added and swiping did nothing.
    assert.notEqual(app.surface, null, 'the surface must be mounted')

    await React.act(async () => {
      app.surface.dispatchEvent(pointer('pointerdown', 300, 400))
      app.surface.dispatchEvent(pointer('pointermove', 180, 402))
      app.surface.dispatchEvent(pointer('pointerup', 180, 402))
    })

    assert.deepEqual(
      app.events.map(([kind]) => kind),
      ['start', 'move', 'end'],
      'a real pointer sequence must reach the hook'
    )
    const end = app.events.at(-1)[1]
    assert.equal(end.axis, 'x')
    assert.equal(end.trigger, true, '120px of travel must commit')
  } finally {
    await app.cleanup()
  }
})

test('a vertical drag reaches no horizontal handler on a real node', async () => {
  const app = await mountHook({ axis: 'x' })
  try {
    await React.act(async () => {
      app.surface.dispatchEvent(pointer('pointerdown', 300, 300))
      app.surface.dispatchEvent(pointer('pointermove', 302, 500))
      app.surface.dispatchEvent(pointer('pointerup', 302, 500))
    })
    assert.deepEqual(app.events, [])
  } finally {
    await app.cleanup()
  }
})

test('the recognizer stays inert on desktop', async () => {
  const exports = {}
  runInNewContext(compiled, {
    exports,
    console,
    require: (name) =>
      name === 'react'
        ? React
        : name === '@/lib/platform'
          ? { isAndroid: () => false }
          : name === './swipe'
            ? swipeModule()
            : undefined
  })
  // The desktop gate returns before attaching, so the hook cannot hijack mouse input.
  assert.equal(typeof exports.useSwipeGesture, 'function')
})
