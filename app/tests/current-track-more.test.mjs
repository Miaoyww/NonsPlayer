import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import ts from 'typescript'

function harness({ desktop = true, windows = true } = {}) {
  const calls = []
  const jsx = (type, props) => ({ type, props })
  const Menu = Object.fromEntries(
    [
      'Root',
      'Trigger',
      'Portal',
      'Positioner',
      'Popup',
      'Item',
      'SubmenuRoot',
      'SubmenuTrigger'
    ].map((name) => [name, name])
  )
  const modules = {
    'react/jsx-runtime': { jsx, jsxs: jsx },
    '@base-ui/react/menu': { Menu },
    'lucide-react': {},
    '@tauri-apps/api/core': { isTauri: () => desktop },
    '@/lib/platform': { isDesktop: () => desktop, isWindows: () => windows },
    '@/components/music/action-button': { ActionButton: 'button' },
    '@/components/music/song-actions': {
      songCopyName: (track) => `${track.title} - ${track.artist}`,
      useSongActions: () => ({
        songLink: (track) =>
          track.source.kind === 'online' ? `https://example.com/song/${track.key}` : '',
        run: (operation) => operation(),
        copy: (value) => calls.push(['copy', value]),
        details: (track) => calls.push(['details', track.key])
      })
    },
    '@/features/downloads/download-provider': {
      useDownloads: () => ({
        start: async (track) => {
          calls.push(['download', track.key])
          return '已加入下载'
        }
      })
    }
  }
  const exports = {}
  const { outputText } = ts.transpileModule(
    readFileSync(
      new URL('../src/features/playback/now-playing/current-track-more.tsx', import.meta.url),
      'utf8'
    ),
    { compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX } }
  )
  runInNewContext(outputText, { exports, require: (name) => modules[name] })
  const flatten = (node) =>
    Array.isArray(node)
      ? node.flatMap(flatten)
      : node && typeof node === 'object'
        ? [node, ...flatten(node.props?.children)]
        : []
  return {
    calls,
    render(track) {
      const nodes = flatten(exports.CurrentTrackMore({ track }))
      const label = (node) => [node.props?.children].flat().join('')
      return {
        trigger: nodes.find((node) => node.type === 'Trigger'),
        item: (text) => nodes.find((node) => node.type === 'Item' && label(node).includes(text)),
        submenu: (text) =>
          nodes.find((node) => node.type === 'SubmenuTrigger' && label(node).includes(text))
      }
    }
  }
}

const stream = {
  key: 'netease:12',
  title: 'Song',
  artist: 'Artist',
  source: { kind: 'online', track: { reference: { source: 'netease', kind: 'track', id: '12' } } }
}
const local = {
  ...stream,
  key: 'local:12',
  source: { kind: 'local', path: 'C:/Music/song.flac', neteaseId: 12 }
}

test('more menu exposes download and share only for the current online song', async () => {
  const app = harness()
  const menu = app.render(stream)
  assert.equal(menu.trigger.props.disabled, false)
  assert.ok(menu.item('下载'))
  assert.ok(menu.submenu('分享'))
  assert.equal(menu.item('收藏到歌单'), undefined)
  await menu.item('下载').props.onClick()
  menu.item('复制歌曲链接').props.onClick()
  menu.item('复制歌曲名称').props.onClick()
  menu.item('更多信息').props.onClick()
  assert.deepEqual(app.calls, [
    ['download', stream.key],
    ['copy', `https://example.com/song/${stream.key}`],
    ['copy', 'Song - Artist'],
    ['details', stream.key]
  ])
})

test('more menu exposes download on Linux desktop and keeps sharing', () => {
  const menu = harness({ desktop: true, windows: false }).render(stream)
  assert.equal(menu.trigger.props.disabled, false)
  assert.ok(menu.item('下载'))
  assert.ok(menu.submenu('分享'))
})

test('more menu is disabled without a desktop online track', () => {
  assert.equal(harness().render(local).trigger.props.disabled, true)
  assert.equal(harness({ desktop: false }).render(stream).trigger.props.disabled, true)
  assert.equal(harness().render(undefined).trigger.props.disabled, true)
})
