import { useSyncExternalStore } from 'react'
import { isAndroid } from './platform'

export type AndroidOrientation = 'portrait' | 'landscape'

export interface AndroidViewportState {
  orientation: AndroidOrientation
  keyboardOpen: boolean
  landscapeCompact: boolean
}

const DEFAULT_STATE: AndroidViewportState = {
  orientation: 'portrait',
  keyboardOpen: false,
  landscapeCompact: false
}

const listeners = new Set<() => void>()
let currentState: AndroidViewportState = DEFAULT_STATE
let installed = false
let baselineHeight = 0

function isEditableElement(target: EventTarget | null): boolean {
  if (!target || typeof target !== 'object') return false
  const el = target as HTMLElement
  const tag = el.tagName?.toUpperCase()
  if (tag === 'TEXTAREA') return !(el as HTMLTextAreaElement).readOnly && !(el as HTMLTextAreaElement).disabled
  if (tag === 'INPUT') {
    const input = el as HTMLInputElement
    if (input.readOnly || input.disabled) return false
    const type = (input.type || 'text').toLowerCase()
    return !['button', 'checkbox', 'color', 'file', 'hidden', 'image', 'radio', 'range', 'reset', 'submit'].includes(type)
  }
  return Boolean(el.isContentEditable)
}

function detectOrientationFallback(): AndroidOrientation {
  if (typeof window === 'undefined') return 'portrait'
  const screenType = window.screen?.orientation?.type
  if (typeof screenType === 'string') {
    if (screenType.startsWith('landscape')) return 'landscape'
    if (screenType.startsWith('portrait')) return 'portrait'
  }
  if (typeof window.orientation === 'number') {
    return Math.abs(window.orientation) === 90 ? 'landscape' : 'portrait'
  }
  return window.innerWidth > window.innerHeight ? 'landscape' : 'portrait'
}

function readFromDom(): AndroidViewportState {
  if (typeof document === 'undefined' || !document.documentElement) return DEFAULT_STATE
  const dataset = document.documentElement.dataset
  const orientation: AndroidOrientation =
    dataset.orientation === 'landscape'
      ? 'landscape'
      : dataset.orientation === 'portrait'
        ? 'portrait'
        : detectOrientationFallback()
  const keyboardOpen = dataset.keyboardOpen === 'true'
  const landscapeCompact =
    dataset.landscapeCompact === 'true'
      ? true
      : dataset.landscapeCompact === 'false'
        ? false
        : orientation === 'landscape' && typeof window !== 'undefined' && window.innerHeight < 600
  return { orientation, keyboardOpen, landscapeCompact }
}

function sameState(a: AndroidViewportState, b: AndroidViewportState): boolean {
  return (
    a.orientation === b.orientation &&
    a.keyboardOpen === b.keyboardOpen &&
    a.landscapeCompact === b.landscapeCompact
  )
}

function emitIfChanged(next: AndroidViewportState) {
  if (sameState(currentState, next)) return
  currentState = next
  listeners.forEach((listener) => listener())
}

function syncFallbackDataset() {
  if (typeof document === 'undefined' || typeof window === 'undefined') return
  const root = document.documentElement
  if (!root || root.dataset.nativeViewport === 'true') {
    emitIfChanged(readFromDom())
    return
  }
  const orientation = detectOrientationFallback()
  const viewportHeight = window.visualViewport?.height ?? window.innerHeight
  if (baselineHeight === 0 || viewportHeight > baselineHeight) {
    baselineHeight = viewportHeight
  }
  const editableFocused = isEditableElement(document.activeElement)
  const heightDelta = baselineHeight - viewportHeight
  const keyboardOpen = editableFocused && (heightDelta >= 120 || heightDelta / Math.max(1, baselineHeight) >= 0.2)
  const effectiveHeight = keyboardOpen ? baselineHeight : viewportHeight
  const landscapeCompact = orientation === 'landscape' && effectiveHeight < 600

  root.dataset.orientation = orientation
  root.dataset.keyboardOpen = keyboardOpen ? 'true' : 'false'
  root.dataset.landscapeCompact = landscapeCompact ? 'true' : 'false'
  emitIfChanged({ orientation, keyboardOpen, landscapeCompact })
}

export function installAndroidViewportSync(): () => void {
  if (!isAndroid() || typeof window === 'undefined' || typeof document === 'undefined') {
    return () => {}
  }
  if (installed) return () => {}
  installed = true
  baselineHeight = window.visualViewport?.height ?? window.innerHeight
  syncFallbackDataset()

  const root = document.documentElement
  const observer =
    typeof MutationObserver !== 'undefined' && root
      ? new MutationObserver(() => {
          emitIfChanged(readFromDom())
        })
      : null
  observer?.observe(root, {
    attributes: true,
    attributeFilter: ['data-orientation', 'data-keyboard-open', 'data-landscape-compact']
  })

  const onOrientationChange = () => {
    baselineHeight = 0
    syncFallbackDataset()
  }
  const onResizeOrFocus = () => {
    syncFallbackDataset()
  }
  const onFocusOut = () => {
    window.setTimeout(syncFallbackDataset, 60)
  }

  window.addEventListener('orientationchange', onOrientationChange)
  window.addEventListener('resize', onResizeOrFocus)
  window.visualViewport?.addEventListener('resize', onResizeOrFocus)
  document.addEventListener('focusin', onResizeOrFocus, true)
  document.addEventListener('focusout', onFocusOut, true)

  return () => {
    installed = false
    observer?.disconnect()
    window.removeEventListener('orientationchange', onOrientationChange)
    window.removeEventListener('resize', onResizeOrFocus)
    window.visualViewport?.removeEventListener('resize', onResizeOrFocus)
    document.removeEventListener('focusin', onResizeOrFocus, true)
    document.removeEventListener('focusout', onFocusOut, true)
  }
}

export function getAndroidViewportState(): AndroidViewportState {
  if (!isAndroid()) return DEFAULT_STATE
  if (!installed && typeof document !== 'undefined') {
    return readFromDom()
  }
  return currentState
}

function subscribe(listener: () => void) {
  if (isAndroid() && !installed) {
    installAndroidViewportSync()
  }
  listeners.add(listener)
  return () => listeners.delete(listener)
}

export function useAndroidViewportState(): AndroidViewportState {
  return useSyncExternalStore(subscribe, getAndroidViewportState, () => DEFAULT_STATE)
}
