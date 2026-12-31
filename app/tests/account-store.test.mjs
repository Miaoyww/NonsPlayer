import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import React, { act, memo, useEffect, useState } from 'react'
import { createRoot } from 'react-dom/client'
import * as jsx from 'react/jsx-runtime'
import { JSDOM } from 'jsdom'
import ts from 'typescript'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'

function loadModule(path, modules) {
  const exports = {}
  runInNewContext(
    ts.transpileModule(readFileSync(new URL(path, import.meta.url), 'utf8'), {
      compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX }
    }).outputText,
    {
      exports,
      require: (name) => modules[name]
    }
  )
  return exports
}

function loadAccount(modules) {
  return loadModule('../src/features/account/account-state.tsx', modules)
}

async function withDom(run) {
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
    await run(root, dom)
  } finally {
    await act(async () => root.unmount())
    dom.window.close()
    Object.assign(globalThis, {
      window: previous.window,
      document: previous.document,
      IS_REACT_ACT_ENVIRONMENT: previous.act
    })
  }
}

function createHarness(initialStatuses) {
  let statuses = initialStatuses
  let current = initialStatuses[0]?.descriptor.source ?? ''
  let revision = 0
  const listeners = new Map()
  const sourceListeners = new Set()
  const invalidatedSources = []
  let sourceSnapshot = { preferences: { current }, statuses, loading: false, revision, error: '' }
  const publishSources = () => {
    sourceSnapshot = {
      preferences: { current },
      statuses,
      loading: false,
      revision: ++revision,
      error: ''
    }
    for (const listener of [...sourceListeners]) listener()
  }
  const modules = {
    react: React,
    'react/jsx-runtime': jsx,
    '@tauri-apps/api/core': { isTauri: () => true },
    '@tauri-apps/api/event': {
      listen: async (event, callback) => {
        const set = listeners.get(event) ?? new Set()
        set.add(callback)
        listeners.set(event, set)
        return () => set.delete(callback)
      }
    },
    '@/lib/favorites-store': {
      loadFavoritesSnapshot: async () => null,
      replaceFavoritesSnapshot: async () => {},
      setFavoriteTrackState: async () => {},
      subscribeFavoritesChanged: () => () => {}
    },
    '@/lib/player': { errorText: String, nativeCall: async () => {} },
    '@/lib/runtime-cache': {
      invalidateNativeCache() {},
      invalidateMusicSourceContext(source) {
        invalidatedSources.push(source)
      }
    },
    '@/features/library/shared/library-api': {},
    '@/features/library/shared/library-preview': {
      patchLibraryPreviewFavorite() {}
    },
    '@/features/music/change-events': {
      publishFavoriteChange() {}
    },
    '@/features/music/use-music-sources': {
      subscribeMusicSources: (listener) => {
        sourceListeners.add(listener)
        return () => sourceListeners.delete(listener)
      },
      getMusicSourcesSnapshot: () => sourceSnapshot,
      useMusicSources: () => ({ preferences: { current }, statuses, revision })
    },
    '@/features/music/client': {
      musicClient: {
        currentAccount: async (source) => ({
          reference: { source, id: `${source}-user` },
          displayName: source,
          avatar: ''
        }),
        account: async (source) => ({
          type: 'profile',
          data: {
            reference: { source, id: `${source}-user` },
            displayName: source,
            avatar: ''
          }
        }),
        query: async (source) => ({
          type: 'favorites',
          data: [{ source, kind: 'track', id: 'song-1' }]
        }),
        refresh: async (source) => ({
          type: 'favorites',
          data: [{ source, kind: 'track', id: 'song-1' }]
        }),
        write: async () => {}
      }
    }
  }
  const account = loadAccount(modules)
  return {
    account,
    invalidatedSources,
    setStatuses(next) {
      statuses = next
      publishSources()
    },
    setCurrent(next) {
      current = next
      publishSources()
    },
    bumpSources() {
      publishSources()
    },
    emit(event, payload) {
      for (const callback of listeners.get(event) ?? []) callback({ payload })
    }
  }
}

test('adding and removing music sources never unmounts downstream child components', async () => {
  await withDom(async (root) => {
    const netease = {
      enabled: true,
      descriptor: { source: 'netease', capabilities: ['account', 'favorites'] }
    }
    const qqmusic = {
      enabled: true,
      descriptor: { source: 'qqmusic', capabilities: ['account', 'favorites'] }
    }
    const bili = {
      enabled: true,
      descriptor: { source: 'bilibili', capabilities: ['account', 'favorites'] }
    }
    const harness = createHarness([netease])
    const { AccountProvider } = harness.account
    let mounts = 0
    let unmounts = 0
    let increment

    function StatefulChild() {
      const [count, setCount] = useState(0)
      increment = () => setCount((value) => value + 1)
      useEffect(() => {
        mounts++
        return () => {
          unmounts++
        }
      }, [])
      return React.createElement('span', { id: 'counter' }, String(count))
    }

    const render = () =>
      act(async () =>
        root.render(React.createElement(AccountProvider, null, React.createElement(StatefulChild)))
      )

    await render()
    assert.equal(mounts, 1)
    assert.equal(unmounts, 0)
    await act(async () => increment())
    assert.equal(document.getElementById('counter').textContent, '1')

    // Add a source before and after the existing source (changes sorted order).
    harness.setStatuses([bili, netease, qqmusic])
    await render()
    assert.equal(mounts, 1, 'adding sources must not remount children')
    assert.equal(unmounts, 0)
    assert.equal(document.getElementById('counter').textContent, '1')

    // Remove sources completely and re-add.
    harness.setStatuses([netease])
    await render()
    assert.equal(mounts, 1, 'removing sources must not remount children')
    assert.equal(unmounts, 0)
    assert.equal(document.getElementById('counter').textContent, '1')

    harness.setStatuses([])
    await render()
    assert.equal(mounts, 1, 'emptying sources must not remount children')
    assert.equal(unmounts, 0)
    assert.equal(document.getElementById('counter').textContent, '1')
  })
})

test('useSourceAccount and useTrackFavorite isolate renders across sources and tracks', async () => {
  await withDom(async (root) => {
    const statuses = ['netease', 'qqmusic'].map((source) => ({
      enabled: true,
      descriptor: { source, capabilities: ['account', 'favorites'] }
    }))
    const harness = createHarness(statuses)
    const { AccountProvider, useSourceAccount, useTrackFavorite } = harness.account

    const renders = { netease: 0, qqmusic: 0, song1: 0, song2: 0 }
    let song1Favorite

    const SourceObserver = memo(function SourceObserver({ source }) {
      const account = useSourceAccount(source)
      renders[source]++
      return React.createElement('span', { 'data-source': source }, account.profile?.nickname ?? '')
    })

    const TrackRowObserver = memo(function TrackRowObserver({ source, trackId, label }) {
      const favorite = useTrackFavorite(source, trackId)
      renders[label]++
      if (label === 'song1') song1Favorite = favorite
      return React.createElement('span', { 'data-track': trackId }, favorite.status)
    })

    function Tree() {
      return React.createElement(
        AccountProvider,
        null,
        React.createElement(SourceObserver, { source: 'netease' }),
        React.createElement(SourceObserver, { source: 'qqmusic' }),
        React.createElement(TrackRowObserver, {
          source: 'netease',
          trackId: 'song-1',
          label: 'song1'
        }),
        React.createElement(TrackRowObserver, {
          source: 'netease',
          trackId: 'song-2',
          label: 'song2'
        })
      )
    }

    await act(async () => root.render(React.createElement(Tree)))
    assert.equal(document.querySelector('[data-track="song-1"]').textContent, 'liked')
    assert.equal(document.querySelector('[data-track="song-2"]').textContent, 'unliked')

    const before = { ...renders }
    await act(async () => song1Favorite.toggle())

    assert.equal(document.querySelector('[data-track="song-1"]').textContent, 'unliked')
    assert.equal(document.querySelector('[data-track="song-2"]').textContent, 'unliked')
    assert.ok(renders.song1 > before.song1, 'toggled track row re-renders')
    assert.equal(renders.song2, before.song2, 'untouched memoized track row must not re-render')
    assert.ok(renders.netease > before.netease, 'affected source subscriber re-renders')
    assert.equal(renders.qqmusic, before.qqmusic, 'unrelated source subscriber must not re-render')
  })
})

test('startAccountStoreSync, useAccountProfile and explicit-source useAccount isolate renders without AccountProvider', async () => {
  await withDom(async (root) => {
    const statuses = ['netease', 'qqmusic'].map((source) => ({
      enabled: true,
      descriptor: { source, capabilities: ['account', 'favorites'] }
    }))
    const harness = createHarness(statuses)
    const { startAccountStoreSync, useAccount, useAccountProfile, useTrackFavorite } =
      harness.account
    const renders = { root: 0, pinnedAccount: 0, pinnedProfile: 0, activeProfile: 0 }
    let song1Favorite

    const PinnedAccountObserver = memo(function PinnedAccountObserver() {
      const account = useAccount('netease')
      renders.pinnedAccount++
      return React.createElement(
        'span',
        { 'data-pinned': 'account' },
        account.profile?.userId ?? ''
      )
    })

    const PinnedProfileObserver = memo(function PinnedProfileObserver() {
      const profile = useAccountProfile('netease')
      renders.pinnedProfile++
      return React.createElement('span', { 'data-pinned': 'profile' }, profile?.userId ?? '')
    })

    const ActiveProfileObserver = memo(function ActiveProfileObserver() {
      const profile = useAccountProfile()
      renders.activeProfile++
      return React.createElement('span', { 'data-active': 'profile' }, profile?.userId ?? '')
    })

    const FavoriteControl = memo(function FavoriteControl() {
      song1Favorite = useTrackFavorite('netease', 'song-1')
      return null
    })

    function AppShell() {
      renders.root++
      useEffect(() => startAccountStoreSync(), [])
      return React.createElement(
        React.Fragment,
        null,
        React.createElement(PinnedAccountObserver),
        React.createElement(PinnedProfileObserver),
        React.createElement(ActiveProfileObserver),
        React.createElement(FavoriteControl)
      )
    }

    await act(async () => root.render(React.createElement(AppShell)))
    assert.equal(document.querySelector('[data-active="profile"]').textContent, 'netease-user')

    const beforeToggle = { ...renders }
    await act(async () => song1Favorite.toggle())
    assert.equal(
      renders.root,
      beforeToggle.root,
      'root shell must not re-render on favorite toggle'
    )
    assert.equal(
      renders.pinnedProfile,
      beforeToggle.pinnedProfile,
      'useAccountProfile must not re-render on favorite toggle'
    )
    assert.equal(
      renders.activeProfile,
      beforeToggle.activeProfile,
      'active useAccountProfile must not re-render on favorite toggle'
    )

    const beforeRevisionBump = { ...renders }
    await act(async () => harness.bumpSources())
    assert.equal(
      renders.root,
      beforeRevisionBump.root,
      'root shell must not re-render on source bump'
    )
    assert.equal(
      renders.pinnedAccount,
      beforeRevisionBump.pinnedAccount,
      'explicit-source useAccount must not re-render on source store bump'
    )
    assert.equal(
      renders.pinnedProfile,
      beforeRevisionBump.pinnedProfile,
      'explicit-source useAccountProfile must not re-render on source store bump'
    )
    assert.equal(
      renders.activeProfile,
      beforeRevisionBump.activeProfile,
      'active useAccountProfile must not re-render when current source is unchanged'
    )

    const beforeSwitch = { ...renders }
    await act(async () => harness.setCurrent('qqmusic'))
    assert.equal(renders.root, beforeSwitch.root, 'root shell must not re-render on source switch')
    assert.equal(
      renders.pinnedAccount,
      beforeSwitch.pinnedAccount,
      'netease-pinned useAccount must not re-render when active source switches to qqmusic'
    )
    assert.equal(
      renders.pinnedProfile,
      beforeSwitch.pinnedProfile,
      'netease-pinned useAccountProfile must not re-render when active source switches to qqmusic'
    )
    assert.ok(
      renders.activeProfile > beforeSwitch.activeProfile,
      'active useAccountProfile updates to the newly selected source'
    )
    assert.equal(document.querySelector('[data-active="profile"]').textContent, 'qqmusic-user')
  })
})

test('useAppBootstrap keeps App isolated from Nons account updates while driving sync lifecycle', async () => {
  await withDom(async (root) => {
    const eventListeners = new Map()
    const nonsListeners = new Set()
    let nonsSnapshot = { status: 'loading', user: null }
    let syncRefreshCount = 0
    let syncResetCount = 0
    let accountSyncStops = 0
    const appliedSnapshots = []

    const publishNons = (next) => {
      nonsSnapshot = next
      for (const listener of [...nonsListeners]) listener()
    }

    const bootstrap = loadModule('../src/lib/app-bootstrap.ts', {
      react: React,
      '@tauri-apps/api/core': { isTauri: () => true },
      '@tauri-apps/api/event': {
        listen: async (event, callback) => {
          const set = eventListeners.get(event) ?? new Set()
          set.add(callback)
          eventListeners.set(event, set)
          return () => set.delete(callback)
        }
      },
      '@/features/account/account': {
        startAccountStoreSync: () => () => {
          accountSyncStops++
        }
      },
      '@/features/account/nons-account-store': {
        applyNonsAccountAuthResult: (payload) =>
          publishNons(
            payload.session
              ? { status: 'authenticated', user: payload.session.user }
              : { status: 'anonymous', user: null }
          ),
        getNonsAccountSnapshot: () => nonsSnapshot,
        refreshNonsAccount: async () => {},
        subscribeNonsAccount: (listener) => {
          nonsListeners.add(listener)
          return () => nonsListeners.delete(listener)
        }
      },
      '@/features/account/nons-sync-store': {
        applyNonsSyncSnapshot: (data) => appliedSnapshots.push(data),
        refreshNonsSync: async () => {
          syncRefreshCount++
        },
        resetNonsSync: () => {
          syncResetCount++
        }
      },
      '@/lib/favorites-store': { ensureFavoritesEventSubscription: async () => {} },
      '@/lib/settings-store': { initializeSettingsStore: async () => {} }
    })

    let appRenders = 0
    function AppRoot() {
      appRenders++
      bootstrap.useAppBootstrap()
      return React.createElement('div', null, 'app')
    }

    await act(async () => root.render(React.createElement(AppRoot)))
    assert.equal(appRenders, 1)
    assert.equal(syncRefreshCount, 0)
    assert.ok(syncResetCount >= 1)

    await act(async () => {
      for (const cb of eventListeners.get('nons-auth-result') ?? []) {
        cb({ payload: { session: { user: { displayName: 'Alice' } }, error: null } })
      }
    })
    assert.equal(appRenders, 1, 'App must not re-render when Nons account authenticates')
    assert.equal(syncRefreshCount, 1, 'sync store refreshes on authentication')

    await act(async () => {
      for (const cb of eventListeners.get('account-sync-updated') ?? []) {
        cb({ payload: { playlistsUpdatedAt: 123, listeningDays: [] } })
      }
    })
    assert.equal(appliedSnapshots.length, 1)
    assert.equal(appRenders, 1)

    const resetsBeforeLogout = syncResetCount
    await act(async () => publishNons({ status: 'anonymous', user: null }))
    assert.equal(appRenders, 1, 'App must not re-render when Nons account signs out')
    assert.equal(syncResetCount, resetsBeforeLogout + 1, 'sync store resets on sign-out')
    assert.equal(eventListeners.get('account-sync-updated')?.size ?? 0, 0)

    await act(async () => root.unmount())
    assert.equal(accountSyncStops, 1)
  })
})

test('SongActionsProvider keeps context value stable and reads latest sources on demand', async () => {
  await withDom(async (root) => {
    let statuses = [
      {
        enabled: true,
        descriptor: {
          source: 'netease',
          shareLinkTemplates: { track: 'https://a.example/song/{id}' }
        }
      }
    ]
    const menu = Object.fromEntries(
      ['Root', 'Trigger', 'Portal', 'Positioner', 'Popup', 'Item', 'Separator'].map((k) => [k, k])
    )
    const { SongActionsProvider, useSongActions } = loadModule(
      '../src/components/music/song-actions.tsx',
      {
        react: React,
        'react/jsx-runtime': jsx,
        '@/lib/diagnostics': { reportCaughtError() {} },
        '@/features/music/share-links': {
          trackShareLink: (track, descriptors) =>
            `${descriptors[0]?.shareLinkTemplates?.track ?? ''}:${track.key}`
        },
        '@/features/music/references': {},
        '@/features/music/use-music-sources': {
          getMusicSourcesSnapshot: () => ({ statuses })
        },
        '@/plugins/song-menu': { PluginSongMenuItems: () => null },
        '@/features/aggregate/aggregate-playlist-picker': {
          AggregatePlaylistPicker: () => null
        },
        '@base-ui/react/context-menu': { ContextMenu: menu },
        'lucide-react': {},
        '@tauri-apps/api/core': { isTauri: () => true },
        '@tauri-apps/plugin-clipboard-manager': { writeText: async () => {} },
        '@/lib/player': { nativeCall: async () => {} },
        '@/lib/platform': { isAndroid: () => false },
        '@/components/ui/dialog': Object.fromEntries(
          ['Dialog', 'DialogDescription', 'DialogContent', 'DialogHeader', 'DialogTitle'].map(
            (k) => [k, ({ children }) => React.createElement(React.Fragment, null, children)]
          )
        ),
        '@/features/account/account': {},
        '@/components/music/action-button': { ActionButton: 'button' },
        '@/features/downloads/download-provider': { useDownloads: () => ({}) },
        '@/features/local/tag-editor-dialog': { LocalTagEditorDialog: () => null },
        './song-information': { SongInformationContent: () => null }
      }
    )

    const values = []
    let consumerRenders = 0
    const Consumer = memo(function Consumer() {
      const actions = useSongActions()
      consumerRenders++
      values.push(actions)
      return null
    })

    function Host() {
      return React.createElement(
        SongActionsProvider,
        { onError() {}, onNotice() {} },
        React.createElement(Consumer)
      )
    }

    await act(async () => root.render(React.createElement(Host)))
    assert.equal(consumerRenders, 1)
    assert.equal(values[0].songLink({ key: 't1' }), 'https://a.example/song/{id}:t1')

    // Update source descriptors and trigger a dialog state change inside SongActionsProvider.
    statuses = [
      {
        enabled: true,
        descriptor: {
          source: 'qqmusic',
          shareLinkTemplates: { track: 'https://b.example/song/{id}' }
        }
      }
    ]
    await act(async () => values[0].collect({ key: 't1' }))
    assert.equal(
      consumerRenders,
      1,
      'dialog state update inside SongActionsProvider must not re-render action consumers'
    )
    assert.equal(
      values[0].songLink({ key: 't1' }),
      'https://b.example/song/{id}:t1',
      'songLink reads the latest source descriptors without subscribing the provider'
    )
  })
})

test('CollectionActionsProvider keeps context value stable when dialog opens and closes on account change', async () => {
  await withDom(async (root) => {
    let statuses = [
      {
        enabled: true,
        descriptor: {
          source: 'netease',
          shareLinkTemplates: { playlist: 'https://a.example/playlist/{id}' }
        }
      }
    ]
    let currentProfile = { userId: 'u1', reference: { source: 'netease', id: 'u1' } }
    const profileListeners = new Set()
    const setProfile = (next) => {
      currentProfile = next
      for (const listener of [...profileListeners]) listener()
    }
    const dialogStates = []
    const menu = Object.fromEntries(
      ['Root', 'Trigger', 'Portal', 'Positioner', 'Popup', 'Item', 'Separator'].map((k) => [k, k])
    )
    const navigate = () => {}
    const { CollectionActionsProvider, useCollectionActions } = loadModule(
      '../src/features/library/collection/collection-actions.tsx',
      {
        react: React,
        'react/jsx-runtime': jsx,
        '@/lib/diagnostics': { reportCaughtError() {} },
        '@/components/error-notice': { ErrorNotice: () => null },
        '@/features/aggregate/aggregate-library': {
          playAggregate: async () => 0,
          resolveAggregateReplacement: () => undefined
        },
        '@/features/music/share-links': {
          collectionShareLink: (item, descriptors) =>
            `${descriptors[0]?.shareLinkTemplates?.playlist ?? ''}:${item.id}`
        },
        '@/features/music/client': { musicClient: { write: async () => {} } },
        '@/features/music/references': { collectionReference: (item) => item.reference },
        '@/features/music/use-music-sources': {
          getMusicSourcesSnapshot: () => ({ statuses }),
          useMusicSources: () => ({ statuses })
        },
        '@/components/music/loading': { TextSkeleton: () => null },
        '@base-ui/react/context-menu': { ContextMenu: menu },
        'lucide-react': new Proxy({}, { get: () => () => null }),
        '@tauri-apps/api/core': { isTauri: () => true },
        '@tauri-apps/plugin-clipboard-manager': { writeText: async () => {} },
        '@/lib/platform': { isAndroid: () => false },
        '@/lib/player': { errorText: String },
        '@/features/library/shared/library-api': {
          getLibraryTracks: async () => ({
            description: 'desc',
            tracks: [],
            total: 0,
            more: false
          }),
          playMusicCollection: async () => false
        },
        '@/components/ui/dialog': {
          Dialog: ({ open, children }) => {
            dialogStates.push(open)
            return React.createElement('div', { 'data-dialog-open': String(open) }, children)
          },
          DialogClose: ({ children }) => React.createElement(React.Fragment, null, children),
          DialogDescription: ({ children }) => React.createElement(React.Fragment, null, children),
          DialogContent: ({ children }) => React.createElement(React.Fragment, null, children),
          DialogTitle: ({ children }) => React.createElement(React.Fragment, null, children)
        },
        '@/components/ui/input': { Input: 'input' },
        '@/components/ui/textarea': { Textarea: 'textarea' },
        '@/components/ui/button': { Button: 'button' },
        '@/features/account/account': {
          useAccountProfile: () =>
            React.useSyncExternalStore(
              (listener) => {
                profileListeners.add(listener)
                return () => profileListeners.delete(listener)
              },
              () => currentProfile
            )
        },
        '@/features/workspace/music-navigation': {
          useMusicNavigation: () => ({ page: { view: 'library' }, navigate }),
          useNavigationActions: () => ({ navigate })
        }
      }
    )

    const values = []
    let consumerRenders = 0
    const Consumer = memo(function Consumer() {
      const actions = useCollectionActions()
      consumerRenders++
      values.push(actions)
      return null
    })

    function Host() {
      return React.createElement(
        CollectionActionsProvider,
        { onError() {}, onNotice() {} },
        React.createElement(Consumer)
      )
    }

    await act(async () => root.render(React.createElement(Host)))
    assert.equal(consumerRenders, 1)
    assert.equal(
      values[0].link({ id: 'p1', kind: 'playlist' }),
      'https://a.example/playlist/{id}:p1'
    )

    // Changing account while dialog is closed does not re-render consumers at all.
    await act(async () => setProfile({ userId: 'u2', reference: { source: 'netease', id: 'u2' } }))
    assert.equal(consumerRenders, 1)
    assert.equal(document.querySelector('[data-dialog-open="true"]'), null)

    // Opening the edit dialog does not invalidate the context value or re-render consumers.
    await act(async () =>
      values[0].edit({
        id: 'p1',
        kind: 'playlist',
        name: 'My List',
        reference: { source: 'netease', kind: 'playlist', id: 'p1' }
      })
    )
    assert.equal(consumerRenders, 1)
    assert.ok(document.querySelector('[data-dialog-open="true"]'))

    // Switching account while dialog is open automatically closes the dialog.
    await act(async () => setProfile({ userId: 'u3', reference: { source: 'netease', id: 'u3' } }))
    assert.equal(consumerRenders, 1)
    assert.equal(document.querySelector('[data-dialog-open="true"]'), null)

    // link() reads the latest source descriptors without subscribing the provider.
    statuses = [
      {
        enabled: true,
        descriptor: {
          source: 'qqmusic',
          shareLinkTemplates: { playlist: 'https://b.example/playlist/{id}' }
        }
      }
    ]
    assert.equal(
      values[0].link({ id: 'p1', kind: 'playlist' }),
      'https://b.example/playlist/{id}:p1'
    )
  })
})

test('source context invalidation stays scoped and profile reload keeps existing profile', async () => {
  await withDom(async (root) => {
    const harness = createHarness([
      {
        enabled: true,
        descriptor: { source: 'netease', capabilities: ['account', 'favorites'] }
      },
      {
        enabled: true,
        descriptor: { source: 'qqmusic', capabilities: ['account', 'favorites'] }
      }
    ])
    let stopSync
    function Host() {
      useEffect(() => {
        stopSync = harness.account.startAccountStoreSync()
        return () => stopSync?.()
      }, [])
      return null
    }
    await act(async () => root.render(React.createElement(Host)))
    const netease = harness.account.getAccountSnapshot('netease')
    assert.equal(netease.profile?.reference.id, 'netease-user')
    await act(async () => {
      harness.emit('music-account-changed', 'netease')
    })
    assert.equal(
      harness.account.getAccountSnapshot('netease').profile?.reference.id,
      'netease-user'
    )
    assert.deepEqual(harness.invalidatedSources, [])
    await act(async () => {
      harness.account.getAccountSnapshot('netease').setProfile(null)
    })
    assert.deepEqual(harness.invalidatedSources, ['netease'])
  })
})
