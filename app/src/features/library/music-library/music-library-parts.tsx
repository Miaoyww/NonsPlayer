import { RefreshCw } from 'lucide-react'
import { ErrorNotice } from '@/components/error-notice'
import { FindSongGrid } from '@/components/music/list-find'
import { SongGridSkeleton } from '@/components/music/loading'
import { TrackArtists } from '@/components/music/music-links'
import { AlbumCard } from '@/features/library/album/album-card'
import { ArtistCard } from '@/features/library/artist/artist-card'
import { PlaylistCard } from '@/features/library/playlist/playlist-card'
import { SongContextMenu } from '@/components/music/song-actions'
import { TrackTitle } from '@/components/music/track-title'
import { ActionButton } from '@/components/music/action-button'
import { Cover } from '@/components/music/cover'
import { PlayingIndicator } from '@/components/music/playing-indicator'
import type { Track } from '@/lib/player'
import type { LibrarySummary } from '@/features/library/shared/library-api'
import type { MusicCollection } from '@/features/workspace/music-navigation'

export const PLAYLIST_FILTERS = [
  { value: 'all', label: '全部歌单' },
  { value: 'mine', label: '创建的歌单' },
  { value: 'liked', label: '收藏的歌单' }
]

export function LibraryCollectionCards({
  items,
  busy,
  includeArtists = false,
  onOpen,
  onPlay
}: {
  items: MusicCollection[]
  busy: boolean
  includeArtists?: boolean
  onOpen: (item: MusicCollection) => void
  onPlay: (item: MusicCollection) => void
}) {
  return (
    <div
      className={
        includeArtists && items[0]?.kind === 'artist'
          ? 'library-cover-grid'
          : 'discover-playlist-grid'
      }
    >
      {items.map((item) =>
        item.kind === 'album' ? (
          <AlbumCard
            key={`${item.kind}:${item.id}`}
            item={item}
            busy={busy}
            onOpen={onOpen}
            onPlay={onPlay}
          />
        ) : includeArtists && item.kind === 'artist' ? (
          <ArtistCard
            key={`${item.kind}:${item.id}`}
            name={item.name}
            cover={item.cover}
            meta={item.subtitle}
            onOpen={() => onOpen(item)}
          />
        ) : (
          <PlaylistCard
            key={`${item.kind}:${item.id}`}
            item={item}
            busy={busy}
            onOpen={onOpen}
            onPlay={onPlay}
          />
        )
      )}
    </div>
  )
}

export function LibraryFeaturedSongs({
  signedIn,
  accountLoading,
  summary,
  summaryBusy,
  summaryError,
  liked,
  featuredTracks,
  playing,
  currentKey,
  canEditLiked,
  onLogin,
  onRetry,
  onPlay,
  onRemove
}: {
  signedIn: boolean
  accountLoading: boolean
  summary?: LibrarySummary
  summaryBusy: boolean
  summaryError?: string
  liked?: MusicCollection | null
  featuredTracks: Track[]
  playing: boolean
  currentKey?: string
  canEditLiked: boolean
  onLogin: () => void
  onRetry: () => void
  onPlay: (item: MusicCollection, key: string) => void
  onRemove: (item: MusicCollection, track: Track) => Promise<void>
}) {
  if (!signedIn && !accountLoading) {
    return (
      <div className="library-empty">
        <p>登录音乐账号，找回你喜欢的旋律。</p>
        <ActionButton variant="secondary" onClick={onLogin}>
          登录账号
        </ActionButton>
      </div>
    )
  }
  if (summaryError || summary?.likedError) {
    return (
      <div className="library-empty text-destructive">
        <ErrorNotice error={summaryError ?? summary?.likedError} />
        <ActionButton size="sm" variant="ghost" onClick={onRetry}>
          <RefreshCw aria-hidden="true" />
          重试
        </ActionButton>
      </div>
    )
  }
  if (summaryBusy || accountLoading) {
    return <SongGridSkeleton />
  }
  if (!featuredTracks.length) {
    return <p className="library-empty text-muted-foreground">喜欢的歌曲会出现在这里。</p>
  }
  return (
    <FindSongGrid
      tracks={featuredTracks}
      busy={playing}
      onPlay={(track) => {
        if (liked) onPlay(liked, track.key)
      }}
    >
      {featuredTracks.map((track) => (
        <SongContextMenu
          key={track.key}
          track={track}
          onPlay={() => {
            if (liked) onPlay(liked, track.key)
          }}
          removeLabel="从歌单删除"
          onRemove={canEditLiked && liked ? () => onRemove(liked, track) : undefined}
          render={
            <div
              role="group"
              onClick={(event) => {
                if (liked && !(event.target as HTMLElement).closest('button'))
                  onPlay(liked, track.key)
              }}
              onKeyDown={(event) => {
                if (
                  liked &&
                  event.target === event.currentTarget &&
                  ['Enter', ' '].includes(event.key)
                ) {
                  event.preventDefault()
                  onPlay(liked, track.key)
                }
              }}
              className="library-song"
              data-current={track.key === currentKey}
              title={`${track.title} · ${track.artist}`}
            />
          }
        >
          <button
            type="button"
            aria-label={`播放 ${track.title}`}
            onClick={() => {
              if (liked) onPlay(liked, track.key)
            }}
          >
            <Cover size="small" cover={track.cover} className="size-10" />
          </button>
          <div className="min-w-0 flex-1">
            <button
              type="button"
              className="block max-w-full truncate text-left font-semibold"
              onClick={() => {
                if (liked) onPlay(liked, track.key)
              }}
            >
              <TrackTitle track={track} />
            </button>
            <p className="truncate text-xs opacity-75">
              <TrackArtists track={track} />
            </p>
          </div>
          {track.key === currentKey && <PlayingIndicator />}
        </SongContextMenu>
      ))}
    </FindSongGrid>
  )
}
