import test from 'node:test'
import assert from 'node:assert/strict'
import {
  barCountForWidth,
  clampTooltipCenter,
  enhancePeakContrast,
  interpolateBarHeight,
  resamplePeaks,
  waveformAnimationDone,
  WAVEFORM_COLLAPSE_MS,
  WAVEFORM_GROW_MS,
  WAVEFORM_STAGGER_MS
} from '../src/features/playback/controls/waveform-state.ts'

test('resamplePeaks returns zeros for empty input', () => {
  assert.deepEqual(resamplePeaks([], 5), [0, 0, 0, 0, 0])
  assert.deepEqual(resamplePeaks([100, 200], 0), [])
})

test('resamplePeaks preserves loudness contour and expands dynamic contrast', () => {
  const input = [255, 255, 128, 128]
  const out = resamplePeaks(input, 2)
  assert.equal(out.length, 2)
  assert.equal(out[0], 1)
  assert.ok(out[1] > 0.05 && out[1] < 0.25)
})

test('enhancePeakContrast ignores silent intro/outro when stretching compressed tracks', () => {
  assert.deepEqual(enhancePeakContrast([0, 0, 0, 0]), [0, 0, 0, 0])
  const brickwalledWithSilence = [0, 0, 0.85, 0.86, 0.88, 0.9, 0.92, 0.95, 0.98, 1.0, 0, 0]
  const stretched = enhancePeakContrast(brickwalledWithSilence)
  assert.equal(stretched[0], 0)
  assert.equal(stretched[stretched.length - 1], 0)
  assert.ok(stretched[2] > 0.05 && stretched[2] < 0.25)
  assert.ok(stretched[9] >= 0.95)
  assert.ok(stretched[9] - stretched[2] > 0.7)
})

test('interpolateBarHeight collapses from old height to baseline', () => {
  assert.equal(interpolateBarHeight(0.8, 0, 0, 0, 10, 'collapse'), 0.8)
  assert.equal(interpolateBarHeight(0.8, 0, WAVEFORM_COLLAPSE_MS, 0, 10, 'collapse'), 0)
  const mid = interpolateBarHeight(0.8, 0, WAVEFORM_COLLAPSE_MS / 2, 0, 10, 'collapse')
  assert.ok(mid > 0 && mid < 0.8)
})

test('interpolateBarHeight staggers grow from left to right and settles at target', () => {
  const earlyFirst = interpolateBarHeight(0, 0.7, 100, 0, 10, 'grow')
  const earlyLast = interpolateBarHeight(0, 0.7, 100, 9, 10, 'grow')
  assert.ok(earlyFirst > earlyLast)
  assert.equal(earlyLast, 0)
  assert.ok(
    Math.abs(
      interpolateBarHeight(0, 0.7, WAVEFORM_STAGGER_MS + WAVEFORM_GROW_MS, 9, 10, 'grow') - 0.7
    ) < 1e-6
  )
})

test('waveformAnimationDone matches expected durations', () => {
  assert.equal(waveformAnimationDone(0, 'idle'), true)
  assert.equal(waveformAnimationDone(WAVEFORM_COLLAPSE_MS - 1, 'collapse'), false)
  assert.equal(waveformAnimationDone(WAVEFORM_COLLAPSE_MS, 'collapse'), true)
  assert.equal(waveformAnimationDone(WAVEFORM_STAGGER_MS + WAVEFORM_GROW_MS - 1, 'grow'), false)
  assert.equal(waveformAnimationDone(WAVEFORM_STAGGER_MS + WAVEFORM_GROW_MS, 'grow'), true)
})

test('barCountForWidth enforces minimum bar count for positive widths', () => {
  assert.equal(barCountForWidth(0), 0)
  assert.equal(barCountForWidth(10), 8)
  assert.ok(barCountForWidth(300, 2.5, 2.5) >= 50)
})

test('clampTooltipCenter clamps wide tooltips within overhang bounds while keeping small pills in range', () => {
  assert.equal(clampTooltipCenter(150, 300, 200, 48), 150)
  assert.equal(clampTooltipCenter(0, 300, 260, 48), 82)
  assert.equal(clampTooltipCenter(300, 300, 260, 48), 218)
  assert.equal(clampTooltipCenter(0, 300, 56, 48), 0)
  assert.equal(clampTooltipCenter(300, 300, 56, 48), 300)
  assert.equal(clampTooltipCenter(10, 100, 260, 48), 50)
})
