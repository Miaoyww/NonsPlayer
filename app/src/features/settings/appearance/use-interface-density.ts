import { useSyncExternalStore } from 'react'
import { isAndroid } from '@/lib/platform'
import { getSetting, setSetting, subscribeSetting } from '@/lib/settings-store'

export type InterfaceDensity = 'standard' | 'mobile' | 'compact'
const storageKey = 'nons-interface-density'
const mobile = isAndroid()

function isMode(value: unknown): value is InterfaceDensity {
  return value === 'standard' || value === 'mobile' || value === 'compact'
}

function getMode(): InterfaceDensity {
  if (mobile) return 'mobile'
  const saved = getSetting(storageKey)
  return isMode(saved) ? saved : 'standard'
}

const subscribe = (listener: () => void) => subscribeSetting(storageKey, listener)

function setMode(value: InterfaceDensity) {
  if (mobile || !isMode(value) || value === getMode()) return
  void setSetting(storageKey, value)
}

export function useInterfaceDensity() {
  return [useSyncExternalStore(subscribe, getMode), setMode] as const
}
