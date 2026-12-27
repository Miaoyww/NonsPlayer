import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { useEffect } from 'react'
import {
  applyNonsAccountAuthResult,
  refreshNonsAccount,
  useNonsAccount,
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
 * Single top-level bootstrap hook replacing empty Settings/Favorites/NonsAccount/NonsSync
 * Provider wrappers. Subscribes once to backend events and keeps external stores synced.
 */
export function useAppBootstrap() {
  const account = useNonsAccount()

  useEffect(() => {
    void initializeSettingsStore()
    void ensureFavoritesEventSubscription()

    let disposed = false
    let stop: (() => void) | undefined
    void refreshNonsAccount(true)
    if (!isTauri()) return

    void listen<AuthResult>('nons-auth-result', ({ payload }) => {
      if (!disposed) applyNonsAccountAuthResult(payload)
    }).then((unlisten) => {
      if (disposed) unlisten()
      else stop = unlisten
    })

    return () => {
      disposed = true
      stop?.()
    }
  }, [])

  useEffect(() => {
    if (!isTauri() || account.status !== 'authenticated') {
      resetNonsSync()
      return
    }
    let disposed = false
    let stop: (() => void) | undefined
    void refreshNonsSync()
    void listen<AccountSyncSnapshot>('account-sync-updated', ({ payload }) => {
      if (!disposed) applyNonsSyncSnapshot(payload)
    }).then((unlisten) => {
      if (disposed) unlisten()
      else stop = unlisten
    })
    return () => {
      disposed = true
      stop?.()
    }
  }, [account.status])
}
