import { CollectionContextMenu } from '@/features/library/collection/collection-actions'
import { Cover } from '@/components/music/cover'
import { formatReleaseDate } from '@/components/music/music-links'
import { LibraryCoverCard } from '@/components/music/library-cover-card'
import type { MusicCollection } from '@/features/workspace/music-navigation'

export function AlbumCard({
  item,
  busy,
  sourceName,
  onOpen,
  onPlay
}: {
  item: MusicCollection
  busy: boolean
  sourceName?: string
  onOpen: (item: MusicCollection) => void
  onPlay: (item: MusicCollection) => void
}) {
  return (
    <CollectionContextMenu
      item={item}
      busy={busy}
      render={
        <LibraryCoverCard
          className="album-card"
          cover={<Cover cover={item.cover} className="aspect-square w-full" />}
          title={item.name}
          openLabel={`打开专辑 ${item.name}`}
          onOpen={() => onOpen(item)}
          busy={busy}
          onPlay={() => onPlay(item)}
          playLabel={`播放专辑 ${item.name}`}
        />
      }
    >
      <div className="library-cover-subtitle">
        {item.trackCount} 首 · {formatReleaseDate(item.publishedAt)}
      </div>
      {sourceName && <p className="library-cover-subtitle">{sourceName}</p>}
    </CollectionContextMenu>
  )
}
