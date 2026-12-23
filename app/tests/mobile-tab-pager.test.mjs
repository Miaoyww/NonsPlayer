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
  let autoCompleteDrawer = state.autoCompleteDrawer ?? true
  const arenaOwner = { current: null, pointerId: null }
  const arena = {
    current: () => arenaOwner.current,
    claim: (owner, pointerId) => {
      if (arenaOwner.current !== null && arenaOwner.current !== owner) return false
      arenaOwner.current = owner
      arenaOwner.pointerId = pointerId
      return true
    },
    owns: (owner, pointerId) =>
      arenaOwner.current === owner &&
      (pointerId === undefined || arenaOwner.pointerId === pointerId),
    release: (owner, pointerId) => {
      if (arenaOwner.current !== owner) return
      if (pointerId !== undefined && arenaOwner.pointerId !== pointerId) return
      arenaOwner.current = null
      arenaOwner.pointerId = null
    },
    reset: () => {
      arenaOwner.current = null
      arenaOwner.pointerId = null
    }
  }
  const drawerChannel = {
    value: {
      get: () => drawerProgress,
      set: (v) => (drawerProgress = v),
      jump: (v) => (drawerProgress = v),
      on: () => () => {}
    },
    set: (v) => {
      drawerProgress = Math.max(0, Math.min(1, v))
      drawerChannel.setCalls.push(drawerProgress)
    },
    jump: (v) => {
      drawerProgress = Math.max(0, Math.min(1, v))
    },
    stopCalls: 0,
    stop: () => {
      drawerChannel.stopCalls += 1
    },
    setCalls: [],
    animateToCalls: [],
    animateTo: (v, config, options = {}) => {
      drawerChannel.animateToCalls.push({
        target: Math.max(0, Math.min(1, v)),
        config,
        options
      })
      if (autoCompleteDrawer) {
        drawerProgress = Math.max(0, Math.min(1, v))
        options.onComplete?.()
      }
      return () => {}
    }
  }
  const motionTokens = {
    sheetSpring: { type: 'spring', stiffness: 360, damping: 36, mass: 0.9 }
  }
  const modules = {
    react: React,
    'react/jsx-runtime': jsxRuntime,
    '@/motion': {
      globalGestureArena: arena,
      useMotionPolicy: () => ({ mode: 'full', tokens: motionTokens })
    },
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
  return {
    exports,
    settingsRequests,
    settingsDismissals,
    navigations,
    drawerChannel,
    arena,
    setAutoCompleteDrawer: (next) => {
      autoCompleteDrawer = next
    }
  }
}

async function mountPager({
  activeIndex = 0,
  visible = true,
  page,
  autoCompleteDrawer = true
} = {}) {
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
  const {
    exports,
    settingsRequests,
    settingsDismissals,
    navigations,
    drawerChannel,
    arena,
    setAutoCompleteDrawer
  } = loadPager(dom.window, { page, autoCompleteDrawer })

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
  const makeTouch = (identifier, x, y, target = scroller) => ({
    identifier,
    target,
    clientX: x,
    clientY: y
  })
  const fireTouches = (type, touches, changedTouches, target = scroller, timeStamp) => {
    const event = new view.Event(type, { bubbles: true, cancelable: true })
    Object.defineProperty(event, 'touches', {
      value: touches
    })
    Object.defineProperty(event, 'changedTouches', {
      value: changedTouches
    })
    if (timeStamp !== undefined) {
      Object.defineProperty(event, 'timeStamp', { value: timeStamp })
    }
    target.dispatchEvent(event)
    return event
  }
  const fire = (type, x, y, target = scroller, timeStamp) => {
    // JSDOM has no Touch constructor, so the touch point is a plain object.
    const touch = makeTouch(1, x, y, target)
    return fireTouches(type, type === 'touchend' ? [] : [touch], [touch], target, timeStamp)
  }
  return {
    scroller,
    scrolls,
    settingsRequests,
    settingsDismissals,
    navigations,
    drawerChannel,
    arena,
    setDrawerAutoComplete: setAutoCompleteDrawer,
    dom,
    fire,
    fireTouches,
    makeTouch,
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
  const { fire, settingsRequests, settingsDismissals, dom, drawerChannel, arena, cleanup } =
    await mountPager({ activeIndex: 0 })
  try {
    fire('touchstart', 40, 200)
    fire('touchmove', 70, 204)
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
    assert.equal(drawerChannel.stopCalls, 1, 'must stop the channel animation only once on entry')
    assert.equal(arena.current(), 'tab-pager', 'pager must claim the gesture arena while dragging')
    fire('touchend', 90, 204)
    assert.equal(settingsRequests.length, 1, 'must not issue duplicate sheet request on release')
    assert.equal(settingsDismissals.length, 0)
    assert.equal(
      dom.window.document.documentElement.dataset.drawerDragging,
      'false',
      'dragging flag must be false after release'
    )
    assert.equal(arena.current(), null, 'pager must release the arena when the finger lifts')
    assert.equal(drawerChannel.animateToCalls.at(-1)?.target, 1)
    assert.ok(
      drawerChannel.animateToCalls.at(-1)?.options.velocity > 0,
      'opening release must carry its directional velocity into the settle animation'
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

test('a closing release settles through animateTo and dismisses only after the animation completes', async () => {
  const { fire, settingsDismissals, drawerChannel, cleanup } = await mountPager({
    activeIndex: 0,
    autoCompleteDrawer: false
  })
  try {
    fire('touchstart', 40, 200)
    fire('touchmove', 50, 201)
    drawerChannel.setCalls.length = 0
    fire('touchend', 50, 201)

    assert.equal(drawerChannel.setCalls.length, 0, 'release must not hard-jump the MotionValue')
    assert.equal(drawerChannel.animateToCalls.length, 1)
    const settle = drawerChannel.animateToCalls[0]
    assert.equal(settle.target, 0)
    assert.equal(typeof settle.options.onComplete, 'function')
    assert.equal(settingsDismissals.length, 0, 'must keep the sheet mounted while closing animates')

    settle.options.onComplete()
    assert.equal(settingsDismissals.length, 1, 'dismiss after the close animation reaches zero')
  } finally {
    await cleanup()
  }
})

test('an opening release settles with velocity instead of hard-jumping to open', async () => {
  const { fire, settingsDismissals, drawerChannel, cleanup } = await mountPager({
    activeIndex: 0,
    autoCompleteDrawer: false
  })
  try {
    fire('touchstart', 40, 200)
    fire('touchmove', 120, 202)
    drawerChannel.setCalls.length = 0
    fire('touchend', 120, 202)

    assert.equal(drawerChannel.setCalls.length, 0)
    const settle = drawerChannel.animateToCalls.at(-1)
    assert.equal(settle?.target, 1)
    assert.ok(settle?.options.velocity > 0)
    assert.equal(settingsDismissals.length, 0)
  } finally {
    await cleanup()
  }
})

test('pausing on the drawer for more than 80ms drops the stale release velocity', async () => {
  const { fire, drawerChannel, cleanup } = await mountPager({
    activeIndex: 0,
    autoCompleteDrawer: false
  })
  try {
    fire('touchstart', 40, 200, undefined, 1000)
    fire('touchmove', 170, 200, undefined, 1016)
    fire('touchend', 170, 200, undefined, 1100)

    const settle = drawerChannel.animateToCalls.at(-1)
    assert.equal(settle?.target, 1, 'progress past the open threshold still settles open')
    assert.equal(settle?.options.velocity, 0, 'a long pause must not reuse the old finger velocity')
  } finally {
    await cleanup()
  }
})

test('pausing before releasing a sub-threshold pull settles closed instead of flinging open', async () => {
  const { fire, drawerChannel, cleanup } = await mountPager({
    activeIndex: 0,
    autoCompleteDrawer: false
  })
  try {
    fire('touchstart', 40, 200, undefined, 1000)
    fire('touchmove', 120, 200, undefined, 1016)
    fire('touchend', 120, 200, undefined, 1100)

    const settle = drawerChannel.animateToCalls.at(-1)
    assert.equal(settle?.target, 0, 'zero release velocity cannot qualify as a fling')
    assert.equal(settle?.options.velocity, 0)
  } finally {
    await cleanup()
  }
})

test('a release less than 80ms after the last move keeps the directional velocity', async () => {
  const { fire, drawerChannel, cleanup } = await mountPager({
    activeIndex: 0,
    autoCompleteDrawer: false
  })
  try {
    fire('touchstart', 40, 200, undefined, 1000)
    fire('touchmove', 170, 200, undefined, 1016)
    fire('touchend', 170, 200, undefined, 1044)

    const settle = drawerChannel.animateToCalls.at(-1)
    assert.equal(settle?.target, 1)
    assert.ok(settle?.options.velocity > 0)
  } finally {
    await cleanup()
  }
})

test('a second finger cannot reset or strand the primary drawer gesture arena', async () => {
  const { fireTouches, makeTouch, settingsRequests, drawerChannel, arena, cleanup } =
    await mountPager({ activeIndex: 0 })
  try {
    const primaryStart = makeTouch(1, 40, 200)
    fireTouches('touchstart', [primaryStart], [primaryStart])
    const primaryFirstMove = makeTouch(1, 90, 200)
    fireTouches('touchmove', [primaryFirstMove], [primaryFirstMove])

    assert.equal(settingsRequests.length, 1)
    assert.equal(arena.current(), 'tab-pager')
    const progressBefore = drawerChannel.value.get()

    // The second finger lands while the drawer drag is still active.
    const primaryHeld = makeTouch(1, 90, 200)
    const secondaryDown = makeTouch(2, 250, 300)
    fireTouches('touchstart', [primaryHeld, secondaryDown], [secondaryDown])
    assert.equal(
      settingsRequests.length,
      1,
      'a second touchstart must not reset the active gesture'
    )
    assert.equal(arena.current(), 'tab-pager')
    assert.equal(drawerChannel.animateToCalls.length, 0)

    // Moving only the second finger must not drive or cancel the drawer.
    const secondaryMoved = makeTouch(2, 120, 300)
    const secondaryMoveEvent = fireTouches(
      'touchmove',
      [primaryHeld, secondaryMoved],
      [secondaryMoved]
    )
    assert.equal(drawerChannel.value.get(), progressBefore)
    assert.equal(secondaryMoveEvent.defaultPrevented, false)

    // The original finger still owns and advances the drawer.
    const primarySecondMove = makeTouch(1, 200, 200)
    fireTouches('touchmove', [primarySecondMove, secondaryMoved], [primarySecondMove])
    assert.ok(drawerChannel.value.get() > progressBefore)

    // Lifting only the second finger must neither finish nor release the primary.
    fireTouches('touchend', [primarySecondMove], [secondaryMoved])
    assert.equal(arena.current(), 'tab-pager')
    assert.equal(drawerChannel.animateToCalls.length, 0)

    // The primary finger finally lifts: the drawer settles and the arena is free.
    fireTouches('touchend', [], [primarySecondMove])
    assert.equal(arena.current(), null)
    assert.equal(drawerChannel.animateToCalls.length, 1)
    assert.equal(drawerChannel.animateToCalls[0].target, 1)

    fireTouches('touchstart', [makeTouch(3, 40, 200)], [makeTouch(3, 40, 200)])
    const nextMove = makeTouch(3, 100, 200)
    fireTouches('touchmove', [nextMove], [nextMove])
    fireTouches('touchend', [], [nextMove])
    assert.equal(
      settingsRequests.length,
      2,
      'a fresh single-finger swipe must still open the drawer'
    )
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

function appendHorizontalScroller(dom, scroller, scrollLeft) {
  const document = dom.window.document
  const container = document.createElement('div')
  const leaf = document.createElement('span')
  leaf.textContent = '横向内容'
  container.appendChild(leaf)
  scroller.appendChild(container)
  Object.defineProperties(container, {
    clientWidth: { configurable: true, value: 200 },
    scrollWidth: { configurable: true, value: 600 },
    scrollLeft: { configurable: true, writable: true, value: scrollLeft }
  })
  return { container, leaf }
}

test('a rightward swipe returns control to a horizontally scrolled container instead of opening the drawer', async () => {
  const { fire, scroller, settingsRequests, drawerChannel, arena, dom, cleanup } = await mountPager(
    { activeIndex: 0 }
  )
  try {
    const { container, leaf } = appendHorizontalScroller(dom, scroller, 80)
    fire('touchstart', 40, 200, leaf)
    const move = fire('touchmove', 100, 200, leaf)
    assert.equal(settingsRequests.length, 0)
    assert.equal(drawerChannel.setCalls.length, 0)
    assert.equal(move.defaultPrevented, false, 'must let the horizontal container handle the swipe')
    assert.equal(arena.current(), null, 'must not claim a gesture that belongs to nested content')
    assert.equal(container.scrollLeft, 80)
    fire('touchend', 100, 200, leaf)
  } finally {
    await cleanup()
  }
})

test('a scrolled-to-start horizontal container no longer blocks the drawer edge swipe', async () => {
  const { fire, scroller, settingsRequests, dom, cleanup } = await mountPager({ activeIndex: 0 })
  try {
    const { leaf } = appendHorizontalScroller(dom, scroller, 0)
    fire('touchstart', 40, 200, leaf)
    const move = fire('touchmove', 90, 200, leaf)
    assert.equal(settingsRequests.length, 1)
    assert.equal(move.defaultPrevented, true)
    fire('touchend', 90, 200, leaf)
  } finally {
    await cleanup()
  }
})

test('the pager yields to a gesture already owned by another arena participant', async () => {
  const { fire, settingsRequests, drawerChannel, arena, cleanup } = await mountPager({
    activeIndex: 0
  })
  try {
    arena.claim('nested-horizontal-gesture', 99)
    fire('touchstart', 40, 200)
    const move = fire('touchmove', 120, 200)
    assert.equal(settingsRequests.length, 0)
    assert.equal(drawerChannel.setCalls.length, 0)
    assert.equal(move.defaultPrevented, false)
    assert.equal(arena.current(), 'nested-horizontal-gesture')
    fire('touchend', 120, 200)
    assert.equal(arena.current(), 'nested-horizontal-gesture', 'must not release another owner')
  } finally {
    arena.release('nested-horizontal-gesture', 99)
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
