import nodeCrypto from 'node:crypto'
import vm from 'node:vm'

const MAX_RANDOM_BYTES = 65_536

export class MockNonsHostError extends Error {
  constructor(code, message) {
    super(String(message || code || 'internal'))
    this.name = 'NonsHostError'
    this.code = String(code || 'internal')
  }
}

function toBytes(input) {
  if (input == null) return new Uint8Array(0)
  if (typeof input === 'string') return new TextEncoder().encode(input)
  if (input instanceof Uint8Array) return new Uint8Array(input)
  if (ArrayBuffer.isView(input)) {
    return new Uint8Array(input.buffer, input.byteOffset, input.byteLength)
  }
  if (input instanceof ArrayBuffer) return new Uint8Array(input)
  throw new TypeError('expected Uint8Array, ArrayBuffer, or string')
}

export function createPluginTestHost(options = {}) {
  const storage = options.storage instanceof Map ? options.storage : new Map()
  const events = []
  const httpCalls = []
  const hostCalls = []
  const activeTimers = new Set()
  const startedAt = Date.now()

  const httpHandler =
    options.http ??
    (async (request) => {
      throw new MockNonsHostError('network', `unexpected HTTP request: ${request.url}`)
    })

  const callHandler =
    options.call ??
    (async (operation, argsJson) => {
      const args = argsJson && argsJson.trim() ? JSON.parse(argsJson) : {}
      if (operation === 'events.emit') {
        events.push(args)
        return 'null'
      }
      if (operation === 'diagnostic.report') {
        return 'null'
      }
      if (operation === 'storage.get') {
        return JSON.stringify(storage.has(args.key) ? storage.get(args.key) : null)
      }
      if (operation === 'storage.set') {
        storage.set(args.key, args.value)
        return 'null'
      }
      if (operation === 'storage.delete') {
        storage.delete(args.key)
        return 'null'
      }
      if (operation === 'runtime.info') {
        return JSON.stringify({ platform: process.platform, arch: process.arch, pid: process.pid })
      }
      throw new MockNonsHostError('permissionDenied', `unhandled plugin operation: ${operation}`)
    })

  const nonsHost = {
    sleep(ms = 0) {
      return new Promise((resolve) => {
        const timer = setTimeout(
          () => {
            activeTimers.delete(timer)
            resolve()
          },
          Math.max(0, Number(ms) || 0)
        )
        activeTimers.add(timer)
      })
    },
    utf8Encode(text) {
      return new TextEncoder().encode(String(text))
    },
    utf8Decode(input) {
      return new TextDecoder().decode(toBytes(input))
    },
    randomBytes(len) {
      const size = Number(len)
      if (!Number.isInteger(size) || size < 0 || size > MAX_RANDOM_BYTES) {
        throw new MockNonsHostError('invalidData', 'invalid randomBytes length')
      }
      return new Uint8Array(nodeCrypto.randomBytes(size))
    },
    monotonicMs() {
      return Date.now() - startedAt
    },
    async call(operation, args) {
      const argsJson = args == null ? '{}' : typeof args === 'string' ? args : JSON.stringify(args)
      hostCalls.push({ operation, args: argsJson })
      return String(await callHandler(operation, argsJson))
    },
    async httpRequest(request) {
      httpCalls.push(request)
      return httpHandler(request)
    }
  }

  return {
    nonsHost,
    storage,
    events,
    httpCalls,
    hostCalls,
    activeTimerCount: () => activeTimers.size,
    clearTimers() {
      for (const timer of activeTimers) clearTimeout(timer)
      activeTimers.clear()
    }
  }
}

/**
 * Loads a bundled QuickJS plugin backend (`backend.js`) into a persistent QuickJS-like
 * `vm.Context` sandbox (no `Buffer`/`process`/`require`/`fs`). Timers survive across
 * `call()`s and are cancelled on `shutdown()` or `dispose()`.
 */
export function loadPluginBackendInSandbox(scriptSource, options = {}) {
  const host = options.host ?? createPluginTestHost(options)
  const trackedTimers = new Set()

  const sandboxSetTimeout = (fn, delay, ...args) => {
    const id = setTimeout(
      () => {
        trackedTimers.delete(id)
        fn(...args)
      },
      Math.max(0, Number(delay) || 0)
    )
    trackedTimers.add(id)
    return id
  }
  const sandboxClearTimeout = (id) => {
    trackedTimers.delete(id)
    clearTimeout(id)
  }
  const sandboxSetInterval = (fn, delay, ...args) => {
    const id = setInterval(fn, Math.max(1, Number(delay) || 1), ...args)
    trackedTimers.add(id)
    return id
  }
  const sandboxClearInterval = (id) => {
    trackedTimers.delete(id)
    clearInterval(id)
  }

  const sandboxFetch = async (input, init = {}) => {
    const url =
      typeof input === 'string'
        ? input
        : input instanceof URL
          ? input.href
          : String(input?.url ?? input)
    const method = String(init.method ?? input?.method ?? 'GET').toUpperCase()
    const signal = init.signal ?? input?.signal ?? null
    if (signal?.aborted) {
      const err = new Error('The operation was aborted')
      err.name = 'AbortError'
      err.code = 'cancelled'
      throw err
    }
    const headersObj = new Headers(init.headers ?? input?.headers)
    const headerPairs = []
    headersObj.forEach((v, k) => headerPairs.push([k, v]))
    const res = await host.nonsHost.httpRequest({
      url,
      method,
      headers: headerPairs,
      body: init.body,
      followRedirects: init.redirect !== 'manual',
      timeoutMs: Number(init.timeoutMs) || 0
    })
    return new Response(res.body, {
      status: res.status,
      headers: res.headers
    })
  }

  const mod = { exports: {} }
  const noop = () => {}
  const contextGlobals = {
    module: mod,
    exports: mod.exports,
    nonsHost: host.nonsHost,
    NonsHostError: MockNonsHostError,
    console: { log: noop, info: noop, warn: noop, error: noop, debug: noop },
    TextEncoder,
    TextDecoder,
    URL,
    URLSearchParams,
    Headers,
    Request,
    Response,
    fetch: sandboxFetch,
    AbortController,
    AbortSignal,
    atob,
    btoa,
    queueMicrotask,
    performance: { now: () => host.nonsHost.monotonicMs() },
    crypto: {
      getRandomValues(arr) {
        const bytes = host.nonsHost.randomBytes(arr.byteLength)
        new Uint8Array(arr.buffer, arr.byteOffset, arr.byteLength).set(bytes)
        return arr
      },
      randomUUID: () => nodeCrypto.randomUUID()
    },
    setTimeout: sandboxSetTimeout,
    clearTimeout: sandboxClearTimeout,
    setInterval: sandboxSetInterval,
    clearInterval: sandboxClearInterval
  }
  contextGlobals.globalThis = contextGlobals

  const ctx = vm.createContext(contextGlobals)
  vm.runInContext(scriptSource, ctx, { filename: options.filename ?? 'backend.js' })

  const candidate =
    mod.exports && typeof mod.exports.call === 'function'
      ? mod.exports
      : contextGlobals.nonsAdapter && typeof contextGlobals.nonsAdapter.call === 'function'
        ? contextGlobals.nonsAdapter
        : typeof contextGlobals.call === 'function'
          ? {
              initialize: contextGlobals.initialize,
              shutdown: contextGlobals.shutdown,
              call: contextGlobals.call
            }
          : null

  if (!candidate || typeof candidate.call !== 'function') {
    throw new Error('JS 插件后端必须导出 call(method, args)')
  }

  const clearTimers = () => {
    for (const id of trackedTimers) {
      clearTimeout(id)
      clearInterval(id)
    }
    trackedTimers.clear()
    host.clearTimers()
  }

  const api = {
    async initialize() {
      if (typeof candidate.initialize === 'function') {
        await candidate.initialize()
      }
    },
    async shutdown() {
      clearTimers()
      if (typeof candidate.shutdown === 'function') {
        await candidate.shutdown()
      }
    },
    async call(method, args = 'null') {
      const serialized = typeof args === 'string' ? args : JSON.stringify(args)
      const result = await candidate.call(method, serialized)
      return typeof result === 'string' ? JSON.parse(result) : result
    }
  }

  return {
    api,
    host,
    context: ctx,
    activeTimerCount: () => trackedTimers.size + host.activeTimerCount(),
    dispose: clearTimers
  }
}
