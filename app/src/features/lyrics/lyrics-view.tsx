import { reportCaughtError } from '@/lib/diagnostics'
import { ErrorNotice } from '@/components/error-notice'
import { TrackAlbum, TrackArtists } from '@/components/music/music-links'
import type { LyricLine } from '@applemusic-like-lyrics/core'
import { lazy, Suspense, useEffect, useMemo, useRef, useState } from 'react'
import { DismissibleSheetSurface, desktopSheetSpring, useMotionPolicy } from '@/motion'
import { animate, motion, useIsPresent, useMotionValue, useTransform } from 'motion/react'
import {
  AudioLines,
  Captions,
  Clapperboard,
  DiscAlbum,
  Languages,
  MessageSquareText,
  Music2,
  PanelRightClose,
  PanelRightOpen
} from 'lucide-react'
import { errorText } from '@/lib/player'
import { ActionButton } from '@/components/music/action-button'
import { NowPlayingCover } from '@/features/playback/now-playing/now-playing-cover'
import { CoverContextMenu } from '@/features/playback/now-playing/cover-context-menu'
import { AlbumBackground } from '@/features/lyrics/album-background'
import { FullscreenPlaybackBar } from '@/features/playback/bar/fullscreen-playback-bar'
import { NowPlayingMenu } from '@/features/playback/now-playing/now-playing-menu'
import { QueuePanel } from '@/features/queue/queue-panel'
import { NowPlayingTags } from '@/features/playback/now-playing/now-playing-tags'
import { NowPlayingSource } from '@/features/playback/now-playing/now-playing-source'
import { NowPlayingLyricSource } from '@/features/lyrics/now-playing-lyric-source'
import { LyricLoading } from './lyric-loading'
import { LyricOffsetControl } from './lyric-offset-control'
import { isAndroid } from '@/lib/platform'
import { MobileFullscreenPlayer } from '@/features/playback/mobile/mobile-fullscreen-player'
import { PlaybackNotice, type PlaybackNoticeMessage } from '@/features/playback/bar/playback-notice'
import { NowPlayingInformation } from '@/features/playback/now-playing/now-playing-information'
import { Panel } from '@/components/ui/panel'
import { Spinner } from '@/components/ui/spinner'
import { LocalMvStage } from '@/features/mv/local-mv-stage'
import { mvButtonTarget, useLocalMv } from '@/features/mv/use-local-mv'
import { MvAlignmentPopover } from '@/features/mv/mv-alignment-popover'
import { MvPanel } from '@/features/mv/mv-panel'
import { MvLyricCard } from '@/features/mv/mv-lyric-card'
import { usePanelHidden } from './panel-visibility'
import {
  FULLSCREEN_PLAYER_ACTION_SLOT,
  FULLSCREEN_PLAYER_PANEL_SLOT,
  PluginSlot,
  PluginView,
  usePluginViews,
  type PluginFullscreenPlayerBinding
} from '@/plugins/host'
import { useLyricsPlayback } from './use-lyrics-playback'

const loadLyricRenderer = () => import('./lyric-renderer')
const DeferredLyricRenderer = lazy(loadLyricRenderer)

function LyricRenderer(props: {
  lines: LyricLine[]
  offsetMs: number
  showTranslation: boolean
  showPronunciation: boolean
  active?: boolean
  settling?: boolean
  retainWhenHidden?: boolean
  onError: (cause: unknown) => void
}) {
  return (
    <Suspense fallback={<LyricLoading />}>
      <DeferredLyricRenderer {...props} />
    </Suspense>
  )
}

export default function LyricsView({
  open = true,
  onQueue,
  notice,
  onClose,
  onEnterComplete,
  onExitComplete
}: {
  open?: boolean
  onQueue: () => void
  notice?: PlaybackNoticeMessage
  onClose: () => void
  onEnterComplete?: () => void
  onExitComplete?: () => void
}) {
  const { mode: motionMode } = useMotionPolicy()
  const reduced = motionMode === 'off'
  const present = useIsPresent()
  const isPresent = open && present
  const openRef = useRef(isPresent)
  openRef.current = isPresent
  const onEnterCompleteRef = useRef(onEnterComplete)
  onEnterCompleteRef.current = onEnterComplete
  const onExitCompleteRef = useRef(onExitComplete)
  onExitCompleteRef.current = onExitComplete
  const [hidden, setHidden] = useState(false)
  const mobile = isAndroid()
  const [entered, setEntered] = useState(!!reduced)
  const [settledSession, setSettledSession] = useState(reduced ? 0 : -1)
  const openSessionRef = useRef(0)
  const prevOpenRef = useRef(open)
  if (open !== prevOpenRef.current) {
    prevOpenRef.current = open
    if (open) openSessionRef.current++
  }
  const isSettled = mobile || !!reduced || (open && settledSession === openSessionRef.current)
  const isHidden = !open && hidden
  // 0 = closed off-screen below, 1 = fully open. Driven on a single MotionValue for pure GPU transform motion.
  const desktopProgress = useMotionValue(reduced && open ? 1 : 0)
  const desktopY = useTransform(desktopProgress, (p) => `${(1 - p) * 100}%`)
  useEffect(() => {
    if (mobile) return
    if (open) setHidden(false)
    const target = open ? 1 : 0
    if (reduced) {
      desktopProgress.jump(target)
      if (open) {
        setEntered(true)
        setSettledSession(openSessionRef.current)
        onEnterCompleteRef.current?.()
      } else {
        setHidden(true)
        onExitCompleteRef.current?.()
      }
      return
    }
    const session = openSessionRef.current
    const controls = animate(desktopProgress, target, {
      ...desktopSheetSpring(motionMode, open),
      onComplete: () => {
        if (openRef.current && session === openSessionRef.current) {
          setEntered(true)
          setSettledSession(session)
          onEnterCompleteRef.current?.()
        } else if (!openRef.current) {
          setHidden(true)
          onExitCompleteRef.current?.()
        }
      }
    })
    return () => controls.stop()
  }, [open, reduced, mobile, motionMode, desktopProgress])
  const rendering = isPresent
  useEffect(() => {
    // Load alongside the lyrics request, without waiting for data or entry animation.
    void loadLyricRenderer().catch((cause) => {
      reportCaughtError('app/src/features/lyrics/lyrics-view.tsx', cause)
    })
  }, [])

  const {
    state,
    track,
    aliasText,
    currentDisplay,
    staleDisplay,
    lines,
    emptyLines,
    offsetMs,
    staleOffsetMs,
    offsetSaving,
    loading,
    error: playbackError,
    setError,
    hasTranslation,
    hasPronunciation,
    requestLyrics,
    saveOffset
  } = useLyricsPlayback(isPresent)

  const mv = useLocalMv(track?.key, setError)
  const mvActive = mv.mode === 'mv' && !!mv.selection?.url
  const showMv = mvActive && (open || !hidden)
  const [showTranslation, setShowTranslation] = useState(true)
  const [showPronunciation, setShowPronunciation] = useState(true)
  const [showMvLyrics, setShowMvLyrics] = useState(true)
  const [panelPage, setPanelPage] = useState('lyrics')
  const [panelHidden, setPanelHidden] = usePanelHidden()
  const dismissRef = useRef<HTMLButtonElement | null>(null)

  useEffect(() => {
    if (!open) setPanelHidden(false)
  }, [open, setPanelHidden])

  useEffect(() => {
    if (!open || mobile) return
    dismissRef.current?.focus({ preventScroll: true })
  }, [open, mobile])

  useEffect(() => {
    if (!open || panelPage === 'lyrics') return
    const exit = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented) return
      event.preventDefault()
      setPanelPage('lyrics')
    }
    document.addEventListener('keydown', exit)
    return () => document.removeEventListener('keydown', exit)
  }, [open, panelPage])

  const pluginPanelPages = usePluginViews(FULLSCREEN_PLAYER_PANEL_SLOT)
  const activePluginPanel = pluginPanelPages.find(
    (page) => `plugin:${page.pluginId}:${page.viewId}` === panelPage
  )
  const pluginPanelBinding = useMemo<PluginFullscreenPlayerBinding>(
    () => ({
      active: activePluginPanel
        ? { pluginId: activePluginPanel.pluginId, viewId: activePluginPanel.viewId }
        : null,
      showPage: (pluginId, viewId) => {
        setPanelPage(`plugin:${pluginId}:${viewId}`)
        setPanelHidden(false)
      }
    }),
    [activePluginPanel?.pluginId, activePluginPanel?.viewId, setPanelHidden]
  )

  useEffect(() => {
    if (
      panelPage.startsWith('plugin:') &&
      !pluginPanelPages.some((page) => `plugin:${page.pluginId}:${page.viewId}` === panelPage)
    )
      setPanelPage('lyrics')
  }, [panelPage, pluginPanelPages])

  const lyricControls = (
    <div className="lyrics-display-controls" role="group" aria-label="歌词显示">
      <ActionButton
        variant="ghost"
        size="icon"
        disabled={!hasTranslation}
        aria-label="显示歌词翻译"
        aria-pressed={hasTranslation && showTranslation}
        title={hasTranslation ? (showTranslation ? '隐藏翻译' : '显示翻译') : '暂无翻译'}
        onClick={() => setShowTranslation((value) => !value)}
      >
        <Languages aria-hidden="true" />
      </ActionButton>
      <ActionButton
        variant="ghost"
        size="icon"
        disabled={!hasPronunciation}
        aria-label="显示歌词发音"
        aria-pressed={hasPronunciation && showPronunciation}
        title={hasPronunciation ? (showPronunciation ? '隐藏发音' : '显示发音') : '暂无发音'}
        onClick={() => setShowPronunciation((value) => !value)}
      >
        <AudioLines aria-hidden="true" />
      </ActionButton>
    </div>
  )

  const renderLyrics = (active = true) =>
    lines.length ? (
      <LyricRenderer
        lines={lines}
        offsetMs={offsetMs}
        showTranslation={showTranslation}
        showPronunciation={showPronunciation}
        active={active && rendering && !mvActive}
        settling={!isSettled}
        retainWhenHidden
        onError={(cause) => setError(errorText(cause))}
      />
    ) : staleDisplay ? (
      <LyricRenderer
        lines={emptyLines}
        offsetMs={staleOffsetMs}
        showTranslation={showTranslation}
        showPronunciation={showPronunciation}
        active={false}
        retainWhenHidden
        onError={(cause) => setError(errorText(cause))}
      />
    ) : loading ? (
      <LyricLoading />
    ) : (
      <div
        role="status"
        className="flex h-full items-center justify-center text-sm text-muted-foreground"
      >
        暂无歌词
      </div>
    )

  const showLyrics = !!track
  const togglePanelPage = (page: string) => {
    setPanelHidden(false)
    setPanelPage((value) => (value === page ? 'lyrics' : page))
  }
  const mvPage = panelPage === 'mv'
  const mvMode = mvActive || mvPage
  const activateMv = async () => {
    if (mvButtonTarget(mv.mode, panelPage) === 'lyrics') {
      setPanelPage('lyrics')
      return
    }
    const result = await mv.toggle()
    if (result === 'select') setPanelPage('mv')
    else if (result) setPanelPage('lyrics')
  }
  const albumBackground = (
    <AlbumBackground
      cover={track?.cover}
      hasLyrics={lines.length > 0}
      active={rendering && !mvActive && (entered || !!reduced) && isSettled}
      enabled={entered || !!reduced}
      retainWhenInactive
    />
  )
  const mvStageNode =
    showMv && mv.selection ? (
      <LocalMvStage
        key={mv.selection.url}
        source={mv.selection.url}
        active={isPresent}
        offsetMs={mv.selection?.offsetMs ?? 0}
        onError={(cause) => setError(errorText(cause))}
      />
    ) : undefined
  const mvPanelNode = track ? (
    <MvPanel
      trackKey={track.key}
      defaultQuery={[track.title, track.artist].filter(Boolean).join(' ')}
      selection={mv.selection}
      linked={mv.linked}
      busy={mv.busy}
      onError={setError}
      onChoose={() => void mv.choose()}
      onApply={() => {
        void mv.apply().then((applied) => {
          if (applied) setPanelPage('lyrics')
        })
      }}
      onBind={(source, id, title) => {
        return mv.bindRemote(source, id, title).then((applied) => {
          if (applied) setPanelPage('lyrics')
          return applied
        })
      }}
      onCancel={() => setPanelPage('lyrics')}
    />
  ) : undefined
  const mvAlignmentNode = mvActive ? (
    <MvAlignmentPopover
      offsetMs={mv.selection?.offsetMs ?? 0}
      onChange={(value) => void mv.setOffset(value)}
    />
  ) : undefined
  const mvLyricCardNode =
    mvActive && showMvLyrics ? (
      <MvLyricCard
        lines={lines}
        offsetMs={offsetMs}
        showTranslation={showTranslation && hasTranslation}
      />
    ) : undefined
  const sheetIgnoreSelector =
    '[data-swipe-ignore], input, textarea, button, a, [role="slider"], [role="button"], .mobile-fullscreen-controls, .mobile-timeline-slot, .mobile-lyric-controls, .mobile-fullscreen-information, .now-playing-lyrics'

  if (mobile) {
    return (
      <DismissibleSheetSurface
        id="fullscreen-player"
        open={open}
        className="nons-lyrics now-playing fixed inset-0 z-[40] flex flex-col pt-12"
        ariaLabel="正在播放"
        ignoreSelector={sheetIgnoreSelector}
        onClose={onClose}
        onEnterComplete={() => {
          setEntered(true)
          onEnterCompleteRef.current?.()
        }}
        onExitComplete={onExitComplete}
      >
        <MobileFullscreenPlayer
          background={albumBackground}
          track={track}
          present={isPresent}
          loading={loading}
          onRefresh={() => void requestLyrics(true)}
          onClose={onClose}
          onError={(cause) => setError(errorText(cause))}
          renderLyrics={renderLyrics}
          lyricControls={lyricControls}
          mvActive={mvActive}
          mvOpen={mvPage}
          mvLinked={mv.linked}
          mvBusy={mv.busy}
          onMvMenuOpen={() => void mv.refreshBinding()}
          onUnlinkMv={() => void mv.unlink()}
          onToggleMv={() => void activateMv()}
          onCloseMvPanel={() => setPanelPage('lyrics')}
          mvStage={mvStageNode}
          mvPanel={mvPanelNode}
          mvAlignment={mvAlignmentNode}
          showMvLyrics={showMvLyrics}
          onToggleMvLyrics={() => setShowMvLyrics((value) => !value)}
          mvLyricCard={mvLyricCardNode}
        />
        <div className="fullscreen-playback-notice">
          <ErrorNotice error={playbackError} />
          <PlaybackNotice notice={notice} />
        </div>
      </DismissibleSheetSurface>
    )
  }

  return (
    <motion.section
      className="nons-lyrics now-playing now-playing-sheet fixed inset-0 z-[35] flex flex-col overflow-hidden pt-12"
      aria-label="正在播放"
      aria-hidden={!isPresent}
      inert={!isPresent}
      data-display-mode={mvActive ? 'mv' : 'lyrics'}
      style={{
        y: desktopY,
        visibility: isHidden ? 'hidden' : undefined,
        willChange: isHidden ? undefined : 'transform'
      }}
    >
      {mvStageNode}
      <div
        className="now-playing-content"
        data-mv-active={mvActive}
        aria-hidden={mvActive}
        inert={mvActive}
      >
        {albumBackground}
        <div
          className={`now-playing-layout relative min-h-0 flex-1 ${showLyrics ? 'has-lyrics' : ''}`}
          data-panel-hidden={showLyrics && panelHidden ? 'true' : undefined}
        >
          <div className="now-playing-details flex min-h-0 min-w-0 flex-col overflow-y-auto">
            <div className="now-playing-cover-frame">
              {!mvActive && (
                <button
                  ref={dismissRef}
                  type="button"
                  className="now-playing-dismiss-handle"
                  aria-label="返回音乐"
                  title="返回音乐"
                  onClick={onClose}
                >
                  <span className="now-playing-dismiss-bar" aria-hidden="true" />
                </button>
              )}
              <CoverContextMenu cover={track?.cover} title={track?.title ?? '封面'}>
                <div className="now-playing-cover-slot">
                  <NowPlayingCover
                    size="original"
                    cover={track?.cover}
                    className="now-playing-cover aspect-square"
                  />
                </div>
              </CoverContextMenu>
            </div>
            <div className="now-playing-identity shrink-0">
              <div className="now-playing-title-row">
                <div className="now-playing-title-block">
                  <h1 className="now-playing-title">{track?.title ?? '让音乐开始'}</h1>
                  {aliasText && (
                    <p className="now-playing-aliases text-white/50" title={aliasText}>
                      {aliasText}
                    </p>
                  )}
                </div>
                <NowPlayingMenu
                  track={track}
                  loading={loading}
                  onRefresh={() => void requestLyrics(true)}
                  mvLinked={mv.linked}
                  mvBusy={mv.busy}
                  onMvMenuOpen={() => void mv.refreshBinding()}
                  onUnlinkMv={() => void mv.unlink()}
                  showCollect={false}
                />
              </div>
              <NowPlayingTags
                track={track}
                quality={state.actualQuality}
                playbackMode={state.playbackMode}
                lyricFormat={currentDisplay?.format}
                onSource={() => togglePanelPage('source')}
                sourceActive={panelPage === 'source'}
                onLyrics={() => togglePanelPage('lyric-source')}
                lyricsActive={panelPage === 'lyric-source'}
                informationActive={panelPage === 'information'}
                onInformation={() => togglePanelPage('information')}
              />
              <div className="now-playing-meta">
                <div className="now-playing-meta-row text-white/75">
                  <Music2 aria-hidden="true" />
                  <span className="now-playing-meta-text">
                    {track ? <TrackArtists track={track} /> : '选择一首喜欢的音乐'}
                  </span>
                </div>
                <div className="now-playing-meta-row text-white/75">
                  <DiscAlbum aria-hidden="true" />
                  <span className="now-playing-meta-text" title={track?.album || '未知专辑'}>
                    {track ? (
                      track.album ? (
                        <TrackAlbum track={track} />
                      ) : (
                        '未知专辑'
                      )
                    ) : (
                      '选择一首喜欢的音乐'
                    )}
                  </span>
                </div>
              </div>
            </div>
          </div>
          {showLyrics && (
            <div className="now-playing-panel-region" data-panel-page={panelPage}>
              <div
                className="now-playing-lyrics min-h-0 min-w-0 overflow-hidden"
                data-panel-page={panelPage}
                data-plugin-panel={activePluginPanel ? 'true' : undefined}
                data-hidden={panelHidden ? 'true' : undefined}
                aria-hidden={panelHidden}
                inert={panelHidden}
              >
                <Panel
                  className="h-full"
                  value={panelHidden ? 'lyrics' : panelPage}
                  pages={[
                    {
                      value: 'lyrics',
                      content: renderLyrics(panelPage === 'lyrics' && !panelHidden),
                      keepMounted: true
                    },
                    {
                      value: 'information',
                      content: <NowPlayingInformation track={track} />
                    },
                    {
                      value: 'source',
                      content: (
                        <NowPlayingSource track={track} onClose={() => setPanelPage('lyrics')} />
                      )
                    },
                    {
                      value: 'lyric-source',
                      content: (
                        <NowPlayingLyricSource
                          track={track}
                          onClose={() => setPanelPage('lyrics')}
                        />
                      )
                    },
                    {
                      value: 'queue',
                      content: (
                        <QueuePanel
                          onPage={onQueue}
                          onError={(cause) => setError(errorText(cause))}
                        />
                      )
                    },
                    {
                      value: 'mv',
                      content: mvPanelNode
                    },
                    ...pluginPanelPages.map((page) => ({
                      value: `plugin:${page.pluginId}:${page.viewId}`,
                      content: (
                        <div className="fullscreen-plugin-panel">
                          <PluginView
                            pluginId={page.pluginId}
                            viewId={page.viewId}
                            fullscreenPlayer={pluginPanelBinding}
                          />
                        </div>
                      )
                    }))
                  ]}
                />
              </div>
            </div>
          )}
        </div>
      </div>
      {mvActive && (
        <button
          ref={dismissRef}
          type="button"
          className="now-playing-dismiss-handle now-playing-mv-dismiss"
          aria-label="返回音乐"
          title="返回音乐"
          onClick={onClose}
        >
          <span className="now-playing-dismiss-bar" aria-hidden="true" />
        </button>
      )}
      <div className="fullscreen-display-controls" data-mode={mvActive ? 'mv' : 'lyrics'}>
        {!mvActive && !panelHidden && panelPage === 'lyrics' && lyricControls}
        {mvAlignmentNode}
        {mvActive && (
          <ActionButton
            variant="ghost"
            size="icon"
            className="fullscreen-mode-button"
            aria-label={showMvLyrics ? '隐藏 MV 歌词卡片' : '显示 MV 歌词卡片'}
            aria-pressed={showMvLyrics}
            title={showMvLyrics ? '隐藏 MV 歌词卡片' : '显示 MV 歌词卡片'}
            onClick={() => setShowMvLyrics((value) => !value)}
          >
            <MessageSquareText aria-hidden="true" />
          </ActionButton>
        )}
        <ActionButton
          variant="ghost"
          size="icon"
          className="fullscreen-mode-button"
          aria-label={mv.busy ? '正在读取本地 MV' : mvMode ? '返回歌词' : '打开本地 MV'}
          aria-pressed={mvMode}
          title={
            mv.busy ? '正在读取本地 MV…' : mvMode ? '返回歌词' : '打开本地 MV；未关联时进入选择页'
          }
          disabled={!track || mv.busy}
          onClick={() => void activateMv()}
        >
          {mv.busy ? (
            <Spinner />
          ) : mvMode ? (
            <Captions aria-hidden="true" />
          ) : (
            <Clapperboard aria-hidden="true" />
          )}
        </ActionButton>
        {!mvActive && showLyrics && (
          <ActionButton
            variant="ghost"
            size="icon"
            className="fullscreen-mode-button"
            aria-label={panelHidden ? '显示右侧面板' : '隐藏右侧面板'}
            aria-pressed={panelHidden}
            title={panelHidden ? '显示右侧面板' : '隐藏右侧面板'}
            onClick={() => setPanelHidden(!panelHidden)}
          >
            {panelHidden ? (
              <PanelRightOpen aria-hidden="true" />
            ) : (
              <PanelRightClose aria-hidden="true" />
            )}
          </ActionButton>
        )}
      </div>
      {!mvActive && !panelHidden && panelPage === 'lyrics' && track && (
        <LyricOffsetControl
          offsetMs={currentDisplay?.offsetMs ?? 0}
          disabled={!currentDisplay || offsetSaving}
          onChange={(value) => void saveOffset(value)}
        />
      )}
      {mvLyricCardNode}
      <FullscreenPlaybackBar
        onQueuePanel={() => {
          setPanelHidden(false)
          setPanelPage((value) => (value === 'queue' ? 'lyrics' : 'queue'))
        }}
        queueActive={panelPage === 'queue'}
        onError={(cause) => setError(errorText(cause))}
        pluginActions={
          <div className="fullscreen-playback-plugin-actions">
            <PluginSlot
              name={FULLSCREEN_PLAYER_ACTION_SLOT}
              fullscreenPlayer={pluginPanelBinding}
            />
          </div>
        }
      />
      <div className="fullscreen-playback-notice">
        <ErrorNotice error={playbackError} />
        <PlaybackNotice notice={notice} />
      </div>
    </motion.section>
  )
}
