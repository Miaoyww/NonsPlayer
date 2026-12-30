import { createRuntimeCache } from './helpers/runtime-cache.mjs'
import { errorNoticeModule } from './helpers/error-notice.mjs'
import { batchModule } from './helpers/track-batch.mjs'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import { test } from 'node:test'
import React, { act } from 'react'
import * as jsx from 'react/jsx-runtime'
import { createRoot } from 'react-dom/client'
import { JSDOM } from 'jsdom'
import ts from 'typescript'

function seedLibraryImports(modules, placeholder) {
  for (const file of [
    '../src/features/library/music-library/music-library.tsx',
    '../src/features/library/music-library/use-music-library-controller.ts',
    '../src/features/library/music-library/music-library-parts.tsx'
  ]) {
    const text = readFileSync(new URL(file, import.meta.url), 'utf8')
    const parsed = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX)
    for (const statement of parsed.statements) {
      if (!ts.isImportDeclaration(statement)) continue
      const bindings = statement.importClause?.namedBindings
      if (bindings && ts.isNamedImports(bindings))
        modules[statement.moduleSpecifier.text] = {
          ...modules[statement.moduleSpecifier.text],
          ...Object.fromEntries(bindings.elements.map((item) => [item.name.text, placeholder]))
        }
    }
  }
}

test('favorite changes update one loaded playlist row without refetching or unmounting the list', async () => {
  const source = readFileSync(
    new URL('../src/features/library/music-library/music-library.tsx', import.meta.url),
    'utf8'
  )
  const modules = {
    '@/lib/runtime-cache': createRuntimeCache(),
    '@/components/music/batch-toolbar': batchModule()
  }
  const placeholder = ({ children }) => React.createElement('div', {}, children)
  seedLibraryImports(modules, placeholder)
  modules['@/lib/runtime-cache'] = createRuntimeCache()
  modules['@/components/music/batch-toolbar'] = batchModule()
  const profile = { userId: '1', reference: { source: 'netease', id: '1' } }
  const collection = {
    kind: 'playlist',
    id: 1,
    name: '我喜欢的音乐',
    liked: true,
    creatorId: '1',
    reference: { source: 'netease', kind: 'playlist', id: '1' }
  }
  const summary = { profile, likedPlaylist: { ...collection, trackCount: 3 }, likedTracks: [] }
  const confirmed = []
  const account = {
    profile,
    confirmLikedTracks: (tracks) => confirmed.push(tracks.map((track) => track.key))
  }
  const requests = []
  let mounts = 0
  let favoriteListener
  Object.assign(modules, {
    '@/features/aggregate/aggregate-library': {
      useAggregateLibrary: () => ({ playlists: [] }),
      useAggregateReplacement: () => () => undefined,
      aggregateCollection: (p) => p
    },
    '@/features/aggregate/playlist-targets': {
      mergeLibraryPlaylists: (remote, local) => [...remote, ...local]
    },
    react: React,
    'react/jsx-runtime': jsx,
    '@tauri-apps/api/core': { isTauri: () => true },
    '@/lib/player': { usePlayer: () => ({ index: null, queue: [] }), errorText: String },
    '@/features/account/account': { useAccount: () => account },
    '@/features/library/collection/collection-actions': {
      useCollectionActions: () => ({ revision: 0 })
    },
    '@/features/workspace/music-navigation': {
      useMusicNavigation: () => ({ page: { view: 'collection', collection } })
    },
    '@/lib/utils': { cn: (...values) => values.filter(Boolean).join(' ') },
    './library-view-state': {
      useLibraryViewState: () => ({
        tab: 'playlist',
        setTab() {},
        viewMode: 'grid',
        setViewMode() {},
        toggleViewMode() {}
      })
    },
    '@/motion': {
      useMotionPolicy: () => ({ mode: 'off' }),
      pageSlideMotionProps: () => ({})
    },
    '@/features/library/shared/library-api': {
      peekMusicLibrary: () => summary,
      peekLibraryCollections: () => undefined,
      getMusicLibrary: async () => summary,
      getLibraryTracks: (_collection, offset) =>
        new Promise((resolve, reject) => requests.push({ offset, resolve, reject }))
    },
    '@/components/music/track-list': {
      TrackList: ({ tracks }) => {
        const [value, setValue] = React.useState('')
        React.useEffect(() => {
          mounts++
        }, [])
        return React.createElement(
          'div',
          { id: 'songs' },
          React.createElement('input', {
            value,
            onChange: (event) => setValue(event.target.value)
          }),
          tracks.map((track) =>
            React.createElement('span', { key: track.key, 'data-key': track.key }, track.title)
          )
        )
      }
    },
    '@/components/music/infinite-load': {
      InfiniteLoad: ({ onLoad, error }) =>
        React.createElement('button', { id: 'more', onClick: onLoad }, error ?? 'More')
    }
  })
  function load(path, text) {
    const exports = {}
    runInNewContext(
      ts.transpileModule(text ?? readFileSync(new URL(path, import.meta.url), 'utf8'), {
        compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX }
      }).outputText,
      {
        exports,
        require: (name) =>
          name === '@/components/error-notice'
            ? errorNoticeModule
            : name === './player'
              ? modules['@/lib/player']
              : modules[name]
      }
    )
    return exports
  }
  modules['@/lib/use-paged-list'] = load('../src/lib/use-paged-list.ts')
  modules['@/features/library/music-library/reconcile-tracks'] = load(
    '../src/features/library/music-library/reconcile-tracks.ts'
  )
  modules['@/features/library/shared/library-favorite'] = {
    applyFavoriteToSummary: (value, change) => ({
      ...value,
      likedPlaylist: {
        ...value.likedPlaylist,
        trackCount: Math.max(0, value.likedPlaylist.trackCount + (change.liked ? 1 : -1))
      }
    }),
    isFavoriteTrack: (track, reference) => track.key === reference.id
  }
  modules['@/features/music/change-events'] = {
    subscribeFavoriteChanges: (listener) => {
      favoriteListener = listener
      return () => {
        favoriteListener = undefined
      }
    }
  }
  modules['./use-music-library-controller'] = load(
    '../src/features/library/music-library/use-music-library-controller.ts'
  )
  modules['./music-library-parts'] = load(
    '../src/features/library/music-library/music-library-parts.tsx'
  )
  const library = load(null, source)
  const dom = new JSDOM('<div id="root"></div>')
  const previous = {
    window: globalThis.window,
    document: globalThis.document,
    act: globalThis.IS_REACT_ACT_ENVIRONMENT
  }
  Object.assign(globalThis, {
    window: dom.window,
    document: dom.window.document,
    IS_REACT_ACT_ENVIRONMENT: true
  })
  const root = createRoot(document.getElementById('root'))
  const render = () =>
    act(async () =>
      root.render(React.createElement(library.default, { onError() {}, onNotice() {} }))
    )
  const a = { key: 'a', title: 'A' },
    b = { key: 'b', title: 'B' },
    c = { key: 'c', title: 'C' }
  const page = (tracks, more = true) => ({ tracks, more, total: 300 })
  try {
    await render()
    await act(async () => requests[0].resolve(page([a, b])))
    await act(async () => document.getElementById('more').click())
    await act(async () => requests[1].resolve(page([c])))
    assert.ok(
      confirmed.some((keys) => keys.join(',') === 'a,b,c'),
      'own liked-playlist pages publish positive evidence'
    )
    const list = document.getElementById('songs')
    const rowC = document.querySelector('[data-key="c"]')
    const input = document.querySelector('input')
    const propsKey = Object.keys(input).find((key) => key.startsWith('__reactProps'))
    await act(async () => input[propsKey].onChange({ target: { value: 'saved query' } }))
    await act(async () =>
      favoriteListener({
        source: 'netease',
        track: { source: 'netease', kind: 'track', id: 'a' },
        liked: false
      })
    )
    assert.equal(document.getElementById('songs'), list)
    assert.deepEqual(
      [...document.querySelectorAll('[data-key]')].map((element) => element.dataset.key),
      ['b', 'c']
    )
    assert.equal(document.querySelector('[data-key="a"]'), null)
    assert.equal(document.querySelector('[data-key="c"]'), rowC)
    assert.equal(document.querySelector('input').value, 'saved query')
    assert.equal(mounts, 1)
    assert.equal(requests.length, 2)
    await act(async () =>
      favoriteListener({
        source: 'netease',
        track: { source: 'netease', kind: 'track', id: 'outside' },
        liked: true
      })
    )
    assert.equal(document.getElementById('songs'), list)
    assert.equal(requests.length, 2)
  } finally {
    await act(async () => root.unmount())
    dom.window.close()
    Object.assign(globalThis, {
      window: previous.window,
      document: previous.document,
      IS_REACT_ACT_ENVIRONMENT: previous.act
    })
  }
})

test('playlist detail siblings have distinct keys and search state resets when switching playlists', async () => {
  const source = readFileSync(
    new URL('../src/features/library/music-library/music-library.tsx', import.meta.url),
    'utf8'
  )
  const modules = {
    '@/lib/runtime-cache': createRuntimeCache(),
    '@/components/music/batch-toolbar': batchModule()
  }
  const placeholder = ({ children }) => React.createElement('div', {}, children)
  seedLibraryImports(modules, placeholder)
  modules['@/lib/runtime-cache'] = createRuntimeCache()
  modules['@/components/music/batch-toolbar'] = batchModule()
  let collection = { kind: 'playlist', id: 18282029444, name: 'First' }
  Object.assign(modules, {
    '@/features/aggregate/aggregate-library': {
      useAggregateLibrary: () => ({ playlists: [] }),
      useAggregateReplacement: () => () => undefined,
      aggregateCollection: (p) => p
    },
    '@/features/aggregate/playlist-targets': {
      mergeLibraryPlaylists: (remote, local) => [...remote, ...local]
    },
    react: React,
    'react/jsx-runtime': jsx,
    '@tauri-apps/api/core': { isTauri: () => false },
    '@/lib/player': { usePlayer: () => ({ index: null, queue: [] }) },
    '@/features/account/account': { useAccount: () => ({ profile: null }) },
    '@/features/music/change-events': { subscribeFavoriteChanges: () => () => {} },
    '@/features/library/shared/library-favorite': {
      applyFavoriteToSummary: (value) => value,
      isFavoriteTrack: () => false
    },
    '@/features/library/collection/collection-actions': {
      useCollectionActions: () => ({ revision: 0 })
    },
    '@/features/workspace/music-navigation': {
      useMusicNavigation: () => ({ page: { view: 'collection', collection } })
    },
    '@/lib/utils': { cn: (...values) => values.filter(Boolean).join(' ') },
    './library-view-state': {
      useLibraryViewState: () => ({
        tab: 'playlist',
        setTab() {},
        viewMode: 'grid',
        setViewMode() {},
        toggleViewMode() {}
      })
    },
    '@/motion': {
      useMotionPolicy: () => ({ mode: 'off' }),
      pageSlideMotionProps: () => ({})
    },
    '@/lib/use-paged-list': { usePagedList: () => ({ items: [], more: false, busy: false }) },
    '@/features/library/collection/collection-header': {
      CollectionHeader: ({ collection }) => React.createElement('h1', {}, collection.name)
    },
    '@/features/library/collection/collection-content': {
      CollectionContent: ({ children }) => {
        const [value, setValue] = React.useState(0)
        return React.createElement(
          'section',
          {},
          React.createElement('button', { onClick: () => setValue(value + 1) }, String(value)),
          children
        )
      }
    }
  })
  const loadFile = (path) => {
    const out = {}
    runInNewContext(
      ts.transpileModule(readFileSync(new URL(path, import.meta.url), 'utf8'), {
        compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX }
      }).outputText,
      {
        exports: out,
        require: (name) =>
          name === '@/components/error-notice' ? errorNoticeModule : modules[name]
      }
    )
    return out
  }
  modules['./use-music-library-controller'] = loadFile(
    '../src/features/library/music-library/use-music-library-controller.ts'
  )
  modules['./music-library-parts'] = loadFile(
    '../src/features/library/music-library/music-library-parts.tsx'
  )
  const exports = loadFile('../src/features/library/music-library/music-library.tsx')
  const dom = new JSDOM('<div id="root"></div>')
  const previous = {
    window: globalThis.window,
    document: globalThis.document,
    act: globalThis.IS_REACT_ACT_ENVIRONMENT
  }
  Object.assign(globalThis, {
    window: dom.window,
    document: dom.window.document,
    IS_REACT_ACT_ENVIRONMENT: true
  })
  const errors = [],
    originalError = console.error
  console.error = (...args) => errors.push(args.map(String).join(' '))
  const root = createRoot(document.getElementById('root'))
  const render = () =>
    act(async () =>
      root.render(React.createElement(exports.default, { onError() {}, onNotice() {} }))
    )
  try {
    await render()
    assert.deepEqual(
      errors.filter((error) => error.includes('same key')),
      []
    )
    await act(async () => document.querySelector('section button').click())
    assert.equal(document.querySelector('section button').textContent, '1')
    collection = { ...collection, id: 42, name: 'Second' }
    await render()
    assert.equal(document.querySelectorAll('h1').length, 1)
    assert.equal(document.querySelector('h1').textContent, 'Second')
    assert.equal(document.querySelector('section button').textContent, '0')
    assert.deepEqual(
      errors.filter((error) => error.includes('same key')),
      []
    )
  } finally {
    await act(async () => root.unmount())
    console.error = originalError
    dom.window.close()
    Object.assign(globalThis, {
      window: previous.window,
      document: previous.document,
      IS_REACT_ACT_ENVIRONMENT: previous.act
    })
  }
})

test('library home limits the featured preview to twelve without changing the favorites total', async () => {
  const source = readFileSync(
    new URL('../src/features/library/music-library/music-library.tsx', import.meta.url),
    'utf8'
  )
  const modules = {
    '@/lib/runtime-cache': createRuntimeCache(),
    '@/components/music/batch-toolbar': batchModule()
  }
  const placeholder = ({ children }) => React.createElement('div', {}, children)
  seedLibraryImports(modules, placeholder)
  modules['@/lib/runtime-cache'] = createRuntimeCache()
  modules['@/components/music/batch-toolbar'] = batchModule()
  const profile = { userId: 'qq-user', nickname: 'QQ', reference: { source: 'qqmusic' } }
  const summary = {
    profile,
    likedPlaylist: { kind: 'playlist', id: 'liked', trackCount: 456 },
    likedTracks: Array.from({ length: 25 }, (_, i) => ({ key: String(i), title: `Song ${i}` }))
  }
  Object.assign(modules, {
    '@/features/aggregate/aggregate-library': {
      useAggregateLibrary: () => ({ playlists: [] }),
      useAggregateReplacement: () => () => undefined,
      aggregateCollection: (p) => p
    },
    '@/features/aggregate/playlist-targets': {
      mergeLibraryPlaylists: (remote, local) => [...remote, ...local]
    },
    react: React,
    'react/jsx-runtime': jsx,
    '@tauri-apps/api/core': { isTauri: () => true },
    '@/lib/player': { usePlayer: () => ({ index: null, queue: [] }) },
    '@/features/account/account': { useAccount: () => ({ profile, confirmLikedTracks() {} }) },
    '@/features/music/change-events': { subscribeFavoriteChanges: () => () => {} },
    '@/features/library/shared/library-favorite': {
      applyFavoriteToSummary: (value) => value,
      isFavoriteTrack: () => false
    },
    '@/features/library/collection/collection-actions': {
      useCollectionActions: () => ({ revision: 0 }),
      CollectionContextMenu: placeholder
    },
    '@/features/workspace/music-navigation': {
      useMusicNavigation: () => ({ page: { view: 'library' } })
    },
    './library-view-state': {
      useLibraryViewState: () => ({
        tab: 'playlist',
        setTab() {},
        viewMode: 'grid',
        setViewMode() {},
        toggleViewMode() {}
      })
    },
    '@/motion': {
      useMotionPolicy: () => ({ mode: 'off' }),
      pageSlideMotionProps: () => ({})
    },
    '@/lib/use-paged-list': { usePagedList: () => ({ items: [], more: false, busy: false }) },
    '@/features/library/shared/library-api': {
      peekMusicLibrary: () => summary,
      getMusicLibrary: async () => summary
    },
    '@/features/library/music-library/reconcile-tracks': {
      reconcileTracks: (_previous, next) => next
    },
    '@/components/music/music-links': { TrackArtists: () => React.createElement('span') },
    '@/components/music/list-find': {
      FindSongGrid: ({ tracks, children }) =>
        React.createElement('div', { id: 'featured', 'data-count': tracks.length }, children)
    },
    './liked-music-card': {
      LikedMusicCard: ({ liked, signedIn, summary, onOpen, onPlay }) =>
        React.createElement(
          'div',
          { className: 'library-liked-card' },
          React.createElement('button', {
            'aria-label': '打开我喜欢的音乐',
            disabled: !liked,
            onClick: () => liked && onOpen(liked)
          }),
          React.createElement(
            'div',
            { className: 'library-liked-count' },
            liked
              ? `${liked.trackCount} 首歌`
              : signedIn
                ? '还没有喜欢的音乐'
                : '登录后收藏你的音乐'
          ),
          React.createElement('button', {
            'aria-label': '播放我喜欢的音乐',
            disabled: !liked || !summary?.likedTracks?.length,
            onClick: () => liked && onPlay(liked, summary?.likedTracks?.[0]?.key)
          })
        )
    }
  })
  const loadFile = (path) => {
    const out = {}
    runInNewContext(
      ts.transpileModule(readFileSync(new URL(path, import.meta.url), 'utf8'), {
        compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX }
      }).outputText,
      {
        exports: out,
        require: (name) =>
          name === '@/components/error-notice' ? errorNoticeModule : modules[name]
      }
    )
    return out
  }
  modules['./use-music-library-controller'] = loadFile(
    '../src/features/library/music-library/use-music-library-controller.ts'
  )
  modules['./music-library-parts'] = loadFile(
    '../src/features/library/music-library/music-library-parts.tsx'
  )
  const exports = loadFile('../src/features/library/music-library/music-library.tsx')
  const dom = new JSDOM('<div id="root"></div>')
  const previous = {
    window: globalThis.window,
    document: globalThis.document,
    IS_REACT_ACT_ENVIRONMENT: globalThis.IS_REACT_ACT_ENVIRONMENT
  }
  Object.assign(globalThis, {
    window: dom.window,
    document: dom.window.document,
    IS_REACT_ACT_ENVIRONMENT: true
  })
  const root = createRoot(document.getElementById('root'))
  try {
    await act(async () =>
      root.render(
        React.createElement(exports.default, { onError() {}, onNotice() {}, readOnly: true })
      )
    )
    assert.equal(document.getElementById('featured').dataset.count, '12')
    assert.equal(document.getElementById('featured').children.length, 12)
    assert.match(document.querySelector('.library-liked-count').textContent, /456 首歌/)
    assert.equal(summary.likedTracks.length, 25)
  } finally {
    await act(async () => root.unmount())
    dom.window.close()
    Object.assign(globalThis, previous)
  }
})
