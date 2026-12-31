import { reportCaughtError } from '@/lib/diagnostics'
import { LRUCache } from 'lru-cache'

export const RUNTIME_TTL = 10 * 60 * 1000
export const RUNTIME_MAX_BYTES = 128 * 1024 * 1024
export const RUNTIME_MAX_ENTRIES = 8192
interface Entry {
  value: unknown
}
type Loader = {
  load: () => Promise<unknown>
  invalidate: () => void
  evicted: () => void
}
export type CacheInvalidationReason =
  'refresh' | 'replace' | 'clear' | 'context' | 'event' | 'access' | 'unknown'
export interface CacheDiagnosticContext {
  command?: string
  source?: string
  operation?: string
  attempt?: number
  attempts?: number
}
export interface CacheEntryMeta {
  command?: string
  source?: string
  operation?: string
  kind?: string
  id?: string
  entity?: { source: string; kind?: string; id: string }
  presentationKind?: string
  presentationSource?: string
  presentationEntity?: { source: string; kind?: string; id: string }
  presentationEntities?: Array<{ source: string; kind?: string; id: string }>
}
interface ReadOptions {
  validate?: () => Promise<void>
  refresh?: boolean
  retryInvalidated?: number
  diagnostic?: CacheDiagnosticContext
  trigger?: string
  meta?: CacheEntryMeta
}
interface PendingRead {
  readers: number
  invalidated: boolean
  refresh: boolean
  evicted: boolean
  promise: Promise<unknown>
  invalidation: Promise<CacheInvalidatedError>
  resolveInvalidation: (reason: CacheInvalidatedError) => void
  diagnostic?: CacheDiagnosticContext
  trigger: string
  error?: CacheInvalidatedError
}

export class CacheInvalidatedError extends Error {
  readonly code = 'cacheInvalidated'
  readonly stage: CacheInvalidationReason
  readonly trigger: string
  attempt?: number
  attempts?: number
  constructor(reason: CacheInvalidationReason = 'unknown', trigger = 'unknown') {
    super('缓存请求已失效，请重试。')
    this.name = 'CacheInvalidatedError'
    this.stage = reason
    this.trigger = trigger
  }
}

const ARRAY_ITEM_ESTIMATE_BYTES = 512
const PRIMITIVE_ESTIMATE_BYTES = 8
const OBJECT_BASE_ESTIMATE_BYTES = 64
const OBJECT_FIELD_ESTIMATE_BYTES = 32

// Lightweight O(keys) estimate to avoid synchronous JSON.stringify on hot writes.
// Trade-off: deeply nested objects beyond one level may underestimate actual memory.
function estimateValueSize(value: unknown): number {
  if (value === null || value === undefined) return PRIMITIVE_ESTIMATE_BYTES
  const type = typeof value
  if (type === 'string') return 4 + (value as string).length * 2
  if (type === 'number' || type === 'boolean') return PRIMITIVE_ESTIMATE_BYTES
  if (Array.isArray(value)) return value.length * ARRAY_ITEM_ESTIMATE_BYTES
  if (type === 'object') {
    const record = value as Record<string, unknown>
    let bytes = OBJECT_BASE_ESTIMATE_BYTES
    for (const key in record) {
      if (!Object.prototype.hasOwnProperty.call(record, key)) continue
      const field = record[key]
      if (typeof field === 'string') bytes += field.length * 2 + OBJECT_FIELD_ESTIMATE_BYTES
      else if (Array.isArray(field)) bytes += field.length * ARRAY_ITEM_ESTIMATE_BYTES
      else bytes += OBJECT_FIELD_ESTIMATE_BYTES
    }
    return bytes
  }
  return PRIMITIVE_ESTIMATE_BYTES
}

// LRUCache owns capacity and TTL. RuntimeCache owns reader coalescing so an
// in-flight loader remains shared after its LRU slot is evicted.
export class RuntimeCache {
  private cache: LRUCache<string, Entry, Loader>
  private pending = new Map<string, PendingRead>()
  private meta = new Map<string, CacheEntryMeta>()
  revision = 0
  constructor(
    maxBytes = RUNTIME_MAX_BYTES,
    ttl = RUNTIME_TTL,
    sizeOf: (value: unknown) => number = estimateValueSize,
    maxEntries = RUNTIME_MAX_ENTRIES
  ) {
    this.cache = new LRUCache<string, Entry, Loader>({
      max: maxEntries,
      maxSize: maxBytes,
      ttl,
      sizeCalculation: (entry, key) => Math.max(1, sizeOf(entry.value) + key.length * 2),
      ignoreFetchAbort: true,
      fetchMethod: async (_key, _stale, { context, signal }) => {
        const abort = () => {
          // Capacity eviction must not turn an already-started read into a failure.
          if ((signal.reason as Error | undefined)?.message === 'evicted') {
            context.evicted()
            return
          }
          context.invalidate()
        }
        signal.addEventListener('abort', abort, { once: true })
        try {
          return { value: await context.load() }
        } finally {
          signal.removeEventListener('abort', abort)
        }
      }
    })
  }
  private createPending(diagnostic?: CacheDiagnosticContext, trigger = 'unknown'): PendingRead {
    let resolveInvalidation!: (reason: CacheInvalidatedError) => void
    const invalidation = new Promise<CacheInvalidatedError>((resolve) => {
      resolveInvalidation = resolve
    })
    return {
      readers: 0,
      invalidated: false,
      refresh: false,
      evicted: false,
      promise: invalidation,
      invalidation,
      resolveInvalidation,
      diagnostic,
      trigger
    }
  }
  private invalidatePending(
    key: string,
    pending: PendingRead,
    reason: CacheInvalidationReason,
    trigger: string
  ) {
    if (pending.invalidated) return
    pending.invalidated = true
    pending.trigger = trigger
    pending.error = new CacheInvalidatedError(reason, trigger)
    pending.resolveInvalidation(pending.error)
    if (this.pending.get(key) === pending) this.pending.delete(key)
  }
  private reportLateError(pending: PendingRead, cause: unknown) {
    if (
      !pending.invalidated ||
      (cause &&
        typeof cause === 'object' &&
        'message' in cause &&
        ['evicted', 'deleted', 'replaced'].includes(String(cause.message)))
    )
      return
    reportCaughtError('app/src/lib/runtime-cache.ts', cause, {
      command: pending.diagnostic?.command,
      source: pending.diagnostic?.source,
      operation: pending.diagnostic?.operation,
      location: 'app/src/lib/runtime-cache.ts',
      trigger: pending.trigger
    })
  }
  private load(key: string, load: () => Promise<unknown>, pending: PendingRead): Promise<unknown> {
    const cached = this.cache.fetch(key, {
      context: {
        load,
        invalidate: () => this.invalidatePending(key, pending, 'unknown', 'lru-cache:invalidation'),
        evicted: () => {
          pending.evicted = true
        }
      }
    })
    void cached.catch((cause) => this.reportLateError(pending, cause))
    return Promise.race([
      cached,
      pending.invalidation.then((reason) => {
        throw reason
      })
    ]).then((entry) => {
      if (!entry) throw new CacheInvalidatedError('unknown', pending.trigger)
      if (pending.evicted && this.cache.peek(key) === entry) {
        this.cache.delete(key)
        this.meta.delete(key)
      }
      return entry.value
    })
  }
  private async fetch<T>(key: string, load: () => Promise<T>, options: ReadOptions): Promise<T> {
    const active = this.pending.get(key)
    // Concurrent explicit refreshes share the replacement; the first refresh
    // cancels an ordinary read that started before it.
    if (options.refresh && !(active?.refresh && !active.invalidated))
      this.delete(key, 'refresh', options.trigger ?? 'cache.refresh')
    const current = this.pending.get(key)
    const pending: PendingRead =
      current && !current.invalidated
        ? current
        : this.createPending(options.diagnostic, options.trigger)
    if (pending !== current) {
      pending.refresh = Boolean(options.refresh)
      this.pending.set(key, pending)
      if (options.meta) this.meta.set(key, options.meta)
      else if (!this.meta.has(key)) {
        const registered = keyMetaRegistry.get(key)
        if (registered) this.meta.set(key, registered)
      }
      pending.promise = this.load(key, load, pending)
    }
    pending.readers++
    try {
      const result = await pending.promise
      if (pending.invalidated) throw pending.error
      if (options.validate) {
        const validation = options.validate()
        void validation.catch((cause) => this.reportLateError(pending, cause))
        await Promise.race([
          validation,
          pending.invalidation.then((reason) => {
            throw reason
          })
        ])
      }
      if (pending.invalidated) throw new CacheInvalidatedError('unknown', pending.trigger)
      return result as T
    } catch (cause) {
      throw pending.invalidated ? (pending.error ??= new CacheInvalidatedError()) : cause
    } finally {
      pending.readers--
      if (!pending.readers && this.pending.get(key) === pending) this.pending.delete(key)
    }
  }
  async get<T>(key: string, load: () => Promise<T>, options: ReadOptions = {}): Promise<T> {
    const retries = options.retryInvalidated ?? 0
    for (let attempt = 0; ; attempt++) {
      try {
        return await this.fetch(key, load, {
          validate: options.validate,
          refresh: attempt === 0 && options.refresh,
          diagnostic: options.diagnostic,
          trigger: options.trigger,
          meta: options.meta
        })
      } catch (cause) {
        if (cause instanceof CacheInvalidatedError) {
          cause.attempt = options.diagnostic?.attempt ?? attempt + 1
          cause.attempts = options.diagnostic?.attempts ?? retries + 1
        }
        reportCaughtError('app/src/lib/runtime-cache.ts', cause, {
          command: options.diagnostic?.command,
          source: options.diagnostic?.source,
          operation: options.diagnostic?.operation,
          location: 'app/src/lib/runtime-cache.ts',
          trigger: cause instanceof CacheInvalidatedError ? cause.trigger : options.trigger
        })
        if (cause instanceof CacheInvalidatedError && attempt < retries) continue
        throw cause
      }
    }
  }
  peek<T>(key: string): T | undefined {
    return this.cache.peek(key, { allowStale: true })?.value as T | undefined
  }
  peekFresh<T>(key: string): T | undefined {
    return this.cache.peek(key, { allowStale: false })?.value as T | undefined
  }
  stats(matches: (key: string) => boolean = () => true) {
    let usedBytes = 0
    let entries = 0
    for (const key of this.cache.keys()) {
      if (!matches(key)) continue
      usedBytes += this.cache.info(key)?.size ?? 0
      entries++
    }
    return { usedBytes, entries }
  }
  set<T>(key: string, value: T, meta?: CacheEntryMeta) {
    const pending = this.pending.get(key)
    if (pending) this.invalidatePending(key, pending, 'replace', 'cache.set')
    if (meta) this.meta.set(key, meta)
    else if (!this.meta.has(key)) {
      const registered = keyMetaRegistry.get(key)
      if (registered) this.meta.set(key, registered)
    }
    this.cache.set(key, { value }, { noUpdateTTL: this.cache.has(key) })
  }
  getMeta(key: string): CacheEntryMeta | undefined {
    return this.meta.get(key)
  }
  invalidate(
    prefixes?: readonly string[],
    reason: CacheInvalidationReason = 'refresh',
    trigger = 'runtime-cache.invalidate'
  ) {
    this.revision++
    if (!prefixes) {
      for (const [key, pending] of this.pending)
        this.invalidatePending(key, pending, reason, trigger)
      this.cache.clear()
      this.meta.clear()
      return
    }
    for (const key of new Set([...this.cache.keys(), ...this.pending.keys()]))
      if (prefixes.some((prefix) => key.startsWith(`${prefix}:`))) this.delete(key, reason, trigger)
  }
  delete(
    key: string,
    reason: CacheInvalidationReason = 'unknown',
    trigger = 'runtime-cache.delete'
  ) {
    const pending = this.pending.get(key)
    if (pending) this.invalidatePending(key, pending, reason, trigger)
    this.meta.delete(key)
    this.cache.delete(key)
  }
  invalidateMatching(
    matches: (key: string, meta?: CacheEntryMeta) => boolean,
    reason: CacheInvalidationReason = 'refresh',
    trigger = 'runtime-cache.invalidateMatching'
  ) {
    this.revision++
    for (const key of new Set([...this.cache.keys(), ...this.pending.keys()]))
      if (matches(key, this.meta.get(key))) this.delete(key, reason, trigger)
  }
}

export function invalidateCollectionCache(entity: { source: string; kind: string; id: string }) {
  const same = (value: unknown) => {
    const candidate = value as typeof entity | undefined
    return (
      candidate?.source === entity.source &&
      candidate.kind === entity.kind &&
      candidate.id === entity.id
    )
  }
  requestCache.invalidateMatching(
    (_key, meta) => {
      if (!meta) return false
      if (meta.command === 'music_query') return same(meta.entity)
      if (meta.presentationKind) {
        return (
          same(meta.presentationEntity) ||
          Boolean(meta.presentationEntities?.some((candidate) => same(candidate)))
        )
      }
      return false
    },
    'event',
    'music-collection-updated'
  )
}

// Playlist mutations leave unrelated member pages and online queries reusable.
export function invalidateAggregateCache(
  id?: string,
  reason: CacheInvalidationReason = 'refresh',
  trigger = 'invalidateAggregateCache'
) {
  requestCache.invalidateMatching(
    (_key, meta) => {
      if (!meta) return false
      if (meta.command === 'aggregate_playlists') return true
      if (meta.command === 'aggregate_tracks' || meta.command === 'aggregate_playlist')
        return !id || meta.id === id
      if (meta.command === 'local_entities') return meta.kind === 'playlist'
      if (meta.command === 'local_entity_detail' || meta.command === 'local_entity_tracks')
        return meta.kind === 'playlist' && (!id || meta.id === id)
      if (meta.presentationKind === 'aggregate-playlist-picker') return true
      if (meta.presentationKind === 'local-detail' && meta.kind === 'playlist')
        return !id || meta.id === id
      return false
    },
    reason,
    trigger
  )
}

export const requestCache = new RuntimeCache()
export const coverCache = new RuntimeCache(
  RUNTIME_MAX_BYTES,
  RUNTIME_TTL,
  (value) => {
    if (typeof value === 'string') return value.length * 2
    const entry = value as { access: string; data: string }
    return (entry.access.length + entry.data.length) * 2
  },
  RUNTIME_MAX_ENTRIES
)
export const isOtherQueryCacheKey = (key: string) => !key.startsWith('track_lyrics:')
export const cachedCommands = new Set([
  'extension_store_index',
  'aggregate_playlists',
  'aggregate_playlist',
  'aggregate_tracks',
  'music_query',
  'music_read_track',
  'discovery_hitokoto',
  'system_fonts',
  'local_music',
  'local_entities',
  'local_entity_detail',
  'local_entity_tracks',
  'local_track_information',
  'track_lyrics'
])
const keyMetaRegistry = new Map<string, CacheEntryMeta>()

function rememberKeyMeta(key: string, meta: CacheEntryMeta) {
  if (keyMetaRegistry.size >= RUNTIME_MAX_ENTRIES) keyMetaRegistry.clear()
  keyMetaRegistry.set(key, meta)
}

export function requestKey(command: string, args?: Record<string, unknown>) {
  const key = `${command}:${JSON.stringify(
    Object.fromEntries(
      Object.entries(args ?? {})
        .filter(([key]) => key !== 'refresh')
        .sort(([a], [b]) => a.localeCompare(b))
    )
  )}`
  const request = args?.request as
    | {
        operation?: unknown
        kind?: unknown
        entity?: { source: string; kind?: string; id: string }
      }
    | undefined
  const reference = args?.reference as { source?: unknown } | undefined
  rememberKeyMeta(key, {
    command,
    source:
      typeof args?.source === 'string'
        ? args.source
        : typeof reference?.source === 'string'
          ? reference.source
          : undefined,
    operation: typeof request?.operation === 'string' ? request.operation : undefined,
    kind:
      typeof request?.kind === 'string'
        ? request.kind
        : typeof args?.kind === 'string'
          ? args.kind
          : undefined,
    id: typeof args?.id === 'string' ? args.id : undefined,
    entity: request?.entity
  })
  return key
}
export function invalidateNativeCache(
  commands?: readonly string[],
  reason: CacheInvalidationReason = 'refresh',
  trigger = 'invalidateNativeCache'
) {
  requestCache.invalidate(commands ? [...commands] : undefined, reason, trigger)
}

export function presentationMetaFromParts(parts: readonly unknown[]): CacheEntryMeta {
  const presentationKind = typeof parts[0] === 'string' ? parts[0] : undefined
  const isEntity = (value: unknown): value is { source: string; kind?: string; id: string } =>
    Boolean(
      value &&
      typeof value === 'object' &&
      typeof (value as { source?: unknown }).source === 'string' &&
      typeof (value as { id?: unknown }).id === 'string'
    )
  const entities = parts.filter(isEntity)
  if (presentationKind === 'local-detail') {
    return {
      presentationKind,
      kind: typeof parts[1] === 'string' ? parts[1] : undefined,
      id: typeof parts[2] === 'string' ? parts[2] : undefined
    }
  }
  if (presentationKind === 'entity-tracks' || presentationKind === 'entity-detail') {
    const entity = isEntity(parts[1]) ? parts[1] : undefined
    return {
      presentationKind,
      presentationSource: entity?.source,
      presentationEntity: entity,
      presentationEntities: entities
    }
  }
  if (presentationKind === 'library') {
    const account = parts[1] as { source?: string } | undefined
    return {
      presentationKind,
      presentationSource: account?.source,
      presentationEntities: entities.length ? entities : undefined
    }
  }
  if (presentationKind === 'library-detail') {
    const account = parts[1] as { source?: string } | undefined
    const collection = parts[2] as { reference?: unknown; source?: string; id?: string } | undefined
    const entity = isEntity(collection?.reference)
      ? collection.reference
      : isEntity(collection)
        ? collection
        : undefined
    return {
      presentationKind,
      presentationSource: account?.source ?? entity?.source,
      presentationEntity: entity,
      presentationEntities: entities
    }
  }
  return {
    presentationKind,
    presentationEntities: entities.length ? entities : undefined
  }
}

// Derived first-page display state shares the query cache's capacity and invalidation.
export function presentationKey(...parts: unknown[]) {
  const key = `presentation:${JSON.stringify(parts)}`
  rememberKeyMeta(key, presentationMetaFromParts(parts))
  return key
}

export function registeredPresentationMeta(key: string): CacheEntryMeta | undefined {
  return keyMetaRegistry.get(key)
}

interface MusicCacheEntity {
  source: string
  id: string
}

export interface MusicWriteCacheChange {
  operation: string
  source: string
  track?: MusicCacheEntity
  playlist?: MusicCacheEntity
}

const sameEntity = (value: unknown, target: MusicCacheEntity | undefined) => {
  const entity = value as MusicCacheEntity | undefined
  return !!target && entity?.source === target.source && entity?.id === target.id
}

export function invalidateMusicWriteCache(change: MusicWriteCacheChange) {
  requestCache.invalidateMatching(
    (_key, meta) => {
      if (!meta) return false
      if (meta.command === 'music_query') {
        if (meta.source !== change.source || !meta.operation) return false
        const operation = meta.operation
        if (change.operation === 'setFavorite')
          return [
            'favorites',
            'favoritesPage',
            'favoritesTracks',
            'librarySummary',
            'libraryCollections'
          ].includes(operation)
        if (change.operation === 'playlistTrack') {
          if (operation === 'tracks' || operation === 'detail')
            return sameEntity(meta.entity, change.playlist)
          return [
            'favorites',
            'favoritesPage',
            'favoritesTracks',
            'librarySummary',
            'libraryCollections'
          ].includes(operation)
        }
        if (change.operation === 'updatePlaylist' || change.operation === 'deletePlaylist')
          return (
            ((operation === 'tracks' || operation === 'detail') &&
              sameEntity(meta.entity, change.playlist)) ||
            ['librarySummary', 'libraryCollections'].includes(operation)
          )
        if (change.operation === 'createPlaylist')
          return ['librarySummary', 'libraryCollections'].includes(operation)
        if (change.operation === 'dislike')
          return operation === 'recommendedTracks' && meta.kind === 'fm'
        return false
      }
      if (meta.presentationKind === 'entity-tracks' || meta.presentationKind === 'library-detail') {
        if (meta.presentationSource !== change.source) return false
        if (change.operation === 'setFavorite') return true
        return (
          ['playlistTrack', 'updatePlaylist', 'deletePlaylist'].includes(change.operation) &&
          sameEntity(meta.presentationEntity, change.playlist)
        )
      }
      return false
    },
    'event',
    `music-write.${change.operation}`
  )
}

export function invalidateMusicSourceContext(source: string, trigger = 'context') {
  requestCache.invalidateMatching(
    (_key, meta) => {
      if (!meta) return false
      if (
        meta.command === 'music_query' ||
        meta.command === 'music_read_track' ||
        meta.command === 'music_playlist_contains'
      )
        return meta.source === source
      if (meta.presentationSource === source) return true
      return Boolean(meta.presentationEntities?.some((entity) => entity.source === source))
    },
    'context',
    trigger
  )
}

export interface MusicSourceCacheInvalidation {
  source: string
  paths?: readonly string[]
}

export function invalidateMusicSourceCache(change: MusicSourceCacheInvalidation) {
  const paths = change.paths ?? []
  const full = paths.length === 0
  requestCache.invalidateMatching(
    (_key, meta) => {
      if (!meta) return false
      if (meta.command === 'music_query') {
        if (meta.source !== change.source) return false
        if (full) return true
        const op = meta.operation ?? ''
        return paths.some((path) => {
          const [root, id] = path.split('/', 2)
          if (root === 'home' || root === 'discover') {
            return [
              'recommendedCollections',
              'recommendedTracks',
              'categories',
              'collectionsByCategory',
              'hotSearches'
            ].includes(op)
          }
          if (root === 'library') {
            return ['librarySummary', 'libraryCollections', 'libraryTracks', 'history'].includes(op)
          }
          if (root === 'favorites') {
            return ['favorites', 'favoritesPage', 'favoritesTracks', 'librarySummary'].includes(op)
          }
          if (root === 'search') {
            return op === 'search' || op === 'searchSuggestions'
          }
          if (root === 'playlist') {
            if (!id) {
              return (
                op === 'libraryCollections' ||
                ((op === 'tracks' || op === 'detail') && meta.entity?.kind === 'playlist')
              )
            }
            return (
              (op === 'tracks' || op === 'detail') &&
              sameEntity(meta.entity, { source: change.source, id })
            )
          }
          if (root === 'album') {
            if (!id) {
              return (
                op === 'artistAlbums' ||
                ((op === 'tracks' || op === 'detail') && meta.entity?.kind === 'album')
              )
            }
            return (
              (op === 'tracks' || op === 'detail') &&
              sameEntity(meta.entity, { source: change.source, id })
            )
          }
          if (root === 'artist') {
            if (!id) {
              return (
                op === 'artistTracks' ||
                op === 'artistAlbums' ||
                (op === 'detail' && meta.entity?.kind === 'artist')
              )
            }
            return (
              (op === 'detail' || op === 'artistTracks' || op === 'artistAlbums') &&
              sameEntity(meta.entity, { source: change.source, id })
            )
          }
          if (root === 'track') {
            if (!id) return op === 'detail' && meta.entity?.kind === 'track'
            return op === 'detail' && sameEntity(meta.entity, { source: change.source, id })
          }
          return false
        })
      }
      if (meta.presentationSource === change.source) {
        if (full) return true
        return paths.some((path) => {
          const [root, id] = path.split('/', 2)
          if (root === 'library' || root === 'favorites') return true
          if (root === 'playlist' || root === 'album' || root === 'artist') {
            if (!id) return true
            return (
              sameEntity(meta.presentationEntity, { source: change.source, id }) ||
              meta.presentationEntities?.some((e) =>
                sameEntity(e, { source: change.source, id })
              ) === true
            )
          }
          return false
        })
      }
      return false
    },
    'event',
    `music-cache-invalidated.${change.source}`
  )
}
