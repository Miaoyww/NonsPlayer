import type { AudioDspOptions, AudioDspOptions_Serialize, FilterBand } from '@/bindings'

export const EQ_BAND_FREQS_HZ = [31.5, 63, 125, 250, 500, 1000, 2000, 4000, 8000, 16000] as const

export const EQ_BAND_LABELS = [
  '31.5',
  '63',
  '125',
  '250',
  '500',
  '1k',
  '2k',
  '4k',
  '8k',
  '16k'
] as const

export const EQ_DEFAULT_Q = 1.414
export const EQ_GAIN_MIN_DB = -12
export const EQ_GAIN_MAX_DB = 12
export const EQ_GAIN_STEP_DB = 0.5
export const EQ_PREAMP_MIN_DB = -12
export const EQ_PREAMP_MAX_DB = 12
export const EQ_PREAMP_STEP_DB = 0.5
export const EQ_LIMITER_MIN_DB = -6
export const EQ_LIMITER_MAX_DB = 0
export const EQ_LIMITER_STEP_DB = 0.5

export const EQ_CUSTOM_SETTING_KEY = 'nons-eq-custom-profile'

export type EqPresetId =
  | 'flat'
  | 'pop'
  | 'rock'
  | 'jazz'
  | 'classical'
  | 'electronic'
  | 'vocal'
  | 'bassBoost'
  | 'trebleBoost'
  | 'custom'

export interface EqPreset {
  id: EqPresetId
  label: string
  gains: readonly number[] | null
}

export const EQ_PRESETS: readonly EqPreset[] = [
  { id: 'flat', label: '原声', gains: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0] },
  { id: 'pop', label: '流行', gains: [-1.5, -1, 0, 2, 4, 4, 2, 0, -1, -1.5] },
  { id: 'rock', label: '摇滚', gains: [4.5, 3.5, 2, 0.5, -1, -0.5, 1.5, 3, 4, 4.5] },
  { id: 'jazz', label: '爵士', gains: [3.5, 2.5, 1, 2, -1.5, -1.5, 0, 1.5, 2.5, 3.5] },
  { id: 'classical', label: '古典', gains: [4, 3, 2, 1, -1, -1, 0, 2, 3, 3.5] },
  { id: 'electronic', label: '电子', gains: [5, 4, 1.5, 0, -1.5, 1.5, 0.5, 2, 4, 5] },
  { id: 'vocal', label: '人声', gains: [-2, -2, -1, 1.5, 4, 4, 3, 1.5, 0, -1] },
  { id: 'bassBoost', label: '低音增强', gains: [6, 5, 4, 2.5, 1, 0, 0, 0, 0, 0] },
  { id: 'trebleBoost', label: '高音增强', gains: [0, 0, 0, 0, 0, 1, 2.5, 4, 5, 6] },
  { id: 'custom', label: '自定义', gains: null }
]

export interface CustomEqProfile {
  gains: number[]
  preampDb: number
}

const ZERO_GAINS = EQ_BAND_FREQS_HZ.map(() => 0)

export function clampEqValue(value: number, min: number, max: number, step: number): number {
  if (!Number.isFinite(value)) return 0
  const snapped = Math.round(value / step) * step
  return Math.min(max, Math.max(min, Number(snapped.toFixed(2))))
}

export function buildGraphicEq10Bands(gains: readonly number[]): FilterBand[] {
  return EQ_BAND_FREQS_HZ.map((freqHz, index) => ({
    enabled: true,
    kind: 'peak',
    freqHz,
    q: EQ_DEFAULT_Q,
    gainDb: clampEqValue(gains[index] ?? 0, -24, 24, 0.1)
  }))
}

export function normalizeDspOptions(raw: AudioDspOptions): AudioDspOptions_Serialize {
  return {
    enabled: Boolean(raw.enabled),
    preampDb: Number.isFinite(raw.preampDb) ? Number(raw.preampDb) : 0,
    bands: Array.isArray(raw.bands) ? raw.bands : [],
    limiterEnabled: raw.limiterEnabled ?? true,
    limiterCeilingDb: Number.isFinite(raw.limiterCeilingDb) ? Number(raw.limiterCeilingDb) : -0.5,
    loudness: {
      mode: raw.loudness?.mode ?? 'off',
      targetLufs: Number.isFinite(raw.loudness?.targetLufs)
        ? Number(raw.loudness?.targetLufs)
        : -14,
      preampDb: Number.isFinite(raw.loudness?.preampDb) ? Number(raw.loudness?.preampDb) : 0,
      preventClipping: raw.loudness?.preventClipping ?? true
    }
  }
}

export function extractGraphicEq10Gains(bands: readonly FilterBand[]): number[] {
  return EQ_BAND_FREQS_HZ.map((targetFreq) => {
    const matched = bands.find(
      (band) =>
        band.enabled &&
        band.kind === 'peak' &&
        typeof band.freqHz === 'number' &&
        Math.abs(band.freqHz - targetFreq) <= 0.5
    )
    if (!matched || typeof matched.gainDb !== 'number' || !Number.isFinite(matched.gainDb)) return 0
    return clampEqValue(matched.gainDb, EQ_GAIN_MIN_DB, EQ_GAIN_MAX_DB, EQ_GAIN_STEP_DB)
  })
}

export function hasNonGraphicEqBands(bands: readonly FilterBand[]): boolean {
  if (bands.length === 0) return false
  if (bands.length !== EQ_BAND_FREQS_HZ.length) return true
  return bands.some((band, index) => {
    const targetFreq = EQ_BAND_FREQS_HZ[index]
    return (
      !band.enabled ||
      band.kind !== 'peak' ||
      typeof band.freqHz !== 'number' ||
      Math.abs(band.freqHz - targetFreq) > 0.5 ||
      typeof band.q !== 'number' ||
      Math.abs(band.q - EQ_DEFAULT_Q) > 0.05 ||
      typeof band.gainDb !== 'number' ||
      band.gainDb < EQ_GAIN_MIN_DB ||
      band.gainDb > EQ_GAIN_MAX_DB
    )
  })
}

export function detectEqPreset(gains: readonly number[]): EqPresetId {
  for (const preset of EQ_PRESETS) {
    if (!preset.gains) continue
    const matches = preset.gains.every(
      (expected, index) => Math.abs((gains[index] ?? 0) - expected) <= 0.01
    )
    if (matches) return preset.id
  }
  return 'custom'
}

export function presetGains(presetId: EqPresetId): readonly number[] | null {
  return EQ_PRESETS.find((preset) => preset.id === presetId)?.gains ?? null
}

export function parseCustomEqProfile(raw: string | null): CustomEqProfile {
  if (!raw) return { gains: [...ZERO_GAINS], preampDb: 0 }
  try {
    const parsed = JSON.parse(raw) as Partial<CustomEqProfile>
    const rawGains = Array.isArray(parsed?.gains) ? parsed.gains : []
    const gains = EQ_BAND_FREQS_HZ.map((_, index) =>
      clampEqValue(Number(rawGains[index] ?? 0), EQ_GAIN_MIN_DB, EQ_GAIN_MAX_DB, EQ_GAIN_STEP_DB)
    )
    const preampDb = clampEqValue(
      Number(parsed?.preampDb ?? 0),
      EQ_PREAMP_MIN_DB,
      EQ_PREAMP_MAX_DB,
      EQ_PREAMP_STEP_DB
    )
    return { gains, preampDb }
  } catch {
    return { gains: [...ZERO_GAINS], preampDb: 0 }
  }
}

export function serializeCustomEqProfile(profile: CustomEqProfile): string {
  const gains = EQ_BAND_FREQS_HZ.map((_, index) =>
    clampEqValue(profile.gains[index] ?? 0, EQ_GAIN_MIN_DB, EQ_GAIN_MAX_DB, EQ_GAIN_STEP_DB)
  )
  const preampDb = clampEqValue(
    profile.preampDb,
    EQ_PREAMP_MIN_DB,
    EQ_PREAMP_MAX_DB,
    EQ_PREAMP_STEP_DB
  )
  return JSON.stringify({ gains, preampDb })
}

export function formatDb(value: number, digits = 1): string {
  if (!Number.isFinite(value)) return '0.0 dB'
  const rounded = Math.abs(value) < 0.005 ? 0 : value
  const sign = rounded > 0 ? '+' : ''
  return `${sign}${rounded.toFixed(digits)} dB`
}

export function formatCompactDb(value: number): string {
  if (!Number.isFinite(value)) return '0'
  const rounded = Math.abs(value) < 0.005 ? 0 : value
  const sign = rounded > 0 ? '+' : ''
  return Number.isInteger(rounded) ? `${sign}${rounded}` : `${sign}${rounded.toFixed(1)}`
}
