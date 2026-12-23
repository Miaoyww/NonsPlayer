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
 * P2-1 regression: the global scrim must treat the accounts page as a settings
 * subpage only when it was opened from the settings drawer. It then fades out
 * instead of syncing to the closing drawer progress.
 */

const scrimSource = ts.transpileModule(
  readFileSync(
    new URL('../src/features/settings/shell/global-settings-scrim.tsx', import.meta.url),
    'utf8'
  ),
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

async function mountScrim({ page, fromDrawer, drawerProgress = 0.8 } = {}) {
  const env = createJsdomEnv('<div id="root"></div>', { pretendToBeVisual: true })
  const { window, document } = env
  const navigation = { page: page ?? { entryKey: 0, view: 'accounts', query: '' } }
  const channelValue = createFakeMotionValue(drawerProgress)
  let openedFromDrawer = Boolean(fromDrawer)
  const animateCalls = []
  const dismissals = []
  const channelAnimateCalls = []
  let dragging = false
  let gestureConfig = null

  const animate = (value, target, options = {}) => {
    animateCalls.push({ value, target, options })
    value.jump?.(target)
    options.onComplete?.()
    return { stop: () => {} }
  }
  const motionReact = {
    animate,
    useMotionValue: (initial) => {
      const ref = React.useRef()
      if (!ref.current) ref.current = createFakeMotionValue(initial)
      return ref.current
    }
  }
  const modules = {
    react: React,
    'react/jsx-runtime': jsxRuntime,
    'motion/react': motionReact,
    '@/features/workspace/music-navigation': { useMusicNavigation: () => navigation },
    '@/features/settings/shell/settings-sheet-state': {
      settingsDrawerChannel: {
        value: channelValue,
        stop: () => {},
        animateTo: (target, options) => {
          channelAnimateCalls.push({ target, options })
          channelValue.set(target)
        }
      },
      setSettingsDrawerDragging: (next) => {
        dragging = next
      },
      dismissSettingsSheet: () => dismissals.push(Date.now()),
      isOpenedFromDrawer: () => openedFromDrawer
    },
    '@/motion': {
      MOTION_EASE: { exit: [0.4, 0, 1, 1] },
      useGesture: (config) => {
        gestureConfig = config
      },
      useMotionPolicy: () => ({ mode: 'full', tokens: { baseMs: 180 } })
    }
  }
  const exports = {}
  runInNewContext(scrimSource, {
    exports,
    console,
    window,
    document,
    require: (name) => modules[name]
  })

  const root = createRoot(document.getElementById('root'))
  const render = () =>
    React.act(async () => root.render(React.createElement(exports.GlobalSettingsScrim)))
  await render()
  const scrim = () => document.querySelector('.settings-sheet-backdrop')

  return {
    document,
    window,
    navigation,
    channelValue,
    animateCalls,
    channelAnimateCalls,
    dismissals,
    get dragging() {
      return dragging
    },
    get gesture() {
      return gestureConfig
    },
    scrim,
    render,
    setOpenedFromDrawer: (next) => {
      openedFromDrawer = next
    },
    cleanup: async () => {
      await React.act(async () => root.unmount())
      env.dom.window.close()
    }
  }
}

test('accounts opened from the drawer fades the global scrim out and ignores drawer progress', async () => {
  const app = await mountScrim({ page: { view: 'accounts', query: '' }, fromDrawer: true })
  try {
    assert.equal(app.animateCalls.length, 1, 'subpage entry must animate the scrim out')
    assert.equal(app.animateCalls[0].target, 0)
    assert.equal(app.scrim().style.opacity, '0')
    assert.equal(app.scrim().style.pointerEvents, 'none')

    app.channelValue.set(0.95)
    assert.equal(app.scrim().style.opacity, '0', 'closing drawer progress must not dim the subpage')
    assert.equal(app.scrim().style.pointerEvents, 'none')

    // Returning to a primary page reattaches normal channel sync.
    app.navigation.page = { view: 'library', query: '' }
    await app.render()
    assert.equal(app.scrim().style.opacity, '0.95')
    assert.equal(app.scrim().style.pointerEvents, 'auto')
  } finally {
    await app.cleanup()
  }
})

test('accounts opened outside the drawer keeps the normal scrim progress sync', async () => {
  const app = await mountScrim({ page: { view: 'accounts', query: '' }, fromDrawer: false })
  try {
    assert.equal(
      app.animateCalls.length,
      0,
      'non-drawer accounts must not run the subpage fade-out'
    )
    assert.equal(app.scrim().style.opacity, '0.8')
    assert.equal(app.scrim().style.pointerEvents, 'auto')

    app.channelValue.set(0.35)
    assert.equal(app.scrim().style.opacity, '0.35')
    assert.equal(app.scrim().style.pointerEvents, 'auto')
  } finally {
    await app.cleanup()
  }
})

test('the settings page is still treated as a subpage regardless of its entry point', async () => {
  const app = await mountScrim({ page: { view: 'settings', query: '' }, fromDrawer: false })
  try {
    assert.equal(app.animateCalls.length, 1)
    assert.equal(app.animateCalls[0].target, 0)
    assert.equal(app.scrim().style.pointerEvents, 'none')
  } finally {
    await app.cleanup()
  }
})

test('swiping left on the global scrim drags the drawer progress and dismisses past threshold', async () => {
  const app = await mountScrim({
    page: { view: 'library', query: '' },
    fromDrawer: false,
    drawerProgress: 1
  })
  try {
    assert.equal(app.gesture?.ownerId, 'settings-drawer-scrim')
    assert.equal(app.gesture?.enabled, true)

    app.gesture.onStart()
    assert.equal(app.dragging, true)
    app.gesture.onMove({ dx: -160 })
    assert.equal(app.channelValue.get(), 0.5)

    app.gesture.onEnd({ dx: -160, velocity: -0.2, cancelled: false })
    assert.equal(app.dragging, false)
    assert.equal(app.dismissals.length, 1, 'left swipe past 80px must dismiss the drawer')
  } finally {
    await app.cleanup()
  }
})

test('a short left drag on the global scrim springs back and suppresses the trailing click', async () => {
  const app = await mountScrim({
    page: { view: 'library', query: '' },
    fromDrawer: false,
    drawerProgress: 1
  })
  try {
    app.gesture.onStart()
    app.gesture.onMove({ dx: -32 })
    app.gesture.onEnd({ dx: -32, velocity: -0.05, cancelled: false })

    // Trailing synthetic click right after pointerup must not close the drawer.
    app.scrim().dispatchEvent(new app.window.MouseEvent('click', { bubbles: true }))
    assert.equal(app.dismissals.length, 0, 'sub-threshold swipe must spring back instead of closing')
    assert.equal(app.channelAnimateCalls.length, 1)
    assert.equal(app.channelAnimateCalls[0].target, 1)
  } finally {
    await app.cleanup()
  }
})
