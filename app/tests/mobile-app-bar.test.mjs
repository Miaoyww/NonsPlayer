import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import ts from 'typescript'

function harness({ primaryPage = true, playerMode = false, active = 'library' } = {}) {
  const navigations = []
  const jsx = (type, props) => ({ type, props })
  const modules = {
    'react/jsx-runtime': { jsx, jsxs: jsx },
    'lucide-react': { Search: 'search-icon', Settings: 'settings-icon' },
    '@/components/ui/button': { Button: 'button' },
    '@/features/settings/shell/settings-dialog': { SettingsDialog: 'SettingsDialog' },
    '@/features/workspace/music-navigation': {
      useMusicNavigation: () => ({ navigate: (view, query) => navigations.push([view, query]) })
    },
    '@/features/mobile/mobile-tabs': {
      useMobileTabs: () => ({
        tabs: [
          { id: 'library', label: '音乐库', supported: true },
          { id: 'discover', label: '发现', supported: true },
          { id: 'local', label: '本地', supported: true }
        ],
        active
      })
    },
    './use-primary-music-page': { usePrimaryMusicPage: () => primaryPage }
  }
  const exports = {}
  runInNewContext(
    ts.transpileModule(
      readFileSync(
        new URL('../src/features/workspace/android-titlebar.tsx', import.meta.url),
        'utf8'
      ),
      { compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX } }
    ).outputText,
    { exports, console, require: (name) => modules[name] }
  )
  return { exports, navigations, jsx }
}

function flatten(node) {
  return Array.isArray(node)
    ? node.flatMap(flatten)
    : node && typeof node === 'object'
      ? [node, ...flatten(node.props?.children)]
      : []
}

test('settings selection navigates into the requested section', () => {
  const { exports, navigations } = harness()
  const tree = exports.AndroidTitlebar({ playerMode: false })
  flatten(tree)
    .find((node) => node.type === 'SettingsDialog')
    .props.onOpenPage('playback')
  assert.deepEqual(navigations, [['settings', 'playback']])
  flatten(tree)
    .find((node) => node.type === 'SettingsDialog')
    .props.onOpenAccounts()
  assert.deepEqual(navigations.at(-1), ['accounts', undefined])
})
