import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import ts from 'typescript'

/**
 * The settings sheet request must be a monotonic counter, not a boolean. The sheet
 * can be dismissed by a left-swipe, the X button, or the Android back key; a boolean
 * "open" flag would stay true after any of those, so the next right-swipe would be
 * silently ignored because useSyncExternalStore saw no change.
 */

const source = ts.transpileModule(
  readFileSync(
    new URL('../src/features/settings/shell/settings-sheet-state.ts', import.meta.url),
    'utf8'
  ),
  { compilerOptions: { module: ts.ModuleKind.CommonJS } }
).outputText

function loadStore() {
  const listeners = new Set()
  const exports = {}
  runInNewContext(source, {
    exports,
    console,
    require: (name) =>
      name === 'react'
        ? {
            useSyncExternalStore: (subscribe, get) => {
              listeners.add(subscribe)
              return get()
            }
          }
        : undefined
  })
  return { ...exports, listeners }
}

test('the store starts with no request', () => {
  const store = loadStore()
  assert.equal(store.useSettingsSheetRequest(), 0)
})

test('each request is a new value even without closing', () => {
  const store = loadStore()
  store.requestSettingsSheet()
  assert.equal(store.useSettingsSheetRequest(), 1)
  store.requestSettingsSheet()
  assert.equal(store.useSettingsSheetRequest(), 2)
})

test('closing the sheet does not block later requests', () => {
  const store = loadStore()
  store.requestSettingsSheet()
  const first = store.useSettingsSheetRequest()
  // Closing is local to SettingsDialog's own `open` state; the store keeps no open
  // flag, so nothing needs resetting and every later gesture is a fresh request.
  store.requestSettingsSheet()
  assert.equal(store.useSettingsSheetRequest(), first + 1)
})

test('subscribers are notified on every request', () => {
  let notified = 0
  let unsubscribe = () => {}
  const exports = {}
  runInNewContext(source, {
    exports,
    console,
    require: (name) =>
      name === 'react'
        ? {
            useSyncExternalStore: (subscribe) => {
              unsubscribe = subscribe(() => notified++)
              return 0
            }
          }
        : undefined
  })
  exports.useSettingsSheetRequest()
  exports.requestSettingsSheet()
  exports.requestSettingsSheet()
  assert.equal(notified, 2)
  unsubscribe()
})
