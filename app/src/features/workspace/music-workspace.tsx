import { reportCaughtError } from '@/lib/diagnostics'
import { ListFindProvider } from '@/components/music/list-find'
import { usePlaybackShortcuts } from '@/features/playback/shortcuts/use-playback-shortcuts'
import { CollectionActionsProvider } from '@/features/library/collection/collection-actions'
import { AnimatePresence, motion, useIsPresent } from 'motion/react'
import { lazy, Suspense, useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { ErrorNotice } from '@/components/error-notice'
import { FullscreenPlayer } from '@/features/lyrics/fullscreen-player'
import { PlaybackLyricsProvider } from '@/features/lyrics/use-lyrics-playback'
import { restoreDesktopLyrics } from '@/features/desktop-lyrics/state'
import { connectPlayer, errorText, usePlayer } from '@/lib/player'
import { PlaybackBar } from '@/features/playback/bar/playback-bar'
import { PersistentPlaybackBar } from '@/features/playback/bar/persistent-playback-bar'
import { usePlaybackBarMode } from '@/features/playback/bar/use-playback-bar-mode'
import {
  ScopedMusicPage,
  useMusicNavigation,
  type Page
} from '@/features/workspace/music-navigation'
import { SongActionsProvider } from '@/components/music/song-actions'
import { useInterfaceDensity } from '@/features/settings/appearance/use-interface-density'
import { useMusicSourcesError } from '@/features/music/use-music-sources'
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
  MOTION_EASE,
  OVERLAY_PRIORITY,
  SURFACE_Z,
  desktopSheetTransition,
  pagePushTransition,
  pageSlideMetrics,
  useMotionPolicy,
  useOverlayLayer
} from '@/motion'
import { TabPager } from '@/features/mobile/tab-pager'
import { TabRootSlot, scheduleDesktopPreload } from '@/features/mobile/tab-root-slot'
import {
  requestSettingsSheet,
  hasPendingSettingsSheetRequest
} from '@/features/settings/shell/settings-sheet-state'
import { mobileTabOrder, swipeTargets, useMobileTabs } from '@/features/mobile/mobile-tabs'
import { useMobileBatchActive } from '@/features/mobile/mobile-batch-state'
import { usePlaybackNotices } from './use-playback-notices'
import { useLocalLibrarySync } from './use-local-library-sync'
import { useImportMusic } from './use-import-music'
import { WorkspaceRouteView } from './workspace-route-view'

const PerformanceProbe = lazy(() => import('@/features/performance/performance-probe'))

function MusicSourcesErrorNotice() {
  const error = useMusicSourcesError()
  return <ErrorNotice error={error} />
}

function PlaybackShortcuts({ onError }: { onError: (cause: unknown) => void }) {
  usePlaybackShortcuts(onError)
  return null
}

const DESKTOP_PRIMARY_TABS = ['library', 'discover', 'local'] as const
type DesktopPrimaryTab = (typeof DESKTOP_PRIMARY_TABS)[number]

function desktopPrimaryTab(page: Page): DesktopPrimaryTab | null {
  if (page.view === 'library') return 'library'
  if (page.view === 'discover' && page.query !== 'daily') return 'discover'
  if (page.view === 'local') return 'local'
  return null
}

function desktopRouteKey(page: Page, primaryTab: DesktopPrimaryTab | null): string {
  if (primaryTab) return `tab:${primaryTab}`
  if (page.view === 'settings') return 'route:settings'
  return `route:${page.view}:${page.query}:${page.collection?.localId ?? page.collection?.id ?? ''}`
}

function DesktopKeepAliveSlot({
  active,
  children
}: {
  active: boolean
  children: React.ReactNode
}) {
  const ref = useRef<HTMLDivElement | null>(null)
  const savedScrollTop = useRef(0)

  useLayoutEffect(() => {
    if (!active) return
    const scroller = ref.current?.querySelector<HTMLElement>('.music-library')
    if (scroller) scroller.scrollTop = savedScrollTop.current
  }, [active])

  return (
    <div
      ref={ref}
      data-keep-alive-tab=""
      className="flex min-h-0 min-w-0 flex-1 flex-col"
      aria-hidden={!active}
      inert={!active}
      style={active ? undefined : { display: 'none' }}
      onScrollCapture={(event) => {
        if (!active) return
        const target = event.target as HTMLElement | null
        if (target?.classList?.contains('music-library')) {
          savedScrollTop.current = target.scrollTop
        }
      }}
    >
      {children}
    </div>
  )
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
  playerCovered = false,
  onNowPlayingChange,
  onPlayerEnterComplete,
  onPlayerExitComplete
}: {
  nowPlaying: boolean
  playerVisible: boolean
  playerCovered?: boolean
  onNowPlayingChange: (value: boolean) => void
  onPlayerEnterComplete?: () => void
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
  const activePrimaryTab = !isAndroid() ? desktopPrimaryTab(page) : null
  const currentDesktopKey = !isAndroid() ? desktopRouteKey(page, activePrimaryTab) : ''
  const slideMetrics = pageSlideMetrics(motionMode)
  const [shownDesktopPage, setShownDesktopPage] = useState<Page>(page)
  const [desktopPhase, setDesktopPhase] = useState<'idle' | 'exit' | 'prep' | 'enter'>('idle')
  const latestDesktopPageRef = useRef(page)
  latestDesktopPageRef.current = page
  const shownDesktopTab = !isAndroid() ? desktopPrimaryTab(shownDesktopPage) : null
  const shownDesktopKey = !isAndroid() ? desktopRouteKey(shownDesktopPage, shownDesktopTab) : ''
  const visitedDesktopTabsRef = useRef<Set<DesktopPrimaryTab>>(
    new Set(shownDesktopTab ? [shownDesktopTab] : [])
  )
  if (shownDesktopTab) visitedDesktopTabsRef.current.add(shownDesktopTab)
  const desktopLocalQueryRef = useRef(page.view === 'local' ? page.query : '')
  if (page.view === 'local') desktopLocalQueryRef.current = page.query

  useEffect(() => {
    if (isAndroid()) return
    if (currentDesktopKey === shownDesktopKey) {
      // 同路由内数据变化（如媒体库搜索关键词、设置子项）直接同步，不触发整页退场。
      setShownDesktopPage(page)
      return
    }
    if (motionMode === 'off') {
      setShownDesktopPage(page)
      setDesktopPhase('idle')
      return
    }
    setDesktopPhase('exit')
    const timer = window.setTimeout(() => {
      setShownDesktopPage(latestDesktopPageRef.current)
      setDesktopPhase('prep')
    }, slideMetrics.exitDuration * 1000)
    return () => window.clearTimeout(timer)
  }, [currentDesktopKey, motionMode, page, shownDesktopKey, slideMetrics.exitDuration])

  useEffect(() => {
    if (isAndroid() || desktopPhase !== 'prep') return
    const frame = requestAnimationFrame(() => {
      setDesktopPhase('enter')
    })
    return () => cancelAnimationFrame(frame)
  }, [desktopPhase])

  useEffect(() => {
    if (!isAndroid()) scheduleDesktopPreload(view)
  }, [view])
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
  const [operationError, setOperationError] = useState<{ id: number; message: string }>()
  const onError = useCallback((cause: unknown) => {
    setOperationError((previous) => ({ id: (previous?.id ?? 0) + 1, message: errorText(cause) }))
  }, [])
  const { notice, showNotice, clearNotice } = usePlaybackNotices(onError)
  const { refresh, triggerRefresh } = useLocalLibrarySync(onError)
  const { importing, importMusic } = useImportMusic({
    viewRef,
    navigate,
    onError,
    onNotice: showNotice,
    clearNotice,
    onRefresh: triggerRefresh
  })

  const downloadOpenedFromOutside = useRef(false)
  const handleBack = useCallback(() => {
    const isExternalDownload =
      page.view === 'settings' &&
      page.query === 'download-manager' &&
      downloadOpenedFromOutside.current
    const isSettings = isAndroid() && page.view === 'settings' && !isExternalDownload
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
    const wasSettings =
      isAndroid() && previousPageView.current === 'settings' && !wasExternalDownload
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
    const openDownloads = () => {
      if (isAndroid()) {
        downloadOpenedFromOutside.current = true
        navigate('settings', 'download-manager')
      } else {
        navigate('downloads')
      }
    }
    window.addEventListener('nons-open-download-manager', openDownloads)
    return () => window.removeEventListener('nons-open-download-manager', openDownloads)
  }, [navigate])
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
    if (isAndroid()) return
    void restoreDesktopLyrics().catch((cause) =>
      reportCaughtError('app/src/features/workspace/music-workspace.tsx', cause)
    )
  }, [])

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
    <PlaybackLyricsProvider active={!isAndroid()}>
      <CollectionActionsProvider onError={onError} onNotice={showNotice}>
        <ErrorNotice key={operationError?.id} error={operationError?.message} />
        {window.__NONS_PERFORMANCE__ && (
          <Suspense fallback={null}>
            <PerformanceProbe openLyrics={onNowPlayingChange} />
          </Suspense>
        )}
        <PlaybackShortcuts onError={onError} />
        <ErrorNotice
          error={['stopped', 'error'].includes(state.status) ? undefined : state.error}
        />
        <ErrorNotice error={state.mediaError} />
        <MusicSourcesErrorNotice />
        <SongActionsProvider onError={onError} onNotice={showNotice}>
          <PlaybackRecovery
            fallback={barMode === 'off' && !playerVisible}
            onAccount={() => onNowPlayingChange(false)}
          />
          <ListFindProvider
            playerVisible={playerVisible}
            onGlobalSearch={() => {
              onNowPlayingChange(false)
              if (isAndroid()) {
                requestAnimationFrame(() =>
                  document.querySelector<HTMLInputElement>('[data-global-music-search]')?.focus()
                )
              } else {
                window.dispatchEvent(new CustomEvent('nons-open-global-search'))
              }
            }}
          >
            <div
              className="music-workspace relative flex min-h-0 flex-1 flex-col"
              data-playback-bar={barMode}
              data-density={density}
              data-mobile-nav={isAndroid() && primaryPage ? 'visible' : 'hidden'}
            >
              {!isAndroid() && playerVisible && (
                <motion.div
                  aria-hidden="true"
                  className="pointer-events-none fixed inset-0 z-[30] bg-black"
                  style={{ willChange: 'opacity' }}
                  initial={{ opacity: 0 }}
                  animate={{ opacity: nowPlaying ? 0.28 : 0 }}
                  transition={desktopSheetTransition(motionMode, nowPlaying)}
                />
              )}
              <FullscreenPlayer
                open={nowPlaying}
                onQueue={openQueue}
                notice={notice}
                onClose={() => onNowPlayingChange(false)}
                onEnterComplete={onPlayerEnterComplete}
                onExitComplete={onPlayerExitComplete}
              />
              <TrackSearchContext.Provider
                value={isAndroid() && canSearchList ? listQuery : undefined}
              >
                <div
                  className="flex min-h-0 flex-1"
                  aria-hidden={nowPlaying}
                  inert={nowPlaying}
                  style={
                    playerCovered ? { visibility: 'hidden', pointerEvents: 'none' } : undefined
                  }
                >
                  <main
                    id="music-content"
                    className="relative flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden"
                    aria-label="音乐工作区"
                    style={
                      isAndroid() ? { isolation: 'isolate', zIndex: SURFACE_Z.pager } : undefined
                    }
                  >
                    {isAndroid() ? (
                      <>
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
                        {/* Secondary detail pages render inside AnimatePresence with functional
                          variants + custom={direction} so exit ALWAYS reads live pop/push direction. */}
                        <AnimatePresence initial={false} custom={direction}>
                          {!pagerVisible && (
                            <WorkspacePageLayer
                              key={`${view}:${page.view === 'discover' && page.query === 'daily' ? 'daily' : ''}:${page.collection?.localId ?? page.collection?.id ?? ''}`}
                              direction={direction}
                              className="absolute inset-0 flex min-h-0 min-w-0 flex-col bg-background"
                              variants={{
                                enter: (dir: string) => ({
                                  x: motionMode === 'off' ? 0 : dir === 'pop' ? '-26%' : '100%'
                                }),
                                center: { x: 0 },
                                exit: (dir: string) => ({
                                  x: motionMode === 'off' ? 0 : dir === 'pop' ? '100%' : '-26%'
                                })
                              }}
                              initial={motionMode !== 'off' ? 'enter' : false}
                              animate="center"
                              exit={motionMode !== 'off' ? 'exit' : undefined}
                              transition={pagePushTransition(motionMode, direction === 'pop')}
                              willChange={motionMode !== 'off' ? 'transform' : undefined}
                            >
                              {motionMode !== 'off' && (
                                <div
                                  aria-hidden="true"
                                  className="pointer-events-none absolute inset-y-0 -left-4 w-4 bg-gradient-to-l from-black/20 to-transparent"
                                />
                              )}
                              <PageErrorBoundary
                                resetKey={`${view}:${page.query}:${page.collection?.localId ?? page.collection?.id ?? ''}`}
                                onBack={handleBack}
                              >
                                {!primaryPage && (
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
                                                  discover:
                                                    page.query === 'daily' ? '每日推荐' : '发现',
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
                                <WorkspaceRouteView
                                  view={view}
                                  query={page.query}
                                  collection={page.collection}
                                  refresh={refresh}
                                  importing={importing}
                                  queueVisit={queueVisit}
                                  onImport={() => void importMusic(false)}
                                  onError={onError}
                                  onNotice={showNotice}
                                />
                              </PageErrorBoundary>
                            </WorkspacePageLayer>
                          )}
                        </AnimatePresence>
                      </>
                    ) : (
                      <motion.div
                        className="flex min-h-0 min-w-0 flex-1 flex-col"
                        initial={false}
                        animate={
                          desktopPhase === 'exit'
                            ? { opacity: 0, y: slideMetrics.exitY }
                            : desktopPhase === 'prep'
                              ? { opacity: 0, y: slideMetrics.enterY }
                              : { opacity: 1, y: 0 }
                        }
                        transition={
                          desktopPhase === 'exit'
                            ? { duration: slideMetrics.exitDuration, ease: MOTION_EASE.exit }
                            : desktopPhase === 'prep' || motionMode === 'off'
                              ? { duration: 0 }
                              : { duration: slideMetrics.enterDuration, ease: MOTION_EASE.push }
                        }
                        style={{
                          willChange: motionMode === 'off' ? undefined : 'transform, opacity',
                          pointerEvents: desktopPhase === 'exit' ? 'none' : undefined
                        }}
                      >
                        {DESKTOP_PRIMARY_TABS.map((tab) => {
                          if (!visitedDesktopTabsRef.current.has(tab)) return null
                          const tabQuery = tab === 'local' ? desktopLocalQueryRef.current : ''
                          return (
                            <DesktopKeepAliveSlot key={tab} active={shownDesktopTab === tab}>
                              <ScopedMusicPage view={tab} query={tabQuery}>
                                <PageErrorBoundary resetKey={tab} onBack={handleBack}>
                                  {!isTauri() && (
                                    <p
                                      role="status"
                                      className="border-b border-border bg-muted/50 px-8 py-3 text-sm text-muted-foreground"
                                    >
                                      这是界面预览。播放、搜索和导入功能需要在桌面应用中使用。
                                    </p>
                                  )}
                                  <WorkspaceRouteView
                                    view={tab}
                                    query={tabQuery}
                                    refresh={refresh}
                                    importing={importing}
                                    queueVisit={queueVisit}
                                    onImport={() => void importMusic(false)}
                                    onError={onError}
                                    onNotice={showNotice}
                                  />
                                </PageErrorBoundary>
                              </ScopedMusicPage>
                            </DesktopKeepAliveSlot>
                          )
                        })}
                        {!shownDesktopTab && (
                          <div className="flex min-h-0 min-w-0 flex-1 flex-col">
                            <PageErrorBoundary
                              resetKey={`${shownDesktopPage.view}:${shownDesktopPage.query}:${shownDesktopPage.collection?.localId ?? shownDesktopPage.collection?.id ?? ''}`}
                              onBack={handleBack}
                            >
                              {!isTauri() && (
                                <p
                                  role="status"
                                  className="border-b border-border bg-muted/50 px-8 py-3 text-sm text-muted-foreground"
                                >
                                  这是界面预览。播放、搜索和导入功能需要在桌面应用中使用。
                                </p>
                              )}
                              <WorkspaceRouteView
                                view={shownDesktopPage.view}
                                query={shownDesktopPage.query}
                                collection={shownDesktopPage.collection}
                                refresh={refresh}
                                importing={importing}
                                queueVisit={queueVisit}
                                onImport={() => void importMusic(false)}
                                onError={onError}
                                onNotice={showNotice}
                              />
                            </PageErrorBoundary>
                          </div>
                        )}
                      </motion.div>
                    )}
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
    </PlaybackLyricsProvider>
  )
}
