export const WAVEFORM_DEBOUNCE_MS = 500
export const WAVEFORM_COLLAPSE_MS = 200
export const WAVEFORM_GROW_MS = 480
export const WAVEFORM_STAGGER_MS = 240

export type WaveformResult = {
  key: string
  status: 'ready' | 'unavailable'
  peaks: number[]
}

/**
 * Stretches active (non-silent) loudness buckets so heavily compressed tracks with
 * silent intros/outros still show clear musical phrasing instead of a flat brick wall.
 */
export function enhancePeakContrast(values: readonly number[]): number[] {
  if (values.length === 0) return []
  const active = values.filter((v) => v >= 0.05).sort((a, b) => a - b)
  if (active.length === 0) return new Array<number>(values.length).fill(0)

  const low = active[Math.floor((active.length - 1) * 0.1)] ?? 0
  const high = active[Math.ceil((active.length - 1) * 0.98)] ?? 0
  if (high < 0.01) return new Array<number>(values.length).fill(0)

  const span = Math.max(high - low, 0.12)
  const effectiveLow = Math.max(0, high - span * 1.25)
  const effectiveSpan = Math.max(high - effectiveLow, 0.12)

  return values.map((value) => {
    if (value <= 0) return 0
    if (effectiveLow > 0 && value < effectiveLow) {
      return (value / effectiveLow) * 0.06
    }
    const stretched = Math.max(0, Math.min(1, (value - effectiveLow) / effectiveSpan))
    return Math.pow(stretched, 1.25)
  })
}

/** Resamples raw quantized loudness buckets (0..255) into contrast-enhanced bar values (0..1). */
export function resamplePeaks(peaks: readonly number[], targetBars: number): number[] {
  if (targetBars <= 0) return []
  if (peaks.length === 0) return new Array<number>(targetBars).fill(0)
  const out = new Array<number>(targetBars)
  for (let i = 0; i < targetBars; i += 1) {
    const start = (i * peaks.length) / targetBars
    const end = ((i + 1) * peaks.length) / targetBars
    const lo = Math.floor(start)
    const hi = Math.min(peaks.length, Math.max(lo + 1, Math.ceil(end)))
    let sum = 0
    for (let j = lo; j < hi; j += 1) {
      sum += peaks[j] ?? 0
    }
    out[i] = Math.max(0, Math.min(1, sum / (hi - lo) / 255))
  }
  return enhancePeakContrast(out)
}

function easeOutCubic(t: number): number {
  const inv = 1 - t
  return 1 - inv * inv * inv
}

function easeOutBackSoft(t: number): number {
  const c1 = 0.85
  const c3 = c1 + 1
  const x = t - 1
  return Math.max(0, Math.min(1.06, 1 + c3 * x * x * x + c1 * x * x))
}

export function interpolateBarHeight(
  from: number,
  to: number,
  elapsedMs: number,
  barIndex: number,
  barCount: number,
  mode: 'collapse' | 'grow'
): number {
  if (mode === 'collapse') {
    const progress = Math.max(0, Math.min(1, elapsedMs / WAVEFORM_COLLAPSE_MS))
    const eased = easeOutCubic(progress)
    return from + (to - from) * eased
  }
  const ratio = barCount > 1 ? barIndex / (barCount - 1) : 0
  const delay = ratio * WAVEFORM_STAGGER_MS
  const progress = Math.max(0, Math.min(1, (elapsedMs - delay) / WAVEFORM_GROW_MS))
  if (progress <= 0) return from
  const eased = easeOutBackSoft(progress)
  return Math.max(0, from + (to - from) * eased)
}

export function waveformAnimationDone(
  elapsedMs: number,
  mode: 'collapse' | 'grow' | 'idle'
): boolean {
  if (mode === 'idle') return true
  if (mode === 'collapse') return elapsedMs >= WAVEFORM_COLLAPSE_MS
  return elapsedMs >= WAVEFORM_STAGGER_MS + WAVEFORM_GROW_MS
}

export function barCountForWidth(width: number, barWidth = 2.5, gap = 2.5): number {
  if (width <= 0) return 0
  const step = barWidth + gap
  return Math.max(8, Math.floor((width + gap) / step))
}

/**
 * Clamps a centered tooltip anchor inside the waveform track while allowing wide cards to
 * overhang gently into the surrounding time-label margin inside the glass block.
 */
export function clampTooltipCenter(
  desiredX: number,
  trackWidth: number,
  tooltipWidth: number,
  overhang = 48
): number {
  if (trackWidth <= 0 || tooltipWidth <= 0) return desiredX
  const half = tooltipWidth / 2
  const minX = Math.max(0, half - overhang)
  const maxX = Math.min(trackWidth, trackWidth + overhang - half)
  if (minX > maxX) return trackWidth / 2
  return Math.max(minX, Math.min(maxX, desiredX))
}
