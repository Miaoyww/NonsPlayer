import { invoke, isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'

const MAX_MESSAGE_BYTES = 8192
const MAX_STACK_BYTES = 32 * 1024

function boundedUtf8(value: string, limit: number, suffix = '… [truncated]'): string {
  const encoder = new TextEncoder()
  const prefix = value.slice(0, limit)
  if (prefix.length === value.length && encoder.encode(prefix).length <= limit) return value
  const bytes = encoder.encode(prefix)
  const remaining = limit - encoder.encode(suffix).length
  let end = Math.min(remaining, bytes.length)
  while (end > 0 && (bytes[end] & 0xc0) === 0x80) end--
  return new TextDecoder().decode(bytes.subarray(0, end)) + suffix
}

export function redactDiagnostic(value: string): string {
  return boundedUtf8(
    value
      .slice(0, MAX_MESSAGE_BYTES)
      .replace(/https?:\/\/[^\s"'<>]+/gi, '<url>')
      .replace(/[\r\n\t]/g, ' ')
      .replace(/[\[{].*$/s, '<payload>')
      .replace(
        /((?:invalid (?:type|value): string|unknown variant|unknown field) )"(?:\\.|[^"\\])*(?:"|$)/g,
        '$1<redacted>'
      )
      .replace(/\b(cookie|authorization|bearer)\b\s+.*$/i, '$1=<redacted>')
      .replace(
        /\b(cookie|authorization|bearer|credential|password|token|secret|music_u|uin|skey|qqmusic_key)\b[\s"']*[:=].*$/i,
        '$1=<redacted>'
      ),
    MAX_MESSAGE_BYTES
  )
}

function sourceLocation(value: string): string {
  const match = value.match(/^(.*?)(:\d+(?::\d+)?)?$/)
  try {
    const source = new URL(match?.[1] ?? value)
    // Source paths and line/column numbers are useful; origins and query strings are not.
    return `source:${source.pathname}${match?.[2] ?? ''}`
  } catch (cause) {
    reportDiagnostic({
      level: 'warn',
      command: 'handled_error',
      operation: 'diagnostics.stack.sourceLocation',
      code: cause instanceof Error ? cause.name : 'exception',
      message: 'Invalid stack source URL; using generic redaction.'
    })
    return redactDiagnostic(value)
  }
}

export function redactDiagnosticStack(value: string): string {
  const suffix = '\n… [stack truncated]'
  const bounded = boundedUtf8(value, MAX_STACK_BYTES * 4, suffix)
  const clean = bounded
    .split(/\r?\n/)
    .map((line) => {
      if (!/^\s*at\s|@(?:https?|tauri|asset):/.test(line)) return redactDiagnostic(line)
      return line
        .replace(/(?:https?|tauri|asset):\/\/[^\s"'<>\)]+/gi, sourceLocation)
        .replace(
          /\b(cookie|authorization|bearer|credential|password|token|secret|music_u|uin|skey|qqmusic_key)\b[\s"']*[:=].*$/i,
          '$1=<redacted>'
        )
        .replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/g, '')
    })
    .join('\n')
  return boundedUtf8(clean, MAX_STACK_BYTES, suffix)
}

export type Diagnostic = {
  level: 'info' | 'warn' | 'error'
  command: string
  operation?: string
  source?: string
  code?: string
  stage?: string
  elapsedMs?: number
  message?: string
  stack?: string
  stackKind?: 'origin' | 'observation' | 'unavailable'
  location?: string
  concise?: boolean
}
type ErrorContext = Partial<Pick<Diagnostic, 'command' | 'source' | 'operation' | 'location'>> & {
  trigger?: string
  level?: Diagnostic['level']
  includeDetails?: boolean
}
let pending = 0
const queue: Diagnostic[] = []
let dropped = 0
let sent = 0
let windowStart = Date.now()
let drainTimer: ReturnType<typeof setTimeout> | undefined

function drainDiagnostics() {
  if (Date.now() - windowStart >= 1000) {
    windowStart = Date.now()
    sent = 0
  }
  while (pending < 16 && (queue.length || dropped)) {
    // Leave capacity in the native 64/s budget for other WebViews.
    if (sent >= 48) {
      drainTimer ??= setTimeout(
        () => {
          drainTimer = undefined
          drainDiagnostics()
        },
        Math.max(1, 1000 - (Date.now() - windowStart))
      )
      return
    }
    const entry = queue.shift() ?? {
      level: 'warn',
      command: 'diagnostics',
      code: 'diagnosticOverflow',
      message: `dropped=${dropped}; diagnostic queue capacity exceeded`
    }
    if (entry.code === 'diagnosticOverflow') dropped = 0
    pending++
    sent++
    void invoke('diagnostic_report', { entry })
      .catch((cause) =>
        console.warn(
          '[NonsPlayer] 日志文件写入失败；诊断保留在控制台。',
          redactDiagnostic(errorFields(cause).message)
        )
      )
      .finally(() => {
        pending--
        drainDiagnostics()
      })
  }
}

export type LiveLogEntry = {
  id: number
  level: 'info' | 'warn' | 'error'
  message: string
}

const MAX_LIVE_LOGS = 100
const MAX_LIVE_LINE_CHARS = 2048
let nextLiveLogId = 1
let liveLogs: readonly LiveLogEntry[] = []
const liveLogListeners = new Set<() => void>()

function pushLiveLog(level: LiveLogEntry['level'], message: string) {
  const singleLine = message.replace(/[\r\n]+/g, ' ').slice(0, MAX_LIVE_LINE_CHARS)
  const next = liveLogs.length >= MAX_LIVE_LOGS ? liveLogs.slice(1) : liveLogs.slice()
  next.push({ id: nextLiveLogId++, level, message: singleLine })
  liveLogs = next
  for (const listener of liveLogListeners) listener()
}

export function getLiveLogs(): readonly LiveLogEntry[] {
  return liveLogs
}

export function subscribeLiveLogs(listener: () => void): () => void {
  liveLogListeners.add(listener)
  return () => {
    liveLogListeners.delete(listener)
  }
}

export function reportDiagnostic(entry: Diagnostic) {
  const clean = {
    ...entry,
    command: redactDiagnostic(entry.command),
    operation: entry.operation && redactDiagnostic(entry.operation),
    source: entry.source && redactDiagnostic(entry.source),
    code: entry.code && redactDiagnostic(entry.code),
    stage: entry.stage && redactDiagnostic(entry.stage),
    message: entry.message && redactDiagnostic(entry.message),
    stack: entry.stack && redactDiagnosticStack(entry.stack),
    location: entry.location && redactDiagnostic(entry.location),
    concise: entry.concise
  }
  console[entry.level]('[NonsPlayer]', clean)
  if (!isTauri()) {
    const summary = [clean.command, clean.operation, clean.code, clean.message]
      .filter(Boolean)
      .join(' ')
    pushLiveLog(entry.level, summary)
    return
  }
  if (queue.length < 48) queue.push(clean)
  else dropped++
  drainDiagnostics()
}

const expectedCodes = new Set([
  'staleContext',
  'cancelled',
  'cacheInvalidated',
  'writeRevisionChanged',
  'emptyLyrics'
])
const warnCodes = new Set(['rateLimited'])
/** 页面已有降级表现的一言请求，失败按预期状态记录。 */
const bestEffortCommands = new Set(['discovery_hitokoto'])

function retryAfterLabel(cause: unknown): string | undefined {
  if (!cause || typeof cause !== 'object') return undefined
  const error = cause as { code?: unknown; retryAfterMs?: unknown }
  if (error.code !== 'rateLimited') return undefined
  if (
    typeof error.retryAfterMs !== 'number' ||
    !Number.isFinite(error.retryAfterMs) ||
    error.retryAfterMs <= 0
  )
    return undefined
  return `retryAfterMs=${Math.ceil(error.retryAfterMs)}`
}

function diagnosticLevel(code: string, command?: string): Diagnostic['level'] {
  if (expectedCodes.has(code) || (command && bestEffortCommands.has(command))) return 'info'
  if (warnCodes.has(code)) return 'warn'
  return 'error'
}

const observationErrors = new WeakSet<object>()

function errorFields(cause: unknown) {
  const value =
    cause && typeof cause === 'object'
      ? (cause as {
          code?: unknown
          message?: unknown
          stack?: unknown
          stage?: unknown
          cause?: unknown
          stackKind?: unknown
        })
      : undefined
  const code = typeof value?.code === 'string' ? value.code : 'exception'
  const messages: string[] = []
  const stacks: string[] = []
  const seen = new Set<unknown>()
  let current = cause
  for (let depth = 0; current !== undefined && current !== null && depth < 8; depth++) {
    if (seen.has(current)) {
      messages.push('[cyclic cause]')
      break
    }
    seen.add(current)
    const error =
      typeof current === 'object'
        ? (current as {
            message?: unknown
            detail?: unknown
            stack?: unknown
            cause?: unknown
          })
        : undefined
    const detailText =
      typeof error?.detail === 'string' && error.detail
        ? error.detail
        : error?.detail && typeof error.detail === 'object'
          ? typeof (error.detail as { message?: unknown }).message === 'string'
            ? (error.detail as { message: string }).message || undefined
            : typeof (error.detail as { code?: unknown }).code === 'string'
              ? (error.detail as { code: string }).code || undefined
              : undefined
          : undefined
    messages.push(
      redactDiagnostic(
        typeof error?.message === 'string' && error.message
          ? error.message
          : detailText
            ? detailText
            : typeof current === 'string'
              ? current
              : depth === 0
                ? code
                : 'Unknown cause'
      )
    )
    if (typeof error?.stack === 'string' && error.stack.trim()) {
      stacks.push(`${depth ? `Caused by (${depth}):\n` : ''}${error.stack}`)
    }
    current = error?.cause
    if (depth === 7 && current !== undefined) messages.push('[cause chain truncated]')
  }
  const originalStack = typeof value?.stack === 'string' && !!value.stack.trim()
  let stackKind: NonNullable<Diagnostic['stackKind']> =
    originalStack && !observationErrors.has(value!) ? 'origin' : 'observation'
  if (
    value?.stackKind === 'origin' ||
    value?.stackKind === 'observation' ||
    value?.stackKind === 'unavailable'
  ) {
    stackKind = value.stackKind
  }
  if (!originalStack || observationErrors.has(value!)) {
    const observation = originalStack
      ? (value!.stack as string)
      : new Error('Diagnostic observation').stack
    stacks.unshift(
      `Original stack unavailable; captured at diagnostic observation:\n${observation ?? 'Observation stack unavailable'}`
    )
    if (originalStack) stacks.splice(1, 1)
    if (!observation) stackKind = 'unavailable'
  }
  return {
    code,
    message: messages.join('; caused_by='),
    stage: typeof value?.stage === 'string' ? value.stage : undefined,
    stack: stacks.join('\n'),
    stackKind
  }
}

// Avoid duplicate reports when an IPC error crosses several recovery boundaries.
const reportedErrors = new WeakSet<object>()
export function reportCaughtError(operation: string, cause: unknown, context: ErrorContext = {}) {
  if (cause && typeof cause === 'object') {
    if (reportedErrors.has(cause)) return
    reportedErrors.add(cause)
  }
  if (context.includeDetails === false) {
    reportDiagnostic({
      level: context.level ?? 'error',
      command: context.command ?? 'handled_error',
      operation: context.operation ?? operation,
      source: context.source,
      location: context.location,
      code: cause instanceof Error ? cause.name : 'exception'
    })
    return
  }
  const fields = errorFields(cause)
  const cacheError = cause as { attempt?: unknown; attempts?: unknown } | undefined
  const attempt =
    fields.code === 'cacheInvalidated' && Number.isInteger(cacheError?.attempt)
      ? Number(cacheError?.attempt)
      : undefined
  const attempts =
    fields.code === 'cacheInvalidated' && Number.isInteger(cacheError?.attempts)
      ? Number(cacheError?.attempts)
      : undefined
  const retryLabel = retryAfterLabel(cause)
  const message = [
    fields.message,
    retryLabel,
    context.trigger && `trigger=${context.trigger}`,
    attempt !== undefined && `attempt=${attempt}${attempts ? `/${attempts}` : ''}`
  ]
    .filter(Boolean)
    .join('; ')
  const concise = fields.code === 'cacheInvalidated'
  reportDiagnostic({
    level: context.level ?? diagnosticLevel(fields.code),
    command: context.command ?? 'handled_error',
    operation: context.operation ?? operation,
    source: context.source,
    location: context.location ?? (concise ? operation : undefined),
    code: fields.code,
    message,
    stage: fields.stage,
    stack: concise ? undefined : fields.stack,
    stackKind: concise ? undefined : fields.stackKind
  })
}

// Records actual IPC failures before callers translate or handle them. Request bodies never enter logs.
export async function diagnosticInvoke<T>(
  command: string,
  args?: Record<string, unknown>
): Promise<T> {
  const started = performance.now()
  const request = args?.request as { operation?: unknown } | undefined
  const reference = args?.reference as { source?: unknown } | undefined
  const operation = typeof request?.operation === 'string' ? request.operation : command
  const source =
    typeof args?.source === 'string'
      ? args.source
      : typeof reference?.source === 'string'
        ? reference.source
        : undefined
  try {
    const result = await invoke<T>(command, args)
    if (
      [
        'music_use_source',
        'set_music_source_preferences',
        'music_select_account',
        'adapter_set_enabled',
        'adapter_reload'
      ].includes(command)
    )
      reportDiagnostic({
        level: 'info',
        command,
        operation,
        source: source ?? (typeof args?.current === 'string' ? args.current : undefined),
        elapsedMs: Math.round(performance.now() - started),
        code: 'ok'
      })
    return result
  } catch (cause) {
    // Native string rejections need one identity across cache and component recovery.
    const error = typeof cause === 'string' ? new Error(cause) : cause
    if (typeof cause === 'string') observationErrors.add(error as Error)
    if (error && typeof error === 'object') reportedErrors.add(error)
    const fields = errorFields(error)
    const retryLabel = retryAfterLabel(error)
    reportDiagnostic({
      level: diagnosticLevel(fields.code, command),
      command,
      operation,
      source,
      elapsedMs: Math.round(performance.now() - started),
      ...fields,
      message: retryLabel ? [fields.message, retryLabel].filter(Boolean).join('; ') : fields.message
    })
    throw error
  }
}

export function installDiagnostics() {
  if (isTauri()) {
    void listen<{ level: number; message: string }>('log://log', ({ payload }) => {
      const level = payload.level >= 5 ? 'error' : payload.level === 4 ? 'warn' : 'info'
      pushLiveLog(level, payload.message)
      if (payload.message.includes(' nons::webview ')) return
      // Already sanitized by the native logger; never report back and create a logging loop.
      console[level]('[NonsPlayer native]', payload.message)
    }).catch((cause) => reportCaughtError('diagnostics.subscribe', cause))
  }
  window.addEventListener('error', (event) => {
    const location = event.filename
      ? `${sourceLocation(event.filename)}:${event.lineno || 0}:${event.colno || 0}`
      : undefined
    reportDiagnostic({
      level: 'error',
      command: 'window.error',
      location,
      ...errorFields(event.error ?? event.message)
    })
  })
  window.addEventListener('unhandledrejection', (event) => {
    const fields = errorFields(event.reason)
    reportDiagnostic({
      level: diagnosticLevel(fields.code),
      command: 'window.unhandledrejection',
      ...fields
    })
  })
}
