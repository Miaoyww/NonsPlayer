import { useAccountProfile } from '@/features/account/account'
import {
  invalidateNativeCache,
  registeredPresentationMeta,
  requestCache,
  presentationKey
} from '@/lib/runtime-cache'
import { reportCaughtError } from '@/lib/diagnostics'
import { useCallback, useEffect, useRef, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { CollectionHeader } from '@/features/library/collection/collection-header'
import { PlaylistPageShell } from '@/features/library/playlist/playlist-page-shell'
import { PlaylistTrackList } from '@/features/library/playlist/playlist-track-list'
import { usePlaylistLocate } from '@/features/library/playlist/use-playlist-locate'
import { PlaylistMenu } from '@/features/library/playlist/playlist-menu'
import { playLibraryCollection } from '@/features/library/shared/library-api'
import {
  reportCollectionDetailView,
  reportTracksComplete,
  reportTracksFailed,
  reportTracksRequest
} from '@/features/library/shared/library-diagnostics'
import { collectionReference, onlineReference } from '@/features/music/references'
import { useMusicSources } from '@/features/music/use-music-sources'
import { ActionButton } from '@/components/music/action-button'
import { BatchDownloadButton, BatchToolbar, useTrackBatch } from '@/components/music/batch-toolbar'
import { InfiniteLoad } from '@/components/music/infinite-load'
import { errorText, nativeCall, usePlayer, type Track } from '@/lib/player'
import type { MusicCollection } from '@/features/workspace/music-navigation'
import { Trash2 } from 'lucide-react'
import { musicCollection } from './entities'
import { musicClient } from './client'
import type { MusicWriteChange } from './change-events'

interface StreamingPlaylistPageProps {
  collection: MusicCollection
  onError: (cause: unknown) => void
  onNotice?: (message: string) => void
}

export default function StreamingPlaylistPage(props: StreamingPlaylistPageProps) {
  const [revision, setRevision] = useState(0)
  const source = props.collection.reference?.source
  const playlistId = props.collection.reference?.id
  useEffect(() => {
    if (!source || !playlistId) return
    let disposed = false
    const stops: (() => void)[] = []
    if (isTauri())
      for (const event of ['music-account-changed', 'adapters-changed']) {
        void listen<string>(event, ({ payload }) => {
          if (!disposed && payload === source) {
            invalidateNativeCache(['music_query', 'presentation'], 'event', event)
            setRevision((value) => value + 1)
          }
        })
          .then((stop) => {
            if (disposed) stop()
            else stops.push(stop)
          })
          .catch((cause) => {
            reportCaughtError('app/src/features/music/streaming-playlist-page.tsx', cause)

            if (!disposed) props.onError(cause)
          })
      }
    if (isTauri())
      void listen<MusicWriteChange>('music-write', ({ payload }) => {
        if (
          disposed ||
          payload.source !== source ||
          !('playlist' in payload) ||
          payload.playlist.source !== source ||
          payload.playlist.id !== playlistId
        )
          return
        setRevision((value) => value + 1)
      })
        .then((stop) => {
          if (disposed) stop()
          else stops.push(stop)
        })
        .catch((cause) => {
          reportCaughtError('app/src/features/music/streaming-playlist-page.tsx', cause)

          if (!disposed) props.onError(cause)
        })
    return () => {
      disposed = true
      stops.forEach((stop) => stop())
    }
  }, [source, playlistId, props.onError])
  return (
    <StreamingPlaylistContent
      key={`${JSON.stringify(props.collection.reference)}:${revision}`}
      {...props}
    />
  )
}

function StreamingPlaylistContent({ collection, onError, onNotice }: StreamingPlaylistPageProps) {
  const reference = collection.reference!
  const profile = useAccountProfile(reference.source)
  const cacheKey = presentationKey('entity-tracks', reference)
  const cached = requestCache.peekFresh<{ tracks: Track[]; total: number | null }>(cacheKey)
  const [tracks, setTracks] = useState<Track[]>(cached?.tracks ?? [])
  const [busy, setBusy] = useState(!cached)
  const [error, setError] = useState<string>()
  const [detail, setDetail] = useState(collection)
  const [total, setTotal] = useState(cached?.total ?? collection.trackCount)
  const [playing, setPlaying] = useState(false)
  const [removing, setRemoving] = useState(false)
  const [description, setDescription] = useState<string>()
  const player = usePlayer('index', 'queue')
  const current = player.index === null ? undefined : player.queue[player.index]
  const currentKey = current?.key
  const selection = useTrackBatch(tracks)
  const { statuses } = useMusicSources()
  const active = useRef(false)
  const query = useRef({ cursor: null as string | null, more: true, busy: false, loaded: 0 })
  const writable = statuses.some(
    (status) =>
      status.enabled &&
      status.descriptor.source === reference.source &&
      status.descriptor.capabilities.includes('playlistWrite')
  )
  const canRemove = (track: Track) => {
    const online = onlineReference(track)
    return (
      !!profile &&
      detail.creatorId === profile.userId &&
      writable &&
      online?.kind === 'track' &&
      online.source === reference.source
    )
  }
  async function removeTracks(items: Track[]) {
    if (removing || !items.length) return 0
    const references = items.map(onlineReference)
    if (references.some((item) => !item || item.source !== reference.source))
      throw new Error('歌曲不属于当前歌单来源')
    setRemoving(true)
    const removed: string[] = []
    try {
      for (const track of references) {
        await musicClient.write(reference.source, {
          operation: 'playlistTrack',
          playlist: reference,
          track: track!,
          add: false
        })
        removed.push(items[removed.length].key)
      }
      return removed.length
    } catch (cause) {
      if (removed.length)
        throw new Error(`已移除 ${removed.length} 首歌曲，后续歌曲移除失败：${errorText(cause)}`)
      throw cause
    } finally {
      if (removed.length) {
        const keys = new Set(removed)
        setTracks((previous) => previous.filter((track) => !keys.has(track.key)))
        setTotal((value) => Math.max(0, value - keys.size))
      }
      setRemoving(false)
    }
  }
  async function removeSelected() {
    try {
      const removed = await removeTracks(selection.selectedTracks)
      if (removed) {
        selection.exit()
        onNotice?.(`已从歌单移除 ${removed} 首歌曲。`)
      }
    } catch (cause) {
      reportCaughtError('app/src/features/music/streaming-playlist-page.tsx', cause)
      onError(cause)
    }
  }
  const load = useCallback(async () => {
    const state = query.current
    if (!active.current || state.busy || !state.more) return
    state.busy = true
    const offset = state.cursor === null ? 0 : state.loaded
    reportTracksRequest(reference.source, reference.kind, offset)
    const revision = requestCache.revision
    setBusy(!cached || tracks.length > 0)
    setError(undefined)
    try {
      const response = await musicClient.query(reference.source, {
        operation: 'tracks',
        entity: reference,
        page: { cursor: state.cursor, limit: 100 }
      })
      if (query.current !== state || !active.current) return
      if (response.type !== 'tracks') throw new Error('音乐来源返回了错误的歌曲列表')
      const next = await musicClient.storedTracks(reference.source, response.data.items)
      if (query.current !== state || !active.current) return
      if (state.cursor === null && requestCache.revision === revision)
        requestCache.set(
          cacheKey,
          { tracks: next, total: response.data.total },
          registeredPresentationMeta(cacheKey)
        )
      const firstPage = state.cursor === null
      setTracks((previous) => {
        if (firstPage) return next
        const keys = new Set(previous.map((track) => track.key))
        return [
          ...previous,
          ...next.filter((track) => !keys.has(track.key) && !!keys.add(track.key))
        ]
      })
      state.cursor = response.data.nextCursor
      if (response.data.total !== null) setTotal(response.data.total)
      state.more = state.cursor !== null
      state.loaded = offset + response.data.items.length
      reportTracksComplete(
        reference.source,
        reference.kind,
        offset,
        next.length,
        response.data.total ?? response.data.items.length,
        state.more
      )
      return { items: next, more: state.more }
    } catch (cause) {
      reportCaughtError('app/src/features/music/streaming-playlist-page.tsx', cause)
      reportTracksFailed(reference.source, reference.kind, offset, cause)

      if (query.current === state && active.current) {
        if (
          typeof cause === 'object' &&
          cause !== null &&
          'code' in cause &&
          cause.code === 'staleContext'
        ) {
          state.cursor = null
          state.more = true
          setError('歌单已更新，请重试加载最新列表。')
        } else setError(errorText(cause))
      }
    } finally {
      if (query.current === state && active.current) {
        state.busy = false
        setBusy(false)
      }
    }
  }, [reference])
  useEffect(() => {
    active.current = true
    const state = { cursor: null, more: true, busy: false, loaded: 0 }
    query.current = state
    if (isTauri()) {
      void load()
      void musicClient
        .query(reference.source, { operation: 'detail', entity: reference })
        .then((response) => {
          if (!active.current || query.current !== state) return
          if (response.type === 'detail') {
            setDetail(musicCollection(response.data.item))
            setDescription(response.data.description ?? undefined)
          } else if (response.type === 'entity') setDetail(musicCollection(response.data))
        })
        .catch((cause) => {
          reportCaughtError('app/src/features/music/streaming-playlist-page.tsx', cause)

          if (active.current && query.current === state) onError(cause)
        })
    } else setBusy(false)
    return () => {
      active.current = false
      query.current = { ...state }
    }
  }, [load, reference, onError])
  const detailMore = query.current.more
  const detailTotal = total || detail.trackCount
  const detailKind = detail.kind
  const detailLiked = !!detail.liked
  const hasProfile = !!profile
  useEffect(() => {
    reportCollectionDetailView({
      source: reference.source,
      profile: hasProfile,
      kind: detailKind,
      liked: detailLiked,
      loadedItems: tracks.length,
      total: detailTotal,
      more: detailMore,
      busy,
      error: !!error
    })
  }, [
    reference.source,
    hasProfile,
    detailKind,
    detailLiked,
    tracks.length,
    detailTotal,
    detailMore,
    busy,
    error
  ])
  const toggleBatch = () => (selection.active ? selection.exit() : selection.enter())
  const containsCurrent = useCallback(async () => {
    const currentReference = current ? onlineReference(current) : null
    if (!currentReference || currentReference.source !== reference.source) return false
    const [included] = await musicClient.playlistContains(
      reference.source,
      { source: reference.source, kind: 'playlist', id: reference.id },
      [currentReference]
    )
    return included === true
  }, [current, reference.id, reference.source])
  const locate = usePlaylistLocate({
    tracks,
    more: query.current.more,
    busy,
    currentKey,
    loadMore: load,
    contains: containsCurrent,
    onError,
    onNotice
  })
  return (
    <PlaylistPageShell
      hasMore={query.current.more}
      searchable={!selection.active}
      locate={locate}
      header={
        <CollectionHeader
          collection={detail}
          description={description}
          actions={
            <PlaylistMenu
              key={`${reference.source}:${profile?.reference?.id}:${reference.id}`}
              collection={detail}
              busy={playing}
              onError={onError}
              batch={selection.active}
              onBatch={toggleBatch}
            />
          }
          total={total || detail.trackCount}
          busy={playing}
          disabled={playing || !isTauri() || !tracks.length}
          onPlay={() => {
            if (playing) return
            setPlaying(true)
            void playLibraryCollection(detail)
              .then((truncated) => {
                if (truncated) onNotice?.('已将前 1000 首歌曲加入播放队列。')
              })
              .catch(onError)
              .finally(() => setPlaying(false))
          }}
        />
      }
    >
      {selection.active && (
        <BatchToolbar
          tracks={selection.selectedTracks}
          busy={busy || removing}
          onInvert={selection.invert}
          onDone={selection.exit}
          onError={onError}
          onNotice={onNotice}
          onRemove={writable && detail.creatorId === profile?.userId ? removeSelected : undefined}
          removeLabel="从歌单移除"
          removeDisabled={
            busy ||
            removing ||
            !selection.selectedCount ||
            !selection.selectedTracks.every(canRemove)
          }
        >
          {writable && detail.creatorId === profile?.userId && (
            <ActionButton
              disabled={
                busy ||
                removing ||
                !selection.selectedCount ||
                !selection.selectedTracks.every(canRemove)
              }
              variant="outline"
              onClick={() => void removeSelected()}
            >
              <Trash2 aria-hidden="true" />
              移除
            </ActionButton>
          )}
          <BatchDownloadButton
            tracks={selection.selectedTracks}
            onComplete={selection.exit}
            onError={onError}
            onNotice={onNotice}
          />
        </BatchToolbar>
      )}
      <PlaylistTrackList
        tracks={tracks}
        hasMore={query.current.more}
        loading={busy && tracks.length === 0 && !cached}
        busy={busy}
        showLikes
        searchable={!selection.active}
        currentKey={currentKey}
        locateKey={currentKey}
        locateRequest={locate.locateRequest}
        selection={selection.active ? selection.selection : undefined}
        batch={{
          active: selection.active,
          onToggle: () => (selection.active ? selection.exit() : selection.enter())
        }}
        onPlay={(index, items) => {
          const start = Math.max(0, index - 999)
          void nativeCall('play_queue', {
            keys: items.slice(start, start + 1000).map((track) => track.key),
            index: index - start,
            origin: { kind: 'playlist', entity: collectionReference(collection) }
          }).catch(onError)
        }}
        onAppend={(track) => {
          void nativeCall('append_queue', { keys: [track.key] }).catch(onError)
        }}
        onRemove={
          writable && detail.creatorId === profile?.userId
            ? (track) => removeTracks([track])
            : undefined
        }
        canRemove={canRemove}
        removeLabel="从歌单移除"
      />
      <InfiniteLoad
        more={query.current.more}
        busy={busy}
        error={error}
        onLoad={() => {
          void load()
        }}
      />
    </PlaylistPageShell>
  )
}
