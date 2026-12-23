import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import * as React from 'react'
import { createRoot } from 'react-dom/client'
import * as jsxRuntime from 'react/jsx-runtime'
import { JSDOM } from 'jsdom'
import ts from 'typescript'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'

/**
 * Real-React regression for "every swipe opens settings, no matter the direction".
 *
 * Root cause: `onOpenPage` is an inline arrow that changes identity on every render;
 * the sheet request is a monotonic counter that never returns to 0. An effect that
 * re-runs on every render and calls setOpen(true) therefore re-opens the sheet after
 * ANY re-render — including the navigate caused by a plain tab swipe.
 *
 * This mounts the actual SettingsDialog and drives the Sheet's real onOpenChange,
 * so it can assert: open on a new request, close by the user, and STAY closed across
 * an unrelated re-render with a fresh callback identity.
 */

const compiled = ts.transpileModule(
  readFileSync(
    new URL('../src/features/settings/shell/settings-dialog.tsx', import.meta.url),
    'utf8'
  ),
  { compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX } }
).outputText

async function mount() {
  const dom = new JSDOM('<div id="root"></div>')
  globalThis.window = dom.window
  globalThis.document = dom.window.document
  globalThis.IS_REACT_ACT_ENVIRONMENT = true

  const store = { request: 0, listeners: new Set(), recorded: [] }
  const sheetOpens = []
  let lastOnOpenChange = () => {}

  const modules = {
    react: React,
    'react/jsx-runtime': jsxRuntime,
    '@/lib/diagnostics': { reportCaughtError() {} },
    '@tauri-apps/api/core': { isTauri: () => false },
    '@tauri-apps/api/event': { listen: () => Promise.resolve(() => {}) },
    'lucide-react': new Proxy({}, { get: () => 'icon' }),
    'motion/react': {
      motion: new Proxy({}, { get: () => 'motion-el' }),
      useReducedMotion: () => false
    },
    '@/components/ui/button': { Button: 'button' },
    '@/components/animate-ui/components/base/dialog': {
      Dialog: 'dialog',
      DialogTrigger: 'dialog-trigger'
    },
    '@/components/workspace-dialog': { WorkspaceDialogPopup: 'workspace-dialog' },
    '@/features/settings/appearance/use-theme': { useTheme: () => ['light', () => {}] },
    './settings-content': { SettingsContent: 'settings-content' },
    '@/lib/player': { nativeCall: () => Promise.resolve({}) },
    '@/lib/platform': { isWindows: () => false },
    './settings-home': { SettingsHome: () => jsxRuntime.jsx('div', {}) },
    './settings-search': { SettingsSearch: 'settings-search' },
    './settings-search-destination': { SettingsSearchDestination: 'settings-search-destination' },
    './settings-sheet-state': {
      useSettingsSheetRequest: () =>
        React.useSyncExternalStore(
          (cb) => {
            store.listeners.add(cb)
            return () => store.listeners.delete(cb)
          },
          () => store.request,
          () => 0
        ),
      useSettingsSheetDismiss: () => 0,
      resetSettingsDrawer() {},
      isSettingsDrawerDragging: () => false,
      recordHandledSettingsSheetRequest: (id) => store.recorded.push(id)
    },
    '@/motion': {
      DrawerSurface: (props) => {
        sheetOpens.push(props.open)
        lastOnOpenChange = () => props.onClose()
        return props.open
          ? jsxRuntime.jsx('div', { 'data-drawer-open': 'true', children: props.children })
          : null
      },
      useMotionPolicy: () => ({ mode: 'full', tokens: {} })
    }
  }

  const exports = {}
  runInNewContext(compiled, {
    exports,
    console,
    window: dom.window,
    require: (name) => modules[name] ?? {}
  })

  const root = createRoot(dom.window.document.getElementById('root'))
  const trigger = React.createElement('button', { 'aria-label': 'settings' })
  // A FRESH inline arrow each time, exactly like AndroidTitlebar's render.
  const render = async (extraProps = {}) =>
    React.act(async () =>
      root.render(
        React.createElement(exports.SettingsDialog, {
          onOpenPage: () => {},
          trigger,
          ...extraProps
        })
      )
    )

  const request = async () => {
    store.request += 1
    await React.act(async () => {
      store.listeners.forEach((cb) => cb())
    })
  }

  const userClose = async () => {
    await React.act(async () => lastOnOpenChange(false))
  }

  return {
    render,
    request,
    userClose,
    isOpen: () => sheetOpens.at(-1),
    recorded: store.recorded,
    cleanup: async () => React.act(async () => root.unmount())
  }
}

test('a new request opens the sheet, and a later unrelated re-render leaves it closed', async () => {
  const app = await mount()
  try {
    await app.render()
    assert.equal(app.isOpen(), false, 'must start closed')

    // First-tab right-swipe -> a new request -> open.
    await app.request()
    assert.equal(app.isOpen(), true, 'a new request must open the sheet')

    // User closes it (X button / back / dismiss swipe all funnel through onOpenChange).
    await app.userClose()
    assert.equal(app.isOpen(), false, 'the user close must take effect')

    // A normal tab swipe navigates and re-renders the titlebar with a fresh
    // `onOpenPage` identity, but NO new request. The sheet must stay closed.
    await app.render()
    assert.equal(app.isOpen(), false, 'an unrelated re-render must NOT re-open settings')
    await app.render()
    assert.equal(app.isOpen(), false, 'and still closed on further re-renders')
  } finally {
    await app.cleanup()
  }
})

test('a second genuine request still opens the sheet after a close', async () => {
  const app = await mount()
  try {
    await app.render()
    await app.request()
    assert.equal(app.isOpen(), true)
    await app.userClose()
    assert.equal(app.isOpen(), false)

    await app.request()
    assert.equal(app.isOpen(), true, 'a new request must still work after closing')
  } finally {
    await app.cleanup()
  }
})

test('edge-swipe requests are ignored while the Android shell disables the drawer', async () => {
  const app = await mount()
  try {
    await app.render({ openEnabled: false })
    await app.request()
    assert.equal(app.isOpen(), false, 'a disabled shell must not open the settings drawer')
    assert.deepEqual(app.recorded, [1], 'the ignored request must still be marked handled')

    await app.render({ openEnabled: true })
    assert.equal(
      app.isOpen(),
      false,
      're-entering a primary page without a fresh request must not pop the drawer open'
    )

    await app.request()
    assert.equal(app.isOpen(), true, 'a fresh request after re-enabling must open the drawer')
  } finally {
    await app.cleanup()
  }
})

test('disabling the drawer while it is open closes it without remounting the component', async () => {
  const app = await mount()
  try {
    await app.render()
    await app.request()
    assert.equal(app.isOpen(), true)

    await app.render({ openEnabled: false })
    assert.equal(app.isOpen(), false, 'player mode or a subpage must dismiss an open drawer')
  } finally {
    await app.cleanup()
  }
})
