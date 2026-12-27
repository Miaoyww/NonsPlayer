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

function createFakeSettingsStore(initial = {}, initialStatus = 'idle') {
  let values = { ...initial }
  let status = initialStatus
  const subscribers = new Map()
  const statusSubscribers = new Set()
  const emitKey = (key) => {
    for (const listener of subscribers.get(key) ?? []) listener()
  }
  const emitStatus = () => {
    for (const listener of statusSubscribers) listener()
  }
  return {
    getSettingsStatus: () => status,
    subscribeSettingsStatus: (listener) => {
      statusSubscribers.add(listener)
      return () => statusSubscribers.delete(listener)
    },
    getSetting: (key) => (Object.prototype.hasOwnProperty.call(values, key) ? values[key] : null),
    setSetting: (key, value) => {
      if (value === null) delete values[key]
      else values[key] = value
      emitKey(key)
      return Promise.resolve({ [key]: value })
    },
    removeSetting: (key) => {
      delete values[key]
      emitKey(key)
      return Promise.resolve({ [key]: null })
    },
    subscribeSetting: (key, listener) => {
      const set = subscribers.get(key) ?? new Set()
      set.add(listener)
      subscribers.set(key, set)
      return () => set.delete(listener)
    },
    seed(next, nextStatus = 'ready') {
      const changed = new Set([...Object.keys(values), ...Object.keys(next)])
      values = { ...next }
      status = nextStatus
      for (const key of changed) emitKey(key)
      emitStatus()
    },
    setStatus(nextStatus) {
      status = nextStatus
      emitStatus()
    }
  }
}

function mountApp(welcome) {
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

  const render = () => {
    stateIndex = 0
    return App()
  }

  return { render, effects, hasNode }
}

test('welcome state gates on ready status, degrades cleanly on error, and supports reopening', () => {
  const store = createFakeSettingsStore({}, 'idle')
  const { exports: welcome, window } = loadTs('../src/features/onboarding/welcome-state.ts', {
    '@/lib/settings-store': store
  })

  // Before settings load, do not flash onboarding.
  assert.equal(welcome.shouldOpenWelcome(), false)

  // On settings snapshot error, degrade into main workspace without onboarding.
  store.setStatus('error')
  assert.equal(welcome.shouldOpenWelcome(), false)

  // On ready with empty snapshot (first-time user), onboarding should open.
  store.seed({}, 'ready')
  assert.equal(welcome.shouldOpenWelcome(), true)

  // Once completed, onboarding stays closed.
  store.seed({ 'nons-welcome-completed-v1': 'true' }, 'ready')
  assert.equal(welcome.shouldOpenWelcome(), false)

  // Explicit reopen clears completion and fires the event.
  let reopened = 0
  window.addEventListener(welcome.openWelcomeEvent, () => {
    reopened += 1
  })
  welcome.reopenWelcome()
  assert.equal(welcome.hasCompletedWelcome(), false)
  assert.equal(welcome.shouldOpenWelcome(), true)
  assert.equal(reopened, 1)
})

test('App renders workspace when settings load as completed or fail with error, and opens welcome for fresh ready state', () => {
  const store = createFakeSettingsStore({}, 'idle')
  const { exports: welcome } = loadTs('../src/features/onboarding/welcome-state.ts', {
    '@/lib/settings-store': store
  })
  const { render, effects, hasNode } = mountApp(welcome)

  let tree = render()
  assert.equal(hasNode(tree, 'WelcomePage'), false)
  const cleanups = effects.splice(0).map((fn) => fn())

  // Error degrades into main workspace rather than popping onboarding.
  store.setStatus('error')
  tree = render()
  assert.equal(hasNode(tree, 'WelcomePage'), false)
  assert.equal(hasNode(tree, 'MusicWorkspace'), true)

  // Fresh user with ready status opens WelcomePage.
  store.seed({}, 'ready')
  tree = render()
  assert.equal(hasNode(tree, 'WelcomePage'), true)

  // Completion closes WelcomePage.
  store.seed({ 'nons-welcome-completed-v1': 'true' }, 'ready')
  tree = render()
  assert.equal(hasNode(tree, 'WelcomePage'), false)
  assert.equal(hasNode(tree, 'MusicWorkspace'), true)

  for (const cleanup of cleanups) cleanup?.()
})
