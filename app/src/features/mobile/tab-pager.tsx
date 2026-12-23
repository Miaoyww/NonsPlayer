import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'
import type { ReactNode } from 'react'
import type { MobileTabId } from '@/features/mobile/mobile-tabs'
import { preloadTabRoot } from '@/features/mobile/tab-root-slot'
import {
  ScopedMusicPage,
  useMusicNavigation,
  type MusicView
} from '@/features/workspace/music-navigation'
import {
  requestSettingsSheet,
  dismissSettingsSheet,
  settingsDrawerChannel,
  setSettingsDrawerDragging,
  isSettingsDrawerDragging
} from '@/features/settings/shell/settings-sheet-state'
import { globalGestureArena, useMotionPolicy } from '@/motion'

/**
 * Pure GPU `translate3d` track pager for Android tab roots.
 *
 * Native horizontal scroll-snap is disabled so there is strictly one driver:
 * button taps and finger-swipe releases both run the exact same 160ms
 * easeOutQuart curve (adjacent) or 170ms directional entrance (cross-tab).
 *
 * On cold start (T=0) only the active tab mounts; remaining tab slots mount
 * serially during idle time so swiping never reveals blank frames.
 */

export interface PagerTab {
  id: MobileTabId
  view: MusicView
}

export interface TabPagerProps {
  /** Only the tabs supported by the current adapter, in bar order. */
  tabs: PagerTab[]
  /** Index into `tabs` for the currently active tab. */
  activeIndex: number
  /** Renders one tab root. Receives its id and frozen root view. */
  renderTab: (id: MobileTabId, view: MusicView) => ReactNode
  /** Whether the pager is currently the visible surface. */
  visible: boolean
}

/** Smallest rightward drag that opens the settings sheet, in CSS pixels. */
const EDGE_TRIGGER_DISTANCE = 32
/** Dominant axis ratio: horizontal travel must at least match vertical travel. */
const EDGE_AXIS_RATIO = 1.0
/** Ignore the first few pixels so a sloppy tap is not an axis decision. */
const EDGE_AXIS_SLOP = 6
const TAB_PAGER_ARENA_OWNER = 'tab-pager'
const DRAWER_RELEASE_VELOCITY_STALE_MS = 80

const ADJACENT_DURATION_MS = 160
const JUMP_DURATION_MS = 170

function hasSwipeIgnoreAncestor(target: EventTarget | null, boundary: HTMLElement): boolean {
  let current =
    target && typeof target === 'object' && 'hasAttribute' in target
      ? (target as HTMLElement)
      : null
  while (current && current !== boundary) {
    if (current.hasAttribute('data-swipe-ignore')) return true
    current = current.parentElement
  }
  return false
}

function hasHorizontalScrollAncestor(target: EventTarget | null, boundary: HTMLElement): boolean {
  let current =
    target && typeof target === 'object' && 'hasAttribute' in target
      ? (target as HTMLElement)
      : null
  while (current && current !== boundary) {
    if (current.scrollWidth > current.clientWidth && current.scrollLeft > 0) return true
    current = current.parentElement
  }
  return false
}

function findTouchById(
  touches: TouchList | null | undefined,
  identifier: number | null
): Touch | null {
  if (identifier === null || !touches) return null
  for (let index = 0; index < touches.length; index += 1) {
    const touch = touches[index]
    if (touch.identifier === identifier) return touch
  }
  return null
}

export function TabPager({ tabs, activeIndex, renderTab, visible }: TabPagerProps) {
  const viewportRef = useRef<HTMLDivElement | null>(null)
  const trackRef = useRef<HTMLDivElement | null>(null)
  const navigation = useMusicNavigation()
  const { tokens } = useMotionPolicy()
  const drawerSpringRef = useRef(tokens.sheetSpring)
  drawerSpringRef.current = tokens.sheetSpring
  const navigateRef = useRef(navigation.navigate)
  navigateRef.current = navigation.navigate
  const tabsRef = useRef(tabs)
  tabsRef.current = tabs

  const offsetRef = useRef(0)
  const animFrameRef = useRef<number | null>(null)
  const animTimerRef = useRef<number | null>(null)
  const committed = useRef(-1)

  const applyOffset = useCallback((px: number) => {
    offsetRef.current = px
    const track = trackRef.current
    if (track) {
      track.style.transform = `translate3d(${px}px, 0, 0)`
    }
  }, [])

  const cancelAnimation = useCallback(() => {
    if (animFrameRef.current !== null) {
      window.cancelAnimationFrame(animFrameRef.current)
      animFrameRef.current = null
    }
    if (animTimerRef.current !== null) {
      window.clearTimeout(animTimerRef.current)
      animTimerRef.current = null
    }
    const track = trackRef.current
    if (track) track.style.willChange = ''
  }, [])

  const [tabQueries, setTabQueries] = useState<ReadonlyMap<MusicView, string>>(() => new Map())
  const tabQueriesRef = useRef(tabQueries)
  tabQueriesRef.current = tabQueries
  const tabKey = tabs.map((tab) => tab.id).join(',')

  // Mount only the active tab on cold start (T=0). Once the first screen settles,
  // mount remaining tabs serially during idle time so swiping never reveals blank slots.
  const [mountedTabs, setMountedTabs] = useState<ReadonlySet<MobileTabId>>(() => {
    const initial = new Set<MobileTabId>()
    const current = tabs[activeIndex]
    if (current) initial.add(current.id)
    return initial
  })
  const ensureTabMounted = useCallback((id: MobileTabId) => {
    preloadTabRoot(id)
    setMountedTabs((previous) => {
      if (previous.has(id)) return previous
      const next = new Set(previous)
      next.add(id)
      return next
    })
  }, [])
  useEffect(() => {
    const current = tabsRef.current[activeIndex]
    if (current) ensureTabMounted(current.id)
  }, [activeIndex, tabKey, ensureTabMounted])
  useEffect(() => {
    if (typeof window === 'undefined') return
    const pending = tabsRef.current.map((tab) => tab.id).filter((id) => !mountedTabs.has(id))
    if (!pending.length) return
    let cancelled = false
    const win = window as Window & {
      requestIdleCallback?: (cb: () => void, opts?: { timeout?: number }) => number
      cancelIdleCallback?: (handle: number) => void
    }
    let idleHandle: number | undefined
    let timerHandle: number | undefined
    const mountNext = () => {
      if (cancelled) return
      ensureTabMounted(pending[0])
    }
    if (typeof win.requestIdleCallback === 'function') {
      idleHandle = win.requestIdleCallback(mountNext, { timeout: 300 })
    } else {
      timerHandle = window.setTimeout(mountNext, 300)
    }
    return () => {
      cancelled = true
      if (idleHandle !== undefined && typeof win.cancelIdleCallback === 'function') {
        win.cancelIdleCallback(idleHandle)
      }
      if (timerHandle !== undefined) {
        window.clearTimeout(timerHandle)
      }
    }
  }, [tabKey, mountedTabs, ensureTabMounted])

  const globalView = navigation.page.view
  const globalQuery = navigation.page.query
  useEffect(() => {
    if (globalView === 'discover' && globalQuery === 'daily') return
    if (!globalQuery) {
      setTabQueries((previous) => {
        if (!previous.has(globalView)) return previous
        const next = new Map(previous)
        next.delete(globalView)
        return next
      })
      return
    }
    setTabQueries((previous) => {
      if (previous.get(globalView) === globalQuery) return previous
      const next = new Map(previous)
      next.set(globalView, globalQuery)
      return next
    })
  }, [globalView, globalQuery])

  const animateToIndex = useCallback(
    (index: number, behavior: 'auto' | 'smooth' = 'auto') => {
      const viewport = viewportRef.current
      const track = trackRef.current
      if (!viewport || !track) return
      const width = track.clientWidth || viewport.clientWidth
      if (!width) return
      const target = -width * index
      cancelAnimation()
      if (Math.abs(offsetRef.current - target) <= 1) {
        applyOffset(target)
        committed.current = index
        return
      }
      const reducedMotion =
        typeof window.matchMedia === 'function' &&
        window.matchMedia('(prefers-reduced-motion: reduce)').matches
      const hasRaf = typeof window.requestAnimationFrame === 'function'
      if (behavior !== 'smooth' || reducedMotion || !hasRaf) {
        applyOffset(target)
        committed.current = index
        return
      }

      const startOffset = offsetRef.current
      const distance = target - startOffset
      const pages = Math.max(1, Math.round(Math.abs(distance) / width))
      if (pages > 1) {
        applyOffset(target)
        const direction = distance < 0 ? 1 : -1
        const slot = track.children.item(index) as HTMLElement | null
        if (slot && typeof slot.animate === 'function') {
          slot.animate(
            [
              { transform: `translate3d(${direction * 18}px, 0, 0)`, opacity: 0.45 },
              { transform: 'translate3d(0, 0, 0)', opacity: 1 }
            ],
            { duration: JUMP_DURATION_MS, easing: 'cubic-bezier(0.22, 1, 0.36, 1)' }
          )
        }
        committed.current = index
        animTimerRef.current = window.setTimeout(() => {
          animTimerRef.current = null
        }, JUMP_DURATION_MS)
        return
      }

      track.style.willChange = 'transform'
      const nowFn = () => (typeof performance !== 'undefined' ? performance.now() : Date.now())
      const startTime = nowFn()
      const step = () => {
        const progress = Math.min(1, Math.max(0, (nowFn() - startTime) / ADJACENT_DURATION_MS))
        const eased = 1 - Math.pow(1 - progress, 4)
        applyOffset(startOffset + distance * eased)
        if (progress < 1) {
          animFrameRef.current = window.requestAnimationFrame(step)
        } else {
          animFrameRef.current = null
          track.style.willChange = ''
          applyOffset(target)
          committed.current = index
        }
      }
      animFrameRef.current = window.requestAnimationFrame(step)
    },
    [applyOffset, cancelAnimation]
  )

  // Route -> track offset.
  useLayoutEffect(() => {
    if (!visible) return
    if (committed.current === activeIndex) return
    const viewport = viewportRef.current
    const width = trackRef.current?.clientWidth || viewport?.clientWidth || 0
    if (!width) {
      const frame = window.requestAnimationFrame(() => {
        if (committed.current === activeIndex) return
        const retry = viewportRef.current
        if (!retry || !(trackRef.current?.clientWidth || retry.clientWidth)) return
        animateToIndex(activeIndex, committed.current !== -1 ? 'smooth' : 'auto')
      })
      return () => window.cancelAnimationFrame(frame)
    }
    const target = -width * activeIndex
    const behaviour: 'auto' | 'smooth' =
      committed.current !== -1 && Math.abs(offsetRef.current - target) > 1 ? 'smooth' : 'auto'
    animateToIndex(activeIndex, behaviour)
  }, [activeIndex, visible, tabs.length, tabKey, animateToIndex])

  // Keep offset aligned when viewport width changes (e.g. rotation / split-screen).
  useEffect(() => {
    const viewport = viewportRef.current
    if (!viewport) return
    const realign = () => {
      const width = trackRef.current?.clientWidth || viewport.clientWidth
      if (!width || committed.current < 0) return
      cancelAnimation()
      applyOffset(-width * committed.current)
    }
    const observer = typeof ResizeObserver !== 'undefined' ? new ResizeObserver(realign) : null
    observer?.observe(viewport)
    if (trackRef.current) observer?.observe(trackRef.current)
    window.addEventListener('orientationchange', realign)
    return () => {
      observer?.disconnect()
      window.removeEventListener('orientationchange', realign)
    }
  }, [applyOffset, cancelAnimation])

  // Single unified touch handler for both tab track dragging and page-0 settings drawer drag.
  useEffect(() => {
    const node = viewportRef.current
    if (!node || !visible) return
    let startX = 0
    let startY = 0
    let startT = 0
    let startOffset = 0
    let gestureStartIndex = 0
    let viewportWidth = 1
    let drawerWidth = 320
    let drawerStartX = 0
    let axis: 'x' | 'y' | null = null
    let owner: 'none' | 'drawer' | 'tab' = 'none'
    let ignored = false
    let requested = false
    let travel = 0
    let lastX = 0
    let lastT = 0
    let velocityX = 0
    let arenaPointerId: number | null = null
    let activeTouchId: number | null = null
    let touchActive = false

    const getDrawerWidth = () =>
      Math.min(320, (typeof window !== 'undefined' ? window.innerWidth : 320) * 0.84) || 320

    const releaseArena = () => {
      if (arenaPointerId === null) return
      globalGestureArena.release(TAB_PAGER_ARENA_OWNER, arenaPointerId)
      arenaPointerId = null
    }

    const onTouchStart = (event: TouchEvent) => {
      // One gesture, one primary finger. Extra fingers must never reset the
      // active gesture or strand the arena claim held by the first finger.
      if (touchActive || event.touches.length > 1) return
      const touch = event.changedTouches?.[0] ?? event.touches[0]
      if (!touch) return
      touchActive = true
      activeTouchId = touch.identifier
      releaseArena()
      if (hasSwipeIgnoreAncestor(event.target, node)) {
        ignored = true
        return
      }
      ignored = false
      startX = touch.clientX
      startY = touch.clientY
      startT = event.timeStamp || Date.now()
      lastX = touch.clientX
      lastT = startT
      velocityX = 0
      viewportWidth = trackRef.current?.clientWidth || node.clientWidth || 1
      const maxIndex = Math.max(0, tabsRef.current.length - 1)
      gestureStartIndex = Math.max(
        0,
        Math.min(maxIndex, Math.round(-offsetRef.current / viewportWidth))
      )
      startOffset = -gestureStartIndex * viewportWidth
      drawerWidth = getDrawerWidth()
      drawerStartX = touch.clientX
      axis = null
      owner = 'none'
      requested = false
      travel = 0
      cancelAnimation()
    }

    const onTouchMove = (event: TouchEvent) => {
      if (!touchActive || ignored) return
      // Only the primary finger may drive this gesture. A second finger's
      // touchmove must neither move the drawer nor refresh its velocity.
      const touch = findTouchById(event.changedTouches, activeTouchId)
      if (!touch) return
      const dx = touch.clientX - startX
      const dy = touch.clientY - startY
      if (!axis) {
        if (Math.abs(dx) < EDGE_AXIS_SLOP && Math.abs(dy) < EDGE_AXIS_SLOP) return
        axis = Math.abs(dx) >= Math.abs(dy) * EDGE_AXIS_RATIO ? 'x' : 'y'
        if (axis === 'x') {
          if (globalGestureArena.current() !== null) {
            ignored = true
            return
          }
          if (
            gestureStartIndex === 0 &&
            dx > 0 &&
            hasHorizontalScrollAncestor(event.target, node)
          ) {
            // The finger is moving back through content that can still scroll
            // horizontally. Leave this touch stream to that container.
            ignored = true
            return
          }
          if (!globalGestureArena.claim(TAB_PAGER_ARENA_OWNER, touch.identifier)) {
            ignored = true
            return
          }
          arenaPointerId = touch.identifier
          if (gestureStartIndex === 0 && dx > 0) {
            owner = 'drawer'
            drawerStartX = startX
            travel = 0
          } else {
            owner = 'tab'
            const track = trackRef.current
            if (track) track.style.willChange = 'transform'
          }
        }
      }

      if (axis === 'x') {
        const now = event.timeStamp || Date.now()
        const dt = now - lastT
        if (dt > 0) velocityX = (touch.clientX - lastX) / dt
        lastX = touch.clientX
        lastT = now
      }

      if (owner === 'drawer') {
        if (event.cancelable) event.preventDefault()
        const drawerDx = Math.max(0, touch.clientX - drawerStartX)
        travel = Math.max(travel, drawerDx)
        if (!isSettingsDrawerDragging()) {
          setSettingsDrawerDragging(true)
          settingsDrawerChannel.stop()
        }
        if (!requested) {
          requested = true
          requestSettingsSheet()
        }
        settingsDrawerChannel.set(Math.min(1, Math.max(0, drawerDx / drawerWidth)))
      } else if (owner === 'tab') {
        if (event.cancelable) event.preventDefault()
        const maxIndex = Math.max(0, tabsRef.current.length - 1)
        const minOffset = -viewportWidth * maxIndex
        const nextOffset = startOffset + dx
        // Slight rubber-band beyond the last tab edge; hard clamp at 0 on the left.
        const clamped =
          nextOffset > 0
            ? 0
            : nextOffset < minOffset
              ? minOffset + (nextOffset - minOffset) * 0.25
              : nextOffset
        applyOffset(clamped)
      }
    }

    const finishGesture = (event: TouchEvent) => {
      if (!touchActive) return
      const endedTouch = findTouchById(event.changedTouches, activeTouchId)
      if (!endedTouch) return
      releaseArena()
      if (ignored) {
        ignored = false
        axis = null
        owner = 'none'
        requested = false
        travel = 0
        velocityX = 0
        touchActive = false
        activeTouchId = null
        return
      }
      if (owner === 'drawer') {
        const requestedAtRelease = requested
        setSettingsDrawerDragging(false)
        const spring = drawerSpringRef.current
        const dismissAfterClose = () => {
          if (requestedAtRelease) dismissSettingsSheet?.()
        }
        if (event.type === 'touchcancel') {
          settingsDrawerChannel.animateTo(0, spring, {
            velocity: 0,
            onComplete: dismissAfterClose
          })
        } else {
          const touch = endedTouch
          const endX = touch.clientX
          const drawerDx = Math.max(0, endX - drawerStartX)
          const releaseTime = event.timeStamp || Date.now()
          const dt = Math.max(1, releaseTime - startT)
          const releasedAfterPause =
            lastT > 0 && releaseTime - lastT > DRAWER_RELEASE_VELOCITY_STALE_MS
          const sampledVelocityX = Math.abs(velocityX) > 0 ? velocityX : drawerDx / dt
          const releaseVelocityX = releasedAfterPause ? 0 : sampledVelocityX
          const progressVelocity = (releaseVelocityX / drawerWidth) * 1000
          const velocity = releaseVelocityX
          const progress = Math.min(1, Math.max(0, drawerDx / drawerWidth))
          const reachedThreshold = travel >= EDGE_TRIGGER_DISTANCE
          const isFling = velocity >= 0.25 && drawerDx >= 16
          const shouldOpen =
            (reachedThreshold || isFling) && (progress >= 0.35 || isFling || travel >= 120)
          if (shouldOpen) {
            if (!requestedAtRelease) {
              requested = true
              requestSettingsSheet()
            }
            settingsDrawerChannel.animateTo(1, spring, { velocity: progressVelocity })
          } else {
            settingsDrawerChannel.animateTo(0, spring, {
              velocity: progressVelocity,
              onComplete: dismissAfterClose
            })
          }
        }
      } else if (owner === 'tab') {
        const endX = endedTouch.clientX
        const totalDx = endX - startX
        const totalDt = Math.max(1, (event.timeStamp || Date.now()) - startT)
        const avgVx = totalDx / totalDt
        const effectiveVx = Math.abs(velocityX) > Math.abs(avgVx) ? velocityX : avgVx
        const maxIndex = Math.max(0, tabsRef.current.length - 1)
        const targetIndex =
          event.type === 'touchcancel'
            ? gestureStartIndex
            : totalDx <= -viewportWidth * 0.22 || (totalDx < -16 && effectiveVx <= -0.3)
              ? Math.min(maxIndex, gestureStartIndex + 1)
              : totalDx >= viewportWidth * 0.22 || (totalDx > 16 && effectiveVx >= 0.3)
                ? Math.max(0, gestureStartIndex - 1)
                : gestureStartIndex
        animateToIndex(targetIndex, 'smooth')
        committed.current = targetIndex
        const targetTab = tabsRef.current[targetIndex]
        if (targetTab) {
          ensureTabMounted(targetTab.id)
          navigateRef.current(targetTab.view, tabQueriesRef.current.get(targetTab.view) ?? '')
        }
      }
      owner = 'none'
      requested = false
      travel = 0
      velocityX = 0
      axis = null
      ignored = false
      touchActive = false
      activeTouchId = null
    }

    node.addEventListener('touchstart', onTouchStart, { passive: true })
    node.addEventListener('touchmove', onTouchMove, { passive: false })
    node.addEventListener('touchend', finishGesture, { passive: true })
    node.addEventListener('touchcancel', finishGesture, { passive: true })
    return () => {
      node.removeEventListener('touchstart', onTouchStart)
      node.removeEventListener('touchmove', onTouchMove)
      node.removeEventListener('touchend', finishGesture)
      node.removeEventListener('touchcancel', finishGesture)
      releaseArena()
      if (owner === 'drawer' && requested) {
        const requestedAtCleanup = requested
        setSettingsDrawerDragging(false)
        settingsDrawerChannel.animateTo(0, drawerSpringRef.current, {
          velocity: 0,
          onComplete: () => {
            if (requestedAtCleanup) dismissSettingsSheet?.()
          }
        })
      }
    }
  }, [visible, applyOffset, cancelAnimation, animateToIndex, ensureTabMounted])

  useEffect(() => () => cancelAnimation(), [cancelAnimation])

  return (
    <div
      ref={viewportRef}
      className="tab-pager"
      data-visible={visible ? 'true' : 'false'}
      role="group"
      aria-label="标签页"
    >
      <div ref={trackRef} className="tab-pager-track">
        {tabs.map((tab, index) => {
          const shouldMount = index === activeIndex || mountedTabs.has(tab.id)
          return (
            <div className="tab-pager-slot" key={tab.id} aria-hidden={index !== activeIndex}>
              {shouldMount && (
                <ScopedMusicPage view={tab.view} query={tabQueries.get(tab.view)}>
                  {renderTab(tab.id, tab.view)}
                </ScopedMusicPage>
              )}
            </div>
          )
        })}
      </div>
    </div>
  )
}
