import nodeCrypto from 'node:crypto'
import vm from 'node:vm'

const MAX_STATE_KEYS = 16
const MAX_STATE_VALUE_BYTES = 8 * 1024
const MAX_STATE_TOTAL_BYTES = 64 * 1024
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

export function jsonResponse(body, extra = {}) {
  const text = typeof body === 'string' ? body : JSON.stringify(body)
  return {
    status: extra.status ?? 200,
    url: extra.url ?? 'https://mock.local/api',
    headers: Object.entries({ 'content-type': 'application/json', ...(extra.headers ?? {}) }),
    body: new TextEncoder().encode(text)
  }
}

export function binaryResponse(bytes, extra = {}) {
  const data = toBytes(bytes)
  return {
    status: extra.status ?? 200,
    url: extra.url ?? 'https://mock.local/bin',
    headers: Object.entries({
      'content-type': extra.contentType ?? 'application/octet-stream',
      ...(extra.headers ?? {})
    }),
    body: data
  }
}

export function createAdapterTestHost(options = {}) {
  const permissions = {
    state: options.permissions?.state ?? true,
    credentials: options.permissions?.credentials ?? false
  }
  const state = options.state instanceof Map ? options.state : new Map()
  let credentialBytes = options.credential ? toBytes(options.credential) : new Uint8Array(0)
  const publishedCredentials = []
  const httpCalls = []
  const stateCalls = []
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
    (async (operation, args) => {
      if (operation === 'diagnostic.report' || operation === 'cache.invalidate') {
        return 'null'
      }
      throw new MockNonsHostError('permissionDenied', `unsupported host operation: ${operation}`)
    })

  function enforceStateQuota(key, value) {
    if (typeof key !== 'string' || !key || Buffer.byteLength(key) > 64) {
      throw new MockNonsHostError('invalidData', 'invalid state key')
    }
    const valBytes = Buffer.byteLength(value)
    if (valBytes > MAX_STATE_VALUE_BYTES) {
      throw new MockNonsHostError(
        'invalidData',
        `state value exceeds ${MAX_STATE_VALUE_BYTES} bytes`
      )
    }
    const next = new Map(state)
    if (value === '') next.delete(key)
    else next.set(key, value)
    if (next.size > MAX_STATE_KEYS) {
      throw new MockNonsHostError('invalidData', `state keys exceed ${MAX_STATE_KEYS}`)
    }
    let total = 0
    for (const [k, v] of next.entries()) {
      total += Buffer.byteLength(k) + Buffer.byteLength(v)
    }
    if (total > MAX_STATE_TOTAL_BYTES) {
      throw new MockNonsHostError(
        'invalidData',
        `state total exceeds ${MAX_STATE_TOTAL_BYTES} bytes`
      )
    }
  }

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
    },
    async websocketOpen() {
      throw new MockNonsHostError('unsupported', 'websocket mock not configured')
    },
    async websocketSend() {
      throw new MockNonsHostError('unsupported', 'websocket mock not configured')
    },
    async websocketClose() {},
    async nextEvent() {
      return null
    },
    async credentialRead() {
      if (!permissions.credentials)
        throw new MockNonsHostError('permissionDenied', 'permissionDenied')
      return new Uint8Array(credentialBytes)
    },
    async credentialInvalidate() {
      if (!permissions.credentials)
        throw new MockNonsHostError('permissionDenied', 'permissionDenied')
      credentialBytes = new Uint8Array(0)
    },
    async credentialReplace(data) {
      if (!permissions.credentials)
        throw new MockNonsHostError('permissionDenied', 'permissionDenied')
      credentialBytes = toBytes(data)
    },
    async credentialPublish(metadataJson, data) {
      if (!permissions.credentials)
        throw new MockNonsHostError('permissionDenied', 'permissionDenied')
      const bytes = toBytes(data)
      publishedCredentials.push({ metadata: JSON.parse(metadataJson), data: bytes })
      credentialBytes = bytes
    },
    async stateGet(key) {
      if (!permissions.state) throw new MockNonsHostError('permissionDenied', 'permissionDenied')
      stateCalls.push(['get', key])
      return state.has(key) ? state.get(key) : null
    },
    async stateSet(key, value) {
      if (!permissions.state) throw new MockNonsHostError('permissionDenied', 'permissionDenied')
      const text = String(value)
      enforceStateQuota(key, text)
      stateCalls.push(['set', key, text])
      if (text === '') state.delete(key)
      else state.set(key, text)
    }
  }

  return {
    nonsHost,
    state,
    httpCalls,
    stateCalls,
    hostCalls,
    publishedCredentials,
    activeTimerCount: () => activeTimers.size,
    clearTimers() {
      for (const timer of activeTimers) clearTimeout(timer)
      activeTimers.clear()
    },
    installGlobal() {
      const prevHost = globalThis.nonsHost
      const prevErr = globalThis.NonsHostError
      globalThis.nonsHost = nonsHost
      globalThis.NonsHostError = MockNonsHostError
      return () => {
        this.clearTimers()
        globalThis.nonsHost = prevHost
        globalThis.NonsHostError = prevErr
      }
    }
  }
}

/**
 * Evaluates a bundled QuickJS script inside a Node `vm.Context` that mirrors the host's
 * pre-installed globals and deliberately omits Node-only globals (`Buffer`, `process`,
 * `require`, `fs`, etc.) to catch environment leaks before running inside the Rust host.
 */
export function loadAdapterInSandbox(scriptSource, options = {}) {
  const host = options.host ?? createAdapterTestHost(options)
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
  vm.runInContext(scriptSource, ctx, { filename: options.filename ?? 'adapter.js' })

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
    throw new Error('JS 适配器必须导出 call(method, args)')
  }

  const clearSandboxTimers = () => {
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
      clearSandboxTimers()
      if (typeof candidate.shutdown === 'function') {
        await candidate.shutdown()
      }
    },
    async call(method, args = 'null') {
      const serialized = typeof args === 'string' ? args : JSON.stringify(args)
      const result = await candidate.call(method, serialized)
      clearSandboxTimers()
      return typeof result === 'string' ? JSON.parse(result) : result
    }
  }

  return {
    api,
    host,
    context: ctx,
    leakedTimerCount: () => trackedTimers.size + host.activeTimerCount(),
    dispose: clearSandboxTimers
  }
}
