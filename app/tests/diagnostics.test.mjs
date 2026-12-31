import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInThisContext } from 'node:vm'
import ts from 'typescript'

function harness(
  failLog = false,
  holdLogs = false,
  ipcFailure = { code: 'internal', message: 'database table missing', stage: 'save_queue_tracks' }
) {
  const calls = [],
    consoleLogs = [],
    completions = [],
    handlers = new Map()
  const output = ts.transpileModule(
    readFileSync(new URL('../src/lib/diagnostics.ts', import.meta.url), 'utf8'),
    { compilerOptions: { module: ts.ModuleKind.CommonJS } }
  ).outputText
  const exports = {}
  runInThisContext(`(function(exports, require, console, window) { ${output}\n })`)(
    exports,
    () => ({
      listen: async (name, callback) => {
        handlers.set(name, callback)
        return () => {}
      },
      isTauri: () => true,
      invoke: async (command, args) => {
        calls.push({ command, args })
        if (command === 'diagnostic_report') {
          if (failLog) throw new Error('disk unavailable')
          if (holdLogs) await new Promise((resolve) => completions.push(resolve))
          return
        }
        throw ipcFailure
      }
    }),
    Object.fromEntries(
      ['info', 'warn', 'error'].map((level) => [level, (...args) => consoleLogs.push(args)])
    ),
    { addEventListener: (name, callback) => handlers.set(name, callback) }
  )
  return { ...exports, calls, consoleLogs, handlers, completions }
}

test('native string failures keep one diagnostic identity through recovery boundaries', async () => {
  const app = harness(false, false, '封面文件过大')
  await assert.rejects(app.diagnosticInvoke('runtime_cover'), (error) => {
    assert.ok(error instanceof Error)
    assert.equal(error.message, '封面文件过大')
    app.reportCaughtError('cache.get', error)
    app.reportCaughtError('cover.load', error)
    return true
  })
  assert.equal(app.calls.filter((call) => call.command === 'diagnostic_report').length, 1)
  assert.match(app.calls.at(-1).args.entry.message, /封面文件过大/)
  assert.equal(app.calls.at(-1).args.entry.stackKind, 'observation')
  assert.match(app.calls.at(-1).args.entry.stack, /diagnosticInvoke/)
})

test('best-effort quote failures log as expected fallback', async () => {
  const app = harness(false, false, 'error sending request for url')
  await assert.rejects(app.diagnosticInvoke('discovery_hitokoto'))
  const entry = app.calls.at(-1).args.entry
  assert.equal(entry.level, 'info')
  assert.equal(entry.command, 'discovery_hitokoto')
  assert.equal(entry.code, 'exception')
})

test('serialized diagnostics preserve original frames and causes while removing URL secrets', () => {
  const app = harness()
  const inner = new Error('socket closed')
  inner.stack =
    'Error: socket closed\n    at connect (https://u:SECRET@example.com/assets/net.js?token=SECRET:41:8)'
  const error = new Error('cover request failed', { cause: inner })
  error.stack =
    'Error: cover request failed\n    at loadCover (http://tauri.localhost/assets/app.js:120:9)\n    at render (http://tauri.localhost/assets/app.js:250:3)'
  app.reportCaughtError('cover.load', error)
  const serialized = JSON.stringify(app.calls.at(-1).args.entry)
  const report = JSON.parse(serialized)
  assert.equal(report.stackKind, 'origin')
  assert.match(report.message, /cover request failed.*caused_by=socket closed/)
  assert.ok(!report.message.includes('at loadCover'))
  assert.match(report.stack, /loadCover \(source:\/assets\/app.js:120:9\)/)
  assert.match(report.stack, /render \(source:\/assets\/app.js:250:3\)/)
  assert.match(report.stack, /connect \(source:\/assets\/net.js:41:8\)/)
  assert.ok(!serialized.includes('SECRET'))
  assert.ok(report.stack.split('\n').length >= 5)
})

test('browser errors without error objects disclose missing origin and preserve source location', () => {
  const app = harness()
  app.installDiagnostics()
  app.handlers.get('error')({
    message: 'ResizeObserver loop completed with undelivered notifications.',
    filename: 'https://u:SECRET@example.com/assets/app.js?token=SECRET',
    lineno: 54,
    colno: 12
  })
  const report = app.calls.at(-1).args.entry
  assert.equal(report.stackKind, 'observation')
  assert.match(report.stack, /Original stack unavailable/)
  assert.equal(report.location, 'source:/assets/app.js:54:12')
  assert.ok(!JSON.stringify(report).includes('SECRET'))
})

test('diagnostic stack size is bounded by UTF-8 bytes and clearly indicates truncation', () => {
  const app = harness()
  const error = new Error('large stack')
  error.stack = `Error: large stack\n${'    at 调用 (http://tauri.localhost/assets/app.js:2:4)\n'.repeat(1000)}`
  app.reportCaughtError('large', error)
  const report = app.calls.at(-1).args.entry
  assert.ok(Buffer.byteLength(report.stack, 'utf8') <= 32 * 1024)
  assert.match(report.stack, /stack truncated/)
})

test('caught errors keep the original cause, deduplicate recovery boundaries and classify expected retries', async () => {
  const app = harness()
  let original
  try {
    await app.diagnosticInvoke('music_query')
  } catch (cause) {
    original = cause
    app.reportCaughtError('query.recover', cause)
  }
  assert.equal(original.message, 'database table missing')
  assert.equal(app.calls.filter((call) => call.command === 'diagnostic_report').length, 1)
  for (const code of [
    'staleContext',
    'cancelled',
    'cacheInvalidated',
    'writeRevisionChanged',
    'emptyLyrics'
  ]) {
    app.reportCaughtError('query.retry', { code, message: 'expected lifecycle change' })
    assert.equal(app.calls.at(-1).args.entry.level, 'info')
  }
  const cause = new Error('fallback failed')
  app.reportCaughtError('fallback', cause)
  app.reportCaughtError('page', cause)
  assert.equal(app.calls.at(-1).args.entry.level, 'error')
  assert.match(app.calls.at(-1).args.entry.message, /fallback failed/)
})

test('structured AppError detail strings and nested codes are preserved in diagnostic messages', () => {
  const app = harness()
  app.reportCaughtError('favorites.snapshot.read', {
    code: 'storage',
    detail: 'no such table: favorite_tracks'
  })
  assert.equal(app.calls.at(-1).args.entry.code, 'storage')
  assert.equal(app.calls.at(-1).args.entry.message, 'no such table: favorite_tracks')

  app.reportCaughtError('music.query', {
    code: 'music',
    detail: { code: 'notFound', retryAfterMs: null }
  })
  assert.equal(app.calls.at(-1).args.entry.code, 'music')
  assert.equal(app.calls.at(-1).args.entry.message, 'notFound')
})

test('cache invalidations retain safe operation context while omitting their stack once', () => {
  const app = harness()
  const error = Object.assign(new Error('缓存请求已失效，请重试。'), {
    code: 'cacheInvalidated',
    stage: 'clear',
    attempt: 2,
    attempts: 3
  })
  error.stack =
    'Error: 缓存请求已失效，请重试。\n    at load (https://example.com/assets/app.js?token=SECRET:4:2)'
  const context = {
    command: 'music_query',
    source: 'netease',
    operation: 'librarySummary',
    location: 'app/src/lib/runtime-cache.ts',
    trigger: 'music-changed'
  }
  app.reportCaughtError('runtime-cache', error, context)
  app.reportCaughtError('scoped-query', error, context)
  const entries = app.calls
    .filter((call) => call.command === 'diagnostic_report')
    .map((call) => call.args.entry)
  assert.equal(entries.length, 1)
  assert.deepEqual(
    {
      level: entries[0].level,
      command: entries[0].command,
      source: entries[0].source,
      operation: entries[0].operation,
      code: entries[0].code,
      stage: entries[0].stage,
      message: entries[0].message,
      location: entries[0].location
    },
    {
      level: 'info',
      command: 'music_query',
      source: 'netease',
      operation: 'librarySummary',
      code: 'cacheInvalidated',
      stage: 'clear',
      message: '缓存请求已失效，请重试。; trigger=music-changed; attempt=2/3',
      location: 'app/src/lib/runtime-cache.ts'
    }
  )
  assert.equal(entries[0].stack, undefined)
  assert.equal(entries[0].stackKind, undefined)
  assert.ok(!JSON.stringify(entries[0]).includes('SECRET'))
})

test('concise business probes preserve their structured fields without capture stacks', () => {
  const app = harness()
  app.reportDiagnostic({
    level: 'info',
    command: 'music_query',
    source: 'netease',
    operation: 'libraryCollections',
    code: 'ok',
    stage: 'complete',
    message: 'kind=playlist; filter=liked; offset=0; items=0; more=true',
    concise: true
  })
  const entry = app.calls.at(-1).args.entry
  assert.equal(entry.concise, true)
  assert.equal(entry.stage, 'complete')
  assert.equal(entry.stack, undefined)
  assert.equal(entry.stackKind, undefined)

  app.reportDiagnostic({
    level: 'warn',
    command: 'music_query',
    source: 'netease',
    operation: 'libraryCollections',
    code: 'network',
    stage: 'failed',
    message: 'kind=playlist; filter=liked; offset=30',
    concise: true
  })
  const failed = app.calls.at(-1).args.entry
  assert.equal(failed.level, 'warn')
  assert.equal(failed.code, 'network')
  assert.equal(failed.concise, true)
  assert.equal(failed.stack, undefined)
})

test('a burst stays bounded and records an overflow count after the sink recovers', async () => {
  const app = harness(false, true)
  for (let i = 0; i < 100; i++) {
    app.reportCaughtError('burst', new Error(`failure ${i}`))
  }
  assert.ok(app.completions.length <= 16)
  for (let round = 0; round < 10; round++) {
    app.completions.splice(0).forEach((resolve) => resolve())
    await new Promise((resolve) => setTimeout(resolve, 140))
  }
  const entries = app.calls
    .filter((call) => call.command === 'diagnostic_report')
    .map((call) => call.args.entry)
  const summary = entries.find((entry) => entry.code === 'diagnosticOverflow')
  assert.ok(summary, 'overflow must leave a file diagnostic')
  const dropped = Number(summary.message.match(/dropped=(\d+)/)?.[1])
  assert.ok(dropped > 0)
  assert.equal(entries.filter((entry) => entry.operation === 'burst').length + dropped, 100)
})

test('handled music failures log operation, source, duration and code without request payloads', async () => {
  const app = harness()
  await assert.rejects(
    app.diagnosticInvoke('music_query', {
      source: 'netease',
      request: { operation: 'tracks', cookie: 'SECRET' }
    }),
    { code: 'internal' }
  )
  const report = app.calls.find((call) => call.command === 'diagnostic_report').args.entry
  assert.equal(report.command, 'music_query')
  assert.equal(report.source, 'netease')
  assert.equal(report.operation, 'tracks')
  assert.equal(report.code, 'internal')
  assert.equal(report.message, 'database table missing')
  assert.equal(report.stage, 'save_queue_tracks')
  assert.equal(report.level, 'error')
  assert.ok(report.elapsedMs >= 0)
  assert.ok(!JSON.stringify(report).includes('SECRET'))
  assert.equal(app.consoleLogs.length, 1)
})

test('redaction removes URLs, credential tails, JSON payloads and log line injection', () => {
  const app = harness()
  for (const text of [
    'failed https://u:SECRET@example.com/path?token=SECRET',
    'request failed Cookie: session=SECRET; more=SECRET',
    'request failed Authorization: Bearer SECRET',
    'response {"data":"SECRET"}',
    'failed token=SECRET',
    'failed credential: SECRET',
    'failed\nCookie: SECRET',
    'invalid type: string "SECRET", expected a boolean at line 1 column 8',
    'invalid value: string "SECRET\\"more", expected a number',
    'unknown variant "SECRET", expected `ok` or `error`',
    'invalid type: string "SECRET'
  ])
    assert.ok(!app.redactDiagnostic(text).includes('SECRET'))
  assert.ok(!app.redactDiagnostic('bad\nforged log').includes('\n'))
  assert.equal(
    app.redactDiagnostic('credential store denied access'),
    'credential store denied access'
  )
  assert.match(
    app.redactDiagnostic('invalid type: string "SECRET", expected a boolean'),
    /expected a boolean/
  )
})

test('unhandled errors are reported and a failed log sink never rejects or recurses', async () => {
  const app = harness(true)
  app.installDiagnostics()
  app.handlers.get('error')({ error: new Error('render failed'), message: 'render failed' })
  app.handlers.get('unhandledrejection')({ reason: { code: 'staleContext' } })
  await new Promise((resolve) => setImmediate(resolve))
  assert.equal(app.calls.length, 2)
  assert.equal(app.calls[1].args.entry.level, 'info')
  assert.equal(app.calls[1].args.entry.code, 'staleContext')
  assert.equal(app.consoleLogs.length, 4)
})

test('native reasons reach the browser console without being submitted back to the host', async () => {
  const app = harness()
  app.installDiagnostics()
  app.handlers.get('log://log')({
    payload: { level: 5, message: 'save_queue_tracks: database table missing' }
  })
  assert.equal(app.calls.length, 0)
  assert.match(app.consoleLogs[0][1], /database table missing/)
  app.handlers.get('log://log')({
    payload: { level: 5, message: '2026-10-15 ERROR nons::webview command=music_queue_tracks' }
  })
  assert.equal(app.consoleLogs.length, 1)
})

test('live log buffer keeps bounded single-line entries including webview logs', () => {
  const app = harness()
  app.installDiagnostics()
  let notified = 0
  const unsubscribe = app.subscribeLiveLogs(() => {
    notified++
  })
  const emit = app.handlers.get('log://log')
  emit({ payload: { level: 4, message: 'line one\nline two' } })
  emit({ payload: { level: 3, message: '2026-12-31 INFO nons::webview command=ping' } })
  assert.equal(notified, 2)
  assert.equal(app.getLiveLogs().length, 2)
  assert.equal(app.getLiveLogs()[0].level, 'warn')
  assert.equal(app.getLiveLogs()[0].message, 'line one line two')
  assert.equal(app.getLiveLogs()[1].level, 'info')
  assert.match(app.getLiveLogs()[1].message, /nons::webview command=ping/)
  for (let i = 0; i < 120; i++) {
    emit({ payload: { level: 3, message: `entry ${i}` } })
  }
  assert.equal(app.getLiveLogs().length, 100)
  assert.equal(app.getLiveLogs().at(-1).message, 'entry 119')
  unsubscribe()
  emit({ payload: { level: 3, message: 'after unsubscribe' } })
  assert.equal(notified, 122)
})

test('rateLimited errors log as warn and retain retryAfterMs without error escalation', async () => {
  const app = harness(false, false, { code: 'rateLimited', retryAfterMs: 1417 })
  await assert.rejects(
    app.diagnosticInvoke('music_account', {
      source: 'qqmusic',
      request: { operation: 'beginLogin' }
    })
  )
  const invoked = app.calls.at(-1).args.entry
  assert.equal(invoked.level, 'warn')
  assert.equal(invoked.code, 'rateLimited')
  assert.match(invoked.message, /retryAfterMs=1417/)

  app.reportCaughtError('account.login', { code: 'rateLimited', retryAfterMs: 900 })
  const caught = app.calls.at(-1).args.entry
  assert.equal(caught.level, 'warn')
  assert.equal(caught.code, 'rateLimited')
  assert.match(caught.message, /retryAfterMs=900/)
})
