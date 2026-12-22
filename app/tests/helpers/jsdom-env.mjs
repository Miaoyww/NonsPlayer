import { JSDOM } from 'jsdom'

/**
 * Shared JSDOM + React act environment helper for mobile navigation/gesture tests.
 */
export function createJsdomEnv(html = '<div id="root"></div>', options = {}) {
  const dom = new JSDOM(html, { url: 'http://localhost/', ...options })
  const { window } = dom
  const prev = {
    window: globalThis.window,
    document: globalThis.document,
    navigator: globalThis.navigator,
    HTMLElement: globalThis.HTMLElement,
    Node: globalThis.Node,
    Event: globalThis.Event,
    TouchEvent: globalThis.TouchEvent,
    PointerEvent: globalThis.PointerEvent,
    getComputedStyle: globalThis.getComputedStyle,
    IS_REACT_ACT_ENVIRONMENT: globalThis.IS_REACT_ACT_ENVIRONMENT
  }

  globalThis.window = window
  globalThis.document = window.document
  globalThis.HTMLElement = window.HTMLElement
  globalThis.Node = window.Node
  globalThis.Event = window.Event
  globalThis.getComputedStyle = window.getComputedStyle
  globalThis.IS_REACT_ACT_ENVIRONMENT = true
  if (window.TouchEvent) globalThis.TouchEvent = window.TouchEvent
  if (window.PointerEvent) globalThis.PointerEvent = window.PointerEvent

  return {
    dom,
    window,
    document: window.document,
    restore() {
      dom.window.close()
      for (const [key, value] of Object.entries(prev)) {
        if (value === undefined) delete globalThis[key]
        else globalThis[key] = value
      }
    }
  }
}
