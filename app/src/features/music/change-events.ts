import type { EntityRef } from './types'

export type MusicWriteChange =
  | { operation: 'setFavorite'; source: string; track: EntityRef; liked: boolean }
  | {
      operation: 'playlistTrack'
      source: string
      playlist: EntityRef
      track: EntityRef
      add: boolean
    }
  | { operation: 'createPlaylist'; source: string }
  | { operation: 'updatePlaylist' | 'deletePlaylist'; source: string; playlist: EntityRef }
  | { operation: 'dislike'; source: string; track: EntityRef }

export interface FavoriteChange {
  source: string
  track: EntityRef
  liked: boolean
}

const favoriteListeners = new Set<(change: FavoriteChange) => void>()

export function subscribeFavoriteChanges(listener: (change: FavoriteChange) => void) {
  favoriteListeners.add(listener)
  return () => {
    favoriteListeners.delete(listener)
  }
}

export function publishFavoriteChange(change: FavoriteChange) {
  for (const listener of [...favoriteListeners]) listener(change)
}
