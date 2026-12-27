import { commands as rawCommands, events as rawEvents } from '@/bindings'
import { reportDiagnostic } from '@/lib/diagnostics'

export type {
  AccountSyncSnapshot,
  FavoritesChangedEvent_Serialize,
  FavoritesSnapshot_Serialize,
  ListeningDay,
  NonsAccountProvider,
  NonsAccountSession_Serialize,
  ParsedLyricLine,
  ParsedLyricWord,
  ParsedLyrics,
  SettingsChangedEvent
} from '@/bindings'

type RawCommands = typeof rawCommands

const INFO_COMMANDS = new Set<string>([
  'musicUseSource',
  'setMusicSourcePreferences',
  'musicSelectAccount',
  'adapterSetEnabled',
  'adapterReload'
])

const BEST_EFFORT_COMMANDS = new Set<string>(['discoveryHitokoto'])

const EXPECTED_ERROR_CODES = new Set([
  'staleContext',
  'cancelled',
  'cacheInvalidated',
  'writeRevisionChanged',
  'emptyLyrics'
])

function toSnakeCase(name: string) {
  return name.replace(/[A-Z]/g, (letter) => `_${letter.toLowerCase()}`)
}

function errorCodeOf(cause: unknown): string {
  if (cause && typeof cause === 'object' && 'code' in cause) {
    const code = (cause as { code?: unknown }).code
    if (typeof code === 'string') return code
  }
  return 'exception'
}

function errorMessageOf(cause: unknown): string {
  if (cause instanceof Error) return cause.message
  if (typeof cause === 'string') return cause
  if (cause && typeof cause === 'object') {
    const record = cause as { message?: unknown; detail?: unknown }
    if (typeof record.message === 'string' && record.message) return record.message
    if (typeof record.detail === 'string' && record.detail) return record.detail
    if (record.detail && typeof record.detail === 'object') {
      const detail = record.detail as { message?: unknown; code?: unknown }
      if (typeof detail.message === 'string' && detail.message) return detail.message
      if (typeof detail.code === 'string' && detail.code) return detail.code
    }
  }
  return errorCodeOf(cause)
}

function wrapCommand<K extends keyof RawCommands>(key: K, fn: RawCommands[K]): RawCommands[K] {
  const commandName = String(key)
  const nativeName = toSnakeCase(commandName)
  return (async (...args: unknown[]) => {
    const started = performance.now()
    try {
      const result = await (fn as (...values: unknown[]) => Promise<unknown>)(...args)
      if (INFO_COMMANDS.has(commandName)) {
        reportDiagnostic({
          level: 'info',
          command: nativeName,
          operation: nativeName,
          elapsedMs: Math.round(performance.now() - started),
          code: 'ok'
        })
      }
      return result
    } catch (cause) {
      const code = errorCodeOf(cause)
      reportDiagnostic({
        level:
          EXPECTED_ERROR_CODES.has(code) || BEST_EFFORT_COMMANDS.has(commandName)
            ? 'info'
            : 'error',
        command: nativeName,
        operation: nativeName,
        elapsedMs: Math.round(performance.now() - started),
        code,
        message: errorMessageOf(cause)
      })
      throw cause
    }
  }) as RawCommands[K]
}

const wrappedCommands = {} as Record<string, unknown>
for (const key of Object.keys(rawCommands) as (keyof RawCommands)[]) {
  wrappedCommands[key] = wrapCommand(key, rawCommands[key])
}

/** Typed Tauri IPC commands wrapped with diagnostic timing and error reporting. */
export const ipc: RawCommands = wrappedCommands as RawCommands

/** Typed Tauri IPC events generated from Rust backend event definitions. */
export const ipcEvents = rawEvents
