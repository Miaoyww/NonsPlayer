import { reportCaughtError } from '@/lib/diagnostics'
import { clearLibraryPreviews } from '@/features/library/shared/library-preview'
import { coverOriginal, type CoverInput } from '@/features/music/cover-image'
import type { MusicWriteChange } from '@/features/music/change-events'
import { ScopedMusicQueries } from '@/features/music/scoped-query'
import { isAndroid } from '@/lib/platform'
import { createPrivateFm } from '@/features/discovery/private-fm'
import { isTauri, convertFileSrc } from '@tauri-apps/api/core'
import { diagnosticInvoke as invoke } from '@/lib/diagnostics'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { useMemo, useSyncExternalStore } from 'react'
import {
  createPlayerStore,
  selectPlayerFields,
  type PlayerBootstrap,
  type PlayerStateEvent,
  type PlayerQueueEvent,
  type PlayerProgressEvent
} from '@/features/playback/state/player-store'
import {
  cachedCommands,
  coverCache,
  invalidateNativeCache,
  invalidateAggregateCache,
  invalidateCollectionCache,
  invalidateMusicSourceCache,
  invalidateMusicSourceContext,
  invalidateMusicWriteCache,
  requestCache,
  requestKey
} from '@/lib/runtime-cache'

export type TrackSource =
  | { kind: 'online'; track: import('@/features/music/types').MusicTrack }
  | {
      kind: 'local'
      path: string
      neteaseId: number | null
      cue?: { sheetPath: string; trackNumber: number; startMs: number; endMs: number }
    }
export interface MusicCredit {
  name: string
  reference?: import('@/features/music/types').EntityRef | null
}
export interface Track {
  key: string
  title: string
  aliases?: string[]
  artist: string
  album: string
  artists?: MusicCredit[]
  durationMs: number
  cover: CoverInput
  source: TrackSource
}
export type AudioOutputMode = 'shared' | 'wasapiExclusive'
export interface AudioOutputStatus {
  mode: AudioOutputMode
  sampleRate: number | null
  channels: number | null
  bitDepth: number | null
  sampleFormat: string | null
  fallbackReason: string | null
  fallbackSeq: number
}
export type PlaybackStatus = 'stopped' | 'loading' | 'playing' | 'paused' | 'buffering' | 'error'
export interface PlayerSnapshot {
  playbackSource?: {
    provider: string
    displayName: string
    platform: string
    changed: boolean
    track: import('@/features/music/types').EntityRef
    title: string
    artist: string
  } | null
  playbackMode?: 'local' | 'stream' | null
  localPlaybackAvailable?: boolean
  localPlaybackQuality?: string | null
  playbackOptions: {
    fades: boolean
    crossfade: boolean
    taskbarCover: boolean
    autoplay: boolean
    streamUseSystemProxy: boolean
    exclusiveMode: boolean
  }
  privateFmSession: number | null
  privateFmError?: string
  shuffle: boolean
  shuffleOrder: number[]
  repeatMode: 'off' | 'all' | 'one'
  revision: number
  queue: Track[]
  index: number | null
  status: PlaybackStatus
  positionMs: number
  durationMs: number
  volume: number
  deviceId: string | null
  outputStatus?: AudioOutputStatus
  actualQuality: string | null
  error: string | null
  mediaError: string | null
}
export interface Progress {
  revision: number
  positionMs: number
  durationMs: number
  status: PlaybackStatus
  receivedAt: number
}
export interface Lyrics {
  source: 'amll' | 'qq' | 'netease' | 'local' | (string & {})
  format: 'ttml' | 'yrc' | 'qrc' | 'lrc' | 'eslrc' | 'lys' | 'lqe'
  content: string
  translation: string | null
  romanization: string | null
}
export interface OutputDevice {
  id: string
  name: string
}

const initialSnapshot: PlayerSnapshot = {
  playbackOptions: {
    fades: false,
    crossfade: false,
    taskbarCover: false,
    autoplay: false,
    streamUseSystemProxy: true,
    exclusiveMode: false
  },
  privateFmSession: null,
  shuffle: false,
  shuffleOrder: [],
  repeatMode: 'off',
  revision: 0,
  queue: [],
  index: null,
  status: 'stopped',
  positionMs: 0,
  durationMs: 0,
  volume: isAndroid() ? 1 : 0.8,
  deviceId: null,
  outputStatus: {
    mode: 'shared',
    sampleRate: null,
    channels: null,
    bitDepth: null,
    sampleFormat: null,
    fallbackReason: null,
    fallbackSeq: 0
  },
  actualQuality: null,
  playbackMode: null,
  localPlaybackAvailable: false,
  localPlaybackQuality: null,
  error: null,
  mediaError: null
}
const playerStore = createPlayerStore(initialSnapshot)
export function usePlayer(): PlayerSnapshot
export function usePlayer<K extends keyof PlayerSnapshot>(...fields: K[]): Pick<PlayerSnapshot, K>
export function usePlayer(...fields: (keyof PlayerSnapshot)[]) {
  const fieldKey = fields.join('|')
  const getSnapshot = useMemo(
    () =>
      fields.length ? selectPlayerFields(playerStore.getSnapshot, fields) : playerStore.getSnapshot,
    [fieldKey]
  )
  return useSyncExternalStore(playerStore.subscribeState, getSnapshot)
}
const subscribeNothing = (_listener: () => void) => () => {}
export const useProgress = (enabled = true) =>
  useSyncExternalStore(
    enabled ? playerStore.subscribeProgress : subscribeNothing,
    playerStore.getProgress
  )
export const getPlayer = playerStore.getSnapshot
export const getProgress = playerStore.getProgress

export function adjacentIndex(
  state: Pick<PlayerSnapshot, 'index' | 'queue' | 'shuffle' | 'shuffleOrder' | 'repeatMode'>,
  direction: 'previous' | 'next'
): number | null {
  if (state.index === null || !state.queue[state.index]) return null
  const order = state.shuffle ? state.shuffleOrder : null
  const slot = order ? order.indexOf(state.index) : state.index
  if (slot < 0) return null
  const count = order ? order.length : state.queue.length
  let target = slot + (direction === 'next' ? 1 : -1)
  if (target < 0 || target >= count) {
    if (!state.shuffle && state.repeatMode === 'off') return null
    target = (target + count) % count
  }
  return order ? order[target] : target
}

export function collectionStartIndex(length: number): number {
  if (!getPlayer().shuffle || length < 2) return 0
  return Math.floor(Math.random() * length)
}

const musicQueries = new ScopedMusicQueries(requestCache, invoke)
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
export function scopedNativeCall<T>(
  source: string,
  command: string,
  args?: Record<string, unknown>
): Promise<T> {
  if (!isTauri()) return Promise.reject(new Error('请在 NonsPlayer 桌面应用中使用此功能。'))
  return musicQueries.read<T>(source, command, args)
}

export async function nativeCall<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  if (!isTauri()) throw new Error('请在 NonsPlayer 桌面应用中使用此功能。')
  const diagnostic = diagnosticContext(command, args)
  if (command === 'runtime_cover') {
    const access = await invoke<string>('runtime_cover_access', { url: args?.url })
    const key = requestKey(command, args)
    type CoverEntry = { access: string; data: string }
    const previous = coverCache.peek<CoverEntry>(key)
    if (previous && previous.access !== access)
      coverCache.delete(key, 'access', 'runtime_cover.accessChanged')
    const result = await coverCache.get<CoverEntry>(
      key,
      async () => ({
        access,
        data: convertFileSrc(await invoke<string>(command, args))
      }),
      {
        validate: async () => {
          if ((await invoke<string>('runtime_cover_access', { url: args?.url })) !== access)
            throw new Error('封面来源状态已变化')
        },
        diagnostic,
        trigger: 'runtime_cover.load'
      }
    )
    if (result.access !== access) {
      coverCache.delete(key, 'access', 'runtime_cover.accessChanged')
      throw new Error('封面来源状态已变化')
    }
    return result.data as T
  }
  if (cachedCommands.has(command) && (command !== 'extension_store_index' || args?.source)) {
    const key = requestKey(command, args)

    if (command === 'music_query' || command === 'music_read_track') {
      const reference = args?.reference as { source?: string } | undefined
      return scopedNativeCall<T>(String(args?.source ?? reference?.source), command, args)
    }
    const value = await requestCache.get<T>(key, () => invoke<T>(command, args), {
      refresh: Boolean(args?.refresh),
      diagnostic,
      trigger: `nativeCall.${command}${args?.refresh ? '.refresh' : ''}`,
      meta: {
        command,
        kind: typeof args?.kind === 'string' ? args.kind : undefined,
        id: typeof args?.id === 'string' ? args.id : undefined
      },
      retryInvalidated:
        command === 'local_entities' ||
        command === 'local_entity_detail' ||
        command === 'local_entity_tracks'
          ? 2
          : undefined
    })
    if (command === 'track_lyrics' && value === null)
      requestCache.delete(key, 'refresh', 'nativeCall.track_lyrics.empty')
    return value
  }
  const result = await invoke<T>(command, args)
  if (command === 'aggregate_write')
    invalidateAggregateCache(String(result), 'refresh', 'nativeCall.aggregate_write')
  if (
    [
      'create_local_playlist',
      'rename_local_playlist',
      'delete_local_playlist',
      'add_local_playlist_track',
      'remove_local_playlist_track',
      'reorder_local_playlist'
    ].includes(command)
  )
    invalidateAggregateCache(String(args?.id ?? result), 'refresh', `nativeCall.${command}`)
  const affected: Record<string, string[]> = {
    extension_store_install: ['extension_store_index'],
    plugin_install: ['extension_store_index'],
    plugin_action: ['extension_store_index'],
    plugin_discover: ['extension_store_index'],
    adapter_install: ['extension_store_index'],
    adapter_uninstall: ['extension_store_index'],
    import_music: [
      'local_music',
      'local_entities',
      'local_entity_detail',
      'local_entity_tracks',
      'local_track_information'
    ],
    add_music_folder: [
      'local_music',
      'local_entities',
      'local_entity_detail',
      'local_entity_tracks',
      'local_track_information'
    ],
    pick_music_folder: [
      'local_music',
      'local_entities',
      'local_entity_detail',
      'local_entity_tracks',
      'local_track_information'
    ],
    remove_music_folder: [
      'local_music',
      'local_entities',
      'local_entity_detail',
      'local_entity_tracks',
      'local_track_information'
    ],
    rescan_music_folders: [
      'local_music',
      'local_entities',
      'local_entity_detail',
      'local_entity_tracks',
      'local_track_information'
    ],
    local_cover_repair: [
      'local_music',
      'local_entities',
      'local_entity_detail',
      'local_entity_tracks',
      'local_track_information'
    ],
    local_track_update_tags: [
      'local_music',
      'local_entities',
      'local_entity_detail',
      'local_entity_tracks',
      'local_track_information'
    ],
    local_artist_avatar_select: ['local_entities', 'local_entity_detail'],
    local_artist_avatar_restore: ['local_entities', 'local_entity_detail'],
    bind_local_lyrics: ['track_lyrics', 'local_music'],
    set_lyric_correction: ['track_lyrics', 'local_track_lyrics'],
    set_lyric_endpoints: ['track_lyrics'],
    set_lyric_sources: ['track_lyrics'],
    set_local_preferences: [
      'track_lyrics',
      'local_entities',
      'local_entity_detail',
      'local_entity_tracks'
    ],
    create_local_playlist: ['local_entities', 'local_entity_detail'],
    rename_local_playlist: ['local_entities', 'local_entity_detail'],
    delete_local_playlist: ['local_entities', 'local_entity_detail', 'local_entity_tracks'],
    add_local_playlist_track: ['local_entities', 'local_entity_detail', 'local_entity_tracks'],
    remove_local_playlist_track: ['local_entities', 'local_entity_detail', 'local_entity_tracks'],
    reorder_local_playlist: ['local_entities', 'local_entity_detail', 'local_entity_tracks'],
    clear_local_cache: ['track_lyrics'],
    set_local_cache_options: ['track_lyrics']
  }
  if (command === 'music_select_account' || command === 'music_remove_account') {
    const source = (args?.reference as { source?: string } | undefined)?.source
    if (source) invalidateMusicSourceContext(source, `nativeCall.${command}`)
    else invalidateNativeCache([...cachedCommands], 'context', `nativeCall.${command}`)
  } else if (affected[command])
    invalidateNativeCache(
      affected[command],
      command === 'clear_local_cache' ? 'clear' : 'refresh',
      `nativeCall.${command}`
    )
  return result
}

let privateFm: ReturnType<typeof createPrivateFm> | undefined
export function retryPrivateFm() {
  privateFm?.retry()
}

export async function connectPlayer(options: { observerOnly?: boolean } = {}): Promise<UnlistenFn> {
  if (!isTauri()) return () => {}
  const fm = options.observerOnly
    ? undefined
    : createPrivateFm(getPlayer, nativeCall, playerStore.privateFmError)
  if (fm) privateFm = fm
  const listeners: UnlistenFn[] = []
  let disposed = false
  let syncing: Promise<void> | undefined
  function synchronize() {
    return (syncing ??= nativeCall<PlayerBootstrap>('player_snapshot')
      .then((value) => {
        if (!disposed) playerStore.bootstrap(value)
      })
      .finally(() => {
        syncing = undefined
      }))
  }
  function recover() {
    if (playerStore.needsSnapshot)
      void synchronize().catch((cause) => {
        reportCaughtError('app/src/lib/player.ts', cause)

        // A later event can retry; retain the last consistent view on IPC failure.
      })
  }
  try {
    listeners.push(
      await listen<PlayerStateEvent>('player-state', ({ payload }) => {
        if (disposed) return
        playerStore.state(payload)
        recover()
      })
    )
    listeners.push(
      await listen<PlayerQueueEvent>('player-queue', ({ payload }) => {
        if (disposed) return
        playerStore.queue(payload)
      })
    )
    listeners.push(
      await listen<PlayerProgressEvent>('player-progress', ({ payload }) => {
        if (!disposed) playerStore.progress(payload)
      })
    )
    if (fm) listeners.push(playerStore.subscribeState(() => fm.update()))
    listeners.push(
      await listen('lyrics-updated', () =>
        invalidateNativeCache(['track_lyrics'], 'event', 'lyrics-updated')
      )
    )
    listeners.push(
      await listen('lyric-correction-changed', () =>
        invalidateNativeCache(
          ['track_lyrics', 'local_track_lyrics'],
          'event',
          'lyric-correction-changed'
        )
      )
    )
    listeners.push(
      await listen<import('@/features/music/types').EntityRef>(
        'music-collection-updated',
        ({ payload }) => invalidateCollectionCache(payload)
      )
    )
    listeners.push(
      await listen('music-changed', () => {
        clearLibraryPreviews()
        invalidateNativeCache(undefined, 'event', 'music-changed')
      })
    )
    listeners.push(
      await listen<MusicWriteChange>('music-write', ({ payload }) => {
        invalidateMusicWriteCache(payload)
        if (
          payload.operation === 'createPlaylist' ||
          payload.operation === 'updatePlaylist' ||
          payload.operation === 'deletePlaylist' ||
          payload.operation === 'playlistTrack'
        )
          clearLibraryPreviews()
      })
    )
    listeners.push(
      await listen<{ source: string; paths?: string[] }>(
        'music-cache-invalidated',
        ({ payload }) => {
          invalidateMusicSourceCache(payload)
          if (
            !payload.paths?.length ||
            payload.paths.some(
              (p) =>
                p === 'library' ||
                p === 'favorites' ||
                p === 'playlist' ||
                p.startsWith('playlist/')
            )
          )
            clearLibraryPreviews()
        }
      )
    )
    listeners.push(
      await listen<string>('music-account-changed', ({ payload }) =>
        typeof payload === 'string' && payload
          ? invalidateMusicSourceContext(payload, 'music-account-changed')
          : invalidateNativeCache(undefined, 'context', 'music-account-changed')
      )
    )
    await synchronize()
    recover()
    return () => {
      disposed = true
      fm?.dispose()
      if (privateFm === fm) privateFm = undefined
      listeners.forEach((unlisten) => unlisten())
    }
  } catch (error) {
    reportCaughtError('app/src/lib/player.ts', error)

    disposed = true
    fm?.dispose()
    if (privateFm === fm) privateFm = undefined
    listeners.forEach((unlisten) => unlisten())
    throw error
  }
}

export function currentPosition(now = performance.now()): number {
  const progress = getProgress()
  const advance =
    progress.status === 'playing' ? Math.min(500, Math.max(0, now - progress.receivedAt)) : 0
  return Math.round(
    Math.min(progress.durationMs || Number.MAX_SAFE_INTEGER, progress.positionMs + advance)
  )
}

export function coverSource(input: CoverInput): string | undefined {
  const cover = coverOriginal(input)
  if (!cover) return undefined
  if (cover.startsWith('https://') || cover.startsWith('http://')) return cover
  if (cover.startsWith('nons-cover://')) return undefined
  return isTauri() ? convertFileSrc(cover) : undefined
}

export function formatTime(ms: number) {
  const seconds = Math.floor(Math.max(0, ms) / 1000)
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, '0')}`
}

export function errorText(error: unknown): string {
  const messages: Record<string, string> = {
    unauthenticated: '登录已失效，请重新登录',
    notFound: '音乐资源不存在',
    permissionDenied: '当前账号无权执行此操作',
    regionRestricted: '当前地区不可用',
    rateLimited: '音乐来源繁忙，请稍后重试',
    network: '音乐请求失败，请检查网络后重试',
    unsupported: '音乐来源不支持此能力',
    sourceUnavailable: '音乐来源已停用或不可用',
    cancelled: '音乐请求已取消',
    deadlineExceeded: '音乐请求超时，请重试',
    staleContext: '账号或音乐来源状态已变化，请重试',
    invalidData: '音乐来源返回了无效数据',
    internal: '音乐服务不可用'
  }
  if (
    error &&
    typeof error === 'object' &&
    'code' in error &&
    error.code === 'rateLimited' &&
    'retryAfterMs' in error &&
    typeof error.retryAfterMs === 'number' &&
    Number.isFinite(error.retryAfterMs) &&
    error.retryAfterMs > 0
  ) {
    const seconds = Math.max(1, Math.ceil(error.retryAfterMs / 1000))
    return `操作过于频繁，请 ${seconds} 秒后重试`
  }
  if (
    error &&
    typeof error === 'object' &&
    'code' in error &&
    typeof error.code === 'string' &&
    messages[error.code]
  )
    return messages[error.code]
  if (
    error &&
    typeof error === 'object' &&
    'message' in error &&
    typeof error.message === 'string' &&
    error.message
  )
    return error.message
  return error instanceof Error ? error.message : String(error)
}

export const statusLabels: Record<PlaybackStatus, string> = {
  stopped: '已停止',
  loading: '正在加载',
  playing: '正在播放',
  paused: '已暂停',
  buffering: '正在缓冲',
  error: '播放失败'
}
