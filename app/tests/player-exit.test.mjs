import { errorNoticeModule } from './helpers/error-notice.mjs'
import { sourceCapabilities } from './helpers/source-capabilities.mjs'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import ts from 'typescript'

const jsx = (type, props) => ({ type, props })
function load(path, modules, storage) {
  const source = readFileSync(new URL(path, import.meta.url), 'utf8')
  const { outputText } = ts.transpileModule(source, {
    compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX }
  })
  const exports = {}
  runInNewContext(outputText, {
    exports,
    window: {},
    localStorage: storage,
    require(name) {
      if (name === '@/features/playback/recovery/playback-recovery')
        return { PlaybackRecovery: 'PlaybackRecovery' }
      if (name === '@/motion')
        return {
          MotionPolicyProvider: 'MotionPolicyProvider',
          DismissibleSheetSurface: 'DismissibleSheetSurface',
          FloatingChromeSurface: 'FloatingChromeSurface',
          useMotionMode: () => 'full',
          useMotionPolicy: () => ({
            mode: 'full',
            tokens: { noticeTransition: { duration: 0 }, islandSpring: { duration: 0 } }
          }),
          pagePushTransition: () => ({ duration: 0 }),
          pageSlideMetrics: () => ({ enterY: 0, exitY: 0, enterDuration: 0, exitDuration: 0 }),
          desktopSheetTransition: () => ({ duration: 0 }),
          MOTION_EASE: {
            push: [0.22, 1, 0.36, 1],
            pop: [0.25, 0.9, 0.3, 1],
            exit: [0.4, 0, 1, 1],
            sheet: [0.2, 0.9, 0.25, 1]
          },
          SURFACE_Z: {
            pager: 0,
            pagerScrim: 5,
            pageBase: 10,
            pageExit: 20,
            floatingChrome: 40,
            drawerBackdrop: 50,
            drawer: 55,
            fullscreenPlayer: 60,
            dialog: 80,
            toast: 100
          },
          useOverlayLayer() {},
          useGesture() {},
          globalOverlayStack: { dismissTop: () => false },
          OVERLAY_PRIORITY: { drawer: 20, pushPage: 30, sheet: 40, sheetPanel: 50, dialog: 60 }
        }
      if (name === 'motion/react')
        return {
          AnimatePresence: ({ children }) => children,
          motion: new Proxy({}, { get: (_t, tag) => tag }),
          useReducedMotion: () => false,
          useIsPresent: () => true,
          useInView: () => true
        }
      if (name === './page-error-boundary') return { PageErrorBoundary: ({ children }) => children }
      if (name === '@/components/error-notice') return errorNoticeModule
      if (name === 'react/jsx-runtime') return { jsx, jsxs: jsx }
      return modules[name] ?? {}
    }
  })
  return exports
}
function find(node, type) {
  if (!node || typeof node !== 'object') return
  if (node.type === type) return node
  for (const child of [node.props?.children].flat()) {
    const match = find(child, type)
    if (match) return match
  }
}
function findBy(node, predicate) {
  if (!node || typeof node !== 'object') return
  if (predicate(node)) return node
  for (const child of [node.props?.children].flat()) {
    const match = findBy(child, predicate)
    if (match) return match
  }
}
function harness(initialMode = 'collapsible', storage) {
  const states = []
  let hookIndex = 0
  let barMode = initialMode
  const AppRoot = load(
    '../src/App.tsx',
    {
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
      react: {
        useState(initial) {
          const index = hookIndex++
          states[index] ??= typeof initial === 'function' ? initial() : initial
          return [
            states[index],
            (next) => {
              states[index] = typeof next === 'function' ? next(states[index]) : next
            }
          ]
        },
        useEffect() {}
      },
      'motion/react': { MotionConfig: 'MotionConfig' },
      '@/features/workspace/titlebar': { Titlebar: 'Titlebar' },
      '@/features/workspace/android-titlebar': { AndroidTitlebar: 'AndroidTitlebar' },
      '@/features/onboarding/welcome-titlebar': { WelcomeTitlebar: 'WelcomeTitlebar' },
      '@/features/workspace/music-workspace': { MusicWorkspace: 'MusicWorkspace' },
      '@/features/desktop-lyrics/state': {
        restoreDesktopLyrics: () => {},
        useDesktopLyricsState: () => ({ enabled: false, locked: true }),
        setDesktopLyricsEnabled: () => Promise.resolve(),
        setDesktopLyricsLocked: () => Promise.resolve(),
        setDesktopLyricsHeight: () => Promise.resolve(),
        dragDesktopLyrics: () => Promise.resolve()
      },
      '@/features/onboarding/welcome-page': { WelcomePage: 'WelcomePage' },
      '@/features/onboarding/welcome-state': {
        hasCompletedWelcome: () => true,
        shouldOpenWelcome: () => false,
        openWelcomeEvent: 'nons-open-welcome',
        subscribeWelcomeState: () => () => {}
      },
      '@/features/playback/now-playing/music-options': {
        MusicOptionsProvider: 'MusicOptionsProvider'
      },
      '@/features/workspace/music-navigation': {
        MusicNavigationProvider: 'MusicNavigationProvider'
      },
      '@/features/account/account': { AccountProvider: 'AccountProvider' },
      '@/features/account/nons-account-store': { NonsAccountProvider: 'NonsAccountProvider' },
      '@/features/account/nons-sync-store': { NonsSyncProvider: 'NonsSyncProvider' },
      '@/plugins/host': { PluginProvider: 'PluginProvider', PluginSlot: 'PluginSlot' }
    },
    storage
  ).default
  const App = () => {
    hookIndex = 0
    return AppRoot()
  }
  const MusicWorkspace = load('../src/features/workspace/music-workspace.tsx', {
    '@/features/aggregate/aggregate-page': {
      __esModule: true,
      default: 'AggregatePage',
      AggregateSection: 'AggregateSection'
    },
    '@/features/music/source-capabilities': sourceCapabilities,
    '@/components/music/list-find': { ListFindProvider: 'ListFindProvider' },
    '@/features/music/use-music-sources': {
      useMusicSources: () => ({ preferences: { current: 'netease' }, statuses: [], revision: 0 })
    },
    '@/features/music/source-label': { sourceLabel: String },
    './use-android-back': { useAndroidBack() {} },
    './use-primary-music-page': { usePrimaryMusicPage: () => true },
    './mobile-page-header': { MobilePageHeader: 'MobilePageHeader' },
    './mobile-navigation': { MobileNavigation: 'MobileNavigation' },
    '@/features/mobile/tab-pager': { TabPager: 'TabPager' },
    '@/features/mobile/tab-root-slot': {
      TabRootSlot: 'TabRootSlot',
      scheduleDesktopPreload() {}
    },
    '@/features/mobile/mobile-tabs': {
      mobileTabOrder: [{ id: 'library', label: '音乐库', view: 'library' }],
      swipeTargets: (tabs) => tabs.filter((tab) => tab.supported).map((tab) => tab.id),
      useMobileTabs: () => ({ tabs: [], active: 'library' })
    },
    '@/features/mobile/mobile-batch-state': { useMobileBatchActive: () => false },
    '@/components/music/track-search-context': {
      TrackSearchContext: { Provider: 'TrackSearchContext' }
    },
    '@/features/settings/shell/settings-sections': { settingsSections: [] },
    '@/features/settings/shell/settings-sheet-state': {
      requestSettingsSheet() {},
      hasPendingSettingsSheetRequest: () => false
    },
    '@/lib/app-bootstrap': { useAppBootstrap() {} },
    '@/lib/platform': { isAndroid: () => false },
    '@/components/music/loading': {
      MusicPageSkeleton: 'MusicPageSkeleton',
      LibraryPageSkeleton: 'LibraryPageSkeleton'
    },
    react: {
      useState: (value) => [value, () => {}],
      useRef: (current) => ({ current }),
      useCallback: (fn) => fn,
      useEffect() {},
      useLayoutEffect() {},
      lazy: () => 'LazyView',
      Suspense: 'Suspense'
    },
    '@tauri-apps/api/core': { isTauri: () => false },
    '@tauri-apps/plugin-dialog': {},
    'lucide-react': {},
    '@tauri-apps/api/event': {},
    '@/features/local/folder-manager': { FolderManager: 'FolderManager' },
    '@/lib/runtime-cache': {},
    '@/features/lyrics/fullscreen-player': { FullscreenPlayer: 'FullscreenPlayer' },
    '@/features/playback/bar/use-playback-bar-mode': {
      usePlaybackBarMode: () => [barMode, () => {}]
    },
    '@/features/settings/appearance/use-interface-density': {
      useInterfaceDensity: () => ['standard', () => {}]
    },
    '@/features/playback/bar/persistent-playback-bar': {
      PersistentPlaybackBar: 'PersistentPlaybackBar'
    },
    '@/features/playback/shortcuts/use-playback-shortcuts': { usePlaybackShortcuts() {} },
    '@/features/lyrics/lyrics-view': { default: 'LyricsView' },
    '@/features/desktop-lyrics/state': { restoreDesktopLyrics: () => {} },
    '@/lib/player': { usePlayer: () => ({ index: null, queue: [] }) },
    '@/components/music/action-button': { ActionButton: 'ActionButton' },
    '@/components/music/music-page': { MusicPage: 'MusicPage' },
    '@/features/playback/bar/playback-bar': { PlaybackBar: 'PlaybackBar' },
    '@/features/tools/tools-page': { ToolsPage: 'ToolsPage' },
    '@/plugins/host': { PluginPageHost: 'PluginPageHost' },
    '@/features/workspace/music-navigation': {
      ScopedMusicPage: ({ children }) => children,
      useMusicNavigation: () => ({ page: { view: 'local', query: '' } }),
      useNavigationActions: () => ({
        navigate() {},
        navigateRoute() {},
        back: () => false,
        forward() {}
      })
    },
    './use-playback-notices': {
      usePlaybackNotices: () => ({ notice: undefined, showNotice() {}, clearNotice() {} })
    },
    './use-local-library-sync': {
      useLocalLibrarySync: () => ({ refresh: 0, triggerRefresh() {} })
    },
    './use-import-music': {
      useImportMusic: () => ({ importing: false, importMusic: async () => {} })
    },
    './workspace-route-view': { WorkspaceRouteView: 'WorkspaceRouteView' },
    '@/components/music/infinite-load': {},
    '@/lib/use-paged-list': { usePagedList: () => ({ items: [], more: false, busy: false }) },
    '@/features/playback/now-playing/music-options': { QualitySelect: 'QualitySelect' },
    '@/components/music/track-list': {},
    '@/features/queue/queue-page': { QueuePage: 'QueuePage' },
    '@/features/library/collection/collection-actions': {
      CollectionActionsProvider: 'collection-actions'
    },
    '@/components/music/song-actions': { SongActionsProvider: 'SongActionsProvider' }
  }).MusicWorkspace
  function render() {
    const props = find(App(), 'MusicWorkspace').props
    const workspace = MusicWorkspace(props)
    return {
      ...props,
      workspace,
      bar: find(workspace, 'PlaybackBar') ?? find(workspace, 'PersistentPlaybackBar'),
      enterComplete: find(workspace, 'FullscreenPlayer').props.onEnterComplete,
      exitComplete: find(workspace, 'FullscreenPlayer').props.onExitComplete
    }
  }
  return {
    render,
    app: App,
    setMode: (mode) => {
      barMode = mode
    }
  }
}

test('playback recovery renders source selection inside song actions context', () => {
  const workspace = harness().render().workspace
  const actions = find(workspace, 'SongActionsProvider')
  assert.ok(actions)
  assert.ok(
    find(actions, 'PlaybackRecovery'),
    'source selection renders a TrackList and requires SongActionsProvider'
  )
})

test('playback bar waits for the actual fullscreen exit completion', () => {
  const { render } = harness()
  assert.ok(render().bar)
  render().onNowPlayingChange(true)
  assert.equal(render().bar, undefined)
  render().onNowPlayingChange(false)
  const closing = render()
  assert.equal(closing.nowPlaying, false)
  assert.equal(closing.bar, undefined, 'exit animation still owns the screen')
  closing.exitComplete()
  assert.ok(render().bar, 'bar returns when Motion reports exit complete')
})

test('opening fullscreen cannot render the default search page while its module loads', () => {
  const { render } = harness()
  render().onNowPlayingChange(true)
  const opening = render()
  assert.equal(find(opening.workspace, 'FullscreenPlayer').props.open, true)
})

test('plugin overlays stay mounted but hidden until fullscreen exit completes', () => {
  const { render, app } = harness()
  const overlay = () => find(app(), 'PluginSlot')
  const overlayContainer = () =>
    findBy(app(), (node) => node.props?.className?.includes('inset-x-0 top-16'))

  assert.equal(overlay().props.name, 'main.overlay')
  assert.equal(overlayContainer().props.style.visibility, undefined)
  assert.equal(overlayContainer().props['aria-hidden'], false)
  render().onNowPlayingChange(true)
  assert.equal(overlayContainer().props.style.visibility, 'hidden')
  assert.equal(overlayContainer().props['aria-hidden'], true)
  render().onNowPlayingChange(false)
  const closing = render()
  assert.equal(overlayContainer().props.style.visibility, 'hidden')
  assert.equal(overlayContainer().props['aria-hidden'], true)
  closing.exitComplete()
  assert.equal(overlayContainer().props.style.visibility, undefined)
  assert.equal(overlayContainer().props['aria-hidden'], false)
})

test('a delayed exit callback cannot show the bar after reopening fullscreen', () => {
  const { render } = harness()
  render().onNowPlayingChange(true)
  render().onNowPlayingChange(false)
  const closing = render()
  closing.onNowPlayingChange(true)
  closing.exitComplete()
  assert.equal(render().nowPlaying, true)
  assert.equal(render().bar, undefined)
})

test('persistent and hidden modes respect fullscreen exit ownership and live settings', () => {
  const app = harness('persistent')
  assert.equal(app.render().bar.type, 'PersistentPlaybackBar')
  app.render().onNowPlayingChange(true)
  assert.equal(app.render().bar, undefined)
  app.render().onNowPlayingChange(false)
  const closing = app.render()
  assert.equal(closing.bar, undefined)
  app.setMode('off')
  closing.exitComplete()
  assert.equal(app.render().bar, undefined)
  app.setMode('collapsible')
  assert.equal(app.render().bar.type, 'PlaybackBar')
  app.setMode('persistent')
  assert.equal(app.render().bar.type, 'PersistentPlaybackBar')
})

test('startup keeps fullscreen closed even if an older version saved it as open', () => {
  let reads = 0
  const app = harness('collapsible', {
    getItem() {
      reads++
      return 'true'
    },
    setItem() {
      assert.fail('fullscreen location must not be persisted')
    }
  })
  assert.equal(app.render().nowPlaying, false)
  assert.equal(app.render().playerVisible, false)
  assert.equal(reads, 0)
  app.render().onNowPlayingChange(true)
  assert.equal(app.render().nowPlaying, true)
})

test('fullscreen keeps underlying workspace and titlebar uncovered until enter completes and uncovers immediately on close', () => {
  const { render, app } = harness('persistent')
  const titlebar = () => find(app(), 'Titlebar')
  assert.equal(titlebar().props.playerMode, false)
  assert.equal(titlebar().props.playerActive, false)

  render().onNowPlayingChange(true)
  const entering = render()
  assert.equal(entering.nowPlaying, true)
  assert.equal(entering.playerCovered, false)
  assert.equal(titlebar().props.playerMode, false)
  assert.equal(titlebar().props.playerActive, true)

  entering.enterComplete()
  const covered = render()
  assert.equal(covered.playerCovered, true)
  assert.equal(titlebar().props.playerMode, true)

  covered.onNowPlayingChange(false)
  const closing = render()
  assert.equal(closing.nowPlaying, false)
  assert.equal(closing.playerCovered, false)
  assert.equal(titlebar().props.playerMode, false)
  assert.equal(closing.bar, undefined)

  closing.exitComplete()
  assert.equal(render().playerVisible, false)
  assert.ok(render().bar)
})
