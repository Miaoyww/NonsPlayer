import { reportCaughtError } from '@/lib/diagnostics'
import { getSetting, setSetting, subscribeSetting, THEME_MIRROR_KEY } from '@/lib/settings-store'
import { useEffect, useSyncExternalStore } from 'react'

export type Theme = 'light' | 'dark' | 'system'

function parseTheme(raw: string | null): Theme {
  if (raw === 'light' || raw === 'dark' || raw === 'system') return raw
  return 'system'
}

function readInitialMirror(): Theme {
  try {
    return parseTheme(globalThis.localStorage?.getItem(THEME_MIRROR_KEY) ?? null)
  } catch (cause) {
    reportCaughtError('app/src/features/settings/appearance/use-theme.ts', cause)
    return 'system'
  }
}

const subscribe = (listener: () => void) => subscribeSetting(THEME_MIRROR_KEY, listener)
const getSnapshot = () => {
  const stored = getSetting(THEME_MIRROR_KEY)
  return stored !== null ? parseTheme(stored) : readInitialMirror()
}

function applyTheme(value: Theme, media: MediaQueryList) {
  const dark = value === 'dark' || (value === 'system' && media.matches)
  document.documentElement.classList.toggle('dark', dark)
  document.documentElement.style.colorScheme = dark ? 'dark' : 'light'
}

function setTheme(value: Theme) {
  void setSetting(THEME_MIRROR_KEY, value)
}

let initialized = false

/**
 * Apply the persisted theme before the first React render and keep it in sync with
 * system/setting changes. Only settings and a few theme-aware pages mount
 * `useTheme()`, so a recreated main WebView (background release) would otherwise keep
 * the light default until one of those pages is opened.
 */
export function initializeTheme() {
  if (initialized) return
  if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return
  initialized = true
  const media = window.matchMedia('(prefers-color-scheme: dark)')
  const apply = () => applyTheme(getSnapshot(), media)
  apply()
  media.addEventListener('change', apply)
  subscribe(apply)
}

export function useTheme() {
  const value = useSyncExternalStore(subscribe, getSnapshot)

  useEffect(() => {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return
    const media = window.matchMedia('(prefers-color-scheme: dark)')
    const apply = () => applyTheme(value, media)
    apply()
    media.addEventListener('change', apply)
    return () => media.removeEventListener('change', apply)
  }, [value])

  return [value, setTheme] as const
}
