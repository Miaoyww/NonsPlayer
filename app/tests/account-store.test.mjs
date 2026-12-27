import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import React, { act, memo, useEffect, useState } from 'react'
import { createRoot } from 'react-dom/client'
import * as jsx from 'react/jsx-runtime'
import { JSDOM } from 'jsdom'
import ts from 'typescript'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'

function loadAccount(modules) {
  const exports = {}
  runInNewContext(
    ts.transpileModule(
      readFileSync(new URL('../src/features/account/account-state.tsx', import.meta.url), 'utf8'),
      { compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX } }
    ).outputText,
    {
      exports,
      require: (name) => modules[name]
    }
  )
  return exports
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
  const listeners = new Map()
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
    '@/lib/runtime-cache': { invalidateNativeCache() {} },
    '@/features/library/shared/library-api': {
      resetAccountCache() {},
      setLibraryAccount() {}
    },
    '@/features/library/shared/library-preview': {
      patchLibraryPreviewFavorite() {}
    },
    '@/features/music/change-events': {
      publishFavoriteChange() {}
    },
    '@/features/music/use-music-sources': {
      useMusicSources: () => ({ preferences: { current }, statuses })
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
    setStatuses(next) {
      statuses = next
    },
    setCurrent(next) {
      current = next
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
