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
 * P0-1 regression: an external edge swipe owns the shared MotionValue. The
 * DrawerSurface must only mount while that drag is active, must not start its
 * own open tween against the external settle animation, and must recognise a
 * channel that already reached its target (so dismiss does not start a second,
 * empty close animation).
 */

const progressSource = ts.transpileModule(
  readFileSync(new URL('../src/motion/surfaces/progress-channel.ts', import.meta.url), 'utf8'),
  { compilerOptions: { module: ts.ModuleKind.CommonJS } }
).outputText

const drawerSource = ts.transpileModule(
  readFileSync(new URL('../src/motion/surfaces/drawer.tsx', import.meta.url), 'utf8'),
  { compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX } }
).outputText

function createFakeMotionValue(initial) {
  let current = initial
  const listeners = new Set()
  return {
    get: () => current,
    set: (next) => {
      current = next
      for (const listener of listeners) listener(current)
    },
    jump: (next) => {
      current = next
      for (const listener of listeners) listener(current)
    },
    stop: () => {},
    on: (_event, listener) => {
      listeners.add(listener)
      return () => listeners.delete(listener)
    }
  }
}

async function mountDrawer({ open = false, dragging = false, initialProgress = 0 } = {}) {
  const env = createJsdomEnv('<div id="root"></div>', { pretendToBeVisual: true })
  const { window, document } = env
  const animateCalls = []

  const animate = (value, target, options = {}) => {
    const call = { value, target, options, stopped: false }
    animateCalls.push(call)
    return {
      stop() {
        call.stopped = true
      }
    }
  }

  const channelExports = {}
  runInNewContext(progressSource, {
    exports: channelExports,
    console,
    require: (name) =>
      name === 'motion/react' ? { animate, motionValue: createFakeMotionValue } : undefined
  })
  const channel = channelExports.createProgressChannel(initialProgress)

  const motion = {
    div: React.forwardRef(function MotionDiv({ style, ...props }, ref) {
      const domStyle = {}
      for (const [key, value] of Object.entries(style ?? {})) {
        if (value && typeof value === 'object' && typeof value.get === 'function') continue
        domStyle[key] = value
      }
      return React.createElement('div', { ...props, ref, style: domStyle })
    })
  }
  const motionReact = {
    animate,
    motion,
    useMotionValue: (initial) => {
      const ref = React.useRef()
      if (!ref.current) ref.current = createFakeMotionValue(initial)
      return ref.current
    },
    useTransform: (source, transform) => ({
      get: () => transform(source?.get?.() ?? 0),
      set: () => {},
      jump: () => {},
      stop: () => {},
      on: () => () => {}
    })
  }
  const policy = {
    mode: 'full',
    tokens: {
      drawerMs: 260,
      sheetSpring: { type: 'spring', stiffness: 360, damping: 36, mass: 0.9 }
    }
  }

  const drawerExports = {}
  runInNewContext(drawerSource, {
    exports: drawerExports,
    console,
    window,
    document,
    require: (name) => {
      if (name === 'react') return React
      if (name === 'react/jsx-runtime') return jsxRuntime
      if (name === 'react-dom') return { createPortal: (node) => node }
      if (name === 'motion/react') return motionReact
      if (name === '../coordinator/use-overlay-layer') {
        return { OVERLAY_PRIORITY: { drawer: 20 }, useOverlayLayer: () => {} }
      }
      if (name === '../gesture/use-gesture') return { useGesture: () => {} }
      if (name === '../policy') return { useMotionPolicy: () => policy }
      return undefined
    }
  })

  const root = createRoot(document.getElementById('root'))
  const render = (next = {}) =>
    React.act(async () =>
      root.render(
        React.createElement(drawerExports.DrawerSurface, {
          id: 'test-drawer',
          open,
          dragging,
          channel,
          className: 'settings-sheet',
          ariaLabel: '设置',
          onClose: () => {},
          children: React.createElement('span', null, 'drawer-content'),
          ...next
        })
      )
    )
  await render()
  const queryDrawer = () => document.querySelector('[role="dialog"]')
  const complete = async (call) => {
    await React.act(async () => {
      call.value.set(call.target)
      call.options.onComplete?.()
    })
  }

  return {
    window,
    document,
    channel,
    animateCalls,
    render,
    queryDrawer,
    complete,
    cleanup: async () => {
      await React.act(async () => root.unmount())
      env.dom.window.close()
    }
  }
}

test('a normal close/open transition still runs a DrawerSurface animation', async () => {
  const app = await mountDrawer({ open: true, initialProgress: 1 })
  try {
    assert.equal(app.animateCalls.length, 0, 'already-open mount must short-circuit')
    assert.ok(app.queryDrawer())

    await app.render({ open: false })
    assert.equal(app.animateCalls.length, 1)
    assert.equal(app.animateCalls[0].target, 0, 'closing from open animates to zero')

    await app.complete(app.animateCalls[0])
    assert.equal(app.queryDrawer(), null, 'the drawer hides once its close animation completes')
  } finally {
    await app.cleanup()
  }
})

test('opening while an external drag owns the channel mounts the DOM without starting a tween', async () => {
  const app = await mountDrawer({ open: false })
  try {
    app.channel.set(0.2)
    await app.render({ open: true, dragging: true })

    assert.ok(app.queryDrawer(), 'the drawer must be mounted immediately to follow the finger')
    assert.equal(
      app.animateCalls.length,
      0,
      'DrawerSurface must not animate during the external drag'
    )

    // Releasing the finger does not change `open`; the settle animation belongs
    // to the external channel driver, so no second animation may be started.
    app.channel.animateTo(1, {
      type: 'spring',
      stiffness: 360,
      damping: 36,
      mass: 0.9
    })
    await app.render({ open: true, dragging: false })
    assert.equal(app.animateCalls.length, 1)
    assert.equal(app.animateCalls[0].target, 1)
    assert.equal(
      app.animateCalls[0].options.type,
      'spring',
      'only the channel.animateTo call remains'
    )
  } finally {
    await app.cleanup()
  }
})

test('a late open effect yields to a channel settle animation already in flight', async () => {
  const app = await mountDrawer({ open: false })
  try {
    app.channel.set(0.2)
    // Simulate a quick flick: touchup starts the channel settle before React
    // runs the passive effect for the open=true render.
    app.channel.animateTo(1, {
      type: 'spring',
      stiffness: 360,
      damping: 36,
      mass: 0.9
    })
    await app.render({ open: true, dragging: false })

    assert.equal(
      app.animateCalls.length,
      1,
      'must not add an open tween on top of the settle spring'
    )
    assert.equal(app.animateCalls[0].target, 1)
    assert.equal(app.animateCalls[0].options.type, 'spring')
  } finally {
    await app.cleanup()
  }
})

test('dismissing after the external close animation reaches zero does not start an empty tween', async () => {
  const app = await mountDrawer({ open: true, dragging: true, initialProgress: 0.4 })
  try {
    assert.equal(app.animateCalls.length, 0, 'initial open while externally driven is mount-only')
    app.channel.animateTo(0, {
      type: 'spring',
      stiffness: 360,
      damping: 36,
      mass: 0.9
    })
    assert.equal(app.channel.isAnimatingTo(0), true)
    await app.complete(app.animateCalls[0])
    assert.equal(app.channel.isAnimatingTo(0), false, 'completion clears the in-flight target')

    await app.render({ open: false, dragging: false })
    assert.equal(app.animateCalls.length, 1, 'already-at-zero dismiss must short-circuit')
    assert.equal(
      app.queryDrawer(),
      null,
      'the drawer is hidden directly when progress is already zero'
    )
  } finally {
    await app.cleanup()
  }
})
