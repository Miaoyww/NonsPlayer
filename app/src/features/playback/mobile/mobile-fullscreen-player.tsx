import './mobile-fullscreen-player.css'
import { useEffect, useRef, useState, type ReactNode } from 'react'
import { Captions, ChevronDown, Clapperboard, Ellipsis, MessageSquareText } from 'lucide-react'
import { animate, useMotionValue } from 'motion/react'
import { ActionButton } from '@/components/music/action-button'
import { Cover } from '@/components/music/cover'
import { MobileSongMenuSheet } from '@/components/music/mobile-song-sheet'
import { Spinner } from '@/components/ui/spinner'
import { DotNav } from '@/components/ui/dot-nav'
import { TrackArtists } from '@/components/music/music-links'
import { OVERLAY_PRIORITY, useGesture, useMotionPolicy, useOverlayLayer } from '@/motion'
import { useAndroidViewportState } from '@/lib/android-viewport'
import {
  useMobileLyricsPage,
  type MobileFullscreenPage
} from '@/features/lyrics/use-mobile-lyrics-page'
import type { Track } from '@/lib/player'
import { CurrentTrackLike } from '../now-playing/current-track-like'
import { QualitySelect } from '../now-playing/music-options'
import { NowPlayingInformation } from '../now-playing/now-playing-information'
import { PlaybackTimeline } from '../controls/playback-timeline'
import { PlaybackTransport } from '../controls/playback-transport'

const PAGE_SWIPE_DISTANCE = 44
const PAGE_FLING_DISTANCE = 16
const PAGE_SWIPE_VELOCITY = 0.35
const PAGE_ORDER: MobileFullscreenPage[] = ['overview', 'lyrics', 'information']
const PAGE_INDEX: Record<MobileFullscreenPage, number> = {
  overview: 0,
  lyrics: 1,
  information: 2
}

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
  const { page, lyricsPage, informationPage, showPage } = useMobileLyricsPage(present)
  const [lyricsDimmed, setLyricsDimmed] = useState(false)
  const [informationVisited, setInformationVisited] = useState(false)
  const [landscapeIdle, setLandscapeIdle] = useState(false)
  const { mode: motionMode, tokens } = useMotionPolicy()
  const { orientation } = useAndroidViewportState()
  const player = useRef<HTMLDivElement | null>(null)
  const trackRef = useRef<HTMLDivElement | null>(null)
  const pageIndex = PAGE_INDEX[page]
  const maxPage = track ? PAGE_ORDER.length - 1 : 0
  const pageProgress = useMotionValue(-pageIndex)
  const dragOrigin = useRef(pageProgress.get())
  const mvMode = mvActive || mvOpen
  const splitLandscape = orientation === 'landscape' && !mvMode
  const lyricsShown = lyricsPage || splitLandscape
  const identityShown = !lyricsPage || splitLandscape
  const pageTransition =
    tokens.sheetSpring.type === 'spring'
      ? {
          type: 'spring' as const,
          stiffness: tokens.sheetSpring.stiffness,
          damping: tokens.sheetSpring.damping,
          mass: tokens.sheetSpring.mass
        }
      : {
          type: 'tween' as const,
          duration: tokens.sheetSpring.duration,
          ease: tokens.sheetSpring.ease
        }

  const settlePage = (target: number) => {
    pageProgress.stop()
    if (!present || motionMode === 'off') {
      pageProgress.set(target)
      return
    }
    animate(pageProgress, target, pageTransition)
  }

  useEffect(() => {
    const apply = (value: number) => {
      const track = trackRef.current
      if (!track) return
      if (splitLandscape) {
        track.style.transform = ''
        for (let index = 0; index < track.children.length; index++) {
          ;(track.children[index] as HTMLElement).style.visibility = ''
        }
        return
      }
      track.style.transform = `translate3d(${value * 100}%, 0, 0)`
      // A page that is fully outside the stage must not stay painted: Android WebView can
      // still composite its shadow/edges into the visible neighbour. Keep it in layout
      // (so the track keeps its geometry) but drop it from paint as soon as it is offstage.
      for (let index = 0; index < track.children.length; index++) {
        const child = track.children[index] as HTMLElement
        child.style.visibility = value >= 1 - index || value <= -index - 1 ? 'hidden' : ''
      }
    }
    apply(pageProgress.get())
    return pageProgress.on('change', apply)
  }, [pageProgress, splitLandscape])

  useEffect(() => {
    if (splitLandscape) {
      pageProgress.stop()
      return
    }
    settlePage(-pageIndex)
    return () => pageProgress.stop()
  }, [pageIndex, present, motionMode, pageProgress, tokens.sheetSpring, splitLandscape])

  useEffect(() => {
    if (informationPage) setInformationVisited(true)
  }, [informationPage])

  useEffect(() => {
    if (!track && page !== 'overview') showPage('overview')
  }, [track, page, showPage])

  // Ambient dim: fade surrounding chrome after 4.5s idle in lyrics view.
  useEffect(() => {
    const active = present && lyricsPage && !mvMode && !splitLandscape && motionMode !== 'off'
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
    return () => {
      window.clearTimeout(timer)
      node.removeEventListener('pointerdown', wake, options)
    }
  }, [present, lyricsPage, mvMode, splitLandscape, motionMode])

  // Landscape idle focus mode: after 5s without interaction, hide non-essential chrome,
  // enlarge the album cover into the freed space, and glide the timeline down above the 3 controls.
  useEffect(() => {
    const active = present && splitLandscape && !mvMode
    if (!active) {
      setLandscapeIdle(false)
      return
    }
    const node = player.current
    if (!node) return
    let timer = window.setTimeout(() => setLandscapeIdle(true), 5000)
    const wake = () => {
      setLandscapeIdle(false)
      window.clearTimeout(timer)
      timer = window.setTimeout(() => setLandscapeIdle(true), 5000)
    }
    const options: AddEventListenerOptions = { capture: true, passive: true }
    node.addEventListener('pointerdown', wake, options)
    node.addEventListener('wheel', wake, options)
    node.addEventListener('keydown', wake, options)
    return () => {
      window.clearTimeout(timer)
      node.removeEventListener('pointerdown', wake, options)
      node.removeEventListener('wheel', wake, options)
      node.removeEventListener('keydown', wake, options)
    }
  }, [present, splitLandscape, mvMode])

  // Horizontal cover / lyrics / song information pager using the L1 GestureArena.
  // Vertical drag-to-dismiss is owned by the parent DismissibleSheetSurface on a single MotionValue.
  useGesture({
    ownerId: 'mobile-player-flip',
    target: player,
    enabled: present && !mvMode && !splitLandscape,
    axis: 'x',
    thresholds: { axisSlop: 6, axisRatio: 1 },
    ignoreSelector:
      '[data-swipe-ignore], input, textarea, button, a, [role="slider"], [role="button"], .mobile-fullscreen-header-slot, .mobile-fullscreen-controls, .mobile-timeline-slot, .mobile-lyric-controls',
    onStart: () => {
      pageProgress.stop()
      dragOrigin.current = pageProgress.get()
    },
    onMove: ({ dx }) => {
      const width = Math.max(1, trackRef.current?.clientWidth ?? 0)
      const next = dragOrigin.current + dx / width
      pageProgress.set(Math.max(-maxPage, Math.min(0, next)))
    },
    onEnd: ({ dx, velocity, cancelled }) => {
      const committed =
        !cancelled &&
        (Math.abs(dx) >= PAGE_SWIPE_DISTANCE ||
          (Math.abs(dx) >= PAGE_FLING_DISTANCE && Math.abs(velocity) >= PAGE_SWIPE_VELOCITY))
      const currentIndex = PAGE_INDEX[page]
      const targetIndex = committed
        ? Math.min(maxPage, Math.max(0, currentIndex + (dx < 0 ? 1 : -1)))
        : currentIndex
      if (targetIndex !== currentIndex) {
        showPage(PAGE_ORDER[targetIndex])
        return
      }
      settlePage(-currentIndex)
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
      {track ? (
        <MobileSongMenuSheet
          track={track}
          loading={loading}
          onRefresh={onRefresh}
          mvLinked={mvLinked}
          mvBusy={mvBusy}
          onMvMenuOpen={onMvMenuOpen}
          onUnlinkMv={onUnlinkMv}
        />
      ) : (
        <ActionButton variant="ghost" size="icon-sm" aria-label="歌曲菜单" disabled>
          <Ellipsis aria-hidden="true" />
        </ActionButton>
      )}
    </>
  )
  return (
    <div
      ref={player}
      className="mobile-fullscreen-player"
      data-mobile-view={page}
      data-landscape-split={splitLandscape ? 'true' : undefined}
      data-landscape-idle={splitLandscape ? (landscapeIdle ? 'true' : 'false') : undefined}
      data-lyrics-dimmed={lyricsDimmed ? 'true' : 'false'}
      data-mv-active={mvActive ? 'true' : undefined}
      data-mv-open={mvOpen ? 'true' : undefined}
    >
      {mvActive && mvStage ? mvStage : background}
      <div className="mobile-fullscreen-header-slot">
        {!mvMode && !splitLandscape && (
          <DotNav
            compact
            className="mobile-fullscreen-dots"
            ariaLabel="封面、歌词与歌曲信息"
            activeIndex={pageIndex}
            items={[
              { key: 'cover', label: '封面' },
              { key: 'lyrics', label: '歌词', disabled: !track },
              { key: 'information', label: '歌曲信息', disabled: !track }
            ]}
            onSelect={(index) => {
              if (!track && index > 0) return
              showPage(PAGE_ORDER[index] ?? 'overview')
            }}
          />
        )}
        {lyricsPage && !splitLandscape ? (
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
        ) : informationPage && !splitLandscape ? (
          <header className="mobile-fullscreen-header">
            <ActionButton variant="ghost" size="icon-lg" aria-label="返回音乐" onClick={onClose}>
              <ChevronDown aria-hidden="true" />
            </ActionButton>
            <div className="mobile-header-identity">
              <h1 className="truncate font-semibold">歌曲信息</h1>
              <p className="truncate text-sm text-muted-foreground">
                {track?.title ?? '选择一首喜欢的音乐'}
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
          <div ref={trackRef} className="mobile-fullscreen-track">
            <div
              className="mobile-fullscreen-page"
              aria-hidden={page !== 'overview' && !splitLandscape}
              inert={page !== 'overview' && !splitLandscape}
            >
              <div className="mobile-fullscreen-artwork" aria-hidden="true">
                <Cover
                  cover={track?.cover}
                  size="original"
                  loading="eager"
                  priority="high"
                  className="mobile-fullscreen-cover rounded-xl"
                />
              </div>
            </div>
            <div
              className="mobile-fullscreen-page mobile-fullscreen-lyrics now-playing-lyrics"
              data-active={lyricsShown}
              aria-hidden={!lyricsShown}
              inert={!lyricsShown}
            >
              {renderLyrics(present)}
            </div>
            <div
              key={track?.key}
              className="mobile-fullscreen-page mobile-fullscreen-information"
              aria-hidden={!informationPage || splitLandscape}
              inert={!informationPage || splitLandscape}
            >
              {(informationVisited || informationPage) && <NowPlayingInformation track={track} />}
            </div>
          </div>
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
            data-active={identityShown}
            aria-hidden={!identityShown}
            inert={!identityShown}
          >
            <div className="min-w-0 flex-1">
              <h1 className="truncate text-xl font-semibold tracking-tight">
                {track?.title ?? '让音乐开始'}
              </h1>
              <p className="mt-1 truncate text-muted-foreground">
                {track ? <TrackArtists track={track} /> : '选择一首喜欢的音乐'}
              </p>
            </div>
            <div className="mobile-cover-actions">{trackActions}</div>
          </div>
          <div className="mobile-fullscreen-controls now-playing-controls">
            <div className="mobile-timeline-slot">
              {lyricsShown && !mvActive && (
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
