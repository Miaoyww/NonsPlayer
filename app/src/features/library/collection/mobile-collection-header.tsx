import { Play } from 'lucide-react'
import { ActionButton } from '@/components/music/action-button'
import { Cover } from '@/components/music/cover'
import { ArtistLinks } from '@/components/music/music-links'
import type { CollectionHeaderProps } from './collection-header'
import { CollectionKind } from './collection-kind'
import { CollectionSearch } from './collection-content'
import { DetailDescription } from './detail-description'
import { DetailHeader } from './detail-header'

export function MobileCollectionHeader({
  collection,
  description,
  total,
  busy,
  disabled,
  onPlay,
  cover,
  actions,
  kindLabel,
  credits,
  metadata,
  status
}: CollectionHeaderProps) {
  const author =
    credits ??
    (collection.kind === 'album' && (collection.artists?.length || collection.subtitle) ? (
      <ArtistLinks artists={collection.artists} name={collection.subtitle} />
    ) : collection.kind === 'playlist' && collection.creatorId !== undefined ? (
      collection.subtitle.trim()
    ) : undefined)
  return (
    <DetailHeader
      className="library-collection-header mobile-collection-header"
      data-kind={collection.kind}
    >
      <div className="mobile-collection-summary">
        {cover ?? (
          <Cover
            size="large"
            priority="high"
            cover={collection.cover}
            className={`library-detail-cover ${collection.kind === 'artist' ? 'rounded-full' : 'rounded-xl'}`}
          />
        )}
        <div className="library-detail-info">
          <CollectionKind collection={collection} label={kindLabel} />
          <h1
            className={`library-detail-title${collection.kind === 'playlist' ? ' playlist-title' : ''}`}
          >
            {collection.name}
          </h1>
          <div className="library-detail-meta">
            {author && <span className="mobile-collection-author">by {author}</span>}
            <span>
              {total} 首{collection.kind === 'artist' ? '热门歌曲' : ''}
            </span>
            {metadata}
          </div>
          <DetailDescription description={description} />
        </div>
      </div>
      <div className="mobile-collection-actions">
        {status && <div className="mobile-collection-status">{status}</div>}
        <div className="library-detail-actions">
          <ActionButton
            variant="secondary"
            className="library-detail-play"
            disabled={disabled}
            onClick={onPlay}
          >
            <Play aria-hidden="true" />
            {busy ? '正在加载…' : '播放'}
          </ActionButton>
          {actions}
          <CollectionSearch />
        </div>
      </div>
    </DetailHeader>
  )
}
