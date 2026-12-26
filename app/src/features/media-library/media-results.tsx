import { useCallback, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { ContextMenu } from '@base-ui/react/context-menu'
import { Disc3, FolderOpen, Heart, ListMusic, Mic2, Music2 } from 'lucide-react'
import { reportCaughtError } from '@/lib/diagnostics'
import { CollectionGridSkeleton, TrackListSkeleton } from '@/components/music/loading'
import { ArtistCard } from '@/features/library/artist/artist-card'
import { isAndroid } from '@/lib/platform'
import { nativeCall, usePlayer, type Track } from '@/lib/player'
import { usePagedList } from '@/lib/use-paged-list'
import { useMusicNavigation, type MusicCollection } from '@/features/workspace/music-navigation'
import { Cover } from '@/components/music/cover'
import { LibraryCoverCard } from '@/components/music/library-cover-card'
import { TrackList } from '@/components/music/track-list'
import { InfiniteLoad } from '@/components/music/infinite-load'
import { ArtistAvatarContextItems } from '@/features/local/artist-avatar/actions'
import {
  loadMediaEntities,
  loadMediaFavorites,
  loadMediaTracks,
  mediaLibraryCacheKey,
  playMediaCollection,
  type MediaLibraryTab
} from './api'
import { mediaLibraryTabKinds, type MediaLibraryProvider } from './providers'

export const LOCAL_TABS = [
  { value: 'song', label: '音乐', icon: Music2 },
  { value: 'artist', label: '艺术家', icon: Mic2 },
  { value: 'album', label: '专辑', icon: Disc3 },
  { value: 'playlist', label: '歌单', icon: ListMusic }
] as const

export const FAVORITE_TAB = { value: 'favorite', label: '喜欢', icon: Heart } as const

export function tabsFor(provider: MediaLibraryProvider | null) {
  if (!provider) return []
  const all = [...LOCAL_TABS, FAVORITE_TAB]
  return mediaLibraryTabKinds(provider).map((kind) => all.find((item) => item.value === kind)!)
}

export function useMediaResults(
  provider: MediaLibraryProvider,
  kind: MediaLibraryTab,
  keyword: string,
  refresh: number
) {
  const loader = useCallback(
    async (offset: number) => {
      const page =
        kind === 'favorite'
          ? await loadMediaFavorites(provider, offset)
          : kind === 'song'
            ? await loadMediaTracks(provider, keyword, offset)
            : await loadMediaEntities(provider, kind, keyword, offset)
      return { ...page, metadata: true as const }
    },
    [provider, kind, keyword, refresh]
  )
  return usePagedList<Track | MusicCollection, true>(
    loader,
    kind === 'song' || kind === 'favorite' ? 100 : 30,
    isTauri(),
    {
      cacheKey: mediaLibraryCacheKey(provider, kind, keyword),
      refreshKey: refresh
    }
  )
}

export interface MediaResultProps {
  provider: MediaLibraryProvider
  sectionTitle?: string
  kind: MediaLibraryTab
  keyword: string
  refresh: number
  onError: (cause: unknown) => void
  onNotice: (message: string) => void
  list: ReturnType<typeof useMediaResults>
}

function emptyMessage(provider: MediaLibraryProvider, kind: MediaLibraryTab, keyword: string) {
  if (keyword) return '没有找到匹配结果'
  if (provider.kind === 'local')
    return kind === 'playlist' ? '创建歌单，整理你喜欢的本地音乐' : '打开音乐文件，或添加音乐文件夹'
  switch (kind) {
    case 'favorite':
      return '还没有喜欢的歌曲。'
    case 'playlist':
      return '这个媒体库还没有歌单。'
    case 'artist':
      return '这个媒体库还没有艺术家。'
    case 'album':
      return '这个媒体库还没有专辑。'
    default:
      return '这个媒体库还没有歌曲。'
  }
}

export function BrowseResults(props: Omit<MediaResultProps, 'list'>) {
  const list = useMediaResults(props.provider, props.kind, props.keyword, props.refresh)
  return <MediaResults {...props} list={list} />
}

export function MediaResults({
  provider,
  sectionTitle,
  kind,
  keyword,
  list,
  onError,
  onNotice
}: MediaResultProps) {
  const { navigate } = useMusicNavigation()
  const player = usePlayer('index', 'queue')
  const [playing, setPlaying] = useState(false)

  async function play(item: MusicCollection) {
    if (playing) return
    setPlaying(true)
    try {
      if (await playMediaCollection(provider, item)) onNotice('已将前 1000 首歌曲加入播放队列。')
    } catch (cause) {
      reportCaughtError('app/src/features/media-library/media-results.tsx', cause)
      onError(cause)
    } finally {
      setPlaying(false)
    }
  }

  const tracks = list.items as Track[]
  const entities = list.items as MusicCollection[]
  const openEntity = (item: MusicCollection) => {
    if (provider.kind === 'local')
      navigate(
        item.kind === 'artist'
          ? 'local-artist'
          : item.kind === 'album'
            ? 'local-album'
            : 'local-playlist',
        '',
        item
      )
    else navigate('collection', '', item)
  }

  if (sectionTitle && !list.items.length && !list.busy && !list.error) return null
  const trackKind = kind === 'song' || kind === 'favorite'
  const content = (
    <>
      {list.busy && !list.items.length ? (
        trackKind ? (
          <TrackListSkeleton online={provider.kind !== 'local'} />
        ) : (
          <CollectionGridSkeleton artist={kind === 'artist'} />
        )
      ) : list.items.length > 0 ? (
        trackKind ? (
          <TrackList
            tracks={tracks}
            hasMore={list.more}
            sortable
            busy={!isTauri()}
            currentKey={player.index === null ? undefined : player.queue[player.index]?.key}
            onPlay={(index, tracks) =>
              void nativeCall('play_queue', {
                keys: tracks
                  .slice(index >= 1000 ? index : 0, (index >= 1000 ? index : 0) + 1000)
                  .map((track) => track.key),
                index: index >= 1000 ? 0 : index
              }).catch(onError)
            }
            onAppend={(track) =>
              void nativeCall('append_queue', { keys: [track.key] })
                .then(() => onNotice('已设为下一首播放。'))
                .catch(onError)
            }
          />
        ) : (
          <div className="library-cover-grid">
            {entities.map((item) => {
              const entryKey = item.reference
                ? JSON.stringify(item.reference)
                : `${item.kind}:${item.localId ?? item.id}`
              const open = () => openEntity(item)
              if (kind === 'artist') {
                const artistId = item.localId ?? String(item.id)
                return (
                  <ArtistCard
                    key={entryKey}
                    name={item.name}
                    cover={item.cover}
                    meta={`${item.trackCount} 首音乐${item.subtitle ? ` · ${item.subtitle}` : ''}`}
                    onOpen={open}
                    menu={
                      provider.kind === 'local' ? (
                        <ArtistAvatarContextItems artistId={artistId} artistName={item.name} />
                      ) : undefined
                    }
                  />
                )
              }
              const card = (
                <LibraryCoverCard
                  key={entryKey}
                  cover={<Cover cover={item.cover} className="aspect-square w-full" />}
                  title={item.name}
                  openLabel={`打开${item.name}`}
                  onOpen={open}
                  busy={playing || !isTauri() || !item.trackCount}
                  onPlay={() => void play(item)}
                  playLabel={`播放${item.name}`}
                  titleClassName={kind === 'playlist' ? 'playlist-title' : undefined}
                  subtitle={
                    <p className="library-cover-subtitle">
                      {item.trackCount} 首音乐{item.subtitle && ` · ${item.subtitle}`}
                    </p>
                  }
                />
              )
              const openFolder =
                provider.kind === 'local' && item.kind === 'album' && !isAndroid() && item.localId
                  ? () =>
                      void nativeCall('open_local_entity_folder', {
                        kind: 'album',
                        id: item.localId
                      }).catch(onError)
                  : undefined
              return openFolder ? (
                <ContextMenu.Root key={entryKey} disabled={isAndroid()}>
                  <ContextMenu.Trigger render={card} />
                  <ContextMenu.Portal>
                    <ContextMenu.Positioner className="z-[70]" sideOffset={4}>
                      <ContextMenu.Popup
                        className="song-context-menu"
                        aria-label={`${item.name} 的菜单`}
                      >
                        <ContextMenu.Item
                          disabled={!isTauri() || !item.trackCount}
                          onClick={openFolder}
                        >
                          <FolderOpen aria-hidden="true" />
                          打开文件所在位置
                        </ContextMenu.Item>
                      </ContextMenu.Popup>
                    </ContextMenu.Positioner>
                  </ContextMenu.Portal>
                </ContextMenu.Root>
              ) : (
                card
              )
            })}
          </div>
        )
      ) : (
        !list.error && (
          <div className="library-empty" role="status">
            {kind === 'favorite' ? <Heart aria-hidden="true" /> : <Music2 aria-hidden="true" />}
            <p>{list.busy ? '正在读取…' : emptyMessage(provider, kind, keyword)}</p>
          </div>
        )
      )}
      <InfiniteLoad more={list.more} busy={list.busy} error={list.error} onLoad={list.loadMore} />
    </>
  )
  return sectionTitle ? (
    <section className="local-result-section">
      <h2 className="mb-4 text-xl font-semibold">{sectionTitle}</h2>
      {content}
    </section>
  ) : (
    content
  )
}
