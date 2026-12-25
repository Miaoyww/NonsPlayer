import AggregatePage, { AggregateSection } from '@/features/aggregate/aggregate-page'
import { reportCaughtError } from '@/lib/diagnostics'
import { supportsMusicPage } from '@/features/music/source-capabilities'
import { ListFindProvider } from '@/components/music/list-find'
import { MusicPageSkeleton, LibraryPageSkeleton } from '@/components/music/loading'
import { usePlaybackShortcuts } from '@/features/playback/shortcuts/use-playback-shortcuts'
import { CollectionActionsProvider } from '@/features/library/collection/collection-actions'
import { AnimatePresence, motion, useIsPresent } from 'motion/react'
import { lazy, Suspense, useCallback, useEffect, useRef, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { open } from '@tauri-apps/plugin-dialog'
import { ErrorNotice } from '@/components/error-notice'
import { invalidateNativeCache } from '@/lib/runtime-cache'
import { FullscreenPlayer } from '@/features/lyrics/fullscreen-player'
import { restoreDesktopLyrics } from '@/features/desktop-lyrics/state'
import { connectPlayer, errorText, nativeCall, usePlayer } from '@/lib/player'
import { ActionButton } from '@/components/music/action-button'
import { MusicPage } from '@/components/music/music-page'
import { PlaybackBar } from '@/features/playback/bar/playback-bar'
import { PersistentPlaybackBar } from '@/features/playback/bar/persistent-playback-bar'
import { usePlaybackBarMode } from '@/features/playback/bar/use-playback-bar-mode'
import type { PlaybackNoticeMessage } from '@/features/playback/bar/playback-notice'
import { useMusicNavigation } from '@/features/workspace/music-navigation'
import { SongActionsProvider } from '@/components/music/song-actions'
import { QueuePage } from '@/features/queue/queue-page'
import { ToolsPage } from '@/features/tools/tools-page'
import { PluginPageHost } from '@/plugins/host'
import { useInterfaceDensity } from '@/features/settings/appearance/use-interface-density'
import { useMusicSources } from '@/features/music/use-music-sources'
import { sourceLabel } from '@/features/music/source-label'
import { useAndroidBack } from './use-android-back'
import { isAndroid } from '@/lib/platform'
import { usePrimaryMusicPage } from './use-primary-music-page'
import { MobilePageHeader } from './mobile-page-header'
import { settingsSections } from '@/features/settings/shell/settings-sections'
import { PlaybackRecovery } from '@/features/playback/recovery/playback-recovery'
import { TrackSearchContext } from '@/components/music/track-search-context'
import { MobileNavigation } from './mobile-navigation'
import { PageErrorBoundary } from './page-error-boundary'
import {
  OVERLAY_PRIORITY,
  SURFACE_Z,
  pagePushTransition,
  useMotionPolicy,
  useOverlayLayer
} from '@/motion'
import { TabPager } from '@/features/mobile/tab-pager'
import { TabRootSlot } from '@/features/mobile/tab-root-slot'
import {
  requestSettingsSheet,
  hasPendingSettingsSheetRequest
} from '@/features/settings/shell/settings-sheet-state'
import { mobileTabOrder, swipeTargets, useMobileTabs } from '@/features/mobile/mobile-tabs'
import { useMobileBatchActive } from '@/features/mobile/mobile-batch-state'

const PerformanceProbe = lazy(() => import('@/features/performance/performance-probe'))
const MediaLibraryPage = lazy(() => import('@/features/media-library/media-library-page'))
const LocalPlaylistPage = lazy(() => import('@/features/local/local-playlist-page'))
const SearchPage = lazy(() => import('@/features/search/search-page'))
const RecognitionPage = lazy(() => import('@/features/recognition/recognition-page'))
const SettingsPage = lazy(() => import('@/features/settings/shell/settings-page'))
const ArtistPage = lazy(() => import('@/features/library/artist/artist-page'))
const ArtistChoicePage = lazy(() => import('@/features/library/artist/artist-choice-page'))
const AlbumPage = lazy(() => import('@/features/library/album/album-page'))
const Discovery = lazy(() => import('@/features/discovery/discovery'))
const AccountLoginPage = lazy(() => import('@/features/account/account-login-page'))
const MusicLibrary = lazy(() => import('@/features/library/music-library/music-library'))
const MobileMusicLibrary = lazy(
  () => import('@/features/library/music-library/mobile-music-library')
)
const EntityPage = lazy(() => import('@/features/music/entity-page'))
const StreamingPlaylistPage = lazy(() => import('@/features/music/streaming-playlist-page'))
interface ImportReport {
  imported: number
  skipped: number
  errors: string[]
}

function WorkspacePageLayer({
  direction,
  className,
  variants,
  initial,
  animate,
  exit,
  transition,
  willChange,
  children
}: {
  direction: string
  className: string
  variants?: {
    enter: (dir: string) => { x: number | string }
    center: { x: number }
    exit: (dir: string) => { x: number | string }
  }
  initial?: string | false
  animate?: string
  exit?: string
  transition: ReturnType<typeof pagePushTransition>
  willChange?: string
  children: React.ReactNode
}) {
  const isPresent = useIsPresent()
  const pageZ = isAndroid()
    ? isPresent
      ? direction === 'pop'
        ? SURFACE_Z.pageBase
        : SURFACE_Z.pageExit
      : direction === 'pop'
        ? SURFACE_Z.pageExit
        : SURFACE_Z.pageBase
    : undefined
  return (
    <motion.div
      custom={direction}
      className={className}
      variants={variants}
      initial={initial}
      animate={animate}
      exit={exit}
      transition={transition}
      style={{
        zIndex: pageZ,
        willChange
      }}
    >
      {children}
    </motion.div>
  )
}

export function MusicWorkspace({
  nowPlaying,
  playerVisible,
  onNowPlayingChange,
  onPlayerExitComplete
}: {
  nowPlaying: boolean
  playerVisible: boolean
  onNowPlayingChange: (value: boolean) => void
  onPlayerExitComplete: () => void
}) {
  const state = usePlayer('error', 'mediaError', 'status')
  const [barMode] = usePlaybackBarMode()
  const [density] = useInterfaceDensity()
  const { page, direction, navigate, back } = useMusicNavigation()
  const primaryPage = usePrimaryMusicPage()
  const { mode: motionMode } = useMotionPolicy()
  const settingsSection = settingsSections.find((item) => item.id === page.query.split('/')[0])
  const view = page.view
  const viewRef = useRef(view)
  viewRef.current = view
  // Horizontal tab paging is handled by the native scroll-snap pager below; the
  // old JS gesture recognizer was removed because it fought the compositor.
  const canSearchList = [
    'collection',
    'streaming-playlist',
    'album',
    'artist',
    'aggregate-playlist',
    'local-playlist',
    'local-album',
    'local-artist'
  ].includes(view)
  const [listQuery, setListQuery] = useState('')
  const [listSearchOpen, setListSearchOpen] = useState(false)
  const closeListSearch = () => {
    setListSearchOpen(false)
    setListQuery('')
  }
  useEffect(() => {
    closeListSearch()
  }, [page])
  useOverlayLayer({
    id: 'workspace-list-search',
    active: isAndroid() && listSearchOpen,
    priority: OVERLAY_PRIORITY.dialog,
    onDismiss: closeListSearch
  })
  const sources = useMusicSources()
  const currentSource = sources.preferences?.current
  const currentStatus = sources.statuses.find((item) => item.descriptor.source === currentSource)
  const previousPage = useRef(page)
  useEffect(() => {
    if (previousPage.current !== page) {
      previousPage.current = page
      onNowPlayingChange(false)
    }
  }, [page, onNowPlayingChange])
  const [queueVisit, setQueueVisit] = useState(0)
  const openQueue = () => {
    setQueueVisit((value) => value + 1)
    navigate('queue')
    onNowPlayingChange(false)
  }
  const [importing, setImporting] = useState(false)
  const [notice, setNotice] = useState<PlaybackNoticeMessage>()
  const noticeSerial = useRef(0)
  const showNotice = useCallback(
    (message: string) => setNotice({ id: ++noticeSerial.current, message }),
    []
  )
  useEffect(() => {
    if (!notice) return
    const timer = window.setTimeout(() => setNotice(undefined), 3000)
    return () => window.clearTimeout(timer)
  }, [notice])
  const downloadOpenedFromOutside = useRef(false)
  const handleBack = useCallback(() => {
    const isExternalDownload =
      page.view === 'settings' &&
      page.query === 'download-manager' &&
      downloadOpenedFromOutside.current
    const isSettings = page.view === 'settings' && !isExternalDownload
    const result = back()
    if (isSettings && result !== false) {
      requestSettingsSheet()
    }
    return result
  }, [back, page.query, page.view])
  const previousPageView = useRef(page.view)
  const previousPageQuery = useRef(page.query)
  useEffect(() => {
    const wasExternalDownload =
      previousPageView.current === 'settings' &&
      previousPageQuery.current === 'download-manager' &&
      downloadOpenedFromOutside.current
    const wasSettings = previousPageView.current === 'settings' && !wasExternalDownload
    if (wasExternalDownload && !(page.view === 'settings' && page.query === 'download-manager')) {
      downloadOpenedFromOutside.current = false
    }
    if (wasSettings && page.view !== 'settings') {
      if (!hasPendingSettingsSheetRequest()) {
        requestSettingsSheet()
      }
    }
    previousPageView.current = page.view
    previousPageQuery.current = page.query
  }, [page.query, page.view])
  useAndroidBack({
    nowPlaying,
    closePlayer: () => onNowPlayingChange(false),
    back: handleBack,
    onNotice: showNotice
  })
  useEffect(() => {
    if (!isTauri()) return
    let disposed = false
    let stop: (() => void) | undefined
    void listen<string>('playback-notice', ({ payload }) => {
      if (!disposed) showNotice(payload)
    })
      .then((fn) => {
        if (disposed) fn()
        else stop = fn
      })
      .catch((cause) => {
        reportCaughtError('workspace.playbackNotice.listen', cause)
        onError(cause)
      })
    return () => {
      disposed = true
      stop?.()
    }
  }, [showNotice])
  useEffect(() => {
    const receive = (event: Event) => {
      const message = (event as CustomEvent<string>).detail
      if (typeof message === 'string' && message) showNotice(message)
    }
    window.addEventListener('playback-notice', receive)
    return () => window.removeEventListener('playback-notice', receive)
  }, [showNotice])
  useEffect(() => {
    const openDownloads = () => {
      downloadOpenedFromOutside.current = true
      navigate('settings', 'download-manager')
    }
    window.addEventListener('nons-open-download-manager', openDownloads)
    return () => window.removeEventListener('nons-open-download-manager', openDownloads)
  }, [navigate])
  const [refresh, setRefresh] = useState(0)
  const [operationError, setOperationError] = useState<{ id: number; message: string }>()
  const onError = useCallback((cause: unknown) => {
    setOperationError((previous) => ({ id: (previous?.id ?? 0) + 1, message: errorText(cause) }))
  }, [])
  usePlaybackShortcuts(onError)
  const wasPlayerVisible = useRef(playerVisible)

  useEffect(() => {
    if (wasPlayerVisible.current && !playerVisible)
      document.querySelector<HTMLButtonElement>('[aria-label="打开正在播放"]')?.focus()
    wasPlayerVisible.current = playerVisible
  }, [playerVisible])

  useEffect(() => {
    if (!nowPlaying) return
    const exit = (event: KeyboardEvent) => {
      if (event.key === 'Escape' && !event.defaultPrevented) onNowPlayingChange(false)
    }
    window.addEventListener('keydown', exit)
    return () => {
      window.removeEventListener('keydown', exit)
    }
  }, [nowPlaying, onNowPlayingChange])

  useEffect(() => {
    let disposed = false
    let stop: (() => void) | undefined
    void connectPlayer()
      .then((cleanup) => {
        if (disposed) cleanup()
        else stop = cleanup
      })
      .catch(onError)
    return () => {
      disposed = true
      stop?.()
    }
  }, [onError])

  useEffect(() => {
    void restoreDesktopLyrics().catch((cause) =>
      reportCaughtError('app/src/features/workspace/music-workspace.tsx', cause)
    )
  }, [])

  useEffect(() => {
    if (!isTauri()) return
    let disposed = false
    let stop: (() => void) | undefined
    void listen<{ scanning?: boolean; error?: string }>('local-library-updated', ({ payload }) => {
      if (disposed) return
      if (payload?.error) onError(payload.error)
      if (!payload?.scanning) {
        invalidateNativeCache(
          [
            'local_music',
            'local_entities',
            'local_entity_detail',
            'local_entity_tracks',
            'local_track_information',
            'track_lyrics'
          ],
          'event',
          'local-library-updated'
        )
        setRefresh((value) => value + 1)
      }
    })
      .then((fn) => {
        if (disposed) fn()
        else stop = fn
      })
      .catch((cause) => {
        reportCaughtError('workspace.localLibraryUpdated.listen', cause)
        onError(cause)
      })
    return () => {
      disposed = true
      stop?.()
    }
  }, [onError])

  const importMusic = useCallback(
    async (directory: boolean) => {
      setNotice(undefined)
      try {
        const selected = await open({
          directory,
          multiple: !directory,
          title: directory ? '导入音乐目录' : '打开音乐文件',
          filters: directory
            ? undefined
            : [
                {
                  name: '音频',
                  extensions: [
                    'mp3',
                    'flac',
                    'wav',
                    'm4a',
                    'aac',
                    'ogg',
                    'opus',
                    'aiff',
                    'ape',
                    'wv',
                    'ncm',
                    'cue'
                  ]
                }
              ]
        })
        if (!selected) return
        setImporting(true)
        const report = await nativeCall<ImportReport>('import_music', {
          paths: Array.isArray(selected) ? selected : [selected]
        })
        showNotice(
          `已导入 ${report.imported} 首音乐${report.skipped ? `，跳过 ${report.skipped} 个无法读取的文件` : ''}。`
        )
        if (report.errors.length) onError(report.errors.join('；'))
        if (viewRef.current === 'local') setRefresh((value) => value + 1)
        else navigate('local')
      } catch (cause) {
        reportCaughtError('app/src/features/workspace/music-workspace.tsx', cause)

        onError(cause)
      } finally {
        setImporting(false)
      }
    },
    [navigate, onError, showNotice]
  )

  const { tabs: mobileTabs } = useMobileTabs()
  const mobileBatchActive = useMobileBatchActive()
  const pagerTabs = swipeTargets(mobileTabs).map((id) => ({
    id,
    view: mobileTabOrder.find((tab) => tab.id === id)!.view
  }))
  const activeTabId = mobileTabOrder.find((tab) => tab.view === view)?.id
  // -1 means "not a tab root" (detail page, settings, queue...). The pager is then
  // hidden but kept mounted so its scroll position and tab roots survive.
  const pagerIndex = pagerTabs.findIndex((tab) => tab.id === activeTabId)
  // The pager owns the surface while a tab root is on screen. A query is tab-local
  // state (the discover sub-tab, the local search keyword), so it does NOT hide the
  // pager; a collection means a detail page was opened, which does.
  const pagerVisible =
    isAndroid() &&
    pagerIndex >= 0 &&
    !page.collection &&
    !(page.view === 'discover' && page.query === 'daily')

  const renderTabRoot = useCallback(
    (_id: unknown, tabView: (typeof pagerTabs)[number]['view']) => (
      <TabRootSlot
        v={tabView}
        onError={onError}
        onNotice={showNotice}
        refresh={refresh}
        importing={importing}
        onImport={() => void importMusic(false)}
      />
    ),
    [onError, showNotice, refresh, importing, importMusic]
  )

  return (
    <CollectionActionsProvider onError={onError} onNotice={showNotice}>
      <ErrorNotice key={operationError?.id} error={operationError?.message} />
      {window.__NONS_PERFORMANCE__ && (
        <Suspense fallback={null}>
          <PerformanceProbe openLyrics={onNowPlayingChange} />
        </Suspense>
      )}
      <ErrorNotice error={['stopped', 'error'].includes(state.status) ? undefined : state.error} />
      <ErrorNotice error={state.mediaError} />
      <ErrorNotice error={sources.error} />
      <SongActionsProvider onError={onError} onNotice={showNotice}>
        <PlaybackRecovery
          fallback={barMode === 'off' && !playerVisible}
          onAccount={() => onNowPlayingChange(false)}
        />
        <ListFindProvider
          playerVisible={playerVisible}
          onGlobalSearch={() => {
            onNowPlayingChange(false)
            requestAnimationFrame(() =>
              document.querySelector<HTMLInputElement>('[data-global-music-search]')?.focus()
            )
          }}
        >
          <div
            className="music-workspace relative flex min-h-0 flex-1 flex-col"
            data-playback-bar={barMode}
            data-density={density}
            data-mobile-nav={isAndroid() && primaryPage ? 'visible' : 'hidden'}
          >
            <FullscreenPlayer
              open={nowPlaying}
              onQueue={openQueue}
              notice={notice}
              onClose={() => onNowPlayingChange(false)}
              onExitComplete={onPlayerExitComplete}
            />
            <TrackSearchContext.Provider
              value={isAndroid() && canSearchList ? listQuery : undefined}
            >
              <div
                className="flex min-h-0 flex-1"
                aria-hidden={nowPlaying}
                inert={nowPlaying}
                style={nowPlaying ? { visibility: 'hidden', pointerEvents: 'none' } : undefined}
              >
                <main
                  id="music-content"
                  className="relative flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden"
                  aria-label="音乐工作区"
                  style={
                    isAndroid() ? { isolation: 'isolate', zIndex: SURFACE_Z.pager } : undefined
                  }
                >
                  {isAndroid() && (
                    <motion.div
                      className="relative flex min-h-0 flex-1 flex-col"
                      initial={false}
                      animate={{
                        x:
                          pagerVisible || view === 'settings' || motionMode === 'off'
                            ? 0
                            : motionMode === 'low'
                              ? '-12%'
                              : '-26%'
                      }}
                      transition={pagePushTransition(motionMode, direction === 'pop')}
                      style={{
                        willChange: motionMode === 'off' ? undefined : 'transform',
                        contain: 'layout paint'
                      }}
                    >
                      <TabPager
                        tabs={pagerTabs}
                        activeIndex={Math.max(0, pagerIndex)}
                        visible={pagerVisible}
                        renderTab={renderTabRoot}
                      />
                      <motion.div
                        aria-hidden="true"
                        className="pointer-events-none absolute inset-0 bg-black"
                        style={{ zIndex: SURFACE_Z.pagerScrim }}
                        initial={false}
                        animate={{
                          opacity:
                            pagerVisible || motionMode === 'off'
                              ? 0
                              : view === 'settings'
                                ? 0.38
                                : 0.16
                        }}
                        transition={pagePushTransition(motionMode, direction === 'pop')}
                      />
                    </motion.div>
                  )}
                  {/* Secondary detail pages render inside AnimatePresence with functional
                      variants + custom={direction} so exit ALWAYS reads live pop/push direction. */}
                  <AnimatePresence initial={false} custom={direction}>
                    {!pagerVisible && (
                      <WorkspacePageLayer
                        key={
                          isAndroid()
                            ? `${view}:${page.view === 'discover' && page.query === 'daily' ? 'daily' : ''}:${page.collection?.localId ?? page.collection?.id ?? ''}`
                            : 'workspace-view'
                        }
                        direction={direction}
                        className={
                          isAndroid()
                            ? 'absolute inset-0 flex min-h-0 min-w-0 flex-col bg-background'
                            : 'flex min-h-0 min-w-0 flex-1 flex-col'
                        }
                        variants={
                          isAndroid()
                            ? {
                                enter: (dir: string) => ({
                                  x: motionMode === 'off' ? 0 : dir === 'pop' ? '-26%' : '100%'
                                }),
                                center: { x: 0 },
                                exit: (dir: string) => ({
                                  x: motionMode === 'off' ? 0 : dir === 'pop' ? '100%' : '-26%'
                                })
                              }
                            : undefined
                        }
                        initial={isAndroid() && motionMode !== 'off' ? 'enter' : false}
                        animate={isAndroid() ? 'center' : undefined}
                        exit={isAndroid() && motionMode !== 'off' ? 'exit' : undefined}
                        transition={
                          isAndroid()
                            ? pagePushTransition(motionMode, direction === 'pop')
                            : { duration: 0 }
                        }
                        willChange={isAndroid() && motionMode !== 'off' ? 'transform' : undefined}
                      >
                        {isAndroid() && motionMode !== 'off' && (
                          <div
                            aria-hidden="true"
                            className="pointer-events-none absolute inset-y-0 -left-4 w-4 bg-gradient-to-l from-black/20 to-transparent"
                          />
                        )}
                        <PageErrorBoundary
                          resetKey={`${view}:${page.query}:${page.collection?.localId ?? page.collection?.id ?? ''}`}
                          onBack={handleBack}
                        >
                          {isAndroid() && !primaryPage && (
                            <MobilePageHeader
                              title={
                                page.view === 'settings'
                                  ? (settingsSection?.label ?? '设置')
                                  : page.view === 'recognize'
                                    ? '听歌识曲'
                                    : page.view === 'search'
                                      ? '搜索'
                                      : (page.collection?.name ??
                                        (
                                          {
                                            accounts: '音乐账号',
                                            queue: '播放队列',
                                            discover: page.query === 'daily' ? '每日推荐' : '发现',
                                            local: '媒体库',
                                            'local-artist': '艺人',
                                            'local-album': '专辑',
                                            'local-playlist': '歌单',
                                            'aggregate-playlist': '聚合歌单',
                                            'streaming-playlist': '歌单'
                                          } as Record<string, string>
                                        )[page.view] ??
                                        '音乐')
                              }
                              description={
                                page.view === 'settings'
                                  ? (settingsSection?.description ?? '个性化与全局设置')
                                  : undefined
                              }
                              onBack={handleBack}
                              search={
                                canSearchList
                                  ? {
                                      open: listSearchOpen,
                                      query: listQuery,
                                      onOpen: () => setListSearchOpen(true),
                                      onClose: closeListSearch,
                                      onChange: setListQuery
                                    }
                                  : undefined
                              }
                            />
                          )}
                          {!isTauri() && (
                            <p
                              role="status"
                              className="border-b border-border bg-muted/50 px-8 py-3 text-sm text-muted-foreground"
                            >
                              这是界面预览。播放、搜索和导入功能需要在桌面应用中使用。
                            </p>
                          )}
                          {view === 'local' || view === 'local-artist' || view === 'local-album' ? (
                            <Suspense fallback={<MusicPageSkeleton view="local" />}>
                              <MediaLibraryPage
                                refresh={refresh}
                                importing={importing}
                                onImport={() => void importMusic(false)}
                                onError={onError}
                                onNotice={showNotice}
                              />
                            </Suspense>
                          ) : view === 'local-playlist' && page.collection?.localId ? (
                            <Suspense
                              fallback={
                                <MusicPageSkeleton view="collection" collection={page.collection} />
                              }
                            >
                              <LocalPlaylistPage
                                key={page.collection.localId}
                                collection={page.collection}
                                refresh={refresh}
                                onError={onError}
                                onNotice={showNotice}
                              />
                            </Suspense>
                          ) : view === 'aggregate-playlist' && page.collection?.localId ? (
                            <AggregatePage
                              key={page.collection.localId}
                              id={page.collection.localId}
                              onError={onError}
                              onNotice={showNotice}
                            />
                          ) : view === 'streaming-playlist' && page.collection?.reference ? (
                            <Suspense
                              fallback={
                                <MusicPageSkeleton view="collection" collection={page.collection} />
                              }
                            >
                              <StreamingPlaylistPage
                                key={JSON.stringify(page.collection.reference)}
                                collection={page.collection}
                                onError={onError}
                                onNotice={showNotice}
                              />
                            </Suspense>
                          ) : view === 'artist-choice' && page.collection ? (
                            <Suspense
                              fallback={
                                <MusicPageSkeleton view="collection" collection={page.collection} />
                              }
                            >
                              <ArtistChoicePage collection={page.collection} />
                            </Suspense>
                          ) : page.collection?.reference &&
                            ['artist', 'album', 'collection'].includes(view) ? (
                            <Suspense
                              fallback={
                                <MusicPageSkeleton view="collection" collection={page.collection} />
                              }
                            >
                              <EntityPage
                                key={JSON.stringify(page.collection.reference)}
                                collection={page.collection}
                                onError={onError}
                                onNotice={showNotice}
                              />
                            </Suspense>
                          ) : (view === 'artist' || view === 'album') && page.collection ? (
                            <Suspense
                              fallback={
                                <MusicPageSkeleton view="collection" collection={page.collection} />
                              }
                            >
                              {view === 'artist' ? (
                                <ArtistPage
                                  key={page.collection.id}
                                  collection={page.collection}
                                  onError={onError}
                                  onNotice={showNotice}
                                />
                              ) : (
                                <AlbumPage
                                  key={page.collection.id}
                                  collection={page.collection}
                                  onError={onError}
                                  onNotice={showNotice}
                                />
                              )}
                            </Suspense>
                          ) : view === 'accounts' ? (
                            <Suspense fallback={<MusicPageSkeleton view="accounts" />}>
                              <AccountLoginPage />
                            </Suspense>
                          ) : view === 'tools' && !isAndroid() ? (
                            <ToolsPage />
                          ) : view === 'plugin' && !isAndroid() ? (
                            <MusicPage>
                              <PluginPageHost path={page.query} />
                            </MusicPage>
                          ) : view === 'queue' ? (
                            <QueuePage key={queueVisit} onError={onError} />
                          ) : view === 'settings' ? (
                            <Suspense
                              fallback={
                                <MusicPage>
                                  <p role="status">正在加载设置…</p>
                                </MusicPage>
                              }
                            >
                              <SettingsPage />
                            </Suspense>
                          ) : view === 'search' ? (
                            <Suspense
                              fallback={<MusicPageSkeleton view="search" title={page.query} />}
                            >
                              <SearchPage
                                key={isAndroid() ? 'mobile-search' : page.query}
                                onError={onError}
                                onNotice={showNotice}
                              />
                            </Suspense>
                          ) : view === 'recognize' ? (
                            <Suspense
                              fallback={
                                <MusicPage>
                                  <p role="status">正在加载…</p>
                                </MusicPage>
                              }
                            >
                              <RecognitionPage onError={onError} />
                            </Suspense>
                          ) : (view === 'discover' || view === 'library') &&
                            isTauri() &&
                            (!currentSource || !currentStatus?.enabled) ? (
                            sources.loading && !sources.error ? (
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
                                <ActionButton
                                  variant="outline"
                                  onClick={() => navigate('accounts')}
                                >
                                  选择音乐来源
                                </ActionButton>
                              </MusicPage>
                            )
                          ) : (view === 'discover' || view === 'library') &&
                            !supportsMusicPage(currentStatus?.descriptor, view) ? (
                            <MusicPage>
                              <p role="status" className="py-6 text-sm text-muted-foreground">
                                {view === 'library' &&
                                currentStatus?.descriptor.capabilities.includes('mediaLibrary')
                                  ? `${sourceLabel(
                                      currentSource ?? '',
                                      sources.statuses.map((value) => value.descriptor)
                                    )} 已移至媒体库，请在那里浏览。`
                                  : `此适配器未提供${view === 'library' ? '音乐库' : '发现'}页面，请选择其他账号。`}
                              </p>
                              {view === 'library' &&
                                currentStatus?.descriptor.capabilities.includes('mediaLibrary') && (
                                  <ActionButton
                                    variant="outline"
                                    className="mr-2"
                                    onClick={() => navigate('local')}
                                  >
                                    打开媒体库
                                  </ActionButton>
                                )}
                              <ActionButton variant="outline" onClick={() => navigate('accounts')}>
                                选择音乐来源
                              </ActionButton>
                            </MusicPage>
                          ) : view === 'discover' ? (
                            <Suspense
                              fallback={
                                <MusicPageSkeleton
                                  view="discover"
                                  tracks={page.query === 'daily'}
                                  title="每日推荐"
                                />
                              }
                            >
                              <Discovery
                                source={currentSource}
                                key={`${currentSource}:${sources.revision}`}
                                onError={onError}
                                onNotice={showNotice}
                              />
                            </Suspense>
                          ) : view === 'library' || view === 'collection' ? (
                            <Suspense
                              fallback={
                                view === 'library' ? (
                                  <LibraryPageSkeleton />
                                ) : (
                                  <MusicPageSkeleton
                                    view="collection"
                                    collection={page.collection}
                                  />
                                )
                              }
                            >
                              {isAndroid() ? (
                                <MobileMusicLibrary
                                  readOnly={
                                    !currentStatus?.descriptor.capabilities.includes(
                                      'playlistWrite'
                                    )
                                  }
                                  key={
                                    view === 'library'
                                      ? `${currentSource}:${sources.revision}`
                                      : undefined
                                  }
                                  onError={onError}
                                  onNotice={showNotice}
                                />
                              ) : (
                                <MusicLibrary
                                  readOnly={
                                    !currentStatus?.descriptor.capabilities.includes(
                                      'playlistWrite'
                                    )
                                  }
                                  key={
                                    view === 'library'
                                      ? `${currentSource}:${sources.revision}`
                                      : undefined
                                  }
                                  onError={onError}
                                  onNotice={showNotice}
                                />
                              )}
                            </Suspense>
                          ) : (
                            <Suspense fallback={<MusicPageSkeleton view="local" />}>
                              <MediaLibraryPage
                                refresh={refresh}
                                importing={importing}
                                onImport={() => void importMusic(false)}
                                onError={onError}
                                onNotice={showNotice}
                              />
                            </Suspense>
                          )}
                        </PageErrorBoundary>
                      </WorkspacePageLayer>
                    )}
                  </AnimatePresence>
                </main>
              </div>
            </TrackSearchContext.Provider>
            {barMode === 'persistent' ? (
              isAndroid() ? (
                <PersistentPlaybackBar
                  notice={notice}
                  navVisible={primaryPage && !nowPlaying}
                  hidden={view === 'settings' || nowPlaying || mobileBatchActive}
                  onLyrics={() => onNowPlayingChange(true)}
                  onQueue={openQueue}
                  onError={onError}
                />
              ) : !playerVisible ? (
                <PersistentPlaybackBar
                  notice={notice}
                  onLyrics={() => onNowPlayingChange(true)}
                  onQueue={openQueue}
                  onError={onError}
                />
              ) : null
            ) : !playerVisible &&
              !(isAndroid() && view === 'settings') &&
              barMode === 'collapsible' ? (
              <PlaybackBar
                notice={notice}
                onLyrics={() => onNowPlayingChange(true)}
                onQueue={openQueue}
                onError={onError}
              />
            ) : null}
            {isAndroid() && <MobileNavigation visible={primaryPage} />}
          </div>
        </ListFindProvider>
      </SongActionsProvider>
    </CollectionActionsProvider>
  )
}
