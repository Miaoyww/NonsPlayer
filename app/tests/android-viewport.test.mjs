import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import ts from 'typescript'
import { createJsdomEnv } from './helpers/jsdom-env.mjs'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'

function transpile(relativePath) {
  return ts.transpileModule(readFileSync(new URL(relativePath, import.meta.url), 'utf8'), {
    compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX }
  }).outputText
}

test('android-viewport reads native orientation and keyboard dataset when nativeViewport is active', () => {
  const env = createJsdomEnv('<div id="root"></div>')
  const { window, document } = env
  document.documentElement.dataset.nativeViewport = 'true'
  document.documentElement.dataset.orientation = 'landscape'
  document.documentElement.dataset.keyboardOpen = 'true'
  document.documentElement.dataset.landscapeCompact = 'true'

  const exports = {}
  runInNewContext(transpile('../src/lib/android-viewport.ts'), {
    exports,
    console,
    window,
    document,
    MutationObserver: window.MutationObserver,
    require: (name) => {
      if (name === 'react') {
        return { useSyncExternalStore: (_sub, snap) => snap() }
      }
      if (name === './platform') return { isAndroid: () => true }
      return {}
    }
  })

  try {
    const cleanup = exports.installAndroidViewportSync()
    assert.deepEqual(
      { ...exports.getAndroidViewportState() },
      {
        orientation: 'landscape',
        keyboardOpen: true,
        landscapeCompact: true
      }
    )
    cleanup()
  } finally {
    env.dom.window.close()
  }
})

test('android-viewport fallback keeps portrait orientation when soft keyboard shrinks viewport height', () => {
  const env = createJsdomEnv('<input id="search" type="search" />')
  const { window, document } = env
  Object.defineProperty(window, 'innerWidth', { value: 412, configurable: true })
  Object.defineProperty(window, 'innerHeight', { value: 915, configurable: true })
  Object.defineProperty(window, 'screen', {
    value: { orientation: { type: 'portrait-primary' } },
    configurable: true
  })

  const exports = {}
  runInNewContext(transpile('../src/lib/android-viewport.ts'), {
    exports,
    console,
    window,
    document,
    MutationObserver: window.MutationObserver,
    require: (name) => {
      if (name === 'react') {
        return { useSyncExternalStore: (_sub, snap) => snap() }
      }
      if (name === './platform') return { isAndroid: () => true }
      return {}
    }
  })

  try {
    const cleanup = exports.installAndroidViewportSync()
    assert.deepEqual(
      { ...exports.getAndroidViewportState() },
      {
        orientation: 'portrait',
        keyboardOpen: false,
        landscapeCompact: false
      }
    )

    // Simulate soft keyboard opening: height drops below width, input has focus.
    const input = document.getElementById('search')
    input.focus()
    Object.defineProperty(window, 'innerHeight', { value: 360, configurable: true })
    window.dispatchEvent(new window.Event('resize'))

    assert.deepEqual(
      { ...exports.getAndroidViewportState() },
      {
        orientation: 'portrait',
        keyboardOpen: true,
        landscapeCompact: false
      }
    )
    assert.equal(document.documentElement.dataset.orientation, 'portrait')
    assert.equal(document.documentElement.dataset.keyboardOpen, 'true')
    cleanup()
  } finally {
    env.dom.window.close()
  }
})
