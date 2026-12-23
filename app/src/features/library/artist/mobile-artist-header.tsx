import type { ReactNode } from 'react'
import { Cover } from '@/components/music/cover'
import { PlayButton } from '@/components/music/play-button'
import { DetailDescription } from '@/features/library/collection/detail-description'
import { DetailHeader } from '@/features/library/collection/detail-header'
import type { MusicCollection } from '@/features/workspace/music-navigation'

export function MobileArtistHeader({
  artist,
  albumCount,
  description,
  cover,
  actions,
  disabled,
  onPlay
}: {
  artist: MusicCollection
  albumCount?: number | null
  description?: string | null
  cover?: ReactNode
  actions?: ReactNode
  disabled: boolean
  onPlay: () => void
}) {
  return (
    <DetailHeader className="library-collection-header mobile-collection-header">
      <div className="mobile-collection-summary">
        {cover ?? (
          <Cover
            size="large"
            priority="high"
            cover={artist.cover}
            className="library-detail-cover rounded-full"
          />
        )}
        <div className="library-detail-info">
          <h1 className="library-detail-title">{artist.name}</h1>
          <div className="library-detail-meta">
            <span>{artist.trackCount} 首歌曲</span>
            {albumCount != null && <span>{albumCount} 张专辑</span>}
          </div>
          <DetailDescription description={description} />
        </div>
      </div>
      <div className="mobile-collection-actions">
        <div className="library-detail-actions">
          <PlayButton className="library-detail-play" disabled={disabled} onClick={onPlay} />
          {actions}
        </div>
      </div>
    </DetailHeader>
  )
}
