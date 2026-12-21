import './mobile-fullscreen-player.css'
import { useEffect, useRef, useState, type ReactNode } from 'react'
import { Captions, ChevronDown, Clapperboard, MessageSquareText } from 'lucide-react'
import { ActionButton } from '@/components/music/action-button'
import { Cover } from '@/components/music/cover'
import { Spinner } from '@/components/ui/spinner'
import { TrackArtists } from '@/components/music/music-links'
import { OVERLAY_PRIORITY, useGesture, useMotionPolicy, useOverlayLayer } from '@/motion'
import { useMobileLyricsPage } from '@/features/lyrics/use-mobile-lyrics-page'
import type { Track } from '@/lib/player'
import { CurrentTrackLike } from '../now-playing/current-track-like'
import { QualitySelect } from '../now-playing/music-options'
import { NowPlayingMenu } from '../now-playing/now-playing-menu'
import { PlaybackTimeline } from '../controls/playback-timeline'
import { PlaybackTransport } from '../controls/playback-transport'

export function MobileFullscreenPlayer({
  track,
  present,
  loading,
  onRefresh,
  onClose,
  onError,
  renderLyrics,
  lyricControls,
  background,
  mvActive = false,
  mvOpen = false,
  mvLinked = false,
  mvBusy = false,
  onMvMenuOpen,
  onUnlinkMv,
  onToggleMv,
  onCloseMvPanel,
  mvStage,
  mvPanel,
  mvAlignment,
  showMvLyrics = true,
  onToggleMvLyrics,
  mvLyricCard
}: {
  track?: Track
  present: boolean
  loading: boolean
  onRefresh: () => void
  onClose: () => void
  onError: (cause: unknown) => void
  renderLyrics: (active: boolean) => ReactNode
  lyricControls: ReactNode
  background: ReactNode
  mvActive?: boolean
  mvOpen?: boolean
  mvLinked?: boolean
  mvBusy?: boolean
  onMvMenuOpen?: () => void
  onUnlinkMv?: () => void
  onToggleMv?: () => void
  onCloseMvPanel?: () => void
  mvStage?: ReactNode
  mvPanel?: ReactNode
  mvAlignment?: ReactNode
  showMvLyrics?: boolean
  onToggleMvLyrics?: () => void
  mvLyricCard?: ReactNode
}) {
  const { lyricsPage, showLyricsPage, showOverview } = useMobileLyricsPage(present)
  const [lyricsVisited, setLyricsVisited] = useState(false)
  const [lyricsDimmed, setLyricsDimmed] = useState(false)
  const { mode: motionMode } = useMotionPolicy()
  const player = useRef<HTMLDivElement | null>(null)
  const mvMode = mvActive || mvOpen

  // Ambient dim: fade surrounding chrome after 4.5s idle in lyrics view.
  useEffect(() => {
    const active = present && lyricsPage && !mvMode && motionMode !== 'off'
    if (!active) {
      setLyricsDimmed(false)
      return
    }
    const node = player.current
    if (!node) return
    let timer = window.setTimeout(() => setLyricsDimmed(true), 4500)
    const wake = () => {
      setLyricsDimmed(false)
      window.clearTimeout(timer)
      timer = window.setTimeout(() => setLyricsDimmed(true), 4500)
    }
    const options: AddEventListenerOptions = { capture: true, passive: true }
    node.addEventListener('pointerdown', wake, options)
    node.addEventListener('touchstart', wake, options)
    node.addEventListener('click', wake, options)
    return () => {
      window.clearTimeout(timer)
      node.removeEventListener('pointerdown', wake, options)
      node.removeEventListener('touchstart', wake, options)
      node.removeEventListener('click', wake, options)
    }
  }, [present, lyricsPage, mvMode, motionMode])

  // Horizontal cover <-> lyrics flip using the L1 GestureArena.
  // Vertical drag-to-dismiss is owned by the parent DismissibleSheetSurface on a single MotionValue.
  useGesture({
    ownerId: 'mobile-player-flip',
    target: player,
    enabled: present,
    axis: 'x',
    ignoreSelector:
      '[data-swipe-ignore], input, textarea, button, a, [role="slider"], [role="button"], .mobile-fullscreen-controls, .mobile-timeline-slot, .mobile-lyric-controls, .now-playing-lyrics',
    onEnd: ({ dx, cancelled }) => {
      if (cancelled || Math.abs(dx) < 56) return
      if (dx < 0 && !lyricsPage) {
        setLyricsVisited(true)
        showLyricsPage()
      } else if (dx > 0 && lyricsPage) {
        showOverview()
      }
    }
  })

  useOverlayLayer({
    id: 'mobile-player-mv',
    active: present && (mvOpen || mvActive),
    priority: OVERLAY_PRIORITY.sheetPanel,
    onDismiss: () => {
      if (mvOpen && onCloseMvPanel) onCloseMvPanel()
      else if (mvActive && onToggleMv) onToggleMv()
    }
  })

  const mvControls =
    mvActive || onToggleMv ? (
      <>
        {mvActive && mvAlignment}
        {mvActive && (
          <ActionButton
            variant="ghost"
            size="icon"
            className="mobile-mv-button"
            aria-label={showMvLyrics ? '隐藏 MV 歌词卡片' : '显示 MV 歌词卡片'}
            aria-pressed={showMvLyrics}
            title={showMvLyrics ? '隐藏 MV 歌词卡片' : '显示 MV 歌词卡片'}
            onClick={onToggleMvLyrics}
          >
            <MessageSquareText aria-hidden="true" />
          </ActionButton>
        )}
        {onToggleMv && (
          <ActionButton
            variant="ghost"
            size="icon"
            className="mobile-mv-button"
            aria-label={mvBusy ? '正在读取本地 MV' : mvMode ? '返回歌词' : '打开本地 MV'}
            aria-pressed={mvMode}
            title={
              mvBusy ? '正在读取本地 MV…' : mvMode ? '返回歌词' : '打开本地 MV；未关联时进入选择页'
            }
            disabled={!track || mvBusy}
            onClick={onToggleMv}
          >
            {mvBusy ? (
              <Spinner />
            ) : mvMode ? (
              <Captions aria-hidden="true" />
            ) : (
              <Clapperboard aria-hidden="true" />
            )}
          </ActionButton>
        )}
      </>
    ) : null

  const trackActions = (
    <>
      <CurrentTrackLike track={track} onError={onError} />
      <NowPlayingMenu
        track={track}
        loading={loading}
        onRefresh={onRefresh}
        showLike={false}
        mvLinked={mvLinked}
        mvBusy={mvBusy}
        onMvMenuOpen={onMvMenuOpen}
        onUnlinkMv={onUnlinkMv}
      />
    </>
  )
  return (
    <div
      ref={player}
      className="mobile-fullscreen-player"
      data-mobile-view={lyricsPage ? 'lyrics' : 'overview'}
      data-lyrics-dimmed={lyricsDimmed ? 'true' : 'false'}
      data-mv-active={mvActive ? 'true' : undefined}
      data-mv-open={mvOpen ? 'true' : undefined}
    >
      {mvActive && mvStage ? mvStage : background}
      <div className="mobile-fullscreen-header-slot">
        {lyricsPage ? (
          <header className="mobile-fullscreen-header">
            <ActionButton variant="ghost" size="icon-lg" aria-label="返回音乐" onClick={onClose}>
              <ChevronDown aria-hidden="true" />
            </ActionButton>
            <Cover
              cover={track?.cover}
              size="small"
              loading="eager"
              priority="high"
              className="mobile-header-cover"
            />
            <div className="mobile-header-identity">
              <h1 className="truncate font-semibold">{track?.title ?? '让音乐开始'}</h1>
              <p className="truncate text-sm text-muted-foreground">
                {track?.artist ?? '选择一首喜欢的音乐'}
              </p>
            </div>
            {mvControls}
            {trackActions}
          </header>
        ) : (
          <>
            <ActionButton
              variant="ghost"
              size="icon-lg"
              className="mobile-cover-dismiss"
              aria-label="返回音乐"
              onClick={onClose}
            >
              <ChevronDown aria-hidden="true" />
            </ActionButton>
            {mvControls && <div className="mobile-cover-top-actions">{mvControls}</div>}
          </>
        )}
      </div>
      <div className="mobile-fullscreen-content">
        <div className="mobile-fullscreen-stage">
          <div className="mobile-fullscreen-artwork" aria-hidden="true">
            <Cover
              cover={track?.cover}
              size="original"
              loading="eager"
              priority="high"
              className="mobile-fullscreen-cover rounded-xl shadow-2xl"
            />
          </div>

          {lyricsVisited && (
            <div
              className="mobile-fullscreen-lyrics now-playing-lyrics"
              data-active={lyricsPage}
              aria-hidden={!lyricsPage}
              inert={!lyricsPage}
              role="button"
              tabIndex={lyricsPage ? 0 : -1}
              aria-label="返回封面与播放控制"
              onClick={(event) => {
                // Lyrics lines own their own taps (they seek); only the empty area goes back.
                if ((event.target as Element | null)?.closest?.('.lyric-renderer')) return
                showOverview()
              }}
              onKeyDown={(event) => {
                if (event.key === 'Enter' || event.key === ' ') {
                  event.preventDefault()
                  showOverview()
                }
              }}
            >
              {renderLyrics(lyricsPage && present)}
            </div>
          )}
          {!lyricsPage && !mvActive && !mvOpen && (
            <button
              type="button"
              className="mobile-fullscreen-open-lyrics"
              aria-label="查看歌词"
              disabled={!track}
              onClick={() => {
                setLyricsVisited(true)
                showLyricsPage()
              }}
            />
          )}
          {mvActive && mvLyricCard && <div className="mobile-mv-lyric-slot">{mvLyricCard}</div>}
          {mvOpen && mvPanel && (
            <div className="mobile-mv-panel-overlay" data-swipe-ignore>
              {mvPanel}
            </div>
          )}
        </div>
        <div className="mobile-fullscreen-bottom">
          <div
            className="mobile-cover-identity"
            data-active={!lyricsPage}
            aria-hidden={lyricsPage}
            inert={lyricsPage}
          >
            <div className="min-w-0 flex-1">
              <h1 className="truncate text-xl font-semibold tracking-tight">
                {track?.title ?? '让音乐开始'}
              </h1>
              <p className="mt-1 truncate text-muted-foreground">
                {track ? <TrackArtists track={track} /> : '选择一首喜欢的音乐'}
              </p>
            </div>
            <div className="mobile-cover-actions">
              {trackActions}
            </div>
          </div>
          <div className="mobile-fullscreen-controls now-playing-controls">
            <div className="mobile-timeline-slot">
              {lyricsPage && !mvActive && (
                <div className="mobile-lyric-controls">{lyricControls}</div>
              )}
              <PlaybackTimeline
                active={present}
                layout="below"
                onError={onError}
                timeRowContent={<QualitySelect />}
              />
            </div>
            <PlaybackTransport withModes onError={onError} />
          </div>
        </div>
      </div>
    </div>
  )
}
