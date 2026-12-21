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

/**
 * Native scroll-snap pager for the Android tab roots.
 *
 * Why this exists: the previous implementation wrote `transform` on every
 * `pointermove` from JS and, worse, destroyed and re-mounted the whole page in
 * the middle of the release animation. That is what made swiping feel stiff.
 * Here the browser's compositor owns the gesture — fling physics, rubber-banding
 * and the snap are all native. JS only maps route -> scroll position and back.
 *
 * Tab roots stay mounted (a keep-alive pager), so switching tabs never
 * re-renders or re-fetches a page and even fast cross-tab flings land on
 * already-rendered content.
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

function hasHorizontalScrollAncestor(target: EventTarget | null, boundary: HTMLElement): boolean {
  let current =
    target && typeof target === 'object' && 'hasAttribute' in target
      ? (target as HTMLElement)
      : null
  while (current && current !== boundary) {
    if (current.hasAttribute('data-swipe-ignore')) return true
    if (
      current.scrollWidth > current.clientWidth + 1 &&
      typeof window !== 'undefined' &&
      typeof window.getComputedStyle === 'function'
    ) {
      const overflowX = window.getComputedStyle(current).overflowX
      if (overflowX === 'auto' || overflowX === 'scroll') return true
    }
    current = current.parentElement
  }
  return false
}

export function TabPager({ tabs, activeIndex, renderTab, visible }: TabPagerProps) {
  const scroller = useRef<HTMLDivElement | null>(null)
  const navigation = useMusicNavigation()
  // The navigation context is re-created on every provider render, so the
  // callbacks are kept in refs to avoid re-binding the scroll listeners.
  const navigateRef = useRef(navigation.navigate)
  navigateRef.current = navigation.navigate
  const tabsRef = useRef(tabs)
  tabsRef.current = tabs
  // Suppresses the scroll -> navigate feedback loop while we align by hand.
  const aligning = useRef(false)
  // The offset we are scrolling to. A scroll that lands far away from it was
  // started by the user's finger, not by us.
  const alignTarget = useRef(0)
  const alignTimer = useRef<number | null>(null)
  const scrollFrame = useRef<number | null>(null)
  // The index the pager last committed itself. A route change to that index
  // came from the user's own swipe, so it must not trigger another scroll.
  const committed = useRef(-1)

  const cancelScrollAnimation = useCallback((node: HTMLElement | null) => {
    if (scrollFrame.current !== null) {
      window.cancelAnimationFrame(scrollFrame.current)
      scrollFrame.current = null
    }
    if (node) {
      node.style.scrollSnapType = ''
    }
  }, [])
  // The query is tab-local state: the discover sub-tab ("daily" / "square") and the
  // local library's search keyword. The global history only holds one query, so the
  // pager remembers it per tab and restores it when the user swipes back.
  const [tabQueries, setTabQueries] = useState<ReadonlyMap<MusicView, string>>(() => new Map())
  const tabQueriesRef = useRef(tabQueries)
  tabQueriesRef.current = tabQueries
  const tabKey = tabs.map((tab) => tab.id).join(',')

  // Mount only the active tab on initial render; mount sibling tabs lazily on
  // first activation or when a horizontal swipe locks toward them.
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

  // Remember the query of the tab that currently owns the global page.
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

  const scrollToIndex = useCallback(
    (index: number, behavior: ScrollBehavior = 'auto') => {
      const node = scroller.current
      if (!node) return
      const width = node.clientWidth
      if (!width) return
      const target = width * index
      cancelScrollAnimation(node)
      // Already there: do not touch the scroll position at all. Setting it would
      // arm the alignment guard and swallow the user's next swipe.
      if (Math.abs(node.scrollLeft - target) <= 1) {
        committed.current = index
        aligning.current = false
        return
      }
      if (alignTimer.current !== null) {
        window.clearTimeout(alignTimer.current)
        alignTimer.current = null
      }
      const reducedMotion =
        typeof window.matchMedia === 'function' &&
        window.matchMedia('(prefers-reduced-motion: reduce)').matches
      const hasRaf = typeof window.requestAnimationFrame === 'function'
      aligning.current = true
      alignTarget.current = target

      if (behavior !== 'smooth' || reducedMotion || !hasRaf) {
        node.scrollTo({ left: target, behavior: 'auto' })
        committed.current = index
        // `scrollend` is not available in every Android WebView, so a timer is a
        // reliable fallback to release the guard even when the event never fires.
        alignTimer.current = window.setTimeout(() => {
          aligning.current = false
          alignTimer.current = null
        }, 80)
        return
      }

      // Snappy easeOutQuart curve replacing WebView's sluggish ~500ms+ smooth scroll.
      const startLeft = node.scrollLeft
      const distance = target - startLeft
      const pages = Math.max(1, Math.round(Math.abs(distance) / width))
      if (pages > 1) {
        // Non-adjacent jump: skip intermediate slots completely and animate only
        // the destination slot with a directional GPU-composited entrance.
        node.style.scrollSnapType = 'none'
        node.scrollLeft = target
        const direction = distance > 0 ? 1 : -1
        const slot = node.children.item(index) as HTMLElement | null
        if (slot && typeof slot.animate === 'function') {
          slot.animate(
            [
              { transform: `translate3d(${direction * 18}px, 0, 0)`, opacity: 0.45 },
              { transform: 'translate3d(0, 0, 0)', opacity: 1 }
            ],
            { duration: 170, easing: 'cubic-bezier(0.22, 1, 0.36, 1)' }
          )
        }
        alignTimer.current = window.setTimeout(() => {
          alignTimer.current = null
          node.style.scrollSnapType = ''
          committed.current = index
          aligning.current = false
        }, 170)
        return
      }
      const duration = 160
      const nowFn = () => (typeof performance !== 'undefined' ? performance.now() : Date.now())
      const startTime = nowFn()
      node.style.scrollSnapType = 'none'

      const step = () => {
        const current = nowFn()
        const progress = Math.min(1, Math.max(0, (current - startTime) / duration))
        const eased = 1 - Math.pow(1 - progress, 4)
        node.scrollLeft = startLeft + distance * eased
        if (progress < 1) {
          scrollFrame.current = window.requestAnimationFrame(step)
        } else {
          scrollFrame.current = null
          node.scrollLeft = target
          node.style.scrollSnapType = ''
          committed.current = index
          aligning.current = false
        }
      }
      scrollFrame.current = window.requestAnimationFrame(step)
    },
    [cancelScrollAnimation]
  )

  // Route -> scroll. `useLayoutEffect` so the pager already sits at the right
  // offset on the first frame it becomes visible (no jump away from slot 0).
  useLayoutEffect(() => {
    if (!visible) return
    // The change came from our own scroll commit: the pager is already there.
    if (committed.current === activeIndex) return
    const node = scroller.current
    const width = node?.clientWidth ?? 0
    if (!width) {
      // The pager was just taken out of `display: none`; the viewport width is
      // not available yet, so retry once the next frame has laid it out.
      const frame = window.requestAnimationFrame(() => {
        if (committed.current === activeIndex) return
        const retry = scroller.current
        if (!retry || !retry.clientWidth) return
        const offset = retry.clientWidth * activeIndex
        const behaviour: ScrollBehavior =
          committed.current !== -1 && Math.abs(retry.scrollLeft - offset) > 1 ? 'smooth' : 'auto'
        scrollToIndex(activeIndex, behaviour)
      })
      return () => window.cancelAnimationFrame(frame)
    }
    const target = width * activeIndex
    const behaviour: ScrollBehavior =
      committed.current !== -1 && node && Math.abs(node.scrollLeft - target) > 1 ? 'smooth' : 'auto'
    scrollToIndex(activeIndex, behaviour)
  }, [activeIndex, visible, tabs.length, tabKey, scrollToIndex])

  // Scroll -> route. Fires once the snap has settled.
  useEffect(() => {
    const node = scroller.current
    if (!node || !visible) return
    let settleTimer: number | null = null
    const commit = () => {
      if (settleTimer !== null) {
        window.clearTimeout(settleTimer)
        settleTimer = null
      }
      if (aligning.current) return
      const width = node.clientWidth
      if (!width) return
      const index = Math.max(
        0,
        Math.min(tabsRef.current.length - 1, Math.round(node.scrollLeft / width))
      )
      const target = tabsRef.current[index]
      if (!target) return
      committed.current = index
      // Restore the query this tab had before, so the discover sub-tab and the
      // local search keyword survive a swipe to another tab and back.
      navigateRef.current(target.view, tabQueriesRef.current.get(target.view) ?? '')
    }
    const onScrollEnd = () => commit()
    const onScroll = () => {
      if (aligning.current) {
        // A finger that took over moves the page away from our target. The
        // alignment guard must yield, otherwise the swipe is swallowed.
        const width = node.clientWidth || 1
        if (Math.abs(node.scrollLeft - alignTarget.current) > width / 2) {
          aligning.current = false
          if (alignTimer.current !== null) {
            window.clearTimeout(alignTimer.current)
            alignTimer.current = null
          }
        } else {
          return
        }
      }
      // Debounced fallback for WebViews without `scrollend`.
      if (settleTimer !== null) window.clearTimeout(settleTimer)
      settleTimer = window.setTimeout(commit, 50)
    }
    node.addEventListener('scroll', onScroll, { passive: true })
    node.addEventListener('scrollend', onScrollEnd)
    return () => {
      node.removeEventListener('scroll', onScroll)
      node.removeEventListener('scrollend', onScrollEnd)
      if (settleTimer !== null) window.clearTimeout(settleTimer)
    }
  }, [visible])

  // Rightward drag past the first page opens the settings sheet.
  //
  // This cannot be detected from `scrollLeft`: Android WebView clamps the
  // offset to the scrollable range, so it never goes negative and the
  // overscroll never reaches a scroll listener. The touch stream is the only
  // place where the finger's direction is still visible.
  useEffect(() => {
    const node = scroller.current
    if (!node || !visible) return
    let startX = 0
    let startY = 0
    let startT = 0
    let startScrollLeft = 0
    let gestureStartIndex = 0
    let scrollerWidth = 1
    let drawerWidth = 320
    let drawerStartX = 0
    let axis: 'x' | 'y' | null = null
    let owner: 'none' | 'drawer' | 'tab' | 'native' = 'none'
    let ignored = false
    let dragging = false
    let tabDragging = false
    let requested = false
    let travel = 0
    let lastX = 0
    let lastT = 0
    let velocityX = 0

    const getDrawerWidth = () =>
      Math.min(320, (typeof window !== 'undefined' ? window.innerWidth : 320) * 0.84) || 320

    const onTouchStart = (event: TouchEvent) => {
      if (hasHorizontalScrollAncestor(event.target, node)) {
        ignored = true
        return
      }
      ignored = false
      const touch = event.touches[0]
      if (!touch) return
      startX = touch.clientX
      startY = touch.clientY
      startT = event.timeStamp || Date.now()
      lastX = touch.clientX
      lastT = startT
      velocityX = 0
      scrollerWidth = node.clientWidth || 1
      const maxIndex = Math.max(0, tabsRef.current.length - 1)
      gestureStartIndex = Math.max(0, Math.min(maxIndex, Math.round(node.scrollLeft / scrollerWidth)))
      // Anchor to the nearest settled page so interrupted animations never cause dual motion.
      startScrollLeft = gestureStartIndex * scrollerWidth
      drawerWidth = getDrawerWidth()
      drawerStartX = touch.clientX
      axis = null
      owner = 'none'
      dragging = false
      tabDragging = false
      requested = false
      travel = 0

      // Release aligning guard on touch down so any finger gesture is immediately recognized
      cancelScrollAnimation(node)
      aligning.current = false
      if (alignTimer.current !== null) {
        window.clearTimeout(alignTimer.current)
        alignTimer.current = null
      }
    }
    const onTouchMove = (event: TouchEvent) => {
      if (ignored || owner === 'native') return
      const touch = event.touches[0]
      if (!touch) return
      const dx = touch.clientX - startX
      const dy = touch.clientY - startY
      if (!axis) {
        if (Math.abs(dx) < EDGE_AXIS_SLOP && Math.abs(dy) < EDGE_AXIS_SLOP) return
        axis = Math.abs(dx) >= Math.abs(dy) * EDGE_AXIS_RATIO ? 'x' : 'y'
        if (axis === 'x') {
          if (!event.cancelable) {
            owner = 'native'
            return
          }
          // Strict single-gesture ownership: only a gesture starting on page 0 moving right
          // may claim the settings drawer. Later pages can only swipe between tabs.
          if (gestureStartIndex === 0 && dx > 0) {
            owner = 'drawer'
            dragging = true
            drawerStartX = startX
            travel = 0
            if (node.scrollLeft !== 0) {
              node.scrollLeft = 0
              committed.current = 0
            }
          } else {
            owner = 'tab'
            tabDragging = true
            const targetIndex = dx < 0 ? gestureStartIndex + 1 : gestureStartIndex - 1
            const neighbor = tabsRef.current[targetIndex]
            // Prefetch JS chunk only during drag; avoid React state updates mid-gesture.
            if (neighbor) preloadTabRoot(neighbor.id)
          }
        }
      }

      if (axis === 'x') {
        const now = event.timeStamp || Date.now()
        const stepDt = now - lastT
        if (stepDt > 0) velocityX = (touch.clientX - lastX) / stepDt
        lastX = touch.clientX
        lastT = now
      }

      if (owner === 'drawer' && dragging) {
        if (event.cancelable) event.preventDefault()
        if (node.scrollLeft !== 0) node.scrollLeft = 0
        const drawerDx = Math.max(0, touch.clientX - drawerStartX)
        travel = Math.max(travel, drawerDx)
        if (!isSettingsDrawerDragging()) {
          setSettingsDrawerDragging(true)
        }
        if (!requested) {
          requested = true
          requestSettingsSheet()
        }
        const progress = Math.min(1, Math.max(0, drawerDx / drawerWidth))
        settingsDrawerChannel.set(progress)
      } else if (owner === 'tab' && tabDragging) {
        if (!event.cancelable) {
          // Browser already owns native scroll; yield immediately to avoid dual driving.
          owner = 'native'
          tabDragging = false
          node.style.scrollSnapType = ''
          return
        }
        event.preventDefault()
        node.style.scrollSnapType = 'none'
        const maxScroll = Math.max(0, scrollerWidth * (tabsRef.current.length - 1))
        node.scrollLeft = Math.max(0, Math.min(maxScroll, startScrollLeft - dx))
      }
    }
    const finishTabDrag = (event: TouchEvent) => {
      tabDragging = false
      const touch = event.changedTouches?.[0]
      const endX = touch ? touch.clientX : lastX
      const totalDx = endX - startX
      const totalDt = Math.max(1, (event.timeStamp || Date.now()) - startT)
      const avgVx = totalDx / totalDt
      const effectiveVx = Math.abs(velocityX) > Math.abs(avgVx) ? velocityX : avgVx
      const maxIndex = Math.max(0, tabsRef.current.length - 1)
      const startIndex = Math.max(
        0,
        Math.min(maxIndex, Math.round(startScrollLeft / scrollerWidth))
      )
      const targetIndex =
        event.type === 'touchcancel'
          ? Math.max(0, Math.min(maxIndex, Math.round(node.scrollLeft / scrollerWidth)))
          : totalDx <= -scrollerWidth * 0.22 || (totalDx < -16 && effectiveVx <= -0.3)
            ? Math.min(maxIndex, startIndex + 1)
            : totalDx >= scrollerWidth * 0.22 || (totalDx > 16 && effectiveVx >= 0.3)
              ? Math.max(0, startIndex - 1)
              : startIndex
      scrollToIndex(targetIndex, 'smooth')
      committed.current = targetIndex
      const targetTab = tabsRef.current[targetIndex]
      if (targetTab) {
        ensureTabMounted(targetTab.id)
        navigateRef.current(targetTab.view, tabQueriesRef.current.get(targetTab.view) ?? '')
      }
    }
    const onTouchEnd = (event: TouchEvent) => {
      if (ignored) {
        ignored = false
        return
      }
      if (owner === 'drawer' && dragging) {
        setSettingsDrawerDragging(false)
        const touch = event.changedTouches?.[0]
        const endX = touch ? touch.clientX : drawerStartX + travel
        const drawerDx = Math.max(0, endX - drawerStartX)
        const dt = Math.max(1, (event.timeStamp || Date.now()) - startT)
        const velocity = drawerDx / dt
        const progress = Math.min(1, Math.max(0, drawerDx / drawerWidth))
        const reachedThreshold = travel >= EDGE_TRIGGER_DISTANCE
        const isFling = velocity >= 0.25 && drawerDx >= 16
        const shouldOpen =
          (reachedThreshold || isFling) && (progress >= 0.35 || isFling || travel >= 120)
        if (shouldOpen) {
          if (!requested) {
            requested = true
            requestSettingsSheet()
          }
          settingsDrawerChannel.set(1)
        } else {
          settingsDrawerChannel.set(0)
          if (requested) {
            dismissSettingsSheet?.()
          }
        }
      } else if (owner === 'tab' && tabDragging) {
        finishTabDrag(event)
      }
      owner = 'none'
      dragging = false
      tabDragging = false
      requested = false
      travel = 0
    }
    const onTouchCancel = (event: TouchEvent) => {
      if (ignored) {
        ignored = false
        return
      }
      if (owner === 'drawer' && dragging) {
        setSettingsDrawerDragging(false)
        settingsDrawerChannel.set(0)
        if (requested) {
          dismissSettingsSheet?.()
        }
      } else if (owner === 'tab' && tabDragging) {
        finishTabDrag(event)
      }
      owner = 'none'
      dragging = false
      tabDragging = false
      requested = false
      travel = 0
    }
    node.addEventListener('touchstart', onTouchStart, { passive: true })
    node.addEventListener('touchmove', onTouchMove, { passive: false })
    node.addEventListener('touchend', onTouchEnd, { passive: true })
    node.addEventListener('touchcancel', onTouchCancel, { passive: true })
    return () => {
      node.removeEventListener('touchstart', onTouchStart)
      node.removeEventListener('touchmove', onTouchMove)
      node.removeEventListener('touchend', onTouchEnd)
      node.removeEventListener('touchcancel', onTouchCancel)
      if (dragging && requested) {
        setSettingsDrawerDragging(false)
      }
    }
  }, [visible, scrollToIndex, ensureTabMounted])

  useEffect(
    () => () => {
      cancelScrollAnimation(scroller.current)
      if (alignTimer.current !== null) window.clearTimeout(alignTimer.current)
    },
    [cancelScrollAnimation]
  )

  return (
    <div
      ref={scroller}
      className="tab-pager"
      data-visible={visible ? 'true' : 'false'}
      role="group"
      aria-label="标签页"
    >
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
  )
}
