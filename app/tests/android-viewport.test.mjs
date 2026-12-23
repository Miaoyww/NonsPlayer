import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import ts from 'typescript'
import { createJsdomEnv } from './helpers/jsdom-env.mjs'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'

function transpile(relativePath) {
  return ts.transpileModule(readFileSync(new URL(relativePath, import.meta.url), 'utf8'), {
    compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX }
  }).outputText
}

test('android-viewport reads native orientation and keyboard dataset when nativeViewport is active', () => {
  const env = createJsdomEnv('<div id="root"></div>')
  const { window, document } = env
  document.documentElement.dataset.nativeViewport = 'true'
  document.documentElement.dataset.orientation = 'landscape'
  document.documentElement.dataset.keyboardOpen = 'true'
  document.documentElement.dataset.landscapeCompact = 'true'

  const exports = {}
  runInNewContext(transpile('../src/lib/android-viewport.ts'), {
    exports,
    console,
    window,
    document,
    MutationObserver: window.MutationObserver,
    require: (name) => {
      if (name === 'react') {
        return { useSyncExternalStore: (_sub, snap) => snap() }
      }
      if (name === './platform') return { isAndroid: () => true }
      return {}
    }
  })

  try {
    const cleanup = exports.installAndroidViewportSync()
    assert.deepEqual(
      { ...exports.getAndroidViewportState() },
      {
        orientation: 'landscape',
        keyboardOpen: true,
        landscapeCompact: true
      }
    )
    cleanup()
  } finally {
    env.dom.window.close()
  }
})

test('android-viewport fallback keeps portrait orientation when soft keyboard shrinks viewport height', () => {
  const env = createJsdomEnv('<input id="search" type="search" />')
  const { window, document } = env
  Object.defineProperty(window, 'innerWidth', { value: 412, configurable: true })
  Object.defineProperty(window, 'innerHeight', { value: 915, configurable: true })
  Object.defineProperty(window, 'screen', {
    value: { orientation: { type: 'portrait-primary' } },
    configurable: true
  })

  const exports = {}
  runInNewContext(transpile('../src/lib/android-viewport.ts'), {
    exports,
    console,
    window,
    document,
    MutationObserver: window.MutationObserver,
    require: (name) => {
      if (name === 'react') {
        return { useSyncExternalStore: (_sub, snap) => snap() }
      }
      if (name === './platform') return { isAndroid: () => true }
      return {}
    }
  })

  try {
    const cleanup = exports.installAndroidViewportSync()
    assert.deepEqual(
      { ...exports.getAndroidViewportState() },
      {
        orientation: 'portrait',
        keyboardOpen: false,
        landscapeCompact: false
      }
    )

    // Simulate soft keyboard opening: height drops below width, input has focus.
    const input = document.getElementById('search')
    input.focus()
    Object.defineProperty(window, 'innerHeight', { value: 360, configurable: true })
    window.dispatchEvent(new window.Event('resize'))

    assert.deepEqual(
      { ...exports.getAndroidViewportState() },
      {
        orientation: 'portrait',
        keyboardOpen: true,
        landscapeCompact: false
      }
    )
    assert.equal(document.documentElement.dataset.orientation, 'portrait')
    assert.equal(document.documentElement.dataset.keyboardOpen, 'true')
    cleanup()
  } finally {
    env.dom.window.close()
  }
})

test('mobile-navigation hides on keyboardOpen and uses left slide-out in landscape', () => {
  let viewport = { orientation: 'portrait', keyboardOpen: false, landscapeCompact: false }
  const jsx = (type, props) => ({ type, props })
  const exports = {}
  runInNewContext(transpile('../src/features/workspace/mobile-navigation.tsx'), {
    exports,
    require: (name) => {
      if (name === 'react/jsx-runtime') return { jsx, jsxs: jsx }
      if (name === '@/motion') return { FloatingChromeSurface: 'FloatingChromeSurface' }
      if (name === '@/lib/android-viewport') return { useAndroidViewportState: () => viewport }
      if (name === './music-navigation-items') return { MusicNavigationItems: 'Items' }
      return {}
    }
  })

  const portrait = exports.MobileNavigation({ visible: true })
  assert.equal(portrait.props.visible, true)
  assert.equal(portrait.props.centerY, false)
  assert.equal(portrait.props.hiddenX, 0)
  assert.equal(portrait.props.hiddenY, 24)

  viewport = { orientation: 'landscape', keyboardOpen: false, landscapeCompact: true }
  const landscape = exports.MobileNavigation({ visible: true })
  assert.equal(landscape.props.visible, true)
  assert.equal(landscape.props.centerY, true)
  assert.equal(landscape.props.hiddenX, -24)
  assert.equal(landscape.props.hiddenY, 0)
  assert.equal(landscape.props.dataSwipeIgnore, true)

  viewport = { orientation: 'landscape', keyboardOpen: false, landscapeCompact: false }
  const tabletLandscape = exports.MobileNavigation({ visible: true })
  assert.equal(tabletLandscape.props.visible, true)
  assert.equal(tabletLandscape.props.centerY, false)
  assert.equal(tabletLandscape.props.hiddenX, 0)
  assert.equal(tabletLandscape.props.hiddenY, 24)
  assert.equal(tabletLandscape.props.dataSwipeIgnore, false)

  viewport = { orientation: 'portrait', keyboardOpen: true, landscapeCompact: false }
  const withKeyboard = exports.MobileNavigation({ visible: true })
  assert.equal(withKeyboard.props.visible, false)
})

test('mobile-playback-bar hides on keyboardOpen and removes bottom nav offsetY in landscape', () => {
  let viewport = { orientation: 'portrait', keyboardOpen: false, landscapeCompact: false }
  const jsx = (type, props) => ({ type, props })
  const exports = {}
  runInNewContext(transpile('../src/features/playback/bar/mobile-playback-bar.tsx'), {
    exports,
    require: (name) => {
      if (name === 'react/jsx-runtime') return { jsx, jsxs: jsx }
      if (name === 'lucide-react') return { Pause: 'Pause', Play: 'Play' }
      if (name === 'motion/react') return { AnimatePresence: 'AP', motion: { button: 'button', span: 'span' } }
      if (name === '@tauri-apps/api/core') return { isTauri: () => true }
      if (name === '@/motion') {
        return {
          FloatingChromeSurface: 'FloatingChromeSurface',
          useMotionPolicy: () => ({ mode: 'full', tokens: { tapScale: 0.96 } })
        }
      }
      if (name === '@/lib/android-viewport') return { useAndroidViewportState: () => viewport }
      if (name === '@/lib/player') {
        return {
          nativeCall: async () => {},
          statusLabels: { idle: '空闲' },
          usePlayer: () => ({ index: null, queue: [], status: 'idle', actualQuality: null }),
          useProgress: () => ({ positionMs: 0, durationMs: 0 })
        }
      }
      return {}
    }
  })

  const baseProps = {
    navVisible: true,
    hidden: false,
    onLyrics: () => {},
    onQueue: () => {},
    onError: () => {}
  }

  const portrait = exports.MobilePlaybackBar(baseProps)
  assert.equal(portrait.props.visible, true)
  assert.equal(portrait.props.offsetY, -56)

  viewport = { orientation: 'landscape', keyboardOpen: false, landscapeCompact: true }
  const landscape = exports.MobilePlaybackBar(baseProps)
  assert.equal(landscape.props.visible, true)
  assert.equal(landscape.props.offsetY, 0)

  viewport = { orientation: 'landscape', keyboardOpen: false, landscapeCompact: false }
  const tabletLandscape = exports.MobilePlaybackBar(baseProps)
  assert.equal(tabletLandscape.props.visible, true)
  assert.equal(tabletLandscape.props.offsetY, -56)

  viewport = { orientation: 'portrait', keyboardOpen: true, landscapeCompact: false }
  const withKeyboard = exports.MobilePlaybackBar(baseProps)
  assert.equal(withKeyboard.props.visible, false)
})

test('settings-home omits duplicate download-manager entry while download-manager route metadata remains intact', () => {
  const sectionsExports = {}
  runInNewContext(transpile('../src/features/settings/shell/settings-sections.ts'), {
    exports: sectionsExports,
    require: () => new Proxy({}, { get: () => 'Icon' })
  })
  assert.ok(
    sectionsExports.settingsSections.some((section) => section.id === 'download-manager'),
    'download-manager section metadata must remain registered for download settings & external triggers'
  )

  const jsx = (type, props) => ({ type, props })
  const homeExports = {}
  runInNewContext(transpile('../src/features/settings/shell/settings-home.tsx'), {
    exports: homeExports,
    require: (name) => {
      if (name === 'react') return { memo: (fn) => fn }
      if (name === 'react/jsx-runtime') return { jsx, jsxs: jsx }
      if (name === './settings-sections') return sectionsExports
      if (name === '@/features/music/use-music-sources') {
        return { useMusicSources: () => ({ statuses: [], preferences: { current: null } }) }
      }
      if (name === '@/features/account/use-account-adapters') {
        return { useAccountAdapters: () => ({ adapters: [] }) }
      }
      if (name === '@/features/account/account-avatar') return { AccountAvatar: 'AccountAvatar' }
      if (name === '@/lib/platform') return { isAndroid: () => true }
      if (name === '@/components/ui/button') return { Button: 'Button' }
      if (name === 'lucide-react') return new Proxy({}, { get: () => 'Icon' })
      return {}
    }
  })

  const selected = []
  const tree = homeExports.SettingsHome({
    onSelect: (view, query) => selected.push({ view, query })
  })
  const textContent = JSON.stringify(tree)
  assert.equal(textContent.includes('下载管理'), false, 'settings drawer must not render duplicate 下载管理 entry')
})
