import { useSyncExternalStore } from 'react'
import { createProgressChannel } from '@/motion'

/** Shared single-source MotionValue channel (0 = closed, 1 = open) for the Android settings drawer. */
export const settingsDrawerChannel = createProgressChannel(0)
let drawerDragging = false

function syncDraggingAttr(next: boolean) {
  if (typeof document === 'undefined' || !document.documentElement) return
  document.documentElement.dataset.drawerDragging = next ? 'true' : 'false'
}

export function setSettingsDrawerDragging(next: boolean) {
  drawerDragging = next
  syncDraggingAttr(next)
}

export function isSettingsDrawerDragging() {
  return drawerDragging
}

export function resetSettingsDrawer() {
  drawerDragging = false
  syncDraggingAttr(false)
  settingsDrawerChannel.jump(0)
}

/**
 * Lets the workspace swipe tell the settings sheet to open or dismiss.
 *
 * The sheet's open state lives inside `SettingsDialog`, and the gesture runs in a
 * sibling subtree, so a tiny external store keeps the two decoupled instead of
 * threading a callback through the whole workspace. Only the Android sheet reads it;
 * the desktop dialog ignores it.
 *
 * A monotonic counter (not a boolean) is deliberate: the sheet can be closed by its
 * own left-swipe gesture, by the X button, or by the Android back key, and none of
 * those paths should be able to leave the store "stuck open" so the next right-swipe
 * is ignored. Every request is a new value, so `useSyncExternalStore` always emits.
 */
const listeners = new Set<() => void>()
let requestId = 0
let lastHandledRequestId = 0
let dismissId = 0
let openedFromDrawer = false

export function markOpenedFromDrawer() {
  openedFromDrawer = true
}

export function clearOpenedFromDrawer() {
  openedFromDrawer = false
}

export function isOpenedFromDrawer() {
  return openedFromDrawer
}

export function getLastHandledSettingsSheetRequest() {
  return lastHandledRequestId
}

export function recordHandledSettingsSheetRequest(id: number) {
  if (id > lastHandledRequestId) {
    lastHandledRequestId = id
  }
}

export function hasPendingSettingsSheetRequest(): boolean {
  return requestId > 0 && requestId > lastHandledRequestId
}

export function consumeSettingsSheetRequest(): boolean {
  if (requestId > 0 && requestId > lastHandledRequestId) {
    lastHandledRequestId = requestId
    return true
  }
  return false
}

export function resetSettingsSheetStateForTests() {
  requestId = 0
  lastHandledRequestId = 0
  dismissId = 0
  openedFromDrawer = false
  resetSettingsDrawer()
  listeners.clear()
}

function emit() {
  listeners.forEach((listener) => listener())
}

function subscribe(listener: () => void) {
  listeners.add(listener)
  return () => listeners.delete(listener)
}

/** Ask the settings sheet to open. Called by the first-tab right-swipe gesture. */
export function requestSettingsSheet() {
  requestId += 1
  emit()
}

/**
 * Latest open request. Starts at 0 (no request yet); each call to
 * `requestSettingsSheet` increments it. Consumers compare against the previous
 * value in an effect rather than treating it as a boolean open flag.
 */
export function useSettingsSheetRequest() {
  return useSyncExternalStore(
    subscribe,
    () => requestId,
    () => 0
  )
}

/** Ask the settings sheet to close. Called when an edge drag settles back to closed. */
export function dismissSettingsSheet() {
  dismissId += 1
  emit()
}

/**
 * Latest dismiss request. Starts at 0 (no request yet); each call to
 * `dismissSettingsSheet` increments it.
 */
export function useSettingsSheetDismiss() {
  return useSyncExternalStore(
    subscribe,
    () => dismissId,
    () => 0
  )
}
