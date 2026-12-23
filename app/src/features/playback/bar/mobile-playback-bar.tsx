import { Pause, Play } from 'lucide-react'
import { AnimatePresence, animate, motion, useMotionValue } from 'motion/react'
import { useLayoutEffect, useRef } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { FloatingChromeSurface, shouldCommitGesture, useGesture, useMotionPolicy } from '@/motion'
import { useAndroidViewportState } from '@/lib/android-viewport'
import {
  adjacentIndex,
  nativeCall,
  statusLabels,
  usePlayer,
  useProgress,
  type Track
} from '@/lib/player'
import { ActionButton } from '@/components/music/action-button'
import { Cover } from '@/components/music/cover'
import { trackDisplayTitle } from '@/components/music/track-title'
import { PlaybackNotice, type PlaybackNoticeMessage } from '@/features/playback/bar/playback-notice'

const RING_RADIUS = 17
const RING_CIRCUMFERENCE = 2 * Math.PI * RING_RADIUS

type PlaybackSlide = {
  title: string
  artist?: string
  cover?: Track['cover']
}

function QueueIcon() {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2.2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M3 4.5v6l5.5-3z" fill="currentColor" stroke="none" />
      <path d="M12 5h9" />
      <path d="M12 12.5h9" />
      <path d="M3 19.5h18" />
    </svg>
  )
}

function MobilePlaybackToggle({
  playing,
  disabled,
  onToggle
}: {
  playing: boolean
  disabled: boolean
  onToggle: () => void
}) {
  const { mode: motionMode, tokens } = useMotionPolicy()
  const tapScale = tokens.tapScale
  const progress = useProgress()
  const ratio = progress.durationMs > 0 ? Math.min(1, progress.positionMs / progress.durationMs) : 0
  const dashOffset = RING_CIRCUMFERENCE * (1 - ratio)
  return (
    <motion.button
      type="button"
      className="mobile-playback-toggle"
      aria-label={playing ? '暂停' : '播放'}
      disabled={disabled}
      onClick={onToggle}
      whileTap={disabled || tapScale === undefined ? undefined : { scale: tapScale }}
    >
      <svg className="mobile-playback-progress" viewBox="0 0 36 36" aria-hidden="true">
        <circle cx="18" cy="18" r={RING_RADIUS} className="mobile-playback-progress-track" />
        <circle
          cx="18"
          cy="18"
          r={RING_RADIUS}
          className="mobile-playback-progress-value"
          strokeDasharray={RING_CIRCUMFERENCE}
          strokeDashoffset={dashOffset}
        />
      </svg>
      <AnimatePresence mode="wait" initial={false}>
        <motion.span
          key={playing ? 'pause' : 'play'}
          className="inline-flex items-center justify-center"
          initial={motionMode === 'off' ? false : { opacity: 0, scale: 0.72 }}
          animate={{ opacity: 1, scale: 1 }}
          exit={motionMode === 'off' ? undefined : { opacity: 0, scale: 0.72 }}
          transition={{ duration: motionMode === 'off' ? 0 : 0.14 }}
        >
          {playing ? (
            <Pause className="size-4 fill-current" aria-hidden="true" />
          ) : (
            <Play className="size-4 fill-current" aria-hidden="true" />
          )}
        </motion.span>
      </AnimatePresence>
    </motion.button>
  )
}

export function MobilePlaybackBar({
  onLyrics,
  onQueue,
  onError,
  notice,
  navVisible = true,
  hidden = false
}: {
  notice?: PlaybackNoticeMessage
  navVisible?: boolean
  hidden?: boolean
  onLyrics: () => void
  onQueue: () => void
  onError: (error: unknown) => void
}) {
  const { mode: motionMode, tokens } = useMotionPolicy()
  const { orientation, keyboardOpen, landscapeCompact } = useAndroidViewportState()
  const railMode = orientation === 'landscape' && landscapeCompact
  const tapScale = tokens.tapScale
  const trackSwipeRef = useRef<HTMLButtonElement | null>(null)
  const viewportRef = useRef<HTMLSpanElement | null>(null)
  const pagesRef = useRef<HTMLSpanElement | null>(null)
  const progress = useMotionValue(-1)
  const dragOrigin = useRef(-1)
  const pendingSwitch = useRef(false)
  const state = usePlayer(
    'actualQuality',
    'index',
    'queue',
    'status',
    'repeatMode',
    'shuffle',
    'shuffleOrder'
  )
  const track = state.index === null ? undefined : state.queue[state.index]
  const playing = ['playing', 'buffering', 'loading'].includes(state.status)
  const title = track ? trackDisplayTitle(track) : '选择一首音乐'
  const label = track ? `${title} - ${track.artist}` : title
  const nextIndex = adjacentIndex(state, 'next')
  const previousIndex = adjacentIndex(state, 'previous')
  const nextTrack =
    nextIndex !== null && nextIndex !== state.index ? state.queue[nextIndex] : undefined
  const previousTrack =
    previousIndex !== null && previousIndex !== state.index ? state.queue[previousIndex] : undefined
  const canNext = !!nextTrack
  const canPrevious = !!previousTrack
  const currentKey = `${state.index ?? 'none'}:${track?.key ?? ''}`
  const slides: (PlaybackSlide | null)[] = [
    previousTrack
      ? {
          title: trackDisplayTitle(previousTrack),
          artist: previousTrack.artist,
          cover: previousTrack.cover
        }
      : null,
    { title, artist: track?.artist, cover: track?.cover },
    nextTrack
      ? {
          title: trackDisplayTitle(nextTrack),
          artist: nextTrack.artist,
          cover: nextTrack.cover
        }
      : null
  ]
  const slideTransition =
    tokens.islandSpring.type === 'spring'
      ? {
          type: 'spring' as const,
          stiffness: tokens.islandSpring.stiffness,
          damping: tokens.islandSpring.damping,
          mass: tokens.islandSpring.mass
        }
      : {
          type: 'tween' as const,
          duration: tokens.islandSpring.duration,
          ease: tokens.islandSpring.ease
        }
  const settle = (target: number, onComplete?: () => void) => {
    progress.stop()
    if (motionMode === 'off') {
      progress.set(target)
      onComplete?.()
      return
    }
    animate(progress, target, {
      ...slideTransition,
      onComplete: () => onComplete?.()
    })
  }
  const action = (value: string) =>
    void nativeCall('player_action', { action: value }).catch(onError)
  const switchTrack = (direction: 'next' | 'previous') => {
    void nativeCall('player_action', { action: direction }).catch((cause) => {
      onError(cause)
      pendingSwitch.current = false
      settle(-1)
    })
  }
  useLayoutEffect(() => {
    const apply = (value: number) => {
      if (pagesRef.current) {
        pagesRef.current.style.transform = `translate3d(${value * 100}%, 0, 0)`
      }
    }
    apply(progress.get())
    return progress.on('change', apply)
  }, [progress])
  useLayoutEffect(() => {
    progress.stop()
    pendingSwitch.current = false
    progress.set(-1)
  }, [currentKey, progress])
  useGesture({
    ownerId: 'mobile-playback-swipe',
    target: trackSwipeRef,
    enabled: !hidden && !!track && isTauri() && (canNext || canPrevious),
    axis: 'x',
    ignoreSelector: '[data-swipe-ignore]',
    onStart: () => {
      if (pendingSwitch.current) return false
      progress.stop()
      dragOrigin.current = progress.get()
    },
    onMove: ({ dx }) => {
      const width = Math.max(1, viewportRef.current?.clientWidth ?? 0)
      const raw = dragOrigin.current + dx / width
      const min = canNext ? -2 : -1
      const max = canPrevious ? 0 : -1
      const damped =
        raw < min
          ? Math.max(min - 0.2, min + (raw - min) * 0.25)
          : raw > max
            ? Math.min(max + 0.2, max + (raw - max) * 0.25)
            : raw
      progress.set(damped)
    },
    onEnd: ({ dx, velocity, cancelled }) => {
      if (cancelled || pendingSwitch.current || !shouldCommitGesture(dx, velocity)) {
        settle(-1)
        return
      }
      if (dx < 0 && canNext) {
        pendingSwitch.current = true
        settle(-2, () => switchTrack('next'))
        return
      }
      if (dx > 0 && canPrevious) {
        pendingSwitch.current = true
        settle(0, () => switchTrack('previous'))
        return
      }
      settle(-1)
    }
  })
  return (
    <FloatingChromeSurface
      as="footer"
      className="persistent-playback"
      dataMobileExpanded
      ariaLabel="播放控制"
      visible={!hidden && !keyboardOpen}
      centerX
      offsetY={!railMode && navVisible ? -56 : 0}
      hiddenY={24}
      hiddenScale={0.94}
      style={{ left: '50%' }}
    >
      <PlaybackNotice notice={notice} />
      <div className="persistent-playback-surface mobile-playback-surface">
        <div className="capsule-glass glass-surface" aria-hidden="true" />
        <motion.button
          ref={trackSwipeRef}
          type="button"
          className="mobile-playback-track"
          aria-label="打开正在播放"
          title={label}
          onClick={onLyrics}
          whileTap={tapScale === undefined ? undefined : { scale: tapScale }}
        >
          <span ref={viewportRef} className="mobile-playback-viewport">
            <span ref={pagesRef} className="mobile-playback-pages">
              {slides.map((slide, index) => (
                <span key={index} className="mobile-playback-slide" aria-hidden={index !== 1}>
                  {slide && (
                    <>
                      <Cover
                        size="small"
                        loading="eager"
                        priority="high"
                        cover={slide.cover}
                        className="mobile-playback-cover shrink-0"
                      />
                      <span className="mobile-playback-title">
                        {slide.title}
                        {slide.artist && (
                          <span className="mobile-playback-artist"> - {slide.artist}</span>
                        )}
                      </span>
                    </>
                  )}
                </span>
              ))}
            </span>
          </span>
        </motion.button>
        <MobilePlaybackToggle
          playing={playing}
          disabled={!track || !isTauri()}
          onToggle={() => action('toggle')}
        />
        <ActionButton
          variant="ghost"
          className="mobile-playback-queue"
          aria-label="打开播放队列"
          disabled={!isTauri()}
          onClick={onQueue}
        >
          <QueueIcon />
        </ActionButton>
        <span className="sr-only">
          {statusLabels[state.status]}
          {state.actualQuality && ` · 实际音质 ${state.actualQuality}`}
        </span>
      </div>
    </FloatingChromeSurface>
  )
}
