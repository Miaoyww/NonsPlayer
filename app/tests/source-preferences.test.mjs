import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import ts from 'typescript'

test('search sources include configured and enabled search-capable sources and preferences persist revision', () => {
  const exports = {}
  const calls = []
  const code = ts.transpileModule(
    readFileSync(new URL('../src/features/music/source-preferences.ts', import.meta.url), 'utf8'),
    { compilerOptions: { module: ts.ModuleKind.CommonJS } }
  ).outputText
  runInNewContext(code, {
    exports,
    require: () => ({
      nativeCall: (...args) => {
        calls.push(args)
      }
    })
  })
  const saved = { current: 'netease', supplementary: ['third', 'qqmusic'], revision: 3 }
  exports.sourcePreferences.set({ ...saved, current: 'qqmusic' })
  assert.equal(calls[0][0], 'music_set_source_preferences')
  assert.equal(calls.length, 1)
  const sources = exports.searchSources(saved, [
    { source: 'netease', enabled: true, search: true },
    { source: 'qqmusic', enabled: true, search: true },
    { source: 'third', enabled: true, search: true },
    { source: 'bilibili', enabled: true, search: true },
    { source: 'disabled', enabled: false, search: true },
    { source: 'library-only', enabled: true, search: false }
  ])
  assert.deepEqual(Array.from(sources), ['netease', 'third', 'qqmusic', 'bilibili'])
})
