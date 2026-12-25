import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import { createJsdomEnv } from './helpers/jsdom-env.mjs'
import * as React from 'react'
import * as jsx from 'react/jsx-runtime'
import { createRoot } from 'react-dom/client'
import ts from 'typescript'

const compiled = ts.transpileModule(
  readFileSync(
    new URL('../src/features/settings/shell/settings-home.tsx', import.meta.url),
    'utf8'
  ),
  { compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX } }
).outputText

async function renderSettingsHome() {
  const env = createJsdomEnv()
  const selected = []
  const recognized = []
  const sections = [
    { id: 'nons-account', label: 'Nons 账号', icon: () => null },
    { id: 'general', label: '常规设置', icon: () => null },
    { id: 'download-manager', label: '下载管理', icon: () => null },
    { id: 'download', label: '下载设置', icon: () => null },
    { id: 'plugins', label: '插件', icon: () => null },
    { id: 'about', label: '关于', icon: () => null }
  ]
  const modules = {
    react: React,
    'react/jsx-runtime': jsx,
    'lucide-react': { ChevronRight: () => null, Download: () => null, Mic: () => null },
    '@/components/ui/button': {
      Button: ({ variant, children, ...props }) =>
        React.createElement('button', { type: 'button', ...props }, children)
    },
    '@/features/account/nons-account-card': {
      NonsAccountCard: ({ onClick }) =>
        React.createElement(
          'button',
          { type: 'button', 'data-nons-account': '', onClick },
          'Nons 账号'
        )
    },
    '@/features/downloads/download-provider': { useDownloads: () => ({ tasks: [] }) },
    './settings-sections': { settingsSections: sections },
    '@/lib/platform': { isAndroid: () => true }
  }
  const exports = {}
  runInNewContext(compiled, {
    exports,
    require(name) {
      const module = modules[name]
      assert.ok(module, `unexpected dependency: ${name}`)
      return module
    }
  })
  const root = createRoot(env.document.getElementById('root'))
  await React.act(async () => {
    root.render(
      React.createElement(exports.SettingsHome, {
        onSelect: (query) => selected.push(query),
        onRecognize: () => recognized.push(true)
      })
    )
  })
  const buttonsIn = (label) =>
    [...env.document.querySelectorAll(`nav[aria-label="${label}"] button`)].map((button) => ({
      text: button.textContent.trim(),
      click: () => button.click()
    }))
  return {
    selected,
    recognized,
    document: env.document,
    footer: buttonsIn('听歌识曲与下载'),
    categories: buttonsIn('设置分类'),
    async dispose() {
      await React.act(async () => root.unmount())
      env.dom.window.close()
    }
  }
}

test('mobile settings top card opens the Nons account page', async () => {
  const view = await renderSettingsHome()
  try {
    const card = view.document.querySelector('[data-nons-account]')
    assert.ok(card)
    await React.act(async () => card.click())
    assert.deepEqual(view.selected, ['nons-account'])
  } finally {
    await view.dispose()
  }
})

test('mobile settings list hides Nons account, downloads and plugins entries', async () => {
  const view = await renderSettingsHome()
  try {
    assert.ok(view.categories.some((item) => item.text === '常规设置'))
    assert.ok(view.categories.some((item) => item.text === '下载设置'))
    assert.ok(view.categories.some((item) => item.text === '关于'))
    for (const hidden of ['Nons 账号', '下载管理', '插件']) {
      assert.ok(!view.categories.some((item) => item.text === hidden), hidden)
    }
  } finally {
    await view.dispose()
  }
})

test('mobile settings footer offers recognition and downloads instead of plugins', async () => {
  const view = await renderSettingsHome()
  try {
    assert.deepEqual(
      view.footer.map((item) => item.text),
      ['听歌识曲', '下载']
    )
    await React.act(async () => view.footer[1].click())
    assert.deepEqual(view.selected, ['download-manager'])
    await React.act(async () => view.footer[0].click())
    assert.deepEqual(view.recognized, [true])
  } finally {
    await view.dispose()
  }
})
