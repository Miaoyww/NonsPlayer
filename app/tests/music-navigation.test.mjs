import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import { JSDOM } from 'jsdom'
import ts from 'typescript'

function harness(storage, replacement = () => undefined, standalone = false, android = false) {
  const dom = new JSDOM('<button id="card">歌单卡片</button>')
  const { window } = dom
  const slots = [],
    effects = []
  let cursor = 0
  const react = {
    createContext: () => ({ Provider: 'provider' }),
    useState(initial) {
      const index = cursor++
      if (!(index in slots)) slots[index] = typeof initial === 'function' ? initial() : initial
      return [
        slots[index],
        (value) => {
          slots[index] = typeof value === 'function' ? value(slots[index]) : value
        }
      ]
    },
    useRef(initial) {
      const index = cursor++
      return (slots[index] ??= { current: initial })
    },
    useCallback(fn, deps) {
      const index = cursor++,
        old = slots[index]
      if (!old || deps.some((value, i) => value !== old.deps[i])) slots[index] = { deps, fn }
      return slots[index].fn
    },
    useMemo(factory, deps) {
      const index = cursor++,
        old = slots[index]
      if (!old || deps.some((value, i) => value !== old.deps[i]))
        slots[index] = { deps, value: factory() }
      return slots[index].value
    },
    useEffect(fn, deps) {
      const index = cursor++,
        old = slots[index]
      if (!old || deps.some((value, i) => value !== old.deps[i])) {
        old?.cleanup?.()
        slots[index] = { deps }
        effects.push(() => {
          slots[index].cleanup = fn()
        })
      }
    }
  }
  const jsx = (type, props) => ({ type, props })
  const exports = {}
  const { outputText } = ts.transpileModule(
    readFileSync(
      new URL('../src/features/workspace/music-navigation.tsx', import.meta.url),
      'utf8'
    ),
    { compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX } }
  )
  runInNewContext(outputText, {
    exports,
    window,
    localStorage: storage ?? { removeItem() {} },
    document: window.document,
    require: (name) =>
      name === '@/features/aggregate/aggregate-library'
        ? {
            useAggregateReplacement: () => {
              assert.equal(
                standalone,
                false,
                'standalone windows do not require the aggregate library'
              )
              return currentReplacement
            },
            aggregateCollection: (p) => ({
              id: p.id,
              localId: p.id,
              kind: 'playlist',
              name: p.name,
              cover: '',
              subtitle: '聚合歌单',
              trackCount: 0
            })
          }
        : name === 'react'
          ? react
          : name === '@/lib/platform'
            ? { isAndroid: () => android }
            : { jsx, jsxs: jsx }
  })
  let currentReplacement = replacement
  function render() {
    cursor = 0
    let node = (
      standalone ? exports.MusicNavigationStateProvider : exports.MusicNavigationProvider
    )({ children: null })
    while (typeof node.type === 'function') node = node.type(node.props)
    const actions = node.props.value
    const state = node.props.children.props.value
    effects.splice(0).forEach((fn) => fn())
    return { ...state, ...actions, actions, state }
  }
  function setReplacement(next) {
    currentReplacement = next
  }
  function mouse(type, button) {
    const event = new window.MouseEvent(type, { button, bubbles: true, cancelable: true })
    window.document.getElementById('card').dispatchEvent(event)
    return event
  }
  function unmount() {
    slots.forEach((slot) => slot?.cleanup?.())
  }
  function close() {
    unmount()
    dom.window.close()
  }
  return { render, mouse, unmount, close, setReplacement, exports }
}

test('standalone window navigation works without account or aggregate providers', () => {
  const app = harness(undefined, undefined, true)
  app.render().navigate('search', 'window query')
  assert.equal(app.render().page.query, 'window query')
  app.render().back()
  assert.equal(app.render().page.view, 'library')
  app.close()
})
test('opaque entity references distinguish cross-source history and remain intact when going back', () => {
  const app = harness()
  const first = {
    id: 0,
    kind: 'album',
    name: 'Same album',
    cover: '',
    subtitle: '',
    trackCount: 0,
    reference: { source: 'qqmusic', kind: 'album', id: 'album/雪:1' }
  }
  const second = { ...first, reference: { ...first.reference, source: 'other' } }
  app.render().navigate('album', '', first)
  app.render().navigate('album', '', second)
  assert.equal(app.render().page.collection.reference.source, 'other')
  app.render().back()
  assert.equal(app.render().page.collection.reference.source, 'qqmusic')
  assert.equal(app.render().page.collection.reference.id, 'album/雪:1')
  app.render().forward()
  assert.equal(app.render().page.collection.reference.source, 'other')
  app.close()
})
test('mouse back and forward navigate application history exactly once per click', () => {
  const app = harness()
  app.render().navigate('discover')
  app.render().navigate('local')
  app.render()
  assert.equal(app.mouse('mousedown', 3).defaultPrevented, true)
  app.mouse('mouseup', 3)
  app.mouse('auxclick', 3)
  assert.equal(app.render().page.view, 'discover')
  app.mouse('mousedown', 4)
  app.mouse('mouseup', 4)
  app.mouse('auxclick', 4)
  assert.equal(app.render().page.view, 'local')
  app.close()
})
test('side buttons stay within history bounds and do not change primary or context clicks', () => {
  const app = harness()
  app.render()
  for (const button of [3, 4]) {
    assert.equal(app.mouse('mousedown', button).defaultPrevented, true)
    assert.equal(app.render().page.view, 'library')
  }
  app.render().navigate('discover')
  app.render()
  for (const button of [0, 1, 2]) {
    assert.equal(app.mouse('mousedown', button).defaultPrevented, false)
    assert.equal(app.render().page.view, 'discover')
  }
  app.mouse('mousedown', 3)
  app.render().navigate('local')
  app.render()
  app.mouse('mousedown', 4)
  assert.equal(app.render().page.view, 'local')
  app.close()
})
test('navigation listeners are removed on provider unmount', () => {
  const app = harness()
  app.render().navigate('discover')
  app.render()
  app.unmount()
  assert.equal(app.mouse('mousedown', 3).defaultPrevented, false)
  assert.equal(app.render().page.view, 'discover')
  app.close()
})

test('startup opens the library without reading or persisting navigation', () => {
  const storage = {
    getItem() {
      assert.fail('navigation must not restore a saved location')
    },
    setItem() {
      assert.fail('navigation must not persist a location')
    },
    removeItem() {
      assert.fail('navigation must not modify stored settings')
    }
  }
  const app = harness(storage)
  assert.equal(app.render().page.view, 'library')
  assert.equal(app.render().canBack, false)
  app.render().navigate('search', 'test')
  assert.equal(app.render().page.view, 'search')
  app.render().back()
  assert.equal(app.render().page.view, 'library')
  app.close()
  const reopened = harness(storage)
  assert.equal(reopened.render().page.view, 'library')
  assert.equal(reopened.render().canForward, false)
  reopened.close()
})

test('platform entries open the aggregate while explicit origin bypass remains remote', () => {
  const item = {
    id: 'remote',
    kind: 'playlist',
    name: 'Platform',
    reference: { source: 'qqmusic', kind: 'playlist', id: 'remote' }
  }
  const app = harness(undefined, (item) =>
    item.bypassAggregate ? undefined : { id: '17', name: 'Aggregate' }
  )
  app.render().navigate('collection', '', item)
  assert.equal(app.render().page.view, 'aggregate-playlist')
  assert.equal(app.render().page.collection.localId, '17')
  app.render().navigate('collection', '', { ...item, bypassAggregate: true })
  assert.equal(app.render().page.view, 'streaming-playlist')
  assert.equal(app.render().page.collection.reference.source, 'qqmusic')
  app.close()
})

test('android tab roots return to the library root in one step', () => {
  const app = harness(undefined, undefined, false, true)
  app.render().navigate('discover')
  app.render().navigate('search')
  app.render().navigate('local')
  assert.equal(app.render().page.view, 'local')
  assert.equal(app.render().back(), true)
  assert.equal(app.render().page.view, 'library')
  assert.equal(app.render().back(), false)
  app.close()
})

test('android detail pages pop one by one back to their tab root and then the library', () => {
  const app = harness(undefined, undefined, false, true)
  const playlist = {
    id: 1,
    kind: 'playlist',
    name: 'Playlist',
    cover: '',
    subtitle: '',
    trackCount: 1,
    reference: { source: 'qqmusic', kind: 'playlist', id: 'p1' }
  }
  const album = {
    id: 2,
    kind: 'album',
    name: 'Album',
    cover: '',
    subtitle: '',
    trackCount: 1,
    reference: { source: 'qqmusic', kind: 'album', id: 'a1' }
  }
  app.render().navigate('discover')
  app.render().navigate('collection', '', playlist)
  app.render().navigate('collection', '', album)
  assert.equal(app.render().page.view, 'album')
  app.render().back()
  assert.equal(app.render().page.view, 'streaming-playlist')
  app.render().back()
  assert.equal(app.render().page.view, 'discover')
  app.render().back()
  assert.equal(app.render().page.view, 'library')
  assert.equal(app.render().back(), false)
  app.close()
})

test('android pages outside the tab bar return to the tab that opened them', () => {
  const app = harness(undefined, undefined, false, true)
  app.render().navigate('discover')
  app.render().navigate('settings', 'general')
  app.render().back()
  assert.equal(app.render().page.view, 'discover')
  app.render().back()
  assert.equal(app.render().page.view, 'library')
  app.close()
})

test('navigation actions stay referentially stable across route changes and aggregate updates', () => {
  const app = harness(undefined, () => undefined)
  const first = app.render()
  first.navigate('discover', 'square')
  const second = app.render()
  assert.equal(second.actions, first.actions)
  assert.equal(second.navigate, first.navigate)
  assert.equal(second.navigateRoute, first.navigateRoute)
  assert.equal(second.back, first.back)
  assert.equal(second.forward, first.forward)
  assert.notEqual(second.state, first.state)

  app.setReplacement((item) =>
    item.id === 'r1' ? { id: 'agg-1', name: 'Updated Aggregate' } : undefined
  )
  const third = app.render()
  assert.equal(third.actions, first.actions, 'aggregate updates must not recreate actions')
  third.navigateRoute({
    view: 'collection',
    query: '',
    collection: {
      id: 'r1',
      kind: 'playlist',
      name: 'Remote',
      cover: '',
      subtitle: '',
      trackCount: 1,
      reference: { source: 'qqmusic', kind: 'playlist', id: 'r1' }
    }
  })
  const fourth = app.render()
  assert.equal(fourth.actions, first.actions)
  assert.equal(fourth.route.view, 'aggregate-playlist')
  assert.equal(app.exports.isCollectionRoute(fourth.route), true)
  assert.equal(app.exports.routeCollection(fourth.route).localId, 'agg-1')
  app.close()
})
