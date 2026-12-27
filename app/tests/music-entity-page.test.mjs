import { createRuntimeCache } from './helpers/runtime-cache.mjs'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import React, { act } from 'react'
import { createRoot } from 'react-dom/client'
import * as jsx from 'react/jsx-runtime'
import { JSDOM } from 'jsdom'
import ts from 'typescript'

test('uniform details retain cursor and rows on failure, reload only their own source and discard late pages', async () => {
  const dom = new JSDOM('<div id="root"></div>')
  const previous = {
    window: globalThis.window,
    document: globalThis.document,
    act: globalThis.IS_REACT_ACT_ENVIRONMENT
  }
  globalThis.window = dom.window
  globalThis.document = dom.window.document
  globalThis.IS_REACT_ACT_ENVIRONMENT = true
  const events = new Map()
  const pending = []
  const calls = []
  const playback = []
  const writes = []
  const downloadBatches = []
  const derivations = []
  const navigation = []
  const diagnostics = []
  let table
  const modules = {
    '@/lib/runtime-cache': createRuntimeCache(),
    '@/lib/diagnostics': { reportCaughtError() {} },
    '@/features/account/account': {
      useAccount: (source) => {
        assert.equal(source, 'qqmusic')
        return { profile: { userId: 'owner', reference: { source, id: 'owner' } } }
      },
      useAccountProfile: (source) => {
        assert.equal(source, 'qqmusic')
        return { userId: 'owner', reference: { source, id: 'owner' } }
      }
    },
    '@/features/music/references': {
      collectionReference: (item) => item.reference,
      optionalCollectionReference: (item) => item.reference,
      onlineReference: (track) =>
        track.source.kind === 'online' ? track.source.track.reference : null
    },
    '@/features/music/use-music-sources': {
      useMusicSources: () => ({
        statuses: [
          {
            enabled: true,
            descriptor: { source: 'qqmusic', capabilities: ['playlistWrite'] }
          }
        ]
      })
    },
    '@/features/music/client': {
      musicClient: {
        currentAccount: async () => ({ reference: { source: 'qqmusic', id: 'owner' } })
      }
    },
    '@/features/workspace/music-navigation': {
      useMusicNavigation: () => ({ navigate: (...args) => navigation.push(args) })
    },
    '@/features/aggregate/playlist-targets': {
      derivePlaylist: async (reference) => {
        derivations.push(reference)
        return 'local-version'
      }
    },
    '@/features/aggregate/aggregate-library': {
      useAggregateLibrary: () => ({ reload: async () => {} }),
      aggregateCollection: (p) => ({ ...p, localId: p.id })
    },
    '@/features/library/collection/collection-actions': {
      useCollectionActions: () => ({
        busy: false,
        link: () => '',
        play() {},
        copy() {},
        manageAggregate() {},
        edit() {},
        remove() {},
        onError() {},
        onNotice() {}
      }),
      collectionMenuItems: ({ batch, derive }) => [
        { id: 'play', label: '播放', icon: 'play', onClick() {} },
        ...(batch
          ? [
              {
                id: 'batch',
                label: batch.active ? '完成批量操作' : '批量操作',
                icon: 'batch',
                onClick: batch.onBatch
              }
            ]
          : []),
        ...(derive
          ? [
              {
                id: 'derive',
                label: '派生为聚合歌单',
                icon: 'derive',
                disabled: derive.busy,
                onClick: derive.onDerive
              }
            ]
          : [])
      ],
      CollectionMenuIcon: () => null
    },
    '@base-ui/react/dialog': { Dialog: {} },
    './playlist-targets': {
      derivePlaylist: async (reference) => {
        derivations.push(reference)
        return 'local-version'
      }
    },
    './aggregate-library': {
      useAggregateLibrary: () => ({ reload: async () => {} }),
      aggregateCollection: (p) => ({ ...p, localId: p.id })
    },
    '@base-ui/react/menu': {
      Menu: {
        ...Object.fromEntries(
          ['Root', 'Portal', 'Positioner', 'Popup'].map((name) => [
            name,
            ({ children }) => React.createElement('div', {}, children)
          ])
        ),
        Trigger: ({ render, children, ...props }) => React.cloneElement(render, props, children),
        Item: ({ children, ...props }) => React.createElement('button', props, children)
      }
    },
    react: React,
    'react/jsx-runtime': jsx,
    '@tauri-apps/api/core': { isTauri: () => true },
    '@tauri-apps/api/event': {
      listen: async (event, callback) => {
        events.set(event, callback)
        return () => events.delete(event)
      }
    },
    '@/components/music/music-page': {
      MusicPage: 'section',
      MusicPageHeader: ({ title }) => React.createElement('h1', {}, title)
    },
    '@/components/music/track-list': {
      TrackList: (props) => {
        table = props
        return React.createElement(
          'div',
          { id: 'tracks' },
          props.tracks.map((track) => track.key).join(',')
        )
      }
    },
    '@/features/library/playlist/playlist-track-list': {
      PlaylistTrackList: (props) =>
        modules['@/components/music/track-list'].TrackList({ ...props, sortable: true })
    },
    '@/components/music/infinite-load': {
      InfiniteLoad: ({ onLoad, error }) =>
        React.createElement('button', { id: 'load-more', onClick: onLoad }, error ?? '续载')
    },
    '@/lib/player': {
      errorText: String,
      usePlayer: () => ({ index: null, queue: [] }),
      nativeCall: async (...args) => {
        calls.push(args)
      }
    },
    './client': {
      musicClient: {
        query: (source, request) =>
          new Promise((resolve, reject) => pending.push({ source, request, resolve, reject })),
        write: async (source, request) => {
          writes.push({ source, request })
        },
        storedTracks: async (source, items) =>
          items.map((item) => ({
            key: `${source}:${item.id}`,
            source: {
              kind: 'online',
              track: { reference: { source, kind: 'track', id: item.id } }
            }
          }))
      }
    }
  }
  const exports = {}
  Object.assign(modules, {
    '@/features/library/collection/detail-header': { DetailHeader: 'header' },
    '@/features/library/collection/detail-description': {
      DetailDescription: ({ description }) => React.createElement('p', {}, description)
    },
    '@/components/music/cover': {
      Cover: ({ cover }) => React.createElement('img', { src: cover })
    },
    '@/components/music/action-button': {
      ActionButton: ({ children, ...props }) => React.createElement('button', props, children)
    },
    'lucide-react': {
      Play: () => null,
      Ellipsis: () => null,
      GitBranch: () => null,
      ListChecks: () => null,
      Download: () => null,
      Trash2: () => null
    },
    '@/lib/platform': { isAndroid: () => false, isDesktop: () => true, isWindows: () => true },
    '@/features/downloads/download-provider': {
      useDownloads: () => ({
        startMany: async (tracks) => {
          downloadBatches.push(tracks.map((track) => track.key))
          return tracks.map((track) => ({ trackKey: track.key }))
        }
      })
    },
    '@/components/music/batch-toolbar': {
      useTrackBatch: (tracks) => {
        const [active, setActive] = React.useState(false)
        const [selected, setSelected] = React.useState(new Set())
        const selectedTracks = tracks.filter((track) => selected.has(track.key))
        const toggle = (key, checked) =>
          setSelected((old) => {
            const next = new Set(old)
            if (checked) next.add(key)
            else next.delete(key)
            return next
          })
        return {
          active,
          selected,
          selectedTracks,
          selectedCount: selectedTracks.length,
          selection: {
            keys: selected,
            onToggle: toggle,
            onToggleAll: (keys, checked) => {
              for (const key of keys) toggle(key, checked)
            },
            onVisibleChange() {}
          },
          enter: () => setActive(true),
          exit: () => {
            setSelected(new Set())
            setActive(false)
          },
          invert() {}
        }
      },
      BatchToolbar: ({ children, onDone }) =>
        React.createElement(
          'div',
          {},
          children,
          React.createElement('button', { onClick: onDone }, '完成')
        ),
      BatchDownloadButton: ({ tracks, onComplete }) =>
        React.createElement(
          'button',
          {
            onClick: () => {
              downloadBatches.push(tracks.map((track) => track.key))
              onComplete()
            }
          },
          '下载'
        ),
      BatchMenuItem: ({ onClick }) => React.createElement('button', { onClick }, '批量操作')
    },
    '@/features/library/collection/collection-content': {
      CollectionContent: ({ children }) => children
    },
    '@/features/library/playlist/playlist-page-shell': {
      PlaylistPageShell: ({ header, children }) =>
        React.createElement(React.Fragment, {}, header, children)
    },
    '@/features/library/playlist/use-playlist-locate': {
      usePlaylistLocate: () => ({
        visible: false,
        locating: false,
        onLocate: () => {},
        locateRequest: undefined
      })
    },
    './collection-content': { CollectionSearch: () => null },
    './collection-kind': { CollectionKind: () => null },
    '@/lib/use-media-query': { useMediaQuery: () => false },
    './mobile-collection-header': { MobileCollectionHeader: () => null },
    '@/components/music/music-links': { ArtistLinks: () => null },
    '@/features/library/shared/library-api': {
      playLibraryCollection: async (collection, key) => {
        playback.push({ collection, key })
        return false
      }
    },
    '@/features/library/shared/library-diagnostics': {
      reportTracksRequest: (source, kind, offset) =>
        diagnostics.push({ probe: 'request', source, kind, offset }),
      reportTracksComplete: (source, kind, offset, items, total, more) =>
        diagnostics.push({ probe: 'complete', source, kind, offset, items, total, more }),
      reportTracksFailed: (source, kind, offset, cause) =>
        diagnostics.push({ probe: 'failed', source, kind, offset, cause }),
      reportCollectionDetailView: (value) => diagnostics.push({ probe: 'view', ...value })
    },
    '@/features/library/artist/artist-page': {
      __esModule: true,
      default: () => React.createElement('p', {}, '歌手完整详情')
    },
    '@/features/library/album/album-page': {
      __esModule: true,
      default: () => React.createElement('p', {}, '专辑完整详情')
    }
  })
  for (const [name, file] of [
    [
      '@/features/library/playlist/playlist-menu',
      '../src/features/library/playlist/playlist-menu.tsx'
    ],
    [
      '@/features/library/collection/collection-header',
      '../src/features/library/collection/collection-header.tsx'
    ],
    ['./entities', '../src/features/music/entities.ts'],
    ['./streaming-playlist-page', '../src/features/music/streaming-playlist-page.tsx']
  ]) {
    const loaded = {}
    runInNewContext(
      ts.transpileModule(readFileSync(new URL(file, import.meta.url), 'utf8'), {
        compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX }
      }).outputText,
      { exports: loaded, require: (name) => modules[name] }
    )
    modules[name] = loaded
  }
  const code = ts.transpileModule(
    readFileSync(new URL('../src/features/music/entity-page.tsx', import.meta.url), 'utf8'),
    { compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX } }
  ).outputText
  runInNewContext(code, { exports, require: (name) => modules[name] })
  const root = createRoot(document.getElementById('root'))
  const collection = {
    id: 0,
    kind: 'playlist',
    name: 'Album',
    subtitle: '',
    creatorId: 'owner',
    reference: { source: 'qqmusic', kind: 'playlist', id: 'album/雪:1' }
  }
  const page = (id, nextCursor) => ({ type: 'tracks', data: { items: [{ id }], nextCursor } })
  const click = () =>
    act(async () =>
      document
        .querySelector('#load-more')
        .dispatchEvent(new dom.window.MouseEvent('click', { bubbles: true }))
    )
  try {
    await act(async () =>
      root.render(React.createElement(exports.default, { collection, onError() {} }))
    )
    assert.equal(pending[0].source, 'qqmusic')
    assert.equal(pending[0].request.entity.id, 'album/雪:1')
    await act(async () => pending[0].resolve(page('one', 'opaque:next')))
    await act(async () =>
      pending[1].resolve({
        type: 'detail',
        data: {
          item: {
            ...collection,
            reference: collection.reference,
            name: '完整歌单详情',
            cover: 'cover-fixture.jpg',
            subtitle: '歌单创建者',
            trackCount: 200,
            creator: { source: 'qqmusic', id: 'owner' },
            artists: [],
            liked: false
          },
          description: '歌单简介'
        }
      })
    )
    assert.equal(document.querySelector('img')?.getAttribute('src'), 'cover-fixture.jpg')
    assert.match(document.body.textContent, /by 歌单创建者/)
    assert.match(document.body.textContent, /200 首/)
    assert.deepEqual(diagnostics.filter((entry) => entry.probe === 'request')[0], {
      probe: 'request',
      source: 'qqmusic',
      kind: 'playlist',
      offset: 0
    })
    assert.deepEqual(diagnostics.filter((entry) => entry.probe === 'complete')[0], {
      probe: 'complete',
      source: 'qqmusic',
      kind: 'playlist',
      offset: 0,
      items: 1,
      total: 1,
      more: true
    })
    const detailView = diagnostics.filter((entry) => entry.probe === 'view').at(-1)
    assert.equal(detailView.profile, true)
    assert.equal(detailView.kind, 'playlist')
    assert.equal(detailView.loadedItems, 1)
    assert.equal(detailView.more, true)
    assert.equal(detailView.busy, false)
    assert.equal(detailView.error, false)
    const menu = document.querySelector('header [aria-label="歌单菜单"]')
    assert.ok(menu, 'reference-based playlist detail must show the shared menu beside Play')
    assert.ok(menu.closest('.library-detail-actions'))
    const derive = [...document.querySelectorAll('header button')].find(
      (button) => button.textContent === '派生为聚合歌单'
    )
    assert.ok(derive)
    assert.equal(derive.disabled, false)
    await act(async () => derive.click())
    assert.equal(derivations[0].id, collection.reference.id)
    assert.equal(navigation[0][0], 'aggregate-playlist')
    assert.equal(navigation[0][2].localId, 'local-version')
    assert.equal(document.getElementById('tracks').textContent, 'qqmusic:one')
    await act(async () => document.querySelector('header button').click())
    assert.equal(
      playback[0].key,
      undefined,
      'play the whole collection without preselecting a track so shuffle can choose the start'
    )
    await click()
    assert.equal(pending[2].request.page.cursor, 'opaque:next')
    await act(async () => pending[2].reject(new Error('network failed')))
    assert.equal(document.getElementById('tracks').textContent, 'qqmusic:one')
    assert.equal(
      diagnostics.some((entry) => entry.probe === 'failed' && entry.offset === 1),
      true
    )
    await click()
    assert.equal(pending[3].request.page.cursor, 'opaque:next')
    await act(async () => pending[3].resolve(page('two', null)))
    assert.equal(document.getElementById('tracks').textContent, 'qqmusic:one,qqmusic:two')
    const completed = diagnostics.filter((entry) => entry.probe === 'complete').at(-1)
    assert.equal(completed.offset, 1)
    assert.equal(completed.more, false)
    assert.equal(diagnostics.filter((entry) => entry.probe === 'view').at(-1).loadedItems, 2)
    await act(async () => table.onAppend({ key: 'qqmusic:two' }))
    assert.equal(calls[0][0], 'append_queue')
    await act(async () => events.get('music-account-changed')({ payload: 'netease' }))
    assert.equal(pending.length, 4)
    await act(async () => events.get('music-account-changed')({ payload: 'qqmusic' }))
    await act(async () => {})
    assert.equal(document.getElementById('tracks').textContent, '')
    assert.equal(pending[4].request.page.cursor, null)
    await act(async () => events.get('adapters-changed')({ payload: 'qqmusic' }))
    await act(async () => pending[4].resolve(page('stale', null)))
    assert.equal(document.getElementById('tracks').textContent, '')
    await act(async () => pending[6].resolve(page('fresh', null)))
    assert.equal(document.getElementById('tracks').textContent, 'qqmusic:fresh')
    await act(async () => root.render(null))
    await act(async () =>
      root.render(React.createElement(exports.default, { collection, onError() {} }))
    )
    assert.equal(table.loading, false, 'cached first page must render without a skeleton')
    assert.equal(document.getElementById('tracks').textContent, 'qqmusic:fresh')
    await act(async () => pending[8].resolve(page('replacement', null)))
    assert.equal(
      document.getElementById('tracks').textContent,
      'qqmusic:replacement',
      'background first page replaces cached rows'
    )
    const batch = [...document.querySelectorAll('header button')].find(
      (button) => button.textContent === '批量操作'
    )
    assert.ok(batch)
    await act(async () => batch.click())
    assert.ok(table.selection)
    await act(async () => table.selection.onToggle('qqmusic:replacement', true))
    const download = [...document.querySelectorAll('button')].find(
      (button) => button.textContent === '下载'
    )
    assert.ok(download)
    await act(async () => {
      download.click()
      await new Promise((resolve) => setImmediate(resolve))
    })
    assert.deepEqual(downloadBatches, [['qqmusic:replacement']])
    assert.equal(table.selection, undefined)
    assert.equal(batch.textContent, '批量操作')
    const replacement = table.tracks[0]
    assert.equal(table.canRemove(replacement), true)
    await act(async () => table.onRemove(replacement))
    assert.equal(writes[0].source, 'qqmusic')
    assert.equal(writes[0].request.operation, 'playlistTrack')
    assert.equal(writes[0].request.add, false)
    assert.equal(writes[0].request.track.id, 'replacement')
    assert.equal(document.getElementById('tracks').textContent, '')
    for (const kind of ['artist', 'album']) {
      await act(async () =>
        root.render(
          React.createElement(exports.default, {
            collection: { ...collection, kind, reference: { ...collection.reference, kind } },
            onError() {}
          })
        )
      )
      assert.match(document.body.textContent, kind === 'artist' ? /歌手完整详情/ : /专辑完整详情/)
    }
  } finally {
    await act(async () => root.unmount())
    assert.equal(events.size, 0)
    globalThis.window = previous.window
    globalThis.document = previous.document
    globalThis.IS_REACT_ACT_ENVIRONMENT = previous.act
    dom.window.close()
  }
})
