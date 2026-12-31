import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import * as React from 'react'
import { createRoot } from 'react-dom/client'
import * as jsx from 'react/jsx-runtime'
import ts from 'typescript'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import { createJsdomEnv } from './helpers/jsdom-env.mjs'

function transpile(relativePath) {
  return ts.transpileModule(readFileSync(new URL(relativePath, import.meta.url), 'utf8'), {
    compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX }
  }).outputText
}

const presetsCode = transpile('../src/features/settings/playback/equalizer-presets.ts')
const settingsCode = transpile('../src/features/settings/playback/equalizer-settings.tsx')

function loadPresets() {
  const exports = {}
  runInNewContext(presetsCode, {
    exports,
    require(name) {
      throw new Error(`unexpected dependency in equalizer-presets: ${name}`)
    }
  })
  return exports
}

const presets = loadPresets()

const toPlain = (value) => JSON.parse(JSON.stringify(value))

test('provides all 10 expected presets in order', () => {
  assert.deepEqual(toPlain(presets.EQ_PRESETS.map((preset) => preset.label)), [
    '原声',
    '流行',
    '摇滚',
    '爵士',
    '古典',
    '电子',
    '人声',
    '低音增强',
    '高音增强',
    '自定义'
  ])
  for (const preset of presets.EQ_PRESETS) {
    if (preset.id === 'custom') assert.equal(preset.gains, null)
    else assert.equal(preset.gains.length, presets.EQ_BAND_FREQS_HZ.length)
  }
})

test('round-trips 10-band graphic EQ gains and detects presets', () => {
  const rock = presets.presetGains('rock')
  const bands = presets.buildGraphicEq10Bands(rock)
  assert.equal(bands.length, 10)
  assert.deepEqual(toPlain(bands[0]), {
    enabled: true,
    kind: 'peak',
    freqHz: 31.5,
    q: presets.EQ_DEFAULT_Q,
    gainDb: 4.5
  })
  assert.deepEqual(toPlain(presets.extractGraphicEq10Gains(bands)), [...rock])
  assert.equal(presets.hasNonGraphicEqBands(bands), false)
  assert.equal(presets.detectEqPreset(rock), 'rock')
  assert.equal(presets.detectEqPreset(presets.presetGains('flat')), 'flat')
  assert.equal(presets.detectEqPreset([1, 2, 0, 0, 0, 0, 0, 0, 0, 0]), 'custom')
})

test('detects non-graphic parametric EQ band layouts', () => {
  assert.equal(presets.hasNonGraphicEqBands([]), false)
  const bands = presets.buildGraphicEq10Bands(presets.presetGains('flat'))
  assert.equal(
    presets.hasNonGraphicEqBands([{ ...bands[0], kind: 'lowShelf' }, ...bands.slice(1)]),
    true
  )
  assert.equal(presets.hasNonGraphicEqBands(bands.slice(0, 5)), true)
  assert.equal(presets.hasNonGraphicEqBands([{ ...bands[0], gainDb: 18 }, ...bands.slice(1)]), true)
})

test('parses, clamps, and formats custom EQ profiles safely', () => {
  assert.deepEqual(toPlain(presets.parseCustomEqProfile(null)), {
    gains: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    preampDb: 0
  })
  assert.deepEqual(toPlain(presets.parseCustomEqProfile('invalid-json')), {
    gains: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    preampDb: 0
  })
  const encoded = presets.serializeCustomEqProfile({
    gains: [20, -20, 1.3, 0, 0, 0, 0, 0, 0, 0],
    preampDb: 15
  })
  assert.deepEqual(toPlain(presets.parseCustomEqProfile(encoded)), {
    gains: [12, -12, 1.5, 0, 0, 0, 0, 0, 0, 0],
    preampDb: 12
  })
  assert.equal(presets.formatDb(0), '0.0 dB')
  assert.equal(presets.formatDb(-0.001), '0.0 dB')
  assert.equal(presets.formatDb(3), '+3.0 dB')
  assert.equal(presets.formatDb(-2.5), '-2.5 dB')
  assert.equal(presets.formatCompactDb(0), '0')
  assert.equal(presets.formatCompactDb(4), '+4')
  assert.equal(presets.formatCompactDb(-1.5), '-1.5')
  assert.deepEqual(
    toPlain(
      presets.normalizeDspOptions({
        enabled: true,
        preampDb: null,
        limiterCeilingDb: null
      })
    ),
    {
      enabled: true,
      preampDb: 0,
      bands: [],
      limiterEnabled: true,
      limiterCeilingDb: -0.5,
      loudness: {
        mode: 'off',
        targetLufs: -14,
        preampDb: 0,
        preventClipping: true
      }
    }
  )
})

test('EqualizerSettings applies presets, saves custom profile, and toggles limiter', async () => {
  const env = createJsdomEnv()
  const store = new Map()
  const storeListeners = new Set()
  const changes = []
  let options = {
    enabled: false,
    preampDb: 0,
    bands: [],
    limiterEnabled: true,
    limiterCeilingDb: -0.5,
    loudness: { mode: 'off', targetLufs: -14, preampDb: 0, preventClipping: true }
  }
  const modules = {
    react: React,
    'react/jsx-runtime': jsx,
    'lucide-react': { RotateCcw: () => null },
    '@/components/ui/button': {
      Button: ({ variant: _v, size: _s, ...props }) =>
        React.createElement('button', { type: 'button', ...props })
    },
    '@/components/ui/switch': {
      Switch: ({ onCheckedChange, checked, ...props }) =>
        React.createElement('input', {
          ...props,
          type: 'checkbox',
          checked,
          onChange: (event) => onCheckedChange(event.target.checked)
        })
    },
    '@/components/ui/select': {
      Select: ({ value, items, disabled, onValueChange, children }) =>
        React.createElement(
          'select',
          {
            value: value ?? '',
            disabled,
            onChange: (event) => onValueChange(event.target.value)
          },
          items
            ? items.map((item) =>
                React.createElement('option', { key: item.value, value: item.value }, item.label)
              )
            : children
        ),
      SelectContent: ({ children }) => children,
      SelectGroup: ({ children }) => children,
      SelectItem: ({ value, children }) => React.createElement('option', { value }, children),
      SelectTrigger: () => null,
      SelectValue: () => null
    },
    '@/components/ui/slider': {
      Slider: ({
        value,
        min,
        max,
        step,
        disabled,
        onValueChange,
        onValueCommitted,
        'aria-label': ariaLabel
      }) =>
        React.createElement('input', {
          type: 'range',
          'aria-label': ariaLabel,
          min,
          max,
          step,
          disabled,
          value,
          onInput: (event) => {
            const next = Number(event.currentTarget.value)
            onValueChange?.(next)
            onValueCommitted?.(next)
          },
          onChange: (event) => {
            const next = Number(event.currentTarget.value)
            onValueChange?.(next)
            onValueCommitted?.(next)
          }
        })
    },
    '@/features/settings/shell/settings-card': {
      SettingsCard: ({ title, description, children }) =>
        React.createElement(
          'section',
          { 'data-title': title },
          React.createElement('p', {}, description),
          children
        )
    },
    '@/lib/diagnostics': { reportCaughtError: () => {} },
    '@/lib/settings-store': {
      useSetting: (key) =>
        React.useSyncExternalStore(
          (listener) => {
            storeListeners.add(listener)
            return () => storeListeners.delete(listener)
          },
          () => store.get(key) ?? null
        ),
      setSetting: async (key, value) => {
        store.set(key, value)
        for (const listener of storeListeners) listener()
      }
    },
    './equalizer-presets': presets
  }
  const exports = {}
  runInNewContext(settingsCode, {
    exports,
    window: env.dom.window,
    require(name) {
      assert.ok(Object.hasOwn(modules, name), `unexpected dependency: ${name}`)
      return modules[name]
    }
  })

  const bypassCalls = []
  const root = createRoot(env.document.getElementById('root'))
  const render = async () => {
    await React.act(async () =>
      root.render(
        React.createElement(exports.EqualizerSettings, {
          options,
          onChange: (next, commit) => {
            changes.push({ next, commit })
            options = next
          },
          onBypassChange: (bypass) => {
            bypassCalls.push(bypass)
          }
        })
      )
    )
  }

  try {
    await render()
    const enableSwitch = env.document.querySelector('input[aria-label="启用均衡器"]')
    const bypassButton = env.document.querySelector('button[aria-label="按住原声"]')
    assert.equal(enableSwitch.checked, false)
    assert.equal(env.document.querySelector('select').disabled, true)
    assert.equal(bypassButton.disabled, true)

    await React.act(async () => enableSwitch.click())
    await render()
    assert.equal(options.enabled, true)
    assert.equal(options.bands.length, 10)
    assert.equal(bypassButton.disabled, false)

    // Hold-to-bypass toggles temporarily without changing saved options.enabled
    await React.act(async () => {
      bypassButton.dispatchEvent(
        new env.dom.window.MouseEvent('pointerdown', { bubbles: true, button: 0 })
      )
    })
    assert.equal(bypassButton.getAttribute('aria-pressed'), 'true')
    assert.equal(options.enabled, true)
    await React.act(async () => {
      bypassButton.dispatchEvent(
        new env.dom.window.MouseEvent('pointerup', { bubbles: true, button: 0 })
      )
    })
    assert.equal(bypassButton.getAttribute('aria-pressed'), 'false')
    await React.act(async () => {
      bypassButton.dispatchEvent(
        new env.dom.window.KeyboardEvent('keydown', { key: ' ', bubbles: true })
      )
    })
    assert.equal(bypassButton.getAttribute('aria-pressed'), 'true')
    await React.act(async () => {
      env.dom.window.dispatchEvent(new env.dom.window.Event('blur'))
    })
    assert.equal(bypassButton.getAttribute('aria-pressed'), 'false')
    assert.deepEqual(bypassCalls, [true, false, true, false])

    const presetSelect = env.document.querySelector('select')
    await React.act(async () => {
      presetSelect.value = 'bassBoost'
      presetSelect.dispatchEvent(new env.dom.window.Event('change', { bubbles: true }))
    })
    await render()
    assert.equal(presetSelect.value, 'bassBoost')
    assert.equal(options.bands[0].gainDb, 6)

    const bandSlider = env.document.querySelector('input[aria-label="31.5 Hz 增益"]')
    await React.act(async () => {
      const setter = Object.getOwnPropertyDescriptor(
        env.dom.window.HTMLInputElement.prototype,
        'value'
      ).set
      setter.call(bandSlider, '3.5')
      bandSlider.dispatchEvent(new env.dom.window.Event('input', { bubbles: true }))
    })
    await render()
    assert.equal(options.bands[0].gainDb, 3.5)
    assert.equal(presetSelect.value, 'custom')
    assert.ok(store.has(presets.EQ_CUSTOM_SETTING_KEY))

    const preampSlider = env.document.querySelector('input[aria-label="前置增益"]')
    await React.act(async () => {
      const setter = Object.getOwnPropertyDescriptor(
        env.dom.window.HTMLInputElement.prototype,
        'value'
      ).set
      setter.call(preampSlider, '-3')
      preampSlider.dispatchEvent(new env.dom.window.Event('input', { bubbles: true }))
    })
    await render()
    assert.equal(options.preampDb, -3)

    // Switch to rock and back to custom to confirm custom profile restores
    await React.act(async () => {
      presetSelect.value = 'rock'
      presetSelect.dispatchEvent(new env.dom.window.Event('change', { bubbles: true }))
    })
    await render()
    assert.equal(options.bands[0].gainDb, 4.5)
    await React.act(async () => {
      presetSelect.value = 'custom'
      presetSelect.dispatchEvent(new env.dom.window.Event('change', { bubbles: true }))
    })
    await render()
    assert.equal(options.bands[0].gainDb, 3.5)
    assert.equal(options.preampDb, -3)

    const limiterSwitch = env.document.querySelector('input[aria-label="峰值限制器"]')
    await React.act(async () => limiterSwitch.click())
    await render()
    assert.equal(options.limiterEnabled, false)
    assert.equal(env.document.querySelector('input[aria-label="限制器上限"]').disabled, true)

    const resetButton = env.document.querySelector('button[aria-label="重置均衡器"]')
    await React.act(async () => resetButton.click())
    await render()
    assert.equal(options.preampDb, 0)
    assert.equal(presetSelect.value, 'flat')
    assert.ok(options.bands.every((band) => band.gainDb === 0))
  } finally {
    await React.act(async () => root.unmount())
    env.dom.window.close()
  }
})
