import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type PointerEvent
} from 'react'
import { AnimatePresence, motion } from 'motion/react'
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { reportCaughtError } from '@/lib/diagnostics'
import { useMotionPolicy } from '@/motion'
import {
  currentPosition,
  formatTime,
  getProgress,
  nativeCall,
  usePlayer,
  useProgress
} from '@/lib/player'
import { findLyricTextAt, mediaLyricLines } from '@/features/lyrics/media-lyric-lines'
import { usePlaybackLyricsSnapshot } from '@/features/lyrics/use-lyrics-playback'
import {
  WAVEFORM_DEBOUNCE_MS,
  barCountForWidth,
  clampTooltipCenter,
  interpolateBarHeight,
  resamplePeaks,
  waveformAnimationDone,
  type WaveformResult
} from '@/features/playback/controls/waveform-state'

const BAR_WIDTH = 2.5
const BAR_GAP = 2.5
const BASE_BAR_HEIGHT = 3
const LYRIC_INTERLUDE_GAP_MS = 3000
const LYRIC_SWITCH_DEBOUNCE_MS = 60

type AnimationState = {
  mode: 'idle' | 'collapse' | 'grow'
  startedAt: number
  from: number[]
  to: number[]
}

function prefersReducedMotion(): boolean {
  return (
    typeof window !== 'undefined' && window.matchMedia('(prefers-reduced-motion: reduce)').matches
  )
}

export function WaveformTimeline({
  onError,
  active = true
}: {
  onError: (error: unknown) => void
  active?: boolean
}) {
  const player = usePlayer('index', 'queue', 'actualQuality')
  const track = player.index === null ? undefined : player.queue[player.index]
  const trackKey = track?.key ?? null
  const actualQuality = player.actualQuality ?? undefined

  const progress = useProgress(active)
  const { mode: motionMode } = useMotionPolicy()
  const reduced = motionMode === 'off'
  const playbackLyrics = usePlaybackLyricsSnapshot()
  const hoverLines = useMemo(
    () => (playbackLyrics ? mediaLyricLines(playbackLyrics.lines) : []),
    [playbackLyrics?.lines]
  )
  const lyricsOffsetMs = playbackLyrics?.offsetMs ?? 0
  const [drag, setDrag] = useState<number | null>(null)
  const [hover, setHover] = useState<number | null>(null)
  const [focused, setFocused] = useState(false)
  const [clock, setClock] = useState(currentPosition())
  const [lyricDisplay, setLyricDisplay] = useState<{
    trackKey: string | null
    text: string
  } | null>(null)

  const durationMs = Math.max(0, progress.durationMs)
  const position = Math.min(drag ?? clock, Math.max(1, durationMs))
  const disabled =
    !isTauri() || !durationMs || ['stopped', 'error', 'loading'].includes(progress.status)

  const containerRef = useRef<HTMLDivElement>(null)
  const canvasRef = useRef<HTMLCanvasElement>(null)
  const tooltipRef = useRef<HTMLSpanElement>(null)
  const rawPeaksRef = useRef<number[]>([])
  const barCountRef = useRef(0)
  const widthRef = useRef(0)
  const heightRef = useRef(0)
  const currentHeightsRef = useRef<number[]>([])
  const animRef = useRef<AnimationState>({ mode: 'idle', startedAt: 0, from: [], to: [] })
  const phaseRef = useRef<'idle' | 'debouncing' | 'loading' | 'ready'>('idle')
  const readyKeyRef = useRef<string | null>(null)
  const activeKeyRef = useRef<string | null>(trackKey)
  const requestIdRef = useRef(0)
  const colorRef = useRef('#ffffff')
  const dragRef = useRef<number | null>(null)
  const hoverRef = useRef<number | null>(null)
  const displayedSecondRef = useRef(-1)
  const drawLoopRef = useRef<() => void>(() => {})
  const rafRef = useRef(0)
  const durationRef = useRef(durationMs)
  const revisionRef = useRef(progress.revision)

  dragRef.current = drag
  hoverRef.current = hover
  activeKeyRef.current = trackKey
  durationRef.current = durationMs
  revisionRef.current = progress.revision

  const readThemeColor = useCallback(() => {
    const node = containerRef.current
    if (!node) return
    const color = getComputedStyle(node).color
    if (color) colorRef.current = color
  }, [])

  const scheduleDraw = useCallback(() => {
    if (rafRef.current) return
    if (document.visibilityState === 'hidden') return
    rafRef.current = requestAnimationFrame(() => {
      rafRef.current = 0
      drawLoopRef.current()
    })
  }, [])

  const drawFrame = useCallback(() => {
    const canvas = canvasRef.current
    const width = widthRef.current
    const height = heightRef.current
    if (!canvas || width <= 0 || height <= 0) return
    const ctx = canvas.getContext('2d')
    if (!ctx) return

    const now = performance.now()
    const live = getProgress()
    const pos =
      dragRef.current !== null
        ? dragRef.current
        : live.revision === revisionRef.current
          ? currentPosition(now)
          : 0
    const dur = Math.max(1, durationRef.current)
    const progressRatio = durationRef.current > 0 ? Math.max(0, Math.min(1, pos / dur)) : 0
    const barCount = barCountRef.current
    if (barCount <= 0) return

    const anim = animRef.current
    const elapsed = now - anim.startedAt
    const reduced = prefersReducedMotion()
    let keepAnimating = false

    const heights = new Array<number>(barCount)
    if (anim.mode === 'idle' || reduced) {
      const source = anim.mode === 'idle' ? currentHeightsRef.current : anim.to
      for (let i = 0; i < barCount; i += 1) {
        heights[i] = source[i] ?? 0
      }
      if (anim.mode !== 'idle') {
        anim.mode = 'idle'
        currentHeightsRef.current = heights.slice()
      }
    } else {
      for (let i = 0; i < barCount; i += 1) {
        const from = anim.from[i] ?? 0
        const to = anim.to[i] ?? 0
        heights[i] = interpolateBarHeight(from, to, elapsed, i, barCount, anim.mode)
      }
      currentHeightsRef.current = heights
      if (waveformAnimationDone(elapsed, anim.mode)) {
        anim.mode = 'idle'
        currentHeightsRef.current = anim.to.slice()
      } else {
        keepAnimating = true
      }
    }

    const pulse =
      !reduced && phaseRef.current === 'loading'
        ? 0.5 + 0.5 * Math.sin((now / 260) % (Math.PI * 2))
        : 0
    if (!reduced && phaseRef.current === 'loading') {
      keepAnimating = true
    }

    const totalBarsWidth = barCount * BAR_WIDTH + (barCount - 1) * BAR_GAP
    const startX = Math.max(0, (width - totalBarsWidth) / 2)
    const maxBarHeight = Math.max(BASE_BAR_HEIGHT, height - 4)
    const centerY = height / 2
    const splitX = startX + progressRatio * totalBarsWidth
    const hoverRatio =
      hoverRef.current !== null && durationRef.current > 0
        ? Math.max(0, Math.min(1, hoverRef.current / dur))
        : null
    const hoverX = hoverRatio !== null ? startX + hoverRatio * totalBarsWidth : null

    ctx.clearRect(0, 0, width, height)
    ctx.fillStyle = colorRef.current

    const buildBarsPath = () => {
      const path = new Path2D()
      for (let i = 0; i < barCount; i += 1) {
        const x = startX + i * (BAR_WIDTH + BAR_GAP)
        const normalized = Math.max(0, Math.min(1.06, heights[i] ?? 0))
        const loadingLift =
          phaseRef.current === 'loading' && !reduced
            ? (0.5 + 0.5 * Math.sin(now / 240 - i * 0.22)) * 2.5
            : 0
        const barHeight = Math.max(
          BASE_BAR_HEIGHT,
          BASE_BAR_HEIGHT + normalized * (maxBarHeight - BASE_BAR_HEIGHT) + loadingLift
        )
        const y = centerY - barHeight / 2
        path.roundRect(x, y, BAR_WIDTH, barHeight, BAR_WIDTH / 2)
      }
      return path
    }

    const barsPath = buildBarsPath()
    const unplayedAlpha = phaseRef.current === 'loading' ? 0.22 + pulse * 0.1 : 0.24
    const clampedSplitX = Math.max(0, Math.min(width, splitX))

    // Unplayed region (right of splitX), split again if hovering ahead of playback.
    if (hoverX !== null && hoverX > clampedSplitX) {
      const clampedHoverX = Math.max(clampedSplitX, Math.min(width, hoverX))
      if (clampedHoverX > clampedSplitX) {
        ctx.save()
        ctx.beginPath()
        ctx.rect(clampedSplitX, 0, clampedHoverX - clampedSplitX, height)
        ctx.clip()
        ctx.globalAlpha = 0.52
        ctx.fill(barsPath)
        ctx.restore()
      }
      if (clampedHoverX < width) {
        ctx.save()
        ctx.beginPath()
        ctx.rect(clampedHoverX, 0, width - clampedHoverX, height)
        ctx.clip()
        ctx.globalAlpha = unplayedAlpha
        ctx.fill(barsPath)
        ctx.restore()
      }
    } else if (clampedSplitX < width) {
      ctx.save()
      ctx.beginPath()
      ctx.rect(clampedSplitX, 0, width - clampedSplitX, height)
      ctx.clip()
      ctx.globalAlpha = unplayedAlpha
      ctx.fill(barsPath)
      ctx.restore()
    }

    // Played region (sub-pixel smooth sweep across every bar).
    if (clampedSplitX > 0) {
      ctx.save()
      ctx.beginPath()
      ctx.rect(0, 0, clampedSplitX, height)
      ctx.clip()
      ctx.globalAlpha = 0.94
      ctx.fill(barsPath)
      ctx.restore()
    }
    ctx.globalAlpha = 1

    const indicatorX =
      dragRef.current !== null
        ? Math.max(1, Math.min(width - 1, clampedSplitX))
        : hoverX !== null
          ? Math.max(1, Math.min(width - 1, hoverX))
          : null
    if (indicatorX !== null) {
      ctx.save()
      ctx.fillStyle = '#ffffff'
      ctx.shadowColor = 'rgba(0, 0, 0, 0.42)'
      ctx.shadowBlur = 4
      ctx.beginPath()
      ctx.roundRect(indicatorX - 1, 2, 2, Math.max(4, height - 4), 1)
      ctx.fill()
      ctx.restore()
    }

    const displaySecond = Math.floor(pos / 1000)
    if (dragRef.current === null && displaySecond !== displayedSecondRef.current) {
      displayedSecondRef.current = displaySecond
      setClock(pos)
    }
    if (dragRef.current === null && live.status === 'playing' && now - live.receivedAt < 500) {
      keepAnimating = true
    }
    if (keepAnimating && active && document.visibilityState !== 'hidden') {
      scheduleDraw()
    }
  }, [active, scheduleDraw])

  drawLoopRef.current = drawFrame

  const startTransition = useCallback(
    (mode: 'collapse' | 'grow', targetPeaks: number[]) => {
      const count = barCountRef.current
      if (count <= 0) {
        rawPeaksRef.current = targetPeaks
        return
      }
      rawPeaksRef.current = targetPeaks
      const to = resamplePeaks(targetPeaks, count)
      const from =
        currentHeightsRef.current.length === count
          ? currentHeightsRef.current.slice()
          : new Array<number>(count).fill(0)
      if (prefersReducedMotion()) {
        currentHeightsRef.current = to
        animRef.current = { mode: 'idle', startedAt: 0, from: to, to }
      } else {
        animRef.current = {
          mode,
          startedAt: performance.now(),
          from,
          to
        }
      }
      scheduleDraw()
    },
    [scheduleDraw]
  )

  const fetchWaveforms = useCallback(
    (key: string, quality: string | undefined) => {
      if (!isTauri()) {
        phaseRef.current = 'idle'
        return
      }
      const reqId = ++requestIdRef.current
      phaseRef.current = 'loading'
      scheduleDraw()
      void nativeCall<WaveformResult>('waveform_peaks', { key, quality })
        .then((result) => {
          if (requestIdRef.current !== reqId || activeKeyRef.current !== key) return
          if (result.status === 'ready' && result.peaks.length > 0) {
            phaseRef.current = 'ready'
            readyKeyRef.current = key
            startTransition('grow', result.peaks)
          } else {
            phaseRef.current = 'idle'
            readyKeyRef.current = null
            startTransition('collapse', [])
          }
        })
        .catch((error) => {
          if (requestIdRef.current !== reqId || activeKeyRef.current !== key) return
          reportCaughtError('playback.waveform.fetch', error)
          phaseRef.current = 'idle'
          readyKeyRef.current = null
          startTransition('collapse', [])
        })
    },
    [scheduleDraw, startTransition]
  )

  // Track changes collapse immediately, then debounce peak extraction by 500ms.
  useEffect(() => {
    readyKeyRef.current = null
    requestIdRef.current += 1
    if (!trackKey || !isTauri()) {
      phaseRef.current = 'idle'
      startTransition('collapse', [])
      return
    }
    phaseRef.current = 'debouncing'
    startTransition('collapse', [])
    const timer = window.setTimeout(() => {
      if (activeKeyRef.current !== trackKey) return
      fetchWaveforms(trackKey, actualQuality)
    }, WAVEFORM_DEBOUNCE_MS)
    return () => {
      window.clearTimeout(timer)
    }
  }, [trackKey, actualQuality, fetchWaveforms, startTransition])

  // Automatically grow peaks when background song caching finishes for the current track.
  useEffect(() => {
    if (!isTauri() || !trackKey) return
    let disposed = false
    let unlisten: (() => void) | undefined
    void listen<string>('song-cache-entry-ready', (event) => {
      if (disposed) return
      if (event.payload !== activeKeyRef.current) return
      if (readyKeyRef.current === event.payload) return
      if (phaseRef.current === 'debouncing' || phaseRef.current === 'loading') return
      fetchWaveforms(event.payload, actualQuality)
    })
      .then((fn) => {
        if (disposed) fn()
        else unlisten = fn
      })
      .catch((error) => {
        reportCaughtError('playback.waveform.listen_cache_ready', error)
      })
    return () => {
      disposed = true
      unlisten?.()
    }
  }, [trackKey, actualQuality, fetchWaveforms])

  // Keep canvas size synced to container and theme foreground color.
  useEffect(() => {
    const container = containerRef.current
    const canvas = canvasRef.current
    if (!container || !canvas) return

    readThemeColor()
    const resize = () => {
      const rect = container.getBoundingClientRect()
      const width = Math.max(0, Math.floor(rect.width))
      const height = Math.max(0, Math.floor(rect.height))
      const dpr = Math.min(window.devicePixelRatio || 1, 2)
      widthRef.current = width
      heightRef.current = height
      canvas.width = Math.max(1, Math.floor(width * dpr))
      canvas.height = Math.max(1, Math.floor(height * dpr))
      const ctx = canvas.getContext('2d')
      ctx?.setTransform(dpr, 0, 0, dpr, 0, 0)

      const nextCount = barCountForWidth(width, BAR_WIDTH, BAR_GAP)
      barCountRef.current = nextCount
      if (nextCount > 0) {
        const resampled = resamplePeaks(rawPeaksRef.current, nextCount)
        currentHeightsRef.current = resampled
        if (animRef.current.mode !== 'idle') {
          animRef.current.to = resampled
          animRef.current.from = new Array<number>(nextCount).fill(0)
        }
      }
      scheduleDraw()
    }

    resize()
    const ro = new ResizeObserver(resize)
    ro.observe(container)
    const mo = new MutationObserver(() => {
      readThemeColor()
      scheduleDraw()
    })
    mo.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ['class', 'style', 'data-theme']
    })
    return () => {
      ro.disconnect()
      mo.disconnect()
    }
  }, [readThemeColor, scheduleDraw])

  // Redraw when playback state / progress / visibility changes.
  useEffect(() => {
    if (!active) return
    const nextPos = currentPosition()
    displayedSecondRef.current = Math.floor(nextPos / 1000)
    setClock(nextPos)
    scheduleDraw()
    const onVisibility = () => {
      if (document.visibilityState === 'visible') scheduleDraw()
    }
    document.addEventListener('visibilitychange', onVisibility)
    return () => {
      document.removeEventListener('visibilitychange', onVisibility)
      if (rafRef.current) {
        cancelAnimationFrame(rafRef.current)
        rafRef.current = 0
      }
    }
  }, [progress, drag, hover, active, scheduleDraw])

  function valueFromPointer(event: PointerEvent<HTMLDivElement>): number {
    const rect = event.currentTarget.getBoundingClientRect()
    if (rect.width <= 0 || durationMs <= 0) return 0
    const ratio = Math.max(0, Math.min(1, (event.clientX - rect.left) / rect.width))
    return Math.round(ratio * durationMs)
  }

  function commit(value: number) {
    const clamped = Math.max(0, Math.min(durationMs, value))
    void nativeCall('player_seek', { positionMs: clamped }).catch(onError)
    displayedSecondRef.current = Math.floor(clamped / 1000)
    setClock(clamped)
    setDrag(null)
    dragRef.current = null
    scheduleDraw()
  }

  function handlePointerDown(event: PointerEvent<HTMLDivElement>) {
    if (disabled || event.button !== 0) return
    event.currentTarget.setPointerCapture(event.pointerId)
    const next = valueFromPointer(event)
    setDrag(next)
    dragRef.current = next
    scheduleDraw()
  }

  function handlePointerMove(event: PointerEvent<HTMLDivElement>) {
    if (!durationMs) return
    const next = valueFromPointer(event)
    setHover(next)
    hoverRef.current = next
    if (dragRef.current !== null && !disabled) {
      setDrag(next)
      dragRef.current = next
    }
    scheduleDraw()
  }

  function handlePointerUp(event: PointerEvent<HTMLDivElement>) {
    if (dragRef.current === null) return
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId)
    }
    commit(valueFromPointer(event))
  }

  function handleKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (disabled) return
    const delta =
      event.key === 'ArrowLeft' || event.key === 'ArrowDown'
        ? -1000
        : event.key === 'ArrowRight' || event.key === 'ArrowUp'
          ? 1000
          : event.key === 'PageDown'
            ? -10_000
            : event.key === 'PageUp'
              ? 10_000
              : null
    if (delta === null && event.key !== 'Home' && event.key !== 'End') return
    event.preventDefault()
    const next =
      event.key === 'Home'
        ? 0
        : event.key === 'End'
          ? durationMs
          : Math.max(0, Math.min(durationMs, position + (delta ?? 0)))
    commit(next)
  }

  const tooltipValue = drag ?? hover ?? (focused ? position : null)
  const tooltipRatio =
    tooltipValue !== null && durationMs > 0
      ? Math.max(0, Math.min(100, (tooltipValue / durationMs) * 100))
      : 0
  const tooltipActive = tooltipValue !== null && durationMs > 0 && hoverLines.length > 0
  const rawTooltipLyric = tooltipActive
    ? findLyricTextAt(hoverLines, tooltipValue, lyricsOffsetMs, LYRIC_INTERLUDE_GAP_MS)
    : ''
  const displayedLyric =
    tooltipActive && lyricDisplay && lyricDisplay.trackKey === trackKey
      ? lyricDisplay.text
      : rawTooltipLyric
  const tooltipInterlude = tooltipActive && !displayedLyric

  useEffect(() => {
    if (!tooltipActive) {
      setLyricDisplay(null)
      return
    }
    if (!lyricDisplay || lyricDisplay.trackKey !== trackKey) {
      setLyricDisplay({ trackKey, text: rawTooltipLyric })
      return
    }
    if (lyricDisplay.text === rawTooltipLyric) return
    const timer = window.setTimeout(() => {
      setLyricDisplay({ trackKey, text: rawTooltipLyric })
    }, LYRIC_SWITCH_DEBOUNCE_MS)
    return () => window.clearTimeout(timer)
  }, [tooltipActive, trackKey, rawTooltipLyric, lyricDisplay])

  useLayoutEffect(() => {
    const el = tooltipRef.current
    if (!el || tooltipValue === null || durationMs <= 0) return
    const width = widthRef.current || containerRef.current?.getBoundingClientRect().width || 0
    const desiredX = (tooltipRatio / 100) * width
    el.style.left = `${clampTooltipCenter(desiredX, width, el.offsetWidth)}px`
  }, [tooltipValue, tooltipRatio, displayedLyric, tooltipActive, durationMs])

  return (
    <div className="waveform-timeline text-xs tabular-nums text-muted-foreground">
      <span className="waveform-time waveform-time-elapsed">{formatTime(position)}</span>
      <div
        ref={containerRef}
        className="waveform-track"
        role="slider"
        tabIndex={disabled ? -1 : 0}
        aria-label="播放进度"
        aria-valuemin={0}
        aria-valuemax={Math.max(1, durationMs)}
        aria-valuenow={Math.round(position)}
        aria-valuetext={`${formatTime(position)} / ${formatTime(durationMs)}`}
        aria-disabled={disabled}
        data-disabled={disabled ? '' : undefined}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={handlePointerUp}
        onPointerCancel={() => {
          setDrag(null)
          dragRef.current = null
          scheduleDraw()
        }}
        onPointerLeave={() => {
          setHover(null)
          hoverRef.current = null
          scheduleDraw()
        }}
        onFocus={() => setFocused(true)}
        onBlur={() => {
          setFocused(false)
          setDrag(null)
          dragRef.current = null
          scheduleDraw()
        }}
        onKeyDown={handleKeyDown}
      >
        <canvas ref={canvasRef} className="waveform-canvas" aria-hidden="true" />
        {tooltipValue !== null && durationMs > 0 && (
          <span
            ref={tooltipRef}
            className={
              tooltipActive
                ? 'timeline-tooltip timeline-tooltip-lyric'
                : 'timeline-tooltip glass-surface'
            }
            aria-hidden="true"
          >
            {tooltipActive ? (
              <>
                <motion.span
                  className="timeline-tooltip-surface glass-surface"
                  aria-hidden="true"
                  layout={reduced ? false : 'size'}
                  style={{ borderRadius: 11 }}
                  transition={{ layout: { duration: 0.18, ease: [0.22, 1, 0.36, 1] } }}
                />
                <span className="timeline-tooltip-content">
                  <span className="timeline-tooltip-lyric-slot">
                    <AnimatePresence mode="popLayout" initial={false}>
                      <motion.span
                        key={tooltipInterlude ? '__interlude__' : displayedLyric}
                        className={
                          tooltipInterlude
                            ? 'timeline-tooltip-text timeline-tooltip-interlude'
                            : 'timeline-tooltip-text'
                        }
                        initial={reduced ? false : { opacity: 0, y: 4 }}
                        animate={{ opacity: 1, y: 0 }}
                        exit={reduced ? undefined : { opacity: 0, y: -4 }}
                        transition={{ duration: 0.14, ease: [0.22, 1, 0.36, 1] }}
                      >
                        {displayedLyric || '间奏'}
                      </motion.span>
                    </AnimatePresence>
                  </span>
                  <span className="timeline-tooltip-time">{formatTime(tooltipValue)}</span>
                </span>
              </>
            ) : (
              formatTime(tooltipValue)
            )}
          </span>
        )}
      </div>
      <span className="waveform-time waveform-time-duration">{formatTime(durationMs)}</span>
    </div>
  )
}
