import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import ts from 'typescript'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'

function renderLyricsPage(android) {
  const jsx = (type, props) => ({ type, props })
  const noop = () => {}
  const modules = {
    'react/jsx-runtime': { jsx, jsxs: jsx, Fragment: 'Fragment' },
    '@/components/error-notice': { ErrorNotice: 'ErrorNotice' },
    '@/components/ui/number-slider': {
      MobileNumberSlider: 'MobileNumberSlider',
      NumberSlider: 'NumberSlider'
    },
    '@/components/ui/switch': { Switch: 'Switch' },
    '@/components/ui/button': { Button: 'Button' },
    '@/components/ui/input': { Input: 'Input' },
    '@/components/ui/select': {
      Select: 'Select',
      SelectContent: 'SelectContent',
      SelectItem: 'SelectItem',
      SelectTrigger: 'SelectTrigger',
      SelectValue: 'SelectValue'
    },
    '@/features/lyrics/use-lyrics-settings': {
      backgroundRendererValues: ['blur'],
      defaultBackgroundSpeed: 1,
      defaultDesktopLyricsSungColor: '#87afff',
      defaultLyricsFontWeight: 700,
      defaultLyricsFontScale: 1,
      defaultLyricsOffsetMs: 0,
      maxLyricsFontScale: 2,
      maxLyricsFontWeight: 900,
      minLyricsFontScale: 0.5,
      minLyricsFontWeight: 100,
      useLyricsSettings: () => ({
        backgroundSpeed: 1,
        setBackgroundSpeed: noop,
        backgroundRenderer: 'blur',
        setBackgroundRenderer: noop,
        staticBackground: false,
        setStaticBackground: noop,
        lyricsOffsetMs: 0,
        setLyricsOffsetMs: noop,
        autoBlur: false,
        setAutoBlur: noop,
        fontWeight: 700,
        setFontWeight: noop,
        fontScale: 1,
        setFontScale: noop,
        desktopLyricsFontScale: 1,
        setDesktopLyricsFontScale: noop,
        desktopLyricsFontWeight: 700,
        setDesktopLyricsFontWeight: noop,
        showDesktopLyricsDoubleLine: true,
        setShowDesktopLyricsDoubleLine: noop,
        showDesktopLyricsTranslation: true,
        setShowDesktopLyricsTranslation: noop,
        showDesktopLyricsPronunciation: true,
        setShowDesktopLyricsPronunciation: noop,
        desktopLyricsSungColor: '#87afff',
        setDesktopLyricsSungColor: noop
      })
    },
    '@/features/lyrics/use-lyric-sources': {
      useLyricSources: () => ({
        sources: { amll: true, qq: true, adapters: true, disabledAdapters: [] },
        ready: true,
        busy: false,
        error: null,
        setSources: noop
      })
    },
    '@/features/music/use-music-sources': {
      useMusicSources: () => ({ statuses: [] })
    },
    '@/features/desktop-lyrics/desktop-lyrics-switch': {
      DesktopLyricsSwitch: 'DesktopLyricsSwitch'
    },
    '@/features/settings/shell/settings-card': { SettingsCard: 'SettingsCard' },
    '@/features/settings/appearance/font-picker': { FontPicker: 'FontPicker' },
    '@/features/settings/appearance/use-font-settings': {
      useFontSettings: () => ({ fonts: { lyrics: '' }, setFont: noop })
    },
    '@/lib/platform': { isAndroid: () => android }
  }
  const exports = {}
  runInNewContext(
    ts.transpileModule(
      readFileSync(new URL('../src/features/settings/pages/lyrics.tsx', import.meta.url), 'utf8'),
      { compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX } }
    ).outputText,
    { exports, require: (name) => modules[name] }
  )
  const searchIds = []
  const headings = []
  const walk = (node) => {
    if (!node || typeof node !== 'object') return
    if (Array.isArray(node)) return node.forEach(walk)
    if (node.props?.searchId) searchIds.push(node.props.searchId)
    if (typeof node.type === 'string' && node.type === 'h3') headings.push(node.props.id)
    walk(node.props?.children)
  }
  walk(exports.LyricsPage())
  return { searchIds, headings }
}

test('mobile lyrics settings hide the desktop lyrics section', () => {
  const mobile = renderLyricsPage(true)
  assert.ok(!mobile.headings.includes('lyrics-desktop-heading'))
  assert.ok(!mobile.searchIds.some((id) => id.startsWith('lyrics-desktop')))
  assert.ok(!mobile.searchIds.includes('lyrics-font'))
  assert.ok(mobile.headings.includes('lyrics-display-heading'))
  assert.ok(mobile.searchIds.includes('lyrics-offset'))
})

test('desktop lyrics settings keep the desktop lyrics section', () => {
  const desktop = renderLyricsPage(false)
  assert.ok(desktop.headings.includes('lyrics-desktop-heading'))
  assert.ok(desktop.searchIds.includes('lyrics-desktop'))
  assert.ok(desktop.searchIds.includes('lyrics-font'))
})
