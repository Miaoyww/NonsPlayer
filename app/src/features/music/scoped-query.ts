import { reportCaughtError } from '@/lib/diagnostics'
import { CacheInvalidatedError, requestKey, type RuntimeCache } from '@/lib/runtime-cache'

type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>
function diagnosticContext(command: string, args?: Record<string, unknown>) {
  const request = args?.request as { operation?: unknown } | undefined
  const reference = args?.reference as { source?: unknown } | undefined
  return {
    command,
    operation: typeof request?.operation === 'string' ? request.operation : command,
    source:
      typeof args?.source === 'string'
        ? args.source
        : typeof reference?.source === 'string'
          ? reference.source
          : undefined
  }
}
const contextChanged = () =>
  Object.assign(new Error('账号或音乐来源状态已变化，请重试'), { code: 'staleContext' })
class WriteRevisionChangedError extends Error {
  readonly code = 'writeRevisionChanged'
}

// music_context serializes [SessionContext, adapter instance generation, write revision].
// Unknown formats stay opaque: they are never treated as a safe write-only change.
function sameIdentity(before: string, after: string) {
  if (before === after) return true
  try {
    const left = JSON.parse(before),
      right = JSON.parse(after)
    return (
      Array.isArray(left) &&
      Array.isArray(right) &&
      left.length === 3 &&
      right.length === 3 &&
      JSON.stringify(left.slice(0, 2)) === JSON.stringify(right.slice(0, 2))
    )
  } catch (cause) {
    reportCaughtError('music.scope.compare', cause, { level: 'info', includeDetails: false })
    return false
  }
}

export class ScopedMusicQueries {
  private scopes = new Map<string, string>()
  constructor(
    private cache: RuntimeCache,
    private invoke: Invoke
  ) {}

  peek<T>(source: string, command: string, args?: Record<string, unknown>): T | undefined {
    const scope = this.scopes.get(source)
    return scope === undefined
      ? undefined
      : this.cache.peek<T>(requestKey(command, { ...args, source, scope }))
  }

  async read<T>(source: string, command: string, args?: Record<string, unknown>): Promise<T> {
    const diagnostic = diagnosticContext(command, { ...args, source })
    const revision = this.cache.contextRevision
    let scope = await this.invoke<string>('music_context', { source })
    const initial = scope
    const check = (current = scope) => {
      if (revision !== this.cache.contextRevision || !sameIdentity(initial, current))
        throw contextChanged()
    }
    const request = args?.request as { page?: { cursor?: unknown } } | undefined
    const paginated = Boolean(request?.page?.cursor) || Number(args?.offset ?? 0) > 0
    const mutation = command === 'music_queue_track' || command === 'music_queue_tracks'
    const cached = !mutation && command !== 'music_stored_tracks'
    for (let attempt = 0; attempt < 3; attempt++) {
      check()
      if ((args?.scope !== undefined && args.scope !== scope) || (paginated && initial !== scope))
        throw contextChanged()
      const key = requestKey(command, { ...args, source, scope })
      try {
        const load = async () => {
          // A published snapshot can invalidate its own refresh response. Retrying
          // reads the replacement rather than starting another forced refresh.
          const result = await this.invoke<T>(command, {
            ...args,
            ...(attempt > 0 && args?.refresh ? { refresh: false } : {}),
            source,
            scope
          })
          return result
        }
        const validate = async () => {
          const next = await this.invoke<string>('music_context', { source })
          check(next)
          if (scope !== next) throw new WriteRevisionChangedError()
        }
        const req = args?.request as
          | {
              operation?: string
              kind?: string
              entity?: { source: string; kind?: string; id: string }
            }
          | undefined
        const value = cached
          ? await this.cache.get<T>(key, load, {
              validate,
              refresh: attempt === 0 && Boolean(args?.refresh),
              diagnostic: { ...diagnostic, attempt: attempt + 1, attempts: 3 },
              trigger: `${command}.refresh`,
              meta: {
                command,
                source,
                operation: req?.operation,
                kind: req?.kind,
                entity: req?.entity
              }
            })
          : await load()
        if (!cached) await validate()
        this.scopes.set(source, scope)
        return value
      } catch (cause) {
        reportCaughtError('app/src/features/music/scoped-query.ts', cause, {
          ...diagnostic,
          location: 'app/src/features/music/scoped-query.ts'
        })
        if (
          paginated &&
          typeof cause === 'object' &&
          cause !== null &&
          'code' in cause &&
          cause.code === 'staleContext'
        )
          throw cause

        if (
          !(cause instanceof CacheInvalidatedError) &&
          !(cause instanceof WriteRevisionChangedError) &&
          !(
            typeof cause === 'object' &&
            cause !== null &&
            'code' in cause &&
            cause.code === 'staleContext'
          )
        )
          throw cause
      }
      const next = await this.invoke<string>('music_context', { source })
      check(next)
      // Queue mutations must never be replayed. Old pages belong to their original scope.
      if (mutation) throw contextChanged()
      scope = next
    }
    const failure = Object.assign(new Error('音乐数据频繁变化，请稍后重试'), {
      code: 'cacheRecoveryExhausted'
    })
    reportCaughtError('app/src/features/music/scoped-query.ts', failure, {
      ...diagnostic,
      location: 'app/src/features/music/scoped-query.ts'
    })
    throw failure
  }
}
