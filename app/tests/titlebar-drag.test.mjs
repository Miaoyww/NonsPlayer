import { errorNoticeModule } from './helpers/error-notice.mjs'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import ts from 'typescript'

function findDragRegion(node) {
  if (!node || typeof node !== 'object') return undefined
  if (node.props?.onMouseDown) return node
  for (const child of [node.props?.children].flat()) {
    const found = findDragRegion(child)
    if (found) return found
  }
  return undefined
}

function collectLabels(node, labels = []) {
  if (!node || typeof node !== 'object') return labels
  if (node.props?.['aria-label']) labels.push(node.props['aria-label'])
  for (const child of [node.props?.children].flat()) collectLabels(child, labels)
  return labels
}

function harness(playerMode = false, initialFullscreen = false) {
  const actions = []
  const listeners = new Map()
  const window = {
    addEventListener(type, listener) {
      listeners.set(type, [...(listeners.get(type) ?? []), listener])
    },
    removeEventListener(type, listener) {
      listeners.set(
        type,
        (listeners.get(type) ?? []).filter((candidate) => candidate !== listener)
      )
    }
  }
  const jsx = (type, props) => ({ type, props })
  let stateIndex = 0
  const modules = {
    react: {
      useState: (value) => [stateIndex++ === 1 ? initialFullscreen : value, () => {}],
      useEffect(callback) {
        callback()
      }
    },
    'react/jsx-runtime': { jsx, jsxs: jsx },
    '@tauri-apps/api/core': { isTauri: () => true },
    '@/lib/platform': { isAndroid: () => false, isMacos: () => false },
    './use-primary-music-page': { usePrimaryMusicPage: () => true },
    '@tauri-apps/api/window': {
      getCurrentWindow: () => ({
        startDragging: async () => actions.push('drag'),
        toggleMaximize: async () => actions.push('maximize'),
        isMaximized: async () => false,
        isFullscreen: async () => false,
        setFullscreen: async (value) => actions.push(`fullscreen:${value}`),
        isFocused: async () => true,
        onResized: async () => () => {},
        onFocusChanged: async () => () => {}
      })
    },
    'lucide-react': {},
    '@/components/ui/button': { Button: 'button' },
    '@/features/settings/shell/settings-dialog': { SettingsDialog: 'settings' },
    '@/features/settings/shell/settings-nav-button': { SettingsNavButton: 'settings-nav' },
    '@/features/tools/tools-dialog': { ToolsDialog: 'tools' },
    '@/features/downloads/download-progress-button': { DownloadProgressButton: () => null },
    '@/features/account/account-menu': { AccountMenu: 'account' },
    '@/features/workspace/music-navigation': {
      useMusicNavigation: () => ({ page: { view: 'library' }, navigate() {} })
    },
    '@/features/search/music-search': { MusicSearch: 'search' },
    './music-nav-buttons': { MusicNavButtons: 'nav-buttons' },
    './music-navigation-items': { MusicNavigationItems: 'navigation-items' },
    './library-capsule-bar': { LibraryCapsuleBar: 'capsule-bar' },
    '@/plugins/host': { usePlugins: () => ({ plugins: [], loaded: new Set() }) },
    '@/plugins/types': {}
  }
  const exports = {}
  runInNewContext(
    ts.transpileModule(
      readFileSync(new URL('../src/features/workspace/titlebar.tsx', import.meta.url), 'utf8'),
      { compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX } }
    ).outputText,
    {
      exports,
      window,
      require: (name) => (name === '@/components/error-notice' ? errorNoticeModule : modules[name])
    }
  )
  const header = exports.Titlebar({ playerMode }).props.children[0]
  const right = header.props.children.at(-1)
  return { actions, header, listeners, right }
}

test('escape exits fullscreen before closing the player', async () => {
  const { actions, listeners } = harness(true, true)
  const event = {
    key: 'Escape',
    defaultPrevented: false,
    preventDefault() {
      this.defaultPrevented = true
    },
    stopPropagation() {}
  }
  listeners.get('keydown')[0](event)
  await new Promise((resolve) => setTimeout(resolve, 0))
  assert.equal(event.defaultPrevented, true)
  assert.deepEqual(actions, ['fullscreen:false'])
})

test('F toggles fullscreen in player mode unless a field or modifier handles it', async () => {
  const { actions, listeners } = harness(true)
  const keydown = listeners.get('keydown')[0]
  const press = (overrides = {}) => {
    const event = {
      code: 'KeyF',
      key: 'f',
      defaultPrevented: false,
      isComposing: false,
      preventDefault() {
        this.defaultPrevented = true
      },
      stopPropagation() {},
      ...overrides
    }
    keydown(event)
  }
  press({ ctrlKey: true })
  press({ target: { closest: () => ({}) } })
  assert.deepEqual(actions, [])
  press()
  await new Promise((resolve) => setTimeout(resolve, 0))
  assert.deepEqual(actions, ['fullscreen:true'])
})

test('dragging the player titlebar exits fullscreen first', async () => {
  const { actions, header } = harness(true, true)
  const dragRegion = findDragRegion(header)
  dragRegion.props.onMouseDown({ button: 0, detail: 1 })
  await new Promise((resolve) => setTimeout(resolve, 0))
  assert.deepEqual(actions, ['fullscreen:false', 'drag'])
})

test('an open dialog owns Escape and F instead of the fullscreen window shortcuts', () => {
  const { actions, listeners } = harness(true, true)
  for (const key of ['Escape', 'f']) {
    const event = {
      key,
      code: key === 'f' ? 'KeyF' : 'Escape',
      target: { closest: (selector) => (selector.includes('[role="dialog"]') ? {} : null) },
      preventDefault: () => assert.fail('window shortcuts must not consume dialog keys'),
      stopPropagation: () => assert.fail('window shortcuts must not block dialog handlers')
    }
    listeners.get('keydown')[0](event)
  }
  assert.deepEqual(actions, [])
})
