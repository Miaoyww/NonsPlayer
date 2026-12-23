import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import ts from 'typescript'

/**
 * Regression for "every swipe opens settings, no matter the direction".
 *
 * `onOpenPage` is an inline arrow in AndroidTitlebar, so it changes identity on
 * EVERY render. With the sheet request as a monotonic counter, an effect that just
 * checks `sheetRequest !== 0` (and lists onOpenPage as a dependency) re-opens the
 * sheet on any unrelated re-render — notably the navigate caused by a normal tab
 * swipe. The effect must only react when the request counter actually changes.
 */

const source = readFileSync(
  new URL('../src/features/settings/shell/settings-dialog.tsx', import.meta.url),
  'utf8'
)

test('the open effect only depends on the request counter, not the inline callback', () => {
  // Guard the exact shape of the effect that caused the bug.
  assert.match(
    source,
    /if \(sheetRequest === handledRequest\.current\) return/,
    'must ignore re-renders that did not bring a new request'
  )
  assert.match(
    source,
    /handledRequest\.current = sheetRequest/,
    'must record the request it just handled'
  )
  const effectStart = source.indexOf('const handledRequest')
  const effectEnd = source.indexOf('const sheetDismiss')
  assert.ok(effectStart > 0 && effectEnd > effectStart, 'must find the request effect')
  const effect = source.slice(effectStart, effectEnd)
  assert.match(effect, /}, \[sheetRequest\]\)/, 'onOpenPage must not be in the dependency list')
  assert.match(
    effect,
    /recordHandledSettingsSheetRequest\?\.\(sheetRequest\)/,
    'the handled request must only be committed from the effect'
  )
  assert.doesNotMatch(effect, /if \(!onOpenPage \|\| sheetRequest === 0\) return/)
})

test('SettingsDialog no longer writes external state during render or compensates for remounts', () => {
  assert.doesNotMatch(
    source,
    /\binitialOpen\b/,
    'remount compensation must be gone from render state'
  )
  assert.doesNotMatch(
    source,
    /getLastHandledSettingsSheetRequest/,
    'the always-mounted Android dialog must not read the remount-only pending marker'
  )
  const functionStart = source.indexOf('export function SettingsDialog')
  const firstEffect = source.indexOf('useEffect(', functionStart)
  assert.ok(functionStart > 0 && firstEffect > functionStart)
  assert.doesNotMatch(
    source.slice(functionStart, firstEffect),
    /recordHandledSettingsSheetRequest/,
    'render must be pure with respect to the settings sheet store'
  )
})

test('a monotonic request counter stays non-zero after the first swipe', () => {
  // Documents WHY the `!== 0` check was wrong: after the first right-swipe the
  // counter never goes back to 0, so it can no longer be used as an open flag.
  const exports = {}
  runInNewContext(
    ts.transpileModule(
      readFileSync(
        new URL('../src/features/settings/shell/settings-sheet-state.ts', import.meta.url),
        'utf8'
      ),
      { compilerOptions: { module: ts.ModuleKind.CommonJS } }
    ).outputText,
    {
      exports,
      console,
      require: (name) =>
        name === 'react' ? { useSyncExternalStore: (_s, get) => get() } : undefined
    }
  )
  assert.equal(exports.useSettingsSheetRequest(), 0)
  exports.requestSettingsSheet()
  assert.equal(exports.useSettingsSheetRequest(), 1)
  // Closing the sheet does not reset the counter — by design.
  exports.requestSettingsSheet()
  assert.equal(exports.useSettingsSheetRequest(), 2)
})

test('requests made while unmounted are preserved and consumable on remount', () => {
  const exports = {}
  runInNewContext(
    ts.transpileModule(
      readFileSync(
        new URL('../src/features/settings/shell/settings-sheet-state.ts', import.meta.url),
        'utf8'
      ),
      { compilerOptions: { module: ts.ModuleKind.CommonJS } }
    ).outputText,
    {
      exports,
      console,
      require: (name) =>
        name === 'react' ? { useSyncExternalStore: (_s, get) => get() } : undefined
    }
  )

  exports.resetSettingsSheetStateForTests?.()
  assert.equal(exports.hasPendingSettingsSheetRequest(), false)
  assert.equal(exports.consumeSettingsSheetRequest(), false)

  // User swiped open initially
  exports.requestSettingsSheet()
  assert.equal(exports.hasPendingSettingsSheetRequest(), true)
  assert.equal(exports.consumeSettingsSheetRequest(), true)
  assert.equal(exports.hasPendingSettingsSheetRequest(), false)

  // User enters sub-settings page (SettingsDialog unmounts).
  // User exits sub-settings: requestSettingsSheet() is called while unmounted.
  exports.requestSettingsSheet()
  assert.equal(exports.hasPendingSettingsSheetRequest(), true)

  // Titlebar / SettingsDialog remounts: it can immediately consume the pending request
  assert.equal(exports.consumeSettingsSheetRequest(), true)
  assert.equal(exports.hasPendingSettingsSheetRequest(), false)
  assert.equal(exports.consumeSettingsSheetRequest(), false)
})
