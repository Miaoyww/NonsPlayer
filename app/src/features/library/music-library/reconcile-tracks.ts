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

function sameStringArray(a?: readonly string[], b?: readonly string[]): boolean {
  if (a === b) return true
  if (!a || !b || a.length !== b.length) return false
  for (let i = 0; i < a.length; i++) {
    if (a[i] !== b[i]) return false
  }
  return true
}

function sameArtists(
  a?: readonly { name: string; reference?: { source: string; kind: string; id: string } | null }[],
  b?: readonly { name: string; reference?: { source: string; kind: string; id: string } | null }[]
): boolean {
  if (a === b) return true
  if (!a || !b || a.length !== b.length) return false
  for (let i = 0; i < a.length; i++) {
    if (a[i].name !== b[i].name || !sameRef(a[i].reference, b[i].reference)) return false
  }
  return true
}

function sameRefs(
  a?: readonly { source: string; kind: string; id: string }[],
  b?: readonly { source: string; kind: string; id: string }[]
): boolean {
  if (a === b) return true
  if (!a || !b || a.length !== b.length) return false
  for (let i = 0; i < a.length; i++) {
    if (!sameRef(a[i], b[i])) return false
  }
  return true
}

function sameLyricIdentifiers(
  a?: readonly { kind: string; id: string }[],
  b?: readonly { kind: string; id: string }[]
): boolean {
  if (a === b) return true
  if (!a || !b || a.length !== b.length) return false
  for (let i = 0; i < a.length; i++) {
    if (a[i].kind !== b[i].kind || a[i].id !== b[i].id) return false
  }
  return true
}

function sameSource(a: Track['source'], b: Track['source']): boolean {
  if (a === b) return true
  if (a.kind !== b.kind) return false
  if (a.kind === 'online' && b.kind === 'online') {
    const at = a.track
    const bt = b.track
    return (
      sameRef(at.reference, bt.reference) &&
      sameRef(at.albumReference, bt.albumReference) &&
      at.title === bt.title &&
      at.artist === bt.artist &&
      at.album === bt.album &&
      at.durationMs === bt.durationMs &&
      at.unavailableReason === bt.unavailableReason &&
      sameCover(at.cover, bt.cover) &&
      sameStringArray(at.aliases, bt.aliases) &&
      sameArtists(at.artists, bt.artists) &&
      sameRefs(at.associations, bt.associations) &&
      sameLyricIdentifiers(at.lyricIdentifiers, bt.lyricIdentifiers)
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
  return (
    sameCover(a.cover, b.cover) &&
    sameSource(a.source, b.source) &&
    sameStringArray(a.aliases, b.aliases) &&
    sameArtists(a.artists, b.artists)
  )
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
