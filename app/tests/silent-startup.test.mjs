import { errorNoticeModule } from './helpers/error-notice.mjs'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import * as React from 'react'
import * as jsx from 'react/jsx-runtime'
import { createRoot } from 'react-dom/client'
import { JSDOM } from 'jsdom'
import ts from 'typescript'

test('silent startup stays hidden until autostart is enabled, then loads and saves', async () => {
  const dom = new JSDOM('<div id="root"></div>')
  globalThis.window = dom.window
  globalThis.document = dom.window.document
  globalThis.IS_REACT_ACT_ENVIRONMENT = true
  let enabled = false
  let fail = false
  let toggle
  const calls = []
  let autostartEnabled = false
  const autostartListeners = new Set()
  const modules = {
    react: React,
    'react/jsx-runtime': jsx,
    '@tauri-apps/api/core': { isTauri: () => true },
    '@/components/ui/switch': {
      Switch: ({ onCheckedChange, ...props }) => {
        toggle = onCheckedChange
        return React.createElement('input', { ...props, type: 'checkbox', readOnly: true })
      }
    },
    '../shell/settings-card': {
      SettingsCard: ({ children }) => React.createElement('div', {}, children)
    },
    './autostart-status': {
      getAutostartEnabled: () => autostartEnabled,
      subscribeAutostartEnabled: (listener) => {
        autostartListeners.add(listener)
        return () => autostartListeners.delete(listener)
      }
    },
    '@/lib/player': {
      errorText: (e) => e.message,
      nativeCall: async (command, args) => {
        calls.push([command, args])
        if (command === 'set_silent_startup') {
          if (fail) throw Error('写入失败')
          enabled = args.enabled
        }
        return enabled
      }
    }
  }
  const exports = {}
  runInNewContext(
    ts.transpileModule(
      readFileSync(
        new URL('../src/features/settings/general/silent-startup-switch.tsx', import.meta.url),
        'utf8'
      ),
      {
        compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX }
      }
    ).outputText,
    {
      exports,
      window,
      require: (name) => (name === '@/components/error-notice' ? errorNoticeModule : modules[name])
    }
  )
  const root = createRoot(document.getElementById('root'))
  try {
    await React.act(async () => root.render(React.createElement(exports.SilentStartupSwitch)))
    assert.equal(document.querySelector('input'), null)
    assert.deepEqual(calls, [])

    await React.act(async () => {
      autostartEnabled = true
      for (const listener of autostartListeners) listener()
    })
    assert.deepEqual(calls, [['silent_startup', undefined]])
    assert.equal(document.querySelector('input').checked, false)

    await React.act(async () => toggle(true))
    assert.equal(calls.at(-1)[0], 'set_silent_startup')
    assert.equal(calls.at(-1)[1].enabled, true)
    assert.equal(document.querySelector('input').checked, true)

    fail = true
    await React.act(async () => toggle(false))
    assert.equal(document.querySelector('input').checked, true)
    assert.match(document.querySelector('[role="alert"]').textContent, /写入失败/)
    assert.equal(calls.filter(([command]) => command === 'set_silent_startup').length, 2)

    await React.act(async () => {
      autostartEnabled = false
      for (const listener of autostartListeners) listener()
    })
    assert.equal(document.querySelector('input'), null)
  } finally {
    await React.act(async () => root.unmount())
    dom.window.close()
    delete globalThis.window
    delete globalThis.document
    delete globalThis.IS_REACT_ACT_ENVIRONMENT
  }
})
