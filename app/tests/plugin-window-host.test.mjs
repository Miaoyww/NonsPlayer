import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import React, { act } from 'react'
import { createRoot } from 'react-dom/client'
import * as jsx from 'react/jsx-runtime'
import { JSDOM } from 'jsdom'
import ts from 'typescript'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'

function loadWindowHost(modules, domWindow) {
  const exports = {}
  const { outputText } = ts.transpileModule(
    readFileSync(new URL('../src/plugins/window-host.tsx', import.meta.url), 'utf8'),
    { compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX } }
  )
  runInNewContext(outputText, {
    exports,
    window: domWindow,
    URLSearchParams: domWindow.URLSearchParams,
    require: (name) => modules[name]
  })
  return exports
}

test('applyPluginWindowEvent enforces namespace validation and 64-entry FIFO cap', () => {
  const dom = new JSDOM('<!doctype html>', { url: 'http://localhost/?pluginWindow=demo' })
  const { applyPluginWindowEvent } = loadWindowHost(
    {
      react: React,
      'react/jsx-runtime': jsx,
      '@tauri-apps/api/event': { listen: async () => () => {} },
      '@/lib/player': {
        connectPlayer: async () => () => {},
        errorText: String,
        nativeCall: async () => []
      },
      '@/lib/diagnostics': { reportCaughtError() {} },
      '@/features/settings/appearance/use-theme': { useTheme() {} },
      '@/features/workspace/music-navigation': {
        MusicNavigationStateProvider: ({ children }) => children
      },
      './host': { pluginResourceUrl: () => '' },
      './scope': { PluginScope: React.createContext(null) }
    },
    dom.window
  )

  let notifications = 0
  const scope = {
    descriptor: { manifest: { id: 'demo' }, generation: 2 },
    active: true,
    events: new Map(),
    listeners: new Set([() => notifications++])
  }

  assert.equal(
    applyPluginWindowEvent(scope, 'demo', 2, {
      pluginId: 'demo',
      generation: 2,
      event: 'tick',
      namespace: 'plugin:other:tick',
      payload: 1
    }),
    false,
    'mismatched namespace must be rejected'
  )
  assert.equal(
    applyPluginWindowEvent(scope, 'demo', 2, {
      pluginId: 'demo',
      generation: 2,
      event: 'tick',
      namespace: '',
      payload: 1
    }),
    false,
    'missing namespace must be rejected'
  )
  assert.equal(scope.events.size, 0)
  assert.equal(notifications, 0)

  for (let i = 0; i < 66; i++) {
    assert.equal(
      applyPluginWindowEvent(scope, 'demo', 2, {
        pluginId: 'demo',
        generation: 2,
        event: `ev-${i}`,
        namespace: `plugin:demo:ev-${i}`,
        payload: i
      }),
      true
    )
  }
  assert.equal(scope.events.size, 64)
  assert.equal(scope.events.has('ev-0'), false, 'oldest event evicted FIFO')
  assert.equal(scope.events.has('ev-1'), false, 'second oldest event evicted FIFO')
  assert.equal(scope.events.get('ev-2'), 2)
  assert.equal(scope.events.get('ev-65'), 65)
  assert.equal(notifications, 66)

  // Updating an existing event key must not evict other entries.
  applyPluginWindowEvent(scope, 'demo', 2, {
    pluginId: 'demo',
    generation: 2,
    event: 'ev-2',
    namespace: 'plugin:demo:ev-2',
    payload: 200
  })
  assert.equal(scope.events.size, 64)
  assert.equal(scope.events.get('ev-2'), 200)
  assert.equal(scope.events.has('ev-3'), true)
  dom.window.close()
})

test('window-host subscribes to plugins-changed before reading plugin_list without polling', async () => {
  const dom = new JSDOM('<div id="root"></div>', {
    url: 'http://localhost/?pluginWindow=demo&generation=2&window=panel'
  })
  const previous = {
    window: globalThis.window,
    document: globalThis.document,
    act: globalThis.IS_REACT_ACT_ENVIRONMENT
  }
  Object.assign(globalThis, {
    window: dom.window,
    document: dom.window.document,
    IS_REACT_ACT_ENVIRONMENT: true
  })

  const order = []
  const listeners = new Map()
  let loaded = false
  let pluginListCalls = 0
  const { default: PluginWindowHost } = loadWindowHost(
    {
      react: React,
      'react/jsx-runtime': jsx,
      '@tauri-apps/api/event': {
        listen: async (event, callback) => {
          order.push(`listen:${event}`)
          listeners.set(event, callback)
          return () => listeners.delete(event)
        }
      },
      '@/lib/player': {
        connectPlayer: async () => () => {},
        errorText: (cause) => (cause instanceof Error ? cause.message : String(cause)),
        nativeCall: async (command) => {
          order.push(`call:${command}`)
          if (command === 'plugin_list') {
            pluginListCalls++
            return [
              {
                enabled: true,
                loaded,
                generation: loaded ? 2 : 1,
                manifest: {
                  id: 'demo',
                  frontend: null,
                  permissions: ['window:manage'],
                  contributes: { windows: [{ id: 'panel', export: 'Panel' }] }
                }
              }
            ]
          }
          return null
        }
      },
      '@/lib/diagnostics': { reportCaughtError() {} },
      '@/features/settings/appearance/use-theme': { useTheme() {} },
      '@/features/workspace/music-navigation': {
        MusicNavigationStateProvider: ({ children }) => children
      },
      './host': { pluginResourceUrl: () => '' },
      './scope': { PluginScope: React.createContext(null) }
    },
    dom.window
  )

  const root = createRoot(document.getElementById('root'))
  try {
    await act(async () => root.render(React.createElement(PluginWindowHost)))
    assert.deepEqual(order.slice(0, 2), ['listen:plugins-changed', 'call:plugin_list'])
    assert.equal(pluginListCalls, 1)

    // Waiting 250ms must not poll plugin_list in a 100ms loop.
    await act(async () => new Promise((resolve) => setTimeout(resolve, 250)))
    assert.equal(pluginListCalls, 1, 'must wait for plugins-changed instead of polling')

    // Emitting plugins-changed triggers a check and advances to manifest validation.
    loaded = true
    await act(async () => {
      listeners.get('plugins-changed')?.({ payload: null })
      await new Promise(setImmediate)
    })
    assert.equal(pluginListCalls, 2)
    assert.match(
      document.querySelector('[role="alert"]')?.textContent ?? '',
      /声明或加载代次已失效/
    )
  } finally {
    await act(async () => root.unmount())
    dom.window.close()
    Object.assign(globalThis, {
      window: previous.window,
      document: previous.document,
      IS_REACT_ACT_ENVIRONMENT: previous.act
    })
  }
})
