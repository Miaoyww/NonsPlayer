import { onlineReference } from '@/features/music/references'
import type { FavoriteChange } from '@/features/music/change-events'
import type { Track } from '@/lib/player'
import type { EntityRef } from '@/features/music/types'
import type { LibrarySummary } from './library-api'

export function isFavoriteTrack(track: Track, reference: EntityRef) {
  const current = onlineReference(track)
  return (
    current?.source === reference.source &&
    current.kind === reference.kind &&
    current.id === reference.id
  )
}

export function applyFavoriteToSummary(summary: LibrarySummary, change: FavoriteChange) {
  if (summary.profile.reference.source !== change.source || !summary.likedPlaylist) return summary
  const present = summary.likedTracks.some((track) => isFavoriteTrack(track, change.track))
  if (change.liked && present) return summary
  if (!change.liked && !present) {
    const trackCount = Math.max(0, summary.likedPlaylist.trackCount - 1)
    return trackCount === summary.likedPlaylist.trackCount
      ? summary
      : { ...summary, likedPlaylist: { ...summary.likedPlaylist, trackCount } }
  }
  const trackCount = change.liked
    ? summary.likedPlaylist.trackCount + 1
    : Math.max(0, summary.likedPlaylist.trackCount - 1)
  return {
    ...summary,
    likedPlaylist: { ...summary.likedPlaylist, trackCount },
    likedTracks: change.liked
      ? summary.likedTracks
      : summary.likedTracks.filter((track) => !isFavoriteTrack(track, change.track))
  }
}
