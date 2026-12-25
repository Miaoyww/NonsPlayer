import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import ts from 'typescript'

function changeDetails() {
  return {
    isCanceled: false,
    cancel() {
      this.isCanceled = true
    },
    preventUnmountOnClose() {}
  }
}

function hookState() {
  const slots = []
  let cursor = 0
  const react = {
    useState(initial) {
      const index = cursor++
      if (!(index in slots)) slots[index] = initial
      return [
        slots[index],
        (value) => {
          slots[index] = typeof value === 'function' ? value(slots[index]) : value
        }
      ]
    },
    useRef(initial) {
      return (slots[cursor++] ??= { current: initial })
    },
    useMemo(factory, deps) {
      const index = cursor++,
        old = slots[index]
      if (!old || deps.some((value, i) => value !== old.deps[i]))
        slots[index] = { deps, value: factory() }
      return slots[index].value
    },
    useCallback(fn, deps) {
      const index = cursor++,
        old = slots[index]
      if (!old || deps.some((value, i) => value !== old.deps[i])) slots[index] = { deps, fn }
      return slots[index].fn
    },
    useId() {
      return 'r0'
    }
  }
  return {
    react,
    reset() {
      cursor = 0
    }
  }
}

const jsx = (type, props) => ({ type, props })

function invoke(element) {
  if (element && typeof element.type === 'function') return element.type(element.props)
  return element
}

function dialogHarness(android = true) {
  const run = hookState()
  const overlays = []
  let rootProps = null
  let actions = null
  const Root = (props) => {
    rootProps = props
    actions = {
      close: () => {
        props.onOpenChange?.(false, changeDetails())
      },
      unmount: () => {}
    }
    if (props.actionsRef) props.actionsRef.current = actions
    return { type: 'Root', props }
  }
  const modules = {
    react: run.react,
    'react/jsx-runtime': { jsx, jsxs: jsx },
    '@base-ui/react/dialog': {
      Dialog: {
        Root,
        Trigger: 'Trigger',
        Portal: 'Portal',
        Close: 'Close',
        Backdrop: 'Backdrop',
        Popup: 'Popup',
        Title: 'Title',
        Description: 'Description'
      }
    },
    cn: { cn: (...values) => values.filter(Boolean).join(' ') },
    '@/components/ui/button': { Button: 'Button' },
    '@/lib/platform': { isAndroid: () => android },
    '@/motion': {
      OVERLAY_PRIORITY: { dialog: 60 },
      useOverlayLayer: (options) => overlays.push(options)
    },
    'lucide-react': { XIcon: 'XIcon' }
  }
  const exports = {}
  runInNewContext(
    ts.transpileModule(
      readFileSync(new URL('../src/components/ui/dialog.tsx', import.meta.url), 'utf8'),
      { compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX } }
    ).outputText,
    { exports, require: (name) => modules[name] }
  )
  return {
    render(props = {}) {
      run.reset()
      overlays.length = 0
      invoke(exports.Dialog(props))
      return { overlay: overlays.at(-1), rootProps, actions }
    }
  }
}

function songSheetHarness(android = true) {
  const run = hookState()
  const overlays = []
  let rootProps = null
  const Root = (props) => {
    rootProps = props
    return { type: 'Root', props }
  }
  const modules = {
    react: run.react,
    'react/jsx-runtime': { jsx, jsxs: jsx },
    '@base-ui/react/dialog': {
      Dialog: {
        Root,
        Trigger: 'Trigger',
        Portal: 'Portal',
        Close: 'Close',
        Backdrop: 'Backdrop',
        Popup: 'Popup',
        Title: 'Title',
        Description: 'Description'
      }
    },
    '@tauri-apps/api/core': { isTauri: () => true },
    'lucide-react': new Proxy({}, { get: (_target, name) => String(name) }),
    '@/features/account/account': {
      useAccount: () => ({
        profile: { reference: { source: 'netease', id: '1' } },
        favoriteStatus: () => 'unliked',
        likesRefreshing: false,
        likesStale: false,
        likesError: undefined,
        reloadLikes: () => {},
        pendingLikes: new Set(),
        toggleLike: () => {},
        canToggleLike: true
      })
    },
    '@/features/downloads/download-provider': {
      useDownloads: () => ({ start: () => {} })
    },
    '@/features/local/use-local-preferences': {
      useLocalPreferences: () => ({ options: { artistSeparators: [] } })
    },
    '@/features/music/references': {
      favoriteId: () => 'favorite-1',
      favoriteNotificationMeta: () => ({}),
      onlineReference: () => null
    },
    '@/features/workspace/music-navigation': {
      useMusicNavigation: () => ({ navigate: () => {} })
    },
    '@/lib/platform': { isAndroid: () => android },
    '@/lib/player': { nativeCall: () => Promise.resolve() },
    '@/motion': {
      OVERLAY_PRIORITY: { sheet: 40 },
      useOverlayLayer: (options) => overlays.push(options)
    },
    './action-button': { ActionButton: 'ActionButton' },
    './cover': { Cover: 'Cover' },
    './mobile-sheet-menu-item': { MobileSheetMenuItem: 'MobileSheetMenuItem' },
    './music-links': { TrackArtists: 'TrackArtists' },
    './song-actions': {
      songCopyName: () => 'Song',
      useSongActions: () => ({
        run: () => {},
        collectAggregate: () => {},
        copy: () => {},
        details: () => {},
        confirmDeleteLocal: () => {}
      })
    },
    './track-identity': { TrackSourceLabel: 'TrackSourceLabel' },
    './track-title': {
      TrackTitle: 'TrackTitle',
      trackDisplayTitle: (track) => track.title
    }
  }
  const exports = {}
  runInNewContext(
    ts.transpileModule(
      readFileSync(
        new URL('../src/components/music/mobile-song-sheet.tsx', import.meta.url),
        'utf8'
      ),
      { compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX } }
    ).outputText,
    { exports, require: (name) => modules[name] }
  )
  const track = {
    key: 'local:1',
    title: 'Song',
    artist: 'Artist',
    album: '',
    cover: '',
    durationMs: 0,
    source: { kind: 'local', path: 'C:/music/song.flac' }
  }
  return {
    render() {
      run.reset()
      overlays.length = 0
      invoke(exports.MobileSongMenuSheet({ track }))
      return { overlay: overlays.at(-1), rootProps }
    }
  }
}

test('Android shared Dialog registers a dialog overlay layer while open', () => {
  const app = dialogHarness(true)
  const changes = []
  const onOpenChange = (next) => changes.push(next)
  const opened = app.render({ open: true, onOpenChange })
  assert.equal(opened.overlay.active, true)
  assert.equal(opened.overlay.priority, 60)
  assert.match(opened.overlay.id, /^dialog-/)

  opened.overlay.onDismiss()
  assert.deepEqual(changes, [false])

  const closed = app.render({ open: false, onOpenChange })
  assert.equal(closed.overlay.active, false)
})

test('uncontrolled Dialog with defaultOpen registers and honors cancelled closes', () => {
  const app = dialogHarness(true)
  let cancelClose = true
  const events = []
  const onOpenChange = (next, details) => {
    events.push(next)
    if (!next && cancelClose) details.cancel()
  }

  const opened = app.render({ defaultOpen: true, onOpenChange })
  assert.equal(opened.overlay.active, true)
  assert.equal(opened.rootProps.defaultOpen, true)

  opened.rootProps.onOpenChange(false, changeDetails())
  const afterCancelled = app.render({ defaultOpen: true, onOpenChange })
  assert.equal(afterCancelled.overlay.active, true)

  cancelClose = false
  afterCancelled.rootProps.onOpenChange(false, changeDetails())
  const afterClosed = app.render({ defaultOpen: true, onOpenChange })
  assert.equal(afterClosed.overlay.active, false)
  assert.deepEqual(events, [false, false])
})

test('shared Dialog forwards caller actionsRef without affecting overlay gating', () => {
  const app = dialogHarness(true)
  const forwarded = { current: null }
  const state = app.render({ open: true, actionsRef: forwarded })
  assert.equal(forwarded.current, state.actions)
})

test('desktop shared Dialog does not register a back-button overlay layer', () => {
  const app = dialogHarness(false)
  const state = app.render({ open: true })
  assert.equal(state.overlay.active, false)
})

test('Android song menu sheet registers a sheet layer while open and closes on back', () => {
  const app = songSheetHarness(true)
  const closed = app.render()
  assert.equal(closed.overlay.active, false)
  assert.equal(closed.overlay.priority, 40)
  assert.match(closed.overlay.id, /^song-menu-sheet-/)

  closed.rootProps.onOpenChange(true)
  const opened = app.render()
  assert.equal(opened.overlay.active, true)

  opened.overlay.onDismiss()
  const afterBack = app.render()
  assert.equal(afterBack.overlay.active, false)
})

test('desktop song menu sheet does not register a back-button overlay layer', () => {
  const app = songSheetHarness(false)
  app.render().rootProps.onOpenChange(true)
  assert.equal(app.render().overlay.active, false)
})
