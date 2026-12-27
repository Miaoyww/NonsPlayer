import {
  getSetting,
  getSettingsStatus,
  removeSetting,
  setSetting,
  subscribeSetting,
  subscribeSettingsStatus
} from '@/lib/settings-store'

const completedKey = 'nons-welcome-completed-v1'
export const openWelcomeEvent = 'nons-open-welcome'

export function hasCompletedWelcome() {
  return getSetting(completedKey) === 'true'
}

export function shouldOpenWelcome() {
  const status = typeof getSettingsStatus === 'function' ? getSettingsStatus() : 'ready'
  if (status !== 'ready') return false
  return !hasCompletedWelcome()
}

export function subscribeWelcomeState(listener: () => void) {
  const stopKey = subscribeSetting(completedKey, listener)
  const stopStatus =
    typeof subscribeSettingsStatus === 'function' ? subscribeSettingsStatus(listener) : undefined
  return () => {
    stopKey()
    stopStatus?.()
  }
}

export function markWelcomeCompleted() {
  void setSetting(completedKey, 'true')
}

export function reopenWelcome() {
  void removeSetting(completedKey)
  window.dispatchEvent(new Event(openWelcomeEvent))
}
