/**
 * Axis-locked swipe recognition, kept free of React so the thresholds are unit
 * testable. Motion's own `drag` cannot be used here: its direction lock tests y
 * first (so a diagonal flick locks vertically) and its listeners are passive, so
 * the only way to stop a horizontal drag from also scrolling is `touch-action`.
 */

export type SwipeAxis = 'x' | 'y'

export interface SwipeThresholds {
  /** Pointer travel before we commit to an axis. */
  axisSlop: number
  /** A horizontal gesture must beat vertical travel by this ratio. */
  axisRatio: number
  /** Distance that always commits, regardless of speed. */
  distance: number
  /** Distance that commits when released with at least `velocity`. */
  flingDistance: number
  /** Release speed (px/ms) treated as a fling. */
  velocity: number
}

export const defaultSwipeThresholds: SwipeThresholds = {
  axisSlop: 6,
  axisRatio: 1.2,
  // A short, deliberate flick should change pages immediately. The old 64px gate
  // felt like a long drag; 32px plus a low velocity floor makes it feel instant.
  distance: 32,
  flingDistance: 16,
  velocity: 0.25
}

export const edgeResistance = 0.35

export interface SwipeSample {
  x: number
  y: number
  t: number
}

export interface SwipeEnd {
  /** Signed offset along the locked axis, already damped by the caller. */
  offset: number
  /** Signed px/ms along the locked axis. */
  velocity: number
  axis: SwipeAxis | null
  /** True when the gesture should change page/state instead of snapping back. */
  trigger: boolean
  /**
   * True when the gesture ran into a boundary. `trigger` then means "the boundary
   * gesture was deliberate" instead of "move to the next page".
   */
  edge: boolean
}

export function lockAxis(
  dx: number,
  dy: number,
  thresholds: SwipeThresholds = defaultSwipeThresholds
): SwipeAxis | null {
  const travel = Math.abs(dx) + Math.abs(dy)
  if (travel < thresholds.axisSlop) return null
  return Math.abs(dx) > Math.abs(dy) * thresholds.axisRatio ? 'x' : 'y'
}

export function damp(offset: number, atEdge: boolean, resistance = edgeResistance) {
  return atEdge ? offset * resistance : offset
}

export function shouldSwipe(
  offset: number,
  velocity: number,
  thresholds: SwipeThresholds = defaultSwipeThresholds
) {
  const distance = Math.abs(offset)
  if (distance >= thresholds.distance) return true
  return Math.abs(velocity) >= thresholds.velocity && distance >= thresholds.flingDistance
}

/** Wall-clock free of `performance`, which the plain-JS test sandbox does not provide. */
export function now() {
  return typeof performance !== 'undefined' && typeof performance.now === 'function'
    ? performance.now()
    : Date.now()
}

/** Resolve a finished gesture into a decision, given the caller's edge test. */
export function resolveSwipe({
  start,
  end,
  axis,
  atEdge,
  thresholds = defaultSwipeThresholds
}: {
  start: SwipeSample
  end: SwipeSample
  axis: SwipeAxis
  atEdge: boolean
  thresholds?: SwipeThresholds
}): SwipeEnd {
  const raw = axis === 'x' ? end.x - start.x : end.y - start.y
  const offset = damp(raw, atEdge)
  const elapsed = Math.max(1, end.t - start.t)
  const velocity = offset / elapsed
  // At a boundary the travel is damped, so the plain distance gate would never fire.
  // Judge the edge gesture on the *undamped* travel instead, and let the caller decide
  // what the boundary means (for the first tab, opening the settings drawer).
  if (atEdge) {
    return {
      offset,
      velocity: raw / elapsed,
      axis,
      trigger: shouldSwipe(raw, raw / elapsed, thresholds),
      edge: true
    }
  }
  return { offset, velocity, axis, trigger: shouldSwipe(offset, velocity, thresholds), edge: false }
}
