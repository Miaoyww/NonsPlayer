import type { Track } from '@/lib/player'

function sameCover(a: Track['cover'], b: Track['cover']): boolean {
  if (a === b) return true
  if (typeof a === 'string' || typeof b === 'string' || !a || !b) return false
  return (
    a.original === b.original &&
    a.small === b.small &&
    a.normal === b.normal &&
    a.large === b.large &&
    a.exlarge === b.exlarge
  )
}

function sameRef(
  a?: { source: string; kind: string; id: string } | null,
  b?: { source: string; kind: string; id: string } | null
): boolean {
  if (a === b) return true
  if (!a || !b) return false
  return a.source === b.source && a.kind === b.kind && a.id === b.id
}

function sameSource(a: Track['source'], b: Track['source']): boolean {
  if (a === b) return true
  if (a.kind !== b.kind) return false
  if (a.kind === 'online' && b.kind === 'online') {
    const at = a.track
    const bt = b.track
    return (
      sameRef(at.reference, bt.reference) &&
      at.title === bt.title &&
      at.artist === bt.artist &&
      at.album === bt.album &&
      at.durationMs === bt.durationMs &&
      at.unavailableReason === bt.unavailableReason &&
      sameCover(at.cover, bt.cover)
    )
  }
  if (a.kind === 'local' && b.kind === 'local') {
    return (
      a.path === b.path &&
      a.neteaseId === b.neteaseId &&
      a.cue?.sheetPath === b.cue?.sheetPath &&
      a.cue?.trackNumber === b.cue?.trackNumber &&
      a.cue?.startMs === b.cue?.startMs &&
      a.cue?.endMs === b.cue?.endMs
    )
  }
  return false
}

function sameTrack(a: Track, b: Track): boolean {
  if (a === b) return true
  if (
    a.key !== b.key ||
    a.title !== b.title ||
    a.artist !== b.artist ||
    a.album !== b.album ||
    a.durationMs !== b.durationMs
  ) {
    return false
  }
  if (!sameCover(a.cover, b.cover) || !sameSource(a.source, b.source)) return false
  if (a.aliases !== b.aliases) {
    const aa = a.aliases
    const ba = b.aliases
    if (!aa || !ba || aa.length !== ba.length) return false
    for (let i = 0; i < aa.length; i++) {
      if (aa[i] !== ba[i]) return false
    }
  }
  if (a.artists !== b.artists) {
    const aa = a.artists
    const ba = b.artists
    if (!aa || !ba || aa.length !== ba.length) return false
    for (let i = 0; i < aa.length; i++) {
      if (aa[i].name !== ba[i].name || !sameRef(aa[i].reference, ba[i].reference)) return false
    }
  }
  return true
}

// Preserve unchanged track objects, including repeated occurrences of a song.
export function reconcileTracks(previous: Track[], next: Track[]): Track[] {
  const byKey = new Map<string, { tracks: Track[]; index: number }>()
  for (const track of previous) {
    const bucket = byKey.get(track.key)
    if (bucket) bucket.tracks.push(track)
    else byKey.set(track.key, { tracks: [track], index: 0 })
  }
  const result = next.map((track) => {
    const bucket = byKey.get(track.key)
    const old = bucket?.tracks[bucket.index++]
    return old && sameTrack(old, track) ? old : track
  })
  return result.length === previous.length &&
    result.every((track, index) => track === previous[index])
    ? previous
    : result
}
