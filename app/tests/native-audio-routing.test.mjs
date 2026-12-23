import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import ts from 'typescript'

const sources = Object.fromEntries(
  ['lib/player.ts', 'lib/platform.ts', 'features/playback/state/player-store.ts'].map((path) => [
    path,
    ts.transpileModule(readFileSync(new URL(`../src/${path}`, import.meta.url), 'utf8'), {
      compilerOptions: { module: ts.ModuleKind.CommonJS }
    }).outputText
  ])
)

function harness({ platform = 'Windows', tauri = true } = {}) {
  const navigator = { userAgent: platform }
  const calls = []
  const required = []
  const registered = []
  const unlistened = []
  const listeners = new Map()
  const errors = []
  const fm = { created: 0, updated: 0, disposed: 0 }
  const state = {
    sequence: 1,
    queueRevision: 1,
    revision: 1,
    index: null,
    status: 'paused',
    volume: platform === 'Android' ? 1 : 0.8,
    privateFmSession: null,
    shuffle: false,
    repeatMode: 'off',
    playbackOptions: {
      fades: true,
      crossfade: true,
      crossfadeDurationMs: 6000,
      taskbarCover: false,
      autoplay: false
    },
    deviceId: platform === 'Android' ? null : 'native-output-id',
    actualQuality: null,
    error: null,
    mediaError: null
  }
  const progress = {
    sequence: 1,
    revision: 1,
    positionMs: 12000,
    durationMs: 180000,
    status: 'paused'
  }
  const bootstrap = {
    state,
    queue: { sequence: 1, queueRevision: 1, queue: [], shuffleOrder: [] },
    progress
  }
  function compile(path, modules = {}) {
    const exports = {}
    runInNewContext(sources[path], {
      exports,
      navigator,
      performance: { now: () => 100 },
      require(name) {
        required.push(name)
        assert.ok(Object.hasOwn(modules, name), `unexpected dependency: ${name}`)
        return modules[name]
      }
    })
    return exports
  }
  const modules = {
    '@/lib/platform': compile('lib/platform.ts'),
    '@/features/playback/state/player-store': compile('features/playback/state/player-store.ts'),
    '@/features/music/scoped-query': { ScopedMusicQueries: class {} },
    '@/features/music/cover-image': { coverOriginal: (value) => value },
    '@/features/library/shared/library-preview': { clearLibraryPreviews() {} },
    '@/features/discovery/private-fm': {
      createPrivateFm() {
        fm.created++
        return {
          update: () => fm.updated++,
          dispose: () => fm.disposed++
        }
      }
    },
    '@tauri-apps/api/core': { isTauri: () => tauri },
    '@tauri-apps/api/event': {
      async listen(name, listener) {
        registered.push(name)
        listeners.set(name, listener)
        return () => {
          unlistened.push(name)
          listeners.delete(name)
        }
      }
    },
    '@/lib/diagnostics': {
      reportCaughtError: (operation, cause) => errors.push({ operation, cause }),
      async diagnosticInvoke(command, args) {
        calls.push([command, args])
        assert.equal(command, 'player_snapshot')
        return bootstrap
      }
    },
    react: {},
    '@/lib/runtime-cache': { cachedCommands: new Set() }
  }
  return {
    player: compile('lib/player.ts', modules),
    calls,
    required,
    registered,
    unlistened,
    listeners,
    errors,
    fm,
    state,
    progress,
    emit(name, payload) {
      assert.ok(listeners.has(name), `missing listener: ${name}`)
      listeners.get(name)({ payload })
    }
  }
}

for (const platform of ['Windows', 'Macintosh', 'Linux', 'Android'])
  test(`${platform} connects playback state without a WebAudio executor`, async () => {
    const app = harness({ platform })
    const disconnect = await app.player.connectPlayer()
    try {
      assert.equal(app.required.includes('@/features/playback/audio/web-audio'), false)
      assert.equal(app.registered.includes('web-audio-control'), false)
      assert.deepEqual(
        app.calls.map(([command]) => command),
        ['player_snapshot']
      )
      assert.equal(app.player.getPlayer().deviceId, app.state.deviceId)
      assert.equal(app.player.getPlayer().playbackOptions, app.state.playbackOptions)
      assert.equal(app.player.getProgress().positionMs, 12000)
      app.emit('player-state', {
        ...app.state,
        sequence: 2,
        volume: platform === 'Android' ? 1 : 0.3,
        playbackOptions: { ...app.state.playbackOptions, autoplay: true }
      })
      app.emit('player-progress', { ...app.progress, sequence: 2, positionMs: 24000 })
      assert.equal(app.player.getPlayer().volume, platform === 'Android' ? 1 : 0.3)
      assert.equal(app.player.getPlayer().playbackOptions.autoplay, true)
      assert.equal(app.player.getProgress().positionMs, 24000)
      assert.deepEqual(app.errors, [])
    } finally {
      disconnect()
    }
    assert.equal(app.listeners.size, 0)
    assert.deepEqual(app.unlistened, app.registered)
    assert.equal(app.fm.disposed, 1)
  })

for (const platform of ['Windows', 'Android'])
  test(`${platform} observer windows synchronize without owning an audio executor`, async () => {
    const app = harness({ platform })
    const disconnect = await app.player.connectPlayer({ observerOnly: true })
    try {
      assert.equal(app.required.includes('@/features/playback/audio/web-audio'), false)
      assert.equal(app.listeners.has('web-audio-control'), false)
      assert.deepEqual(
        app.calls.map(([command]) => command),
        ['player_snapshot']
      )
      assert.equal(app.player.getProgress().positionMs, 12000)
      assert.equal(app.fm.created, 0)
    } finally {
      disconnect()
    }
    assert.equal(app.listeners.size, 0)
  })

test('a browser preview does not connect to native playback state', async () => {
  const app = harness({ platform: 'Android', tauri: false })
  const disconnect = await app.player.connectPlayer()
  disconnect()
  assert.equal(app.fm.created, 0)
  assert.deepEqual(app.calls, [])
  assert.deepEqual(app.registered, [])
})
