import { useSyncExternalStore } from 'react'
import { reportCaughtError } from '@/lib/diagnostics'
import { getSetting, setSetting, subscribeSetting } from '@/lib/settings-store'

export type TrackDoubleClickAction = 'play' | 'next'
export type TrackDoubleClickScope = 'single' | 'queue'
export interface TrackDoubleClickSettings {
  action: TrackDoubleClickAction
  scope: TrackDoubleClickScope
}

const storageKey = 'nons-track-double-click'
const defaultSettings: TrackDoubleClickSettings = { action: 'play', scope: 'queue' }

function isAction(value: unknown): value is TrackDoubleClickAction {
  return value === 'play' || value === 'next'
}
function isScope(value: unknown): value is TrackDoubleClickScope {
  return value === 'single' || value === 'queue'
}

let cachedRaw: string | null | undefined
let cachedSettings: TrackDoubleClickSettings = defaultSettings

function parseSettings(raw: string | null): TrackDoubleClickSettings {
  if (!raw) return defaultSettings
  try {
    const value: unknown = JSON.parse(raw)
    if (value && typeof value === 'object') {
      const candidate = value as Record<string, unknown>
      return {
        action: isAction(candidate.action) ? candidate.action : defaultSettings.action,
        scope: isScope(candidate.scope) ? candidate.scope : defaultSettings.scope
      }
    }
  } catch (cause) {
    reportCaughtError('app/src/features/playback/track/use-track-double-click.ts', cause)
  }
  return defaultSettings
}

const subscribe = (listener: () => void) => subscribeSetting(storageKey, listener)

function updateSettings(value: Partial<TrackDoubleClickSettings>) {
  const current = getTrackDoubleClickSettings()
  const next = {
    action: isAction(value.action) ? value.action : current.action,
    scope: isScope(value.scope) ? value.scope : current.scope
  }
  if (next.action === current.action && next.scope === current.scope) return
  cachedRaw = JSON.stringify(next)
  cachedSettings = next
  void setSetting(storageKey, cachedRaw)
}

export function getTrackDoubleClickSettings(): Readonly<TrackDoubleClickSettings> {
  const raw = getSetting(storageKey)
  if (raw !== cachedRaw) {
    cachedRaw = raw
    cachedSettings = parseSettings(raw)
  }
  return cachedSettings
}

export function useTrackDoubleClickSettings() {
  return [useSyncExternalStore(subscribe, getTrackDoubleClickSettings), updateSettings] as const
}
