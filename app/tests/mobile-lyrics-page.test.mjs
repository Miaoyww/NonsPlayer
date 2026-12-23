import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import { test } from 'node:test'
import ts from 'typescript'

function harness(android = true) {
  const slots = [],
    effects = [],
    exports = {}
  let overlayDismiss = null
  let cursor = 0
  runInNewContext(
    ts.transpileModule(
      readFileSync(
        new URL('../src/features/lyrics/use-mobile-lyrics-page.ts', import.meta.url),
        'utf8'
      ),
      { compilerOptions: { module: ts.ModuleKind.CommonJS } }
    ).outputText,
    {
      exports,
      require: (name) =>
        name === '@/lib/platform'
          ? { isAndroid: () => android }
          : name === '@/motion'
            ? {
                OVERLAY_PRIORITY: { sheetPanel: 50 },
                useOverlayLayer: ({ active, onDismiss }) => {
                  overlayDismiss = active ? onDismiss : null
                }
              }
            : {
                useState(initial) {
                  const index = cursor++
                  if (!(index in slots)) slots[index] = initial
                  return [
                    slots[index],
                    (value) => {
                      slots[index] = value
                    }
                  ]
                },
                useEffect(fn, deps) {
                  const index = cursor++,
                    old = slots[index]
                  if (!old || deps.some((value, i) => value !== old.deps[i])) {
                    old?.cleanup?.()
                    slots[index] = { deps }
                    effects.push(() => {
                      slots[index].cleanup = fn()
                    })
                  }
                }
              }
    }
  )
  return {
    render(present = true) {
      cursor = 0
      const state = exports.useMobileLyricsPage(present)
      effects.splice(0).forEach((fn) => fn())
      return state
    },
    back() {
      if (!overlayDismiss) return false
      const fn = overlayDismiss
      overlayDismiss = null
      fn()
      return true
    },
    close() {
      overlayDismiss = null
      slots.forEach((slot) => slot?.cleanup?.())
    }
  }
}

test('Android pages through song information, lyrics and cover on back, then resets after player exit', () => {
  const app = harness()
  const initial = app.render()
  assert.equal(initial.page, 'overview')
  assert.equal(initial.lyricsPage, false)
  assert.equal(initial.informationPage, false)
  assert.equal(app.back(), false)

  app.render().showInformationPage()
  const information = app.render()
  assert.equal(information.page, 'information')
  assert.equal(information.informationPage, true)
  assert.equal(app.back(), true)
  assert.equal(app.render().page, 'lyrics')
  assert.equal(app.back(), true)
  assert.equal(app.render().page, 'overview')

  app.render().showLyricsPage()
  assert.equal(app.render().lyricsPage, true)
  assert.equal(app.back(), true)
  assert.equal(app.render().lyricsPage, false)

  app.render().showInformationPage()
  app.render()
  app.render(false)
  assert.equal(app.render().page, 'overview')
  assert.equal(app.back(), false)
  app.close()
})

test('desktop leaves the existing combined player and back behavior in control', () => {
  const app = harness(false)
  assert.equal(app.render().mobile, false)
  app.render().showLyricsPage()
  app.render()
  assert.equal(app.back(), false)
  app.close()
})
