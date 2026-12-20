import { invoke, isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { useEffect, useSyncExternalStore, type ReactNode } from 'react'
import { reportCaughtError } from '@/lib/diagnostics'
import { getNonsAccountSnapshot, useNonsAccount } from './nons-account-store'

export type ListeningDay = {
  day: string
  plays: number
  seconds: number
}

export type AccountSyncSnapshot = {
  playlistsUpdatedAt: number
  listeningDays: ListeningDay[]
}

type SyncSnapshot = {
  status: 'idle' | 'syncing' | 'ready' | 'error'
  data: AccountSyncSnapshot | null
  syncedAt?: number
  error?: string
}

const idleSnapshot: SyncSnapshot = { status: 'idle', data: null }
const listeners = new Set<() => void>()
let snapshot: SyncSnapshot = idleSnapshot
let inFlight: Promise<void> | undefined
let generation = 0

function publish(next: SyncSnapshot) {
  snapshot = next
  listeners.forEach((notify) => notify())
}

function subscribe(listener: () => void) {
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
  }
}

function messageOf(cause: unknown) {
  return cause instanceof Error ? cause.message : String(cause)
}

export function applyNonsSyncSnapshot(data: AccountSyncSnapshot) {
  publish({ status: 'ready', data, syncedAt: Date.now() })
}

export function resetNonsSync() {
  generation += 1
  inFlight = undefined
  publish(idleSnapshot)
}

export async function refreshNonsSync() {
  if (!isTauri() || getNonsAccountSnapshot().status !== 'authenticated') {
    if (getNonsAccountSnapshot().status === 'anonymous') resetNonsSync()
    return
  }
  if (inFlight) return inFlight
  const current = generation
  publish({ ...snapshot, status: 'syncing', error: undefined })
  inFlight = invoke<AccountSyncSnapshot>('account_sync')
    .then((data) => {
      if (current === generation && getNonsAccountSnapshot().status === 'authenticated')
        applyNonsSyncSnapshot(data)
    })
    .catch((cause) => {
      reportCaughtError('app/src/features/account/nons-sync-store.ts', cause, {
        level: 'warn'
      })
      if (current === generation) publish({ ...snapshot, status: 'error', error: messageOf(cause) })
    })
    .finally(() => {
      if (current === generation) inFlight = undefined
    })
  return inFlight
}

export function useNonsAccountSync() {
  return useSyncExternalStore(subscribe, () => snapshot)
}

export function NonsSyncProvider({ children }: { children: ReactNode }) {
  const account = useNonsAccount()
  useEffect(() => {
    if (!isTauri() || account.status !== 'authenticated') {
      resetNonsSync()
      return
    }
    let disposed = false
    let stop: (() => void) | undefined
    void refreshNonsSync()
    const interval = window.setInterval(() => void refreshNonsSync(), 60_000)
    const refreshOnFocus = () => void refreshNonsSync()
    window.addEventListener('focus', refreshOnFocus)
    void listen<AccountSyncSnapshot>('account-sync-updated', ({ payload }) => {
      if (!disposed) applyNonsSyncSnapshot(payload)
    }).then((unlisten) => {
      if (disposed) unlisten()
      else stop = unlisten
    })
    return () => {
      disposed = true
      window.clearInterval(interval)
      window.removeEventListener('focus', refreshOnFocus)
      stop?.()
    }
  }, [account.status])
  return children
}
