import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import ts from 'typescript'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'

function harness({ tracks, more, busy = false, currentKey, pages, notices = [] }) {
  const slots = []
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
      return exports.usePlaylistLocate({
        tracks,
        more,
        busy,
        currentKey,
        loadMore,
        onError: (cause) => {
          throw cause
        },
        onNotice: (message) => notices.push(message)
      })
    }
  }
}

test('locating walks later pages and requests a scroll once the current key arrives', async () => {
  const tracks = [{ key: 'a' }, { key: 'c' }, { key: 'b' }]
  const app = harness({
    tracks: tracks.slice(0, 1),
    more: true,
    currentKey: 'b',
    pages: [
      { items: [tracks[1]], more: true },
      { items: [tracks[2]], more: false }
    ]
  })
  assert.equal(app.render().visible, true)
  await app.render().onLocate()
  const result = app.render()
  assert.equal(app.requests.length, 2)
  assert.equal(result.locateRequest, 1)
  assert.equal(result.locating, false)
})

test('a playlist that ends without the current song hides the button and reports the absence', async () => {
  const tracks = [{ key: 'a' }, { key: 'b' }]
  const notices = []
  const app = harness({
    tracks: [tracks[0]],
    more: true,
    currentKey: 'z',
    pages: [{ items: [tracks[1]], more: false }],
    notices
  })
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
    notices
  })
  await app.render().onLocate()
  const result = app.render()
  assert.equal(result.visible, true)
  assert.equal(result.locateRequest, undefined)
  assert.match(notices[0], /暂时无法定位/)
})
