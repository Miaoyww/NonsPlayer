import { reportCaughtError } from '@/lib/diagnostics'
import { memo, useEffect } from 'react'
import { isAndroid } from '@/lib/platform'
import { useMusicNavigation, type MusicView } from '@/features/workspace/music-navigation'
import {
  WorkspaceRouteView,
  loadDiscovery,
  loadEntityPage,
  loadLocalPlaylistPage,
  loadMediaLibraryPage,
  loadMobileMusicLibrary,
  loadMusicLibrary,
  loadSearchPage,
  loadStreamingPlaylistPage
} from '@/features/workspace/workspace-route-view'
import { loadLyricsView } from '@/features/lyrics/fullscreen-player'

const mobileTabLoaders = {
  library: loadMobileMusicLibrary,
  discover: loadDiscovery,
  search: loadSearchPage,
  local: loadMediaLibraryPage
} as const

const desktopChunkLoaders = {
  library: loadMusicLibrary,
  discover: loadDiscovery,
  local: loadMediaLibraryPage,
  search: loadSearchPage,
  fullscreen: loadLyricsView,
  'streaming-playlist': loadStreamingPlaylistPage,
  entity: loadEntityPage,
  'local-playlist': loadLocalPlaylistPage
} as const

const preloadedTabs = new Set<string>()
export function preloadTabRoot(id: string) {
  const key = `${isAndroid() ? 'mobile' : 'desktop'}:${id}`
  if (preloadedTabs.has(key)) return
  const loader = isAndroid()
    ? mobileTabLoaders[id as keyof typeof mobileTabLoaders]
    : desktopChunkLoaders[id as keyof typeof desktopChunkLoaders]
  if (!loader) return
  preloadedTabs.add(key)
  void loader().catch((error) => reportCaughtError(`tab_root.preload.${id}`, error))
}

function scheduleIdleStep(fn: () => void) {
  const win = window as Window & {
    requestIdleCallback?: (cb: () => void, opts?: { timeout?: number }) => number
  }
  if (typeof win.requestIdleCallback === 'function') {
    win.requestIdleCallback(fn, { timeout: 400 })
  } else {
    window.setTimeout(fn, 120)
  }
}

let preheating = false
function preloadMobileTabRoots(activeId?: string) {
  if (activeId) preloadedTabs.add(`mobile:${activeId}`)
  if (preheating || typeof window === 'undefined') return
  preheating = true
  const order: (keyof typeof mobileTabLoaders)[] = ['library', 'discover', 'search', 'local']
  let cursor = 0
  const step = () => {
    while (cursor < order.length && preloadedTabs.has(`mobile:${order[cursor]}`)) cursor++
    if (cursor >= order.length) return
    const id = order[cursor++]
    preloadedTabs.add(`mobile:${id}`)
    void mobileTabLoaders[id]()
      .catch((error) => reportCaughtError(`tab_root.preload.${id}`, error))
      .finally(() => {
        if (cursor < order.length) scheduleIdleStep(step)
      })
  }
  scheduleIdleStep(step)
}

let desktopPreheating = false
export function scheduleDesktopPreload(activeId?: string) {
  if (activeId) preloadedTabs.add(`desktop:${activeId}`)
  if (desktopPreheating || isAndroid() || typeof window === 'undefined') return
  desktopPreheating = true
  const order: (keyof typeof desktopChunkLoaders)[] = [
    'library',
    'discover',
    'local',
    'fullscreen',
    'streaming-playlist',
    'entity',
    'search',
    'local-playlist'
  ]
  let cursor = 0
  const step = () => {
    while (cursor < order.length && preloadedTabs.has(`desktop:${order[cursor]}`)) cursor++
    if (cursor >= order.length) return
    const id = order[cursor++]
    preloadedTabs.add(`desktop:${id}`)
    void desktopChunkLoaders[id]()
      .catch((error) => reportCaughtError(`desktop_chunk.preload.${id}`, error))
      .finally(() => {
        if (cursor < order.length) scheduleIdleStep(step)
      })
  }
  scheduleIdleStep(step)
}

/**
 * One tab root inside the scroll-snap pager.
 *
 * Delegates view dispatch to `WorkspaceRouteView` while `ScopedMusicPage`
 * freezes `page` to this tab's root and `v` selects which root branch to render.
 * Navigation still goes to the real global history, so tapping a collection pushes
 * a detail page and the pager steps aside.
 */
export const TabRootSlot = memo(function TabRootSlot({
  v,
  onError,
  onNotice,
  refresh,
  importing,
  onImport
}: {
  v: MusicView
  onError: (cause: unknown) => void
  onNotice: (message: string) => void
  refresh: number
  importing: boolean
  onImport: () => void
}) {
  useEffect(() => {
    if (isAndroid()) preloadMobileTabRoots(v)
  }, [v])
  const { page } = useMusicNavigation()

  return (
    <WorkspaceRouteView
      view={v}
      query={page.query}
      collection={page.collection}
      refresh={refresh}
      importing={importing}
      onImport={onImport}
      onError={onError}
      onNotice={onNotice}
    />
  )
})
