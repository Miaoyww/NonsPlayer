// Pre-installed standard Web/WinterCG globals and runtime bridge for QuickJS-NG.
// Executed once per AsyncContext before loading guest code. Internal host primitives
// stay encapsulated in this closure so guest code cannot overwrite or forge them.
;(function __nonsBootstrap(internal) {
  'use strict'

  const {
    timerAlloc,
    timerWait,
    timerClear,
    utf8Encode,
    utf8Decode,
    randomBytes,
    monotonicMs,
    httpRequest,
    httpCancel
  } = internal

  // CommonJS module/exports
  globalThis.module = { exports: {} }
  globalThis.exports = globalThis.module.exports

  // Silent console (diagnostics use rate-limited nonsHost.call('diagnostic.report', ...))
  if (typeof globalThis.console === 'undefined') {
    const noop = () => {}
    globalThis.console = {
      log: noop,
      info: noop,
      warn: noop,
      error: noop,
      debug: noop
    }
  }

  // Structured host error class
  class NonsHostError extends Error {
    constructor(code, message) {
      super(String(message || code || 'internal'))
      this.name = 'NonsHostError'
      this.code = String(code || 'internal')
    }
  }
  globalThis.NonsHostError = NonsHostError

  function createAbortError(message) {
    const err = new Error(String(message || 'The operation was aborted'))
    err.name = 'AbortError'
    err.code = 'cancelled'
    return err
  }

  function createTimeoutError(message) {
    const err = new Error(String(message || 'The operation timed out'))
    err.name = 'TimeoutError'
    err.code = 'timeout'
    return err
  }

  function toUint8Array(input) {
    if (input == null) return new Uint8Array(0)
    if (input instanceof Uint8Array) return input
    if (ArrayBuffer.isView(input)) {
      return new Uint8Array(input.buffer, input.byteOffset, input.byteLength)
    }
    if (input instanceof ArrayBuffer) return new Uint8Array(input)
    return new Uint8Array(input)
  }

  // TextEncoder / TextDecoder
  if (typeof globalThis.TextEncoder === 'undefined') {
    globalThis.TextEncoder = class TextEncoder {
      get encoding() {
        return 'utf-8'
      }
      encode(input = '') {
        return utf8Encode(String(input))
      }
    }
  }

  if (typeof globalThis.TextDecoder === 'undefined') {
    globalThis.TextDecoder = class TextDecoder {
      constructor(label = 'utf-8') {
        const normalized = String(label || 'utf-8')
          .trim()
          .toLowerCase()
        if (normalized !== 'utf-8' && normalized !== 'utf8') {
          throw new RangeError('Unsupported TextDecoder encoding: ' + label)
        }
        this._encoding = 'utf-8'
      }
      get encoding() {
        return this._encoding
      }
      decode(input) {
        if (input == null) return ''
        return utf8Decode(toUint8Array(input))
      }
    }
  }

  // queueMicrotask
  if (typeof globalThis.queueMicrotask === 'undefined') {
    globalThis.queueMicrotask = function queueMicrotask(callback) {
      if (typeof callback !== 'function') {
        throw new TypeError('queueMicrotask callback must be a function')
      }
      Promise.resolve().then(() => callback())
    }
  }

  // Base64 (atob / btoa)
  const B64_CHARS = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/'
  const B64_LOOKUP = new Int16Array(128).fill(-1)
  for (let i = 0; i < B64_CHARS.length; i++) {
    B64_LOOKUP[B64_CHARS.charCodeAt(i)] = i
  }

  if (typeof globalThis.btoa === 'undefined') {
    globalThis.btoa = function btoa(input) {
      const text = String(input)
      const len = text.length
      let out = ''
      for (let i = 0; i < len; i += 3) {
        const c1 = text.charCodeAt(i)
        const c2 = i + 1 < len ? text.charCodeAt(i + 1) : 0
        const c3 = i + 2 < len ? text.charCodeAt(i + 2) : 0
        if (c1 > 255 || c2 > 255 || c3 > 255) {
          const err = new Error(
            'InvalidCharacterError: The string to be encoded contains characters outside of the Latin1 range.'
          )
          err.name = 'InvalidCharacterError'
          throw err
        }
        const n = (c1 << 16) | (c2 << 8) | c3
        out += B64_CHARS[(n >> 18) & 63]
        out += B64_CHARS[(n >> 12) & 63]
        out += i + 1 < len ? B64_CHARS[(n >> 6) & 63] : '='
        out += i + 2 < len ? B64_CHARS[n & 63] : '='
      }
      return out
    }
  }

  if (typeof globalThis.atob === 'undefined') {
    globalThis.atob = function atob(input) {
      let text = String(input).replace(/[\t\n\f\r ]+/g, '')
      if (text.length % 4 === 1) {
        const err = new Error('InvalidCharacterError: Invalid base64 string')
        err.name = 'InvalidCharacterError'
        throw err
      }
      let pad = 0
      if (text.endsWith('==')) {
        pad = 2
        text = text.slice(0, -2)
      } else if (text.endsWith('=')) {
        pad = 1
        text = text.slice(0, -1)
      }
      let out = ''
      let buffer = 0
      let bits = 0
      for (let i = 0; i < text.length; i++) {
        const code = text.charCodeAt(i)
        const val = code < 128 ? B64_LOOKUP[code] : -1
        if (val < 0) {
          const err = new Error('InvalidCharacterError: Invalid base64 character')
          err.name = 'InvalidCharacterError'
          throw err
        }
        buffer = (buffer << 6) | val
        bits += 6
        if (bits >= 8) {
          bits -= 8
          out += String.fromCharCode((buffer >> bits) & 255)
        }
      }
      void pad
      return out
    }
  }

  // Timers (Tokio-backed with encapsulated cancellation)
  const activeTimers = new Map()

  globalThis.setTimeout = function setTimeout(fn, delay, ...args) {
    if (typeof fn !== 'function') {
      throw new TypeError('setTimeout callback must be a function')
    }
    const ms = Number(delay)
    const id = timerAlloc()
    activeTimers.set(id, true)
    timerWait(id, Number.isFinite(ms) ? ms : 0).then((fired) => {
      if (!fired || !activeTimers.has(id)) return
      activeTimers.delete(id)
      timerClear(id)
      fn(...args)
    })
    return id
  }

  globalThis.clearTimeout = function clearTimeout(id) {
    if (id == null) return
    const num = Number(id)
    if (!Number.isFinite(num)) return
    activeTimers.delete(num)
    timerClear(num)
  }

  globalThis.setInterval = function setInterval(fn, delay, ...args) {
    if (typeof fn !== 'function') {
      throw new TypeError('setInterval callback must be a function')
    }
    const ms = Number(delay)
    const safeMs = Number.isFinite(ms) && ms > 0 ? ms : 1
    const id = timerAlloc()
    activeTimers.set(id, true)
    const step = () => {
      timerWait(id, safeMs).then((fired) => {
        if (!fired || !activeTimers.has(id)) return
        fn(...args)
        if (activeTimers.has(id)) {
          step()
        }
      })
    }
    step()
    return id
  }

  globalThis.clearInterval = globalThis.clearTimeout

  function clearAllTimers() {
    for (const id of activeTimers.keys()) {
      timerClear(id)
    }
    activeTimers.clear()
  }

  // performance
  if (typeof globalThis.performance === 'undefined') {
    globalThis.performance = {
      now() {
        return monotonicMs()
      }
    }
  }

  // crypto (getRandomValues + randomUUID)
  const HEX = Array.from({ length: 256 }, (_, i) => i.toString(16).padStart(2, '0'))

  function isValidRandomTarget(value) {
    if (!ArrayBuffer.isView(value)) return false
    if (
      value instanceof DataView ||
      value instanceof Float32Array ||
      value instanceof Float64Array
    ) {
      return false
    }
    return true
  }

  if (typeof globalThis.crypto === 'undefined') {
    globalThis.crypto = {
      getRandomValues(typedArray) {
        if (!isValidRandomTarget(typedArray)) {
          throw new TypeError('crypto.getRandomValues requires an integer TypedArray')
        }
        if (typedArray.byteLength > 65536) {
          const err = new Error('QuotaExceededError: max 65536 bytes')
          err.name = 'QuotaExceededError'
          throw err
        }
        const bytes = randomBytes(typedArray.byteLength)
        new Uint8Array(typedArray.buffer, typedArray.byteOffset, typedArray.byteLength).set(bytes)
        return typedArray
      },
      randomUUID() {
        const bytes = randomBytes(16)
        bytes[6] = (bytes[6] & 0x0f) | 0x40
        bytes[8] = (bytes[8] & 0x3f) | 0x80
        return (
          HEX[bytes[0]] +
          HEX[bytes[1]] +
          HEX[bytes[2]] +
          HEX[bytes[3]] +
          '-' +
          HEX[bytes[4]] +
          HEX[bytes[5]] +
          '-' +
          HEX[bytes[6]] +
          HEX[bytes[7]] +
          '-' +
          HEX[bytes[8]] +
          HEX[bytes[9]] +
          '-' +
          HEX[bytes[10]] +
          HEX[bytes[11]] +
          HEX[bytes[12]] +
          HEX[bytes[13]] +
          HEX[bytes[14]] +
          HEX[bytes[15]]
        )
      }
    }
  }

  // URL / URLSearchParams
  function safeDecodeQuery(text) {
    try {
      return decodeURIComponent(String(text).replace(/\+/g, ' '))
    } catch (_) {
      return String(text)
    }
  }

  function encodeQueryComponent(text) {
    return encodeURIComponent(String(text)).replace(/%20/g, '+')
  }

  function normalizePathname(pathname) {
    const text = String(pathname || '/')
    const leading = text.startsWith('/')
    const trailing = text.endsWith('/')
    const parts = []
    for (const part of text.split('/')) {
      if (!part || part === '.') continue
      if (part === '..') {
        if (parts.length) parts.pop()
        continue
      }
      parts.push(part)
    }
    let out = (leading ? '/' : '') + parts.join('/')
    if (trailing && !out.endsWith('/')) out += '/'
    if (!out.startsWith('/')) out = '/' + out
    return out || '/'
  }

  function splitUrlParts(text) {
    let rest = String(text).trim()
    let hash = ''
    let search = ''
    const hashAt = rest.indexOf('#')
    if (hashAt >= 0) {
      hash = rest.slice(hashAt + 1)
      rest = rest.slice(0, hashAt)
    }
    const queryAt = rest.indexOf('?')
    if (queryAt >= 0) {
      search = rest.slice(queryAt + 1)
      rest = rest.slice(0, queryAt)
    }
    return { rest, search, hash }
  }

  function parseAbsoluteUrl(text) {
    const match = /^([a-zA-Z][a-zA-Z0-9+.-]*):(?:\/\/([^/]*))?([\s\S]*)$/.exec(text)
    if (!match) return null
    const protocol = match[1].toLowerCase() + ':'
    let authority = match[2] || ''
    let pathname = match[3] || (authority ? '/' : '')
    if (!pathname.startsWith('/') && authority) pathname = '/' + pathname
    let username = ''
    let password = ''
    const at = authority.lastIndexOf('@')
    if (at >= 0) {
      const info = authority.slice(0, at)
      authority = authority.slice(at + 1)
      const colon = info.indexOf(':')
      if (colon >= 0) {
        username = safeDecodeQuery(info.slice(0, colon))
        password = safeDecodeQuery(info.slice(colon + 1))
      } else {
        username = safeDecodeQuery(info)
      }
    }
    let hostname = authority.toLowerCase()
    let port = ''
    if (hostname.startsWith('[')) {
      const closeBracket = hostname.indexOf(']')
      if (closeBracket >= 0) {
        const after = hostname.slice(closeBracket + 1)
        if (after.startsWith(':')) {
          port = after.slice(1)
          hostname = hostname.slice(0, closeBracket + 1)
        }
      }
    } else {
      const portMatch = /^(.*):(\d+)$/.exec(hostname)
      if (portMatch) {
        hostname = portMatch[1]
        port = portMatch[2]
      }
    }
    return {
      protocol,
      username,
      password,
      hostname,
      port,
      pathname: normalizePathname(pathname)
    }
  }

  function resolveRelativeUrl(base, input) {
    const target = String(input || '')
    if (/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(target)) return target
    if (target.startsWith('//')) return base.protocol + target
    if (target.startsWith('/')) {
      const parts = splitUrlParts(target)
      return (
        base.protocol +
        '//' +
        base.host +
        normalizePathname(parts.rest) +
        (parts.search ? '?' + parts.search : '') +
        (parts.hash ? '#' + parts.hash : '')
      )
    }
    const parts = splitUrlParts(target)
    if (target.startsWith('?')) {
      return (
        base.protocol +
        '//' +
        base.host +
        base.pathname +
        (parts.search ? '?' + parts.search : '') +
        (parts.hash ? '#' + parts.hash : '')
      )
    }
    if (target.startsWith('#')) {
      return (
        base.protocol +
        '//' +
        base.host +
        base.pathname +
        base.search +
        (parts.hash ? '#' + parts.hash : '')
      )
    }
    const directory = base.pathname.slice(0, base.pathname.lastIndexOf('/') + 1) || '/'
    return (
      base.protocol +
      '//' +
      base.host +
      normalizePathname(directory + parts.rest) +
      (parts.search ? '?' + parts.search : '') +
      (parts.hash ? '#' + parts.hash : '')
    )
  }

  class URLSearchParamsPoly {
    constructor(init) {
      this._pairs = []
      if (init == null) return
      if (typeof init === 'string') {
        const text = init.startsWith('?') ? init.slice(1) : init
        for (const part of text.split('&')) {
          if (!part) continue
          const eq = part.indexOf('=')
          const key = eq >= 0 ? part.slice(0, eq) : part
          const value = eq >= 0 ? part.slice(eq + 1) : ''
          this._pairs.push([safeDecodeQuery(key), safeDecodeQuery(value)])
        }
        return
      }
      if (init instanceof URLSearchParamsPoly) {
        this._pairs = init._pairs.map((pair) => [pair[0], pair[1]])
        return
      }
      if (Array.isArray(init)) {
        for (const pair of init) {
          this._pairs.push([String(pair[0]), String(pair[1] ?? '')])
        }
        return
      }
      if (typeof init === 'object') {
        for (const key of Object.keys(init)) {
          this._pairs.push([String(key), String(init[key] ?? '')])
        }
      }
    }
    append(name, value) {
      this._pairs.push([String(name), String(value)])
    }
    delete(name, value) {
      const key = String(name)
      const hasVal = value !== undefined
      const val = hasVal ? String(value) : ''
      this._pairs = this._pairs.filter((pair) =>
        hasVal ? !(pair[0] === key && pair[1] === val) : pair[0] !== key
      )
    }
    get(name) {
      const key = String(name)
      const found = this._pairs.find((pair) => pair[0] === key)
      return found ? found[1] : null
    }
    getAll(name) {
      const key = String(name)
      return this._pairs.filter((pair) => pair[0] === key).map((pair) => pair[1])
    }
    has(name, value) {
      const key = String(name)
      const hasVal = value !== undefined
      const val = hasVal ? String(value) : ''
      return this._pairs.some((pair) =>
        hasVal ? pair[0] === key && pair[1] === val : pair[0] === key
      )
    }
    set(name, value) {
      const key = String(name)
      const next = []
      let placed = false
      for (const pair of this._pairs) {
        if (pair[0] !== key) {
          next.push(pair)
        } else if (!placed) {
          next.push([key, String(value)])
          placed = true
        }
      }
      if (!placed) next.push([key, String(value)])
      this._pairs = next
    }
    sort() {
      this._pairs.sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0))
    }
    forEach(callback, thisArg) {
      for (const pair of this._pairs) {
        callback.call(thisArg, pair[1], pair[0], this)
      }
    }
    entries() {
      return this._pairs.map((pair) => [pair[0], pair[1]])[Symbol.iterator]()
    }
    keys() {
      return this._pairs.map((pair) => pair[0])[Symbol.iterator]()
    }
    values() {
      return this._pairs.map((pair) => pair[1])[Symbol.iterator]()
    }
    [Symbol.iterator]() {
      return this.entries()
    }
    toString() {
      return this._pairs
        .map((pair) => encodeQueryComponent(pair[0]) + '=' + encodeQueryComponent(pair[1]))
        .join('&')
    }
    get size() {
      return this._pairs.length
    }
  }

  class URLPoly {
    constructor(input, base) {
      const raw = String(input)
      let resolved
      if (/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(raw)) {
        resolved = raw
      } else {
        if (base === undefined) throw new TypeError('Invalid URL: ' + raw)
        const basePoly = base instanceof URLPoly ? base : new URLPoly(String(base))
        resolved = resolveRelativeUrl(basePoly, raw)
      }
      const parts = splitUrlParts(resolved)
      this._hash = parts.hash
      const parsed = parseAbsoluteUrl(parts.rest)
      if (!parsed) throw new TypeError('Invalid URL: ' + raw)
      this.protocol = parsed.protocol
      this.username = parsed.username
      this.password = parsed.password
      this.hostname = parsed.hostname
      this.port = parsed.port
      this.pathname = parsed.pathname
      this.searchParams = new URLSearchParamsPoly(parts.search)
    }
    get search() {
      const text = this.searchParams.toString()
      return text ? '?' + text : ''
    }
    set search(value) {
      this.searchParams = new URLSearchParamsPoly(String(value || ''))
    }
    get hash() {
      return this._hash ? '#' + this._hash : ''
    }
    set hash(value) {
      this._hash = String(value || '').replace(/^#/, '')
    }
    get host() {
      return this.hostname + (this.port ? ':' + this.port : '')
    }
    get origin() {
      return this.protocol + '//' + this.host
    }
    get href() {
      const auth =
        this.username || this.password
          ? encodeURIComponent(this.username) +
            (this.password ? ':' + encodeURIComponent(this.password) : '') +
            '@'
          : ''
      return this.protocol + '//' + auth + this.host + this.pathname + this.search + this.hash
    }
    toString() {
      return this.href
    }
    toJSON() {
      return this.href
    }
    static canParse(input, base) {
      try {
        new URLPoly(input, base)
        return true
      } catch (_) {
        return false
      }
    }
    static parse(input, base) {
      try {
        return new URLPoly(input, base)
      } catch (_) {
        return null
      }
    }
  }

  if (typeof globalThis.URLSearchParams === 'undefined') {
    globalThis.URLSearchParams = URLSearchParamsPoly
  }
  if (typeof globalThis.URL === 'undefined') {
    globalThis.URL = URLPoly
  }

  // AbortController / AbortSignal
  class AbortSignalPoly {
    constructor() {
      this.aborted = false
      this.reason = undefined
      this.onabort = null
      this._listeners = []
    }
    addEventListener(type, listener, options) {
      if (type !== 'abort' || typeof listener !== 'function') return
      const once = Boolean(options && typeof options === 'object' && options.once)
      if (this.aborted) {
        globalThis.queueMicrotask(() => listener.call(this, { type: 'abort', target: this }))
        return
      }
      this._listeners.push({ listener, once })
    }
    removeEventListener(type, listener) {
      if (type !== 'abort') return
      this._listeners = this._listeners.filter((item) => item.listener !== listener)
    }
    throwIfAborted() {
      if (this.aborted) {
        throw this.reason !== undefined ? this.reason : createAbortError()
      }
    }
    static abort(reason) {
      const controller = new AbortControllerPoly()
      controller.abort(reason)
      return controller.signal
    }
    static timeout(ms) {
      const controller = new AbortControllerPoly()
      globalThis.setTimeout(
        () => controller.abort(createTimeoutError()),
        Math.max(0, Number(ms) || 0)
      )
      return controller.signal
    }
    static any(signals) {
      const controller = new AbortControllerPoly()
      const list = Array.from(signals || [])
      for (const sig of list) {
        if (!sig) continue
        if (sig.aborted) {
          controller.abort(sig.reason)
          return controller.signal
        }
      }
      for (const sig of list) {
        if (!sig || typeof sig.addEventListener !== 'function') continue
        sig.addEventListener('abort', () => controller.abort(sig.reason), { once: true })
      }
      return controller.signal
    }
  }

  class AbortControllerPoly {
    constructor() {
      this.signal = new AbortSignalPoly()
    }
    abort(reason) {
      if (this.signal.aborted) return
      this.signal.aborted = true
      this.signal.reason = reason !== undefined ? reason : createAbortError()
      const event = { type: 'abort', target: this.signal }
      if (typeof this.signal.onabort === 'function') {
        try {
          this.signal.onabort.call(this.signal, event)
        } catch (_) {
          /* ignore listener failure */
        }
      }
      const listeners = this.signal._listeners
      this.signal._listeners = []
      for (const entry of listeners) {
        try {
          entry.listener.call(this.signal, event)
        } catch (_) {
          /* ignore listener failure */
        }
      }
    }
  }

  if (typeof globalThis.AbortSignal === 'undefined') {
    globalThis.AbortSignal = AbortSignalPoly
  }
  if (typeof globalThis.AbortController === 'undefined') {
    globalThis.AbortController = AbortControllerPoly
  }

  // Headers / Request / Response / fetch
  class HeadersPoly {
    constructor(init) {
      this._entries = []
      if (init == null) return
      if (init instanceof HeadersPoly) {
        for (const [k, v] of init._entries) this._entries.push([k, v])
      } else if (Array.isArray(init)) {
        for (const item of init) {
          if (Array.isArray(item) && item.length >= 2) {
            this.append(item[0], item[1])
          } else if (item && typeof item === 'object' && 'name' in item) {
            this.append(item.name, item.value)
          }
        }
      } else if (typeof init === 'object') {
        for (const key of Object.keys(init)) {
          const val = init[key]
          if (val !== undefined) this.append(key, val)
        }
      }
    }
    append(name, value) {
      this._entries.push([String(name).toLowerCase(), String(value)])
    }
    set(name, value) {
      const key = String(name).toLowerCase()
      const next = []
      let placed = false
      for (const entry of this._entries) {
        if (entry[0] !== key) {
          next.push(entry)
        } else if (!placed) {
          next.push([key, String(value)])
          placed = true
        }
      }
      if (!placed) next.push([key, String(value)])
      this._entries = next
    }
    get(name) {
      const key = String(name).toLowerCase()
      const values = []
      for (const entry of this._entries) {
        if (entry[0] === key) values.push(entry[1])
      }
      return values.length ? values.join(', ') : null
    }
    getSetCookie() {
      const values = []
      for (const entry of this._entries) {
        if (entry[0] === 'set-cookie') values.push(entry[1])
      }
      return values
    }
    has(name) {
      const key = String(name).toLowerCase()
      return this._entries.some((entry) => entry[0] === key)
    }
    delete(name) {
      const key = String(name).toLowerCase()
      this._entries = this._entries.filter((entry) => entry[0] !== key)
    }
    forEach(callback, thisArg) {
      for (const [k, v] of this.entries()) {
        callback.call(thisArg, v, k, this)
      }
    }
    entries() {
      const combined = new Map()
      for (const [k, v] of this._entries) {
        if (k === 'set-cookie') continue
        combined.set(k, combined.has(k) ? combined.get(k) + ', ' + v : v)
      }
      const list = Array.from(combined.entries())
      for (const [k, v] of this._entries) {
        if (k === 'set-cookie') list.push([k, v])
      }
      return list[Symbol.iterator]()
    }
    keys() {
      return Array.from(this.entries(), (e) => e[0])[Symbol.iterator]()
    }
    values() {
      return Array.from(this.entries(), (e) => e[1])[Symbol.iterator]()
    }
    [Symbol.iterator]() {
      return this.entries()
    }
  }

  class RequestPoly {
    constructor(input, init) {
      const opts = init && typeof init === 'object' ? init : {}
      const fromRequest = input instanceof RequestPoly ? input : null
      this.url = fromRequest
        ? fromRequest.url
        : input instanceof URLPoly
          ? input.href
          : String(input)
      this.method = String(opts.method ?? (fromRequest ? fromRequest.method : 'GET')).toUpperCase()
      this.headers = new HeadersPoly(
        opts.headers !== undefined ? opts.headers : fromRequest ? fromRequest.headers : undefined
      )
      this.body = opts.body !== undefined ? opts.body : fromRequest ? fromRequest.body : null
      this.redirect = String(opts.redirect ?? (fromRequest ? fromRequest.redirect : 'follow'))
      this.signal =
        opts.signal !== undefined ? opts.signal : fromRequest ? fromRequest.signal : null
      this._timeoutMs =
        opts.timeoutMs !== undefined
          ? Number(opts.timeoutMs)
          : fromRequest
            ? fromRequest._timeoutMs
            : 0
    }
  }

  const STATUS_TEXTS = {
    200: 'OK',
    201: 'Created',
    204: 'No Content',
    206: 'Partial Content',
    301: 'Moved Permanently',
    302: 'Found',
    304: 'Not Modified',
    307: 'Temporary Redirect',
    308: 'Permanent Redirect',
    400: 'Bad Request',
    401: 'Unauthorized',
    403: 'Forbidden',
    404: 'Not Found',
    405: 'Method Not Allowed',
    408: 'Request Timeout',
    416: 'Range Not Satisfiable',
    429: 'Too Many Requests',
    500: 'Internal Server Error',
    502: 'Bad Gateway',
    503: 'Service Unavailable',
    504: 'Gateway Timeout'
  }

  class ResponsePoly {
    constructor(body, init) {
      const opts = init && typeof init === 'object' ? init : {}
      this.status = opts.status !== undefined ? Number(opts.status) : 200
      this.statusText =
        opts.statusText !== undefined ? String(opts.statusText) : STATUS_TEXTS[this.status] || ''
      this.ok = this.status >= 200 && this.status < 300
      this.url = String(opts.url || '')
      this.redirected = Boolean(opts.redirected)
      this.headers = new HeadersPoly(opts.headers)
      this.bodyUsed = false
      if (body == null) {
        this._bytes = new Uint8Array(0)
      } else if (typeof body === 'string') {
        this._bytes = utf8Encode(body)
      } else {
        this._bytes = new Uint8Array(toUint8Array(body))
      }
    }
    _consume() {
      if (this.bodyUsed) {
        return Promise.reject(new TypeError('Response body has already been used'))
      }
      this.bodyUsed = true
      return Promise.resolve(this._bytes)
    }
    async bytes() {
      const data = await this._consume()
      return new Uint8Array(data)
    }
    async arrayBuffer() {
      const data = await this._consume()
      return data.buffer.slice(data.byteOffset, data.byteOffset + data.byteLength)
    }
    async text() {
      const data = await this._consume()
      return utf8Decode(data)
    }
    async json() {
      const text = await this.text()
      return JSON.parse(text)
    }
    clone() {
      if (this.bodyUsed) {
        throw new TypeError('Cannot clone a Response whose body has already been used')
      }
      return new ResponsePoly(this._bytes, {
        status: this.status,
        statusText: this.statusText,
        url: this.url,
        redirected: this.redirected,
        headers: this.headers
      })
    }
  }

  function normalizeFetchBody(body, headers) {
    if (body == null) return undefined
    if (typeof body === 'string') return body
    if (body instanceof URLSearchParamsPoly) {
      if (!headers.has('content-type')) {
        headers.set('content-type', 'application/x-www-form-urlencoded;charset=UTF-8')
      }
      return body.toString()
    }
    if (ArrayBuffer.isView(body) || body instanceof ArrayBuffer) {
      return toUint8Array(body)
    }
    return String(body)
  }

  let fetchRequestSeq = 0

  async function fetchPoly(input, init) {
    const req = new RequestPoly(input, init)
    const signal = req.signal
    if (signal && signal.aborted) {
      throw signal.reason !== undefined ? signal.reason : createAbortError()
    }
    const body = normalizeFetchBody(req.body, req.headers)
    const headerPairs = req.headers._entries.map(([k, v]) => [k, v])
    const hostReq = {
      url: req.url,
      method: req.method,
      headers: headerPairs,
      followRedirects: req.redirect !== 'manual',
      timeoutMs:
        Number.isFinite(req._timeoutMs) && req._timeoutMs > 0 ? Math.round(req._timeoutMs) : 0
    }
    if (body !== undefined) hostReq.body = body
    const hasSignal = Boolean(signal && typeof signal.addEventListener === 'function')
    const requestId = hasSignal && typeof httpCancel === 'function' ? 'f-' + ++fetchRequestSeq : ''
    if (requestId) hostReq.requestId = requestId

    const pending = httpRequest(hostReq)
    let response
    if (hasSignal) {
      let onAbort
      const abortPromise = new Promise((_, reject) => {
        onAbort = () => {
          if (requestId) {
            try {
              httpCancel(requestId)
            } catch (_) {
              /* ignore cancel error */
            }
          }
          const reason = signal.reason
          if (reason instanceof Error) {
            if (!reason.code) reason.code = 'cancelled'
            reject(reason)
          } else {
            reject(createAbortError(reason))
          }
        }
        signal.addEventListener('abort', onAbort, { once: true })
      })
      try {
        response = await Promise.race([pending, abortPromise])
      } finally {
        if (typeof signal.removeEventListener === 'function') {
          signal.removeEventListener('abort', onAbort)
        }
      }
    } else {
      response = await pending
    }

    return new ResponsePoly(response.body, {
      status: response.status,
      url: response.url || req.url,
      redirected: Boolean(response.url && response.url !== req.url),
      headers: response.headers
    })
  }

  if (typeof globalThis.Headers === 'undefined') {
    globalThis.Headers = HeadersPoly
  }
  if (typeof globalThis.Request === 'undefined') {
    globalThis.Request = RequestPoly
  }
  if (typeof globalThis.Response === 'undefined') {
    globalThis.Response = ResponsePoly
  }
  if (typeof globalThis.fetch === 'undefined') {
    globalThis.fetch = fetchPoly
  }

  // Resolve guest entry exports (official: module.exports; fallbacks: globalThis.nonsAdapter / globalThis.call)
  function resolveExports() {
    const candidate =
      globalThis.module &&
      globalThis.module.exports &&
      typeof globalThis.module.exports.call === 'function'
        ? globalThis.module.exports
        : globalThis.nonsAdapter && typeof globalThis.nonsAdapter.call === 'function'
          ? globalThis.nonsAdapter
          : typeof globalThis.call === 'function'
            ? {
                initialize: globalThis.initialize,
                shutdown: globalThis.shutdown,
                call: globalThis.call
              }
            : null
    if (!candidate || typeof candidate.call !== 'function') {
      throw new Error('JS 入口必须导出 call(method, args)')
    }
    return Object.freeze({
      initialize:
        typeof candidate.initialize === 'function' ? candidate.initialize.bind(candidate) : null,
      shutdown:
        typeof candidate.shutdown === 'function' ? candidate.shutdown.bind(candidate) : null,
      call: candidate.call.bind(candidate)
    })
  }

  function seal(slotKey) {
    const resolved = resolveExports()
    Object.defineProperty(globalThis, slotKey, {
      value: Object.freeze({ clearAllTimers, resolved }),
      enumerable: false,
      writable: false,
      configurable: false
    })
    return resolved
  }

  return seal
})
