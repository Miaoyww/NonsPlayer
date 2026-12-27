import { isTauri } from '@tauri-apps/api/core'
import { reportCaughtError } from '@/lib/diagnostics'
import { ipc, ipcEvents, type FavoritesChangedEvent_Serialize } from '@/lib/ipc'

export interface FavoritesSnapshotData {
  source: string
  ids: Set<string>
  syncedAt: number
  complete: boolean
}

type FavoritesChangeListener = (event: FavoritesChangedEvent_Serialize) => void

const changeListeners = new Set<FavoritesChangeListener>()
let eventCleanup: (() => void) | undefined
let subscribePromise: Promise<void> | undefined

export function ensureFavoritesEventSubscription(): Promise<void> {
  if (!isTauri()) return Promise.resolve()
  if (subscribePromise) return subscribePromise
  subscribePromise = ipcEvents.favoritesChangedEvent
    .listen(({ payload }) => {
      for (const listener of [...changeListeners]) listener(payload)
    })
    .then((unlisten) => {
      eventCleanup?.()
      eventCleanup = unlisten
    })
    .catch((cause) => {
      subscribePromise = undefined
      reportCaughtError('favorites.subscribe', cause)
    })
  return subscribePromise
}

export function subscribeFavoritesChanged(listener: FavoritesChangeListener): () => void {
  void ensureFavoritesEventSubscription()
  changeListeners.add(listener)
  return () => {
    changeListeners.delete(listener)
  }
}

export async function loadFavoritesSnapshot(source: string): Promise<FavoritesSnapshotData | null> {
  if (!isTauri()) return null
  try {
    const snapshot = await ipc.favoritesSnapshot(source)
    if (!snapshot.state && snapshot.trackIds.length === 0) return null
    return {
      source: snapshot.source,
      ids: new Set(snapshot.trackIds),
      syncedAt: snapshot.state?.syncedAt ?? 0,
      complete: snapshot.state?.complete ?? false
    }
  } catch (cause) {
    reportCaughtError('favorites.snapshot.read', cause, { level: 'warn' })
    return null
  }
}

export async function replaceFavoritesSnapshot(
  source: string,
  trackIds: ReadonlySet<string>,
  syncedAt: number,
  complete = true
): Promise<void> {
  if (!isTauri() || trackIds.size > 100_000) return
  try {
    await ipc.favoritesReplace(source, [...trackIds], syncedAt, complete)
  } catch (cause) {
    reportCaughtError('favorites.replace', cause, { level: 'warn' })
  }
}

export async function setFavoriteTrackState(
  source: string,
  trackId: string,
  liked: boolean
): Promise<void> {
  if (!isTauri()) return
  try {
    await ipc.favoritesSetTrack(source, trackId, liked)
  } catch (cause) {
    reportCaughtError('favorites.setTrack', cause, { level: 'warn' })
  }
}

export function disposeFavoritesStore() {
  eventCleanup?.()
  eventCleanup = undefined
  subscribePromise = undefined
}
