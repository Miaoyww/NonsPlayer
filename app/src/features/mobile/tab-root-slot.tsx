import { reportCaughtError } from '@/lib/diagnostics'
import { memo, useEffect } from 'react'
import { isAndroid } from '@/lib/platform'
import { useMusicNavigation, type MusicView } from '@/features/workspace/music-navigation'
import {
  WorkspaceRouteView,
  loadDiscovery,
  loadMediaLibraryPage,
  loadMobileMusicLibrary,
  loadSearchPage
} from '@/features/workspace/workspace-route-view'

const tabLoaders = {
  library: loadMobileMusicLibrary,
  discover: loadDiscovery,
  search: loadSearchPage,
  local: loadMediaLibraryPage
} as const

const preloadedTabs = new Set<string>()
export function preloadTabRoot(id: string) {
  if (preloadedTabs.has(id)) return
  const loader = tabLoaders[id as keyof typeof tabLoaders]
  if (!loader) return
  preloadedTabs.add(id)
  void loader().catch((error) => reportCaughtError(`tab_root.preload.${id}`, error))
}

let preheating = false
function preloadMobileTabRoots(activeId?: string) {
  if (activeId) preloadedTabs.add(activeId)
  if (preheating || typeof window === 'undefined') return
  preheating = true
  const order: (keyof typeof tabLoaders)[] = ['library', 'discover', 'search', 'local']
  let cursor = 0
  const scheduleIdle = (fn: () => void) => {
    const win = window as Window & {
      requestIdleCallback?: (cb: () => void, opts?: { timeout?: number }) => number
    }
    if (typeof win.requestIdleCallback === 'function') {
      win.requestIdleCallback(fn, { timeout: 400 })
    } else {
      window.setTimeout(fn, 120)
    }
  }
  const step = () => {
    while (cursor < order.length && preloadedTabs.has(order[cursor])) cursor++
    if (cursor >= order.length) return
    const id = order[cursor++]
    preloadedTabs.add(id)
    void tabLoaders[id]()
      .catch((error) => reportCaughtError(`tab_root.preload.${id}`, error))
      .finally(() => {
        if (cursor < order.length) scheduleIdle(step)
      })
  }
  scheduleIdle(step)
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
