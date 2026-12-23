import { Pause, Play } from 'lucide-react'
import { AnimatePresence, motion } from 'motion/react'
import { useRef } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { FloatingChromeSurface, shouldCommitGesture, useGesture, useMotionPolicy } from '@/motion'
import { adjacentIndex, nativeCall, statusLabels, usePlayer, useProgress } from '@/lib/player'
import { ActionButton } from '@/components/music/action-button'
import { Cover } from '@/components/music/cover'
import { trackDisplayTitle } from '@/components/music/track-title'
import { PlaybackNotice, type PlaybackNoticeMessage } from '@/features/playback/bar/playback-notice'

const RING_RADIUS = 17
const RING_CIRCUMFERENCE = 2 * Math.PI * RING_RADIUS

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
  const tapScale = tokens.tapScale
  const trackSwipeRef = useRef<HTMLButtonElement | null>(null)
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
  const canNext = adjacentIndex(state, 'next') !== null
  const canPrevious = adjacentIndex(state, 'previous') !== null
  const action = (value: string) =>
    void nativeCall('player_action', { action: value }).catch(onError)
  useGesture({
    ownerId: 'mobile-playback-swipe',
    target: trackSwipeRef,
    enabled: !hidden && !!track && isTauri() && (canNext || canPrevious),
    axis: 'x',
    ignoreSelector: '[data-swipe-ignore]',
    onEnd: ({ dx, velocity, cancelled }) => {
      if (cancelled || !shouldCommitGesture(dx, velocity)) return
      if (dx < 0 && canNext) action('next')
      else if (dx > 0 && canPrevious) action('previous')
    }
  })
  return (
    <FloatingChromeSurface
      as="footer"
      className="persistent-playback"
      dataMobileExpanded
      ariaLabel="播放控制"
      visible={!hidden}
      centerX
      offsetY={navVisible ? -56 : 0}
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
          <AnimatePresence mode="wait" initial={false}>
            <motion.span
              key={track?.key ?? 'empty'}
              className="flex min-w-0 flex-1 items-center gap-2.5"
              initial={motionMode === 'off' ? false : { opacity: 0, y: 4 }}
              animate={{ opacity: 1, y: 0 }}
              exit={motionMode === 'off' ? undefined : { opacity: 0, y: -4 }}
              transition={{ duration: motionMode === 'off' ? 0 : 0.16 }}
            >
              <Cover
                size="small"
                loading="eager"
                priority="high"
                cover={track?.cover}
                className="mobile-playback-cover shrink-0"
              />
              <span className="mobile-playback-title">
                {title}
                {track && <span className="mobile-playback-artist"> - {track.artist}</span>}
              </span>
            </motion.span>
          </AnimatePresence>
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
