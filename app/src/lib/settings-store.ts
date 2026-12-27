import { isTauri } from '@tauri-apps/api/core'
import { useSyncExternalStore } from 'react'
import { reportCaughtError, reportDiagnostic } from '@/lib/diagnostics'
import { ipc, ipcEvents } from '@/lib/ipc'

declare global {
  var __NONS_INITIAL_SETTINGS__: Record<string, string> | undefined
}

export type SettingsStoreStatus = 'idle' | 'loading' | 'ready' | 'error'

/** Mirror key retained in localStorage exclusively to prevent first-frame theme flash. */
export const THEME_MIRROR_KEY = 'nons-theme'

/** Legacy localStorage setting keys migrated once into SQLite `settings`. */
export const LEGACY_SETTING_KEYS = [
  'nons-theme',
  'nons-font-settings',
  'nons-glass-effect',
  'nons-interface-density',
  'nons-motion-mode',
  'nons-playback-bar-mode',
  'nons-shortcut-settings',
  'nons-track-double-click',
  'nons-welcome-completed-v1',
  'nons-media-library-provider-v1',
  'nons-search-history',
  'nons-lyrics-background-speed',
  'nons-lyrics-background-renderer',
  'nons-lyrics-background-static',
  'nons-lyrics-offset-ms',
  'nons-lyrics-auto-blur',
  'nons-lyrics-font-weight',
  'nons-lyrics-font-scale',
  'nons-desktop-lyrics-font-scale',
  'nons-desktop-lyrics-font-weight',
  'nons-desktop-lyrics-double-line',
  'nons-desktop-lyrics-translation',
  'nons-desktop-lyrics-pronunciation',
  'nons-desktop-lyrics-sung-color'
] as const

const LEGACY_FAVORITES_PREFIX = 'nons:music:favorites:v2:'

const listeners = new Set<() => void>()
const statusListeners = new Set<() => void>()
const keyListeners = new Map<string, Set<() => void>>()
const warnedPreReadyKeys = new Set<string>()
let values: Record<string, string> = {}
let status: SettingsStoreStatus = 'idle'
let hydratedFromInjection = false
let inFlightPatches: Map<string, string | null> | null = null
let initPromise: Promise<void> | undefined
let eventCleanup: (() => void) | undefined

function notifyKeys(keys: Iterable<string>) {
  const notified = new Set<() => void>()
  for (const key of keys) {
    const set = keyListeners.get(key)
    if (!set) continue
    for (const listener of set) {
      if (notified.has(listener)) continue
      notified.add(listener)
      listener()
    }
  }
  for (const listener of listeners) {
    if (notified.has(listener)) continue
    notified.add(listener)
    listener()
  }
}

function setStatus(next: SettingsStoreStatus) {
  if (status === next) return
  status = next
  for (const listener of statusListeners) listener()
  for (const listener of listeners) listener()
}

function mirrorTheme(value: string | null | undefined) {
  try {
    const storage = globalThis.localStorage
    if (!storage) return
    if (value === 'light' || value === 'dark' || value === 'system') {
      storage.setItem(THEME_MIRROR_KEY, value)
    } else if (value === null) {
      storage.removeItem(THEME_MIRROR_KEY)
    }
  } catch (cause) {
    reportCaughtError('settings.themeMirror.write', cause, { level: 'warn' })
  }
}

function consumeInjectedSettings(): boolean {
  const raw = (globalThis as { __NONS_INITIAL_SETTINGS__?: unknown }).__NONS_INITIAL_SETTINGS__
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return false
  const seeded: Record<string, string> = {}
  for (const [key, value] of Object.entries(raw as Record<string, unknown>)) {
    if (typeof value === 'string') seeded[key] = value
  }
  try {
    delete (globalThis as { __NONS_INITIAL_SETTINGS__?: unknown }).__NONS_INITIAL_SETTINGS__
  } catch {
    ;(globalThis as { __NONS_INITIAL_SETTINGS__?: unknown }).__NONS_INITIAL_SETTINGS__ = undefined
  }
  values = seeded
  hydratedFromInjection = true
  status = 'ready'
  if (THEME_MIRROR_KEY in values) mirrorTheme(values[THEME_MIRROR_KEY])
  return true
}

// Desktop WebViews inject a read-only SQLite frontend settings snapshot via Tauri
// `initialization_script` so module evaluation and frame 0 read real values synchronously.
consumeInjectedSettings()

function applyPatchLocal(patch: Record<string, string | null | undefined>) {
  const changed: string[] = []
  let next: Record<string, string> | undefined
  for (const [key, raw] of Object.entries(patch)) {
    if (raw === undefined) continue
    inFlightPatches?.set(key, raw)
    const prev = values[key]
    if (raw === null) {
      if (!(key in values)) continue
      next ??= { ...values }
      delete next[key]
      changed.push(key)
      if (key === THEME_MIRROR_KEY) mirrorTheme(null)
    } else if (prev !== raw) {
      next ??= { ...values }
      next[key] = raw
      changed.push(key)
      if (key === THEME_MIRROR_KEY) mirrorTheme(raw)
    }
  }
  if (!next || !changed.length) return
  values = next
  notifyKeys(changed)
}

function collectLegacySettings(): { entries: Record<string, string>; removeKeys: string[] } {
  const entries: Record<string, string> = {}
  const removeKeys: string[] = []
  try {
    const storage = globalThis.localStorage
    if (!storage) return { entries, removeKeys }
    for (const key of LEGACY_SETTING_KEYS) {
      const value = storage.getItem(key)
      if (value === null) continue
      entries[key] = value
      if (key !== THEME_MIRROR_KEY) removeKeys.push(key)
    }
  } catch (cause) {
    reportCaughtError('settings.legacy.read', cause, { level: 'warn' })
  }
  return { entries, removeKeys }
}

function removeLegacyKeys(keys: readonly string[]) {
  try {
    const storage = globalThis.localStorage
    if (!storage) return
    for (const key of keys) {
      if (key === THEME_MIRROR_KEY) continue
      storage.removeItem(key)
    }
  } catch (cause) {
    reportCaughtError('settings.legacy.cleanup', cause, { level: 'warn' })
  }
}

/** Drop legacy 4MB favorites snapshots from localStorage without migrating them. */
export function cleanupLegacyFavoritesStorage() {
  try {
    const storage = globalThis.localStorage
    if (!storage) return
    const toRemove: string[] = []
    for (let i = 0; i < storage.length; i++) {
      const key = storage.key(i)
      if (key && key.startsWith(LEGACY_FAVORITES_PREFIX)) toRemove.push(key)
    }
    for (const key of toRemove) storage.removeItem(key)
  } catch (cause) {
    reportCaughtError('settings.legacyFavorites.cleanup', cause, { level: 'warn' })
  }
}

export function getSettingsStatus(): SettingsStoreStatus {
  return status
}

export function subscribeSettingsStatus(listener: () => void): () => void {
  statusListeners.add(listener)
  return () => {
    statusListeners.delete(listener)
  }
}

export function useSettingsStatus(): SettingsStoreStatus {
  return useSyncExternalStore(subscribeSettingsStatus, getSettingsStatus)
}

export function isSettingsInitialized() {
  return status === 'ready'
}

export function getSetting(key: string): string | null {
  if ((status === 'idle' || status === 'loading') && isTauri() && !warnedPreReadyKeys.has(key)) {
    warnedPreReadyKeys.add(key)
    reportDiagnostic({
      level: 'warn',
      command: 'settings_get',
      operation: 'settings.read_before_ready',
      code: 'notReady',
      message: `Setting "${key}" read while SettingsStore status is "${status}"`
    })
  }
  return Object.prototype.hasOwnProperty.call(values, key) ? values[key] : null
}

export function getSettingsSnapshot(): Readonly<Record<string, string>> {
  return values
}

export function subscribeSettings(listener: () => void): () => void {
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
  }
}

export function subscribeSetting(key: string, listener: () => void): () => void {
  let set = keyListeners.get(key)
  if (!set) {
    set = new Set()
    keyListeners.set(key, set)
  }
  set.add(listener)
  return () => {
    const current = keyListeners.get(key)
    if (!current) return
    current.delete(listener)
    if (current.size === 0) keyListeners.delete(key)
  }
}

export function useSetting(key: string): string | null {
  return useSyncExternalStore(
    (listener) => subscribeSetting(key, listener),
    () => getSetting(key)
  )
}

export function patchSettings(patch: Record<string, string | null>) {
  applyPatchLocal(patch)
  if (!isTauri()) return Promise.resolve(patch)
  return ipc.settingsPatch(patch).catch((cause) => {
    reportCaughtError('settings.patch', cause)
    throw cause
  })
}

export function setSetting(key: string, value: string | null) {
  return patchSettings({ [key]: value })
}

export function removeSetting(key: string) {
  return setSetting(key, null)
}

function mergeSnapshotWithOverlay(
  snapshot: Record<string, string>,
  overlay: ReadonlyMap<string, string | null> | null
) {
  const merged: Record<string, string> = { ...snapshot }
  if (overlay) {
    for (const [key, raw] of overlay) {
      if (raw === null) delete merged[key]
      else merged[key] = raw
    }
  }
  const changed = new Set<string>()
  for (const key of new Set([...Object.keys(values), ...Object.keys(merged)])) {
    if (values[key] !== merged[key]) changed.add(key)
  }
  values = merged
  if (THEME_MIRROR_KEY in values) mirrorTheme(values[THEME_MIRROR_KEY])
  return changed
}

/**
 * Bootstrap settings from SQLite, migrate any legacy localStorage keys once,
 * and subscribe to cross-window `settings-changed-event` updates.
 */
export function initializeSettingsStore(): Promise<void> {
  if (initPromise) return initPromise
  if (!hydratedFromInjection) setStatus('loading')
  const overlay = new Map<string, string | null>()
  inFlightPatches = overlay

  initPromise = (async () => {
    try {
      cleanupLegacyFavoritesStorage()
      if (!isTauri()) {
        if (!hydratedFromInjection) {
          const { entries } = collectLegacySettings()
          const changed = mergeSnapshotWithOverlay(entries, overlay)
          inFlightPatches = null
          setStatus('ready')
          if (changed.size > 0) notifyKeys(changed)
          return
        }
        inFlightPatches = null
        return
      }
      try {
        const unlisten = await ipcEvents.settingsChangedEvent.listen(({ payload }) => {
          if (payload?.patch) applyPatchLocal(payload.patch)
        })
        eventCleanup?.()
        eventCleanup = unlisten
      } catch (cause) {
        reportCaughtError('settings.subscribe', cause)
      }

      let importedCount = 0
      const { entries, removeKeys } = collectLegacySettings()
      if (Object.keys(entries).length > 0) {
        try {
          importedCount = await ipc.settingsImportLegacy(entries)
          removeLegacyKeys(removeKeys)
        } catch (cause) {
          reportCaughtError('settings.legacy.import', cause, { level: 'warn' })
        }
      }

      if (!hydratedFromInjection || importedCount > 0) {
        try {
          const snapshot = await ipc.settingsSnapshot()
          const changed = mergeSnapshotWithOverlay(snapshot, overlay)
          inFlightPatches = null
          setStatus('ready')
          if (changed.size > 0) notifyKeys(changed)
        } catch (cause) {
          reportCaughtError('settings.snapshot', cause)
          inFlightPatches = null
          if (!hydratedFromInjection) setStatus('error')
        }
      } else {
        inFlightPatches = null
      }
    } finally {
      if (inFlightPatches === overlay) inFlightPatches = null
    }
  })()
  return initPromise
}

/**
 * Mount a WebView entry point immediately when Rust injected initial settings,
 * or wait for the async SQLite snapshot on platforms without injection (e.g. Android).
 */
export function mountWithSettings(mount: () => void) {
  if (status === 'ready') {
    void initializeSettingsStore()
    mount()
    return
  }
  void initializeSettingsStore().finally(mount)
}

export function disposeSettingsStore() {
  eventCleanup?.()
  eventCleanup = undefined
  initPromise = undefined
  inFlightPatches = null
}

/** Test-only helper to seed or clear in-memory settings state. */
export function __resetSettingsStoreForTests(
  seed: Record<string, string> = {},
  options?: { status?: SettingsStoreStatus; consumeGlobal?: boolean }
) {
  disposeSettingsStore()
  warnedPreReadyKeys.clear()
  hydratedFromInjection = false
  if (options?.consumeGlobal && consumeInjectedSettings()) {
    notifyKeys(Object.keys(values))
    return
  }
  const previousKeys = Object.keys(values)
  values = { ...seed }
  status = options?.status ?? (Object.keys(seed).length > 0 ? 'ready' : 'idle')
  notifyKeys(new Set([...previousKeys, ...Object.keys(seed)]))
}
