import { reportCaughtError } from '@/lib/diagnostics'
export { reportCaughtError } from '@/lib/diagnostics'
import { coverOriginal } from '@/features/music/cover-image'
import { useCallback, useContext, useMemo, useSyncExternalStore } from 'react'
import { listen } from '@tauri-apps/api/event'
import { nativeCall, usePlayer as useHostPlayer, useProgress } from '@/lib/player'
import { useTheme as useHostTheme } from '@/features/settings/appearance/use-theme'
import { useCoverSource as useHostCoverSource } from '@/components/music/use-cover-source'
import { useMusicNavigation } from '@/features/workspace/music-navigation'
import {
  checkScope,
  useScope,
  PluginFullscreenPlayerScope,
  PluginNavigationScope,
  type Scope
} from './scope'
import type { ConfigSnapshot } from './configuration-types'
import type {
  PluginAudioAnalysis,
  PluginAudioAnalysisChunk,
  PluginAudioAnalysisOpenOptions,
  PluginAudioAnalysisSession,
  PluginAudioDspOptions,
  PluginCache,
  PluginDspSnapshot,
  PluginIpc,
  PluginLoudnessMetadata,
  PluginLyrics,
  PluginLyricsSnapshot,
  PluginListeningReport,
  PluginNowPlaying,
  PluginOutputDevices,
  PluginPlayback,
  PluginPlaybackOptions,
  PluginPlayerChanged,
  PluginPlayerControlAction,
  PluginPlayerEvents,
  PluginPlayerState,
  PluginPlayQueueOptions,
  PluginProcesses,
  PluginQueueChanged,
  PluginQueueOptions,
  PluginQueuePage,
  PluginRuntime,
  PluginTransitionPlan,
  PluginUi,
  PluginWaveformOptions,
  PluginWaveformResult,
  PluginWindows
} from '../../../packages/plugin-sdk/native'
export type * from '../../../packages/plugin-sdk/native'
export type { ConfigSnapshot } from './configuration-types'
import { pluginPath, resolvePluginPath } from './types'
export { MusicPageHeader } from '@/components/music/music-page'
export { Button } from '@/components/ui/button'
export { Progress } from '@/components/ui/progress'
export { Input } from '@/components/ui/input'
export { Icon } from './icon'
export {
  Tabs,
  TabsList,
  TabsTab,
  TabsPanel,
  TabsPanels
} from '@/components/animate-ui/components/base/tabs'
export { DownloadedSongList } from './downloaded-song-list'
export type { PluginSong } from './types'
export type PluginMenuSong = ReturnType<typeof import('./song-menu-context').publicMenuSong>
export { SongArtists, SongLikeButton, SongIdentity } from './song-components'

export function useSongPlayback() {
  const scope = useScope('player:control')
  return useCallback(
    (reference: import('@/features/music/types').EntityRef, mode: 'now' | 'next') =>
      hostCall<void>(scope, 'music.play-track', { reference, mode }),
    [scope]
  )
}

export function usePluginProcesses(): PluginProcesses {
  const scope = useScope('process:spawn')
  return useMemo<PluginProcesses>(
    () => ({
      spawn: (options) => hostCall(scope, 'process.spawn', options),
      get: (id) => hostCall(scope, 'process.get', { id }),
      read: (id, stream, cursor, maxBytes) =>
        hostCall(scope, 'process.read', { id, stream, cursor, maxBytes }),
      write: (id, data) => hostCall(scope, 'process.write', { id, data }),
      closeStdin: (id) => hostCall(scope, 'process.close-stdin', { id }),
      terminate: (id) => hostCall(scope, 'process.terminate', { id }),
      dispose: (id) => hostCall(scope, 'process.dispose', { id })
    }),
    [scope]
  )
}

export function usePluginIpc(): PluginIpc {
  const scope = useScope('ipc:connect')
  return useMemo<PluginIpc>(
    () => ({
      connect: (name) => hostCall(scope, 'ipc.connect', { name }),
      read: (id, options) => hostCall(scope, 'ipc.read', { id, ...options }),
      write: (id, data) => hostCall(scope, 'ipc.write', { id, data }),
      close: (id) => hostCall(scope, 'ipc.close', { id })
    }),
    [scope]
  )
}

export function usePluginRuntime(): PluginRuntime {
  const scope = useScope()
  return useMemo<PluginRuntime>(
    () => ({
      info: () => hostCall(scope, 'runtime.info', {})
    }),
    [scope]
  )
}

async function subscribeScopedEvent<T>(
  scope: Scope,
  permission: string,
  eventName: string,
  callback: (payload: T) => void
): Promise<() => void> {
  checkScope(scope, permission)
  let disposed = false
  const unlisten = await listen<{ pluginId: string; generation: number; payload: T }>(
    eventName,
    ({ payload }) => {
      if (
        disposed ||
        !scope.active ||
        payload.pluginId !== scope.descriptor.manifest.id ||
        payload.generation !== scope.descriptor.generation
      )
        return
      callback(payload.payload)
    }
  )
  if (!scope.active) {
    unlisten()
    checkScope(scope)
  }
  const cleanup = () => {
    if (disposed) return
    disposed = true
    unlisten()
    scope.cleanups?.delete(cleanup)
  }
  scope.cleanups ??= new Set()
  scope.cleanups.add(cleanup)
  return cleanup
}

export function usePluginPlayerEvents(): PluginPlayerEvents {
  const scope = useScope('player:read')
  return useMemo<PluginPlayerEvents>(
    () => ({
      subscribePlayerChanged: (callback: (event: PluginPlayerChanged) => void) =>
        subscribeScopedEvent(scope, 'player:read', 'plugin-player-changed', callback),
      subscribeNowPlaying: (callback: (event: PluginNowPlaying) => void) =>
        subscribeScopedEvent(scope, 'player:read', 'plugin-now-playing', callback),
      subscribeScrobble: (callback: (event: PluginListeningReport) => void) =>
        subscribeScopedEvent(scope, 'player:read', 'plugin-scrobble', callback),
      subscribePlayEnded: (callback: (event: PluginListeningReport) => void) =>
        subscribeScopedEvent(scope, 'player:read', 'plugin-play-ended', callback),
      subscribeQueueChanged: (callback: (event: PluginQueueChanged) => void) =>
        subscribeScopedEvent(scope, 'player:read', 'plugin-queue-changed', callback)
    }),
    [scope]
  )
}

export function usePluginPlayback(): PluginPlayback {
  const scope = useScope('player:read')
  return useMemo<PluginPlayback>(
    () => ({
      read: () => hostCall<PluginPlayerState>(scope, 'player.read', {}),
      queue: (options?: PluginQueueOptions) =>
        hostCall<PluginQueuePage>(scope, 'player.queue', options ?? {}),
      devices: () => hostCall<PluginOutputDevices>(scope, 'player.devices', {}),
      waveform: (options?: PluginWaveformOptions) =>
        hostCall<PluginWaveformResult>(scope, 'player.waveform', options ?? {}),
      dsp: () => hostCall<PluginDspSnapshot>(scope, 'player.dsp', {}),
      setDsp: (options: PluginAudioDspOptions) => {
        checkScope(scope, 'player:control')
        return hostCall<PluginAudioDspOptions>(scope, 'player.set-dsp', options)
      },
      loudness: (key?: string) =>
        hostCall<PluginLoudnessMetadata>(scope, 'player.loudness', key ? { key } : {}),
      transition: () => hostCall<PluginTransitionPlan | null>(scope, 'player.transition', {}),
      setTransition: (plan: PluginTransitionPlan) => {
        checkScope(scope, 'player:control')
        return hostCall<PluginTransitionPlan>(scope, 'player.set-transition', plan)
      },
      clearTransition: () => {
        checkScope(scope, 'player:control')
        return hostCall<void>(scope, 'player.clear-transition', {})
      },
      control: (action: PluginPlayerControlAction) => {
        checkScope(scope, 'player:control')
        return hostCall<void>(scope, 'player.control', action)
      },
      setDevice: (deviceId: string | null) => {
        checkScope(scope, 'player:control')
        return hostCall<{ deviceId: string | null }>(scope, 'player.set-device', { deviceId })
      },
      setOptions: (patch: Partial<PluginPlaybackOptions>) => {
        checkScope(scope, 'player:control')
        return hostCall<PluginPlaybackOptions>(scope, 'player.set-options', patch)
      },
      playQueue: (options: PluginPlayQueueOptions) => {
        checkScope(scope, 'player:control')
        checkScope(scope, 'music:metadata')
        return hostCall<void>(scope, 'music.play-queue', options)
      }
    }),
    [scope]
  )
}

export function usePluginAudioAnalysis(): PluginAudioAnalysis {
  const scope = useScope('audio:analyze')
  return useMemo<PluginAudioAnalysis>(
    () => ({
      open: (options?: PluginAudioAnalysisOpenOptions) =>
        hostCall<PluginAudioAnalysisSession>(scope, 'audio.open-analysis', options ?? {}),
      read: (id: number, maxBytes?: number) =>
        hostCall<PluginAudioAnalysisChunk>(scope, 'audio.read-analysis', { id, maxBytes }),
      close: (id: number) => hostCall<void>(scope, 'audio.close-analysis', { id })
    }),
    [scope]
  )
}

export function usePluginLyrics(): PluginLyrics {
  const scope = useScope('lyrics:read')
  return useMemo<PluginLyrics>(
    () => ({
      current: () => hostCall<PluginLyricsSnapshot>(scope, 'player.lyrics', {}),
      subscribe: (callback: (snapshot: PluginLyricsSnapshot) => void) =>
        subscribeScopedEvent(scope, 'lyrics:read', 'plugin-lyrics-changed', callback)
    }),
    [scope]
  )
}

export function usePluginCache(): PluginCache {
  const scope = useScope('music:metadata')
  return useMemo<PluginCache>(
    () => ({
      invalidate: (options) => hostCall<void>(scope, 'cache.invalidate', options ?? {})
    }),
    [scope]
  )
}

export function usePluginUi(): PluginUi {
  const scope = useScope()
  return useMemo<PluginUi>(
    () => ({
      toast: (text) => hostCall<void>(scope, 'ui.toast', { text }),
      dialog: (options) => hostCall<boolean>(scope, 'ui.dialog', options),
      openUrl: (url) => hostCall<void>(scope, 'ui.open-url', { url })
    }),
    [scope]
  )
}

export function usePluginWindows(): PluginWindows {
  const scope = useScope('window:manage')
  return useMemo<PluginWindows>(
    () => ({
      open: (id, options) => hostCall(scope, 'windows.open', { ...options, id }),
      update: (id, options) => hostCall(scope, 'windows.update', { ...options, id }),
      show: (id) => hostCall(scope, 'windows.show', { id }),
      hide: (id) => hostCall(scope, 'windows.hide', { id }),
      close: (id) => hostCall(scope, 'windows.close', { id }),
      startDragging: (id) => hostCall(scope, 'windows.start-dragging', { id })
    }),
    [scope]
  )
}

export type * from '@/features/music/types'
export function useMusicSource(): import('@/features/music/types').MusicSourceClient {
  const scope = useScope()
  return useMemo(
    () => ({
      sources: () => {
        checkScope(scope, 'music:metadata')
        return hostCall<import('@/features/music/types').SourceDescriptor[]>(
          scope,
          'music.sources',
          {}
        )
      },
      getTrack: (reference: import('@/features/music/types').EntityRef) => {
        checkScope(scope, 'music:metadata')
        return hostCall<import('@/features/music/types').MusicTrack>(scope, 'music.read-track', {
          reference
        })
      },
      query: (source: string, request: import('@/features/music/types').MusicReadRequest) => {
        const account = [
          'librarySummary',
          'libraryCollections',
          'libraryTracks',
          'favoritesTracks',
          'history',
          'favorites',
          'recommendedTracks'
        ].includes(request.operation)
        checkScope(scope, account ? 'music:library' : 'music:metadata')
        return hostCall<Exclude<import('@/features/music/types').MusicResponse, { type: 'write' }>>(
          scope,
          'music.query',
          { source, request }
        )
      },
      write: (source: string, request: import('@/features/music/types').MusicWriteRequest) => {
        checkScope(scope, 'music:write')
        return hostCall<Extract<import('@/features/music/types').MusicResponse, { type: 'write' }>>(
          scope,
          'music.write',
          { source, request }
        )
      }
    }),
    [scope]
  )
}
export interface PluginHttpRequest {
  url: string
  method?: string
  headers?: Record<string, string>
  body?: string
  /** Omitted or zero waits without a deadline; positive integers set one. */
  timeoutMs?: number
  /** Follow redirects; defaults to true. */
  followRedirects?: boolean
  responseType?: 'text' | 'none'
}
export interface PluginHttpResponse {
  status: number
  headers: Record<string, string>
  body: string
  cookies?: string[]
  finalUrl: string
}
export function usePluginHttp() {
  const scope = useScope()
  return useMemo(
    () => ({
      request: (request: PluginHttpRequest) =>
        hostCall<PluginHttpResponse>(scope, 'http.request', request)
    }),
    [scope]
  )
}

export function usePluginClipboard() {
  const scope = useScope('clipboard:read')
  return useMemo(
    () => ({
      readText: () => hostCall<string>(scope, 'clipboard.read-text', {}),
      async subscribe(callback: (text: string) => void): Promise<() => void> {
        checkScope(scope, 'clipboard:read')
        let disposed = false
        const unlisten = await listen<{ pluginId: string; generation: number; text: string }>(
          'plugin-clipboard-changed',
          ({ payload }) => {
            if (
              disposed ||
              !scope.active ||
              payload.pluginId !== scope.descriptor.manifest.id ||
              payload.generation !== scope.descriptor.generation
            )
              return
            callback(payload.text)
          }
        )
        if (!scope.active) {
          unlisten()
          checkScope(scope)
        }
        const cleanup = () => {
          if (disposed) return
          disposed = true
          unlisten()
          scope.cleanups?.delete(cleanup)
        }
        scope.cleanups ??= new Set()
        scope.cleanups.add(cleanup)
        return cleanup
      }
    }),
    [scope]
  )
}

async function hostCall<T>(scope: Scope, operation: string, args: unknown): Promise<T> {
  checkScope(scope)
  const result = await nativeCall<string>('plugin_host_call', {
    id: scope.descriptor.manifest.id,
    generation: scope.descriptor.generation,
    operation,
    args: JSON.stringify(args)
  })
  checkScope(scope)
  return JSON.parse(result) as T
}
export function usePluginBackend() {
  const scope = useScope()
  return useMemo(
    () => ({
      async call<T = unknown>(method: string, args: unknown = null): Promise<T> {
        checkScope(scope)
        const result = await nativeCall<string>('plugin_call', {
          id: scope.descriptor.manifest.id,
          generation: scope.descriptor.generation,
          method,
          args: JSON.stringify(args)
        })
        checkScope(scope)
        return JSON.parse(result) as T
      }
    }),
    [scope]
  )
}
export function usePluginEvent<T = unknown>(event: string): T | undefined {
  const scope = useScope()
  if (!/^[a-zA-Z0-9_-]{1,64}$/.test(event)) throw new Error('事件名称无效')
  const subscribe = useCallback(
    (listener: () => void) => {
      scope.listeners.add(listener)
      return () => {
        scope.listeners.delete(listener)
      }
    },
    [scope]
  )
  return useSyncExternalStore(subscribe, () => scope.events.get(event) as T | undefined)
}
export function usePluginStorage() {
  const scope = useScope('storage')
  return useMemo(
    () => ({
      get: <T = unknown>(key: string) => hostCall<T | null>(scope, 'storage.get', { key }),
      set: (key: string, value: unknown) => hostCall<void>(scope, 'storage.set', { key, value }),
      delete: (key: string) => hostCall<void>(scope, 'storage.delete', { key })
    }),
    [scope]
  )
}
export function usePluginNavigate() {
  const scope = useScope('ui')
  const local = useContext(PluginNavigationScope)
  const { navigate } = useMusicNavigation()
  return useCallback(
    (path = '/') => {
      checkScope(scope, 'ui')
      pluginPath(scope.descriptor.manifest.id, path)
      if (local) {
        local.navigate(path)
        return
      }
      navigate('plugin', pluginPath(scope.descriptor.manifest.id, path))
    },
    [scope, navigate, local]
  )
}
export function usePluginRoute() {
  const scope = useScope('ui')
  const local = useContext(PluginNavigationScope)
  const { page } = useMusicNavigation()
  if (local) return { pathname: local.pathname, search: local.search }
  const route = page.view === 'plugin' ? resolvePluginPath(page.query) : undefined
  return route?.pluginId === scope.descriptor.manifest.id
    ? { pathname: route.pathname, search: route.search }
    : { pathname: '/', search: '' }
}
export function useFullscreenPlayerPanel(pageId: string) {
  const scope = useScope('ui')
  const context = useContext(PluginFullscreenPlayerScope)
  if (!/^[a-z][a-z0-9-]{0,63}$/.test(pageId)) throw new Error('全屏播放器面板页 ID 无效')
  if (
    !scope.descriptor.manifest.contributes.views.some(
      (view) => view.slot === 'fullscreen.player.panel' && view.id === pageId
    )
  )
    throw new Error(`插件未声明全屏播放器面板页 ${pageId}`)
  const label =
    scope.descriptor.manifest.contributes.views.find(
      (view) => view.slot === 'fullscreen.player.panel' && view.id === pageId
    )?.label ?? ''
  const show = useCallback(() => {
    checkScope(scope, 'ui')
    if (!context) throw new Error('全屏播放器面板只能在播放器扩展中使用')
    context.showPage(pageId)
  }, [context, pageId, scope])
  return {
    active: context?.pageId === pageId,
    label,
    show
  }
}
export function usePluginConfig() {
  const scope = useScope('config')
  return useMemo(
    () => ({
      getSnapshot: () => hostCall<ConfigSnapshot>(scope, 'config.get', {}),
      update: (patch: Record<string, unknown>, revision: number) =>
        hostCall<ConfigSnapshot>(scope, 'config.update', { patch, revision }),
      reset: (revision: number, keys?: string[]) =>
        hostCall<ConfigSnapshot>(scope, 'config.reset', { revision, keys }),
      async subscribe(callback: (snapshot: ConfigSnapshot) => void) {
        checkScope(scope, 'config')
        let disposed = false
        let serial = 0
        const unlisten = await listen<{ pluginId: string }>(
          'plugin-config-changed',
          ({ payload }) => {
            if (payload.pluginId !== scope.descriptor.manifest.id || disposed || !scope.active)
              return
            const request = ++serial
            void hostCall<ConfigSnapshot>(scope, 'config.get', {})
              .then((value) => {
                if (!disposed && request === serial && scope.active) callback(value)
              })
              .catch((cause) => reportCaughtError('app/src/plugins/sdk.ts', cause))
          }
        )
        if (!scope.active) {
          unlisten()
          checkScope(scope)
        }
        const cleanup = () => {
          if (disposed) return
          disposed = true
          unlisten()
          scope.cleanups?.delete(cleanup)
        }
        scope.cleanups ??= new Set()
        scope.cleanups.add(cleanup)
        return cleanup
      }
    }),
    [scope]
  )
}
export function usePluginFiles() {
  const scope = useScope()
  return useMemo(
    () => ({
      pickAudio: (extensions?: string[]) =>
        hostCall<{ root: string; path: string; name: string }[]>(scope, 'files.pick-audio', {
          extensions
        }),
      decodeAudio: (root: string, path: string) =>
        hostCall<{ path: string; format: 'mp3' | 'flac'; bytes: number }>(
          scope,
          'files.decode-audio',
          { root, path }
        ),
      roots: () => hostCall<{ id: string; writable: boolean }[]>(scope, 'files.roots', {}),
      stat: (root: string, path = '') =>
        hostCall<{ isDirectory: boolean; size: number }>(scope, 'files.stat', { root, path }),
      list: (root: string, path = '', offset = 0) =>
        hostCall<{
          entries: { name: string; isDirectory: boolean; isLink: boolean }[]
          nextOffset: number | null
        }>(scope, 'files.list', { root, path, offset }),
      mkdir: (root: string, path: string) => hostCall<void>(scope, 'files.mkdir', { root, path }),
      rename: (root: string, path: string, to: string) =>
        hostCall<void>(scope, 'files.rename', { root, path, to }),
      publish: (root: string, path: string, to: string) =>
        hostCall<void>(scope, 'files.publish', { root, path, to }),
      remove: (root: string, path: string) => hostCall<void>(scope, 'files.remove', { root, path }),
      open: async (root: string, path: string, mode: 'read' | 'readWrite' | 'create' = 'read') => {
        const { handle } = await hostCall<{ handle: number }>(scope, 'files.open', {
          root,
          path,
          mode
        })
        return {
          async read(offset: number, length = 32768) {
            const { data } = await hostCall<{ data: string }>(scope, 'files.read', {
              handle,
              offset,
              length
            })
            return Uint8Array.from(atob(data), (c) => c.charCodeAt(0))
          },
          write(offset: number, bytes: Uint8Array) {
            if (bytes.length > 32768) throw new Error('写入块超过 32KiB')
            const data = btoa(Array.from(bytes, (byte) => String.fromCharCode(byte)).join(''))
            return hostCall<{ bytes: number }>(scope, 'files.write', { handle, offset, data })
          },
          truncate: (length: number) => hostCall<void>(scope, 'files.truncate', { handle, length }),
          close: () => hostCall<void>(scope, 'files.close', { handle })
        }
      }
    }),
    [scope]
  )
}
export function usePlayer() {
  const scope = useScope('player:read')
  const state = useHostPlayer('index', 'queue', 'status', 'volume')
  const progress = useProgress()
  return useMemo(() => {
    const track = state.index === null ? undefined : state.queue[state.index]
    return {
      status: state.status,
      positionMs: progress.positionMs,
      durationMs: progress.durationMs,
      volume: state.volume,
      track: track
        ? {
            title: track.title,
            artist: track.artist,
            album: track.album,
            durationMs: track.durationMs,
            cover: /^https?:/.test(coverOriginal(track.cover)) ? coverOriginal(track.cover) : ''
          }
        : null,
      control: (action: 'pause' | 'resume' | 'toggle' | 'next' | 'previous' | 'stop') => {
        checkScope(scope, 'player:control')
        return hostCall<void>(scope, 'player.control', { action })
      }
    }
  }, [state, progress, scope])
}
export function useTheme() {
  useScope('ui')
  const [theme] = useHostTheme()
  return theme
}
export function useCoverSource(
  cover?: import('@/features/music/types').CoverInput,
  enabled = true,
  size: import('@/features/music/types').CoverSize = 'normal'
) {
  useScope('ui')
  return useHostCoverSource(cover, enabled, size)
}

export interface PluginClient {
  call<T = unknown>(operation: string, args?: unknown): Promise<T>
  openPage(path?: string): void
  openConfiguration(): void
}
export function createPluginClient(scope: Scope, navigate: (path: string) => void): PluginClient {
  return {
    call: (operation, args = {}) => hostCall(scope, operation, args),
    openPage: (path = '/') => {
      checkScope(scope, 'ui')
      navigate(pluginPath(scope.descriptor.manifest.id, path))
    },
    openConfiguration: () => {
      checkScope(scope, 'ui')
      window.dispatchEvent(
        new CustomEvent('plugin-open-configuration', { detail: scope.descriptor.manifest.id })
      )
    }
  }
}
