import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import { test } from 'node:test'
import ts from 'typescript'
import React, { act, useEffect, useState } from 'react'
import * as jsx from 'react/jsx-runtime'
import { createRoot } from 'react-dom/client'
import { JSDOM } from 'jsdom'

test('keeps the lyric renderer mounted and rendering while the cover is visible', async () => {
  const dom = new JSDOM('<div id="root"></div>')
  const oldWindow = globalThis.window,
    oldDocument = globalThis.document
  globalThis.window = dom.window
  globalThis.document = dom.window.document
  globalThis.IS_REACT_ACT_ENVIRONMENT = true
  let mounts = 0,
    unmounts = 0
  function Probe({ active }) {
    useEffect(() => {
      mounts++
      return () => {
        unmounts++
      }
    }, [])
    return React.createElement('span', { 'data-renderer-active': String(active) }, 'lyrics')
  }
  const modules = {
    'react/jsx-runtime': jsx,
    react: React,
    '@tauri-apps/api/core': { isTauri: () => true },
    'lucide-react': {
      Info: () => null,
      Repeat: () => null,
      Repeat1: () => null,
      ChevronDown: () => null
    },
    '@/components/music/action-button': { ActionButton: 'button' },
    '@/components/music/cover': { Cover: () => null },
    '@/components/music/mobile-song-sheet': { MobileSongMenuSheet: () => null },
    '@/components/music/music-links': { TrackArtists: () => null },
    '@/components/music/song-actions': { useSongActions: () => ({ details() {} }) },
    '@/components/ui/dot-nav': {
      DotNav: ({ items, activeIndex, onSelect, ariaLabel }) =>
        React.createElement(
          'nav',
          { 'aria-label': ariaLabel },
          items.map((item, index) =>
            React.createElement(
              'button',
              {
                key: item.key,
                type: 'button',
                'aria-label': item.ariaLabel ?? item.label,
                'aria-current': index === activeIndex ? 'page' : undefined,
                disabled: item.disabled,
                onClick: () => onSelect(index)
              },
              item.label
            )
          )
        )
    },
    '@/lib/android-viewport': {
      useAndroidViewportState: () => ({
        orientation: 'portrait',
        keyboardOpen: false,
        landscapeCompact: false
      })
    },
    '@/features/lyrics/use-mobile-lyrics-page': {
      useMobileLyricsPage() {
        const [page, setPage] = useState('overview')
        return {
          page,
          lyricsPage: page === 'lyrics',
          informationPage: page === 'information',
          showPage: setPage,
          showLyricsPage: () => setPage('lyrics'),
          showInformationPage: () => setPage('information'),
          showOverview: () => setPage('overview')
        }
      }
    },
    '@/lib/player': { usePlayer: () => ({ repeatMode: 'off', shuffle: false }) },
    '../now-playing/current-track-like': { CurrentTrackLike: () => null },
    '../now-playing/music-options': { QualitySelect: () => null },
    '../now-playing/now-playing-information': { NowPlayingInformation: () => null },
    '../controls/playback-timeline': { PlaybackTimeline: () => null },
    '../controls/playback-transport': {
      PlaybackTransport: ({ leadingControl }) => leadingControl ?? null
    }
  }
  const exports = {}
  runInNewContext(
    ts.transpileModule(
      readFileSync(
        new URL('../src/features/playback/mobile/mobile-fullscreen-player.tsx', import.meta.url),
        'utf8'
      ),
      { compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX } }
    ).outputText,
    {
      exports,
      window: dom.window,
      document: dom.window.document,
      require: (name) => modules[name] ?? {}
    }
  )
  const root = createRoot(dom.window.document.getElementById('root'))
  try {
    await act(async () =>
      root.render(
        React.createElement(exports.MobileFullscreenPlayer, {
          track: { key: 'test', title: 'test' },
          present: true,
          loading: false,
          onError() {},
          onClose() {},
          onRefresh() {},
          onQueue() {},
          renderLyrics: (active) => React.createElement(Probe, { active })
        })
      )
    )
    const tap = async (label) =>
      act(async () =>
        dom.window.document
          .querySelector(`[aria-label="${label}"]`)
          .dispatchEvent(new dom.window.MouseEvent('click', { bubbles: true }))
      )
    assert.equal(mounts, 1)
    assert.equal(
      dom.window.document.querySelector('[data-renderer-active]').dataset.rendererActive,
      'true'
    )
    await tap('歌词')
    assert.equal(mounts, 1)
    assert.equal(
      dom.window.document.querySelector('[data-renderer-active]').dataset.rendererActive,
      'true'
    )
    await tap('歌曲信息')
    assert.equal(mounts, 1)
    assert.equal(
      dom.window.document.querySelector('[data-renderer-active]').dataset.rendererActive,
      'true'
    )
    await tap('封面')
    assert.equal(unmounts, 0, 'switching to the cover must not dispose the lyric player')
    assert.equal(
      dom.window.document.querySelector('[data-renderer-active]').dataset.rendererActive,
      'true'
    )
  } finally {
    await act(async () => root.unmount())
    globalThis.window = oldWindow
    globalThis.document = oldDocument
    delete globalThis.IS_REACT_ACT_ENVIRONMENT
    dom.window.close()
  }
})
