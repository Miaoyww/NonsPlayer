/**
 * Runtime helpers for Nons QuickJS music adapters and resource providers.
 * Zero external dependencies; bundles cleanly to a single-file IIFE for QuickJS-NG.
 */

export const CONTRACT_VERSION = 3

export const ERROR_CODES = Object.freeze(
  new Set([
    'unauthenticated',
    'notFound',
    'permissionDenied',
    'regionRestricted',
    'rateLimited',
    'network',
    'unsupported',
    'sourceUnavailable',
    'cancelled',
    'deadlineExceeded',
    'staleContext',
    'invalidData',
    'internal'
  ])
)

export class AdapterError extends Error {
  constructor(code, message, retryAfterMs = null) {
    const normalized = ERROR_CODES.has(String(code)) ? String(code) : 'internal'
    super(message || normalized)
    this.name = 'AdapterError'
    this.code = normalized
    this.retryAfterMs = retryAfterMs == null ? null : Number(retryAfterMs)
  }
}

export function ok(data) {
  return { status: 'ok', data }
}

export function err(code, retryAfterMs = null) {
  const normalized = ERROR_CODES.has(String(code)) ? String(code) : 'internal'
  return {
    status: 'error',
    data: {
      code: normalized,
      retryAfterMs: retryAfterMs == null ? null : Number(retryAfterMs)
    }
  }
}

export function normalizeErrorCode(error) {
  if (error && typeof error === 'object') {
    const rawCode = String(error.code || '')
    if (ERROR_CODES.has(rawCode)) return rawCode
    if (rawCode === 'timeout') return 'deadlineExceeded'
    const name = String(error.name || '')
    if (name === 'TimeoutError') return 'deadlineExceeded'
    if (name === 'AbortError') return 'cancelled'
    if (name === 'NetworkError') return 'network'
  }
  const message =
    error instanceof Error ? error.message : typeof error === 'string' ? error : String(error ?? '')
  if (/超时|timeout|timed\s*out|deadline/i.test(message)) return 'deadlineExceeded'
  if (/取消|cancel|abort/i.test(message)) return 'cancelled'
  if (/网络|network|fetch|ENET|ECONN/i.test(message)) return 'network'
  if (/限流|rate\s*limit/i.test(message)) return 'rateLimited'
  if (/未登录|unauth/i.test(message)) return 'unauthenticated'
  if (/权限|permission|denied/i.test(message)) return 'permissionDenied'
  if (/invalid|无效|非法/i.test(message)) return 'invalidData'
  return 'internal'
}

export function parseEnvelope(rawArgs) {
  if (rawArgs == null) {
    return {
      request: null,
      session: { source: '', account: null, generation: 0 },
      adapterGeneration: 0,
      configuration: {}
    }
  }
  let parsed = rawArgs
  if (typeof rawArgs === 'string') {
    const text = rawArgs.trim()
    if (!text || text === 'null') {
      return {
        request: null,
        session: { source: '', account: null, generation: 0 },
        adapterGeneration: 0,
        configuration: {}
      }
    }
    parsed = JSON.parse(text)
  }
  if (!parsed || typeof parsed !== 'object') {
    throw new AdapterError('invalidData', 'request envelope must be a JSON object')
  }
  return {
    request: parsed.request ?? null,
    session: parsed.session ?? { source: '', account: null, generation: 0 },
    adapterGeneration: Number(parsed.adapterGeneration) || 0,
    configuration:
      parsed.configuration && typeof parsed.configuration === 'object' ? parsed.configuration : {}
  }
}

export function createCoverImage(url) {
  const value = String(url || '')
  return { original: value, small: value, normal: value, large: value, exlarge: value }
}

function makeCallContext(rawArgs) {
  const envelope = parseEnvelope(rawArgs)
  return {
    request: envelope.request,
    session: envelope.session,
    adapterGeneration: envelope.adapterGeneration,
    configuration: envelope.configuration
  }
}

function catchAdapterError(error) {
  const code = normalizeErrorCode(error)
  const retryAfterMs =
    error && typeof error === 'object' && error.retryAfterMs != null
      ? Number(error.retryAfterMs)
      : null
  return err(code, retryAfterMs)
}

export function defineMusicAdapter(handlers) {
  if (!handlers || !handlers.descriptor) {
    throw new TypeError('defineMusicAdapter requires a descriptor')
  }
  return {
    initialize: handlers.initialize ? () => handlers.initialize() : undefined,
    shutdown: handlers.shutdown ? () => handlers.shutdown() : undefined,
    async call(method, rawArgs) {
      try {
        if (method === 'music.descriptor') return ok(handlers.descriptor)
        if (method === 'runtime:event') {
          if (!handlers.onRuntimeEvent) return err('unsupported')
          const event =
            typeof rawArgs === 'string' && rawArgs.trim() ? JSON.parse(rawArgs) : rawArgs
          await handlers.onRuntimeEvent(event)
          return ok(null)
        }
        const ctx = makeCallContext(rawArgs)
        switch (method) {
          case 'music.read-track':
            return ok(await handlers.readTrack(ctx))
          case 'music.resolve-playback':
            return ok(await handlers.resolvePlayback(ctx))
          case 'music.resolve-resource':
            if (!handlers.resolveResource) return err('unsupported')
            return ok(await handlers.resolveResource(ctx))
          case 'music.business':
            if (!handlers.business) return err('unsupported')
            return ok(await handlers.business(ctx))
          case 'music.resolve-cover':
            if (!handlers.resolveCover) return err('unsupported')
            return ok(await handlers.resolveCover(ctx))
          case 'music.report-playback':
            if (!handlers.reportPlayback) return err('unsupported')
            await handlers.reportPlayback(ctx)
            return ok(null)
          case 'music.search-mvs':
            if (!handlers.searchMvs) return err('unsupported')
            return ok(await handlers.searchMvs(ctx))
          case 'music.resolve-mv':
            if (!handlers.resolveMv) return err('unsupported')
            return ok(await handlers.resolveMv(ctx))
          case 'music.get-lyrics':
            if (!handlers.getLyrics) return err('unsupported')
            return ok((await handlers.getLyrics(ctx)) ?? null)
          case 'music.lyric-match':
            if (!handlers.lyricMatch) return err('unsupported')
            return ok(await handlers.lyricMatch(ctx))
          case 'music.prepare-login':
            if (!handlers.prepareLogin) return ok(null)
            await handlers.prepareLogin(ctx)
            return ok(null)
          case 'music.account':
            if (!handlers.account) return err('unsupported')
            return ok(await handlers.account(ctx))
          case 'music.connection':
            if (!handlers.connection) return err('unsupported')
            return ok(await handlers.connection(ctx))
          default:
            return err('unsupported')
        }
      } catch (error) {
        return catchAdapterError(error)
      }
    }
  }
}

export function defineResourceProvider(handlers) {
  if (!handlers || !handlers.descriptor) {
    throw new TypeError('defineResourceProvider requires a descriptor')
  }
  return {
    initialize: handlers.initialize ? () => handlers.initialize() : undefined,
    shutdown: handlers.shutdown ? () => handlers.shutdown() : undefined,
    async call(method, rawArgs) {
      try {
        if (method === 'music.resource-descriptor') return ok(handlers.descriptor)
        const ctx = makeCallContext(rawArgs)
        if (method === 'music.resolve-resource') {
          return ok(await handlers.resolveResource(ctx))
        }
        if (method === 'music.search-resources') {
          if (!handlers.searchResources) return err('unsupported')
          return ok(await handlers.searchResources(ctx))
        }
        return err('unsupported')
      } catch (error) {
        return catchAdapterError(error)
      }
    }
  }
}

export async function hostHttpRequest(request) {
  const res = await globalThis.nonsHost.httpRequest({
    url: String(request.url || ''),
    method: String(request.method || 'GET').toUpperCase(),
    headers: request.headers,
    body: request.body,
    followRedirects: request.followRedirects !== false,
    timeoutMs: Math.max(0, Math.round(Number(request.timeoutMs) || 0))
  })
  const headers = {}
  const setCookies = []
  for (const pair of Array.isArray(res.headers) ? res.headers : []) {
    if (!Array.isArray(pair) || pair.length < 2) continue
    const key = String(pair[0]).toLowerCase()
    const val = String(pair[1])
    if (key === 'set-cookie') setCookies.push(val)
    headers[key] = key in headers ? `${headers[key]}, ${val}` : val
  }
  const bytes = res.body instanceof Uint8Array ? res.body : new Uint8Array(res.body || 0)
  return {
    status: Number(res.status) || 0,
    url: String(res.url || request.url),
    headers,
    setCookies,
    bytes,
    text() {
      return new TextDecoder().decode(bytes)
    },
    json() {
      return JSON.parse(new TextDecoder().decode(bytes))
    }
  }
}

function splitUtf8Chunks(text, maxBytes) {
  const encoder = new TextEncoder()
  const chunks = []
  let current = ''
  let currentBytes = 0
  for (const ch of text) {
    const size = encoder.encode(ch).length
    if (currentBytes + size > maxBytes && current) {
      chunks.push(current)
      current = ''
      currentBytes = 0
    }
    current += ch
    currentBytes += size
  }
  if (current || !chunks.length) chunks.push(current)
  return chunks
}

export async function readChunkedState(prefix, options = {}) {
  const maxChunks = Math.max(1, Number(options.maxChunks) || 4)
  const parts = []
  for (let i = 0; i < maxChunks; i++) {
    let chunk = null
    try {
      chunk = await globalThis.nonsHost.stateGet(`${prefix}${i}`)
    } catch (_) {
      chunk = null
    }
    if (chunk == null || chunk === '') break
    parts.push(String(chunk))
  }
  if (!parts.length) return null
  try {
    return JSON.parse(parts.join(''))
  } catch (_) {
    return null
  }
}

export async function writeChunkedState(prefix, value, options = {}) {
  const maxChunkBytes = Math.max(256, Math.min(8192, Number(options.maxChunkBytes) || 6800))
  const maxChunks = Math.max(1, Math.min(16, Number(options.maxChunks) || 4))
  const text = value == null ? '' : JSON.stringify(value)
  const chunks = splitUtf8Chunks(text, maxChunkBytes)
  if (chunks.length > maxChunks) return false
  for (let i = 0; i < maxChunks; i++) {
    const chunk = i < chunks.length ? chunks[i] : ''
    try {
      await globalThis.nonsHost.stateSet(`${prefix}${i}`, chunk)
    } catch (_) {
      return false
    }
  }
  return true
}

function sanitizeToken(value, fallback) {
  return String(value || fallback)
    .replace(/[^a-zA-Z0-9._-]/g, '-')
    .slice(0, 64)
}

export async function reportDiagnostic(stage, code, cls = 'error') {
  try {
    await globalThis.nonsHost.call('diagnostic.report', {
      stage: sanitizeToken(stage, 'adapter'),
      class: sanitizeToken(cls, 'error'),
      code: sanitizeToken(code, 'internal')
    })
  } catch (_) {
    /* diagnostics must never break business execution */
  }
}

export async function reportDiagnosticEvent(entry) {
  if (!entry || typeof entry !== 'object') return
  const level = entry.level === 'info' || entry.level === 'error' ? entry.level : 'warn'
  const operation = sanitizeToken(entry.operation, 'adapter')
  const ok = Boolean(entry.ok)
  const message = entry.message == null ? '' : String(entry.message).slice(0, 4096)
  try {
    await globalThis.nonsHost.call('diagnostic.report', {
      level,
      operation,
      ok,
      message
    })
  } catch (_) {
    /* diagnostics must never break business execution */
  }
}

export async function invalidateCache(paths) {
  const payload = Array.isArray(paths) && paths.length ? { paths } : {}
  await globalThis.nonsHost.call('cache.invalidate', payload)
}
