import { useCallback, useEffect, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { FolderOpen } from 'lucide-react'
import { presentationKey } from '@/lib/runtime-cache'
import { reportCaughtError } from '@/lib/diagnostics'
import { TrackListSkeleton } from '@/components/music/loading'
import { CollectionContent } from '@/features/library/collection/collection-content'
import { CollectionHeader } from '@/features/library/collection/collection-header'
import { TrackArtists } from '@/components/music/music-links'
import { isAndroid } from '@/lib/platform'
import { nativeCall, usePlayer, type Track } from '@/lib/player'
import { localCollection, type LocalEntity } from '@/features/local/local-library'
import { usePagedList } from '@/lib/use-paged-list'
import type { MusicCollection } from '@/features/workspace/music-navigation'
import { ActionButton } from '@/components/music/action-button'
import { BatchMenuButton, BatchToolbar, useTrackBatch } from '@/components/music/batch-toolbar'
import { Cover } from '@/components/music/cover'
import { TrackList } from '@/components/music/track-list'
import { InfiniteLoad } from '@/components/music/infinite-load'
import { ArtistAvatarDetailMenu } from '@/features/local/artist-avatar/actions'
import { playMediaCollection } from './api'
import { LOCAL_MEDIA_LIBRARY_PROVIDER } from './providers'

export function LocalEntityDetail({
  initialCollection,
  refresh,
  revision,
  onError,
  onNotice
}: {
  initialCollection: MusicCollection
  refresh: number
  revision: number
  onError: (cause: unknown) => void
  onNotice: (message: string) => void
}) {
  const [detail, setDetail] = useState<{ identity: string; item: LocalEntity }>()
  const identity = `${initialCollection.kind}:${initialCollection.localId}`

  useEffect(() => {
    if (!isTauri()) return
    let disposed = false
    void nativeCall<LocalEntity>('local_entity_detail', {
      kind: initialCollection.kind,
      id: initialCollection.localId
    })
      .then((item) => {
        if (!disposed) setDetail({ identity, item })
      })
      .catch(onError)
    return () => {
      disposed = true
    }
  }, [initialCollection, identity, refresh, revision, onError])

  const collection =
    detail?.identity === identity ? localCollection(detail.item) : initialCollection
  const detailLoader = useCallback(
    (offset: number) =>
      nativeCall<{ items: Track[]; more: boolean }>('local_entity_tracks', {
        kind: collection.kind ?? 'song',
        id: collection.localId ?? '',
        keyword: '',
        offset
      }),
    [collection.kind, collection.localId, refresh, revision]
  )
  const detailList = usePagedList<Track>(detailLoader, 100, isTauri(), {
    cacheKey: presentationKey('local-detail', collection.kind, collection.localId)
  })
  const selection = useTrackBatch(detailList.items)
  const player = usePlayer('index', 'queue')
  const [playing, setPlaying] = useState(false)

  async function playDetail() {
    if (playing) return
    setPlaying(true)
    try {
      if (await playMediaCollection(LOCAL_MEDIA_LIBRARY_PROVIDER, collection))
        onNotice('已将前 1000 首歌曲加入播放队列。')
    } catch (cause) {
      reportCaughtError('app/src/features/media-library/local-entity-detail.tsx', cause)
      onError(cause)
    } finally {
      setPlaying(false)
    }
  }

  return (
    <CollectionContent
      key={`${collection.kind}:${collection.localId ?? collection.id}`}
      hasMore={detailList.more}
      searchable={!selection.active}
    >
      <CollectionHeader
        collection={collection}
        total={collection.trackCount}
        busy={playing}
        disabled={playing || !isTauri() || !detailList.items.length}
        onPlay={() => void playDetail()}
        cover={
          <Cover
            cover={collection.cover || detailList.items[0]?.cover}
            className={`library-detail-cover ${collection.kind === 'artist' ? 'rounded-full' : 'rounded-xl'}`}
          />
        }
        credits={
          collection.kind === 'album' && collection.subtitle && detailList.items[0] ? (
            <TrackArtists track={{ ...detailList.items[0], artist: collection.subtitle }} />
          ) : undefined
        }
        actions={
          <>
            <BatchMenuButton
              batch={selection.active}
              onBatch={() => (selection.active ? selection.exit() : selection.enter())}
            />
            {collection.kind === 'album' ? (
              !isAndroid() && (
                <ActionButton
                  variant="ghost"
                  disabled={playing || !isTauri() || !detailList.items.length}
                  onClick={() =>
                    void nativeCall('open_local_entity_folder', {
                      kind: 'album',
                      id: collection.localId
                    }).catch(onError)
                  }
                >
                  <FolderOpen aria-hidden="true" />
                  打开文件夹
                </ActionButton>
              )
            ) : collection.kind === 'artist' ? (
              <ArtistAvatarDetailMenu artistId={collection.localId!} artistName={collection.name} />
            ) : null}
          </>
        }
      />
      {selection.active && (
        <BatchToolbar
          tracks={selection.selectedTracks}
          busy={!isTauri()}
          onInvert={selection.invert}
          onDone={selection.exit}
          onError={onError}
          onNotice={onNotice}
        />
      )}
      {detailList.busy && !detailList.items.length ? (
        <TrackListSkeleton online={false} />
      ) : detailList.items.length > 0 ? (
        <TrackList
          tracks={detailList.items}
          key={`${collection.kind}:${collection.localId ?? collection.id}`}
          searchable={!selection.active}
          sortable
          hasMore={detailList.more}
          busy={!isTauri()}
          selection={selection.active ? selection.selection : undefined}
          batch={{
            active: selection.active,
            onToggle: () => (selection.active ? selection.exit() : selection.enter())
          }}
          currentKey={player.index === null ? undefined : player.queue[player.index]?.key}
          onPlay={(index, tracks) => {
            const start = index >= 1000 ? index : 0
            void nativeCall('play_queue', {
              keys: tracks.slice(start, start + 1000).map((track) => track.key),
              index: index - start
            }).catch(onError)
          }}
          onAppend={(track) =>
            void nativeCall('append_queue', { keys: [track.key] }).catch(onError)
          }
        />
      ) : (
        !detailList.error && (
          <div className="library-empty">
            {detailList.busy ? <TrackListSkeleton online={false} /> : '这里还没有歌曲。'}
          </div>
        )
      )}
      <InfiniteLoad
        more={detailList.more}
        busy={detailList.busy}
        error={detailList.error}
        onLoad={detailList.loadMore}
      />
    </CollectionContent>
  )
}
