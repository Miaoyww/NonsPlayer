import { lazy, Suspense } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import AggregatePage, { AggregateSection } from '@/features/aggregate/aggregate-page'
import { supportsMusicPage } from '@/features/music/source-capabilities'
import { MusicPageSkeleton, LibraryPageSkeleton } from '@/components/music/loading'
import { ActionButton } from '@/components/music/action-button'
import { MusicPage } from '@/components/music/music-page'
import { QueuePage } from '@/features/queue/queue-page'
import { DownloadsPage } from '@/features/downloads/downloads-page'
import { ToolsPage } from '@/features/tools/tools-page'
import { PluginPageHost } from '@/plugins/host'
import { useMusicSources } from '@/features/music/use-music-sources'
import { sourceLabel } from '@/features/music/source-label'
import { isAndroid } from '@/lib/platform'
import {
  useNavigationActions,
  type MusicCollection,
  type MusicView
} from '@/features/workspace/music-navigation'

export const loadMediaLibraryPage = () => import('@/features/media-library/media-library-page')
export const loadDiscovery = () => import('@/features/discovery/discovery')
export const loadSearchPage = () => import('@/features/search/search-page')
export const loadMobileMusicLibrary = () =>
  import('@/features/library/music-library/mobile-music-library')
export const loadMusicLibrary = () => import('@/features/library/music-library/music-library')
export const loadLocalPlaylistPage = () => import('@/features/local/local-playlist-page')
export const loadEntityPage = () => import('@/features/music/entity-page')
export const loadStreamingPlaylistPage = () => import('@/features/music/streaming-playlist-page')

const MediaLibraryPage = lazy(loadMediaLibraryPage)
const LocalPlaylistPage = lazy(loadLocalPlaylistPage)
const SearchPage = lazy(loadSearchPage)
const RecognitionPage = lazy(() => import('@/features/recognition/recognition-page'))
const SettingsPage = lazy(() => import('@/features/settings/shell/settings-page'))
const ArtistPage = lazy(() => import('@/features/library/artist/artist-page'))
const ArtistChoicePage = lazy(() => import('@/features/library/artist/artist-choice-page'))
const AlbumPage = lazy(() => import('@/features/library/album/album-page'))
const Discovery = lazy(loadDiscovery)
const AccountLoginPage = lazy(() => import('@/features/account/account-login-page'))
const MusicLibrary = lazy(loadMusicLibrary)
const MobileMusicLibrary = lazy(loadMobileMusicLibrary)
const EntityPage = lazy(loadEntityPage)
const StreamingPlaylistPage = lazy(loadStreamingPlaylistPage)

export interface WorkspaceRouteViewProps {
  view: MusicView
  query: string
  collection?: MusicCollection
  refresh: number
  importing: boolean
  queueVisit?: number
  onImport: () => void
  onError: (cause: unknown) => void
  onNotice: (message: string) => void
}

export function WorkspaceRouteView({
  view,
  query,
  collection,
  refresh,
  importing,
  queueVisit = 0,
  onImport,
  onError,
  onNotice
}: WorkspaceRouteViewProps) {
  const { navigate } = useNavigationActions()
  const sources = useMusicSources()
  const currentSource = sources.preferences?.current
  const currentStatus = sources.statuses.find((item) => item.descriptor.source === currentSource)

  if (view === 'local' || view === 'local-artist' || view === 'local-album') {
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

  if (view === 'local-playlist' && collection?.localId) {
    return (
      <Suspense fallback={<MusicPageSkeleton view="collection" collection={collection} />}>
        <LocalPlaylistPage
          key={collection.localId}
          collection={collection}
          refresh={refresh}
          onError={onError}
          onNotice={onNotice}
        />
      </Suspense>
    )
  }

  if (view === 'aggregate-playlist' && collection?.localId) {
    return (
      <AggregatePage
        key={collection.localId}
        id={collection.localId}
        onError={onError}
        onNotice={onNotice}
      />
    )
  }

  if (view === 'streaming-playlist' && collection?.reference) {
    return (
      <Suspense fallback={<MusicPageSkeleton view="collection" collection={collection} />}>
        <StreamingPlaylistPage
          key={JSON.stringify(collection.reference)}
          collection={collection}
          onError={onError}
          onNotice={onNotice}
        />
      </Suspense>
    )
  }

  if (view === 'artist-choice' && collection) {
    return (
      <Suspense fallback={<MusicPageSkeleton view="collection" collection={collection} />}>
        <ArtistChoicePage collection={collection} />
      </Suspense>
    )
  }

  if (collection?.reference && ['artist', 'album', 'collection'].includes(view)) {
    return (
      <Suspense fallback={<MusicPageSkeleton view="collection" collection={collection} />}>
        <EntityPage
          key={JSON.stringify(collection.reference)}
          collection={collection}
          onError={onError}
          onNotice={onNotice}
        />
      </Suspense>
    )
  }

  if ((view === 'artist' || view === 'album') && collection) {
    return (
      <Suspense fallback={<MusicPageSkeleton view="collection" collection={collection} />}>
        {view === 'artist' ? (
          <ArtistPage
            key={collection.id}
            collection={collection}
            onError={onError}
            onNotice={onNotice}
          />
        ) : (
          <AlbumPage
            key={collection.id}
            collection={collection}
            onError={onError}
            onNotice={onNotice}
          />
        )}
      </Suspense>
    )
  }

  if (view === 'accounts') {
    return (
      <Suspense fallback={<MusicPageSkeleton view="accounts" />}>
        <AccountLoginPage />
      </Suspense>
    )
  }

  if (view === 'tools' && !isAndroid()) {
    return <ToolsPage />
  }

  if (view === 'plugin' && !isAndroid()) {
    return (
      <MusicPage>
        <PluginPageHost path={query} />
      </MusicPage>
    )
  }

  if (view === 'queue') {
    return <QueuePage key={queueVisit} onError={onError} />
  }

  if (view === 'downloads' && !isAndroid()) {
    return <DownloadsPage />
  }

  if (view === 'settings') {
    return (
      <Suspense
        fallback={
          <MusicPage>
            <p role="status">正在加载设置…</p>
          </MusicPage>
        }
      >
        <SettingsPage />
      </Suspense>
    )
  }

  if (view === 'search') {
    return (
      <Suspense fallback={<MusicPageSkeleton view="search" title={query} />}>
        <SearchPage
          key={isAndroid() ? 'mobile-search' : query}
          onError={onError}
          onNotice={onNotice}
        />
      </Suspense>
    )
  }

  if (view === 'recognize') {
    return (
      <Suspense
        fallback={
          <MusicPage>
            <p role="status">正在加载…</p>
          </MusicPage>
        }
      >
        <RecognitionPage onError={onError} />
      </Suspense>
    )
  }

  if (view === 'discover' || view === 'library') {
    if (isTauri() && (!currentSource || !currentStatus?.enabled)) {
      return sources.loading && !sources.error ? (
        view === 'library' ? (
          <LibraryPageSkeleton />
        ) : (
          <MusicPageSkeleton view="discover" />
        )
      ) : (
        <MusicPage>
          {view === 'library' && <AggregateSection onError={onError} />}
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

    if (!supportsMusicPage(currentStatus?.descriptor, view)) {
      const movedToMediaLibrary =
        view === 'library' && currentStatus?.descriptor.capabilities.includes('mediaLibrary')
      return (
        <MusicPage>
          <p role="status" className="py-6 text-sm text-muted-foreground">
            {movedToMediaLibrary
              ? `${sourceLabel(
                  currentSource ?? '',
                  sources.statuses.map((value) => value.descriptor)
                )} 已移至媒体库，请在那里浏览。`
              : `此适配器未提供${view === 'library' ? '音乐库' : '发现'}页面，请选择其他账号。`}
          </p>
          {movedToMediaLibrary && (
            <ActionButton variant="outline" className="mr-2" onClick={() => navigate('local')}>
              打开媒体库
            </ActionButton>
          )}
          <ActionButton variant="outline" onClick={() => navigate('accounts')}>
            选择音乐来源
          </ActionButton>
        </MusicPage>
      )
    }
  }

  if (view === 'discover') {
    return (
      <Suspense
        fallback={<MusicPageSkeleton view="discover" tracks={query === 'daily'} title="每日推荐" />}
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

  if (view === 'library' || view === 'collection') {
    const readOnly = !currentStatus?.descriptor.capabilities.includes('playlistWrite')
    const libraryKey = view === 'library' ? `${currentSource}:${sources.revision}` : undefined
    return (
      <Suspense
        fallback={
          view === 'library' ? (
            <LibraryPageSkeleton />
          ) : (
            <MusicPageSkeleton view="collection" collection={collection} />
          )
        }
      >
        {isAndroid() ? (
          <MobileMusicLibrary
            readOnly={readOnly}
            key={libraryKey}
            onError={onError}
            onNotice={onNotice}
          />
        ) : (
          <MusicLibrary
            readOnly={readOnly}
            key={libraryKey}
            onError={onError}
            onNotice={onNotice}
          />
        )}
      </Suspense>
    )
  }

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
