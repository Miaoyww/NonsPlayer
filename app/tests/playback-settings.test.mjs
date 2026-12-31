import { errorNoticeModule } from './helpers/error-notice.mjs'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import * as React from 'react'
import * as jsx from 'react/jsx-runtime'
import { createRoot } from 'react-dom/client'
import { JSDOM } from 'jsdom'
import ts from 'typescript'

const useDspOptionsCompiled = ts.transpileModule(
  readFileSync(
    new URL('../src/features/settings/playback/use-dsp-options.ts', import.meta.url),
    'utf8'
  ),
  { compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX } }
).outputText

const compiled = ts.transpileModule(
  readFileSync(new URL('../src/features/settings/pages/playback.tsx', import.meta.url), 'utf8'),
  { compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX } }
).outputText

async function harness({
  platform = 'Windows',
  deviceId = null,
  deviceList = [],
  outputStatus = undefined,
  persist = async () => {}
} = {}) {
  const dom = new JSDOM('<div id="root"></div>')
  const previous = Object.fromEntries(
    ['window', 'document', 'IS_REACT_ACT_ENVIRONMENT'].map((key) => [
      key,
      Object.getOwnPropertyDescriptor(globalThis, key)
    ])
  )
  globalThis.window = dom.window
  globalThis.document = dom.window.document
  globalThis.IS_REACT_ACT_ENVIRONMENT = true
  let state = {
    deviceId,
    outputStatus,
    playbackOptions: {
      fades: false,
      crossfade: false,
      taskbarCover: false,
      autoplay: false,
      exclusiveMode: false
    }
  }
  let musicOptions = { quality: 'exhigh', allowDowngrade: true }
  let dspOptions = {
    enabled: false,
    preampDb: 0,
    bands: [],
    limiterEnabled: true,
    limiterCeilingDb: -0.5,
    loudness: { mode: 'off', targetLufs: -14, preampDb: 0, preventClipping: true }
  }
  const musicUpdates = []
  const doubleClickSettings = { action: 'play', scope: 'single' }
  let devices = deviceList
  const listeners = new Set()
  const calls = []
  const required = []
  const modules = {
    react: React,
    'react/jsx-runtime': jsx,
    '@tauri-apps/api/core': { isTauri: () => true },
    '@/lib/platform': {
      isAndroid: () => platform === 'Android',
      isDesktop: () => platform !== 'Android',
      isWindows: () => platform === 'Windows'
    },
    '@/components/error-notice': errorNoticeModule,
    '@/components/ui/switch': {
      Switch: ({ onCheckedChange, ...props }) =>
        React.createElement('input', {
          ...props,
          type: 'checkbox',
          onChange: (event) => onCheckedChange(event.target.checked)
        })
    },
    '@/components/ui/select': {
      Select: ({ value, items, disabled, onOpenChange, onValueChange, children }) =>
        React.createElement(
          'select',
          {
            value: value ?? '',
            disabled,
            onFocus: () => onOpenChange?.(true),
            onChange: (event) => {
              const selected = event.target.value
              onValueChange(
                items
                  ? items.find((item) => String(item.value ?? '') === selected).value
                  : Number(selected)
              )
            }
          },
          items
            ? items.map((item) =>
                React.createElement(
                  'option',
                  { key: item.value ?? '', value: item.value ?? '' },
                  item.label
                )
              )
            : children
        ),
      SelectContent: ({ children }) => children,
      SelectGroup: ({ children }) => children,
      SelectItem: ({ value, children }) => React.createElement('option', { value }, children),
      SelectTrigger: () => null,
      SelectValue: () => null
    },
    '@/components/ui/toggle-group': {
      ToggleGroup: ({ children }) => React.createElement('div', null, children),
      ToggleGroupItem: ({ value, children }) =>
        React.createElement('button', { type: 'button', 'data-value': value }, children)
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
    '@/features/playback/now-playing/music-options': {
      qualities: [
        { value: 'standard', label: '标准' },
        { value: 'higher', label: '较高' },
        { value: 'exhigh', label: '极高' },
        { value: 'lossless', label: '无损' },
        { value: 'hires', label: 'Hi-Res' }
      ],
      useMusicOptions: () => ({
        options: musicOptions,
        busy: false,
        update: async (patch) => {
          musicUpdates.push(patch)
          musicOptions = { ...musicOptions, ...patch }
          listeners.forEach((listener) => listener())
          return true
        }
      })
    },
    '@/features/playback/track/use-track-double-click': {
      useTrackDoubleClickSettings: () => [doubleClickSettings, () => {}]
    },
    '@/features/settings/playback/equalizer-presets': {
      normalizeDspOptions: (raw) => raw
    },
    '@/lib/player': {
      usePlayer: () =>
        React.useSyncExternalStore(
          (listener) => {
            listeners.add(listener)
            return () => listeners.delete(listener)
          },
          () => state
        ),
      errorText: (error) => error.message,
      nativeCall: async (command, args) => {
        calls.push([command, args])
        if (command === 'player_devices') return devices
        if (command === 'player_dsp') return dspOptions
        if (command === 'set_player_dsp') {
          await persist(command, args)
          dspOptions = args.options
          return dspOptions
        }
        assert.ok(['player_device', 'set_playback_options'].includes(command), command)
        await persist(command, args)
        state = {
          ...state,
          ...(command === 'player_device'
            ? { deviceId: args.deviceId }
            : { playbackOptions: args.options })
        }
        listeners.forEach((listener) => listener())
      }
    }
  }
  const hookExports = {}
  runInNewContext(useDspOptionsCompiled, {
    exports: hookExports,
    window: dom.window,
    require(name) {
      if (name === './equalizer-presets')
        return modules['@/features/settings/playback/equalizer-presets']
      assert.ok(Object.hasOwn(modules, name), `unexpected hook dependency: ${name}`)
      return modules[name]
    }
  })
  modules['@/features/settings/playback/use-dsp-options'] = hookExports
  const exports = {}
  runInNewContext(compiled, {
    exports,
    navigator: { userAgent: platform },
    require(name) {
      required.push(name)
      assert.ok(Object.hasOwn(modules, name), `unexpected dependency: ${name}`)
      return modules[name]
    }
  })
  const root = createRoot(document.getElementById('root'))
  const card = (title) => document.querySelector(`[data-title="${title}"]`)
  const select = () => card('输出设备').querySelector('select')
  const change = async (element, value) => {
    await React.act(async () => {
      element.value = value
      element.dispatchEvent(new dom.window.Event('change', { bubbles: true }))
    })
  }
  await React.act(async () => root.render(React.createElement(exports.PlaybackPage)))
  return {
    card,
    select,
    change,
    calls,
    musicUpdates,
    required,
    state: () => state,
    setDevices: (value) => {
      devices = value
    },
    input: (label) =>
      [...document.querySelectorAll('label')]
        .find((element) => element.textContent.includes(label))
        .querySelector('input'),
    toggle: (title) => card(title).querySelector('input'),
    async refresh() {
      await React.act(async () => select().focus())
    },
    async dispose() {
      await React.act(async () => root.unmount())
      dom.window.close()
      for (const [key, descriptor] of Object.entries(previous)) {
        if (descriptor) Object.defineProperty(globalThis, key, descriptor)
        else delete globalThis[key]
      }
    }
  }
}

test('quality preference persists the selected streaming quality', async () => {
  const app = await harness()
  try {
    const quality = app.card('音质偏好').querySelector('select')
    assert.equal(quality.value, 'exhigh')
    assert.deepEqual(
      [...quality.options].map((option) => option.value),
      ['standard', 'higher', 'exhigh', 'lossless', 'hires']
    )
    await app.change(quality, 'lossless')
    assert.deepEqual(JSON.parse(JSON.stringify(app.musicUpdates)), [{ quality: 'lossless' }])
  } finally {
    await app.dispose()
  }
})

test('playback settings group controls, song actions and output devices', async () => {
  const app = await harness()
  try {
    const headings = [...document.querySelectorAll('section[aria-labelledby] > h3')].map(
      (heading) => heading.textContent
    )
    assert.deepEqual(headings, ['输出设备', '播放控制', '歌曲操作'])
    const controls = document.getElementById('playback-controls-heading').closest('section')
    assert.ok(controls.querySelector('[data-title="自动播放"]'))
    assert.match(
      controls.querySelector('[data-title="自动播放"]').textContent,
      /进入 Nons 后自动播放当前音乐/
    )
    assert.ok(controls.querySelector('[data-title="音质偏好"]'))
    assert.ok(controls.querySelector('[data-title="播放/暂停渐变"]'))
    const songActions = document.getElementById('playback-song-actions-heading').closest('section')
    assert.ok(songActions.querySelector('[data-title="双击播放行为"]'))
    assert.ok(songActions.querySelector('[data-title="双击播放范围"]'))
    const output = document.getElementById('playback-output-heading').closest('section')
    assert.ok(output.querySelector('[data-title="输出设备"]'))
  } finally {
    await app.dispose()
  }
})

test('startup autoplay is opt-in and saved with playback options', async () => {
  const app = await harness()
  try {
    assert.equal(app.toggle('自动播放').checked, false)
    await React.act(async () => app.toggle('自动播放').click())
    const [, args] = app.calls.find(([command]) => command === 'set_playback_options')
    assert.equal(args.options.autoplay, true)
  } finally {
    await app.dispose()
  }
})

test('playback fades and crossfade wait for persistence and retain the previous setting on failure', async () => {
  let pending
  const app = await harness({
    persist: () =>
      new Promise((resolve, reject) => {
        pending = { resolve, reject }
      })
  })
  try {
    assert.equal(app.toggle('播放/暂停渐变').checked, false)
    assert.equal(app.toggle('交叉淡入淡出').checked, false)
    await React.act(async () => app.toggle('播放/暂停渐变').click())
    assert.equal(app.toggle('播放/暂停渐变').checked, false)
    assert.equal(app.toggle('交叉淡入淡出').disabled, true)
    assert.match(document.querySelector('[role="status"]').textContent, /正在保存/)
    await React.act(async () => pending.resolve())
    assert.equal(app.toggle('播放/暂停渐变').checked, true)
    await React.act(async () => app.toggle('交叉淡入淡出').click())
    await React.act(async () => pending.reject(Error('无法保存设置')))
    assert.equal(app.toggle('交叉淡入淡出').checked, false)
    assert.match(document.querySelector('[role="alert"]').textContent, /无法保存设置/)
    await React.act(async () => app.toggle('交叉淡入淡出').click())
    await React.act(async () => pending.resolve())
    assert.equal(app.toggle('交叉淡入淡出').checked, true)
    assert.equal(app.toggle('播放/暂停渐变').checked, true)
    assert.equal(app.card('交叉淡入淡出').querySelector('select'), null)
    assert.deepEqual(JSON.parse(JSON.stringify(app.calls.at(-1))), [
      'set_playback_options',
      {
        options: {
          fades: true,
          crossfade: true,
          taskbarCover: false,
          autoplay: false,
          exclusiveMode: false
        }
      }
    ])
  } finally {
    await app.dispose()
  }
})

for (const platform of ['Windows', 'Macintosh', 'Linux'])
  test(`native output devices use opaque IDs and preserve transitions on ${platform}`, async () => {
    const devices = [
      { id: '{0.0.0.00000000}.{6f6b2f86-01}', name: 'USB Audio' },
      { id: '{0.0.0.00000000}.{6f6b2f86-02}', name: 'USB Audio' }
    ]
    let pending
    const app = await harness({
      platform,
      deviceId: devices[0].id,
      deviceList: devices,
      persist: () =>
        new Promise((resolve, reject) => {
          pending = { resolve, reject }
        })
    })
    try {
      assert.equal(app.card('播放引擎'), null)
      assert.equal(app.card('无缝播放（Gapless）'), null)
      assert.equal(app.select().disabled, false)
      assert.equal(app.toggle('播放/暂停渐变').disabled, false)
      assert.equal(app.toggle('交叉淡入淡出').disabled, false)
      assert.deepEqual(app.calls, [
        ['player_dsp', undefined],
        ['player_devices', undefined]
      ])
      assert.deepEqual(
        [...app.select().options].map((option) => [option.value, option.textContent]),
        [['', '跟随系统默认'], ...devices.map(({ id, name }) => [id, name])]
      )
      assert.equal(
        Boolean(app.card('输出设备').querySelector('button')),
        false,
        'native output must not offer the browser device chooser'
      )
      await app.change(app.select(), devices[1].id)
      assert.equal(app.select().disabled, true)
      assert.equal(app.state().deviceId, devices[0].id)
      assert.equal(app.calls.at(-1)[0], 'player_device')
      assert.equal(app.calls.at(-1)[1].deviceId, devices[1].id)
      await React.act(async () => pending.resolve())
      assert.equal(app.select().value, devices[1].id)
      await app.change(app.select(), '')
      assert.equal(app.calls.at(-1)[1].deviceId, null)
      await React.act(async () => pending.reject(Error('设备切换失败')))
      assert.equal(app.select().value, devices[1].id)
      assert.equal(app.select().disabled, false)
      assert.match(document.querySelector('[role="alert"]').textContent, /设备切换失败/)
      await app.change(app.select(), '')
      await React.act(async () => pending.resolve())
      assert.equal(app.state().deviceId, null)
      assert.equal(app.select().value, '')
      const connected = { id: 'native:hotplug:3', name: 'HDMI Audio' }
      app.setDevices([...devices, connected])
      await app.refresh()
      assert.equal(app.calls.at(-1)[0], 'player_devices')
      assert.equal(app.select().options.length, 4)
      assert.equal(app.select().options[3].value, connected.id)
      assert.equal(app.required.includes('@/features/playback/audio/audio-output'), false)
    } finally {
      await app.dispose()
    }
  })

test('loudness normalization mode loads and persists across selections', async () => {
  const app = await harness()
  try {
    const loudness = app.card('响度均衡').querySelector('select')
    assert.equal(loudness.value, 'off')
    assert.deepEqual(
      [...loudness.options].map((option) => [option.value, option.textContent]),
      [
        ['off', '关闭'],
        ['track', '单曲'],
        ['album', '专辑']
      ]
    )
    await app.change(loudness, 'track')
    assert.equal(loudness.value, 'track')
    assert.deepEqual(JSON.parse(JSON.stringify(app.calls.at(-1))), [
      'set_player_dsp',
      {
        options: {
          enabled: false,
          preampDb: 0,
          bands: [],
          limiterEnabled: true,
          limiterCeilingDb: -0.5,
          loudness: { mode: 'track', targetLufs: -14, preampDb: 0, preventClipping: true }
        }
      }
    ])
    await app.change(loudness, 'album')
    assert.equal(loudness.value, 'album')
    assert.deepEqual(JSON.parse(JSON.stringify(app.calls.at(-1))), [
      'set_player_dsp',
      {
        options: {
          enabled: false,
          preampDb: 0,
          bands: [],
          limiterEnabled: true,
          limiterCeilingDb: -0.5,
          loudness: { mode: 'album', targetLufs: -14, preampDb: 0, preventClipping: true }
        }
      }
    ])
  } finally {
    await app.dispose()
  }
})

test('WASAPI exclusive mode is Windows-only, persists toggle and displays active status', async () => {
  const win = await harness({
    platform: 'Windows',
    outputStatus: {
      mode: 'wasapiExclusive',
      sampleRate: 96000,
      channels: 2,
      bitDepth: 24,
      sampleFormat: '24-bit',
      fallbackReason: null,
      fallbackSeq: 0
    }
  })
  try {
    assert.ok(win.card('WASAPI 独占模式'))
    assert.equal(win.toggle('WASAPI 独占模式').checked, false)
    assert.match(document.body.textContent, /当前输出：WASAPI 独占 · 96 kHz \/ 24-bit/)
    await React.act(async () => win.toggle('WASAPI 独占模式').click())
    const [, args] = win.calls.find(([command]) => command === 'set_playback_options')
    assert.equal(args.options.exclusiveMode, true)
  } finally {
    await win.dispose()
  }

  const mac = await harness({ platform: 'Macintosh' })
  try {
    assert.equal(mac.card('WASAPI 独占模式'), null)
  } finally {
    await mac.dispose()
  }
})

test('Android follows the system output without device selection', async () => {
  const app = await harness({ platform: 'Android', deviceId: null, deviceList: [] })
  try {
    assert.equal(app.card('输出设备'), null)
    assert.equal(
      app.calls.some(([command]) => command === 'player_devices' || command === 'player_device'),
      false
    )
    assert.equal(app.toggle('播放/暂停渐变').disabled, false)
    assert.equal(app.toggle('交叉淡入淡出').disabled, false)
    assert.equal(app.required.includes('@/features/playback/audio/audio-output'), false)
  } finally {
    await app.dispose()
  }
})
