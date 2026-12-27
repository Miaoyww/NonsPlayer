import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { useEffect } from 'react'
import { startAccountStoreSync } from '@/features/account/account'
import {
  applyNonsAccountAuthResult,
  getNonsAccountSnapshot,
  refreshNonsAccount,
  subscribeNonsAccount,
  type AuthResult
} from '@/features/account/nons-account-store'
import {
  applyNonsSyncSnapshot,
  refreshNonsSync,
  resetNonsSync,
  type AccountSyncSnapshot
} from '@/features/account/nons-sync-store'
import { ensureFavoritesEventSubscription } from '@/lib/favorites-store'
import { initializeSettingsStore } from '@/lib/settings-store'

/**
 * Single top-level bootstrap hook. Subscribes directly to external stores and
 * backend events without holding reactive state in App, so store updates never
 * re-render the root component tree.
 */
export function useAppBootstrap() {
  useEffect(() => {
    void initializeSettingsStore()
    void ensureFavoritesEventSubscription()
    const stopAccountSync = startAccountStoreSync()

    let disposed = false
    let stopAuth: (() => void) | undefined
    let syncListening = false
    let syncEpoch = 0
    let stopSync: (() => void) | undefined

    const stopSyncListener = () => {
      syncListening = false
      syncEpoch += 1
      stopSync?.()
      stopSync = undefined
    }

    const syncNonsAccount = () => {
      if (disposed) return
      if (!isTauri() || getNonsAccountSnapshot().status !== 'authenticated') {
        stopSyncListener()
        resetNonsSync()
        return
      }
      if (syncListening) return
      syncListening = true
      const epoch = ++syncEpoch
      void refreshNonsSync()
      void listen<AccountSyncSnapshot>('account-sync-updated', ({ payload }) => {
        if (!disposed && epoch === syncEpoch) applyNonsSyncSnapshot(payload)
      }).then((unlisten) => {
        if (disposed || epoch !== syncEpoch) unlisten()
        else stopSync = unlisten
      })
    }

    const stopNonsAccount = subscribeNonsAccount(syncNonsAccount)
    syncNonsAccount()
    void refreshNonsAccount(true)

    if (isTauri()) {
      void listen<AuthResult>('nons-auth-result', ({ payload }) => {
        if (!disposed) applyNonsAccountAuthResult(payload)
      }).then((unlisten) => {
        if (disposed) unlisten()
        else stopAuth = unlisten
      })
    }

    return () => {
      disposed = true
      stopNonsAccount()
      stopSyncListener()
      stopAuth?.()
      stopAccountSync()
    }
  }, [])
}
