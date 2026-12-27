import { reportCaughtError } from '@/lib/diagnostics'
import { getSetting, setSetting, subscribeSetting } from '@/lib/settings-store'

export const defaultFontStack = '"Segoe UI Variable", "Segoe UI", "Microsoft YaHei", sans-serif'
export const fontSettingsKey = 'nons-font-settings'
export type FontSettings = { app: string; lyrics: string }

function validFamily(value: unknown): value is string {
  return typeof value === 'string' && value.length <= 256 && !/[\u0000-\u001f\u007f]/.test(value)
}

export function fontStack(family: string) {
  return family
    ? `"${family.replace(/\\/g, '\\\\').replace(/"/g, '\\"')}", ${defaultFontStack}`
    : defaultFontStack
}

function readSettings(): FontSettings {
  const raw = getSetting(fontSettingsKey)
  if (!raw) return { app: '', lyrics: '' }
  try {
    const saved: unknown = JSON.parse(raw)
    if (saved && typeof saved === 'object') {
      const value = saved as Partial<FontSettings>
      return {
        app: validFamily(value.app) ? value.app : '',
        lyrics: validFamily(value.lyrics) ? value.lyrics : ''
      }
    }
  } catch (cause) {
    reportCaughtError('app/src/features/settings/appearance/font-settings.ts', cause)
  }
  return { app: '', lyrics: '' }
}

function apply(current = readSettings()) {
  if (typeof document === 'undefined') return
  const style = document.documentElement.style
  style.setProperty('--nons-app-font', fontStack(current.app))
  style.setProperty(
    '--nons-lyrics-font',
    current.lyrics ? fontStack(current.lyrics) : 'var(--nons-app-font)'
  )
}

let cachedRaw: string | null | undefined
let cachedSettings: FontSettings = { app: '', lyrics: '' }

export function getFontSettings(): FontSettings {
  const raw = getSetting(fontSettingsKey)
  if (raw !== cachedRaw) {
    cachedRaw = raw
    cachedSettings = readSettings()
  }
  return cachedSettings
}

export function initializeFontSettings() {
  apply(getFontSettings())
}

subscribeSetting(fontSettingsKey, () => {
  apply(getFontSettings())
})

export function subscribeFontSettings(listener: () => void) {
  return subscribeSetting(fontSettingsKey, listener)
}

export function setFont(target: keyof FontSettings, family: string) {
  const current = getFontSettings()
  if (!validFamily(family) || current[target] === family) return
  const next = { ...current, [target]: family }
  cachedRaw = JSON.stringify(next)
  cachedSettings = next
  apply(next)
  void setSetting(fontSettingsKey, cachedRaw)
}
