import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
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

const VISIBLE_RADIUS = 3
const RULER_TICK_RADIUS = 19
const TICKS_PER_ITEM = 3
const TICK_SPACING = 12
const DRAG_THRESHOLD = 6
const SNAP_DELAY_MS = 130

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
  return Math.max(0.64, 0.74 - (absD - 2) * 0.08)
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
  if (absD <= 3) return 0.5 - (absD - 2) * 0.32
  return Math.max(0, 0.18 - (absD - 3) * 0.18)
}

function CarouselCard({
  item,
  busy,
  isCenter,
  onOpen,
  onFocus,
  onPlay,
  isClickAllowed
}: {
  item: MusicCollection
  busy: boolean
  isCenter: boolean
  onOpen: (item: MusicCollection) => void
  onFocus: () => void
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
            else onFocus()
          }}
        >
          {replacement ? (
            <AggregateCover playlist={replacement} />
          ) : (
            <Cover cover={resolved.cover} className="aspect-square w-full" />
          )}
        </button>
        {isCenter && (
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
        )}
      </div>
      <button
        type="button"
        className="playlist-carousel-title"
        title={resolved.name}
        onClick={() => {
          if (!isClickAllowed()) return
          if (isCenter) onOpen(resolved)
          else onFocus()
        }}
      >
        {resolved.name}
      </button>
    </CollectionContextMenu>
  )
}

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

  const stageRef = useRef<HTMLDivElement | null>(null)
  const slotRefs = useRef<Map<number, HTMLDivElement>>(new Map())
  const tickRefs = useRef<(HTMLSpanElement | null)[]>([])

  const initializedRef = useRef(false)
  const prevCenterRef = useRef(centerIndex)
  const prevHomeKeyRef = useRef(homeKey)
  const positionRef = useRef(centerIndex)
  const targetRef = useRef(centerIndex)
  const stepRef = useRef(220)
  const rafRef = useRef<number | null>(null)
  const snapTimerRef = useRef<number | null>(null)
  const dragSuppressClickRef = useRef(false)
  const draggingStageRef = useRef(false)
  const draggingRulerRef = useRef(false)
  const dragStartXRef = useRef(0)
  const dragStartPosRef = useRef(centerIndex)
  const dragMovedRef = useRef(false)
  const lastDragXRef = useRef(0)
  const lastDragTimeRef = useRef(0)
  const velocityRef = useRef(0)

  const [anchorIndex, setAnchorIndex] = useState(centerIndex)

  const clampIndex = useCallback(
    (value: number) => Math.max(0, Math.min(maxIndex, value)),
    [maxIndex]
  )

  const activeIndex = clampIndex(anchorIndex)

  // 当首次加载或切账号导致中心歌单变化时回到中心；分页追加时按中心偏移量平移，避免画面跳动。
  useEffect(() => {
    if (!count) return
    if (!initializedRef.current || prevHomeKeyRef.current !== homeKey) {
      initializedRef.current = true
      prevHomeKeyRef.current = homeKey
      prevCenterRef.current = centerIndex
      positionRef.current = centerIndex
      targetRef.current = centerIndex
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
      el.style.pointerEvents = absD > 3.1 ? 'none' : 'auto'
    })

    const maxTick = Math.max(0, (count - 1) * TICKS_PER_ITEM)
    const homeTick = centerIndex * TICKS_PER_ITEM
    const phase = pos * TICKS_PER_ITEM
    const centerTick = Math.round(phase)
    const shiftFrac = phase - centerTick
    const tickCount = RULER_TICK_RADIUS * 2 + 1

    for (let i = 0; i < tickCount; i++) {
      const el = tickRefs.current[i]
      if (!el) continue
      const tickIndex = centerTick + (i - RULER_TICK_RADIUS)
      if (tickIndex < 0 || tickIndex > maxTick) {
        el.style.opacity = '0'
        el.style.height = '0px'
        el.dataset.major = 'false'
        el.dataset.center = 'false'
        el.dataset.home = 'false'
        continue
      }
      const visualOffset = i - RULER_TICK_RADIUS - shiftFrac
      const absDist = Math.abs(visualOffset)
      const bell = Math.exp(-(absDist * absDist) / 22)
      const isMajor = tickIndex % TICKS_PER_ITEM === 0
      const isHome = tickIndex === homeTick
      const height = 5 + bell * (isHome ? 23 : isMajor ? 21 : 17)
      const opacity = isHome ? 0.65 + bell * 0.35 : isMajor ? 0.42 + bell * 0.58 : 0.2 + bell * 0.62
      el.style.transform = `translateX(${(visualOffset * TICK_SPACING).toFixed(2)}px)`
      el.style.height = `${height.toFixed(2)}px`
      el.style.opacity = opacity.toFixed(3)
      el.dataset.major = isMajor ? 'true' : 'false'
      el.dataset.center = absDist < 0.45 ? 'true' : 'false'
      el.dataset.home = isHome ? 'true' : 'false'
    }
  }, [centerIndex, count])

  const scheduleAnimation = useCallback(() => {
    if (rafRef.current !== null) return
    const tick = () => {
      rafRef.current = null
      const diff = targetRef.current - positionRef.current
      if (reducedMotion || Math.abs(diff) < 0.001) {
        positionRef.current = targetRef.current
      } else {
        positionRef.current +=
          diff * (draggingStageRef.current || draggingRulerRef.current ? 0.35 : 0.16)
        rafRef.current = requestAnimationFrame(tick)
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

  const scheduleSnap = useCallback(() => {
    if (snapTimerRef.current !== null) window.clearTimeout(snapTimerRef.current)
    snapTimerRef.current = window.setTimeout(() => {
      snapTimerRef.current = null
      if (draggingStageRef.current || draggingRulerRef.current) return
      setTarget(Math.round(targetRef.current))
    }, SNAP_DELAY_MS)
  }, [setTarget])

  useEffect(() => {
    const stage = stageRef.current
    if (!stage) return
    const updateSize = () => {
      const width = stage.clientWidth
      const cardWidth = Math.max(152, Math.min(248, width * 0.185))
      stage.style.setProperty('--carousel-card-size', `${Math.round(cardWidth)}px`)
      stepRef.current = cardWidth * 1.06
      applyFrame()
    }
    updateSize()
    const observer = new ResizeObserver(updateSize)
    observer.observe(stage)
    return () => observer.disconnect()
  }, [applyFrame, count])

  useEffect(() => {
    applyFrame()
  }, [applyFrame, activeIndex, count])

  useEffect(() => {
    return () => {
      if (rafRef.current !== null) cancelAnimationFrame(rafRef.current)
      if (snapTimerRef.current !== null) window.clearTimeout(snapTimerRef.current)
    }
  }, [])

  const handleWheel = (event: React.WheelEvent<HTMLDivElement>) => {
    if (count <= 1) return
    const primary = Math.abs(event.deltaX) > Math.abs(event.deltaY) ? event.deltaX : event.deltaY
    if (Math.abs(primary) < 0.5) return
    event.preventDefault()
    event.stopPropagation()
    const delta = Math.max(-1.6, Math.min(1.6, primary / 260))
    targetRef.current = clampIndex(targetRef.current + delta)
    scheduleAnimation()
    scheduleSnap()
  }

  const startStageDrag = (event: React.PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0 || (event.target as HTMLElement).closest('.playlist-carousel-play')) {
      return
    }
    if (snapTimerRef.current !== null) {
      window.clearTimeout(snapTimerRef.current)
      snapTimerRef.current = null
    }
    draggingStageRef.current = true
    dragMovedRef.current = false
    dragSuppressClickRef.current = false
    dragStartXRef.current = event.clientX
    dragStartPosRef.current = targetRef.current
    lastDragXRef.current = event.clientX
    lastDragTimeRef.current = performance.now()
    velocityRef.current = 0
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
    velocityRef.current = (event.clientX - lastDragXRef.current) / dt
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
      const projected = targetRef.current - (velocityRef.current * 140) / stepRef.current
      setTarget(Math.round(projected))
    }
  }

  const startRulerDrag = (event: React.PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0 || count <= 1) return
    if (snapTimerRef.current !== null) {
      window.clearTimeout(snapTimerRef.current)
      snapTimerRef.current = null
    }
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

  const tickCount = RULER_TICK_RADIUS * 2 + 1
  const isClickAllowed = () => !dragSuppressClickRef.current

  return (
    <div className="playlist-carousel-shell" onWheel={handleWheel} onKeyDown={handleKeyDown}>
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
                busy={busy}
                isCenter={isCenter}
                onOpen={onOpen}
                onFocus={() => setTarget(index)}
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
          onPointerDown={startRulerDrag}
          onPointerMove={moveRulerDrag}
          onPointerUp={endRulerDrag}
          onPointerCancel={endRulerDrag}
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
