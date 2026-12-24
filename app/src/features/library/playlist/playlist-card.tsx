import { AggregateCover } from '@/features/aggregate/aggregate-cover'
import {
  useAggregateReplacement,
  aggregateCollection
} from '@/features/aggregate/aggregate-library'
import { CollectionContextMenu } from '@/features/library/collection/collection-actions'
import { PlaylistMenu } from '@/features/library/playlist/playlist-menu'
import { Play } from 'lucide-react'
import { Cover } from '@/components/music/cover'
import { LibraryCoverCard } from '@/components/music/library-cover-card'
import type { MusicCollection } from '@/features/workspace/music-navigation'
import { isAndroid } from '@/lib/platform'

export function formatPlayCount(value: number) {
  if (value >= 100_000_000) return `${+(value / 100_000_000).toFixed(1)}亿`
  if (value >= 10_000) return `${+(value / 10_000).toFixed(1)}万`
  return Math.floor(value).toLocaleString('zh-CN')
}

export function PlaylistCard({
  item,
  busy,
  showPlayCount = true,
  sourceName,
  onOpen,
  onPlay
}: {
  item: MusicCollection
  busy: boolean
  showPlayCount?: boolean
  sourceName?: string
  onOpen: (item: MusicCollection) => void
  onPlay: (item: MusicCollection) => void
}) {
  const replacement = useAggregateReplacement()(item)
  if (replacement) item = { ...aggregateCollection(replacement), reference: item.reference }
  return (
    <CollectionContextMenu
      item={item}
      busy={busy}
      render={
        <LibraryCoverCard
          cover={
            replacement ? (
              <AggregateCover playlist={replacement} />
            ) : (
              <Cover cover={item.cover} className="aspect-square w-full" />
            )
          }
          title={item.name}
          openLabel={`打开 ${item.name}`}
          onOpen={() => onOpen(item)}
          busy={busy}
          onPlay={() => onPlay(item)}
          playLabel={`播放 ${item.name}`}
          playTitle={replacement ? '播放整个聚合歌单' : '播放歌单（最多 1000 首）'}
          titleClassName="playlist-title"
          media={
            showPlayCount && item.playCount != null ? (
              <span className="playlist-play-count" aria-label={`${item.playCount} 次播放`}>
                <Play aria-hidden="true" />
                {formatPlayCount(item.playCount)}
              </span>
            ) : undefined
          }
          menu={
            isAndroid() && !item.localId && item.playlistType !== 'aggregate' ? (
              <PlaylistMenu collection={item} busy={busy} compact />
            ) : undefined
          }
        />
      }
    >
      {item.subtitle && (
        <p className="library-cover-subtitle" title={item.subtitle}>
          {item.kind === 'playlist' ? 'by ' : ''}
          {item.subtitle}
        </p>
      )}
      {sourceName && <p className="library-cover-subtitle">{sourceName}</p>}
    </CollectionContextMenu>
  )
}
