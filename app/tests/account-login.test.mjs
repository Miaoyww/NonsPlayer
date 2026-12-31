import { errorNoticeModule } from './helpers/error-notice.mjs'
import { sourceCapabilities } from './helpers/source-capabilities.mjs'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import React, { act } from 'react'
import { createRoot } from 'react-dom/client'
import * as jsx from 'react/jsx-runtime'
import { JSDOM } from 'jsdom'
import ts from 'typescript'

function load(file, modules, extra = {}) {
  const exports = {}
  runInNewContext(
    ts.transpileModule(readFileSync(new URL(file, import.meta.url), 'utf8'), {
      compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX }
    }).outputText,
    {
      exports,
      require: (name) => (name === '@/components/error-notice' ? errorNoticeModule : modules[name]),
      ...extra
    }
  )
  return exports
}

async function withDom(run) {
  const dom = new JSDOM('<div id="root"></div>')
  const previous = {
    window: globalThis.window,
    document: globalThis.document,
    act: globalThis.IS_REACT_ACT_ENVIRONMENT
  }
  globalThis.window = dom.window
  globalThis.document = dom.window.document
  globalThis.IS_REACT_ACT_ENVIRONMENT = true
  const root = createRoot(document.getElementById('root'))
  try {
    await run(root, dom)
  } finally {
    await act(async () => root.unmount())
    dom.window.close()
    globalThis.window = previous.window
    globalThis.document = previous.document
    globalThis.IS_REACT_ACT_ENVIRONMENT = previous.act
  }
}

const wrapper = ({ children }) => React.createElement('div', {}, children)
const button = ({ children, variant, size, ...props }) =>
  React.createElement('button', props, children)
const base = {
  '@/features/music/source-capabilities': sourceCapabilities,
  '@/features/music/source-preferences': {
    sourcePreferences: { beginIntent: async () => 1, use: async () => {} }
  },
  '@/features/music/use-music-sources': {
    useMusicSources: () => ({ preferences: { current: 'other' }, error: '', refresh() {} })
  },
  '@/features/music/source-label': { sourceLabel: String },
  '@/lib/utils': { cn: (...values) => values.filter(Boolean).join(' ') },
  '@/components/ui/dialog': {
    Dialog: ({ open, children }) =>
      open ? React.createElement('div', { role: 'dialog' }, children) : null,
    DialogClose: ({ render, children }) =>
      render
        ? React.cloneElement(render, {}, children)
        : React.createElement('button', {}, children),
    DialogContent: wrapper,
    DialogHeader: wrapper,
    DialogTitle: wrapper,
    DialogDescription: wrapper
  },
  './nons-account-section': { NonsAccountSection: () => null },
  './listening-history-section': { ListeningHistorySection: () => null },
  react: React,
  'react/jsx-runtime': jsx,
  '@tauri-apps/api/core': { isTauri: () => true },
  'lucide-react': Object.fromEntries(
    [
      'Check',
      'ChevronRight',
      'QrCode',
      'RefreshCw',
      'Settings2',
      'UserPlus',
      'LogOut',
      'PowerOff',
      'ArrowRight',
      'X'
    ].map((name) => [name, () => null])
  ),
  '@/components/music/action-button': { ActionButton: button },
  '@/components/ui/spinner': { Spinner: () => null },
  '@/components/music/music-page': {
    MusicPage: wrapper,
    MusicPageHeader: ({ title, children }) => React.createElement('header', {}, title, children)
  },
  './account-avatar': {
    AccountAvatar: ({ avatar }) => React.createElement('img', { src: avatar || undefined, alt: '' })
  },
  '@/features/settings/adapters/adapter-settings-page': {
    AdapterSettingsPage: ({ source, name, definition, embedded }) =>
      React.createElement(
        'section',
        { 'aria-label': `${name}设置`, 'data-embedded': String(!!embedded) },
        definition.fields.map((field) =>
          React.createElement('p', { key: field.key }, `${source}:${field.title}`)
        )
      )
  },
  '@/lib/player': { errorText: String }
}

test('aggregate login switches adapters, discards old QR and poll responses, and preserves disabled cards', async () => {
  await withDom(async (root, dom) => {
    const adapters = ['netease', 'other', 'disabled'].map((source) => ({
      descriptor: { source, displayName: source, capabilities: ['account', 'userLibrary'] },
      enabled: source !== 'disabled',
      current: null
    }))
    const requests = []
    let refreshes = 0
    const timers = new Map()
    let timerId = 0
    const Page = load(
      '../src/features/account/account-login-page.tsx',
      {
        ...base,
        './use-account-adapters': {
          useAccountAdapters: () => ({
            adapters,
            loading: false,
            error: '',
            refresh: () => refreshes++
          })
        },
        '@/features/workspace/music-navigation': {
          useMusicNavigation: () => ({ page: { view: 'library', query: '' }, navigate() {} })
        },
        '@/features/music/client': {
          musicClient: {
            cancelLogin: async () => {},
            account: (source, request) =>
              new Promise((resolve) => requests.push({ source, request, resolve }))
          }
        }
      },
      {
        setTimeout: (callback) => {
          const id = ++timerId
          timers.set(id, callback)
          return id
        },
        clearTimeout: (id) => timers.delete(id)
      }
    ).default
    const openSource = (source) =>
      act(async () => {
        const card = document.querySelector(`article[aria-label="${source}"]`)
        const manage = [...card.querySelectorAll('button')].find((item) =>
          /登录|管理|连接/.test(item.textContent)
        )
        manage.dispatchEvent(new dom.window.MouseEvent('click', { bubbles: true }))
      })
    await act(async () => root.render(React.createElement(Page)))
    assert.equal(requests.length, 0, 'loading the account page must not auto-start login')
    await openSource('netease')
    assert.equal(requests[0].source, 'netease')
    await openSource('other')
    assert.equal(requests[1].source, 'other')
    await act(async () =>
      requests[0].resolve({
        type: 'challenge',
        data: { key: 'old', image: 'data:image/png;base64,b2xk' }
      })
    )
    assert.equal(document.querySelector('[alt="netease登录二维码"]'), null)
    await act(async () =>
      requests[1].resolve({
        type: 'challenge',
        data: { key: 'other', image: 'data:image/png;base64,bmV3' }
      })
    )
    assert.ok(document.querySelector('[alt="other登录二维码"]'))
    await act(async () => {
      const [id, poll] = [...timers.entries()][0]
      timers.delete(id)
      void poll()
    })
    assert.equal(requests[2].request.key, 'other')
    await openSource('disabled')
    assert.equal(requests.length, 3)
    assert.equal(timers.size, 0)
    await act(async () =>
      requests[2].resolve({ type: 'progress', data: { code: 803, message: 'success' } })
    )
    assert.equal(refreshes, 0, 'unmounted source may not publish login completion')
    assert.match(document.body.textContent, /此适配器已停用/)
    await openSource('netease')
    assert.equal(requests[3].source, 'netease')
  })
})

test('logged-in platform shows logout directly on the card and does not start another login', async () => {
  await withDom(async (root) => {
    const requests = []
    let refreshed = 0
    const adapters = [
      {
        descriptor: {
          source: 'other',
          displayName: 'Other',
          capabilities: ['account', 'userLibrary']
        },
        enabled: true,
        current: { reference: { source: 'other', id: 'opaque' }, displayName: 'User' }
      }
    ]
    const Page = load(
      '../src/features/account/account-login-page.tsx',
      {
        ...base,
        './use-account-adapters': {
          useAccountAdapters: () => ({
            adapters,
            loading: false,
            error: '',
            refresh: () => refreshed++
          })
        },
        '@/features/workspace/music-navigation': {
          useMusicNavigation: () => ({ page: { view: 'accounts', query: 'other' }, navigate() {} })
        },
        '@/features/music/client': {
          musicClient: {
            cancelLogin: async () => {},
            account: async (source, request) => {
              requests.push({ source, request })
              if (request.operation === 'logout')
                return {
                  type: 'logout',
                  data: { localCleared: true, localError: null, remoteError: null }
                }
              return {
                type: 'challenge',
                data: { key: 'new', image: 'data:image/png;base64,bmV3' }
              }
            }
          }
        }
      },
      { setTimeout, clearTimeout }
    ).default
    await act(async () => root.render(React.createElement(Page)))
    assert.equal(requests.length, 0)
    const buttons = [
      ...document.querySelector('article[aria-label="Other"]').querySelectorAll('button')
    ]
    assert.equal(
      buttons.some((item) => /登录|管理/.test(item.textContent)),
      false
    )
    const logout = buttons.find((item) => item.textContent.includes('登出'))
    assert.ok(logout)
    await act(async () => logout.click())
    assert.deepEqual(JSON.parse(JSON.stringify(requests)), [
      { source: 'other', request: { operation: 'logout' } }
    ])
    assert.equal(refreshed, 1)
  })
})

test('logged-in adapter with settings opens the standalone adapter settings page', async () => {
  await withDom(async (root) => {
    let accountCalls = 0
    const navigations = []
    const adapters = [
      {
        descriptor: {
          source: 'subsonic',
          displayName: 'Subsonic',
          capabilities: ['account', 'mediaLibrary']
        },
        settings: {
          version: 1,
          fields: [
            {
              key: 'max-bitrate',
              title: '播放码率',
              description: '选择服务器转码码率。',
              schema: { type: 'string', enum: ['0', '320'] },
              default: '0',
              apply: 'live',
              editor: {
                kind: 'select',
                options: [
                  { label: '原始文件', value: '0' },
                  { label: '320 kbps', value: '320' }
                ]
              }
            }
          ]
        },
        enabled: true,
        current: { reference: { source: 'subsonic', id: 'user' }, displayName: 'User' }
      }
    ]
    const Page = load(
      '../src/features/account/account-login-page.tsx',
      {
        ...base,
        './use-account-adapters': {
          useAccountAdapters: () => ({ adapters, loading: false, error: '', refresh() {} })
        },
        '@/features/workspace/music-navigation': {
          useMusicNavigation: () => ({
            page: { view: 'accounts', query: 'subsonic' },
            navigate: (...args) => navigations.push(args)
          })
        },
        '@/features/music/client': {
          musicClient: {
            cancelLogin: async () => {},
            account: async () => {
              accountCalls++
              return { type: 'challenge', data: { key: 'new', image: '' } }
            }
          }
        }
      },
      { setTimeout, clearTimeout }
    ).default
    await act(async () => root.render(React.createElement(Page)))
    const cardButtons = [
      ...document.querySelector('article[aria-label="Subsonic"]').querySelectorAll('button')
    ]
    assert.ok(cardButtons.some((item) => item.textContent.includes('登出')))
    const settingsButton = cardButtons.find((item) => item.textContent.includes('设置'))
    assert.ok(settingsButton)
    await act(async () => settingsButton.click())
    assert.equal(accountCalls, 0)
    assert.equal(document.querySelector('[role="dialog"]'), null)
    assert.deepEqual(navigations, [['settings', 'adapters/subsonic']])
  })
})

test('login switches source only after success and exposes a persisted-account switch failure', async () => {
  await withDom(async (root) => {
    const timers = new Map()
    let timerId = 0
    let nextIntent = 0
    const switches = []
    const requests = []
    const refresh = () => {}
    const adapter = {
      descriptor: {
        source: 'other',
        displayName: 'Other',
        capabilities: ['account', 'userLibrary']
      },
      enabled: true,
      current: null
    }
    const Page = load(
      '../src/features/account/account-login-page.tsx',
      {
        ...base,
        '@/features/music/source-preferences': {
          sourcePreferences: {
            beginIntent: async () => ++nextIntent,
            use: async (source, intent) => {
              switches.push({ source, intent })
              throw new Error('disk failed')
            }
          }
        },
        './use-account-adapters': {
          useAccountAdapters: () => ({
            adapters: [adapter],
            loading: false,
            error: '',
            refresh
          })
        },
        '@/features/workspace/music-navigation': {
          useMusicNavigation: () => ({ page: { view: 'accounts', query: 'other' }, navigate() {} })
        },
        '@/features/music/client': {
          musicClient: {
            cancelLogin: async () => {},
            account: (source, request) =>
              new Promise((resolve) => requests.push({ source, request, resolve }))
          }
        }
      },
      {
        setTimeout: (callback) => {
          timers.set(++timerId, callback)
          return timerId
        },
        clearTimeout: (id) => timers.delete(id)
      }
    ).default
    await act(async () => root.render(React.createElement(Page)))
    assert.equal(switches.length, 0)
    const login = [
      ...document.querySelector('article[aria-label="Other"]').querySelectorAll('button')
    ].find((item) => item.textContent.includes('登录'))
    await act(async () => login.click())
    assert.equal(switches.length, 0)
    await act(async () =>
      requests[0].resolve({
        type: 'challenge',
        data: { key: 'qr', image: 'data:image/png;base64,dGVzdA==' }
      })
    )
    await act(async () => {
      const [id, poll] = [...timers][0]
      timers.delete(id)
      void poll()
    })
    // Simulate the account-change event arriving before the poll Promise completes.
    adapter.current = { reference: { source: 'other', id: 'listener' }, displayName: 'Listener' }
    await act(async () => root.render(React.createElement(Page)))
    await act(async () =>
      requests[1].resolve({ type: 'progress', data: { code: 803, message: '登录成功' } })
    )
    assert.deepEqual(switches, [{ source: 'other', intent: 1 }])
    assert.match(document.querySelector('[role="alert"]').textContent, /登录成功，切换来源失败/)
    assert.match(document.body.textContent, /当前平台已登录/)
  })
})

test('account avatar uses cached image and forwards the cache fallback handler', async () => {
  let failures = 0
  const Avatar = load('../src/features/account/account-avatar.tsx', {
    react: React,
    'react/jsx-runtime': jsx,
    'lucide-react': { UserRound: () => null },
    '@/lib/utils': { cn: (...values) => values.filter(Boolean).join(' ') },
    '@/components/music/use-cover-source': {
      useCoverImageSource: (avatar) => ({
        source: avatar ? 'data:image/png;base64,Y2FjaGU=' : undefined,
        onError: () => failures++
      })
    }
  }).AccountAvatar
  await withDom(async (root, dom) => {
    await act(async () =>
      root.render(React.createElement(Avatar, { avatar: 'https://example.com/avatar.jpg' }))
    )
    const img = document.querySelector('img')
    assert.ok(img.src.startsWith('data:'))
    await act(async () => img.dispatchEvent(new dom.window.Event('error')))
    assert.equal(failures, 1)
    await act(async () => root.render(React.createElement(Avatar)))
    assert.equal(document.querySelector('img'), null)
  })
})

test('source-only adapter login manages its account without switching personal pages', async () => {
  await withDom(async (root, dom) => {
    let switches = 0,
      intents = 0,
      changes = 0
    const timers = new Map()
    let timerId = 0
    const { AdapterLoginCard } = load(
      '../src/features/account/account-login-page.tsx',
      {
        ...base,
        '@/features/music/source-preferences': {
          sourcePreferences: {
            beginIntent: async () => {
              intents++
              return 1
            },
            use: async () => switches++
          }
        },
        '@/features/music/client': {
          musicClient: {
            account: async (_, request) =>
              request.operation === 'beginLogin'
                ? {
                    type: 'challenge',
                    data: { key: 'qr', image: 'data:image/png;base64,dGVzdA==' }
                  }
                : request.operation === 'logout'
                  ? {
                      type: 'logout',
                      data: { localCleared: true, localError: null, remoteError: null }
                    }
                  : { type: 'progress', data: { code: 803, message: '登录成功' } },
            cancelLogin: async () => {}
          }
        }
      },
      {
        setTimeout: (callback) => {
          timers.set(++timerId, callback)
          return timerId
        },
        clearTimeout: (id) => timers.delete(id)
      }
    )
    const adapter = {
      descriptor: {
        source: 'audio',
        displayName: '音源',
        capabilities: ['account'],
        loginMethods: [{ id: 'qr', label: '扫码' }]
      },
      enabled: true,
      current: null
    }
    const onChanged = () => changes++
    await act(async () =>
      root.render(React.createElement(AdapterLoginCard, { adapter, onChanged }))
    )
    assert.equal(timers.size, 1)
    await act(async () => {
      await [...timers.values()][0]()
    })
    assert.equal(intents, 0)
    assert.equal(switches, 0)
    adapter.current = { reference: { source: 'audio', id: 'user' }, displayName: 'User' }
    await act(async () =>
      root.render(React.createElement(AdapterLoginCard, { adapter, onChanged }))
    )
    assert.doesNotMatch(document.body.textContent, /使用此来源/)
    assert.match(document.body.textContent, /当前平台已登录/)
    const logout = [...document.querySelectorAll('button')].find(
      (item) => item.getAttribute('aria-label') === '退出账号'
    )
    assert.ok(logout)
    const changesBeforeLogout = changes
    await act(async () =>
      logout.dispatchEvent(new dom.window.MouseEvent('click', { bubbles: true }))
    )
    assert.equal(changes, changesBeforeLogout + 1)
  })
})

test('expired account opens the re-login flow and labels the source', async () => {
  await withDom(async (root) => {
    const requests = []
    const { AdapterLoginCard } = load('../src/features/account/account-login-page.tsx', {
      ...base,
      '@/components/ui/input': {
        Input: ({ onChange, ...props }) =>
          React.createElement('input', { ...props, onInput: onChange })
      },
      '@/components/ui/select': {
        Select: wrapper,
        SelectContent: wrapper,
        SelectItem: wrapper,
        SelectTrigger: wrapper,
        SelectValue: wrapper
      },
      '@/features/music/client': {
        musicClient: {
          connection: (source, request) => {
            requests.push({ source, request })
            return Promise.resolve({
              type: 'form',
              data: {
                key: 'server',
                title: '连接服务器',
                description: '',
                submitLabel: '连接',
                fields: [
                  {
                    id: 'serverUrl',
                    label: '服务器地址',
                    kind: 'url',
                    required: true,
                    options: []
                  }
                ]
              }
            })
          },
          cancelLogin: async () => {}
        }
      }
    })
    const adapter = {
      descriptor: {
        source: 'jellyfin-emby',
        displayName: 'Jellyfin / Emby',
        capabilities: ['account', 'search'],
        loginMethods: []
      },
      connectionMethods: [{ id: 'password', label: '账号密码' }],
      enabled: true,
      accountExpired: true,
      current: {
        reference: { source: 'jellyfin-emby', id: 'user' },
        displayName: 'User'
      }
    }
    await act(async () =>
      root.render(React.createElement(AdapterLoginCard, { adapter, onChanged() {} }))
    )
    await act(async () => {})
    assert.equal(requests.length, 1)
    assert.equal(requests[0].request.operation, 'begin')
    assert.match(document.body.textContent, /登录已失效，请重新登录/)
    assert.match(document.body.textContent, /连接服务器/)
    assert.doesNotMatch(document.body.textContent, /当前平台已登录/)
  })
})

test('stale form submit restarts the connection session while preserving typed fields', async () => {
  await withDom(async (root, dom) => {
    const requests = []
    let beginCount = 0
    let submitCount = 0
    let changed = 0
    const { AdapterLoginCard } = load('../src/features/account/account-login-page.tsx', {
      ...base,
      '@/components/ui/input': {
        Input: ({ onChange, ...props }) =>
          React.createElement('input', { ...props, onInput: onChange })
      },
      '@/components/ui/select': {
        Select: wrapper,
        SelectContent: wrapper,
        SelectItem: wrapper,
        SelectTrigger: wrapper,
        SelectValue: wrapper
      },
      '@/features/music/client': {
        musicClient: {
          connection: async (source, request) => {
            requests.push({ source, request })
            if (request.operation === 'begin') {
              beginCount++
              return {
                type: 'form',
                data: {
                  key: `server-${beginCount}`,
                  title: '连接服务器',
                  description: '',
                  submitLabel: '连接',
                  fields: [
                    {
                      id: 'serverUrl',
                      label: '服务器地址',
                      kind: 'url',
                      required: true,
                      placeholder: '',
                      options: []
                    }
                  ]
                }
              }
            }
            submitCount++
            if (submitCount === 1) throw { code: 'staleContext', message: 'staleContext' }
            return { type: 'progress', data: { code: 803, message: '连接成功' } }
          },
          cancelLogin: async () => {}
        }
      }
    })
    const adapter = {
      descriptor: {
        source: 'jellyfin-emby',
        displayName: 'Jellyfin / Emby',
        capabilities: ['account', 'mediaLibrary'],
        loginMethods: []
      },
      connectionMethods: [{ id: 'password', label: '账号密码' }],
      enabled: true,
      current: null
    }
    await act(async () =>
      root.render(React.createElement(AdapterLoginCard, { adapter, onChanged: () => changed++ }))
    )
    const input = document.querySelector('input')
    const setValue = Object.getOwnPropertyDescriptor(
      dom.window.HTMLInputElement.prototype,
      'value'
    ).set
    await act(async () => {
      setValue.call(input, 'http://emby.local:8096')
      input.dispatchEvent(new dom.window.Event('input', { bubbles: true }))
    })
    const formElement = document.querySelector('form')
    await act(async () => {
      formElement.dispatchEvent(new dom.window.Event('submit', { bubbles: true, cancelable: true }))
    })
    assert.equal(beginCount, 2)
    assert.equal(document.querySelector('input').value, 'http://emby.local:8096')
    assert.match(document.body.textContent, /连接会话已过期，已重新准备连接/)
    await act(async () => {
      document
        .querySelector('form')
        .dispatchEvent(new dom.window.Event('submit', { bubbles: true, cancelable: true }))
    })
    assert.equal(requests.at(-1).request.key, 'server-2')
    assert.equal(requests.at(-1).request.values.serverUrl, 'http://emby.local:8096')
    assert.equal(changed, 1)
  })
})

test('connection login serializes overlapping begin/cancel calls and ignores method array identity churn', async () => {
  await withDom(async (root) => {
    const events = []
    let resolveFirst
    const { AdapterLoginCard } = load('../src/features/account/account-login-page.tsx', {
      ...base,
      '@/components/ui/input': {
        Input: ({ onChange, ...props }) =>
          React.createElement('input', { ...props, onInput: onChange })
      },
      '@/components/ui/select': {
        Select: wrapper,
        SelectContent: wrapper,
        SelectItem: wrapper,
        SelectTrigger: wrapper,
        SelectValue: wrapper
      },
      '@/features/music/client': {
        musicClient: {
          connection: (source, request) => {
            events.push(`begin:${source}:${request.method}`)
            if (events.length === 1) {
              return new Promise((resolve) => {
                resolveFirst = () =>
                  resolve({
                    type: 'form',
                    data: {
                      key: 'server',
                      title: '连接服务器',
                      description: '',
                      submitLabel: '连接',
                      fields: [
                        {
                          id: 'serverUrl',
                          label: '服务器地址',
                          kind: 'url',
                          required: true,
                          placeholder: '',
                          options: []
                        }
                      ]
                    }
                  })
              })
            }
            return Promise.resolve({
              type: 'form',
              data: {
                key: 'server',
                title: '连接服务器',
                description: '',
                submitLabel: '连接',
                fields: [
                  {
                    id: 'serverUrl',
                    label: '服务器地址',
                    kind: 'url',
                    required: true,
                    placeholder: '',
                    options: []
                  }
                ]
              }
            })
          },
          cancelLogin: async (source, key) => {
            events.push(`cancel:${source}:${key}`)
          }
        }
      }
    })
    const makeAdapter = () => ({
      descriptor: {
        source: 'plex',
        displayName: 'Plex',
        capabilities: ['account', 'mediaLibrary'],
        loginMethods: []
      },
      connectionMethods: [{ id: 'password', label: '账号密码' }],
      enabled: true,
      current: null
    })
    await act(async () =>
      root.render(
        React.createElement(
          React.StrictMode,
          null,
          React.createElement(AdapterLoginCard, { adapter: makeAdapter(), onChanged() {} })
        )
      )
    )
    assert.deepEqual(events, ['begin:plex:password'])
    await act(async () => {
      resolveFirst()
    })
    assert.deepEqual(events, ['begin:plex:password', 'cancel:plex:server', 'begin:plex:password'])
    await act(async () =>
      root.render(
        React.createElement(
          React.StrictMode,
          null,
          React.createElement(AdapterLoginCard, { adapter: makeAdapter(), onChanged() {} })
        )
      )
    )
    assert.deepEqual(events, ['begin:plex:password', 'cancel:plex:server', 'begin:plex:password'])
    assert.match(document.body.textContent, /连接服务器/)
  })
})

test('failed connection begin shows error status without QR fallback copy', async () => {
  await withDom(async (root) => {
    const { AdapterLoginCard } = load('../src/features/account/account-login-page.tsx', {
      ...base,
      '@/features/music/client': {
        musicClient: {
          connection: async () => {
            throw new Error('音乐来源繁忙，请稍后重试')
          },
          cancelLogin: async () => {}
        }
      }
    })
    const adapter = {
      descriptor: {
        source: 'plex',
        displayName: 'Plex',
        capabilities: ['account', 'mediaLibrary'],
        loginMethods: []
      },
      connectionMethods: [{ id: 'password', label: '账号密码' }],
      enabled: true,
      current: null
    }
    await act(async () =>
      root.render(React.createElement(AdapterLoginCard, { adapter, onChanged() {} }))
    )
    assert.match(document.body.textContent, /音乐来源繁忙，请稍后重试/)
    assert.doesNotMatch(document.body.textContent, /生成二维码后扫码登录/)
  })
})

test('explicit source switching works for personal adapters while connection adapters stay separate', async () => {
  await withDom(async (root, dom) => {
    const switches = []
    let refreshed = 0
    let sourceRefreshed = 0
    const adapters = [
      {
        descriptor: {
          source: 'netease',
          displayName: '网易云音乐',
          capabilities: ['account', 'userLibrary']
        },
        enabled: true,
        current: null
      },
      {
        descriptor: {
          source: 'other',
          displayName: '其他平台',
          capabilities: ['account', 'userLibrary']
        },
        enabled: true,
        current: { reference: { source: 'other', id: '1' }, displayName: 'Listener' }
      },
      {
        descriptor: {
          source: 'nas',
          displayName: 'NAS 媒体库',
          capabilities: ['account', 'mediaLibrary']
        },
        connectionMethods: [{ id: 'password', label: '账号密码' }],
        enabled: true,
        current: null
      }
    ]
    const Page = load('../src/features/account/account-login-page.tsx', {
      ...base,
      '@/features/music/source-preferences': {
        sourcePreferences: {
          beginIntent: async () => 7,
          use: async (source, intent) => {
            switches.push({ source, intent })
          }
        }
      },
      '@/features/music/use-music-sources': {
        useMusicSources: () => ({
          preferences: { current: 'other' },
          error: '',
          refresh: () => sourceRefreshed++
        })
      },
      './use-account-adapters': {
        useAccountAdapters: () => ({
          adapters,
          loading: false,
          error: '',
          refresh: () => refreshed++
        })
      },
      '@/features/workspace/music-navigation': {
        useMusicNavigation: () => ({ page: { view: 'accounts', query: '' }, navigate() {} })
      },
      '@/features/music/client': { musicClient: { cancelLogin: async () => {} } }
    }).default

    await act(async () => root.render(React.createElement(Page)))
    const musicSection = document.querySelector('section[aria-label="音乐来源"]')
    const connectionSection = document.querySelector('section[aria-label="其他连接"]')
    assert.ok(musicSection)
    assert.ok(connectionSection)
    assert.ok(musicSection.querySelector('article[aria-label="网易云音乐"]'))
    assert.ok(musicSection.querySelector('article[aria-label="其他平台"]'))
    assert.ok(connectionSection.querySelector('article[aria-label="NAS 媒体库"]'))
    assert.doesNotMatch(connectionSection.textContent, /设为当前来源/)

    const neteaseCard = musicSection.querySelector('article[aria-label="网易云音乐"]')
    const useButton = [...neteaseCard.querySelectorAll('button')].find((item) =>
      item.textContent.includes('设为当前来源')
    )
    assert.ok(useButton)
    await act(async () =>
      useButton.dispatchEvent(new dom.window.MouseEvent('click', { bubbles: true }))
    )
    assert.deepEqual(switches, [{ source: 'netease', intent: 7 }])
    assert.equal(refreshed, 1)
    assert.equal(sourceRefreshed, 1)
  })
})

test('fixed form key awaits cancelLogin before begin across stale retry and remount', async () => {
  await withDom(async (root, dom) => {
    const active = new Set()
    const events = []
    let releaseCancel
    let firstSubmit = true
    let connected = 0
    const makeForm = () => ({
      type: 'form',
      data: {
        key: 'server',
        title: '连接 Jellyfin 服务器',
        description: '',
        submitLabel: '连接',
        fields: [
          {
            id: 'serverUrl',
            label: '服务器地址',
            kind: 'url',
            required: true,
            placeholder: '',
            options: []
          }
        ]
      }
    })
    const { AdapterLoginCard } = load('../src/features/account/account-login-page.tsx', {
      ...base,
      '@/components/ui/input': {
        Input: ({ onChange, ...props }) =>
          React.createElement('input', { ...props, onInput: onChange })
      },
      '@/components/ui/select': {
        Select: wrapper,
        SelectContent: wrapper,
        SelectItem: wrapper,
        SelectTrigger: wrapper,
        SelectValue: wrapper
      },
      '@/features/music/client': {
        musicClient: {
          connection: async (_source, request) => {
            if (request.operation === 'begin') {
              events.push('begin')
              active.add('server')
              return makeForm()
            }
            events.push('submit')
            if (firstSubmit) {
              firstSubmit = false
              active.delete('server')
              throw { code: 'staleContext', message: 'staleContext' }
            }
            if (!active.has('server')) throw { code: 'staleContext', message: 'staleContext' }
            return { type: 'progress', data: { code: 803, message: '连接成功' } }
          },
          cancelLogin: async (_source, key) => {
            events.push('cancel-start')
            if (releaseCancel) {
              const wait = releaseCancel
              releaseCancel = undefined
              await wait
            }
            active.delete(key)
            events.push('cancel-end')
          }
        }
      }
    })
    const adapter = {
      descriptor: {
        source: 'jellyfin',
        displayName: 'Jellyfin',
        capabilities: ['account', 'mediaLibrary'],
        loginMethods: []
      },
      connectionMethods: [{ id: 'password', label: '账号密码' }],
      enabled: true,
      current: null
    }
    const setValue = Object.getOwnPropertyDescriptor(
      dom.window.HTMLInputElement.prototype,
      'value'
    ).set

    await act(async () =>
      root.render(React.createElement(AdapterLoginCard, { adapter, onChanged: () => connected++ }))
    )
    await act(async () => {
      const input = document.querySelector('input')
      setValue.call(input, 'http://nas.local:8096')
      input.dispatchEvent(new dom.window.Event('input', { bubbles: true }))
    })

    let resolveRetryCancel
    releaseCancel = new Promise((resolve) => {
      resolveRetryCancel = resolve
    })
    const submitPromise = act(async () => {
      document
        .querySelector('form')
        .dispatchEvent(new dom.window.Event('submit', { bubbles: true, cancelable: true }))
      await Promise.resolve()
      await Promise.resolve()
    })
    await submitPromise
    assert.deepEqual(events, ['begin', 'submit', 'cancel-start'])
    assert.equal(active.has('server'), false)

    await act(async () => {
      resolveRetryCancel()
      await new Promise((resolve) => setTimeout(resolve, 0))
    })
    assert.deepEqual(events, ['begin', 'submit', 'cancel-start', 'cancel-end', 'begin'])
    assert.equal(active.has('server'), true)

    // Unmount -> immediate remount while a challenge is active must wait for cancelLogin.
    events.length = 0
    let resolveUnmountCancel
    releaseCancel = new Promise((resolve) => {
      resolveUnmountCancel = resolve
    })
    await act(async () => {
      root.render(null)
    })
    await act(async () => {
      root.render(React.createElement(AdapterLoginCard, { adapter, onChanged: () => connected++ }))
    })
    assert.deepEqual(events, ['cancel-start'])

    await act(async () => {
      resolveUnmountCancel()
      await new Promise((resolve) => setTimeout(resolve, 0))
    })
    assert.deepEqual(events, ['cancel-start', 'cancel-end', 'begin'])
    assert.equal(active.has('server'), true)

    await act(async () => {
      const input = document.querySelector('input')
      setValue.call(input, 'http://nas.local:8096')
      input.dispatchEvent(new dom.window.Event('input', { bubbles: true }))
    })
    await act(async () => {
      document
        .querySelector('form')
        .dispatchEvent(new dom.window.Event('submit', { bubbles: true, cancelable: true }))
    })
    assert.equal(connected, 1)
  })
})

test('login card counts down and retries automatically on rateLimited with retryAfterMs', async () => {
  await withDom(async (root) => {
    const adapter = {
      descriptor: { source: 'qqmusic', displayName: 'QQ音乐', capabilities: ['account'] },
      enabled: true,
      current: null
    }
    const timers = new Map()
    let timerId = 0
    let attempts = 0
    const { AdapterLoginCard } = load(
      '../src/features/account/account-login-page.tsx',
      {
        ...base,
        '@/lib/diagnostics': { reportCaughtError: () => {} },
        './use-account-adapters': {
          useAccountAdapters: () => ({
            adapters: [adapter],
            loading: false,
            error: '',
            refresh() {}
          })
        },
        '@/features/workspace/music-navigation': {
          useMusicNavigation: () => ({ page: { view: 'library', query: '' }, navigate() {} })
        },
        '@/features/music/client': {
          musicClient: {
            cancelLogin: async () => {},
            account: async () => {
              attempts += 1
              if (attempts === 1) throw { code: 'rateLimited', retryAfterMs: 1417 }
              return {
                type: 'challenge',
                data: { key: 'qr-ok', image: 'data:image/png;base64,b2s=' }
              }
            }
          }
        }
      },
      {
        setTimeout: (callback, delay) => {
          const id = ++timerId
          timers.set(id, { callback, delay })
          return id
        },
        clearTimeout: (id) => timers.delete(id)
      }
    )

    await act(async () => {
      root.render(React.createElement(AdapterLoginCard, { adapter, onChanged: () => {} }))
      await Promise.resolve()
    })
    assert.equal(attempts, 1)
    assert.match(document.body.textContent, /操作过于频繁，2 秒后自动重试/)

    await act(async () => {
      const [[id, timer]] = [...timers.entries()]
      timers.delete(id)
      assert.equal(timer.delay, 467)
      timer.callback()
      await Promise.resolve()
    })
    assert.equal(attempts, 1)
    assert.match(document.body.textContent, /操作过于频繁，1 秒后自动重试/)

    await act(async () => {
      const [[id, timer]] = [...timers.entries()]
      timers.delete(id)
      assert.equal(timer.delay, 1000)
      timer.callback()
      await Promise.resolve()
    })
    assert.equal(attempts, 2)
    assert.ok(document.querySelector('[alt="QQ音乐登录二维码"]'))
  })
})

test('login card cancels scheduled rateLimited retry on unmount', async () => {
  await withDom(async (root) => {
    const adapter = {
      descriptor: { source: 'qqmusic', displayName: 'QQ音乐', capabilities: ['account'] },
      enabled: true,
      current: null
    }
    const timers = new Map()
    let timerId = 0
    let attempts = 0
    const { AdapterLoginCard } = load(
      '../src/features/account/account-login-page.tsx',
      {
        ...base,
        '@/lib/diagnostics': { reportCaughtError: () => {} },
        './use-account-adapters': {
          useAccountAdapters: () => ({
            adapters: [adapter],
            loading: false,
            error: '',
            refresh() {}
          })
        },
        '@/features/workspace/music-navigation': {
          useMusicNavigation: () => ({ page: { view: 'library', query: '' }, navigate() {} })
        },
        '@/features/music/client': {
          musicClient: {
            cancelLogin: async () => {},
            account: async () => {
              attempts += 1
              throw { code: 'rateLimited', retryAfterMs: 1417 }
            }
          }
        }
      },
      {
        setTimeout: (callback, delay) => {
          const id = ++timerId
          timers.set(id, { callback, delay })
          return id
        },
        clearTimeout: (id) => timers.delete(id)
      }
    )

    await act(async () => {
      root.render(React.createElement(AdapterLoginCard, { adapter, onChanged: () => {} }))
      await Promise.resolve()
    })
    assert.equal(attempts, 1)
    assert.equal(timers.size, 1)

    await act(async () => {
      root.render(null)
    })
    assert.equal(timers.size, 0)
  })
})
