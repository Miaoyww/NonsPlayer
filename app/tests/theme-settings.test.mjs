import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import ts from 'typescript'

const source = readFileSync(
  new URL('../src/features/settings/appearance/use-theme.ts', import.meta.url),
  'utf8'
)
const compiled = ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.CommonJS }
}).outputText

function createClassList() {
  const classes = new Set()
  return {
    toggle(name, force) {
      if (force === undefined) {
        if (classes.has(name)) classes.delete(name)
        else classes.add(name)
        return classes.has(name)
      }
      if (force) classes.add(name)
      else classes.delete(name)
      return Boolean(force)
    },
    contains: (name) => classes.has(name)
  }
}

function session({ setting, mirror, systemDark = true, storageFailure = false } = {}) {
  const values = new Map(setting === undefined ? [] : [['nons-theme', setting]])
  let mirrorValue = mirror ?? null
  const settingSubs = new Set()
  const mediaListeners = new Set()
  const media = {
    matches: systemDark,
    addEventListener: (type, fn) => {
      if (type === 'change') mediaListeners.add(fn)
    },
    removeEventListener: (type, fn) => mediaListeners.delete(fn)
  }
  const classList = createClassList()
  const style = {}
  const settingsStore = {
    THEME_MIRROR_KEY: 'nons-theme',
    getSetting: (key) => values.get(key) ?? null,
    setSetting: async (key, value) => {
      values.set(key, value)
      settingSubs.forEach((fn) => fn())
    },
    subscribeSetting: (_key, fn) => {
      settingSubs.add(fn)
      return () => settingSubs.delete(fn)
    }
  }
  const exports = {}
  runInNewContext(compiled, {
    exports,
    require: (name) => {
      if (name === '@/lib/settings-store') return settingsStore
      if (name === 'react') return { useEffect: () => {}, useSyncExternalStore: () => undefined }
      if (name === '@/lib/diagnostics') return {}
      return undefined
    },
    window: { matchMedia: () => media },
    document: { documentElement: { classList, style } },
    localStorage: {
      getItem: (key) => {
        if (storageFailure) throw Error('unavailable')
        return key === 'nons-theme' ? mirrorValue : null
      },
      setItem: (key, value) => {
        if (storageFailure) throw Error('unavailable')
        if (key === 'nons-theme') mirrorValue = value
      }
    }
  })
  return {
    ...exports,
    values,
    style,
    classList,
    media,
    get mirror() {
      return mirrorValue
    },
    setSystemDark(next) {
      media.matches = next
      mediaListeners.forEach((fn) => fn())
    },
    changeSetting(next) {
      values.set('nons-theme', next)
      settingSubs.forEach((fn) => fn())
    }
  }
}

test('theme applies before render and survives a recreated WebView without opening settings', () => {
  const state = session({ systemDark: true })
  assert.equal(state.classList.contains('dark'), false)
  state.initializeTheme()
  assert.equal(state.classList.contains('dark'), true)
  assert.equal(state.style.colorScheme, 'dark')

  // Background WebView release recreates the document: same persisted settings, fresh DOM.
  const recreated = session({ systemDark: true, mirror: state.mirror })
  recreated.initializeTheme()
  assert.equal(recreated.classList.contains('dark'), true)
  assert.equal(recreated.style.colorScheme, 'dark')
})

test('system theme follows prefers-color-scheme changes after initialization', () => {
  const state = session({ systemDark: true })
  state.initializeTheme()
  state.setSystemDark(false)
  assert.equal(state.classList.contains('dark'), false)
  assert.equal(state.style.colorScheme, 'light')
  state.setSystemDark(true)
  assert.equal(state.classList.contains('dark'), true)
  assert.equal(state.style.colorScheme, 'dark')
})

test('explicit theme settings override the OS and later setting changes re-apply', () => {
  const dark = session({ setting: 'dark', systemDark: false })
  dark.initializeTheme()
  assert.equal(dark.classList.contains('dark'), true)
  assert.equal(dark.style.colorScheme, 'dark')

  const light = session({ setting: 'light', systemDark: true })
  light.initializeTheme()
  assert.equal(light.classList.contains('dark'), false)
  assert.equal(light.style.colorScheme, 'light')

  light.changeSetting('system')
  assert.equal(light.classList.contains('dark'), true)
  light.changeSetting('light')
  assert.equal(light.classList.contains('dark'), false)
  dark.changeSetting(null)
  assert.equal(dark.classList.contains('dark'), false)
})

test('missing settings fall back to the localStorage mirror, then system, and unavailable storage is tolerated', () => {
  const mirrored = session({ mirror: 'dark', systemDark: false })
  mirrored.initializeTheme()
  assert.equal(mirrored.classList.contains('dark'), true)

  const unavailable = session({ systemDark: true, storageFailure: true })
  unavailable.initializeTheme()
  assert.equal(unavailable.classList.contains('dark'), true)
})
