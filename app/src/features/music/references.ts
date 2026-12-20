import type { Track } from '@/lib/player'
import type { EntityRef } from './types'
export function onlineReference(track: Track): EntityRef | null {
  if (track.source.kind === 'online') return track.source.track.reference
  return null
}
export function favoriteId(
  track: Track,
  account?: import('./types').AccountRef
): string | undefined {
  const reference = onlineReference(track)
  return reference && reference.source === account?.source ? reference.id : undefined
}
export interface FavoriteNotificationMeta {
  title: string
  artist: string
  cover?: string
}
export function favoriteNotificationMeta(track: Track): FavoriteNotificationMeta {
  const cover = track.cover
  return {
    title: track.title,
    artist: track.artist,
    cover:
      typeof cover === 'string'
        ? cover || undefined
        : cover?.normal || cover?.small || cover?.original || undefined
  }
}
export function collectionReference(
  value: import('@/features/workspace/music-navigation').MusicCollection
): EntityRef {
  const reference = optionalCollectionReference(value)
  if (!reference) throw new Error('收藏缺少来源引用')
  return reference
}
export function optionalCollectionReference(
  value: import('@/features/workspace/music-navigation').MusicCollection
): EntityRef | null {
  return value.reference
}
