import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import ts from 'typescript'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'

function harness({
  tracks,
  more,
  busy = false,
  currentKey,
  pages,
  contains = async () => false,
  notices = []
}) {
  const slots = []
  const effects = []
  let cursor = 0
  const requests = []
  const react = {
    useState(initial) {
      const index = cursor++
      if (!(index in slots)) slots[index] = initial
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
    useMemo(factory, deps) {
      const index = cursor++
      const previous = slots[index]
      if (!previous || deps.some((value, item) => value !== previous.deps[item]))
        slots[index] = { deps, value: factory() }
      return slots[index].value
    },
    useCallback(callback, deps) {
      const index = cursor++
      const previous = slots[index]
      if (!previous || deps.some((value, item) => value !== previous.deps[item]))
        slots[index] = { deps, callback }
      return slots[index].callback
    },
    useEffect(factory, deps) {
      const index = cursor++,
        previous = slots[index]
      if (!previous || deps.some((value, item) => value !== previous.deps[item])) {
        previous?.cleanup?.()
        slots[index] = { deps }
        effects.push(() => {
          slots[index].cleanup = factory()
        })
      }
    }
  }
  const exports = {}
  runInNewContext(
    ts.transpileModule(
      readFileSync(
        new URL('../src/features/library/playlist/use-playlist-locate.ts', import.meta.url),
        'utf8'
      ),
      { compilerOptions: { module: ts.ModuleKind.CommonJS } }
    ).outputText,
    {
      exports,
      require: (name) => {
        if (name === 'react') return react
        throw new Error(`Unexpected module: ${name}`)
      }
    }
  )
  const loadMore = async () => {
    const page = pages.shift()
    requests.push(page)
    return page
  }
  return {
    requests,
    render() {
      cursor = 0
      const result = exports.usePlaylistLocate({
        tracks,
        more,
        busy,
        currentKey,
        loadMore,
        contains,
        onError: (cause) => {
          throw cause
        },
        onNotice: (message) => notices.push(message)
      })
      effects.splice(0).forEach((run) => run())
      return result
    }
  }
}
const settle = () => new Promise((resolve) => setImmediate(resolve))

test('locating walks later pages and requests a scroll once the current key arrives', async () => {
  const tracks = [{ key: 'a' }, { key: 'c' }, { key: 'b' }]
  const app = harness({
    tracks: tracks.slice(0, 1),
    more: true,
    currentKey: 'b',
    pages: [
      { items: [tracks[1]], more: true },
      { items: [tracks[2]], more: false }
    ],
    contains: async () => true
  })
  assert.equal(app.render().visible, false)
  await settle()
  assert.equal(app.render().visible, true)
  await app.render().onLocate()
  const result = app.render()
  assert.equal(app.requests.length, 2)
  assert.equal(result.locateRequest, 1)
  assert.equal(result.locating, false)
})

test('a song confirmed absent hides the locate button without scanning or notifying', async () => {
  const notices = []
  const app = harness({
    tracks: [{ key: 'a' }],
    more: true,
    currentKey: 'z',
    pages: [],
    contains: async () => false,
    notices
  })
  assert.equal(app.render().visible, false)
  await settle()
  assert.equal(app.render().visible, false)
  assert.equal(app.requests.length, 0)
  assert.equal(notices.length, 0)
})

test('a confirmed playlist that ends without the current song hides after scanning', async () => {
  const tracks = [{ key: 'a' }, { key: 'b' }]
  const notices = []
  const app = harness({
    tracks: [tracks[0]],
    more: true,
    currentKey: 'z',
    pages: [{ items: [tracks[1]], more: false }],
    contains: async () => true,
    notices
  })
  app.render()
  await settle()
  assert.equal(app.render().visible, true)
  await app.render().onLocate()
  assert.equal(app.render().visible, false)
  assert.match(notices[0], /不在这个歌单/)
})

test('a failed continuation keeps the locate button available for a retry', async () => {
  const tracks = [{ key: 'a' }]
  const notices = []
  const app = harness({
    tracks,
    more: true,
    currentKey: 'b',
    pages: [undefined],
    contains: async () => true,
    notices
  })
  app.render()
  await settle()
  await app.render().onLocate()
  const result = app.render()
  assert.equal(result.visible, true)
  assert.equal(result.locateRequest, undefined)
  assert.match(notices[0], /暂时无法定位/)
})
