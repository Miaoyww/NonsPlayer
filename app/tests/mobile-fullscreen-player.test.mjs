import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import { test } from 'node:test'
import ts from 'typescript'

function harness({ orientation = 'portrait' } = {}) {
  let page = 'overview'
  let rendered = 0
  let lyricsActive
  let closed = 0
  const details = []
  const gestures = []
  const jsx = (type, props) => ({ type, props })
  const modules = {
    react: {
      useRef: (initial) => ({ current: initial }),
      useEffect: () => {},
      useState: (initial) => [initial, () => {}]
    },
    'react/jsx-runtime': { jsx, jsxs: jsx },
    '@tauri-apps/api/core': { isTauri: () => true },
    'lucide-react': {},
    '@/motion': {
      OVERLAY_PRIORITY: { sheetPanel: 30 },
      useMotionPolicy: () => ({
        mode: 'full',
        tokens: { sheetSpring: { type: 'tween', duration: 0.2, ease: [0.22, 1, 0.36, 1] } }
      }),
      useOverlayLayer: () => {},
      useGesture: (config) => gestures.push(config)
    },
    '@/lib/android-viewport': {
      useAndroidViewportState: () => ({
        orientation,
        keyboardOpen: false,
        landscapeCompact: orientation === 'landscape'
      })
    },
    '@/components/music/action-button': { ActionButton: 'button' },
    '@/components/music/cover': { Cover: 'cover' },
    '@/components/music/mobile-song-sheet': { MobileSongMenuSheet: 'MobileSongMenuSheet' },
    '@/components/music/music-links': { TrackArtists: 'artists' },
    '@/components/ui/dot-nav': { DotNav: 'DotNav' },
    '@/components/music/song-actions': {
      useSongActions: () => ({ details: (track) => details.push(track) })
    },
    '@/features/lyrics/use-mobile-lyrics-page': {
      useMobileLyricsPage: () => ({
        page,
        lyricsPage: page === 'lyrics',
        informationPage: page === 'information',
        showPage: (next) => {
          page = next
        },
        showLyricsPage: () => {
          page = 'lyrics'
        },
        showInformationPage: () => {
          page = 'information'
        },
        showOverview: () => {
          page = 'overview'
        }
      })
    },
    '@/lib/player': { usePlayer: () => ({ repeatMode: 'off', shuffle: false }) },
    '../now-playing/current-track-like': { CurrentTrackLike: 'like' },
    '../now-playing/music-options': { QualitySelect: 'quality' },
    '../now-playing/now-playing-information': {
      NowPlayingInformation: 'NowPlayingInformation'
    },
    '../controls/playback-timeline': { PlaybackTimeline: 'timeline' },
    '../controls/playback-transport': { PlaybackTransport: 'transport' }
  }
  const exports = {}
  runInNewContext(
    ts.transpileModule(
      readFileSync(
        new URL('../src/features/playback/mobile/mobile-fullscreen-player.tsx', import.meta.url),
        'utf8'
      ),
      {
        compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX }
      }
    ).outputText,
    { exports, require: (name) => modules[name] ?? {} }
  )
  const track = { key: 'test', title: '测试歌曲', artist: '测试歌手', cover: 'cover.jpg' }
  return {
    details,
    gestures,
    track,
    get page() {
      return page
    },
    get closed() {
      return closed
    },
    get rendered() {
      return rendered
    },
    get lyricsActive() {
      return lyricsActive
    },
    render: () =>
      exports.MobileFullscreenPlayer({
        track,
        present: true,
        loading: false,
        onError() {},
        onQueue() {},
        onRefresh() {},
        onClose() {
          closed++
        },
        renderLyrics(active) {
          rendered++
          lyricsActive = active
          return 'lyrics'
        }
      })
  }
}

function find(node, predicate) {
  if (!node) return
  if (Array.isArray(node)) {
    for (const child of node) {
      const found = find(child, predicate)
      if (found) return found
    }
    return
  }
  if (typeof node !== 'object') return
  if (predicate(node)) return node
  for (const child of [node.props?.children, node.props?.leadingControl].flat()) {
    const found = find(child, predicate)
    if (found) return found
  }
}

test('dot navigation switches among cover, lyrics and song information, keeps lyrics rendered, and close still closes', () => {
  const app = harness()
  let view = app.render()
  assert.equal(view.props['data-mobile-view'], 'overview')
  assert.equal(app.rendered, 1)
  assert.equal(app.lyricsActive, true)
  assert.equal(
    find(view, (node) => node.props?.['aria-label'] === '查看歌词'),
    undefined
  )
  assert.equal(
    find(view, (node) => node.type === 'NowPlayingInformation'),
    undefined
  )
  const menu = find(view, (node) => node.type === 'MobileSongMenuSheet')
  assert.equal(menu.props.track, app.track)
  assert.equal(typeof menu.props.onRefresh, 'function')
  const dots = () => find(app.render(), (node) => node.type === 'DotNav')
  assert.equal(
    dots()
      .props.items.map((item) => item.label)
      .join('|'),
    '封面|歌词|歌曲信息'
  )
  dots().props.onSelect(1)
  view = app.render()
  assert.equal(view.props['data-mobile-view'], 'lyrics')
  assert.equal(app.lyricsActive, true)
  dots().props.onSelect(2)
  assert.equal(app.page, 'information')
  view = app.render()
  assert.equal(view.props['data-mobile-view'], 'information')
  const information = find(view, (node) => node.type === 'NowPlayingInformation')
  assert.equal(information.props.track, app.track)
  dots().props.onSelect(0)
  view = app.render()
  assert.equal(view.props['data-mobile-view'], 'overview')
  find(view, (node) => node.props?.['aria-label'] === '返回音乐').props.onClick()
  assert.equal(app.closed, 1)
})

function swipeHarness({ page: initialPage = 'overview' } = {}) {
  let page = initialPage
  const refs = []
  let gesture
  const jsx = (type, props) => ({ type, props })
  const modules = {
    react: {
      useRef: (initial) => {
        const ref = { current: initial }
        refs.push(ref)
        return ref
      },
      useEffect: (effect) => {
        effect()
      },
      useState: (initial) => [initial, () => {}]
    },
    'react/jsx-runtime': { jsx, jsxs: jsx },
    '@/motion': {
      useGesture: (options) => {
        gesture = options
      }
    },
    '@/lib/android-viewport': {
      useAndroidViewportState: () => ({
        orientation: 'portrait',
        keyboardOpen: false,
        landscapeCompact: false
      })
    },
    '@/components/music/action-button': { ActionButton: 'button' },
    '@/components/music/cover': { Cover: 'cover' },
    '@/components/music/mobile-song-sheet': { MobileSongMenuSheet: 'MobileSongMenuSheet' },
    '@/components/music/music-links': { TrackArtists: 'artists' },
    '@/components/ui/dot-nav': { DotNav: 'DotNav' },
    '@/features/lyrics/use-mobile-lyrics-page': {
      useMobileLyricsPage: () => ({
        page,
        lyricsPage: page === 'lyrics',
        informationPage: page === 'information',
        showPage: (next) => {
          page = next
        },
        showLyricsPage: () => {
          page = 'lyrics'
        },
        showInformationPage: () => {
          page = 'information'
        },
        showOverview: () => {
          page = 'overview'
        }
      })
    },
    '../now-playing/current-track-like': { CurrentTrackLike: 'like' },
    '../now-playing/music-options': { QualitySelect: 'quality' },
    '../now-playing/now-playing-information': {
      NowPlayingInformation: 'NowPlayingInformation'
    },
    '../controls/playback-timeline': { PlaybackTimeline: 'timeline' },
    '../controls/playback-transport': { PlaybackTransport: 'transport' }
  }
  const exports = {}
  runInNewContext(
    ts.transpileModule(
      readFileSync(
        new URL('../src/features/playback/mobile/mobile-fullscreen-player.tsx', import.meta.url),
        'utf8'
      ),
      {
        compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX }
      }
    ).outputText,
    { exports, require: (name) => modules[name] ?? {} }
  )
  exports.MobileFullscreenPlayer({
    track: { key: 'test', title: 'title', artist: 'artist' },
    present: true,
    loading: false,
    onRefresh() {},
    onClose() {},
    onError() {},
    renderLyrics: () => 'lyrics',
    lyricControls: null,
    background: null
  })
  const pageElement = () => ({ style: {} })
  const pages = [pageElement(), pageElement(), pageElement()]
  const track = { clientWidth: 400, style: {}, children: pages }
  refs[1].current = track
  return {
    get page() {
      return page
    },
    gesture,
    pages,
    track
  }
}

test('swiping follows the finger, clamps at both page edges, and stops painting offstage pages', () => {
  const app = swipeHarness()
  app.gesture.onStart()
  app.gesture.onMove({ dx: -100 })
  assert.equal(app.track.style.transform, 'translate3d(-25%, 0, 0)')
  assert.deepEqual(
    app.pages.map((page) => page.style.visibility),
    ['', '', 'hidden']
  )
  app.gesture.onMove({ dx: 100 })
  assert.equal(app.track.style.transform, 'translate3d(0%, 0, 0)')
  assert.deepEqual(
    app.pages.map((page) => page.style.visibility),
    ['', 'hidden', 'hidden']
  )
  app.gesture.onEnd({ dx: 100, velocity: 0.5, cancelled: false })
})

test('swiping left from cover or lyrics commits to the next page', () => {
  const fromCover = swipeHarness()
  fromCover.gesture.onStart()
  fromCover.gesture.onMove({ dx: -100 })
  fromCover.gesture.onEnd({ dx: -100, velocity: -0.5, cancelled: false })
  assert.equal(fromCover.page, 'lyrics')

  const fromLyrics = swipeHarness({ page: 'lyrics' })
  fromLyrics.gesture.onStart()
  fromLyrics.gesture.onMove({ dx: -100 })
  assert.equal(fromLyrics.track.style.transform, 'translate3d(-125%, 0, 0)')
  assert.deepEqual(
    fromLyrics.pages.map((page) => page.style.visibility),
    ['hidden', '', '']
  )
  fromLyrics.gesture.onEnd({ dx: -100, velocity: -0.5, cancelled: false })
  assert.equal(fromLyrics.page, 'information')
})

test('short swipes settle back on the lyrics page', () => {
  const app = swipeHarness({ page: 'lyrics' })
  app.gesture.onStart()
  app.gesture.onMove({ dx: -120 })
  assert.equal(app.track.style.transform, 'translate3d(-130%, 0, 0)')
  assert.deepEqual(
    app.pages.map((page) => page.style.visibility),
    ['hidden', '', '']
  )
  app.gesture.onMove({ dx: 40 })
  assert.equal(app.track.style.transform, 'translate3d(-90%, 0, 0)')
  assert.deepEqual(
    app.pages.map((page) => page.style.visibility),
    ['', '', 'hidden']
  )
  app.gesture.onEnd({ dx: 40, velocity: 0.2, cancelled: false })
  assert.equal(app.page, 'lyrics')
})

test('song information is the rightmost page and swipes back to lyrics', () => {
  const app = swipeHarness({ page: 'information' })
  app.gesture.onStart()
  app.gesture.onMove({ dx: -120 })
  assert.equal(app.track.style.transform, 'translate3d(-200%, 0, 0)')
  assert.deepEqual(
    app.pages.map((page) => page.style.visibility),
    ['hidden', 'hidden', '']
  )
  app.gesture.onEnd({ dx: -120, velocity: -0.5, cancelled: false })
  assert.equal(app.page, 'information')
  app.gesture.onStart()
  app.gesture.onMove({ dx: 100 })
  assert.equal(app.track.style.transform, 'translate3d(-175%, 0, 0)')
  assert.deepEqual(
    app.pages.map((page) => page.style.visibility),
    ['hidden', '', '']
  )
  app.gesture.onEnd({ dx: 100, velocity: 0.5, cancelled: false })
  assert.equal(app.page, 'lyrics')
})

test('landscape mode enables split lyrics state and disables horizontal cover-lyrics flip gesture', () => {
  const app = harness({ orientation: 'landscape' })
  const tree = app.render()
  assert.equal(tree.props['data-landscape-split'], 'true')
  assert.equal(tree.props['data-landscape-idle'], 'false')
  assert.equal(app.rendered, 1, 'landscape split must mount lyrics immediately')
  const flipGesture = app.gestures.find((g) => g.ownerId === 'mobile-player-flip')
  assert.equal(flipGesture?.enabled, false, 'horizontal flip gesture must be disabled in landscape split')
  assert.equal(
    find(tree, (node) => node.props?.['aria-label'] === '查看歌词'),
    undefined,
    'open-lyrics overlay trigger must be omitted in landscape split'
  )
})
