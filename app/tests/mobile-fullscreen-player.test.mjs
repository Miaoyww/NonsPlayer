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
    '../now-playing/now-playing-menu': { NowPlayingMenu: 'menu' },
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
