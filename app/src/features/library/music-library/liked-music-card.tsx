import { Play } from 'lucide-react'
import { ActionButton } from '@/components/music/action-button'
import { TextSkeleton } from '@/components/music/loading'
import { Skeleton } from '@/components/ui/skeleton'
import { CollectionContextMenu } from '@/features/library/collection/collection-actions'
import { PlaylistMenu } from '@/features/library/playlist/playlist-menu'
import { LyricExcerpt } from '@/features/lyrics/lyric-excerpt'
import type { LibrarySummary } from '@/features/library/shared/library-api'
import type { MusicCollection } from '@/features/workspace/music-navigation'
import type { Track } from '@/lib/player'

export function LikedMusicCard({
  liked,
  signedIn,
  summary,
  summaryBusy,
  summaryError,
  accountLoading,
  featuredTracks,
  playing,
  onOpen,
  onPlay,
  onError
}: {
  liked?: MusicCollection | null
  signedIn: boolean
  summary?: LibrarySummary
  summaryBusy: boolean
  summaryError?: string
  accountLoading: boolean
  featuredTracks: Track[]
  playing: boolean
  onOpen: (collection: MusicCollection) => void
  onPlay: (collection: MusicCollection, key?: string) => void
  onError: (error: unknown) => void
}) {
  const collection = liked ? { ...liked, name: '我喜欢的音乐', liked: true } : undefined
  return (
    <CollectionContextMenu
      item={collection}
      busy={playing}
      render={<div className="library-liked-card" />}
    >
      <button
        className="library-liked-open"
        aria-label="打开我喜欢的音乐"
        disabled={!collection}
        onClick={() => collection && onOpen(collection)}
      >
        <div className="library-liked-top">
          {summaryBusy || accountLoading ? (
            <TextSkeleton />
          ) : (
            <LyricExcerpt
              tracks={featuredTracks}
              enabled={signedIn && !summaryBusy && !!(summary || summaryError)}
            />
          )}
        </div>
        <div>
          <h2>我喜欢的音乐</h2>
          <div className="library-liked-count">
            {summaryBusy || accountLoading ? (
              <Skeleton className="h-4 w-20" />
            ) : summaryError || summary?.likedError ? (
              '暂时无法读取'
            ) : liked ? (
              `${liked.trackCount} 首歌`
            ) : signedIn ? (
              '还没有喜欢的音乐'
            ) : (
              '登录后收藏你的音乐'
            )}
          </div>
        </div>
      </button>
      <ActionButton
        size="icon-lg"
        className="library-liked-play"
        aria-label="播放我喜欢的音乐"
        disabled={playing || !collection || !summary?.likedTracks.length}
        onClick={() => collection && onPlay(collection, summary?.likedTracks[0]?.key)}
        title="播放收藏（最多 1000 首）"
      >
        <Play aria-hidden="true" />
      </ActionButton>
      {collection && (
        <div className="library-liked-more">
          <PlaylistMenu collection={collection} busy={playing} onError={onError} compact />
        </div>
      )}
    </CollectionContextMenu>
  )
}
