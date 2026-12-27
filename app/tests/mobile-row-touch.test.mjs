import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import * as React from 'react'
import * as jsx from 'react/jsx-runtime'
import { JSDOM } from 'jsdom'
import ts from 'typescript'

const source = readFileSync(
  new URL('../src/components/music/track-list.tsx', import.meta.url),
  'utf8'
)
const compiled = ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX }
}).outputText

const tracks = [
  {
    key: 'a',
    title: 'Alpha',
    artist: 'One',
    album: 'X',
    durationMs: 1000,
    source: { kind: 'local', path: '/a.flac' }
  },
  {
    key: 'b',
    title: 'Beta',
    artist: 'Two',
    album: 'Y',
    durationMs: 2000,
    source: { kind: 'local', path: '/b.flac' }
  }
]

async function harness(android) {
  const dom = new JSDOM('<div id="root"></div>')
  const previous = Object.fromEntries(
    ['window', 'document', 'IS_REACT_ACT_ENVIRONMENT'].map((key) => [
      key,
      Object.getOwnPropertyDescriptor(globalThis, key)
    ])
  )
  globalThis.window = dom.window
  globalThis.document = dom.window.document
  globalThis.IS_REACT_ACT_ENVIRONMENT = true

  const plays = []
  const menuOpen = []
  const modules = {
    react: React,
    'react/jsx-runtime': jsx,
    '@tanstack/react-virtual': {
      useVirtualizer: ({ count, estimateSize }) => ({
        measure: () => {},
        measureElement: () => {},
        scrollToIndex: () => {},
        getVirtualItems: () =>
          Array.from({ length: count }, (_, index) => ({
            index,
            key: index,
            start: index * estimateSize(),
            end: (index + 1) * estimateSize()
          })),
        getTotalSize: () => count * estimateSize()
      })
    },
    'react-dom/client': {},
    'lucide-react': new Proxy({}, { get: () => () => null }),
    cn: { cn: (...values) => values.filter(Boolean).join(' ') },
    '@/lib/platform': { isAndroid: () => android },
    '@/lib/player': {
      formatTime: (value) => String(value),
      errorText: (error) => String(error)
    },
    '@tauri-apps/api/core': { isTauri: () => true },
    '@/lib/diagnostics': { reportCaughtError: () => {} },
    '@/features/playback/recovery/error-notices': { errorNotices: { push: () => {} } },
    '@/components/ui/skeleton': { Skeleton: 'skeleton' },
    '@/components/ui/input': { Input: 'input' },
    '@/components/music/infinite-load': { scrollParent: () => null },
    './list-find': { useListFind: () => {} },
    '@/components/music/track-search-context': {
      TrackSearchContext: React.createContext(undefined)
    },
    '@/components/music/track-title': {
      TrackTitle: 'track-title',
      trackDisplayTitle: (track) => track.title
    },
    '@/components/music/track-identity': {
      TrackIdentity: 'track-identity',
      TrackSourceLabel: 'track-source'
    },
    '@/components/music/music-links': {
      TrackAlbum: 'track-album',
      TrackArtists: 'track-artists'
    },
    '@/components/music/action-button': {
      ActionButton: ({ children, ...props }) =>
        React.createElement('button', { type: 'button', ...props }, children)
    },
    '@/components/music/cover': { Cover: 'cover' },
    '@/components/music/track-cover-button': {
      TrackCoverButton: ({ track, disabled, onClick, className, playClassName }) =>
        React.createElement(
          'button',
          {
            type: 'button',
            className,
            disabled,
            'aria-label': `播放 ${track.title}`,
            onClick
          },
          React.createElement('span', { className: playClassName })
        )
    },
    '@/components/music/playing-indicator': { PlayingIndicator: 'playing-indicator' },
    '@/features/music/references': {
      favoriteId: () => undefined,
      onlineReference: () => undefined
    },
    '@/features/account/account': {
      useAccount: () => ({
        getAccount: () => ({ profile: undefined, favoriteStatus: () => 'unknown' }),
        likesError: undefined,
        reloadLikes: () => {}
      }),
      useTrackFavorite: () => ({
        signedIn: false,
        status: 'unknown',
        pending: false,
        canToggle: false,
        refreshing: false,
        stale: true,
        error: undefined,
        toggle: async () => {}
      })
    },
    './track-column-sizing': {
      useTrackColumnSizing: (specs) => ({
        total: 800,
        columns: specs,
        container: { current: null },
        handle: () => null
      })
    },
    '@/components/music/song-actions': {
      useSongActions: () => ({ run: (work) => void work() }),
      SongContextMenu: ({ render, children, onOpenChange }) => {
        // The real menu opens on long press; emulate that by exposing the callback.
        menuOpen.push(onOpenChange)
        return React.cloneElement(render, {}, children)
      }
    },
    '@/components/music/mobile-song-sheet': {
      MobileSongMenuSheet: () =>
        React.createElement('button', { type: 'button', className: 'row-menu' })
    },
    '@/features/playback/track/track-double-click': {
      playTrackOnDoubleClick: async () => {}
    },
    '@/features/playback/track/use-track-double-click': {
      useTrackDoubleClickSettings: () => [{ action: 'play', scope: 'single' }, () => {}]
    },
    '@/features/settings/appearance/use-interface-density': {
      useInterfaceDensity: () => ['standard']
    },
    '@/components/ui/checkbox': {
      Checkbox: () => null
    }
  }

  const loadSubmodule = (path) => {
    const out = {}
    runInNewContext(
      ts.transpileModule(readFileSync(new URL(path, import.meta.url), 'utf8'), {
        compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX }
      }).outputText,
      {
        exports: out,
        console,
        require: (name) => modules[name],
        setTimeout,
        clearTimeout,
        Date
      }
    )
    return out
  }
  modules['./track-list/track-row'] = loadSubmodule(
    '../src/components/music/track-list/track-row.tsx'
  )
  modules['./track-list/use-track-reorder'] = loadSubmodule(
    '../src/components/music/track-list/use-track-reorder.ts'
  )

  const exports = {}
  runInNewContext(compiled, {
    exports,
    console,
    require: (name) => modules[name],
    setTimeout,
    clearTimeout,
    Date
  })

  const root = dom.window.document.getElementById('root')
  const { createRoot } = await import('react-dom/client')
  const reactRoot = createRoot(root)
  await React.act(async () => {
    reactRoot.render(
      React.createElement(exports.TrackList, {
        tracks,
        busy: false,
        onPlay: (index, queueTracks) => plays.push({ index, keys: queueTracks.map((t) => t.key) })
      })
    )
  })

  return {
    plays,
    menuOpen,
    row: (index) => dom.window.document.querySelectorAll('.track-row')[index],
    cleanup: async () => {
      await React.act(async () => reactRoot.unmount())
      for (const [key, descriptor] of Object.entries(previous)) {
        if (descriptor) Object.defineProperty(globalThis, key, descriptor)
        else delete globalThis[key]
      }
    }
  }
}

test('a finger tap on the row plays it with the visible list as the queue', async () => {
  const app = await harness(true)
  try {
    await React.act(async () => app.row(1).click())
    assert.deepEqual(app.plays, [{ index: 1, keys: ['a', 'b'] }])
  } finally {
    await app.cleanup()
  }
})

test('tapping the menu cell does not play the row', async () => {
  const app = await harness(true)
  try {
    const cell = app.row(0).querySelector('.track-menu-cell')
    assert.ok(cell)
    await React.act(async () => cell.click())
    assert.deepEqual(app.plays, [])
  } finally {
    await app.cleanup()
  }
})

test('desktop keeps the row inert so a double click owns playback', async () => {
  const app = await harness(false)
  try {
    await React.act(async () => app.row(1).click())
    assert.deepEqual(app.plays, [])
  } finally {
    await app.cleanup()
  }
})

test('a long press that opens the menu swallows the click delivered on release', async () => {
  const app = await harness(true)
  try {
    const row = app.row(0)
    // Opening the menu is what a 500ms long press does; the release click follows.
    await React.act(async () => app.menuOpen[0](true))
    await React.act(async () => row.click())
    assert.deepEqual(app.plays, [], 'the release click must not start playback')
    // A genuine tap after the suppression window still works.
    const realNow = Date.now
    try {
      Date.now = () => realNow() + 1000
      await React.act(async () => app.row(1).click())
    } finally {
      Date.now = realNow
    }
    assert.deepEqual(app.plays, [{ index: 1, keys: ['a', 'b'] }])
  } finally {
    await app.cleanup()
  }
})
