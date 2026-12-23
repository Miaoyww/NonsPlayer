import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import ts from 'typescript'

const plain = (value) => JSON.parse(JSON.stringify(value))

function compile(path, modules) {
  const exports = {}
  runInNewContext(
    ts.transpileModule(readFileSync(new URL(path, import.meta.url), 'utf8'), {
      compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX }
    }).outputText,
    {
      exports,
      require: (name) => modules[name] ?? {}
    }
  )
  return exports
}

function loadProviders() {
  return compile('../src/features/media-library/providers.ts', {
    react: {
      useCallback: (fn) => fn,
      useEffect: () => {},
      useMemo: (fn) => fn(),
      useState: (value) => [value, () => {}]
    },
    '@/lib/diagnostics': { reportCaughtError: () => {} }
  })
}

const account = (source, id = 'user-1') => ({
  reference: { source, id },
  displayName: `${source} user`,
  avatar: { original: '', small: '', normal: '', large: '', exlarge: '' }
})

const descriptor = (source, capabilities) => ({
  source,
  displayName: source === 'subsonic' ? 'Subsonic' : source,
  contractVersion: 2,
  capabilities
})

test('media library providers include only enabled library adapters with an account', () => {
  const { mediaLibraryProviders, providerIdentity } = loadProviders()
  const providers = mediaLibraryProviders([
    {
      descriptor: descriptor('netease', ['account', 'userLibrary']),
      enabled: true,
      current: account('netease')
    },
    {
      descriptor: descriptor('subsonic', ['account', 'mediaLibrary', 'favoritesRead']),
      enabled: true,
      current: account('subsonic', 'nas-1')
    },
    {
      descriptor: descriptor('disabled', ['account', 'mediaLibrary']),
      enabled: false,
      current: account('disabled')
    },
    {
      descriptor: descriptor('signed-out', ['account', 'mediaLibrary']),
      enabled: true,
      current: null
    },
    {
      descriptor: descriptor('open-server', ['mediaLibrary']),
      enabled: true,
      current: null
    }
  ])
  assert.deepEqual(
    [...providers.map((item) => item.key)],
    ['local', 'adapter:subsonic', 'adapter:open-server']
  )
  assert.equal(providers[0].name, '本机')
  assert.equal(providerIdentity(providers[0]), 'local')
  assert.equal(providerIdentity(providers[1]), 'adapter:subsonic:nas-1')
  assert.equal(providers[1].account.reference.id, 'nas-1')
})

test('favorites tab appears only when the provider can read favorites', () => {
  const { mediaLibraryTabKinds } = loadProviders()
  const local = { key: 'local', kind: 'local', id: 'local', name: '本机' }
  assert.deepEqual([...mediaLibraryTabKinds(local)], ['song', 'artist', 'album', 'playlist'])
  const readable = {
    key: 'adapter:subsonic',
    kind: 'adapter',
    id: 'subsonic',
    source: 'subsonic',
    name: 'Subsonic',
    descriptor: descriptor('subsonic', ['account', 'mediaLibrary', 'favoritesRead']),
    account: account('subsonic'),
    capabilities: ['account', 'mediaLibrary', 'favoritesRead']
  }
  assert.deepEqual(
    [...mediaLibraryTabKinds(readable)],
    ['song', 'favorite', 'artist', 'album', 'playlist']
  )
  const readOnly = { ...readable, capabilities: ['account', 'mediaLibrary'] }
  assert.deepEqual([...mediaLibraryTabKinds(readOnly)], ['song', 'artist', 'album', 'playlist'])
})

test('media library provider API maps local and adapter calls to their own transports', async () => {
  const calls = []
  const invalidations = []
  let queued = []
  const item = {
    reference: { source: 'subsonic', kind: 'album', id: 'a1' },
    name: 'Album'
  }
  const track = {
    reference: { source: 'subsonic', kind: 'track', id: 't1' },
    title: 'Song'
  }
  const api = compile('../src/features/media-library/api.ts', {
    '@/lib/player': {
      nativeCall: async (command, args) => {
        calls.push({ command, args })
        if (command === 'local_entity_tracks') return { items: [], more: true }
        if (command === 'local_entities')
          return { items: [{ id: 'album-1', kind: 'album', name: 'Local Album' }], more: false }
        throw new Error(`unexpected native call ${command}`)
      }
    },
    '@/lib/runtime-cache': {
      invalidateNativeCache: (...args) => invalidations.push(args),
      presentationKey: (...parts) => JSON.stringify(parts)
    },
    '@/features/music/client': {
      musicClient: {
        queueTracks: async (source, tracks) => {
          queued = tracks
          return tracks.map((value) => ({ key: `queued:${source}:${value.reference.id}` }))
        }
      }
    },
    '@/features/music/entities': {
      musicCollection: (value) => ({ ...value, id: value.reference.id, kind: value.reference.kind })
    },
    '@/features/music/queries': {
      queryPage: async (request, offset, step, source) => {
        calls.push({ command: 'queryPage', args: { request, offset, step, source } })
        if (request.operation === 'libraryCollections')
          return { type: 'entities', data: { items: [item], nextCursor: null } }
        return {
          type: 'tracks',
          data: { items: [track], nextCursor: 'next', total: 1, description: null }
        }
      }
    },
    '@/features/library/shared/library-api': {
      playLibraryCollection: async (collection) => {
        calls.push({ command: 'playLibraryCollection', args: collection })
        return true
      }
    },
    '@/features/local/local-library': {
      localCollection: (value) => ({
        ...value,
        id: 0,
        localId: value.id,
        reference: null
      }),
      playLocalEntity: async (kind, id) => {
        calls.push({ command: 'playLocalEntity', args: { kind, id } })
        return false
      }
    },
    './providers': {
      providerIdentity: (provider) =>
        provider.kind === 'local'
          ? 'local'
          : `${provider.key}:${provider.account?.reference.id ?? ''}`
    }
  })
  const local = { key: 'local', kind: 'local', id: 'local', name: '本机' }
  const adapter = {
    key: 'adapter:subsonic',
    kind: 'adapter',
    id: 'subsonic',
    source: 'subsonic',
    name: 'Subsonic',
    descriptor: descriptor('subsonic', ['account', 'mediaLibrary', 'favoritesRead']),
    account: account('subsonic'),
    capabilities: ['account', 'mediaLibrary', 'favoritesRead']
  }
  assert.deepEqual(await api.loadMediaTracks(local, ' abc ', 100), {
    items: [],
    more: true
  })
  assert.deepEqual(plain(calls.at(-1)), {
    command: 'local_entity_tracks',
    args: { kind: 'song', id: '', keyword: 'abc', offset: 100 }
  })
  const localEntities = await api.loadMediaEntities(local, 'album', ' jazz ', 30)
  assert.equal(localEntities.items[0].localId, 'album-1')
  assert.deepEqual(plain(calls.at(-1)), {
    command: 'local_entities',
    args: { kind: 'album', keyword: 'jazz', offset: 30 }
  })

  const libraryTracks = await api.loadMediaTracks(adapter, '', 0)
  assert.equal(queued[0].reference.id, 't1')
  assert.equal(libraryTracks.items[0].key, 'queued:subsonic:t1')
  assert.equal(libraryTracks.more, true)
  assert.deepEqual(plain(calls.at(-1)), {
    command: 'queryPage',
    args: {
      request: { operation: 'libraryTracks', page: { cursor: null, limit: 100 } },
      offset: 0,
      step: 100,
      source: 'subsonic'
    }
  })
  await api.loadMediaTracks(adapter, 'night', 200)
  assert.deepEqual(plain(calls.at(-1).args.request), {
    operation: 'search',
    keyword: 'night',
    kind: 'track',
    page: { cursor: null, limit: 100 }
  })
  const albums = await api.loadMediaEntities(adapter, 'album', '', 0)
  assert.equal(albums.items[0].id, 'a1')
  assert.deepEqual(plain(calls.at(-1)), {
    command: 'queryPage',
    args: {
      request: {
        operation: 'libraryCollections',
        kind: 'album',
        filter: 'all',
        page: { cursor: null, limit: 30 }
      },
      offset: 0,
      step: 30,
      source: 'subsonic'
    }
  })
  const favorites = await api.loadMediaFavorites(adapter, 0)
  assert.equal(favorites.items[0].key, 'queued:subsonic:t1')
  assert.deepEqual(plain(calls.at(-1).args.request), {
    operation: 'favoritesTracks',
    page: { cursor: null, limit: 100 }
  })
  await assert.rejects(api.loadMediaFavorites(local, 0), /不支持读取喜欢的歌曲/)

  assert.equal(await api.playMediaCollection(local, { kind: 'playlist', localId: '7' }), false)
  assert.deepEqual(plain(calls.at(-1)), {
    command: 'playLocalEntity',
    args: { kind: 'playlist', id: '7' }
  })
  assert.equal(await api.playMediaCollection(adapter, item), true)
  assert.equal(calls.at(-1).command, 'playLibraryCollection')

  api.refreshMediaLibrary(adapter)
  api.refreshMediaLibrary(local)
  assert.equal(invalidations[0][0][0], 'music_query')
  assert.deepEqual(plain(invalidations[1][0]), [
    'local_entities',
    'local_entity_detail',
    'local_entity_tracks',
    'local_music'
  ])
})
