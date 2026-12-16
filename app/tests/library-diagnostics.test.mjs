import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInThisContext } from 'node:vm'
import ts from 'typescript'

function load() {
  const reports = []
  const output = ts.transpileModule(
    readFileSync(
      new URL('../src/features/library/shared/library-diagnostics.ts', import.meta.url),
      'utf8'
    ),
    { compilerOptions: { module: ts.ModuleKind.CommonJS } }
  ).outputText
  const exports = {}
  runInThisContext(`(function(exports, require) { ${output}\n })`)(exports, (name) => {
    assert.equal(name, '@/lib/diagnostics')
    return { reportDiagnostic: (entry) => reports.push(entry) }
  })
  return { ...exports, reports }
}

test('library probes record decision context without arbitrary kinds, filters or error text', () => {
  const app = load()
  app.reportCollectionRequest(
    'netease',
    'playlist\nsecret',
    'liked\nsecret',
    'collected\nsecret',
    30
  )
  app.reportCollectionComplete('netease', 'playlist', 'liked', 'collected', 30, 0, true)
  app.reportCollectionFailed('netease', 'playlist', 'liked', 'collected', 60, {
    code: 'network',
    message: 'upstream secret'
  })
  app.reportSummaryComplete('netease', false, 0, 'network\nsecret')
  app.reportCollectionView({
    source: 'netease',
    profile: true,
    accountLoading: false,
    filter: 'liked\nsecret',
    sourceItems: 0,
    displayedItems: 0,
    more: true,
    busy: false,
    error: false
  })
  app.reportCollectionDetailView({
    source: 'netease',
    profile: true,
    kind: 'playlist',
    liked: true,
    loadedItems: 0,
    total: 12,
    more: false,
    busy: false,
    error: false
  })

  assert.equal(app.reports.length, 6)
  assert.match(app.reports[0].message, /kind=other; filter=other; provider_filter=other/)
  assert.equal(app.reports[1].message.includes('items=0; more=true'), true)
  assert.equal(app.reports[2].code, 'network')
  assert.equal(app.reports[2].stage, 'failed')
  assert.equal(app.reports[3].message.includes('liked_error=other'), true)
  assert.equal(app.reports[4].message.includes('filter=other'), true)
  assert.equal(app.reports[5].message.includes('liked=true; loaded_items=0'), true)
  assert.ok(app.reports.every((entry) => entry.concise))
  assert.ok(!JSON.stringify(app.reports).includes('secret'))
})
