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
import { loadExtensionDialogs, loadExtensionList } from './helpers/extension-list.mjs'

test('plugin settings scopes native drops, serializes ZIP installs and removes its listener', async () => {
  const dom = new JSDOM('<section aria-label="插件设置"><div id="root"></div></section>')
  globalThis.window = dom.window
  globalThis.document = dom.window.document
  globalThis.HTMLElement = dom.window.HTMLElement
  globalThis.Element = dom.window.Element
  globalThis.IS_REACT_ACT_ENVIRONMENT = true
  Object.defineProperty(window, 'devicePixelRatio', { value: 2 })
  document.querySelector('section').getBoundingClientRect = () => ({
    left: 100,
    top: 50,
    right: 700,
    bottom: 500
  })
  let listener, finishInstall
  let cleanups = 0
  const calls = []
  const openedUrls = []
  const dialogs = []
  let plugins = []
  let upgradeProps
  let storeIndex = { source: 'cdn', plugins: [] }
  const storePrepared = []
  const storeController = {
    load: () => Promise.resolve(),
    prepare: (entry, source) => {
      storePrepared.push({ entry, source })
      return Promise.resolve()
    }
  }
  const selectContext = React.createContext(null)
  const modules = {
    '../extensions/extension-store-state': {
      unavailableReason: (entry) => entry.unavailableReason,
      permissionLabels: {
        'account:credentials': '读取当前平台账号凭据',
        'files:selected': '访问用户选择的外部目录',
        ui: '运行受信任的界面代码'
      }
    },
    '../extensions/extension-store': {
      ExtensionStore: () =>
        React.createElement('section', { 'aria-label': '插件商店' }, '插件商店'),
      ExtensionAutoUpdateToggle: ({ disabled }) =>
        React.createElement(
          'button',
          {
            type: 'button',
            role: 'switch',
            'aria-label': '扩展后台自动更新',
            'aria-checked': true,
            disabled
          },
          '自动更新'
        ),
      ExtensionStoreUpdateButton: ({ name, disabled, onClick }) =>
        React.createElement(
          'button',
          { type: 'button', 'aria-label': `更新${name}`, disabled, onClick },
          '更新'
        ),
      ExtensionStoreReviewDialog: () => null,
      useExtensionStore: () => ({
        controller: storeController,
        state: { index: storeIndex, busy: false, loading: false }
      }),
      useExtensionUpdateAction:
        (store, kind, disabled) =>
        (id, name, pending = false) => {
          const list = kind === 'plugin' ? store.state.index?.plugins : store.state.index?.adapters
          const entry = (list ?? []).find(
            (item) => item.id === id && item.updateAvailable && !item.unavailableReason
          )
          const source = store.state.index?.source
          if (!entry || !source) return null
          return React.createElement(
            'button',
            {
              type: 'button',
              'aria-label': `更新${name}`,
              disabled: disabled || store.state.busy || store.state.loading || pending,
              onClick: () => void store.controller.prepare(entry, source)
            },
            '更新'
          )
        }
    },
    '@/components/ui/dialog': {
      Dialog: ({ open, children }) =>
        open ? React.createElement('div', { role: 'dialog' }, children) : null,
      DialogContent: ({ children }) => React.createElement('div', null, children),
      DialogDescription: ({ children }) => React.createElement('p', null, children),
      DialogFooter: ({ children }) => React.createElement('div', null, children),
      DialogHeader: ({ children }) => React.createElement('div', null, children),
      DialogTitle: ({ children }) => React.createElement('h2', null, children)
    },
    '@/components/ui/checkbox': {
      Checkbox: ({ checked, onCheckedChange, ...props }) =>
        React.createElement('input', {
          ...props,
          type: 'checkbox',
          checked,
          onChange: (event) => onCheckedChange(event.target.checked)
        })
    },
    '@/components/ui/select': {
      Select: ({ onValueChange, children }) =>
        React.createElement(selectContext.Provider, { value: onValueChange }, children),
      SelectContent: ({ children }) => React.createElement('div', null, children),
      SelectTrigger: ({ children, ...props }) => React.createElement('button', props, children),
      SelectValue: ({ children }) => React.createElement('span', null, children),
      SelectItem: ({ value, children }) => {
        const change = React.useContext(selectContext)
        return React.createElement(
          'button',
          { 'data-permission': value, onClick: () => change(value) },
          children
        )
      }
    },
    '../plugins/configuration-page': { PluginConfigurationPage: 'div' },
    react: React,
    'react/jsx-runtime': jsx,
    '@tauri-apps/api/core': { isTauri: () => true },
    '@tauri-apps/api/webview': {
      getCurrentWebview: () => ({
        onDragDropEvent: async (fn) => {
          listener = fn
          return () => cleanups++
        }
      })
    },
    '@tauri-apps/plugin-opener': { openUrl: async (url) => openedUrls.push(url) },
    '@tauri-apps/plugin-dialog': {
      open: async (options) => {
        dialogs.push(options)
        return options.directory ? 'chosen-directory' : 'chosen.zip'
      }
    },
    'lucide-react': Object.fromEntries(
      [
        'ExternalLink',
        'FolderOpen',
        'Package',
        'RefreshCw',
        'RotateCw',
        'ScrollText',
        'Search',
        'Settings',
        'Store',
        'Trash2',
        'Upload'
      ].map((name) => [name, 'svg'])
    ),
    '@/components/ui/button': {
      Button: ({ variant: _variant, size: _size, ...props }) => React.createElement('button', props)
    },
    '@/components/ui/input': {
      Input: ({ onChange, ...props }) =>
        React.createElement('input', { ...props, onInput: onChange })
    },
    '@/components/ui/switch': {
      Switch: ({ onCheckedChange, ...props }) =>
        React.createElement('input', {
          ...props,
          type: 'checkbox',
          role: 'switch',
          onChange: (event) => onCheckedChange(event.target.checked)
        })
    },
    '../extensions/diagnostics-dialog': { ExtensionDiagnosticsDialog: () => null },
    '@/plugins/host': { usePlugins: () => ({ plugins }) },
    '@/lib/player': {
      errorText: (error) => error.message,
      nativeCall: async (command, args) => {
        if (command === 'plugin_package_preview')
          return args.path === 'upgrade.zip'
            ? { ...plugins[0].manifest, version: '2.0.0' }
            : { id: 'fresh-plugin', name: 'Fresh', version: '1.0.0' }
        calls.push([command, args])
        if (args?.path === 'bad.zip') throw new Error('损坏的插件包')
        if (args?.path === 'slow.zip')
          await new Promise((resolve) => {
            finishInstall = resolve
          })
      }
    }
  }
  modules['../extensions/extension-list'] = loadExtensionList({
    ...modules,
    '@/components/error-notice': errorNoticeModule
  })
  const realDialogs = loadExtensionDialogs({
    ...modules,
    '@/components/error-notice': errorNoticeModule
  })
  modules['../extensions/extension-dialogs'] = {
    ExtensionUninstallDialog: realDialogs.ExtensionUninstallDialog,
    ExtensionPermissionDialog: (props) => {
      if (props.title === '升级插件') {
        upgradeProps = props.open ? props : undefined
        return null
      }
      return React.createElement(realDialogs.ExtensionPermissionDialog, props)
    }
  }
  const exports = {}
  runInNewContext(
    ts.transpileModule(
      readFileSync(new URL('../src/features/settings/pages/plugins.tsx', import.meta.url), 'utf8'),
      {
        compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX }
      }
    ).outputText,
    {
      exports,
      window,
      require: (name) => {
        if (name === '@/components/error-notice') return errorNoticeModule
        assert.ok(name in modules, name)
        return modules[name]
      }
    }
  )
  const root = createRoot(document.getElementById('root'))
  const emit = async (type, paths = [], position = { x: 400, y: 200 }) =>
    React.act(async () => listener({ payload: { type, paths, position } }))
  try {
    await React.act(async () => root.render(React.createElement(exports.PluginsPage)))
    assert.equal(document.querySelector('[aria-pressed=true]').textContent, '全部')
    await emit('drop', ['outside.zip'], { x: 20, y: 20 })
    assert.equal(calls.length, 0)
    await emit('enter', ['one.zip'])
    assert.match(document.body.textContent, /松开即可安装/)
    await emit('leave')
    assert.doesNotMatch(document.body.textContent, /松开即可安装/)
    await emit('drop', ['one.zip', 'notes.txt'])
    assert.equal(calls.length, 0)
    assert.match(document.querySelector('[role="alert"]').textContent, /\.zip/)
    await emit('drop', ['bad.zip', 'ONE.ZIP', 'ONE.ZIP'])
    assert.deepEqual(
      calls.map(([, args]) => args.path),
      ['bad.zip', 'ONE.ZIP']
    )
    assert.match(document.querySelector('[role="alert"]').textContent, /bad.zip：损坏的插件包/)
    await emit('drop', ['slow.zip'])
    await emit('drop', ['ignored.zip'])
    assert.deepEqual(
      calls.map(([, args]) => args.path),
      ['bad.zip', 'ONE.ZIP', 'slow.zip']
    )
    await React.act(async () => finishInstall())
    assert.equal(document.querySelector('[aria-busy]').getAttribute('aria-busy'), 'false')
    await React.act(async () =>
      [...document.querySelectorAll('button')]
        .find((button) => button.textContent.includes('打开文件夹'))
        .click()
    )
    assert.equal(calls.at(-1)[0], 'plugin_open_folder')
    plugins = [
      {
        manifest: {
          id: 'download',
          name: '下载管理',
          description: '保存歌曲与管理下载队列。',
          repository: 'https://github.com/Miaoyww/Nons',
          version: '1.1.0',
          permissions: ['ui', 'account:credentials', 'files:selected'],
          fileRoots: ['*']
        },
        enabled: false,
        loaded: false
      }
    ]
    await React.act(async () => root.render(React.createElement(exports.PluginsPage)))
    const list = () => document.querySelector('section[aria-label="已安装的插件"]')
    assert.match(list().textContent, /保存歌曲与管理下载队列。/)
    await React.act(async () =>
      document.querySelector('[aria-label="打开 下载管理 的代码仓库"]').click()
    )
    assert.deepEqual(openedUrls, ['https://github.com/Miaoyww/Nons'])
    assert.equal(document.querySelector('[aria-pressed=true]').textContent, '未加载')
    const selectStatus = async (value) =>
      React.act(async () =>
        [...document.querySelectorAll('button[aria-pressed]')]
          .find((button) => button.textContent === value)
          .click()
      )
    plugins.push({
      manifest: { id: 'island', name: '灵动岛', version: '1.3.0', permissions: ['ui'] },
      enabled: true,
      loaded: true
    })
    await React.act(async () => root.render(React.createElement(exports.PluginsPage)))
    assert.doesNotMatch(list().textContent, /灵动岛/)
    await selectStatus('已加载')
    assert.match(list().textContent, /灵动岛/)
    assert.doesNotMatch(list().textContent, /下载管理/)
    await selectStatus('全部')
    assert.equal(list().querySelectorAll('h3').length, 2)
    assert.ok(document.querySelector('[aria-label="扩展后台自动更新"]'))
    assert.equal(
      document
        .querySelector('[role="tabpanel"]')
        ?.contains(document.querySelector('[aria-label="扩展后台自动更新"]')),
      false
    )
    assert.equal(document.querySelector('[aria-label="更新灵动岛"]'), null)
    storeIndex = {
      source: 'cdn',
      plugins: [
        {
          id: 'island',
          name: '灵动岛',
          version: '2.0.0',
          updateAvailable: true,
          compatible: true,
          bundled: false
        }
      ]
    }
    await React.act(async () => root.render(React.createElement(exports.PluginsPage)))
    const islandSwitch = document.querySelector('[aria-label="启用灵动岛"]')
    const islandUpdate = document.querySelector('[aria-label="更新灵动岛"]')
    assert.ok(islandUpdate)
    assert.equal(islandSwitch.nextElementSibling, islandUpdate)
    assert.equal(document.querySelector('[aria-label="更新下载管理"]'), null)
    await React.act(async () => islandUpdate.click())
    assert.equal(storePrepared.length, 1)
    assert.equal(storePrepared[0].entry.id, 'island')
    assert.equal(storePrepared[0].source, 'cdn')
    storeIndex = { source: 'cdn', plugins: [] }
    await React.act(async () => root.render(React.createElement(exports.PluginsPage)))
    assert.equal(document.querySelector('[aria-label="更新灵动岛"]'), null)
    const beforeUpgrade = calls.length
    await emit('drop', ['upgrade.zip'])
    assert.equal(calls.length, beforeUpgrade)
    assert.equal(upgradeProps.title, '升级插件')
    assert.match(upgradeProps.description, /download|下载管理/)
    assert.match(upgradeProps.description, /1\.1\.0 → 2\.0\.0/)
    await React.act(async () => upgradeProps.onConfirm())
    assert.equal(calls.at(-1)[0], 'plugin_install')
    assert.equal(calls.at(-1)[1].path, 'upgrade.zip')
    assert.equal(calls.at(-1)[1].confirmed, true)
    assert.equal(upgradeProps, undefined)
    assert.equal(document.querySelector('[aria-label="筛选插件能力"]'), null)
    assert.equal(list().querySelector('[aria-label="声明的权限"]'), null)
    const search = document.querySelector('[type=search]')
    await React.act(async () => {
      search.value = '不存在'
      search.dispatchEvent(new dom.window.Event('input', { bubbles: true }))
    })
    assert.match(list().textContent, /没有符合条件/)
    await React.act(async () =>
      [...document.querySelectorAll('button')]
        .find((button) => button.textContent === '清除筛选')
        .click()
    )
    assert.equal(list().querySelectorAll('h3').length, 2)
    plugins.push({
      manifest: { id: 'failed', name: '失败插件', version: '1.0.0', permissions: [] },
      enabled: true,
      loaded: false,
      error: '加载失败测试'
    })
    await React.act(async () => root.render(React.createElement(exports.PluginsPage)))
    await selectStatus('加载异常')
    assert.equal(list().querySelectorAll('h3').length, 1)
    assert.match(list().textContent, /加载失败测试/)
    await React.act(async () =>
      [...document.querySelectorAll('button')]
        .find((button) => button.textContent === '安装插件')
        .click()
    )
    assert.ok(document.querySelector('section[aria-label="本地安装插件"]'))
    assert.match(document.body.textContent, /插件商店/)
    assert.equal(document.querySelector('[type=search]'), null)
    assert.equal(document.querySelector('[role=tab][aria-selected=true]').textContent, '安装插件')
    assert.ok(document.querySelector('[aria-label="扩展后台自动更新"]'))
    assert.equal(
      document
        .querySelector('[role="tabpanel"]')
        ?.contains(document.querySelector('[aria-label="扩展后台自动更新"]')),
      false
    )
    assert.ok(
      [...document.querySelectorAll('button')].some((button) =>
        button.textContent.includes('选择目录')
      )
    )
    await React.act(async () =>
      [...document.querySelectorAll('button')]
        .find((button) => button.textContent.includes('选择 ZIP'))
        .click()
    )
    assert.equal(calls.at(-1)[0], 'plugin_install')
    assert.equal(calls.at(-1)[1].path, 'chosen.zip')
    assert.equal(document.querySelector('[role=tab][aria-selected=true]').textContent, '已安装')
    assert.equal(document.querySelector('[aria-pressed=true]').textContent, '未加载')
    assert.equal(document.querySelector('[type=search]').value, '')
    assert.equal(dialogs.at(-1).directory, false)
    await React.act(async () =>
      [...document.querySelectorAll('button')]
        .find((button) => button.textContent === '安装插件')
        .click()
    )
    await React.act(async () =>
      [...document.querySelectorAll('button')]
        .find((button) => button.textContent === '选择目录')
        .click()
    )
    assert.equal(dialogs.at(-1).directory, true)
    assert.equal(calls.at(-1)[0], 'plugin_install')
    assert.equal(calls.at(-1)[1].path, 'chosen-directory')
    const beforeEnable = calls.length
    await React.act(async () => document.querySelector('[aria-label="启用下载管理"]').click())
    const enableDialog = () => document.querySelector('[role="dialog"]')
    assert.ok(enableDialog())
    assert.match(enableDialog().textContent, /敏感权限：读取 NonsPlayer 的网易云账户凭证/)
    assert.equal(calls.length, beforeEnable)
    assert.equal(
      [...enableDialog().querySelectorAll('button')].find(
        (button) => button.textContent === '确认启用'
      ).disabled,
      true
    )
    const warning = [...enableDialog().querySelectorAll('[role="alert"]')].find((element) =>
      element.textContent.includes('登录 Cookie')
    )
    assert.ok(warning.className.includes('text-destructive'))
    assert.match(enableDialog().textContent, /当前用户能够访问的任意文件/)
    assert.doesNotMatch(enableDialog().textContent, /example\.org/)
    const networkWarning = [...enableDialog().querySelectorAll('[role="alert"]')].find((element) =>
      element.textContent.includes('此插件可访问任意网络地址')
    )
    assert.ok(networkWarning.className.includes('text-destructive'))
    assert.match(networkWarning.textContent, /Cookie 也可能被发送到其他网站/)
    const clickButton = async (text) =>
      React.act(async () =>
        [...document.querySelectorAll('button')]
          .find((button) => button.textContent === text)
          .click()
      )
    const beginUninstall = async () =>
      React.act(async () => document.querySelector('[aria-label="卸载 下载管理"]').click())
    await React.act(async () => enableDialog().querySelector('[aria-label="同意插件权限"]').click())
    await clickButton('确认启用')
    assert.equal(calls.at(-1)[0], 'plugin_action')
    assert.equal(calls.at(-1)[1].action, 'enable')
    assert.equal(calls.at(-1)[1].confirmed, true)
    await beginUninstall()
    assert.ok(document.querySelector('[role="dialog"]'))
    assert.equal(document.querySelector('[aria-label="保留插件数据"]').checked, true)
    await React.act(async () => document.querySelector('[aria-label="保留插件数据"]').click())
    await clickButton('取消')
    await beginUninstall()
    assert.equal(document.querySelector('[aria-label="保留插件数据"]').checked, true)
    await clickButton('确认卸载')
    assert.equal(calls.at(-1)[1].action, 'uninstall-keep-data')
    await beginUninstall()
    await React.act(async () => document.querySelector('[aria-label="保留插件数据"]').click())
    await clickButton('确认卸载')
    assert.equal(calls.at(-1)[1].action, 'uninstall')
    const finalCall = calls.at(-1)
    await React.act(async () => root.unmount())
    assert.equal(cleanups, 1)
    await emit('drop', ['after-unmount.zip'])
    assert.equal(calls.at(-1), finalCall)
  } finally {
    await React.act(async () => root.unmount())
    dom.window.close()
    delete globalThis.window
    delete globalThis.document
    delete globalThis.HTMLElement
    delete globalThis.Element
    delete globalThis.IS_REACT_ACT_ENVIRONMENT
  }
})
