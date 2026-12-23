import { useEffect, useSyncExternalStore } from 'react'

const owners = new Set<symbol>()
const listeners = new Set<() => void>()

function emit() {
  if (typeof document !== 'undefined' && document.documentElement) {
    document.documentElement.dataset.mobileBatch = owners.size > 0 ? 'true' : 'false'
  }
  for (const listener of listeners) listener()
}

function subscribe(listener: () => void) {
  listeners.add(listener)
  return () => listeners.delete(listener)
}

function snapshot() {
  return owners.size > 0
}

/** Registers an active mobile batch selection so the playback bar can hide. */
export function useMobileBatchOwner(active: boolean) {
  useEffect(() => {
    if (!active) return
    const owner = Symbol('mobile-batch')
    owners.add(owner)
    emit()
    return () => {
      owners.delete(owner)
      emit()
    }
  }, [active])
}

export function useMobileBatchActive() {
  return useSyncExternalStore(subscribe, snapshot, () => false)
}
