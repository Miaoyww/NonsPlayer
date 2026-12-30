import { errorNoticeModule } from './helpers/error-notice.mjs'
import { sourceCapabilities } from './helpers/source-capabilities.mjs'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import { test } from 'node:test'
import ts from 'typescript'
const jsx = (type, props) => ({ type, props })
function load(path, modules) {
  const exports = {}
  runInNewContext(
    ts.transpileModule(readFileSync(new URL(path, import.meta.url), 'utf8'), {
      compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX }
    }).outputText,
    {
      exports,
      window: {},
      require: (name) => (name === '@/components/error-notice' ? errorNoticeModule : modules[name])
    }
  )
  return exports
}
const react = {
  useState: (value) => [typeof value === 'function' ? value() : value, () => {}],
  useEffect() {},
  useLayoutEffect() {},
  useCallback: (fn) => fn,
  useRef: (value) => ({ current: value }),
  lazy: () => 'LazyPage',
  Suspense: 'Suspense'
}
const base = {
  '@/features/playback/recovery/playback-recovery': { PlaybackRecovery: () => null },
  react,
  'react/jsx-runtime': { jsx, jsxs: jsx },
  '@tauri-apps/api/core': { isTauri: () => true },
  'lucide-react': {},
  '@/lib/platform': { isAndroid: () => false }
}
function flatten(node) {
  if (Array.isArray(node)) return node.flatMap(flatten)
  if (node && typeof node === 'object') {
    if (typeof node.type === 'function') return [node, ...flatten(node.type(node.props))]
    return [node, ...flatten(node.props?.children)]
  }
  return []
}
test('unresolved startup source renders the actual library shell instead of the source selection empty page', () => {
  const modules = {
    '@/features/music/source-capabilities': sourceCapabilities,
    ...base,
    '@/features/workspace/music-navigation': {
      ScopedMusicPage: ({ children }) => children,
      useMusicNavigation: () => ({ page: { view: 'library', query: '' }, navigate() {} }),
      useNavigationActions: () => ({
        navigate() {},
        navigateRoute() {},
        back: () => false,
        forward() {}
      })
    },
    './use-primary-music-page': { usePrimaryMusicPage: () => true },
    './use-android-back': { useAndroidBack() {} },
    'motion/react': {
      AnimatePresence: ({ children }) => children,
      motion: new Proxy({}, { get: (_t, tag) => tag }),
      useReducedMotion: () => false,
      useIsPresent: () => true,
      useInView: () => true
    },
    './page-error-boundary': { PageErrorBoundary: ({ children }) => children },
    '@/motion': {
      useMotionMode: () => 'full',
      useMotionPolicy: () => ({
        mode: 'full',
        tokens: { noticeTransition: { duration: 0 }, islandSpring: { duration: 0 } }
      }),
      pagePushTransition: () => ({ duration: 0 }),
      pageSlideMetrics: () => ({ enterY: 0, exitY: 0, enterDuration: 0, exitDuration: 0 }),
      MOTION_EASE: {
        push: [0.22, 1, 0.36, 1],
        pop: [0.25, 0.9, 0.3, 1],
        exit: [0.4, 0, 1, 1]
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
    },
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
    '@/features/settings/shell/settings-sections': { settingsSections: [] },
    '@/features/music/use-music-sources': {
      useMusicSources: () => ({ statuses: [], loading: true, revision: 0, error: '' }),
      useMusicSourcesError: () => ''
    },
    '@/features/music/source-label': { sourceLabel: String },
    '@/lib/player': { usePlayer: () => ({}) },
    '@/features/settings/appearance/use-interface-density': {
      useInterfaceDensity: () => ['standard']
    },
    '@/features/playback/bar/use-playback-bar-mode': { usePlaybackBarMode: () => ['off'] },
    '@/features/playback/shortcuts/use-playback-shortcuts': { usePlaybackShortcuts() {} },
    '@/features/lyrics/fullscreen-player': { FullscreenPlayer: 'FullscreenPlayer' },
    '@/features/lyrics/use-lyrics-playback': { PlaybackLyricsProvider: 'PlaybackLyricsProvider' },
    '@/features/library/collection/collection-actions': {
      CollectionActionsProvider: 'Collections'
    },
    '@/components/music/song-actions': { SongActionsProvider: 'Songs' },
    '@/components/music/list-find': { ListFindProvider: 'Find' },
    '@/components/music/track-search-context': { TrackSearchContext: { Provider: 'Search' } },
    '@/components/music/loading': {
      LibraryPageSkeleton: 'LibraryPageSkeleton',
      MusicPageSkeleton: 'MusicPageSkeleton'
    },
    '@/components/music/action-button': { ActionButton: 'ActionButton' },
    '@/components/music/music-page': { MusicPage: 'MusicPage' },
    '@/features/lyrics/lyrics-view': { default: 'LyricsView' },
    '@/features/playback/now-playing/music-options': {},
    '@/plugins/host': {},
    '@/features/playback/bar/playback-bar': {},
    '@/features/playback/bar/persistent-playback-bar': {},
    '@/features/queue/queue-page': {},
    '@/features/tools/tools-page': {},
    '@/features/aggregate/aggregate-page': {
      __esModule: true,
      default: 'AggregatePage',
      AggregateSection: 'AggregateSection'
    },
    '@tauri-apps/api/event': {},
    '@tauri-apps/plugin-dialog': {},
    '@/lib/runtime-cache': { invalidateNativeCache() {} }
  }
  modules['./use-playback-notices'] = load(
    '../src/features/workspace/use-playback-notices.ts',
    modules
  )
  modules['./use-local-library-sync'] = load(
    '../src/features/workspace/use-local-library-sync.ts',
    modules
  )
  modules['./use-import-music'] = load('../src/features/workspace/use-import-music.ts', modules)
  modules['./workspace-route-view'] = load(
    '../src/features/workspace/workspace-route-view.tsx',
    modules
  )
  const { MusicWorkspace } = load('../src/features/workspace/music-workspace.tsx', modules)
  const tree = MusicWorkspace({
    nowPlaying: false,
    playerVisible: false,
    onNowPlayingChange() {},
    onPlayerExitComplete() {}
  })
  assert.ok(flatten(tree).some((node) => node.type === 'LibraryPageSkeleton'))
  assert.equal(JSON.stringify(tree).includes('正在读取音乐来源'), false)
})

test('mobile TabRootSlot shares WorkspaceRouteView and renders mediaLibrary redirect buttons', () => {
  const navigated = []
  const routeModules = {
    ...base,
    '@/lib/platform': { isAndroid: () => true },
    react: { ...react, memo: (fn) => fn },
    '@/features/music/source-capabilities': sourceCapabilities,
    '@/features/workspace/music-navigation': {
      useMusicNavigation: () => ({ page: { view: 'library', query: '' } }),
      useNavigationActions: () => ({
        navigate: (...args) => navigated.push(args),
        navigateRoute() {},
        back: () => false,
        forward() {}
      })
    },
    '@/features/music/use-music-sources': {
      useMusicSources: () => ({
        preferences: { current: 'subsonic' },
        statuses: [
          {
            enabled: true,
            descriptor: {
              source: 'subsonic',
              name: 'Subsonic',
              capabilities: ['mediaLibrary']
            }
          }
        ],
        loading: false,
        revision: 1,
        error: ''
      })
    },
    '@/features/music/source-label': { sourceLabel: () => 'Subsonic' },
    '@/components/music/loading': {
      LibraryPageSkeleton: 'LibraryPageSkeleton',
      MusicPageSkeleton: 'MusicPageSkeleton'
    },
    '@/components/music/action-button': { ActionButton: 'ActionButton' },
    '@/components/music/music-page': { MusicPage: 'MusicPage' },
    '@/features/aggregate/aggregate-page': {
      __esModule: true,
      default: 'AggregatePage',
      AggregateSection: 'AggregateSection'
    },
    '@/features/queue/queue-page': {},
    '@/features/tools/tools-page': {},
    '@/features/lyrics/fullscreen-player': { loadLyricsView: async () => ({}) },
    '@/plugins/host': {}
  }
  routeModules['@/features/workspace/workspace-route-view'] = load(
    '../src/features/workspace/workspace-route-view.tsx',
    routeModules
  )
  const { TabRootSlot } = load('../src/features/mobile/tab-root-slot.tsx', routeModules)
  const tree = TabRootSlot({
    v: 'library',
    onError() {},
    onNotice() {},
    refresh: 0,
    importing: false,
    onImport() {}
  })
  const buttons = flatten(tree).filter((node) => node.type === 'ActionButton')
  assert.deepEqual(
    buttons.map((button) => button.props.children),
    ['打开媒体库', '选择音乐来源']
  )
  buttons[0].props.onClick()
  buttons[1].props.onClick()
  assert.deepEqual(navigated, [['local'], ['accounts']])
})
