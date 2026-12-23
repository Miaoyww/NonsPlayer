import { useEffect, useRef, type RefObject } from 'react'
import { globalGestureArena } from './arena'
import {
  defaultGestureThresholds,
  lockGestureAxis,
  nowMs,
  pushGestureSample,
  sampleVelocity,
  type GestureAxis,
  type GestureSample,
  type GestureThresholds
} from './math'

export interface UseGestureOptions {
  /** Unique owner id registered in the global GestureArena. */
  ownerId: string
  target: RefObject<HTMLElement | null>
  enabled?: boolean
  /** CSS selector for interactive descendants that opt out of gesture capture. */
  ignoreSelector?: string
  /** Lock to a specific axis; gestures committing to the other axis are ignored. */
  axis?: GestureAxis
  thresholds?: Partial<GestureThresholds>
  onStart?: (axis: GestureAxis, event: PointerEvent) => boolean | void
  onMove?: (state: {
    axis: GestureAxis
    dx: number
    dy: number
    velocity: number
    event: PointerEvent
  }) => void
  onEnd?: (state: {
    axis: GestureAxis
    dx: number
    dy: number
    velocity: number
    cancelled: boolean
    event: PointerEvent
  }) => void
}

const DEFAULT_IGNORE_SELECTOR = [
  '[data-swipe-ignore]',
  'input',
  'textarea',
  'button',
  'a',
  '[role="slider"]',
  '[role="button"]'
].join(', ')

/**
 * L1: Unified touch pointer gesture hook with:
 * - GestureArena ownership arbitration
 * - 60ms sliding-window velocity sampling
 * - Automatic single-click suppression after a committed drag
 */
export function useGesture(options: UseGestureOptions) {
  const optsRef = useRef(options)
  optsRef.current = options

  useEffect(() => {
    const node = options.target.current
    if (!node || options.enabled === false) return

    let activePointerId: number | null = null
    let startX = 0
    let startY = 0
    let lockedAxis: GestureAxis | null = null
    let samples: GestureSample[] = []
    let suppressClickUntil = 0
    let capturedPointerId: number | null = null

    const release = () => {
      if (capturedPointerId !== null) {
        try {
          node.releasePointerCapture(capturedPointerId)
        } catch {
          // Synthetic pointers and browsers without Pointer Capture have nothing to release.
        }
        capturedPointerId = null
      }
      if (activePointerId !== null) {
        globalGestureArena.release(optsRef.current.ownerId, activePointerId)
      }
      activePointerId = null
      lockedAxis = null
      samples = []
    }

    const onDown = (event: PointerEvent) => {
      suppressClickUntil = 0
      if (event.pointerType === 'mouse' || event.isPrimary === false) return
      const selector = optsRef.current.ignoreSelector ?? DEFAULT_IGNORE_SELECTOR
      if ((event.target as Element | null)?.closest?.(selector)) return
      activePointerId = event.pointerId
      startX = event.clientX
      startY = event.clientY
      lockedAxis = null
      samples = [{ x: startX, y: startY, t: nowMs() }]
    }

    const onMove = (event: PointerEvent) => {
      if (activePointerId !== event.pointerId) return
      const cfg = { ...defaultGestureThresholds, ...optsRef.current.thresholds }
      const dx = event.clientX - startX
      const dy = event.clientY - startY
      const sample: GestureSample = { x: event.clientX, y: event.clientY, t: nowMs() }
      pushGestureSample(samples, sample, cfg.velocityWindowMs)

      if (!lockedAxis) {
        const candidate = lockGestureAxis(dx, dy, cfg)
        if (!candidate) return
        if (optsRef.current.axis && candidate !== optsRef.current.axis) {
          release()
          return
        }
        if (!globalGestureArena.claim(optsRef.current.ownerId, event.pointerId)) {
          release()
          return
        }
        try {
          node.setPointerCapture(event.pointerId)
          capturedPointerId = event.pointerId
        } catch {
          // Window-level move/up/cancel listeners still keep the gesture alive.
        }
        if (optsRef.current.onStart?.(candidate, event) === false) {
          release()
          return
        }
        lockedAxis = candidate
      }

      if (!globalGestureArena.owns(optsRef.current.ownerId, event.pointerId)) {
        release()
        return
      }
      const velocity = sampleVelocity(samples, lockedAxis, cfg.velocityWindowMs)
      optsRef.current.onMove?.({ axis: lockedAxis, dx, dy, velocity, event })
    }

    const finish = (event: PointerEvent, cancelled: boolean) => {
      if (activePointerId !== event.pointerId) return
      const cfg = { ...defaultGestureThresholds, ...optsRef.current.thresholds }
      const axis = lockedAxis
      const dx = event.clientX - startX
      const dy = event.clientY - startY
      const velocity = axis ? sampleVelocity(samples, axis, cfg.velocityWindowMs) : 0
      release()
      if (cancelled) {
        // Per W3C Pointer Events, pointercancel never dispatches click.
        suppressClickUntil = 0
      } else if (axis) {
        suppressClickUntil = nowMs() + 80
      }
      if (axis) {
        optsRef.current.onEnd?.({ axis, dx, dy, velocity, cancelled, event })
      }
    }

    const onUp = (event: PointerEvent) => finish(event, false)
    const onCancel = (event: PointerEvent) => finish(event, true)
    const onClickCapture = (event: MouseEvent) => {
      // Never swallow keyboard/programmatic clicks (detail === 0).
      if (event.detail === 0) return
      if (suppressClickUntil === 0) return
      const active = nowMs() <= suppressClickUntil
      suppressClickUntil = 0
      if (!active) return
      event.preventDefault()
      event.stopPropagation()
    }

    node.addEventListener('pointerdown', onDown, { passive: true })
    // Once the gesture is locked the pointer is captured by `node`. Listening on
    // window as well keeps pointerup/pointercancel reachable when capture is
    // unavailable (older WebViews), so the drawer can never be left half-open.
    window.addEventListener('pointermove', onMove, { passive: true })
    window.addEventListener('pointerup', onUp, { passive: true })
    window.addEventListener('pointercancel', onCancel, { passive: true })
    node.addEventListener('click', onClickCapture, true)
    return () => {
      node.removeEventListener('pointerdown', onDown)
      window.removeEventListener('pointermove', onMove)
      window.removeEventListener('pointerup', onUp)
      window.removeEventListener('pointercancel', onCancel)
      node.removeEventListener('click', onClickCapture, true)
      release()
    }
  }, [options.target, options.enabled])
}
