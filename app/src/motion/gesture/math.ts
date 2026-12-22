/**
 * L1: Pure gesture math kernel (zero DOM / zero React dependencies).
 * Includes axis locking, rubber-band damping, and 60ms sliding-window velocity
 * sampling so "slow drag then fast flick" resolves accurately.
 */

export type GestureAxis = 'x' | 'y'

export interface GestureSample {
  x: number
  y: number
  t: number
}

export interface GestureThresholds {
  axisSlop: number
  axisRatio: number
  distance: number
  flingDistance: number
  velocity: number
  /** Sliding window duration (ms) for instantaneous release velocity. */
  velocityWindowMs: number
}

export const defaultGestureThresholds: GestureThresholds = {
  axisSlop: 8,
  axisRatio: 1.2,
  distance: 32,
  flingDistance: 16,
  velocity: 0.28,
  velocityWindowMs: 60
}

export function clamp(value: number, min: number, max: number): number {
  return Math.max(min, Math.min(max, value))
}

export function rubberBand(offset: number, dimension: number, coefficient = 0.55): number {
  const abs = Math.abs(offset)
  const banded = (abs * coefficient * dimension) / (dimension + coefficient * abs)
  return offset < 0 ? -banded : banded
}

export function lockGestureAxis(
  dx: number,
  dy: number,
  thresholds: GestureThresholds = defaultGestureThresholds
): GestureAxis | null {
  const travel = Math.abs(dx) + Math.abs(dy)
  if (travel < thresholds.axisSlop) return null
  return Math.abs(dx) > Math.abs(dy) * thresholds.axisRatio ? 'x' : 'y'
}

/**
 * Computes instantaneous velocity (px/ms) over the most recent `windowMs` samples
 * instead of averaging over the whole gesture lifetime.
 */
export function sampleVelocity(
  samples: readonly GestureSample[],
  axis: GestureAxis,
  windowMs = defaultGestureThresholds.velocityWindowMs
): number {
  if (samples.length < 2) return 0
  const last = samples[samples.length - 1]
  const cutoff = last.t - windowMs
  let first = samples[samples.length - 2]
  for (let i = samples.length - 2; i >= 0; i--) {
    if (samples[i].t < cutoff) break
    first = samples[i]
  }
  const dt = Math.max(1, last.t - first.t)
  const delta = axis === 'x' ? last.x - first.x : last.y - first.y
  return delta / dt
}

/** Keep only samples inside the velocity window (plus one anchor sample). */
export function pushGestureSample(
  samples: GestureSample[],
  next: GestureSample,
  windowMs = defaultGestureThresholds.velocityWindowMs
): GestureSample[] {
  samples.push(next)
  const cutoff = next.t - windowMs * 2
  while (samples.length > 2 && samples[1].t < cutoff) {
    samples.shift()
  }
  return samples
}

export function shouldCommitGesture(
  offset: number,
  velocity: number,
  thresholds: GestureThresholds = defaultGestureThresholds
): boolean {
  const abs = Math.abs(offset)
  if (abs >= thresholds.distance) return true
  return Math.abs(velocity) >= thresholds.velocity && abs >= thresholds.flingDistance
}

export function nowMs(): number {
  return typeof performance !== 'undefined' && typeof performance.now === 'function'
    ? performance.now()
    : Date.now()
}
