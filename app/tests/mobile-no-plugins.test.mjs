import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import { createJsdomEnv } from './helpers/jsdom-env.mjs'
import * as React from 'react'
import * as jsx from 'react/jsx-runtime'
import { createRoot } from 'react-dom/client'
import ts from 'typescript'

const compile = (path) =>
  ts.transpileModule(readFileSync(new URL(path, import.meta.url), 'utf8'), {
    compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX }
  }).outputText

const navigationItemsCompiled = compile('../src/features/workspace/music-navigation-items.tsx')
const welcomePageCompiled = compile('../src/features/onboarding/welcome-page.tsx')

function navigationItems({ mobile = false, plugins = [] } = {}) {
  const element = (type, props) => ({ type, props })
  const MusicNavButtons = () => null
  const modules = {
    'react/jsx-runtime': { jsx: element, jsxs: element, Fragment: 'fragment' },
    '@/components/ui/button': { Button: 'button' },
    cn: { cn: (...values) => values.filter(Boolean).join(' ') },
    '@/plugins/host': { usePlugins: () => ({ plugins, loaded: new Map() }) },
    '@/plugins/types': { pluginPath: (id, path) => `/plugins/${id}${path}` },
    './music-nav-buttons': { MusicNavButtons },
    './music-navigation': {
      useMusicNavigation: () => ({ page: { view: 'library', query: '' }, navigate: () => {} })
    }
  }
  const exports = {}
  runInNewContext(navigationItemsCompiled, {
    exports,
    require(name) {
      const module = modules[name]
      assert.ok(module, `unexpected dependency: ${name}`)
      return module
    }
  })
  return { tree: exports.MusicNavigationItems({ mobile }), MusicNavButtons }
}

function flatten(node) {
  return Array.isArray(node)
    ? node.flatMap(flatten)
    : node && typeof node === 'object'
      ? [node, ...flatten(node.props?.children)]
      : []
}

const contribution = {
  loaded: true,
  manifest: {
    id: 'fixture',
    contributes: {
      navigation: [{ id: 'tool', label: '工具页', page: 'tool', category: 'tool' }],
      pages: [{ id: 'tool', path: '/tool' }]
    }
  }
}

test('mobile navigation skips tools and plugin entries', () => {
  const { tree, MusicNavButtons } = navigationItems({ mobile: true, plugins: [contribution] })
  assert.equal(tree.type, MusicNavButtons)
  assert.equal(tree.props.mobile, true)
  assert.ok(!flatten(tree).some((node) => node.type === 'button'))
})

async function renderWelcomePage() {
  const env = createJsdomEnv()
  const storeKinds = []
  const modules = {
    react: React,
    'react/jsx-runtime': jsx,
    '@/components/ui/button': {
      Button: ({ variant, children, ...props }) =>
        React.createElement('button', { type: 'button', ...props }, children)
    },
    '@/components/ui/dot-nav': {
      DotNav: ({ items, ariaLabel, onSelect }) =>
        React.createElement(
          'nav',
          { 'aria-label': ariaLabel },
          items.map((item, index) =>
            React.createElement(
              'button',
              {
                key: item.key,
                type: 'button',
                'aria-label': item.ariaLabel ?? item.label,
                disabled: item.disabled,
                onClick: () => onSelect(index)
              },
              item.label
            )
          )
        )
    },
    '@/features/settings/extensions/extension-store': {
      ExtensionStore: ({ kind }) => {
        storeKinds.push(kind)
        return React.createElement('div', { 'data-store': kind })
      }
    },
    '@/features/settings/extensions/extension-store-state': {
      unavailableReason: () => undefined
    },
    '@/features/settings/appearance/personalization-controls': {
      PersonalizationControls: () => React.createElement('div', { 'data-personalization': '' })
    },
    '@/features/settings/appearance/use-theme': { useTheme: () => ['light', () => {}] },
    './privacy-policy': {
      PrivacyPolicyStep: ({ onAcceptedChange }) =>
        React.createElement(
          'button',
          { type: 'button', 'data-privacy-accept': '', onClick: () => onAcceptedChange(true) },
          '同意'
        )
    },
    './welcome-state': { markWelcomeCompleted: () => {} },
    '@/lib/platform': { isAndroid: () => true }
  }
  const exports = {}
  runInNewContext(welcomePageCompiled, {
    exports,
    require(name) {
      if (name.endsWith('.png')) return 'icon'
      const module = modules[name]
      assert.ok(module, `unexpected dependency: ${name}`)
      return module
    }
  })
  const root = createRoot(env.document.getElementById('root'))
  await React.act(async () => {
    root.render(React.createElement(exports.WelcomePage, { onComplete: () => {} }))
  })
  const steps = () =>
    [...env.document.querySelectorAll('nav[aria-label="欢迎页步骤"] button')].map((button) =>
      button.getAttribute('aria-label')
    )
  return {
    steps,
    storeKinds,
    async dispose() {
      await React.act(async () => root.unmount())
      env.dom.window.close()
    }
  }
}

test('android welcome wizard has no plugins step', async () => {
  const view = await renderWelcomePage()
  try {
    const button = (text) =>
      [...document.querySelectorAll('button')].find(
        (element) => element.textContent.trim() === text
      )
    const title = () => document.getElementById('welcome-step-title').textContent
    await React.act(async () => button('开始设置').click())
    assert.equal(title(), '隐私协议')
    const steps = view.steps()
    assert.equal(steps.length, 4)
    assert.ok(!steps.some((label) => label.includes('插件')))
    await React.act(async () => document.querySelector('[data-privacy-accept]').click())
    await React.act(async () => button('下一步').click())
    assert.equal(title(), '安装你的音乐适配器')
    await React.act(async () => button('下一步').click())
    assert.equal(title(), '调整成你的样子')
    assert.equal(
      document.querySelector('.welcome-section-kicker').textContent.trim(),
      'STEP 04 / PERSONALIZATION'
    )
    assert.deepEqual(view.storeKinds, ['adapter'])
  } finally {
    await view.dispose()
  }
})
