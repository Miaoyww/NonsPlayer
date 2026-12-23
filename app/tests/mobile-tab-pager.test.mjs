import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import * as React from 'react'
import { createRoot } from 'react-dom/client'
import * as jsxRuntime from 'react/jsx-runtime'
import { createJsdomEnv } from './helpers/jsdom-env.mjs'
import ts from 'typescript'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'

/**
 * Mounts the REAL `TabPager` into a real DOM.
 *
 * The pager replaced a JS gesture recognizer that wrote `transform` on every
 * pointermove and re-mounted the page mid-animation. These tests therefore
 * assert the native-scroll contract: the route drives the scroll position, a
 * settled scroll drives the route, only neighbouring tabs stay mounted, and a
 * rightward drag past the first page opens the settings sheet.
 */

const TABS = [
  { id: 'library', view: 'library' },
  { id: 'discover', view: 'discover' },
  { id: 'local', view: 'local' }
]

function loadPager(win, state = {}) {
  const exports = {}
  const settingsRequests = []
  const settingsDismissals = []
  const navigations = []
  const page = state.page ?? { entryKey: 0, view: 'library', query: '' }
  let drawerProgress = 0
  let drawerDragging = false
  const drawerChannel = {
    value: {
      get: () => drawerProgress,
      set: (v) => (drawerProgress = v),
      jump: (v) => (drawerProgress = v),
      on: () => () => {}
    },
    set: (v) => {
      drawerProgress = Math.max(0, Math.min(1, v))
    },
    jump: (v) => {
      drawerProgress = Math.max(0, Math.min(1, v))
    },
    stop: () => {},
    animateTo: (v) => {
      drawerProgress = Math.max(0, Math.min(1, v))
      return () => {}
    }
  }
  const modules = {
    react: React,
    'react/jsx-runtime': jsxRuntime,
    '@/features/mobile/tab-root-slot': {
      preloadTabRoot: () => {}
    },
    '@/features/mobile/mobile-tabs': {
      mobileTabOrder: TABS.map((tab) => ({ ...tab, label: tab.id }))
    },
    '@/features/workspace/music-navigation': {
      useMusicNavigation: () => ({
        page,
        canBack: false,
        canForward: false,
        navigate: (view, query) => {
          navigations.push([view, query])
          page.view = view
          page.query = query ?? ''
        },
        back: () => false,
        forward: () => {}
      }),
      // The real component re-provides the navigation context; here the pager's
      // children only need the scoped `page`, which the tests assert on directly.
      ScopedMusicPage: ({ view, query, children }) =>
        React.createElement(
          'div',
          { 'data-scoped-view': view, 'data-scoped-query': query ?? '' },
          children
        )
    },
    '@/features/settings/shell/settings-sheet-state': {
      requestSettingsSheet: () => settingsRequests.push(Date.now()),
      dismissSettingsSheet: () => settingsDismissals.push(Date.now()),
      settingsDrawerChannel: drawerChannel,
      setSettingsDrawerDragging: (next) => {
        drawerDragging = next
        win.document.documentElement.dataset.drawerDragging = next ? 'true' : 'false'
      },
      isSettingsDrawerDragging: () => drawerDragging
    }
  }
  runInNewContext(
    ts.transpileModule(
      readFileSync(new URL('../src/features/mobile/tab-pager.tsx', import.meta.url), 'utf8'),
      {
        compilerOptions: {
          module: ts.ModuleKind.CommonJS,
          jsx: ts.JsxEmit.ReactJSX
        }
      }
    ).outputText,
    {
      exports,
      console,
      window: win,
      require: (name) => modules[name]
    }
  )
  return { exports, settingsRequests, settingsDismissals, navigations }
}

async function mountPager({ activeIndex = 0, visible = true, page } = {}) {
  const env = createJsdomEnv(
    '<div class="app-shell"></div><div class="settings-sheet"></div><div class="settings-sheet-backdrop"></div><div id="root"></div>',
    { pretendToBeVisual: true }
  )
  const dom = env.dom
  // JSDOM has no layout engine, so the pager's viewport width has to be faked
  // BEFORE the first layout effect runs.
  Object.defineProperty(dom.window.HTMLElement.prototype, 'clientWidth', {
    configurable: true,
    get() {
      return this.classList?.contains('tab-pager') ? 320 : 0
    }
  })
  // JSDOM does not implement scrolling; record the requested offsets instead.
  const scrolls = []
  dom.window.Element.prototype.scrollTo = function scrollTo(options) {
    scrolls.push(options)
    this.scrollLeft = options?.left ?? 0
  }
  const { exports, settingsRequests, settingsDismissals, navigations } = loadPager(dom.window, {
    page
  })

  let pager
  let currentIndex = activeIndex
  function Probe() {
    pager = exports.TabPager({
      tabs: TABS,
      activeIndex: currentIndex,
      visible,
      renderTab: (id, view) => React.createElement('span', { 'data-tab': id }, view)
    })
    return React.createElement(pager.type, pager.props)
  }

  const root = createRoot(dom.window.document.getElementById('root'))
  await React.act(async () => root.render(React.createElement(Probe)))

  const scroller = dom.window.document.querySelector('.tab-pager')
  const view = dom.window
  const fire = (type, x, y) => {
    // JSDOM has no Touch constructor, so the touch point is a plain object.
    const touch = { identifier: 1, target: scroller, clientX: x, clientY: y }
    const event = new view.Event(type, { bubbles: true, cancelable: true })
    Object.defineProperty(event, 'touches', {
      value: type === 'touchend' ? [] : [touch]
    })
    Object.defineProperty(event, 'changedTouches', {
      value: [touch]
    })
    scroller.dispatchEvent(event)
    return event
  }
  return {
    scroller,
    scrolls,
    settingsRequests,
    settingsDismissals,
    navigations,
    dom,
    fire,
    setActiveIndex: async (nextIndex) => {
      currentIndex = nextIndex
      await React.act(async () => root.render(React.createElement(Probe)))
    },
    settle: async () => {
      await React.act(async () => {
        await new Promise((resolve) => setTimeout(resolve, 200))
      })
    },
    cleanup: async () => {
      await React.act(async () => root.unmount())
    }
  }
}

test('the route drives the translate3d track offset of the pager', async () => {
  const { scroller, cleanup } = await mountPager({ activeIndex: 1 })
  try {
    const track = scroller.querySelector('.tab-pager-track')
    assert.ok(track, 'must render .tab-pager-track')
    assert.equal(track.style.transform, 'translate3d(-320px, 0, 0)')
  } finally {
    await cleanup()
  }
})

test('a completed leftward swipe navigates to the adjacent tab', async () => {
  const { fire, navigations, cleanup } = await mountPager({ activeIndex: 0 })
  try {
    fire('touchstart', 240, 200)
    fire('touchmove', 130, 200)
    fire('touchend', 130, 200)
    assert.deepEqual(navigations.at(-1), ['discover', ''])
  } finally {
    await cleanup()
  }
})

async function waitForIdleMounts(ticks = 3) {
  for (let i = 0; i < ticks; i++) {
    await React.act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 350))
    })
  }
}

test('only the active tab mounts at T=0 and remaining tabs mount lazily during idle time', async () => {
  const { dom, cleanup } = await mountPager({ activeIndex: 0 })
  try {
    const mounted = () =>
      [...dom.window.document.querySelectorAll('[data-tab]')].map((node) =>
        node.getAttribute('data-tab')
      )
    assert.deepEqual(mounted(), ['library'])
    await waitForIdleMounts(2)
    assert.deepEqual(mounted(), ['library', 'discover', 'local'])
  } finally {
    await cleanup()
  }
})

test('each mounted slot is scoped to its own tab view', async () => {
  const { dom, cleanup } = await mountPager({ activeIndex: 0 })
  try {
    await waitForIdleMounts(2)
    const scoped = [...dom.window.document.querySelectorAll('[data-scoped-view]')].map((node) =>
      node.getAttribute('data-scoped-view')
    )
    assert.deepEqual(scoped, ['library', 'discover', 'local'])
  } finally {
    await cleanup()
  }
})

test('a tab switch via activeIndex uses rAF translate3d without native smooth scroll', async () => {
  const { scroller, scrolls, setActiveIndex, cleanup } = await mountPager({ activeIndex: 0 })
  try {
    await setActiveIndex(1)
    assert.equal(scrolls.length, 0, 'must never invoke native scrollTo on translate3d track')
    await React.act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 220))
    })
    const track = scroller.querySelector('.tab-pager-track')
    assert.equal(track.style.transform, 'translate3d(-320px, 0, 0)')
  } finally {
    await cleanup()
  }
})

test('a tab keeps its own query when the user swipes away and back', async () => {
  const { dom, fire, navigations, cleanup } = await mountPager({
    activeIndex: 1,
    page: { entryKey: 0, view: 'discover', query: 'square' }
  })
  try {
    // Wait for idle mounting so all slots are present.
    await waitForIdleMounts(2)
    // Swipe right from page 1 to page 0: discover query must not leak into library.
    fire('touchstart', 40, 200)
    fire('touchmove', 160, 200)
    fire('touchend', 160, 200)
    assert.deepEqual(navigations.at(-1), ['library', ''])
    await React.act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 220))
    })
    // Swipe left back to page 1: discover sub-tab query is restored.
    fire('touchstart', 240, 200)
    fire('touchmove', 120, 200)
    fire('touchend', 120, 200)
    assert.deepEqual(navigations.at(-1), ['discover', 'square'])
    const scoped = [...dom.window.document.querySelectorAll('[data-scoped-query]')].map((node) =>
      node.getAttribute('data-scoped-query')
    )
    assert.deepEqual(scoped, ['', 'square', ''])
  } finally {
    await cleanup()
  }
})

test('a rightward drag past the first page opens the settings sheet and tracks progress', async () => {
  const { fire, settingsRequests, settingsDismissals, dom, cleanup } = await mountPager({
    activeIndex: 0
  })
  try {
    fire('touchstart', 40, 200)
    fire('touchmove', 90, 204)
    assert.equal(
      settingsRequests.length,
      1,
      'must mount/unhide the settings sheet immediately during drag so it slides out with the finger'
    )
    assert.equal(
      dom.window.document.documentElement.dataset.drawerDragging,
      'true',
      'dragging flag must be true during drag'
    )
    fire('touchend', 90, 204)
    assert.equal(settingsRequests.length, 1, 'must not issue duplicate sheet request on release')
    assert.equal(settingsDismissals.length, 0)
    assert.equal(
      dom.window.document.documentElement.dataset.drawerDragging,
      'false',
      'dragging flag must be false after release'
    )
  } finally {
    await cleanup()
  }
})

test('a short rightward nudge on the first page dismisses back to closed on release', async () => {
  const { fire, settingsRequests, settingsDismissals, dom, cleanup } = await mountPager({
    activeIndex: 0
  })
  try {
    fire('touchstart', 40, 200)
    fire('touchmove', 50, 201)
    fire('touchend', 50, 201)
    assert.equal(settingsDismissals.length, settingsRequests.length)
  } finally {
    await cleanup()
  }
})

test('a rightward drag on a later tab never opens the settings sheet', async () => {
  const { fire, settingsRequests, cleanup } = await mountPager({ activeIndex: 1 })
  try {
    fire('touchstart', 40, 200)
    fire('touchmove', 140, 202)
    fire('touchend', 140, 202)
    assert.equal(settingsRequests.length, 0)
  } finally {
    await cleanup()
  }
})

test('a vertical drag never opens the settings sheet', async () => {
  const { fire, settingsRequests, cleanup } = await mountPager({ activeIndex: 0 })
  try {
    fire('touchstart', 40, 200)
    fire('touchmove', 44, 300)
    fire('touchend', 44, 300)
    assert.equal(settingsRequests.length, 0)
  } finally {
    await cleanup()
  }
})

test('a rightward drag at page 0 opens the settings sheet without scrolling tabs', async () => {
  const { fire, scroller, settingsRequests, dom, cleanup } = await mountPager({ activeIndex: 0 })
  try {
    fire('touchstart', 40, 200)
    fire('touchmove', 90, 204)
    assert.equal(scroller.scrollLeft, 0)
    assert.equal(settingsRequests.length, 1, 'must unhide drawer immediately during drag')
    assert.equal(
      dom.window.document.documentElement.dataset.drawerDragging,
      'true',
      'dragging flag must be true during drag'
    )
    fire('touchend', 90, 204)
    assert.equal(settingsRequests.length, 1)
  } finally {
    await cleanup()
  }
})

test('dragging drawer right and then pushing back left without releasing keeps scrollLeft at 0 and decreases progress', async () => {
  const { fire, scroller, dom, cleanup } = await mountPager({ activeIndex: 0 })
  try {
    fire('touchstart', 40, 200)
    const pullEvent = fire('touchmove', 140, 200) // pull out drawer
    assert.equal(
      pullEvent.defaultPrevented,
      true,
      'must prevent native scroll while dragging drawer'
    )
    assert.equal(scroller.scrollLeft, 0)

    // Push back left without releasing finger
    const pushBackEvent = fire('touchmove', 50, 200)
    assert.equal(
      pushBackEvent.defaultPrevented,
      true,
      'must keep preventing native scroll when pushing back left without releasing'
    )
    assert.equal(scroller.scrollLeft, 0, 'scrollLeft must stay 0 and not scroll towards next tab')
    assert.equal(dom.window.document.documentElement.dataset.drawerDragging, 'true')

    fire('touchend', 40, 200)
    assert.equal(dom.window.document.documentElement.dataset.drawerDragging, 'false')
  } finally {
    await cleanup()
  }
})

test('tab switch animates with snappy rAF ease-out rather than browser smooth scroll', async () => {
  const { scroller, scrolls, setActiveIndex, cleanup } = await mountPager({ activeIndex: 0 })
  try {
    await setActiveIndex(1)
    assert.equal(
      scrolls.filter((s) => s.behavior === 'smooth').length,
      0,
      'must not use sluggish native scrollTo({ behavior: "smooth" })'
    )
    await React.act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 220))
    })
    const track = scroller.querySelector('.tab-pager-track')
    assert.equal(track.style.transform, 'translate3d(-320px, 0, 0)')
  } finally {
    await cleanup()
  }
})

test('leftward finger swipe transitions smoothly with snappy rAF animation and navigates', async () => {
  const { scroller, scrolls, navigations, fire, cleanup } = await mountPager({ activeIndex: 0 })
  try {
    const track = scroller.querySelector('.tab-pager-track')
    fire('touchstart', 240, 200)
    const moveEv = fire('touchmove', 130, 200)
    assert.equal(moveEv.defaultPrevented, true, 'horizontal tab drag should own gesture')
    assert.equal(track.style.transform, 'translate3d(-110px, 0, 0)', 'track follows finger drag')

    fire('touchend', 130, 200)
    assert.deepEqual(navigations.at(-1), ['discover', ''])
    assert.equal(
      scrolls.filter((s) => s.behavior === 'smooth').length,
      0,
      'touch swipe snap must use rAF ease-out rather than native smooth scroll'
    )
    await React.act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 220))
    })
    assert.equal(track.style.transform, 'translate3d(-320px, 0, 0)')
  } finally {
    await cleanup()
  }
})
