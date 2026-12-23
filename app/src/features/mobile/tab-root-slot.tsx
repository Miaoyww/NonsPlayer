import { reportCaughtError } from '@/lib/diagnostics'
import { memo, Suspense, lazy, useEffect } from 'react'
import { isAndroid } from '@/lib/platform'
import { useAndroidViewportState } from '@/lib/android-viewport'
import { supportsMusicPage } from '@/features/music/source-capabilities'
import { sourceLabel } from '@/features/music/source-label'
import { MusicPage } from '@/components/music/music-page'
import { MusicPageSkeleton, LibraryPageSkeleton } from '@/components/music/loading'
import { ActionButton } from '@/components/music/action-button'
import { useMusicNavigation, type MusicView } from '@/features/workspace/music-navigation'
import { useMusicSources } from '@/features/music/use-music-sources'
import { AggregateSection } from '@/features/aggregate/aggregate-page'
import { isTauri } from '@tauri-apps/api/core'

const loadMediaLibraryPage = () => import('@/features/media-library/media-library-page')
const loadDiscovery = () => import('@/features/discovery/discovery')
const loadSearchPage = () => import('@/features/search/search-page')
const loadMobileMusicLibrary = () => import('@/features/library/music-library/mobile-music-library')
const loadMusicLibrary = () => import('@/features/library/music-library/music-library')

const MediaLibraryPage = lazy(loadMediaLibraryPage)
const Discovery = lazy(loadDiscovery)
const SearchPage = lazy(loadSearchPage)
const MobileMusicLibrary = lazy(loadMobileMusicLibrary)
const MusicLibrary = lazy(loadMusicLibrary)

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
 * This is deliberately a separate component: `MusicWorkspace`'s big conditional
 * render chain reads the GLOBAL page, so mounting three copies of it would make
 * every slot show the same view. Here the `ScopedMusicPage` wrapper (applied by
 * the caller) freezes `page.view` to this tab's root, while `v` selects which
 * branch to render. Navigation still goes to the real global history, so tapping
 * a collection pushes a detail page and the pager steps aside.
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
  const { orientation } = useAndroidViewportState()
  const useMobileLibrary = isAndroid() && orientation !== 'landscape'
  const { page, navigate } = useMusicNavigation()
  const sources = useMusicSources()
  const currentSource = sources.preferences?.current
  const currentStatus = sources.statuses.find((item) => item.descriptor.source === currentSource)

  if (v === 'local') {
    return (
      <Suspense fallback={<MusicPageSkeleton view="local" />}>
        <MediaLibraryPage
          refresh={refresh}
          importing={importing}
          onImport={onImport}
          onError={onError}
          onNotice={onNotice}
        />
      </Suspense>
    )
  }

  if (v === 'search') {
    return (
      <Suspense fallback={<MusicPageSkeleton view="search" title={page.query} />}>
        <SearchPage key="mobile-search" onError={onError} onNotice={onNotice} />
      </Suspense>
    )
  }

  if (v === 'discover' || v === 'library') {
    if (isTauri() && (!currentSource || !currentStatus?.enabled)) {
      return sources.loading && !sources.error ? (
        v === 'library' ? (
          <LibraryPageSkeleton />
        ) : (
          <MusicPageSkeleton view="discover" />
        )
      ) : (
        <MusicPage>
          {v === 'library' && <AggregateSection onError={onError} />}
          <p role="status" className="py-6 text-sm text-muted-foreground">
            {currentSource
              ? `${sourceLabel(
                  currentSource,
                  sources.statuses.map((value) => value.descriptor)
                )}当前不可用，请选择其他来源或在设置中启用。`
              : '正在读取音乐来源…'}
          </p>
          <ActionButton variant="outline" onClick={() => navigate('accounts')}>
            选择音乐来源
          </ActionButton>
        </MusicPage>
      )
    }
    if (!supportsMusicPage(currentStatus?.descriptor, v)) {
      return (
        <MusicPage>
          <p role="status" className="py-6 text-sm text-muted-foreground">
            此适配器未提供{v === 'library' ? '音乐库' : '发现'}页面，请选择其他账号。
          </p>
        </MusicPage>
      )
    }
  }

  if (v === 'discover') {
    return (
      <Suspense
        fallback={
          <MusicPageSkeleton view="discover" tracks={page.query === 'daily'} title="每日推荐" />
        }
      >
        <Discovery
          source={currentSource}
          key={`${currentSource}:${sources.revision}`}
          onError={onError}
          onNotice={onNotice}
        />
      </Suspense>
    )
  }

  // library (and its in-tab collection state, if any)
  return (
    <Suspense
      fallback={
        v === 'library' ? (
          <LibraryPageSkeleton />
        ) : (
          <MusicPageSkeleton view="collection" collection={page.collection} />
        )
      }
    >
      {useMobileLibrary ? (
        <MobileMusicLibrary
          readOnly={!currentStatus?.descriptor.capabilities.includes('playlistWrite')}
          key={v === 'library' ? `${currentSource}:${sources.revision}` : undefined}
          onError={onError}
          onNotice={onNotice}
        />
      ) : (
        <MusicLibrary
          readOnly={!currentStatus?.descriptor.capabilities.includes('playlistWrite')}
          key={v === 'library' ? `${currentSource}:${sources.revision}` : undefined}
          onError={onError}
          onNotice={onNotice}
        />
      )}
    </Suspense>
  )
})
