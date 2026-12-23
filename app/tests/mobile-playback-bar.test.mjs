import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import { test } from 'node:test'
import ts from 'typescript'

function harness({
  queue = ['a', 'b', 'c'],
  index = 1,
  repeatMode = 'off',
  shuffle = false,
  shuffleOrder = [],
  native = true
} = {}) {
  const nativeCalls = []
  let gesture
  const jsx = (type, props) => ({ type, props })
  const state = {
    actualQuality: undefined,
    index,
    queue: queue.map((key) => ({ key, title: key, artist: 'artist' })),
    status: 'playing',
    repeatMode,
    shuffle,
    shuffleOrder
  }
  const modules = {
    react: { useRef: (initial) => ({ current: initial }) },
    'react/jsx-runtime': { jsx, jsxs: jsx },
    '@tauri-apps/api/core': { isTauri: () => native },
    '@/motion': {
      FloatingChromeSurface: 'FloatingChromeSurface',
      useMotionPolicy: () => ({ mode: 'full', tokens: { tapScale: 0.96 } }),
      useGesture: (options) => {
        gesture = options
      },
      shouldCommitGesture: (dx, velocity) =>
        Math.abs(dx) >= 32 || (Math.abs(velocity) >= 0.28 && Math.abs(dx) >= 16)
    },
    '@/lib/player': {
      adjacentIndex: (value, direction) => {
        if (value.index === null || !value.queue[value.index]) return null
        const order = value.shuffle ? value.shuffleOrder : null
        const slot = order ? order.indexOf(value.index) : value.index
        if (slot < 0) return null
        const count = order ? order.length : value.queue.length
        let target = slot + (direction === 'next' ? 1 : -1)
        if (target < 0 || target >= count) {
          if (!value.shuffle && value.repeatMode === 'off') return null
          target = (target + count) % count
        }
        return order ? order[target] : target
      },
      nativeCall: (command, args) => {
        nativeCalls.push({ command, args })
        return Promise.resolve()
      },
      statusLabels: { playing: '播放中' },
      usePlayer: () => state,
      useProgress: () => ({ positionMs: 0, durationMs: 100 })
    },
    '@/components/music/action-button': { ActionButton: 'button' },
    '@/components/music/cover': { Cover: 'cover' },
    '@/components/music/track-title': { trackDisplayTitle: (track) => track.title },
    '@/features/playback/bar/playback-notice': { PlaybackNotice: 'notice' }
  }
  const exports = {}
  runInNewContext(
    ts.transpileModule(
      readFileSync(
        new URL('../src/features/playback/bar/mobile-playback-bar.tsx', import.meta.url),
        'utf8'
      ),
      {
        compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX }
      }
    ).outputText,
    { exports, require: (name) => modules[name] ?? {} }
  )
  return {
    nativeCalls,
    get gesture() {
      return gesture
    },
    render: () =>
      exports.MobilePlaybackBar({
        onLyrics() {},
        onQueue() {},
        onError() {}
      })
  }
}

test('swiping the mobile playback track left plays the next track and right plays the previous', () => {
  const app = harness()
  app.render()
  assert.equal(app.gesture.axis, 'x')
  app.gesture.onEnd({ dx: -80, velocity: -0.6, cancelled: false })
  app.gesture.onEnd({ dx: 80, velocity: 0.6, cancelled: false })
  assert.deepEqual(
    app.nativeCalls.map((call) => `${call.command}:${call.args.action}`),
    ['player_action:next', 'player_action:previous']
  )
})

test('ignores short or cancelled swipes and blocks unavailable directions at queue edges', () => {
  const app = harness({ index: 2 })
  app.render()
  app.gesture.onEnd({ dx: -80, velocity: -0.6, cancelled: false })
  assert.equal(app.nativeCalls.length, 0)
  app.gesture.onEnd({ dx: 16, velocity: 0.1, cancelled: false })
  app.gesture.onEnd({ dx: 80, velocity: 0.6, cancelled: true })
  assert.equal(app.nativeCalls.length, 0)
  app.gesture.onEnd({ dx: 80, velocity: 0.6, cancelled: false })
  assert.deepEqual(
    app.nativeCalls.map((call) => `${call.command}:${call.args.action}`),
    ['player_action:previous']
  )
})

test('disables swipe switching without a current track', () => {
  const app = harness({ index: null })
  app.render()
  assert.equal(app.gesture.enabled, false)
})
