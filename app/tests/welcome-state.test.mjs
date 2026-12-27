import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import ts from 'typescript'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'

function loadTs(relativePath, modules) {
  const source = readFileSync(new URL(relativePath, import.meta.url), 'utf8')
  const { outputText } = ts.transpileModule(source, {
    compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX }
  })
  const exports = {}
  const listeners = new Map()
  const window = {
    addEventListener(type, fn) {
      const set = listeners.get(type) ?? new Set()
      set.add(fn)
      listeners.set(type, set)
    },
    removeEventListener(type, fn) {
      listeners.get(type)?.delete(fn)
    },
    dispatchEvent(event) {
      for (const fn of listeners.get(event.type) ?? []) fn(event)
      return true
    }
  }
  runInNewContext(outputText, {
    exports,
    window,
    Event,
    require(name) {
      if (name === 'react/jsx-runtime') {
        const jsx = (type, props) => ({ type, props })
        return { jsx, jsxs: jsx }
      }
      return modules[name] ?? {}
    }
  })
  return { exports, window }
}

function createFakeSettingsStore(initial = {}) {
  let values = { ...initial }
  const subscribers = new Map()
  const emit = (key) => {
    for (const listener of subscribers.get(key) ?? []) listener()
  }
  return {
    getSetting: (key) => (Object.prototype.hasOwnProperty.call(values, key) ? values[key] : null),
    setSetting: (key, value) => {
      if (value === null) delete values[key]
      else values[key] = value
      emit(key)
      return Promise.resolve({ [key]: value })
    },
    removeSetting: (key) => {
      delete values[key]
      emit(key)
      return Promise.resolve({ [key]: null })
    },
    subscribeSetting: (key, listener) => {
      const set = subscribers.get(key) ?? new Set()
      set.add(listener)
      subscribers.set(key, set)
      return () => set.delete(listener)
    },
    seed(next) {
      const changed = new Set([...Object.keys(values), ...Object.keys(next)])
      values = { ...next }
      for (const key of changed) emit(key)
    }
  }
}

test('welcome state reacts to async settings snapshot loading and reopening', () => {
  const store = createFakeSettingsStore()
  const { exports: welcome, window } = loadTs('../src/features/onboarding/welcome-state.ts', {
    '@/lib/settings-store': store
  })

  assert.equal(welcome.hasCompletedWelcome(), false)

  let notifications = 0
  const stop = welcome.subscribeWelcomeCompleted(() => {
    notifications += 1
  })
  store.seed({ 'nons-welcome-completed-v1': 'true' })
  assert.equal(welcome.hasCompletedWelcome(), true)
  assert.equal(notifications, 1)

  let reopened = 0
  window.addEventListener(welcome.openWelcomeEvent, () => {
    reopened += 1
  })
  welcome.reopenWelcome()
  assert.equal(welcome.hasCompletedWelcome(), false)
  assert.equal(reopened, 1)

  stop()
})

test('App closes welcome page once completed setting arrives asynchronously', () => {
  const store = createFakeSettingsStore()
  const { exports: welcome } = loadTs('../src/features/onboarding/welcome-state.ts', {
    '@/lib/settings-store': store
  })

  const states = []
  const effects = []
  let stateIndex = 0
  const App = loadTs('../src/App.tsx', {
    react: {
      useState(initial) {
        const index = stateIndex++
        if (!(index in states)) states[index] = typeof initial === 'function' ? initial() : initial
        return [
          states[index],
          (next) => {
            states[index] = typeof next === 'function' ? next(states[index]) : next
          }
        ]
      },
      useEffect(fn) {
        effects.push(fn)
      }
    },
    '@/features/onboarding/welcome-state': welcome,
    '@/features/onboarding/welcome-page': { WelcomePage: 'WelcomePage' },
    '@/features/onboarding/welcome-titlebar': { WelcomeTitlebar: 'WelcomeTitlebar' },
    '@/features/workspace/music-workspace': { MusicWorkspace: 'MusicWorkspace' },
    '@/features/workspace/titlebar': { Titlebar: 'Titlebar' },
    '@/features/workspace/android-titlebar': { AndroidTitlebar: 'AndroidTitlebar' },
    '@/features/aggregate/aggregate-library': {
      AggregateLibraryProvider: 'AggregateLibraryProvider'
    },
    '@/features/updates/update-provider': { UpdateProvider: 'UpdateProvider' },
    '@/features/downloads/download-provider': { DownloadProvider: 'DownloadProvider' },
    '@/features/settings/general/close-behavior-dialog': {
      CloseBehaviorDialog: 'CloseBehaviorDialog'
    },
    '@/features/settings/shell/global-settings-scrim': {
      GlobalSettingsScrim: 'GlobalSettingsScrim'
    },
    '@/features/workspace/use-android-window-layout': { useAndroidWindowLayout() {} },
    '@/features/lyrics/android-media-lyrics': { AndroidMediaLyrics: 'AndroidMediaLyrics' },
    '@/lib/app-bootstrap': { useAppBootstrap() {} },
    '@/lib/platform': { isAndroid: () => false },
    '@/motion': { MotionPolicyProvider: 'MotionPolicyProvider' },
    '@/features/playback/now-playing/music-options': {
      MusicOptionsProvider: 'MusicOptionsProvider'
    },
    '@/features/workspace/music-navigation': { MusicNavigationProvider: 'MusicNavigationProvider' },
    '@/features/account/account': { AccountProvider: 'AccountProvider' },
    '@/plugins/host': { PluginProvider: 'PluginProvider', PluginSlot: 'PluginSlot' }
  }).exports.default

  const hasNode = (node, type) => {
    if (!node || typeof node !== 'object') return false
    if (node.type === type) return true
    return [node.props?.children].flat().some((child) => hasNode(child, type))
  }

  stateIndex = 0
  let tree = App()
  assert.equal(hasNode(tree, 'WelcomePage'), true)
  const cleanups = effects.splice(0).map((fn) => fn())

  // Simulate SQLite settings snapshot finishing after initial mount.
  store.seed({ 'nons-welcome-completed-v1': 'true' })
  stateIndex = 0
  tree = App()
  assert.equal(hasNode(tree, 'WelcomePage'), false)
  assert.equal(hasNode(tree, 'MusicWorkspace'), true)

  for (const cleanup of cleanups) cleanup?.()
})
