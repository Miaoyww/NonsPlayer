import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import ts from 'typescript'
import { createJsdomEnv } from './helpers/jsdom-env.mjs'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'

function transpile(relativePath) {
  return ts.transpileModule(readFileSync(new URL(relativePath, import.meta.url), 'utf8'), {
    compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX }
  }).outputText
}

function loadTokens(env) {
  const exports = {}
  runInNewContext(transpile('../src/motion/tokens.ts'), {
    exports,
    document: env?.document,
    window: env?.window
  })
  return exports
}

function dampingRatio(spring) {
  return spring.damping / (2 * Math.sqrt(spring.stiffness * spring.mass))
}

test('resolveMotionTokens scales durations and preserves spring damping ratio across slow/medium/fast', () => {
  const tokens = loadTokens()
  const slow = tokens.resolveMotionTokens('full', 'slow')
  const medium = tokens.resolveMotionTokens('full', 'medium')
  const fast = tokens.resolveMotionTokens('full', 'fast')

  assert.equal(medium.pushMs, tokens.MOTION_MATRIX.full.pushMs)
  assert.equal(medium.sheetMs, tokens.MOTION_MATRIX.full.sheetMs)
  assert.ok(slow.pushMs > medium.pushMs)
  assert.ok(medium.pushMs > fast.pushMs)
  assert.equal(slow.pushMs, Math.round(medium.pushMs * tokens.MOTION_SPEED_SCALE.slow))
  assert.equal(fast.pushMs, Math.round(medium.pushMs * tokens.MOTION_SPEED_SCALE.fast))

  const baseZeta = dampingRatio(medium.sheetSpring)
  assert.ok(Math.abs(dampingRatio(slow.sheetSpring) - baseZeta) < 5e-3)
  assert.ok(Math.abs(dampingRatio(fast.sheetSpring) - baseZeta) < 5e-3)
  assert.ok(slow.sheetSpring.stiffness < medium.sheetSpring.stiffness)
  assert.ok(fast.sheetSpring.stiffness > medium.sheetSpring.stiffness)
  assert.equal(slow.sheetSpring.mass, medium.sheetSpring.mass)
  assert.equal(fast.sheetSpring.mass, medium.sheetSpring.mass)

  const lowFast = tokens.resolveMotionTokens('low', 'fast')
  assert.equal(lowFast.sheetSpring.type, 'tween')
  assert.ok(lowFast.sheetSpring.duration < tokens.MOTION_MATRIX.low.sheetSpring.duration)
})

test('resolveMotionTokens keeps durations at zero when mode is off regardless of speed', () => {
  const tokens = loadTokens()
  for (const speed of ['slow', 'medium', 'fast']) {
    const resolved = tokens.resolveMotionTokens('off', speed)
    assert.equal(resolved.fastMs, 0)
    assert.equal(resolved.pushMs, 0)
    assert.equal(resolved.sheetMs, 0)
    assert.equal(resolved.sheetSpring.duration, 0)
    assert.deepEqual({ ...tokens.pagePushTransition('off', false, speed) }, { duration: 0 })
  }
})

test('applyMotionTokensToRoot syncs speed dataset, speed scale, and scaled CSS duration variables', () => {
  const env = createJsdomEnv('<div id="root"></div>')
  try {
    const tokens = loadTokens(env)
    const root = env.document.documentElement

    tokens.applyMotionTokensToRoot('full', 'fast')
    assert.equal(root.dataset.motionSpeed, 'fast')
    assert.equal(root.style.getPropertyValue('--motion-speed-scale'), String(tokens.MOTION_SPEED_SCALE.fast))
    assert.equal(
      root.style.getPropertyValue('--motion-dur-push'),
      `${Math.round(tokens.MOTION_MATRIX.full.pushMs * tokens.MOTION_SPEED_SCALE.fast)}ms`
    )

    tokens.applyMotionTokensToRoot('off', 'slow')
    assert.equal(root.style.getPropertyValue('--motion-speed-scale'), '0')
    assert.equal(root.style.getPropertyValue('--motion-dur-push'), '0ms')
  } finally {
    env.dom.window.close()
  }
})

test('setMotionSpeed persists to localStorage, dispatches change event, and updates root tokens', () => {
  const env = createJsdomEnv('<div id="root"></div>')
  try {
    const tokens = loadTokens(env)
    const policyExports = {}
    const events = []
    env.window.addEventListener(tokens.MOTION_SPEED_EVENT, (e) => events.push(e.detail))

    runInNewContext(transpile('../src/motion/policy.tsx'), {
      exports: policyExports,
      window: env.window,
      document: env.document,
      CustomEvent: env.window.CustomEvent,
      require: (name) => {
        if (name === './tokens') return tokens
        if (name === '@/lib/diagnostics') return { reportCaughtError: () => {} }
        if (name === 'motion/react') return { MotionConfig: 'MotionConfig', useReducedMotion: () => false }
        if (name === 'react') {
          return {
            createContext: (v) => ({ Provider: 'Provider', _default: v }),
            useCallback: (fn) => fn,
            useContext: (ctx) => ctx._default,
            useEffect: () => {},
            useMemo: (fn) => fn(),
            useState: (init) => [typeof init === 'function' ? init() : init, () => {}]
          }
        }
        return {}
      }
    })

    policyExports.setMotionSpeed('slow')
    assert.equal(env.window.localStorage.getItem(tokens.MOTION_SPEED_STORAGE_KEY), 'slow')
    assert.deepEqual(events, ['slow'])
    assert.equal(env.document.documentElement.dataset.motionSpeed, 'slow')
  } finally {
    env.dom.window.close()
  }
})
