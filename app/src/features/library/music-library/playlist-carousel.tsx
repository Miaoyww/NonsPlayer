import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { Play } from 'lucide-react'
import { AggregateCover } from '@/features/aggregate/aggregate-cover'
import {
  aggregateCollection,
  useAggregateReplacement
} from '@/features/aggregate/aggregate-library'
import { CollectionContextMenu } from '@/features/library/collection/collection-actions'
import { ActionButton } from '@/components/music/action-button'
import { Cover } from '@/components/music/cover'
import type { MusicCollection } from '@/features/workspace/music-navigation'
import { useMotionPolicy } from '@/motion'
import { cn } from '@/lib/utils'

const VISIBLE_RADIUS = 4
const TICKS_PER_ITEM = 3
const TICK_SPACING = 12
const DRAG_THRESHOLD = 6
const RULER_BASE_HEIGHT = 28
const ORIGINAL_RULER_WIDTH = 490
const BASE_RULER_WIDTH = 540
const MAX_RULER_WIDTH = Math.round(BASE_RULER_WIDTH * 1.5)
const RULER_WIDTH_RATIO = 0.42
const BASE_BELL_VARIANCE = 22
const MAX_RULER_TICK_RADIUS = Math.ceil(MAX_RULER_WIDTH / 2 / TICK_SPACING)
const MIN_CARD_SIZE = 152
const BASE_MAX_CARD_SIZE = 248
const MAX_CARD_SIZE = Math.round(BASE_MAX_CARD_SIZE * 1.2)
const CARD_WIDTH_RATIO = 0.185
// 与 library-2.css 中 .playlist-carousel-stage 的 height 计算保持一致
const STAGE_HEIGHT_SCALE = 1.28
const STAGE_HEIGHT_OFFSET = 68

// 近似临界阻尼弹簧参数（临界阻尼 = 2 * sqrt(stiffness) ≈ 27.6），丝滑收敛且无多余回弹。
const SPRING_STIFFNESS = 190
const SPRING_DAMPING = 26
const DRAG_STIFFNESS = 520
const DRAG_DAMPING = 46

function collectionIdentity(item: MusicCollection) {
  if (item.reference) {
    return `${item.reference.source}:${item.reference.kind}:${item.reference.id}`
  }
  return `${item.kind}:${String(item.id)}`
}

/**
 * 将「我喜欢的音乐」（数组首项）放在正中，其余歌单交替排布在左右两侧：
 * 例如 [L, 1, 2, 3, 4] -> [3, 1, L, 2, 4]，确保最靠前的歌单紧邻中心两侧。
 */
function arrangeAroundCenter(items: MusicCollection[], anchorLiked: boolean) {
  if (items.length <= 1) {
    return { ordered: items, centerIndex: 0 }
  }
  if (!anchorLiked) {
    return { ordered: items, centerIndex: Math.floor((items.length - 1) / 2) }
  }
  const [center, ...rest] = items
  const left: MusicCollection[] = []
  const right: MusicCollection[] = []
  rest.forEach((item, index) => {
    if (index % 2 === 0) right.push(item)
    else left.push(item)
  })
  left.reverse()
  return {
    ordered: [...left, center, ...right],
    centerIndex: left.length
  }
}

function cardScale(absD: number) {
  if (absD <= 1) return 1.22 - absD * 0.34
  if (absD <= 2) return 0.88 - (absD - 1) * 0.14
  return Math.max(0.62, 0.74 - (absD - 2) * 0.08)
}

function cardOffsetX(d: number, step: number) {
  const sign = d < 0 ? -1 : 1
  const abs = Math.abs(d)
  if (abs <= 1) return sign * abs * step * 1.1
  if (abs <= 2) return sign * (step * 1.1 + (abs - 1) * step * 0.88)
  return sign * (step * 1.1 + step * 0.88 + (abs - 2) * step * 0.78)
}

function cardOpacity(absD: number) {
  if (absD <= 1) return 1 - absD * 0.22
  if (absD <= 2) return 0.78 - (absD - 1) * 0.28
  if (absD <= 3.2) return Math.max(0, 0.5 - (absD - 2) * 0.34)
  return Math.max(0, 0.09 - (absD - 3.2) * 0.18)
}

const CarouselCard = memo(function CarouselCard({
  item,
  index,
  busy,
  isCenter,
  onOpen,
  onFocusIndex,
  onPlay,
  isClickAllowed
}: {
  item: MusicCollection
  index: number
  busy: boolean
  isCenter: boolean
  onOpen: (item: MusicCollection) => void
  onFocusIndex: (index: number) => void
  onPlay: (item: MusicCollection) => void
  isClickAllowed: () => boolean
}) {
  const replacement = useAggregateReplacement()(item)
  const resolved = replacement
    ? { ...aggregateCollection(replacement), reference: item.reference }
    : item

  return (
    <CollectionContextMenu
      item={resolved}
      busy={busy}
      render={
        <article
          className={cn('playlist-carousel-card', isCenter && 'is-center')}
          data-center={isCenter}
        />
      }
    >
      <div className="playlist-carousel-art">
        <button
          type="button"
          className="playlist-carousel-open"
          aria-label={isCenter ? `打开 ${resolved.name}` : `聚焦 ${resolved.name}`}
          onClick={() => {
            if (!isClickAllowed()) return
            if (isCenter) onOpen(resolved)
            else onFocusIndex(index)
          }}
        >
          {replacement ? (
            <AggregateCover playlist={replacement} />
          ) : (
            <Cover cover={resolved.cover} className="aspect-square w-full" />
          )}
        </button>
        <ActionButton
          size="icon-lg"
          className="playlist-carousel-play"
          disabled={busy}
          aria-label={`播放 ${resolved.name}`}
          title={replacement ? '播放整个聚合歌单' : '播放歌单（最多 1000 首）'}
          onClick={(event) => {
            event.stopPropagation()
            if (!isClickAllowed()) return
            onPlay(resolved)
          }}
        >
          <Play aria-hidden="true" />
        </ActionButton>
      </div>
      <button
        type="button"
        className="playlist-carousel-title"
        title={resolved.name}
        onClick={() => {
          if (!isClickAllowed()) return
          if (isCenter) onOpen(resolved)
          else onFocusIndex(index)
        }}
      >
        {resolved.name}
      </button>
    </CollectionContextMenu>
  )
})

export function PlaylistCarousel({
  items,
  centerFirst = false,
  busy,
  hasMore = false,
  loadingMore = false,
  onLoadMore,
  onOpen,
  onPlay
}: {
  items: MusicCollection[]
  centerFirst?: boolean
  busy: boolean
  hasMore?: boolean
  loadingMore?: boolean
  onLoadMore?: () => void
  onOpen: (item: MusicCollection) => void
  onPlay: (item: MusicCollection) => void
}) {
  const { mode: motionMode } = useMotionPolicy()
  const reducedMotion = motionMode === 'off'

  const { ordered, centerIndex } = useMemo(
    () => arrangeAroundCenter(items, centerFirst),
    [centerFirst, items]
  )
  const count = ordered.length
  const maxIndex = Math.max(0, count - 1)
  const homeKey = ordered[centerIndex] ? collectionIdentity(ordered[centerIndex]) : ''

  const shellRef = useRef<HTMLDivElement | null>(null)
  const stageRef = useRef<HTMLDivElement | null>(null)
  const slotRefs = useRef<Map<number, HTMLDivElement>>(new Map())
  const tickRefs = useRef<(HTMLSpanElement | null)[]>([])

  const initializedRef = useRef(false)
  const prevCenterRef = useRef(centerIndex)
  const prevHomeKeyRef = useRef(homeKey)
  const positionRef = useRef(centerIndex)
  const targetRef = useRef(centerIndex)
  const velocityRef = useRef(0)
  const stepRef = useRef(220)
  const rulerWidthRef = useRef(BASE_RULER_WIDTH)
  const bellVarianceRef = useRef(
    BASE_BELL_VARIANCE * (BASE_RULER_WIDTH / ORIGINAL_RULER_WIDTH) ** 2
  )
  const rafRef = useRef<number | null>(null)
  const lastFrameTimeRef = useRef<number | null>(null)
  const dragSuppressClickRef = useRef(false)
  const draggingStageRef = useRef(false)
  const draggingRulerRef = useRef(false)
  const dragStartXRef = useRef(0)
  const dragStartPosRef = useRef(centerIndex)
  const dragMovedRef = useRef(false)
  const lastDragXRef = useRef(0)
  const lastDragTimeRef = useRef(0)
  const dragReleaseVelocityRef = useRef(0)

  const [anchorIndex, setAnchorIndex] = useState(centerIndex)

  const clampIndex = useCallback(
    (value: number) => Math.max(0, Math.min(maxIndex, value)),
    [maxIndex]
  )

  const activeIndex = clampIndex(anchorIndex)

  // 当首次加载或切账号导致中心歌单变化时回到中心；分页追加时按中心偏移量平移，避免画面跳动。
  useLayoutEffect(() => {
    if (!count) return
    if (!initializedRef.current || prevHomeKeyRef.current !== homeKey) {
      initializedRef.current = true
      prevHomeKeyRef.current = homeKey
      prevCenterRef.current = centerIndex
      positionRef.current = centerIndex
      targetRef.current = centerIndex
      velocityRef.current = 0
      setAnchorIndex(centerIndex)
      return
    }
    const delta = centerIndex - prevCenterRef.current
    prevCenterRef.current = centerIndex
    if (delta !== 0) {
      positionRef.current = clampIndex(positionRef.current + delta)
      targetRef.current = clampIndex(targetRef.current + delta)
      setAnchorIndex((prev) => clampIndex(prev + delta))
    } else if (positionRef.current > maxIndex || targetRef.current > maxIndex) {
      positionRef.current = clampIndex(positionRef.current)
      targetRef.current = clampIndex(targetRef.current)
      setAnchorIndex((prev) => clampIndex(prev))
    }
  }, [centerIndex, clampIndex, count, homeKey, maxIndex])

  useEffect(() => {
    if (!hasMore || loadingMore || !onLoadMore || count === 0) return
    if (activeIndex <= 4 || activeIndex >= maxIndex - 4) onLoadMore()
  }, [activeIndex, count, hasMore, loadingMore, maxIndex, onLoadMore])

  const applyFrame = useCallback(() => {
    const pos = positionRef.current
    const step = stepRef.current
    slotRefs.current.forEach((el, index) => {
      const d = index - pos
      const absD = Math.abs(d)
      const x = cardOffsetX(d, step)
      const scale = cardScale(absD)
      const opacity = cardOpacity(absD)
      const y = Math.min(absD, 3) * 10
      const z = Math.round(100 - absD * 20)
      el.style.transform = `translate3d(${x.toFixed(2)}px, ${y.toFixed(2)}px, 0) scale(${scale.toFixed(4)})`
      el.style.opacity = opacity.toFixed(3)
      el.style.zIndex = String(z)
      el.style.pointerEvents = absD > 3.2 ? 'none' : 'auto'
    })

    const maxTick = Math.max(0, (count - 1) * TICKS_PER_ITEM)
    const homeTick = centerIndex * TICKS_PER_ITEM
    const phase = pos * TICKS_PER_ITEM
    const centerTick = Math.round(phase)
    const shiftFrac = phase - centerTick
    const tickCount = MAX_RULER_TICK_RADIUS * 2 + 1
    const bellVariance = bellVarianceRef.current
    const halfTickRadius = rulerWidthRef.current / 2 / TICK_SPACING

    for (let i = 0; i < tickCount; i++) {
      const el = tickRefs.current[i]
      if (!el) continue
      const tickIndex = centerTick + (i - MAX_RULER_TICK_RADIUS)
      const visualOffset = i - MAX_RULER_TICK_RADIUS - shiftFrac
      if (tickIndex < 0 || tickIndex > maxTick || Math.abs(visualOffset) > halfTickRadius) {
        el.style.opacity = '0'
        el.style.transform = `translateX(${(visualOffset * TICK_SPACING).toFixed(2)}px) scaleY(0)`
        el.dataset.major = 'false'
        el.dataset.center = 'false'
        el.dataset.home = 'false'
        continue
      }
      const absDist = Math.abs(visualOffset)
      const bell = Math.exp(-(absDist * absDist) / bellVariance)
      const isMajor = tickIndex % TICKS_PER_ITEM === 0
      const isHome = tickIndex === homeTick
      const height = 5 + bell * (isHome ? 23 : isMajor ? 21 : 17)
      const scaleY = height / RULER_BASE_HEIGHT
      const opacity = isHome ? 0.65 + bell * 0.35 : isMajor ? 0.42 + bell * 0.58 : 0.2 + bell * 0.62
      el.style.transform = `translateX(${(visualOffset * TICK_SPACING).toFixed(2)}px) scaleY(${scaleY.toFixed(4)})`
      el.style.opacity = opacity.toFixed(3)
      el.dataset.major = isMajor ? 'true' : 'false'
      el.dataset.center = absDist < 0.45 ? 'true' : 'false'
      el.dataset.home = isHome ? 'true' : 'false'
    }
  }, [centerIndex, count])

  const scheduleAnimation = useCallback(() => {
    if (rafRef.current !== null) return
    lastFrameTimeRef.current = null
    const tick = (now: number) => {
      rafRef.current = null
      const prevTime = lastFrameTimeRef.current ?? now - 16
      lastFrameTimeRef.current = now
      const dt = Math.min(0.05, Math.max(0.001, (now - prevTime) / 1000))

      const target = targetRef.current
      if (reducedMotion) {
        positionRef.current = target
        velocityRef.current = 0
      } else {
        const dragging = draggingStageRef.current || draggingRulerRef.current
        const stiffness = dragging ? DRAG_STIFFNESS : SPRING_STIFFNESS
        const damping = dragging ? DRAG_DAMPING : SPRING_DAMPING
        let pos = positionRef.current
        let vel = velocityRef.current
        let remaining = dt
        while (remaining > 0) {
          const step = Math.min(remaining, 1 / 120)
          const accel = (target - pos) * stiffness - vel * damping
          vel += accel * step
          pos += vel * step
          remaining -= step
        }
        if (Math.abs(target - pos) < 0.0008 && Math.abs(vel) < 0.002) {
          positionRef.current = target
          velocityRef.current = 0
        } else {
          positionRef.current = pos
          velocityRef.current = vel
          rafRef.current = requestAnimationFrame(tick)
        }
      }

      const nextAnchor = clampIndex(Math.round(positionRef.current))
      setAnchorIndex((prev) => (prev === nextAnchor ? prev : nextAnchor))
      applyFrame()
    }
    rafRef.current = requestAnimationFrame(tick)
  }, [applyFrame, clampIndex, reducedMotion])

  const setTarget = useCallback(
    (next: number) => {
      targetRef.current = clampIndex(next)
      scheduleAnimation()
    },
    [clampIndex, scheduleAnimation]
  )

  const handleFocusIndex = useCallback(
    (index: number) => {
      setTarget(index)
    },
    [setTarget]
  )

  const isClickAllowed = useCallback(() => !dragSuppressClickRef.current, [])

  useLayoutEffect(() => {
    const shell = shellRef.current
    const stage = stageRef.current
    if (!shell || !stage) return
    const pane = shell.parentElement
    const viewport = pane?.parentElement
    const updateSize = () => {
      const width = stage.clientWidth
      let maxByHeight = MAX_CARD_SIZE
      if (pane && viewport && viewport.clientHeight > 0) {
        const paneStyle = window.getComputedStyle(pane)
        const panePaddingY =
          (parseFloat(paneStyle.paddingTop) || 0) + (parseFloat(paneStyle.paddingBottom) || 0)
        const shellStyle = window.getComputedStyle(shell)
        const shellGap = parseFloat(shellStyle.rowGap || shellStyle.gap) || 0
        const rulerEl = shell.querySelector<HTMLElement>('.playlist-ruler')
        const rulerHeight = rulerEl ? rulerEl.offsetHeight : 0
        const availableStageHeight = viewport.clientHeight - panePaddingY - rulerHeight - shellGap
        maxByHeight = Math.max(
          MIN_CARD_SIZE,
          (availableStageHeight - STAGE_HEIGHT_OFFSET) / STAGE_HEIGHT_SCALE
        )
      }
      const cardWidth = Math.max(
        MIN_CARD_SIZE,
        Math.min(MAX_CARD_SIZE, width * CARD_WIDTH_RATIO, maxByHeight)
      )
      stage.style.setProperty('--carousel-card-size', `${Math.round(cardWidth)}px`)
      stepRef.current = cardWidth * 1.06
      const targetRulerWidth = Math.max(
        BASE_RULER_WIDTH,
        Math.min(MAX_RULER_WIDTH, width * RULER_WIDTH_RATIO)
      )
      const rulerWidth = Math.max(0, Math.min(targetRulerWidth, width - 48))
      rulerWidthRef.current = rulerWidth
      const rulerScale = rulerWidth / ORIGINAL_RULER_WIDTH
      bellVarianceRef.current = BASE_BELL_VARIANCE * rulerScale * rulerScale
      shell.style.setProperty('--carousel-ruler-width', `${Math.round(rulerWidth)}px`)
      applyFrame()
    }
    updateSize()
    const observer = new ResizeObserver(updateSize)
    observer.observe(stage)
    if (viewport && viewport !== stage) observer.observe(viewport)
    return () => observer.disconnect()
  }, [applyFrame, count])

  // 使用 useLayoutEffect 在浏览器绘制前完成新挂载槽位的定位，避免切换瞬间在中心闪一帧。
  useLayoutEffect(() => {
    applyFrame()
  }, [applyFrame, activeIndex, count])

  useEffect(() => {
    return () => {
      if (rafRef.current !== null) cancelAnimationFrame(rafRef.current)
    }
  }, [])

  const handleWheel = (event: React.WheelEvent<HTMLDivElement>) => {
    if (count <= 1) return
    const primary = Math.abs(event.deltaX) > Math.abs(event.deltaY) ? event.deltaX : event.deltaY
    if (primary === 0) return
    event.preventDefault()
    event.stopPropagation()
    setTarget(Math.round(targetRef.current) + (primary > 0 ? 1 : -1))
  }

  const startStageDrag = (event: React.PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0 || (event.target as HTMLElement).closest('.playlist-carousel-play')) {
      return
    }
    draggingStageRef.current = true
    dragMovedRef.current = false
    dragSuppressClickRef.current = false
    dragStartXRef.current = event.clientX
    dragStartPosRef.current = targetRef.current
    lastDragXRef.current = event.clientX
    lastDragTimeRef.current = performance.now()
    dragReleaseVelocityRef.current = 0
  }

  const moveStageDrag = (event: React.PointerEvent<HTMLDivElement>) => {
    if (!draggingStageRef.current) return
    const dx = event.clientX - dragStartXRef.current
    if (!dragMovedRef.current && Math.abs(dx) > DRAG_THRESHOLD) {
      dragMovedRef.current = true
      if (!event.currentTarget.hasPointerCapture(event.pointerId)) {
        event.currentTarget.setPointerCapture(event.pointerId)
      }
    }
    if (!dragMovedRef.current) return
    const now = performance.now()
    const dt = Math.max(1, now - lastDragTimeRef.current)
    dragReleaseVelocityRef.current = (event.clientX - lastDragXRef.current) / dt
    lastDragXRef.current = event.clientX
    lastDragTimeRef.current = now
    const next = dragStartPosRef.current - dx / stepRef.current
    targetRef.current = clampIndex(next)
    scheduleAnimation()
  }

  const endStageDrag = (event: React.PointerEvent<HTMLDivElement>) => {
    if (!draggingStageRef.current) return
    draggingStageRef.current = false
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId)
    }
    if (dragMovedRef.current) {
      dragSuppressClickRef.current = true
      window.setTimeout(() => {
        dragSuppressClickRef.current = false
      }, 0)
      const slotsPerSec = (-dragReleaseVelocityRef.current * 1000) / stepRef.current
      velocityRef.current = Math.max(-8, Math.min(8, slotsPerSec))
      const projected = targetRef.current + slotsPerSec * 0.14
      setTarget(Math.round(projected))
    }
  }

  const startRulerDrag = (event: React.PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0 || count <= 1) return
    draggingRulerRef.current = true
    dragMovedRef.current = false
    dragStartXRef.current = event.clientX
    dragStartPosRef.current = targetRef.current
    event.currentTarget.setPointerCapture(event.pointerId)
  }

  const moveRulerDrag = (event: React.PointerEvent<HTMLDivElement>) => {
    if (!draggingRulerRef.current) return
    const dx = event.clientX - dragStartXRef.current
    if (!dragMovedRef.current && Math.abs(dx) > 3) dragMovedRef.current = true
    const next = dragStartPosRef.current - dx / (TICK_SPACING * TICKS_PER_ITEM)
    targetRef.current = clampIndex(next)
    scheduleAnimation()
  }

  const endRulerDrag = (event: React.PointerEvent<HTMLDivElement>) => {
    if (!draggingRulerRef.current) return
    draggingRulerRef.current = false
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId)
    }
    if (!dragMovedRef.current) {
      if (event.detail >= 2) {
        setTarget(centerIndex)
        return
      }
      const rect = event.currentTarget.getBoundingClientRect()
      const offsetPx = event.clientX - (rect.left + rect.width / 2)
      const slotDelta = Math.round(offsetPx / (TICK_SPACING * TICKS_PER_ITEM))
      if (slotDelta !== 0) setTarget(Math.round(targetRef.current) + slotDelta)
      return
    }
    setTarget(Math.round(targetRef.current))
  }

  const handleKeyDown = (event: React.KeyboardEvent<HTMLDivElement>) => {
    if (event.key === 'ArrowLeft') {
      event.preventDefault()
      setTarget(Math.round(targetRef.current) - 1)
    } else if (event.key === 'ArrowRight') {
      event.preventDefault()
      setTarget(Math.round(targetRef.current) + 1)
    } else if (event.key === 'Home') {
      event.preventDefault()
      setTarget(centerIndex)
    } else if (event.key === 'Enter' || event.key === ' ') {
      if ((event.target as HTMLElement).closest('button')) return
      const active = ordered[activeIndex]
      if (active) {
        event.preventDefault()
        onOpen(active)
      }
    }
  }

  if (!count) return null

  const start = Math.max(0, activeIndex - VISIBLE_RADIUS)
  const end = Math.min(maxIndex, activeIndex + VISIBLE_RADIUS)
  const visibleIndices: number[] = []
  for (let i = start; i <= end; i++) visibleIndices.push(i)

  const tickCount = MAX_RULER_TICK_RADIUS * 2 + 1

  return (
    <div
      ref={shellRef}
      className="playlist-carousel-shell"
      onWheel={handleWheel}
      onKeyDown={handleKeyDown}
    >
      <div
        ref={stageRef}
        className="playlist-carousel-stage"
        role="region"
        aria-roledescription="歌单轮播"
        aria-label="歌单列表"
        tabIndex={0}
        onPointerDown={count > 1 ? startStageDrag : undefined}
        onPointerMove={count > 1 ? moveStageDrag : undefined}
        onPointerUp={count > 1 ? endStageDrag : undefined}
        onPointerCancel={count > 1 ? endStageDrag : undefined}
      >
        {visibleIndices.map((index) => {
          const item = ordered[index]
          const isCenter = index === activeIndex
          return (
            <div
              key={collectionIdentity(item)}
              ref={(node) => {
                if (node) slotRefs.current.set(index, node)
                else slotRefs.current.delete(index)
              }}
              className="playlist-carousel-slot"
            >
              <CarouselCard
                item={item}
                index={index}
                busy={busy}
                isCenter={isCenter}
                onOpen={onOpen}
                onFocusIndex={handleFocusIndex}
                onPlay={onPlay}
                isClickAllowed={isClickAllowed}
              />
            </div>
          )
        })}
      </div>

      {count > 1 && (
        <div
          className="playlist-ruler"
          role="slider"
          tabIndex={0}
          aria-label="歌单定位刻度尺"
          aria-valuemin={1}
          aria-valuemax={count}
          aria-valuenow={activeIndex + 1}
          aria-valuetext={ordered[activeIndex]?.name}
          title={centerFirst ? '双击回到我喜欢的音乐' : '双击回到中心歌单'}
          onPointerDown={startRulerDrag}
          onPointerMove={moveRulerDrag}
          onPointerUp={endRulerDrag}
          onPointerCancel={endRulerDrag}
          onDoubleClick={(event) => {
            event.stopPropagation()
            setTarget(centerIndex)
          }}
        >
          <span className="playlist-ruler-pointer" aria-hidden="true" />
          <div className="playlist-ruler-track" aria-hidden="true">
            {Array.from({ length: tickCount }, (_, i) => (
              <span
                key={i}
                ref={(node) => {
                  tickRefs.current[i] = node
                }}
                className="playlist-ruler-tick"
              />
            ))}
          </div>
        </div>
      )}
    </div>
  )
}
