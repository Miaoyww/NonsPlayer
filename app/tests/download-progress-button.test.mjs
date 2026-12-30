import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import ts from 'typescript'

function renderButton({ desktop = true, tasks = [], view = 'library' } = {}) {
  const events = []
  const jsx = (type, props) => ({ type, props })
  const modules = {
    'react/jsx-runtime': { jsx, jsxs: jsx },
    'lucide-react': { Download: 'download-icon' },
    '@/components/ui/button': { Button: 'button' },
    '@/features/workspace/music-navigation': {
      useMusicNavigation: () => ({ page: { view } })
    },
    '@/lib/platform': { isDesktop: () => desktop },
    '@/lib/utils': { cn: (...classes) => classes.filter(Boolean).join(' ') },
    './download-provider': {
      useDownloads: () => ({
        tasks,
        setOpen: (value) => events.push(['setOpen', value])
      })
    }
  }
  const exports = {}
  runInNewContext(
    ts.transpileModule(
      readFileSync(
        new URL('../src/features/downloads/download-progress-button.tsx', import.meta.url),
        'utf8'
      ),
      { compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX } }
    ).outputText,
    { exports, require: (name) => modules[name] }
  )
  return { element: exports.DownloadProgressButton(), events }
}

test('desktop shows download button even when task list is empty and opens manager', () => {
  const { element, events } = renderButton({ desktop: true, tasks: [] })
  assert.ok(element)
  assert.equal(element.props['aria-label'], '下载进度')
  element.props.onClick()
  assert.deepEqual(events, [['setOpen', true]])
})

test('desktop reflects active download count in label', () => {
  const { element } = renderButton({
    desktop: true,
    tasks: [{ state: 'running' }, { state: 'waiting' }, { state: 'completed' }]
  })
  assert.ok(element)
  assert.equal(element.props['aria-label'], '下载进度，2 个任务进行中')
})

test('non-desktop hides download progress button', () => {
  const { element } = renderButton({ desktop: false, tasks: [{ state: 'running' }] })
  assert.equal(element, null)
})

test('desktop marks download button active when on downloads page', () => {
  const { element, events } = renderButton({ desktop: true, view: 'downloads' })
  assert.equal(element.props['aria-current'], 'page')
  element.props.onClick()
  assert.deepEqual(events, [])
})
