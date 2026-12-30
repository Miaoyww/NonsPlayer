import { runInNewContext as run } from 'node:vm'

function createDefaultOverlayStack() {
  const layers = []
  return {
    push(layer) {
      const next = { ...layer }
      const existing = layers.findIndex((item) => item.id === next.id)
      if (existing >= 0) layers.splice(existing, 1)
      layers.push(next)
      layers.sort((a, b) => (a.priority ?? 0) - (b.priority ?? 0))
      return () => {
        const idx = layers.findIndex((item) => item.id === next.id)
        if (idx >= 0) layers.splice(idx, 1)
      }
    },
    dismissTop() {
      const top = layers.at(-1)
      if (!top) return false
      top.onDismiss?.()
      return true
    },
    hasActive: () => layers.length > 0,
    top: () => layers.at(-1),
    clear: () => {
      layers.length = 0
    }
  }
}

function createDefaultProgressChannel(initial = 0) {
  let current = initial
  const listeners = new Set()
  const clamp01 = (v) => Math.max(0, Math.min(1, v))
  const emit = (next) => {
    current = clamp01(next)
    for (const fn of listeners) fn(current)
  }
  return {
    value: {
      get: () => current,
      set: emit,
      jump: emit,
      stop: () => {},
      on: (_event, fn) => {
        listeners.add(fn)
        return () => listeners.delete(fn)
      }
    },
    set: (next) => {
      if (!Number.isNaN(next)) emit(next)
    },
    jump: (next) => {
      if (!Number.isNaN(next)) emit(next)
    },
    stop: () => {},
    animateTo: (target, _config, options) => {
      emit(target)
      options?.onComplete?.()
      return () => {}
    }
  }
}

const DEFAULT_SURFACE_Z = {
  pager: 0,
  pagerScrim: 5,
  pageBase: 10,
  pageExit: 20,
  floatingChrome: 40,
  pluginOverlay: 50,
  drawerBackdrop: 55,
  drawer: 60,
  fullscreenPlayer: 70,
  dialog: 80,
  toast: 100
}

const DEFAULT_MOTION_EASE = {
  push: [0.22, 1, 0.36, 1],
  pop: [0.25, 0.9, 0.3, 1],
  standard: [0.2, 0, 0, 1],
  exit: [0.4, 0, 1, 1],
  sheet: [0.32, 0.72, 0, 1]
}

const DEFAULT_MOTION_TOKENS = {
  fastMs: 140,
  baseMs: 180,
  pushMs: 240,
  popMs: 240,
  sheetMs: 300,
  drawerMs: 260,
  parallaxX: '-26%',
  islandSpring: { type: 'tween', duration: 0.16, ease: DEFAULT_MOTION_EASE.push },
  sheetSpring: { type: 'tween', duration: 0.18, ease: DEFAULT_MOTION_EASE.push },
  noticeTransition: { type: 'tween', duration: 0.14, ease: DEFAULT_MOTION_EASE.push },
  tapScale: 0.92
}

const defaultMotionModule = {
  SURFACE_Z: DEFAULT_SURFACE_Z,
  MOTION_EASE: DEFAULT_MOTION_EASE,
  MOTION_EASE_CSS: {
    push: 'cubic-bezier(0.22, 1, 0.36, 1)',
    pop: 'cubic-bezier(0.25, 0.9, 0.3, 1)',
    standard: 'cubic-bezier(0.2, 0, 0, 1)',
    exit: 'cubic-bezier(0.4, 0, 1, 1)',
    sheet: 'cubic-bezier(0.32, 0.72, 0, 1)'
  },
  MOTION_MATRIX: {
    full: DEFAULT_MOTION_TOKENS,
    low: DEFAULT_MOTION_TOKENS,
    off: {
      ...DEFAULT_MOTION_TOKENS,
      fastMs: 0,
      baseMs: 0,
      pushMs: 0,
      popMs: 0,
      sheetMs: 0,
      drawerMs: 0,
      tapScale: undefined
    }
  },
  MOTION_MODE_EVENT: 'nons-motion-mode-change',
  MOTION_MODE_STORAGE_KEY: 'nons-motion-mode',
  OVERLAY_PRIORITY: { pushPage: 10, drawer: 20, sheet: 30, sheetPanel: 40, dialog: 50, toast: 60 },
  applyMotionTokensToRoot: () => {},
  pagePushTransition: () => ({ duration: 0 }),
  desktopSheetTransition: () => ({ duration: 0 }),
  desktopSheetSpring: () => ({ duration: 0 }),
  globalOverlayStack: createDefaultOverlayStack(),
  OverlayStack: class {},
  useMotionPolicy: () => ({ mode: 'full', tokens: DEFAULT_MOTION_TOKENS }),
  useMotionMode: () => 'full',
  setMotionMode: () => {},
  MotionPolicyProvider: ({ children }) => children,
  useOverlayLayer: () => {},
  useIsTopOverlay: () => true,
  useGesture: () => {},
  createProgressChannel: createDefaultProgressChannel,
  DismissibleSheetSurface: ({ children }) => children,
  DrawerSurface: ({ children }) => children,
  FloatingChromeSurface: ({ children }) => children
}

const MOTION_PROPS = new Set([
  'initial',
  'animate',
  'exit',
  'transition',
  'variants',
  'layout',
  'layoutId',
  'whileTap',
  'whileHover',
  'whileFocus',
  'whileDrag',
  'whileInView',
  'custom',
  'onAnimationComplete'
])

function createMotionReactStub(reactModule) {
  const createElement = reactModule?.createElement
  const motion = new Proxy(
    {},
    {
      get(_target, tag) {
        if (typeof tag !== 'string') return undefined
        return function MotionStub(props) {
          const domProps = {}
          for (const [key, value] of Object.entries(props ?? {})) {
            if (!MOTION_PROPS.has(key)) domProps[key] = value
          }
          if (createElement) return createElement(tag, domProps)
          return { type: tag, props: domProps }
        }
      }
    }
  )
  return {
    AnimatePresence: ({ children }) => children,
    MotionConfig: ({ children }) => children,
    motion,
    useReducedMotion: () => false,
    useIsPresent: () => true,
    useMotionValue: (initial) => {
      let current = initial
      const listeners = new Set()
      return {
        get: () => current,
        set: (next) => {
          current = next
          for (const fn of listeners) fn(current)
        },
        jump: (next) => {
          current = next
          for (const fn of listeners) fn(current)
        },
        stop: () => {},
        on: (_event, fn) => {
          listeners.add(fn)
          return () => listeners.delete(fn)
        }
      }
    },
    useTransform: (source, fn) => ({
      get: () => fn(source?.get?.() ?? 0),
      set: () => {},
      jump: () => {},
      stop: () => {},
      on: () => () => {}
    }),
    animate: (_val, target, options) => {
      _val?.jump?.(target)
      options?.onComplete?.()
      return { stop: () => {} }
    }
  }
}

// Most component tests inject IPC stubs. Keep diagnostics observable without a live Tauri runtime.
export function runInNewContext(code, context = {}, options) {
  const original = context.require
  const diagnostics = []
  const reportCaughtError = (operation, cause) => diagnostics.push({ operation, cause })
  return run(
    code,
    {
      ...context,
      diagnosticErrors: diagnostics,
      require(name) {
        if (name === 'motion/react') {
          let injected
          try {
            injected = original?.(name)
          } catch {
            // Strict loaders may reject motion/react when tests don't explicitly stub it.
          }
          let reactMod
          try {
            reactMod = original?.('react')
          } catch {
            // Optional when running pure JSX object stubs.
          }
          return { ...createMotionReactStub(reactMod), ...injected }
        }
        if (name === '@/motion') {
          let injected
          try {
            injected = original?.(name)
          } catch {
            // Strict loaders may reject @/motion when tests don't explicitly stub it.
          }
          return { ...defaultMotionModule, ...injected }
        }
        if (name !== '@/lib/diagnostics' && name !== '@app/plugin-sdk') return original?.(name)
        let injected
        try {
          injected = original?.(name)
        } catch {
          // A strict loader may reject dependencies not explicitly stubbed in the test.
        }
        return { reportCaughtError, ...injected }
      }
    },
    options
  )
}
