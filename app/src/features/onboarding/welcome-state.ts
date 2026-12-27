import { getSetting, removeSetting, setSetting } from '@/lib/settings-store'

const completedKey = 'nons-welcome-completed-v1'
export const openWelcomeEvent = 'nons-open-welcome'

export function hasCompletedWelcome() {
  return getSetting(completedKey) === 'true'
}

export function markWelcomeCompleted() {
  void setSetting(completedKey, 'true')
}

export function reopenWelcome() {
  void removeSetting(completedKey)
  window.dispatchEvent(new Event(openWelcomeEvent))
}
