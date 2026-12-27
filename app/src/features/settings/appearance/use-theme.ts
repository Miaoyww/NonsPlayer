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

function setTheme(value: Theme) {
  void setSetting(THEME_MIRROR_KEY, value)
}

export function useTheme() {
  const value = useSyncExternalStore(subscribe, getSnapshot)

  useEffect(() => {
    const media = window.matchMedia('(prefers-color-scheme: dark)')
    const apply = () => {
      const dark = value === 'dark' || (value === 'system' && media.matches)
      document.documentElement.classList.toggle('dark', dark)
      document.documentElement.style.colorScheme = dark ? 'dark' : 'light'
    }
    apply()
    media.addEventListener('change', apply)
    return () => media.removeEventListener('change', apply)
  }, [value])

  return [value, setTheme] as const
}
