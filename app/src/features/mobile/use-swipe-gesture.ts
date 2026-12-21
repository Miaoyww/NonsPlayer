import { useCallback, useEffect, useRef, useState } from 'react'
import { isAndroid } from '@/lib/platform'
import {
  defaultSwipeThresholds,
  lockAxis,
  now,
  resolveSwipe,
  type SwipeAxis,
  type SwipeEnd,
  type SwipeThresholds
} from './swipe'

export interface UseSwipeGestureOptions {
  /** Axis the gesture is allowed to claim. Everything else is handed back to the list. */
  axis: SwipeAxis
  /** Selector of descendants that keep their own gestures (sliders, inputs, scrollers). */
  ignore?: string
  /** Called once the axis is locked, before the first move is reported. */
  onStart?: () => void
  /** Called on every frame; write transforms here, never React state. */
  onMove?: (offset: number, event: PointerEvent) => void
  /** Called on release or cancellation. `cancelled` is true for pointercancel. */
  onEnd?: (result: SwipeEnd & { cancelled: boolean }) => void
  /** Whether the gesture currently points outside the available pages. */
  isAtEdge?: (direction: 1 | -1) => boolean
  thresholds?: SwipeThresholds
  /** Defaults to the Android gate; tests and previews can force it on. */
  enabled?: boolean
}

interface GestureState {
  pointerId: number
  startX: number
  startY: number
  startT: number
  x: number
  y: number
  t: number
  axis: SwipeAxis | null
}

/**
 * Pointer-driven swipe recognizer.
 *
 * Only the *locked* axis is allowed to move the surface; when the lock disagrees
 * with the wanted axis the whole gesture is abandoned so a vertical list scroll
 * can never turn into a page change halfway through.
 */
export function useSwipeGesture<T extends HTMLElement>(options: UseSwipeGestureOptions) {
  const [element, setElement] = useState<T | null>(null)
  const gesture = useRef<GestureState | null>(null)
  const current = useRef(options)
  current.current = options
  // Resolve the gate per render so a change (e.g. entering a tab root, or the player
  // closing) re-binds the listeners. Reading it only inside the effect meant enabling
  // the swipe later never attached anything.
  const enabled = options.enabled ?? isAndroid()

  const cancel = useCallback(() => {
    const active = gesture.current
    gesture.current = null
    if (active)
      current.current.onEnd?.({
        offset: 0,
        velocity: 0,
        axis: null,
        trigger: false,
        edge: false,
        cancelled: true
      })
  }, [])

  useEffect(() => {
    // The node arrives through a callback ref, so this effect must re-run once it does.
    // An `[]` dependency list would bind nothing: refs are attached after the first
    // effect pass, which silently disabled every swipe.
    const target = element
    if (!target) return
    if (!enabled) return

    function onPointerDown(event: PointerEvent) {
      if (event.pointerType === 'mouse') return
      if (event.isPrimary === false) return
      const config = current.current
      if (config.ignore && (event.target as Element | null)?.closest?.(config.ignore)) return
      gesture.current = {
        pointerId: event.pointerId,
        startX: event.clientX,
        startY: event.clientY,
        startT: now(),
        x: event.clientX,
        y: event.clientY,
        t: now(),
        axis: null
      }
    }

    function onPointerMove(event: PointerEvent) {
      const active = gesture.current
      if (!active || active.pointerId !== event.pointerId) return
      const config = current.current
      active.x = event.clientX
      active.y = event.clientY
      active.t = now()
      if (!active.axis) {
        const locked = lockAxis(
          event.clientX - active.startX,
          event.clientY - active.startY,
          config.thresholds ?? defaultSwipeThresholds
        )
        // Still inside the slop, or locked onto the other axis: give up entirely.
        if (!locked) return
        if (locked !== config.axis) {
          gesture.current = null
          return
        }
        active.axis = locked
        config.onStart?.()
      }
      const raw =
        active.axis === 'x' ? event.clientX - active.startX : event.clientY - active.startY
      config.onMove?.(raw, event)
    }

    function finish(event: PointerEvent, cancelled: boolean) {
      const active = gesture.current
      if (!active || active.pointerId !== event.pointerId) return
      gesture.current = null
      const config = current.current
      if (!active.axis) {
        if (!cancelled)
          config.onEnd?.({
            offset: 0,
            velocity: 0,
            axis: null,
            trigger: false,
            edge: false,
            cancelled
          })
        return
      }
      active.x = event.clientX
      active.y = event.clientY
      active.t = now()
      const raw = active.axis === 'x' ? active.x - active.startX : active.y - active.startY
      const direction = raw < 0 ? 1 : -1
      const result = resolveSwipe({
        start: { x: active.startX, y: active.startY, t: active.startT },
        end: { x: active.x, y: active.y, t: active.t },
        axis: active.axis,
        atEdge: !cancelled && (config.isAtEdge?.(direction) ?? false),
        thresholds: config.thresholds ?? defaultSwipeThresholds
      })
      // A cancelled gesture belongs to the system (or an ancestor scroller): always
      // snap back, even when the travel so far would have committed.
      config.onEnd?.(
        cancelled
          ? {
              offset: 0,
              velocity: 0,
              axis: active.axis,
              trigger: false,
              edge: false,
              cancelled: true
            }
          : { ...result, cancelled: false }
      )
    }

    const down = (event: PointerEvent) => onPointerDown(event)
    const move = (event: PointerEvent) => onPointerMove(event)
    const up = (event: PointerEvent) => finish(event, false)
    const pointerCancel = (event: PointerEvent) => finish(event, true)
    // touch-action is the only reliable way to stop the WebView from scrolling; the
    // move listeners stay passive for the same reason as motion's own drag.
    target.addEventListener('pointerdown', down, { passive: true })
    target.addEventListener('pointermove', move, { passive: true })
    target.addEventListener('pointerup', up, { passive: true })
    target.addEventListener('pointercancel', pointerCancel, { passive: true })
    return () => {
      target.removeEventListener('pointerdown', down)
      target.removeEventListener('pointermove', move)
      target.removeEventListener('pointerup', up)
      target.removeEventListener('pointercancel', pointerCancel)
    }
  }, [element, enabled])

  return { ref: setElement, cancel }
}
