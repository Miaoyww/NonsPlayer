let enabled = false
const listeners = new Set<() => void>()

export function getAutostartEnabled() {
  return enabled
}

export function setAutostartEnabled(value: boolean) {
  if (enabled === value) return
  enabled = value
  for (const listener of listeners) listener()
}

export function subscribeAutostartEnabled(listener: () => void) {
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
  }
}
