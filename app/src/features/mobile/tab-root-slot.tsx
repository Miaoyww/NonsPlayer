import { reportCaughtError } from '@/lib/diagnostics'
import { memo, Suspense, lazy, useEffect } from 'react'
import { isAndroid } from '@/lib/platform'
import { supportsMusicPage } from '@/features/music/source-capabilities'
import { sourceLabel } from '@/features/music/source-label'
import { MusicPage } from '@/components/music/music-page'
import { MusicPageSkeleton, LibraryPageSkeleton } from '@/components/music/loading'
import { ActionButton } from '@/components/music/action-button'
import { useMusicNavigation, type MusicView } from '@/features/workspace/music-navigation'
import { useMusicSources } from '@/features/music/use-music-sources'
import { AggregateSection } from '@/features/aggregate/aggregate-page'
import { isTauri } from '@tauri-apps/api/core'

const loadLocalPage = () => import('@/features/local/local-page')
const loadDiscovery = () => import('@/features/discovery/discovery')
const loadSearchPage = () => import('@/features/search/search-page')
const loadMobileMusicLibrary = () => import('@/features/library/music-library/mobile-music-library')
const loadMusicLibrary = () => import('@/features/library/music-library/music-library')

const LocalPage = lazy(loadLocalPage)
const Discovery = lazy(loadDiscovery)
const SearchPage = lazy(loadSearchPage)
const MobileMusicLibrary = lazy(loadMobileMusicLibrary)
const MusicLibrary = lazy(loadMusicLibrary)

let preloaded = false
function preloadMobileTabRoots() {
  if (preloaded) return
  preloaded = true
  void loadMobileMusicLibrary().catch((error) => reportCaughtError('tab_root.preload.library', error))
  void loadDiscovery().catch((error) => reportCaughtError('tab_root.preload.discovery', error))
  void loadSearchPage().catch((error) => reportCaughtError('tab_root.preload.search', error))
  void loadLocalPage().catch((error) => reportCaughtError('tab_root.preload.local', error))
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
    if (isAndroid()) preloadMobileTabRoots()
  }, [])
  const { page, navigate } = useMusicNavigation()
  const sources = useMusicSources()
  const currentSource = sources.preferences?.current
  const currentStatus = sources.statuses.find((item) => item.descriptor.source === currentSource)

  if (v === 'local') {
    return (
      <Suspense fallback={<MusicPageSkeleton view="local" />}>
        <LocalPage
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
      {isAndroid() ? (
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
