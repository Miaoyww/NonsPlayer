import type { ComponentProps } from 'react'
import { TrackList } from '@/components/music/track-list'
import type { Track } from '@/lib/player'

type Props = Omit<ComponentProps<typeof TrackList>, 'sortable' | 'onAppend'> & {
  onAppend: (track: Track) => void
}

export function PlaylistTrackList({ onAppend, ...props }: Props) {
  return <TrackList {...props} sortable onAppend={onAppend} />
}
