/**
 * Runtime helpers for QuickJS functional plugin backends.
 * Zero external dependencies; bundles cleanly to a single-file IIFE for QuickJS-NG.
 */

function parseJsonArgs(rawArgs) {
  if (rawArgs == null) return null
  if (typeof rawArgs !== 'string') return rawArgs
  const trimmed = rawArgs.trim()
  if (!trimmed || trimmed === 'null') return null
  return JSON.parse(trimmed)
}

export function definePluginBackend(definition = {}) {
  const methods = definition.methods ?? {}
  const events = definition.events ?? {}

  return {
    initialize: definition.initialize ? () => definition.initialize() : undefined,
    shutdown: definition.shutdown ? () => definition.shutdown() : undefined,
    async call(method, rawArgs) {
      const args = parseJsonArgs(rawArgs)
      if (method.startsWith('event:')) {
        const shortName = method.slice('event:'.length)
        const handler = events[method] ?? events[shortName]
        if (typeof handler === 'function') {
          await handler(args)
          return null
        }
        if (typeof definition.fallback === 'function') {
          const result = await definition.fallback(method, args)
          return result === undefined ? null : result
        }
        return null
      }
      const handler = methods[method]
      if (typeof handler === 'function') {
        const result = await handler(args)
        return result === undefined ? null : result
      }
      if (typeof definition.fallback === 'function') {
        const result = await definition.fallback(method, args)
        return result === undefined ? null : result
      }
      throw new Error(`未知插件方法：${method}`)
    }
  }
}

export async function callHost(operation, args) {
  const raw = await globalThis.nonsHost.call(operation, args ?? {})
  if (typeof raw !== 'string' || !raw.trim()) return null
  return JSON.parse(raw)
}

export async function emitPluginEvent(event, payload = null) {
  await globalThis.nonsHost.call('events.emit', { event, payload })
}

export async function reportDiagnostic(operation, message) {
  try {
    await globalThis.nonsHost.call('diagnostic.report', {
      operation: String(operation || 'plugin').slice(0, 64),
      message: String(message || '').slice(0, 4096)
    })
  } catch (_) {
    /* diagnostics must never throw recursively */
  }
}
