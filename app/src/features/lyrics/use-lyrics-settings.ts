import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { reportCaughtError } from '@/lib/diagnostics'
import { nativeCall } from '@/lib/player'
import { isAndroid } from '@/lib/platform'
import {
  getSetting,
  initializeSettingsStore,
  isSettingsInitialized,
  setSetting,
  subscribeSettings
} from '@/lib/settings-store'
import { useSyncExternalStore } from 'react'

const storageKey = 'nons-lyrics-background-speed'
const rendererStorageKey = 'nons-lyrics-background-renderer'
const staticStorageKey = 'nons-lyrics-background-static'
const offsetStorageKey = 'nons-lyrics-offset-ms'
const blurStorageKey = 'nons-lyrics-auto-blur'
const weightStorageKey = 'nons-lyrics-font-weight'
const scaleStorageKey = 'nons-lyrics-font-scale'
const desktopLyricsFontScaleStorageKey = 'nons-desktop-lyrics-font-scale'
const desktopLyricsFontWeightStorageKey = 'nons-desktop-lyrics-font-weight'
const desktopLyricsDoubleLineStorageKey = 'nons-desktop-lyrics-double-line'
const desktopLyricsTranslationStorageKey = 'nons-desktop-lyrics-translation'
const desktopLyricsPronunciationStorageKey = 'nons-desktop-lyrics-pronunciation'
const desktopLyricsSungColorStorageKey = 'nons-desktop-lyrics-sung-color'

export const defaultBackgroundSpeed = 0.5
export const backgroundRendererValues = [
  'blur',
  'mesh-gradient',
  'pixi',
  'isolation',
  'titanium'
] as const
export type BackgroundRendererKind = (typeof backgroundRendererValues)[number]
export const defaultBackgroundRenderer: BackgroundRendererKind = 'blur'
export const defaultStaticBackground = false
export const defaultLyricsOffsetMs = -200
export const minLyricsFontScale = 0.7
export const maxLyricsFontScale = 1.6
export const defaultLyricsFontScale = 1
export const minLyricsFontWeight = 100
export const maxLyricsFontWeight = 900
export const defaultLyricsFontWeight = 700
export const defaultDesktopLyricsSungColor = '#87afff'
const colorPattern = /^#[0-9a-f]{6}$/i
const listeners = new Set<() => void>()
const runsInNativeOffset = typeof window !== 'undefined' && isTauri() && !isAndroid()

function readNumber(key: string, fallback: number, valid: (value: number) => boolean) {
  const stored = getSetting(key)
  const value = stored === null ? NaN : Number(stored)
  return valid(value) ? value : fallback
}

function readChoice<T extends string>(
  key: string,
  fallback: T,
  valid: (value: string) => value is T
) {
  const stored = getSetting(key)
  return stored !== null && valid(stored) ? stored : fallback
}

function readBoolean(key: string, fallback: boolean) {
  const stored = getSetting(key)
  return stored === 'true' || stored === 'false' ? stored === 'true' : fallback
}

function readColor(key: string, fallback: string) {
  const stored = getSetting(key)
  return stored && colorPattern.test(stored) ? stored.toLowerCase() : fallback
}

function isBackgroundRenderer(value: string): value is BackgroundRendererKind {
  return (backgroundRendererValues as readonly string[]).includes(value)
}

const initialSettingsReady =
  typeof isSettingsInitialized === 'function' ? isSettingsInitialized() : true

let backgroundSpeed = initialSettingsReady
  ? readNumber(
      storageKey,
      defaultBackgroundSpeed,
      (value) => Number.isFinite(value) && value >= 0 && value <= 4
    )
  : defaultBackgroundSpeed
let backgroundRenderer = initialSettingsReady
  ? readChoice(rendererStorageKey, defaultBackgroundRenderer, isBackgroundRenderer)
  : defaultBackgroundRenderer
let staticBackground = initialSettingsReady
  ? readBoolean(staticStorageKey, defaultStaticBackground)
  : defaultStaticBackground
let lyricsOffsetMs =
  runsInNativeOffset || !initialSettingsReady
    ? defaultLyricsOffsetMs
    : readNumber(
        offsetStorageKey,
        defaultLyricsOffsetMs,
        (value) => Number.isInteger(value) && value >= -60000 && value <= 60000
      )
let lyricsOffsetTarget = lyricsOffsetMs
let offsetRequest = 0
let offsetPending = 0
let offsetEventVersion = 0
let offsetSave: Promise<void> = Promise.resolve()
let autoBlur = initialSettingsReady ? readBoolean(blurStorageKey, !isAndroid()) : !isAndroid()
let fontWeight = initialSettingsReady
  ? readNumber(
      weightStorageKey,
      defaultLyricsFontWeight,
      (value) =>
        Number.isInteger(value) && value >= minLyricsFontWeight && value <= maxLyricsFontWeight
    )
  : defaultLyricsFontWeight
let fontScale = initialSettingsReady
  ? readNumber(
      scaleStorageKey,
      defaultLyricsFontScale,
      (value) =>
        Number.isFinite(value) && value >= minLyricsFontScale && value <= maxLyricsFontScale
    )
  : defaultLyricsFontScale
let desktopLyricsFontScale = initialSettingsReady
  ? readNumber(
      desktopLyricsFontScaleStorageKey,
      defaultLyricsFontScale,
      (value) =>
        Number.isFinite(value) && value >= minLyricsFontScale && value <= maxLyricsFontScale
    )
  : defaultLyricsFontScale
let desktopLyricsFontWeight = initialSettingsReady
  ? readNumber(
      desktopLyricsFontWeightStorageKey,
      defaultLyricsFontWeight,
      (value) =>
        Number.isInteger(value) && value >= minLyricsFontWeight && value <= maxLyricsFontWeight
    )
  : defaultLyricsFontWeight
let showDesktopLyricsDoubleLine = initialSettingsReady
  ? readBoolean(desktopLyricsDoubleLineStorageKey, true)
  : true
let showDesktopLyricsTranslation = initialSettingsReady
  ? readBoolean(desktopLyricsTranslationStorageKey, true)
  : true
let showDesktopLyricsPronunciation = initialSettingsReady
  ? readBoolean(desktopLyricsPronunciationStorageKey, true)
  : true
let desktopLyricsSungColor = initialSettingsReady
  ? readColor(desktopLyricsSungColorStorageKey, defaultDesktopLyricsSungColor)
  : defaultDesktopLyricsSungColor

function validLyricsOffset(value: number) {
  return Number.isInteger(value) && value >= -60000 && value <= 60000
}

function saveOffsetToStorage(value: number) {
  void setSetting(offsetStorageKey, String(value))
}

function applyLyricsOffset(value: number, updateTarget = true) {
  if (!validLyricsOffset(value)) return
  if (updateTarget) lyricsOffsetTarget = value
  saveOffsetToStorage(value)
  if (value === lyricsOffsetMs) return
  lyricsOffsetMs = value
  listeners.forEach((notify) => notify())
}

async function initializeNativeLyricsOffset() {
  if (typeof initializeSettingsStore === 'function') {
    await initializeSettingsStore()
  }
  const legacyLyricsOffsetMs = readNumber(
    offsetStorageKey,
    defaultLyricsOffsetMs,
    (value) => Number.isInteger(value) && value >= -60000 && value <= 60000
  )
  let eventVersion = offsetEventVersion
  try {
    await listen<number>('lyric-global-offset-changed', ({ payload }) => {
      offsetEventVersion += 1
      applyLyricsOffset(payload, offsetPending === 0)
    })
  } catch (cause) {
    reportCaughtError('app/src/features/lyrics/use-lyrics-settings.ts', cause)
  }
  eventVersion = offsetEventVersion
  const requestVersion = offsetRequest
  try {
    const value = await nativeCall<number>('lyric_global_offset', {
      legacyOffsetMs: legacyLyricsOffsetMs
    })
    if (
      eventVersion === offsetEventVersion &&
      requestVersion === offsetRequest &&
      offsetPending === 0
    )
      applyLyricsOffset(value)
  } catch (cause) {
    reportCaughtError('app/src/features/lyrics/use-lyrics-settings.ts', cause)
  }
}

if (runsInNativeOffset) void initializeNativeLyricsOffset()

function reloadFromStore() {
  const nextBackgroundSpeed = readNumber(
    storageKey,
    defaultBackgroundSpeed,
    (value) => Number.isFinite(value) && value >= 0 && value <= 4
  )
  const nextBackgroundRenderer = readChoice(
    rendererStorageKey,
    defaultBackgroundRenderer,
    isBackgroundRenderer
  )
  const nextStaticBackground = readBoolean(staticStorageKey, defaultStaticBackground)
  const nextLyricsOffsetMs = runsInNativeOffset
    ? lyricsOffsetMs
    : readNumber(
        offsetStorageKey,
        defaultLyricsOffsetMs,
        (value) => Number.isInteger(value) && value >= -60000 && value <= 60000
      )
  const nextAutoBlur = readBoolean(blurStorageKey, !isAndroid())
  const nextFontWeight = readNumber(
    weightStorageKey,
    defaultLyricsFontWeight,
    (value) =>
      Number.isInteger(value) && value >= minLyricsFontWeight && value <= maxLyricsFontWeight
  )
  const nextFontScale = readNumber(
    scaleStorageKey,
    defaultLyricsFontScale,
    (value) => Number.isFinite(value) && value >= minLyricsFontScale && value <= maxLyricsFontScale
  )
  const nextDesktopLyricsFontScale = readNumber(
    desktopLyricsFontScaleStorageKey,
    defaultLyricsFontScale,
    (value) => Number.isFinite(value) && value >= minLyricsFontScale && value <= maxLyricsFontScale
  )
  const nextDesktopLyricsFontWeight = readNumber(
    desktopLyricsFontWeightStorageKey,
    defaultLyricsFontWeight,
    (value) =>
      Number.isInteger(value) && value >= minLyricsFontWeight && value <= maxLyricsFontWeight
  )
  const nextShowDesktopLyricsDoubleLine = readBoolean(desktopLyricsDoubleLineStorageKey, true)
  const nextShowDesktopLyricsTranslation = readBoolean(desktopLyricsTranslationStorageKey, true)
  const nextShowDesktopLyricsPronunciation = readBoolean(desktopLyricsPronunciationStorageKey, true)
  const nextDesktopLyricsSungColor = readColor(
    desktopLyricsSungColorStorageKey,
    defaultDesktopLyricsSungColor
  )
  if (
    nextBackgroundSpeed === backgroundSpeed &&
    nextBackgroundRenderer === backgroundRenderer &&
    nextStaticBackground === staticBackground &&
    nextLyricsOffsetMs === lyricsOffsetMs &&
    nextAutoBlur === autoBlur &&
    nextFontWeight === fontWeight &&
    nextFontScale === fontScale &&
    nextDesktopLyricsFontScale === desktopLyricsFontScale &&
    nextDesktopLyricsFontWeight === desktopLyricsFontWeight &&
    nextShowDesktopLyricsDoubleLine === showDesktopLyricsDoubleLine &&
    nextShowDesktopLyricsTranslation === showDesktopLyricsTranslation &&
    nextShowDesktopLyricsPronunciation === showDesktopLyricsPronunciation &&
    nextDesktopLyricsSungColor === desktopLyricsSungColor
  )
    return
  backgroundSpeed = nextBackgroundSpeed
  backgroundRenderer = nextBackgroundRenderer
  staticBackground = nextStaticBackground
  lyricsOffsetMs = nextLyricsOffsetMs
  if (!runsInNativeOffset) lyricsOffsetTarget = nextLyricsOffsetMs
  autoBlur = nextAutoBlur
  fontWeight = nextFontWeight
  fontScale = nextFontScale
  desktopLyricsFontScale = nextDesktopLyricsFontScale
  desktopLyricsFontWeight = nextDesktopLyricsFontWeight
  showDesktopLyricsDoubleLine = nextShowDesktopLyricsDoubleLine
  showDesktopLyricsTranslation = nextShowDesktopLyricsTranslation
  showDesktopLyricsPronunciation = nextShowDesktopLyricsPronunciation
  desktopLyricsSungColor = nextDesktopLyricsSungColor
  listeners.forEach((notify) => notify())
}

subscribeSettings(reloadFromStore)

function subscribe(listener: () => void) {
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
  }
}

function setBackgroundSpeed(value: number) {
  if (!Number.isFinite(value)) return
  backgroundSpeed = Math.max(0, Math.min(4, value))
  void setSetting(storageKey, String(backgroundSpeed))
  listeners.forEach((notify) => notify())
}

function setBackgroundRenderer(value: BackgroundRendererKind) {
  if (!isBackgroundRenderer(value) || value === backgroundRenderer) return
  backgroundRenderer = value
  void setSetting(rendererStorageKey, value)
  listeners.forEach((notify) => notify())
}

function setStaticBackground(value: boolean) {
  if (value === staticBackground) return
  staticBackground = value
  void setSetting(staticStorageKey, String(value))
  listeners.forEach((notify) => notify())
}

function setLyricsOffsetMs(value: number) {
  if (!validLyricsOffset(value) || value === lyricsOffsetTarget) return
  lyricsOffsetTarget = value
  if (!runsInNativeOffset) {
    lyricsOffsetMs = value
    saveOffsetToStorage(value)
    listeners.forEach((notify) => notify())
    return
  }
  const request = ++offsetRequest
  offsetPending += 1
  offsetSave = offsetSave
    .catch(() => undefined)
    .then(async () => {
      try {
        applyLyricsOffset(
          await nativeCall<number>('set_lyric_global_offset', { offsetMs: value }),
          request === offsetRequest
        )
      } catch (cause) {
        reportCaughtError('app/src/features/lyrics/use-lyrics-settings.ts', cause)
        if (request !== offsetRequest) return
        const eventVersion = offsetEventVersion
        try {
          const current = await nativeCall<number>('lyric_global_offset')
          if (request === offsetRequest && eventVersion === offsetEventVersion) {
            offsetEventVersion += 1
            applyLyricsOffset(current)
          }
        } catch (readCause) {
          reportCaughtError('app/src/features/lyrics/use-lyrics-settings.ts', readCause)
        }
      } finally {
        offsetPending -= 1
      }
    })
}

function setAutoBlur(value: boolean) {
  if (value === autoBlur) return
  autoBlur = value
  void setSetting(blurStorageKey, String(value))
  listeners.forEach((notify) => notify())
}

function setFontWeight(value: number) {
  if (
    !Number.isInteger(value) ||
    value < minLyricsFontWeight ||
    value > maxLyricsFontWeight ||
    value === fontWeight
  )
    return
  fontWeight = value
  void setSetting(weightStorageKey, String(value))
  listeners.forEach((notify) => notify())
}

function setFontScale(value: number) {
  if (!Number.isFinite(value)) return
  const clamped =
    Math.round(Math.max(minLyricsFontScale, Math.min(maxLyricsFontScale, value)) * 100) / 100
  if (clamped === fontScale) return
  fontScale = clamped
  void setSetting(scaleStorageKey, String(clamped))
  listeners.forEach((notify) => notify())
}

function setDesktopLyricsFontScale(value: number) {
  if (!Number.isFinite(value)) return
  const clamped =
    Math.round(Math.max(minLyricsFontScale, Math.min(maxLyricsFontScale, value)) * 100) / 100
  if (clamped === desktopLyricsFontScale) return
  desktopLyricsFontScale = clamped
  void setSetting(desktopLyricsFontScaleStorageKey, String(clamped))
  listeners.forEach((notify) => notify())
}

function setDesktopLyricsFontWeight(value: number) {
  if (
    !Number.isInteger(value) ||
    value < minLyricsFontWeight ||
    value > maxLyricsFontWeight ||
    value === desktopLyricsFontWeight
  )
    return
  desktopLyricsFontWeight = value
  void setSetting(desktopLyricsFontWeightStorageKey, String(value))
  listeners.forEach((notify) => notify())
}

function setShowDesktopLyricsDoubleLine(value: boolean) {
  if (value === showDesktopLyricsDoubleLine) return
  showDesktopLyricsDoubleLine = value
  void setSetting(desktopLyricsDoubleLineStorageKey, String(value))
  listeners.forEach((notify) => notify())
}

function setShowDesktopLyricsTranslation(value: boolean) {
  if (value === showDesktopLyricsTranslation) return
  showDesktopLyricsTranslation = value
  void setSetting(desktopLyricsTranslationStorageKey, String(value))
  listeners.forEach((notify) => notify())
}

function setShowDesktopLyricsPronunciation(value: boolean) {
  if (value === showDesktopLyricsPronunciation) return
  showDesktopLyricsPronunciation = value
  void setSetting(desktopLyricsPronunciationStorageKey, String(value))
  listeners.forEach((notify) => notify())
}

function setDesktopLyricsSungColor(value: string) {
  const normalized = value.trim().toLowerCase()
  if (!colorPattern.test(normalized) || normalized === desktopLyricsSungColor) return
  desktopLyricsSungColor = normalized
  void setSetting(desktopLyricsSungColorStorageKey, normalized)
  listeners.forEach((notify) => notify())
}

export function useLyricsSettings() {
  const speed = useSyncExternalStore(subscribe, () => backgroundSpeed)
  const renderer = useSyncExternalStore(subscribe, () => backgroundRenderer)
  const isStatic = useSyncExternalStore(subscribe, () => staticBackground)
  const offset = useSyncExternalStore(subscribe, () => lyricsOffsetMs)
  const blur = useSyncExternalStore(subscribe, () => autoBlur)
  const weight = useSyncExternalStore(subscribe, () => fontWeight)
  const scale = useSyncExternalStore(subscribe, () => fontScale)
  const desktopScale = useSyncExternalStore(subscribe, () => desktopLyricsFontScale)
  const desktopWeight = useSyncExternalStore(subscribe, () => desktopLyricsFontWeight)
  const desktopDoubleLine = useSyncExternalStore(subscribe, () => showDesktopLyricsDoubleLine)
  const desktopTranslation = useSyncExternalStore(subscribe, () => showDesktopLyricsTranslation)
  const desktopPronunciation = useSyncExternalStore(subscribe, () => showDesktopLyricsPronunciation)
  const desktopSungColor = useSyncExternalStore(subscribe, () => desktopLyricsSungColor)
  return {
    backgroundSpeed: speed,
    setBackgroundSpeed,
    backgroundRenderer: renderer,
    setBackgroundRenderer,
    staticBackground: isStatic,
    setStaticBackground,
    lyricsOffsetMs: offset,
    setLyricsOffsetMs,
    autoBlur: blur,
    setAutoBlur,
    fontWeight: weight,
    setFontWeight,
    fontScale: scale,
    setFontScale,
    desktopLyricsFontScale: desktopScale,
    setDesktopLyricsFontScale,
    desktopLyricsFontWeight: desktopWeight,
    setDesktopLyricsFontWeight,
    showDesktopLyricsDoubleLine: desktopDoubleLine,
    setShowDesktopLyricsDoubleLine,
    showDesktopLyricsTranslation: desktopTranslation,
    setShowDesktopLyricsTranslation,
    showDesktopLyricsPronunciation: desktopPronunciation,
    setShowDesktopLyricsPronunciation,
    desktopLyricsSungColor: desktopSungColor,
    setDesktopLyricsSungColor
  }
}
