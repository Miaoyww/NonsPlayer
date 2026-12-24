import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import * as React from 'react'
import { createRoot } from 'react-dom/client'
import * as jsxRuntime from 'react/jsx-runtime'
import { JSDOM } from 'jsdom'
import ts from 'typescript'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'

/**
 * `ScopedMusicPage` is what keeps the three alive pager slots from sharing one
 * global page. It must freeze the view to the tab root, drop a foreign
 * collection, and keep the query only while the global page still belongs to
 * that tab — the query carries the discover sub-tab and the local search.
 */

function loadModule(win) {
  const exports = {}
  runInNewContext(
    ts.transpileModule(
      readFileSync(
        new URL('../src/features/workspace/music-navigation.tsx', import.meta.url),
        'utf8'
      ),
      {
        compilerOptions: {
          module: ts.ModuleKind.CommonJS,
          jsx: ts.JsxEmit.ReactJSX
        }
      }
    ).outputText,
    {
      exports,
      console,
      window: win,
      document: win.document,
      require: (name) => {
        if (name === 'react') return React
        if (name === 'react/jsx-runtime') return jsxRuntime
        if (name === '@/features/aggregate/aggregate-library') {
          return {
            useAggregateReplacement: () => undefined,
            aggregateCollection: (value) => ({ ...value, localId: value.id })
          }
        }
        if (name === '@/lib/platform') return { isAndroid: () => false }
        throw new Error(`unexpected dependency: ${name}`)
      }
    }
  )
  return exports
}

/**
 * Mounts the real provider, navigates the global history to `target`, and reports
 * the page that a `ScopedMusicPage` slot observes.
 */
async function observeScoped(target) {
  const dom = new JSDOM('<div id="root"></div>', { pretendToBeVisual: true })
  globalThis.window = dom.window
  globalThis.document = dom.window.document
  globalThis.IS_REACT_ACT_ENVIRONMENT = true
  const { ScopedMusicPage, MusicNavigationStateProvider, useMusicNavigation } = loadModule(
    dom.window
  )

  const seen = []
  function Reader() {
    const { page } = useMusicNavigation()
    seen.push({ view: page.view, query: page.query, collection: page.collection })
    return React.createElement('span', null, 'probe')
  }
  function Navigator() {
    const { navigate } = useMusicNavigation()
    React.useEffect(() => {
      navigate(target.view, target.query, target.collection)
    }, [])
    return null
  }

  function Probe() {
    return React.createElement(
      MusicNavigationStateProvider,
      { replacement: undefined },
      React.createElement(Navigator),
      React.createElement(ScopedMusicPage, { view: 'discover' }, React.createElement(Reader))
    )
  }

  const root = createRoot(dom.window.document.getElementById('root'))
  await React.act(async () => root.render(React.createElement(Probe)))
  await React.act(async () => new Promise((resolve) => setTimeout(resolve, 30)))
  await React.act(async () => root.unmount())
  return seen.at(-1)
}

test('a scoped slot keeps the query of its own tab', async () => {
  const page = await observeScoped({ view: 'discover', query: 'square' })
  assert.equal(page.view, 'discover')
  assert.equal(page.query, 'square')
})

test('a scoped slot drops a foreign tab query', async () => {
  const page = await observeScoped({ view: 'local', query: 'beatles' })
  assert.equal(page.view, 'discover')
  assert.equal(page.query, '')
})

test('a scoped slot never shows a collection of another tab', async () => {
  const page = await observeScoped({
    view: 'collection',
    query: '',
    collection: { id: 7, kind: 'playlist' }
  })
  assert.equal(page.view, 'discover')
  assert.equal(page.collection, undefined)
})

test('a scoped slot uses the latest aggregate replacement after playlists load', async () => {
  const dom = new JSDOM('<div id="root"></div>', { pretendToBeVisual: true })
  globalThis.window = dom.window
  globalThis.document = dom.window.document
  globalThis.IS_REACT_ACT_ENVIRONMENT = true
  const { ScopedMusicPage, MusicNavigationStateProvider, useMusicNavigation } = loadModule(
    dom.window
  )
  const aggregate = {
    id: '7',
    localId: '7',
    kind: 'playlist',
    name: 'Aggregate',
    cover: '',
    subtitle: '聚合歌单',
    trackCount: 1,
    reference: null,
    playlistType: 'aggregate'
  }
  let setLoaded
  let scoped
  let global
  function App() {
    const [loaded, update] = React.useState(false)
    setLoaded = update
    const replacement = loaded
      ? (value) => (value.id === '7' ? { id: '7', name: 'Aggregate' } : undefined)
      : () => undefined
    return React.createElement(
      MusicNavigationStateProvider,
      { replacement },
      React.createElement(GlobalProbe),
      React.createElement(ScopedMusicPage, { view: 'library' }, React.createElement(ScopedProbe))
    )
  }
  function GlobalProbe() {
    global = useMusicNavigation()
    return null
  }
  function ScopedProbe() {
    scoped = useMusicNavigation()
    return null
  }
  const root = createRoot(dom.window.document.getElementById('root'))
  await React.act(async () => root.render(React.createElement(App)))
  await React.act(async () => setLoaded(true))
  await React.act(async () => scoped.navigate('collection', '', aggregate))
  assert.equal(global.page.view, 'aggregate-playlist')
  assert.equal(global.page.collection.localId, '7')
  await React.act(async () => root.unmount())
})
