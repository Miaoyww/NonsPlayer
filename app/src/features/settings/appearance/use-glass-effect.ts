import { isAndroid } from '@/lib/platform'
import { getSetting, setSetting, subscribeSetting } from '@/lib/settings-store'
import { useSyncExternalStore } from 'react'

const storageKey = 'nons-glass-effect'

function readEnabled() {
  const stored = getSetting(storageKey)
  if (stored === 'on') return true
  if (stored === 'off') return false
  return !isAndroid()
}

function apply() {
  if (readEnabled()) delete document.documentElement.dataset.glassEffect
  else document.documentElement.dataset.glassEffect = 'off'
}

export function initializeGlassEffect() {
  apply()
}

subscribeSetting(storageKey, apply)

const subscribe = (listener: () => void) => subscribeSetting(storageKey, listener)

function setEnabled(value: boolean) {
  if (value === readEnabled()) return
  void setSetting(storageKey, value ? 'on' : 'off')
}

export function useGlassEffect() {
  return [useSyncExternalStore(subscribe, readEnabled), setEnabled] as const
}
