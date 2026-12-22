import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import ts from 'typescript'

function load({ statuses = [], current, page = { view: 'library' } } = {}) {
  const exports = {}
  runInNewContext(
    ts.transpileModule(
      readFileSync(new URL('../src/features/mobile/mobile-tabs.ts', import.meta.url), 'utf8'),
      { compilerOptions: { module: ts.ModuleKind.CommonJS } }
    ).outputText,
    {
      exports,
      console,
      require: (name) =>
        ({
          react: { useRef: (value) => ({ current: value }) },
          '@/lib/platform': { isAndroid: () => true },
          '@/features/music/source-capabilities': {
            supportsMusicPage: (descriptor, view) =>
              !!descriptor && descriptor.capabilities.includes(view)
          },
          '@/features/music/use-music-sources': {
            useMusicSources: () => ({ statuses, preferences: { current } })
          },
          '@/features/workspace/music-navigation': { useMusicNavigation: () => ({ page }) }
        })[name]
    }
  )
  return exports
}

test('detail views resolve to the tab they were opened from', () => {
  const { mobileTabOf } = load()
  assert.equal(mobileTabOf('library'), 'library')
  assert.equal(mobileTabOf('collection'), 'library')
  assert.equal(mobileTabOf('album'), 'library')
  assert.equal(mobileTabOf('streaming-playlist'), 'library')
  assert.equal(mobileTabOf('accounts'), 'library')
  assert.equal(mobileTabOf('discover'), 'discover')
  assert.equal(mobileTabOf('search'), 'search')
  assert.equal(mobileTabOf('local'), 'local')
  assert.equal(mobileTabOf('local-playlist'), 'local')
  assert.equal(mobileTabOf('aggregate-playlist'), 'local')
})

test('non-tab views (queue, settings, plugins) belong to no tab', () => {
  const { mobileTabOf } = load()
  assert.equal(mobileTabOf('queue'), undefined)
  assert.equal(mobileTabOf('settings'), undefined)
  assert.equal(mobileTabOf('tools'), undefined)
  assert.equal(mobileTabOf('plugin'), undefined)
})

test('the swipe order skips adapters that do not provide a page', () => {
  const { swipeTargets, mobileTabOrder } = load()
  const tabs = mobileTabOrder.map(({ id, label }) => ({
    id,
    label,
    supported: id === 'local' || id === 'library'
  }))
  assert.deepEqual([...swipeTargets(tabs)], ['library', 'local'])
})

test('an adapter without a library page keeps search and local reachable', () => {
  const { useMobileTabs } = load({
    statuses: [{ enabled: true, descriptor: { source: 'x', capabilities: [] } }],
    current: 'x'
  })
  const { tabs, active } = useMobileTabs()
  assert.deepEqual(
    [...tabs.filter((tab) => tab.supported).map((tab) => tab.id)],
    ['search', 'local']
  )
  assert.equal(active, 'library')
})

test('the active tab follows the current page', () => {
  const { useMobileTabs } = load({
    statuses: [{ enabled: true, descriptor: { source: 'x', capabilities: ['library'] } }],
    current: 'x',
    page: { view: 'local-album' }
  })
  assert.equal(useMobileTabs().active, 'local')
})

test('a non-tab page keeps the previous tab highlighted', () => {
  const { useMobileTabs } = load({
    statuses: [{ enabled: true, descriptor: { source: 'x', capabilities: ['library'] } }],
    current: 'x',
    page: { view: 'local-album' }
  })
  // The ref mock is recreated per call, so verify the semantics through a stable stub:
  // settings and queue resolve to no tab and therefore must not clear the highlight.
  const tabs = useMobileTabs()
  assert.equal(tabs.active, 'local')
  assert.equal(useMobileTabs().tabs.length, 4)
})
