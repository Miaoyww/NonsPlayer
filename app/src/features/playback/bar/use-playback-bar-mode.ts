import { useSyncExternalStore } from 'react'
import { isAndroid } from '@/lib/platform'
import { getSetting, setSetting, subscribeSetting } from '@/lib/settings-store'

export type PlaybackBarMode = 'collapsible' | 'persistent' | 'off'
const storageKey = 'nons-playback-bar-mode'

function isMode(value: unknown): value is PlaybackBarMode {
  return value === 'collapsible' || value === 'persistent' || value === 'off'
}

function getMode(): PlaybackBarMode {
  if (isAndroid()) return 'persistent'
  const saved = getSetting(storageKey)
  return isMode(saved) ? saved : 'collapsible'
}

const subscribe = (listener: () => void) => subscribeSetting(storageKey, listener)

function setMode(value: PlaybackBarMode) {
  if (isAndroid()) return
  if (!isMode(value) || value === getMode()) return
  void setSetting(storageKey, value)
}

export function usePlaybackBarMode() {
  return [useSyncExternalStore(subscribe, getMode), setMode] as const
}
