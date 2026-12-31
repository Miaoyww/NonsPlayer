import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import * as React from 'react'
import { createRoot } from 'react-dom/client'
import * as jsx from 'react/jsx-runtime'
import ts from 'typescript'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import { createJsdomEnv } from './helpers/jsdom-env.mjs'

const source = readFileSync(
  new URL('../src/features/settings/pages/logs.tsx', import.meta.url),
  'utf8'
)
const compiled = ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX }
}).outputText

async function fixture({ initial = [], initialLive = [], android = false, failList = false } = {}) {
  const env = createJsdomEnv()
  let files = initial
  let live = initialLive
  const listeners = new Set()
  const calls = []
  const clears = []
  const copied = []
  const modules = {
    react: React,
    'react/jsx-runtime': jsx,
    '@tauri-apps/api/core': { isTauri: () => true },
    '@tauri-apps/plugin-clipboard-manager': {
      writeText: async (text) => {
        copied.push(text)
      }
    },
    'lucide-react': {
      Check: () => null,
      Copy: () => null,
      FolderOpen: () => null,
      RefreshCw: () => null
    },
    '@/components/ui/button': {
      Button: ({ variant: _v, size: _s, ...props }) =>
        React.createElement('button', { type: 'button', ...props })
    },
    '@/components/error-notice': {
      ErrorNotice: ({ error }) => React.createElement('p', { role: 'alert' }, error)
    },
    '@/lib/diagnostics': {
      reportCaughtError: () => {},
      getLiveLogs: () => live,
      subscribeLiveLogs: (listener) => {
        listeners.add(listener)
        return () => listeners.delete(listener)
      }
    },
    '@/lib/platform': { isAndroid: () => android },
    '@/lib/player': {
      errorText: (error) => error.message,
      nativeCall: async (command, args) => {
        calls.push([command, args])
        if (command === 'list_log_files') {
          if (failList) throw new Error('读取日志列表失败')
          return files
        }
        if (command === 'open_logs_folder' || command === 'copy_log_file') return undefined
        throw new Error(`Unexpected command: ${command}`)
      }
    },
    '../cache/cache-management': {
      clearOtherCache: async (kind) => {
        clears.push(kind)
        files = []
      }
    },
    '../shell/settings-card': {
      SettingsCard: ({ title, description, children }) =>
        React.createElement(
          'section',
          { 'data-title': title },
          React.createElement('p', {}, description),
          children
        )
    }
  }
  const exports = {}
  runInNewContext(compiled, {
    exports,
    require: (name) => {
      assert.ok(name in modules, `unexpected dependency: ${name}`)
      return modules[name]
    },
    setTimeout,
    clearTimeout
  })
  const root = createRoot(env.document.getElementById('root'))
  await React.act(async () => root.render(React.createElement(exports.LogsPage)))
  return {
    exports,
    calls,
    clears,
    copied,
    document: env.document,
    async emitLive(next) {
      live = next
      await React.act(async () => {
        for (const listener of listeners) listener()
      })
    },
    async dispose() {
      await React.act(async () => root.unmount())
      env.dom.window.close()
    }
  }
}

test('logs page lists log file metadata without reading contents and formats sizes', async () => {
  const sample = [
    {
      name: '2026-12-31_12-00-00-123.log',
      sizeBytes: 2048,
      modifiedMs: Date.UTC(2026, 11, 31, 4, 0, 0),
      active: true
    },
    {
      name: '2026-12-30_10-00-00-456.log',
      sizeBytes: 512,
      modifiedMs: null,
      active: false
    }
  ]
  const app = await fixture({ initial: sample })
  try {
    assert.deepEqual(app.calls, [['list_log_files', undefined]])
    const text = app.document.body.textContent
    assert.match(text, /共 2 个文件/)
    assert.match(text, /2026-12-31_12-00-00-123\.log/)
    assert.match(text, /当前/)
    assert.match(text, /2\.0 KB/)
    assert.match(text, /2026-12-30_10-00-00-456\.log/)
    assert.match(text, /512 B/)
    assert.match(text, /—/)
    assert.equal(app.exports.formatLogSize(1024 * 1024 * 1.5), '1.50 MB')
  } finally {
    await app.dispose()
  }
})

test('each log row copies the actual file on desktop and falls back to filename on android', async () => {
  const name = '2026-12-31_12-00-00-123.log'
  const desktop = await fixture({
    initial: [{ name, sizeBytes: 128, modifiedMs: null, active: true }]
  })
  try {
    const copyButton = desktop.document.querySelector(`button[aria-label="复制文件 ${name}"]`)
    assert.ok(copyButton)
    await React.act(async () => copyButton.click())
    assert.equal(JSON.stringify(desktop.calls.at(-1)), JSON.stringify(['copy_log_file', { name }]))
    assert.deepEqual(desktop.copied, [])
    assert.ok(desktop.document.querySelector(`button[aria-label="已复制 ${name}"]`))
  } finally {
    await desktop.dispose()
  }

  const android = await fixture({
    android: true,
    initial: [{ name, sizeBytes: 128, modifiedMs: null, active: true }]
  })
  try {
    const copyButton = android.document.querySelector(`button[aria-label="复制文件名 ${name}"]`)
    assert.ok(copyButton)
    await React.act(async () => copyButton.click())
    assert.deepEqual(android.copied, [name])
    assert.ok(!android.calls.some(([command]) => command === 'copy_log_file'))
  } finally {
    await android.dispose()
  }
})

test('live log window updates immediately when new entries arrive', async () => {
  const app = await fixture({
    initialLive: [{ id: 1, level: 'info', message: '2026-12-31 INFO startup complete' }]
  })
  try {
    const viewport = app.document.querySelector('[aria-label="实时日志"]')
    assert.match(viewport.textContent, /startup complete/)
    await app.emitLive([
      { id: 1, level: 'info', message: '2026-12-31 INFO startup complete' },
      { id: 2, level: 'warn', message: '2026-12-31 WARN cache fallback' }
    ])
    assert.match(viewport.textContent, /cache fallback/)
  } finally {
    await app.dispose()
  }
})

test('clearing logs invokes clearOtherCache logs and refreshes the table', async () => {
  const app = await fixture({
    initial: [
      { name: '2026-12-31_12-00-00-123.log', sizeBytes: 128, modifiedMs: null, active: true }
    ]
  })
  try {
    const clearButton = [...app.document.querySelectorAll('button')].find(
      (button) => button.textContent === '清理'
    )
    await React.act(async () => clearButton.click())
    assert.deepEqual(app.clears, ['logs'])
    assert.equal(app.calls.filter(([command]) => command === 'list_log_files').length, 2)
    assert.match(app.document.body.textContent, /运行日志已清理/)
    assert.match(app.document.body.textContent, /暂无日志文件/)
  } finally {
    await app.dispose()
  }
})

test('android hides open logs folder action while keeping list errors visible', async () => {
  const app = await fixture({ android: true, failList: true })
  try {
    assert.match(app.document.body.textContent, /读取日志列表失败/)
    assert.ok(
      ![...app.document.querySelectorAll('button')].some(
        (button) => button.textContent === '打开日志文件夹'
      )
    )
  } finally {
    await app.dispose()
  }
})
