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

test('homepage allows a newer song selection while the previous collection is preparing', async () => {
  const libraryFiles = [
    '../src/features/library/music-library/music-library.tsx',
    '../src/features/library/music-library/use-music-library-controller.ts',
    '../src/features/library/music-library/music-library-parts.tsx'
  ]
  const source = readFileSync(new URL(libraryFiles[0], import.meta.url), 'utf8')
  const placeholder = ({ children }) => React.createElement('div', {}, children)
  const modules = {}
  for (const file of libraryFiles) {
    const text = readFileSync(new URL(file, import.meta.url), 'utf8')
    for (const statement of ts.createSourceFile(
      file,
      text,
      ts.ScriptTarget.Latest,
      true,
      ts.ScriptKind.TSX
    ).statements) {
      if (!ts.isImportDeclaration(statement)) continue
      const bindings = statement.importClause?.namedBindings
      if (bindings && ts.isNamedImports(bindings))
        modules[statement.moduleSpecifier.text] = {
          ...modules[statement.moduleSpecifier.text],
          ...Object.fromEntries(bindings.elements.map((item) => [item.name.text, placeholder]))
        }
    }
  }
  const collection = { kind: 'playlist', id: 1, name: 'Liked' }
  const summary = {
    profile: { userId: '1', reference: { source: 'netease', id: '1' } },
    likedPlaylist: collection,
    likedTracks: [
      { key: 'A', title: 'A' },
      { key: 'B', title: 'B' }
    ]
  }
  const requests = [],
    errors = [],
    notices = []
  Object.assign(modules, {
    '@/components/music/batch-toolbar': batchModule(),
    '@/features/aggregate/aggregate-page': {
      CreateAggregatePlaylist: () => React.createElement('button', {}, '创建聚合歌单')
    },
    '@/features/library/playlist/create-playlist': {
      CreatePlaylist: () => React.createElement('button', {}, '新建歌单')
    },
    '@/features/library/playlist/playlist-card': {
      PlaylistCard: ({ item }) => React.createElement('article', {}, item.name)
    },
    '@/features/aggregate/aggregate-library': {
      useAggregateLibrary: () => ({
        playlists: [{ id: 'local', localId: 'local', kind: 'playlist', name: 'Local mix' }]
      }),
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
    '@/features/account/account': {
      useAccount: () => ({ profile: summary.profile, confirmLikedTracks() {} })
    },
    '@/features/library/collection/collection-actions': {
      useCollectionActions: () => ({ revision: 0 }),
      CollectionContextMenu: placeholder
    },
    '@/features/workspace/music-navigation': {
      useMusicNavigation: () => ({ page: { view: 'library' }, navigate() {} })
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
    '@/features/music/change-events': { subscribeFavoriteChanges: () => () => {} },
    '@/features/library/shared/library-favorite': {
      applyFavoriteToSummary: (value) => value,
      isFavoriteTrack: () => false
    },
    '@/features/library/shared/library-api': {
      peekMusicLibrary: () => summary,
      peekLibraryCollections: () => undefined,
      getMusicLibrary: async () => summary,
      playLibraryCollection: (_collection, key) =>
        new Promise((resolve, reject) => requests.push({ key, resolve, reject }))
    },
    '@/components/music/song-actions': {
      SongContextMenu: ({ render, children }) => React.cloneElement(render, {}, children)
    },
    '@/components/music/track-title': { TrackTitle: ({ track }) => track.title },
    '@/components/music/music-links': { TrackArtists: () => null },
    '@/components/music/cover': { Cover: () => null },
    '@/components/music/action-button': {
      ActionButton: ({ children, variant, size, ...props }) =>
        React.createElement('button', props, children)
    },
    '@/features/library/music-library/reconcile-tracks': {
      reconcileTracks: (_previous, next) => next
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
  const loadModule = (path) => {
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
  modules['./use-music-library-controller'] = loadModule(
    '../src/features/library/music-library/use-music-library-controller.ts'
  )
  modules['./music-library-parts'] = loadModule(
    '../src/features/library/music-library/music-library-parts.tsx'
  )
  const exports = loadModule('../src/features/library/music-library/music-library.tsx')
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
  try {
    await act(async () =>
      root.render(
        React.createElement(exports.default, {
          onError: (error) => errors.push(error),
          onNotice: (notice) => notices.push(notice)
        })
      )
    )
    assert.equal(
      document.querySelector('.library-tabs-row > .flex')?.textContent,
      '创建聚合歌单新建歌单'
    )
    assert.match(document.querySelector('.discover-playlist-grid')?.textContent ?? '', /Local mix/)
    assert.equal(document.body.textContent.includes('派生为聚合歌单'), false)
    await act(async () => document.querySelector('[aria-label="播放我喜欢的音乐"]').click())
    assert.equal(requests[0].key, 'A', 'the collection header must seed the loaded first song')
    await act(async () => requests[0].resolve(false))
    requests.shift()
    await act(async () => document.querySelector('[aria-label="播放 A"]').click())
    assert.equal(requests[0].key, 'A')
    assert.equal(document.querySelector('[aria-label="播放 B"]').disabled, false)
    await act(async () => document.querySelector('[aria-label="播放 B"]').click())
    assert.equal(requests[1].key, 'B')
    await act(async () => requests[0].reject(new Error('late old failure')))
    assert.deepEqual(errors, [])
    await act(async () => requests[1].resolve(true))
    assert.equal(notices.length, 1)
    await act(async () => document.querySelector('[aria-label="播放 A"]').click())
    await act(async () => document.querySelector('[aria-label="播放 B"]').click())
    await act(async () => requests[3].resolve(false))
    await act(async () => requests[2].resolve(true))
    assert.equal(notices.length, 1, 'a late superseded request cannot publish its notice')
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
