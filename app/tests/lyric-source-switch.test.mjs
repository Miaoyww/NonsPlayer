import { errorNoticeModule } from './helpers/error-notice.mjs'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import ts from 'typescript'

const local = {
  key: 'local:disney',
  title: 'Mad at Disney',
  durationMs: 135000,
  source: { kind: 'local', path: 'disney.mp3', neteaseId: null }
}
const streamed = {
  key: 'ncm:disney',
  title: 'Mad at Disney',
  durationMs: 136000,
  source: { kind: 'online', track: { reference: { source: 'netease', kind: 'track', id: '1' } } }
}
const localLyrics = { source: 'local', format: 'lrc', content: 'local line lyrics' }
const streamLyrics = {
  source: 'netease',
  format: 'yrc',
  content: 'stream word lyrics with translation'
}

async function harness(track, settle = true, localSource = 'local', offsetMs = null) {
  let globalOffsetMs = -200
  let sources = { localSource, amll: true, qq: true }
  let present = true
  let open = true
  let panelHidden = false
  let exits = 0
  const document = new EventTarget()
  let player = { queue: [track], index: 0, status: 'playing', revision: 0 }
  const states = []
  const effects = []
  const events = []
  const pending = []
  const parsed = []
  const requests = []
  const savedOffsets = []
  let saveError
  const localPreferences = {}
  const cache = { revision: 0 }
  let rendererLoads = 0
  let cursor = 0
  const jsx = (type, props) => ({ type, props })
  const modules = {
    '@/lib/runtime-cache': { requestCache: cache, RUNTIME_TTL: 600000 },
    '@/lib/platform': { isAndroid: () => false },
    react: {
      useState(initial) {
        const index = cursor++
        states[index] ??= { value: typeof initial === 'function' ? initial() : initial }
        return [
          states[index].value,
          (value) => {
            states[index].value = typeof value === 'function' ? value(states[index].value) : value
          }
        ]
      },
      useRef(value) {
        const index = cursor++
        states[index] ??= { value: { current: value } }
        return states[index].value
      },
      useEffect: (fn) => effects.push(fn),
      useCallback: (fn) => fn,
      useMemo: (fn) => fn(),
      lazy: () => 'DeferredLyricRenderer',
      Suspense: 'Suspense'
    },
    'react/jsx-runtime': { jsx, jsxs: jsx },
    '@/components/ui/panel': { Panel: 'Panel' },
    '@/components/music/action-button': { ActionButton: 'button' },
    '@/features/playback/now-playing/now-playing-tags': { NowPlayingTags: 'NowPlayingTags' },
    '@/features/playback/bar/fullscreen-playback-bar': {
      FullscreenPlaybackBar: 'FullscreenPlaybackBar'
    },
    '@/components/ui/spinner': { Spinner: 'Spinner' },
    './lyric-offset-control': { LyricOffsetControl: 'LyricOffsetControl' },
    '@/features/mv/local-mv-stage': { LocalMvStage: 'LocalMvStage' },
    '@/features/mv/local-mv': { localMvSource: (mv) => mv.path },
    '@/features/mv/mv-alignment-popover': { MvAlignmentPopover: 'MvAlignmentPopover' },
    '@/features/mv/use-local-mv': {
      mvButtonTarget: () => 'mv',
      useLocalMv: () => ({
        mode: 'lyrics',
        selection: undefined,
        linked: false,
        busy: false,
        toggle: async () => 'select',
        refreshBinding: async () => {},
        unlink: async () => false
      })
    },
    './correction': {
      automaticLyrics: { candidate: null, localTtml: null, offsetMs: null }
    },
    './use-lyrics-settings': {
      useLyricsSettings: () => ({ lyricsOffsetMs: globalOffsetMs })
    },
    '@/lib/player': {
      usePlayer: () => player,
      getPlayer: () => player,
      errorText: String,
      nativeCall: async (command, args) => {
        if (command === 'set_lyric_offset') {
          if (saveError) throw saveError
          savedOffsets.push(args)
          return
        }
        return { candidate: null, localTtml: null, offsetMs }
      }
    },
    '@/lib/ipc': {
      ipc: {
        trackParsedLyrics: (key, refresh) =>
          new Promise((resolve) => {
            requests.push({ key, refresh })
            pending.push((value) => {
              if (value) parsed.push(value)
              resolve(
                value
                  ? {
                      source: value.source ?? 'netease',
                      format: value.format ?? 'lrc',
                      timing: 'line',
                      effectiveOffsetMs: 0,
                      lines: [
                        {
                          words: [],
                          translatedLyric: '',
                          romanLyric: '',
                          startTime: 0,
                          endTime: 1000,
                          isBG: false,
                          isDuet: false
                        }
                      ]
                    }
                  : null
              )
            })
          })
      }
    },
    '@/features/lyrics/load-lyrics': {
      lyricTrackVersion: (track) => JSON.stringify(track),
      parsedLyricsToLines: (value) => (value ? value.lines : []),
      loadParsedLyrics: (_track, _refresh, _sources, isCurrent) =>
        new Promise((resolve) => {
          requests.push({ key: _track.key, refresh: _refresh })
          pending.push((value) => {
            if (!isCurrent()) {
              resolve(null)
              return
            }
            if (value) parsed.push(value)
            resolve(
              value
                ? {
                    source: value.source ?? 'netease',
                    format: value.format ?? 'lrc',
                    timing: 'line',
                    effectiveOffsetMs: 0,
                    lines: [
                      {
                        words: [],
                        translatedLyric: '',
                        romanLyric: '',
                        startTime: 0,
                        endTime: 1000,
                        isBG: false,
                        isDuet: false
                      }
                    ]
                  }
                : null
            )
          })
        })
    },
    '@/features/playback/now-playing/now-playing-menu': { NowPlayingMenu: 'NowPlayingMenu' },
    '@/features/local/use-local-preferences': {
      useLocalPreferences: () => ({ options: localPreferences })
    },
    '@/features/lyrics/use-lyric-sources': {
      useLyricSources: () => ({ sources }),
      getLyricSources: () => sources
    },
    '@tauri-apps/api/core': { isTauri: () => true },
    '@tauri-apps/api/event': {
      listen: async (_name, fn) => {
        events.push(fn)
        return () => {}
      }
    },
    'motion/react': {
      motion: { section: 'section' },
      useIsPresent: () => present,
      useReducedMotion: () => false
    },
    './panel-visibility': {
      usePanelHidden: () => [
        panelHidden,
        (value) => {
          panelHidden = typeof value === 'function' ? value(panelHidden) : value
        }
      ]
    },
    '@/plugins/host': {
      FULLSCREEN_PLAYER_ACTION_SLOT: 'fullscreen.player.actions',
      FULLSCREEN_PLAYER_PANEL_SLOT: 'fullscreen.player.panel',
      PluginSlot: 'PluginSlot',
      PluginView: 'PluginView',
      usePluginViews: () => []
    }
  }
  const loadFile = (path) => {
    const out = {}
    const { outputText } = ts.transpileModule(
      readFileSync(new URL(path, import.meta.url), 'utf8'),
      {
        compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX }
      }
    )
    runInNewContext(outputText, {
      exports: out,
      document,
      require: (name) => {
        if (name === './lyric-renderer') rendererLoads++
        return name === '@/components/error-notice' ? errorNoticeModule : (modules[name] ?? {})
      }
    })
    return out
  }
  modules['./use-lyrics-playback'] = loadFile('../src/features/lyrics/use-lyrics-playback.ts')
  const exports = loadFile('../src/features/lyrics/lyrics-view.tsx')
  const render = () => {
    cursor = 0
    return exports.default({
      open,
      onQueue() {},
      onNotice() {},
      onExitComplete() {
        exits++
      }
    })
  }
  const initial = render()
  if (settle) initial.props.onAnimationComplete?.('open')
  let cleanups = effects.map((fn) => fn()).filter((fn) => typeof fn === 'function')
  await new Promise(setImmediate)
  return {
    initial,
    setGlobalOffset: (value) => {
      globalOffsetMs = value
    },
    setPresent: (value) => {
      present = value
    },
    parsed,
    pending,
    requests,
    savedOffsets,
    failOffsetSave: (cause) => {
      saveError = cause
    },
    rendererLoads: () => rendererLoads,
    events,
    render,
    exits: () => exits,
    keydown: (event) => document.dispatchEvent(event),
    invalidate: () => {
      cache.revision++
    },
    async transition(value) {
      cleanups.forEach((fn) => fn())
      effects.length = 0
      open = value
      const tree = render()
      cleanups = effects.map((fn) => fn()).filter((fn) => typeof fn === 'function')
      await new Promise(setImmediate)
      return tree
    },
    selectSource: (localSource) => {
      sources = { ...sources, localSource }
    },
    switchTo: (next) => {
      player = { ...player, queue: [next], revision: player.revision + 1 }
    },
    updateMetadata: (next) => {
      player = { ...player, queue: [next] }
    },
    setPanelHidden: (value) => {
      panelHidden = value
    }
  }
}

function menu(node) {
  if (!node || typeof node !== 'object') return
  if (node.type === 'NowPlayingMenu') return node.props
  for (const child of [node.props?.children].flat()) {
    const found = menu(child)
    if (found) return found
  }
}

function find(node, predicate) {
  if (!node || typeof node !== 'object') return
  if (predicate(node)) return node
  for (const child of [
    node.props?.children,
    ...(node.props?.pages ?? []).map((page) => page.content)
  ].flat()) {
    const found = find(child, predicate)
    if (found) return found
  }
}

test('Escape returns non-lyric panels to lyrics before allowing the player to close', async () => {
  const app = await harness(streamed)
  const panel = (tree) => find(tree, (node) => node.type === 'Panel').props
  const press = (key = 'Escape', prevented = false) => {
    const event = Object.assign(new Event('keydown', { cancelable: true }), { key })
    if (prevented) event.preventDefault()
    app.keydown(event)
    return event
  }
  for (const [type, action, page] of [
    ['NowPlayingTags', 'onInformation', 'information'],
    ['NowPlayingTags', 'onSource', 'source'],
    ['NowPlayingTags', 'onLyrics', 'lyric-source'],
    ['FullscreenPlaybackBar', 'onQueuePanel', 'queue'],
    ['button', 'onClick', 'mv']
  ]) {
    const control = find(
      app.render(),
      (node) =>
        node.type === type && (type !== 'button' || node.props['aria-label'] === '打开本地 MV')
    )
    assert.ok(control, `missing control for ${page}`)
    await control.props[action]()
    await new Promise(setImmediate)
    const opened = await app.transition(true)
    assert.equal(panel(opened).value, page)
    press('Enter')
    press('Escape', true)
    assert.equal(panel(app.render()).value, page, 'other controls retain ownership of their keys')
    assert.equal(press().defaultPrevented, true)
    assert.equal(panel(app.render()).value, 'lyrics')
    await app.transition(true)
  }
  assert.equal(
    press().defaultPrevented,
    false,
    'the lyrics page lets the workspace close the player'
  )
  await app.transition(false)
  assert.equal(press().defaultPrevented, false, 'a closed player must not handle Escape')
})

test('menu refresh bypasses lyric caches, preserves lyrics during loading and rejects late delivery after a switch', async () => {
  const app = await harness(streamed)
  app.pending[0](streamLyrics)
  await Promise.resolve()
  menu(app.render()).onRefresh()
  await new Promise(setImmediate)
  assert.deepEqual(app.requests, [
    { key: streamed.key, refresh: false },
    { key: streamed.key, refresh: true }
  ])
  assert.equal(menu(app.render()).loading, true)
  app.switchTo(local)
  app.pending[1]({ ...streamLyrics, source: 'qq' })
  await Promise.resolve()
  assert.deepEqual(app.parsed, [streamLyrics])
  assert.equal(menu(app.render()).track.key, local.key)
})

test('a stale menu refresh cannot start a request for the previous playback instance', async () => {
  const app = await harness(local)
  const oldMenu = menu(app.render())
  app.switchTo(streamed)
  oldMenu.onRefresh()
  assert.equal(app.requests.length, 1)
})

test('a stale menu cannot refresh the previous lyrics selection', async () => {
  const app = await harness(local)
  const oldMenu = menu(app.render())
  app.selectSource('online')
  oldMenu.onRefresh()
  assert.equal(app.requests.length, 1)
})

test('new refresh results win over an older request for the same song', async () => {
  const app = await harness(streamed)
  menu(app.render()).onRefresh()
  await new Promise(setImmediate)
  const refreshed = { ...streamLyrics, source: 'amll', format: 'ttml' }
  app.pending[1](refreshed)
  await Promise.resolve()
  app.pending[0](streamLyrics)
  await Promise.resolve()
  assert.deepEqual(app.parsed, [refreshed])
})

test('lyrics and renderer load during entry and ready lyrics render before animation completes', async () => {
  const app = await harness(streamed, false)
  assert.equal(app.rendererLoads(), 1, 'renderer module starts loading while lyrics are pending')
  assert.equal(app.requests.length, 1)
  app.pending[0](streamLyrics)
  await new Promise(setImmediate)
  const count = (tree) => {
    if (!tree || typeof tree !== 'object') return 0
    if (tree.type?.name === 'LyricRenderer') return 1
    return [tree.props?.children, ...(tree.props?.pages ?? []).map((page) => page.content)]
      .flat()
      .reduce((sum, child) => sum + count(child), 0)
  }
  assert.equal(count(app.render()), 1, 'ready lyrics render without waiting for entry animation')
  app.initial.props.onAnimationComplete('open')
  assert.equal(count(app.render()), 1)
  app.setPresent(false)
  assert.equal(count(app.render()), 1, 'retain the existing AMLL instance while closing')
  const renderer = (tree) => {
    if (!tree || typeof tree !== 'object') return
    if (tree.type?.name === 'LyricRenderer') return tree.props
    for (const child of [
      tree.props?.children,
      ...(tree.props?.pages ?? []).map((page) => page.content)
    ].flat()) {
      const found = renderer(child)
      if (found) return found
    }
  }
  assert.equal(renderer(app.render()).active, false, 'retained lyrics must stop their frame loop')
})

test('a local lyrics response cannot replace stream lyrics after playback switches, before React effects clean up', async () => {
  const app = await harness(local)
  app.switchTo(streamed)
  app.pending[0](localLyrics)
  await Promise.resolve()
  assert.equal(app.parsed.length, 0, 'late local lyrics were applied while the stream was active')
})

test('local songs online background updates are rejected immediately when playback switches to streaming', async () => {
  const app = await harness(local, true, 'online')
  const lyrics = { ...localLyrics, source: 'qq' }
  app.pending[0](lyrics)
  await Promise.resolve()
  assert.equal(app.parsed.length, 1)
  app.switchTo(streamed)
  app.events[0]({ payload: { key: local.key, lyrics } })
  assert.equal(
    app.parsed.length,
    1,
    'old local listener replaced the stream before its cleanup ran'
  )
})

test('source selection changes reject online background updates before effect cleanup', async () => {
  const app = await harness(local, true, 'online')
  app.pending[0](streamLyrics)
  await Promise.resolve()
  app.selectSource('local')
  app.events[0]({ payload: { key: local.key, lyrics: streamLyrics } })
  assert.deepEqual(app.parsed, [streamLyrics])
})

test('selection changes reject pending lyrics before effect cleanup', async () => {
  const app = await harness(local)
  app.selectSource('online')
  app.pending[0](localLyrics)
  await Promise.resolve()
  assert.equal(app.parsed.length, 0)
})

test('local selection rejects online background updates even with the same song key', async () => {
  const app = await harness(local)
  app.pending[0](localLyrics)
  await Promise.resolve()
  app.events[0]({ payload: { key: local.key, lyrics: { ...streamLyrics, source: 'local' } } })
  app.events[0]({ payload: { key: local.key, lyrics: streamLyrics } })
  assert.deepEqual(app.parsed, [localLyrics])
})

test('stream lyrics responses are likewise rejected after switching to a local source', async () => {
  const app = await harness(streamed)
  app.switchTo(local)
  app.pending[0](streamLyrics)
  await Promise.resolve()
  assert.equal(app.parsed.length, 0)
})

test('returning to the same song rejects responses from its previous playback instance', async () => {
  const app = await harness(streamed)
  app.switchTo(local)
  app.switchTo(streamed)
  app.pending[0](streamLyrics)
  await Promise.resolve()
  assert.equal(app.parsed.length, 0)
})

test('the first stream render hides local lyrics even before the new loading effect runs', async () => {
  const app = await harness(local)
  app.pending[0](localLyrics)
  await new Promise(setImmediate)
  const renderedLines = (tree) => {
    if (!tree || typeof tree !== 'object') return 0
    if (tree.type?.name === 'LyricRenderer') return tree.props.lines.length
    return [tree.props?.children, ...(tree.props?.pages ?? []).map((page) => page.content)]
      .flat()
      .reduce((count, child) => count + renderedLines(child), 0)
  }
  assert.equal(renderedLines(app.render()), 1)
  app.switchTo(streamed)
  assert.equal(renderedLines(app.render()), 0)
})

test('switching tracks keeps the lyric player mounted with no lines until the next lyrics arrive', async () => {
  const app = await harness(local)
  app.pending[0](localLyrics)
  await new Promise(setImmediate)
  const initial = lyricRenderer(app.render())
  assert.equal(initial.key, undefined)
  assert.equal(initial.lines.length, 1)
  assert.equal(initial.active, true)
  app.switchTo(streamed)
  const switching = lyricRenderer(app.render())
  assert.equal(switching.key, undefined)
  assert.equal(switching.lines.length, 0)
  assert.equal(switching.active, false)
  await app.transition(true)
  assert.equal(app.requests.length, 2)
  app.pending[1](streamLyrics)
  await new Promise(setImmediate)
  const next = lyricRenderer(app.render())
  assert.equal(next.key, undefined)
  assert.equal(next.lines.length, 1)
  assert.equal(next.active, true)
})

test('active stream lyrics and translations still apply normally', async () => {
  const app = await harness(streamed)
  app.pending[0](streamLyrics)
  await Promise.resolve()
  assert.deepEqual(app.parsed, [streamLyrics])
})

test('same-song metadata changes reject pending responses before effect cleanup', async () => {
  const app = await harness(streamed)
  app.updateMetadata({ ...streamed, title: 'Corrected title' })
  app.pending[0](streamLyrics)
  await Promise.resolve()
  assert.equal(app.parsed.length, 0)
})

test('reopening reuses current lyrics without requesting or parsing them again', async () => {
  const app = await harness(streamed)
  app.pending[0](streamLyrics)
  await new Promise(setImmediate)
  const closing = await app.transition(false)
  assert.equal(closing.props.inert, true)
  closing.props.onAnimationComplete('closed')
  assert.equal(app.exits(), 1)
  assert.equal(app.render().props.style.visibility, 'hidden')
  await app.transition(true)
  closing.props.onAnimationComplete('closed')
  assert.equal(app.exits(), 1, 'an old exit completion cannot hide a reopened player')
  assert.equal(app.render().props.style.visibility, undefined)
  assert.equal(app.requests.length, 1)
  assert.deepEqual(app.parsed, [streamLyrics])
})

test('cache invalidation while closed forces revalidation and preserves existing lyrics while waiting', async () => {
  const app = await harness(streamed)
  app.pending[0](streamLyrics)
  await Promise.resolve()
  await app.transition(false)
  app.invalidate()
  await app.transition(true)
  assert.equal(app.requests.length, 2)
  assert.equal(menu(app.render()).loading, true)
})

test('closing rejects pending lyrics and switching tracks while closed waits until reopening to query', async () => {
  const app = await harness(streamed)
  await app.transition(false)
  app.pending[0](streamLyrics)
  await Promise.resolve()
  assert.equal(app.parsed.length, 0)
  app.switchTo(local)
  await app.transition(false)
  assert.equal(app.requests.length, 1)
  await app.transition(true)
  assert.equal(app.requests.length, 2)
  assert.equal(app.requests[1].key, local.key)
})

test('local lyrics are reread on reopening instead of using the retained online fast path', async () => {
  const app = await harness(local)
  app.pending[0](localLyrics)
  await Promise.resolve()
  await app.transition(false)
  await app.transition(true)
  assert.equal(app.requests.length, 2)
})

test('background refresh metadata must match the current song even with the same key', async () => {
  const app = await harness(streamed)
  app.pending[0](streamLyrics)
  await Promise.resolve()
  app.events[0]({
    payload: {
      key: streamed.key,
      track: { ...streamed, title: 'Previous title' },
      lyrics: streamLyrics
    }
  })
  assert.deepEqual(app.parsed, [streamLyrics])
})

function lyricRenderer(tree) {
  return find(tree, (node) => node.type?.name === 'LyricRenderer').props
}

test('global offsets update the lyric clock without requesting or replacing lyrics', async () => {
  const app = await harness(streamed)
  app.pending[0](streamLyrics)
  await new Promise(setImmediate)
  const initial = lyricRenderer(app.render())
  assert.equal(initial.offsetMs, -200)
  app.setGlobalOffset(-150)
  await app.transition(true)
  assert.equal(app.requests.length, 1)
  const updated = lyricRenderer(app.render())
  assert.equal(updated.offsetMs, -150)
  assert.equal(updated.lines, initial.lines)
  assert.equal(app.parsed.length, 1)
})

test('saved single-song offsets, including zero, add to the global offset', async () => {
  for (const offset of [0, 500, -300]) {
    const app = await harness(streamed, true, 'online', offset)
    app.pending[0](streamLyrics)
    await new Promise(setImmediate)
    assert.equal(lyricRenderer(app.render()).offsetMs, -200 + offset)
  }
})

test('offset events update the clock while retaining existing lyric lines', async () => {
  const app = await harness(streamed)
  app.pending[0](streamLyrics)
  await new Promise(setImmediate)
  const original = lyricRenderer(app.render()).lines
  app.events[2]({ payload: { key: streamed.key, offsetMs: 100 } })
  const updated = lyricRenderer(app.render())
  assert.equal(updated.offsetMs, -100)
  assert.equal(updated.lines, original)
  assert.equal(app.requests.length, 1)
  assert.equal(app.parsed.length, 1)
  app.switchTo(local)
  app.events[2]({ payload: { key: streamed.key, offsetMs: 500 } })
  assert.equal(app.requests.length, 1)
})

test('the quick control saves only the song adjustment and rejects stale track callbacks', async () => {
  const app = await harness(streamed)
  app.pending[0](streamLyrics)
  await new Promise(setImmediate)
  const control = (tree) => find(tree, (node) => node.type === 'LyricOffsetControl').props
  const firstControl = control(app.render())
  assert.equal(firstControl.offsetMs, 0)
  firstControl.onChange(100)
  await new Promise(setImmediate)
  assert.deepEqual(JSON.parse(JSON.stringify(app.savedOffsets)), [
    { key: streamed.key, offsetMs: 100 }
  ])
  assert.equal(control(app.render()).offsetMs, 100)
  assert.equal(lyricRenderer(app.render()).offsetMs, -100)
  assert.equal(app.requests.length, 1)
  assert.equal(app.parsed.length, 1)
  app.failOffsetSave(new Error('offset persistence failed'))
  control(app.render()).onChange(200)
  await new Promise(setImmediate)
  assert.equal(control(app.render()).offsetMs, 100)
  app.switchTo(local)
  firstControl.onChange(300)
  await new Promise(setImmediate)
  assert.equal(app.savedOffsets.length, 1)
})
