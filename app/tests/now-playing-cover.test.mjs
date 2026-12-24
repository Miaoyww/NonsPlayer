import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInNewContext } from 'node:vm'
import ts from 'typescript'
import React, { act } from 'react'
import * as jsx from 'react/jsx-runtime'
import { createRoot } from 'react-dom/client'
import { JSDOM } from 'jsdom'
import { coverImage } from './helpers/cover-image.mjs'

const coverA = 'https://y.gtimg.cn/a.jpg'
const coverB = 'https://y.gtimg.cn/b.jpg'

function deferred() {
  let resolve, reject
  const promise = new Promise((yes, no) => {
    resolve = yes
    reject = no
  })
  return { promise, resolve, reject }
}

async function harness(t, { mode = 'full' } = {}) {
  const dom = new JSDOM('<div id="root"></div>', { pretendToBeVisual: true })
  const previous = {
    window: globalThis.window,
    document: globalThis.document,
    IS_REACT_ACT_ENVIRONMENT: globalThis.IS_REACT_ACT_ENVIRONMENT
  }
  Object.assign(globalThis, {
    window: dom.window,
    document: dom.window.document,
    IS_REACT_ACT_ENVIRONMENT: true
  })
  const requests = []
  const modules = {
    react: React,
    'react/jsx-runtime': jsx,
    'lucide-react': { Music2: (props) => React.createElement('svg', { 'data-placeholder': true }) },
    '@/motion': { useMotionPolicy: () => ({ mode }) },
    '@/components/ui/skeleton': {
      Skeleton: () => React.createElement('div', { 'data-skeleton': true })
    },
    '@/components/music/cover-queue': {
      enqueueCoverRequest(run) {
        return { promise: run(), cancel: () => {} }
      },
      isCoverRequestCancelled: () => false
    },
    '@/lib/after-first-paint': {
      afterFirstPaint(work) {
        work()
        return () => {}
      }
    },
    '@/features/music/cover-image': coverImage,
    '@/features/music/online-cover-updates': {
      subscribeOnlineCover: () => ({ ready: Promise.resolve(), stop() {} })
    },
    '@/features/local/use-local-options': { useLocalOptions: () => ({ showCovers: true }) },
    '@/lib/runtime-cache': {
      coverCache: { peekFresh: () => undefined, delete() {} },
      requestKey: (command, args) => `${command}:${args.url}`
    },
    '@/lib/player': {
      coverSource: (url) => url,
      nativeCall(command, args) {
        assert.equal(command, 'runtime_cover')
        const result = deferred()
        requests.push({ url: args.url, ...result })
        return result.promise
      }
    },
    '@tauri-apps/api/core': { isTauri: () => true }
  }
  function load(path) {
    const exports = {}
    runInNewContext(
      ts.transpileModule(readFileSync(new URL(path, import.meta.url), 'utf8'), {
        compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX }
      }).outputText,
      {
        exports,
        document,
        require: (name) => modules[name]
      }
    )
    return exports
  }
  modules['@/components/music/use-cover-source'] = load(
    '../src/components/music/use-cover-source.ts'
  )
  const { NowPlayingCover } = load('../src/features/playback/now-playing/now-playing-cover.tsx')
  const root = createRoot(document.getElementById('root'))
  const render = (props) =>
    act(async () => root.render(React.createElement(NowPlayingCover, props)))
  t.after(async () => {
    await act(async () => root.unmount())
    Object.assign(globalThis, previous)
    dom.window.close()
  })
  const images = () => [...document.querySelectorAll('img')]
  return {
    render,
    images,
    resolve: (index, source) =>
      act(async () => {
        requests[index].resolve(source)
      }),
    load: (image) =>
      act(async () => {
        image.dispatchEvent(new dom.window.Event('load'))
      }),
    transitionEnd: (image) =>
      act(async () => {
        image.dispatchEvent(
          Object.assign(new dom.window.Event('transitionend', { bubbles: true }), {
            propertyName: 'opacity'
          })
        )
      })
  }
}

test('a new cover fades in over the previous cover and commits after the transition', async (t) => {
  const h = await harness(t)
  await h.render({ cover: coverA, size: 'original' })
  assert.equal(document.querySelector('[data-skeleton]') !== null, true)
  assert.deepEqual(h.images(), [])
  await h.resolve(0, 'asset://cover-a')
  const first = h.images()
  assert.equal(first.length, 1)
  assert.equal(first[0].src, 'asset://cover-a')
  await h.load(first[0])
  assert.equal(first[0].dataset.ready, 'true')
  await h.transitionEnd(first[0])
  assert.equal(h.images().length, 1)
  assert.equal(h.images()[0].src, 'asset://cover-a')
  await h.render({ cover: coverB, size: 'original' })
  assert.deepEqual(
    h.images().map((image) => image.src),
    ['asset://cover-a'],
    'the previous cover stays visible while the next one resolves'
  )
  await h.resolve(1, 'asset://cover-b')
  const during = h.images()
  assert.deepEqual(
    during.map((image) => image.src),
    ['asset://cover-a', 'asset://cover-b']
  )
  assert.equal(during[1].dataset.ready, undefined)
  await h.load(during[1])
  assert.equal(during[1].dataset.ready, 'true')
  assert.equal(h.images().length, 2, 'the old layer remains underneath until the fade finishes')
  await h.transitionEnd(during[1])
  assert.deepEqual(
    h.images().map((image) => image.src),
    ['asset://cover-b']
  )
})

test('reduced motion swaps the cover without a fade transition', async (t) => {
  const h = await harness(t, { mode: 'off' })
  await h.render({ cover: coverA, size: 'original' })
  await h.resolve(0, 'asset://cover-a')
  await h.load(h.images()[0])
  assert.deepEqual(
    h.images().map((image) => image.src),
    ['asset://cover-a']
  )
  await h.render({ cover: coverB, size: 'original' })
  await h.resolve(1, 'asset://cover-b')
  const incoming = h.images()[1]
  await h.load(incoming)
  assert.deepEqual(
    h.images().map((image) => image.src),
    ['asset://cover-b']
  )
})
