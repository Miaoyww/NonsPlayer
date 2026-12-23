import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import { test } from 'node:test'
import ts from 'typescript'

function harness() {
  let lyricsPage = false
  let rendered = 0
  let lyricsActive
  let visited = false
  let closed = 0
  const details = []
  const jsx = (type, props) => ({ type, props })
  const modules = {
    react: {
      useRef: (initial) => ({ current: initial }),
      useEffect: () => {},
      useState: () => [
        visited,
        (next) => {
          visited = next
        }
      ]
    },
    'react/jsx-runtime': { jsx, jsxs: jsx },
    '@tauri-apps/api/core': { isTauri: () => true },
    'lucide-react': {},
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
        lyricsPage,
        showLyricsPage: () => {
          lyricsPage = true
        },
        showOverview: () => {
          lyricsPage = false
        }
      })
    },
    '@/lib/player': { usePlayer: () => ({ repeatMode: 'off', shuffle: false }) },
    '../now-playing/current-track-like': { CurrentTrackLike: 'like' },
    '../now-playing/music-options': { QualitySelect: 'quality' },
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
    track,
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

test('dot navigation switches between cover and lyrics, keeps lyrics rendered, and close still closes', () => {
  const app = harness()
  let view = app.render()
  assert.equal(view.props['data-mobile-view'], 'overview')
  assert.equal(app.rendered, 1)
  assert.equal(app.lyricsActive, true)
  assert.equal(
    find(view, (node) => node.props?.['aria-label'] === '查看歌词'),
    undefined
  )
  const menu = find(view, (node) => node.type === 'MobileSongMenuSheet')
  assert.equal(menu.props.track, app.track)
  assert.equal(typeof menu.props.onRefresh, 'function')
  find(view, (node) => node.type === 'DotNav').props.onSelect(1)
  view = app.render()
  assert.equal(view.props['data-mobile-view'], 'lyrics')
  assert.equal(app.lyricsActive, true)
  find(view, (node) => node.type === 'DotNav').props.onSelect(0)
  view = app.render()
  assert.equal(view.props['data-mobile-view'], 'overview')
  find(view, (node) => node.props?.['aria-label'] === '返回音乐').props.onClick()
  assert.equal(app.closed, 1)
})

function swipeHarness({ lyricsPage: initialLyrics = false } = {}) {
  let lyricsPage = initialLyrics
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
    '@/components/music/action-button': { ActionButton: 'button' },
    '@/components/music/cover': { Cover: 'cover' },
    '@/components/music/mobile-song-sheet': { MobileSongMenuSheet: 'MobileSongMenuSheet' },
    '@/components/music/music-links': { TrackArtists: 'artists' },
    '@/components/ui/dot-nav': { DotNav: 'DotNav' },
    '@/features/lyrics/use-mobile-lyrics-page': {
      useMobileLyricsPage: () => ({
        lyricsPage,
        showLyricsPage: () => {
          lyricsPage = true
        },
        showOverview: () => {
          lyricsPage = false
        }
      })
    },
    '../now-playing/current-track-like': { CurrentTrackLike: 'like' },
    '../now-playing/music-options': { QualitySelect: 'quality' },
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
  const page = () => ({ style: {} })
  const pages = [page(), page()]
  const track = { clientWidth: 400, style: {}, children: pages }
  refs[1].current = track
  return { gesture, pages, track }
}

test('swiping follows the finger, clamps at both page edges, and stops painting the offstage page', () => {
  const app = swipeHarness()
  app.gesture.onStart()
  app.gesture.onMove({ dx: -100 })
  assert.equal(app.track.style.transform, 'translate3d(-25%, 0, 0)')
  assert.equal(app.pages[0].style.visibility, '')
  assert.equal(app.pages[1].style.visibility, '')
  app.gesture.onMove({ dx: 100 })
  assert.equal(app.track.style.transform, 'translate3d(0%, 0, 0)')
  assert.equal(app.pages[0].style.visibility, '')
  assert.equal(app.pages[1].style.visibility, 'hidden')
  app.gesture.onEnd({ dx: 100, velocity: 0.5, cancelled: false })
})

test('continuing to swipe left on the lyrics page keeps it stationary and hides the cover page', () => {
  const app = swipeHarness({ lyricsPage: true })
  app.gesture.onStart()
  app.gesture.onMove({ dx: -120 })
  assert.equal(app.track.style.transform, 'translate3d(-100%, 0, 0)')
  assert.equal(app.pages[0].style.visibility, 'hidden')
  assert.equal(app.pages[1].style.visibility, '')
  app.gesture.onMove({ dx: 40 })
  assert.equal(app.track.style.transform, 'translate3d(-90%, 0, 0)')
  assert.equal(app.pages[0].style.visibility, '')
  app.gesture.onEnd({ dx: 40, velocity: 0.2, cancelled: false })
})
