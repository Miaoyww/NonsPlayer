import { musicReference } from './helpers/music-reference.mjs'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import ts from 'typescript'

function harness({
  source = { kind: 'online', track: { reference: { source: 'netease', kind: 'track', id: '7' } } },
  desktop = true,
  loggedIn = true,
  ready = true,
  liked = false,
  pending = false,
  failure,
  bar = 'collapsible'
} = {}) {
  const calls = [],
    errors = []
  const jsx = (type, props) => ({ type, props })
  const account = {
    profile: loggedIn ? { userId: '1', reference: { source: 'netease', id: '1' } } : null,
    likedIds: new Set(liked ? ['7'] : []),
    likesReady: ready,
    favoriteStatus: (id) =>
      !account.likesReady ? 'unknown' : account.likedIds.has(id) ? 'liked' : 'unliked',
    pendingLikes: new Set(pending ? ['7'] : []),
    toggleLike: async (id) => {
      calls.push(id)
      if (failure) throw failure
    }
  }
  const modules = {
    '@/features/music/use-music-sources': {
      useMusicSources: () => ({
        statuses: [
          {
            enabled: true,
            descriptor: { source: 'netease', capabilities: ['playlistWrite', 'favorites'] }
          }
        ]
      })
    },
    'react/jsx-runtime': { jsx, jsxs: jsx },
    react: { useState: (value) => [value, () => {}] },
    '@tauri-apps/api/core': { isTauri: () => desktop },
    '@/lib/platform': { isAndroid: () => false },
    '@/lib/player': {
      adjacentIndex: () => null,
      usePlayer: () => ({
        queue: [{ key: 'track', title: 'Song', source }],
        index: 0,
        status: 'playing',
        repeatMode: 'off'
      }),
      statusLabels: {}
    },
    '@/features/account/account': { useAccount: () => account },
    '@/components/music/track-title': { trackDisplayTitle: (track) => track.title }
  }
  function load(file) {
    const exports = {}
    const paths = {
      'current-track-like': '../src/features/playback/now-playing/current-track-like.tsx',
      'persistent-playback-bar': '../src/features/playback/bar/persistent-playback-bar.tsx',
      'playback-bar': '../src/features/playback/bar/playback-bar.tsx'
    }
    const { outputText } = ts.transpileModule(
      readFileSync(new URL(paths[file], import.meta.url), 'utf8'),
      { compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX } }
    )
    runInNewContext(outputText, {
      exports,
      require: (name) =>
        name === '@/features/music/references' ? musicReference : (modules[name] ?? {})
    })
    return exports
  }
  const like = load('current-track-like')
  modules['@/features/playback/now-playing/current-track-like'] = like
  modules['@/features/playback/now-playing/current-track-collect'] = {
    CurrentTrackCollect: 'current-track-collect'
  }
  modules['@/features/playback/now-playing/current-track-more'] = {
    CurrentTrackMore: 'current-track-more'
  }
  modules['@/features/playback/now-playing/music-options'] = { QualitySelect: 'quality' }
  const exports = load(bar === 'persistent' ? 'persistent-playback-bar' : 'playback-bar')
  function find(node) {
    if (!node || typeof node !== 'object') return
    if (typeof node.type === 'function') return find(node.type(node.props))
    if (node.props?.className === 'playback-like') return node
    for (const child of [node.props?.children].flat()) {
      const match = find(child)
      if (match) return match
    }
  }
  const render = () =>
    find(
      (exports.PlaybackBar ?? exports.PersistentPlaybackBar)({
        onError: (cause) => errors.push(cause),
        onLyrics() {},
        onQueue() {}
      })
    )
  const renderBar = () =>
    (exports.PlaybackBar ?? exports.PersistentPlaybackBar)({
      onError: (cause) => errors.push(cause),
      onLyrics() {},
      onQueue() {}
    })
  return { render, calls, errors, account, renderBar, like: like.CurrentTrackLike }
}

test('playback heart toggles the currently playing song and reflects shared account likes', async () => {
  const app = harness()
  assert.equal(app.render().props['aria-pressed'], false)
  assert.equal(app.render().props.disabled, false)
  app.render().props.onClick()
  await Promise.resolve()
  assert.deepEqual(app.calls, ['7'])
  app.account.likedIds.add('7')
  assert.equal(app.render().props['aria-pressed'], true)
  assert.equal(app.render().props['aria-label'], '取消收藏当前歌曲')
})

test('playback heart is disabled for unavailable likes and local songs', () => {
  for (const options of [
    { desktop: false },
    { loggedIn: false },
    { ready: false },
    { pending: true },
    { source: { kind: 'local', neteaseId: null } }
  ]) {
    assert.equal(harness(options).render().props.disabled, true)
  }
  assert.equal(harness({ pending: true }).render().props['aria-busy'], true)
})

test('failed playback like reaches the visible error handler and keeps the liked state', async () => {
  const failure = new Error('network unavailable')
  const app = harness({ failure, liked: true })
  app.render().props.onClick()
  await Promise.resolve()
  await Promise.resolve()
  assert.deepEqual(app.errors, [failure])
  assert.equal(app.render().props['aria-pressed'], true)
})

test('unknown favorites are not announced as unliked and failed refresh retains the known heart', () => {
  const unknown = harness({ ready: false })
  assert.equal(unknown.render().props['aria-pressed'], undefined)
  assert.equal(unknown.render().props['aria-label'], '收藏状态待确认')
  assert.equal(unknown.render().props.disabled, true)
  unknown.account.likesRefreshing = true
  unknown.account.likesStale = true
  assert.equal(unknown.render().props.title, '正在读取收藏状态')
  unknown.account.likesRefreshing = false
  unknown.account.likesError = 'offline'
  assert.match(unknown.render().props.title, /待确认.*读取失败.*重新读取/)
  assert.doesNotMatch(unknown.render().props.title, /过期/)
  const known = harness({ liked: true })
  known.account.likesRefreshing = true
  assert.equal(known.render().props['aria-pressed'], true)
  assert.equal(known.render().props['aria-busy'], true)
  known.account.likesRefreshing = false
  known.account.likesStale = true
  known.account.likesError = 'network unavailable'
  assert.equal(known.render().props['aria-pressed'], true)
  assert.match(known.render().props.title, /读取失败.*重新读取/)
})

test('persistent player puts favorite inside track card and keeps more and collect in options', async () => {
  const app = harness({ bar: 'persistent' })
  const blocks = app
    .renderBar()
    .props.children.find((child) => child.props?.className === 'persistent-playback-blocks')
  const trackCard = blocks.props.children.find((child) =>
    child.props?.className?.includes('persistent-track')
  )
  const options = blocks.props.children.find((child) =>
    child.props?.className?.includes('persistent-options')
  )
  const trackChildren = trackCard.props.children.filter(Boolean)
  assert.equal(trackChildren[trackChildren.length - 1].type, app.like)
  const controls = options.props.children.filter((child) => !child.props?.['aria-hidden'])
  assert.equal(controls[0].type, 'current-track-more')
  assert.equal(controls[1].type, 'current-track-collect')
  assert.equal(
    controls.some((child) => child.type === app.like),
    false
  )
  app.render().props.onClick()
  await Promise.resolve()
  assert.deepEqual(app.calls, ['7'])
  app.account.likedIds.add('7')
  assert.equal(app.render().props['aria-pressed'], true)
  assert.equal(harness({ bar: 'persistent', loggedIn: false }).render().props.disabled, true)
  assert.equal(
    harness({ bar: 'persistent', source: { kind: 'local' } }).render().props.disabled,
    true
  )
})
