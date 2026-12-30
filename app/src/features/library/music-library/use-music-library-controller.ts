import { useCallback, useEffect, useRef, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { mergeLibraryPlaylists } from '@/features/aggregate/playlist-targets'
import {
  aggregateCollection,
  useAggregateLibrary,
  useAggregateReplacement
} from '@/features/aggregate/aggregate-library'
import { presentationKey } from '@/lib/runtime-cache'
import { reportCaughtError } from '@/lib/diagnostics'
import { onlineReference, collectionReference } from '@/features/music/references'
import { musicClient } from '@/features/music/client'
import { useCollectionActions } from '@/features/library/collection/collection-actions'
import { errorText, nativeCall, usePlayer, type Track } from '@/lib/player'
import {
  getLibraryCollections,
  getLibraryHistory,
  getLibraryTracks,
  getMusicLibrary,
  peekMusicLibrary,
  peekLibraryCollections,
  invalidateMusicLibrary,
  playLibraryCollection,
  type CollectionTracks,
  type LibrarySummary,
  type LibraryTab,
  type PlaylistFilter
} from '@/features/library/shared/library-api'
import { applyFavoriteToSummary, isFavoriteTrack } from '@/features/library/shared/library-favorite'
import { subscribeFavoriteChanges } from '@/features/music/change-events'
import {
  reportCollectionDetailView,
  reportCollectionView
} from '@/features/library/shared/library-diagnostics'
import { useTrackBatch } from '@/components/music/batch-toolbar'
import { useAccount } from '@/features/account/account'
import { useMusicNavigation, type MusicCollection } from '@/features/workspace/music-navigation'
import { usePagedList } from '@/lib/use-paged-list'
import { reconcileTracks } from '@/features/library/music-library/reconcile-tracks'

export interface MusicLibraryControllerOptions {
  onError: (cause: unknown) => void
  onNotice: (message: string) => void
  readOnly?: boolean
  diagnosticTag: string
  externalTab?: LibraryTab
  onExternalTabChange?: (tab: LibraryTab) => void
}

export function useMusicLibraryController({
  onError,
  onNotice,
  readOnly = false,
  diagnosticTag,
  externalTab,
  onExternalTabChange
}: MusicLibraryControllerOptions) {
  const {
    profile,
    loading: accountLoading,
    error: accountError,
    reloadLikes,
    confirmLikedTracks
  } = useAccount()
  const account = profile?.reference
  const { revision: collectionRevision } = useCollectionActions()
  const aggregate = useAggregateLibrary()
  const replacement = useAggregateReplacement()
  const { page, navigate } = useMusicNavigation()
  const player = usePlayer('index', 'queue')
  const currentKey = player.index !== null ? player.queue[player.index]?.key : undefined
  const [summaryState, setSummary] = useState<LibrarySummary | undefined>(() =>
    profile ? peekMusicLibrary(profile.userId, profile.reference?.source) : undefined
  )
  const summary =
    summaryState?.profile.userId === profile?.userId &&
    summaryState?.profile.reference?.source === profile?.reference?.source
      ? summaryState
      : undefined
  const summaryRef = useRef(summary)
  const summaryVersion = useRef(0)
  useEffect(() => {
    summaryRef.current = summary
  }, [summary])
  const [summaryBusy, setSummaryBusy] = useState(false)
  const [summaryError, setSummaryError] = useState<string>()
  const [internalTab, setInternalTab] = useState<LibraryTab>('playlist')
  const tab = externalTab ?? internalTab
  const setTab = onExternalTabChange ?? setInternalTab
  const [filter, setFilter] = useState<PlaylistFilter>('all')
  const [week, setWeek] = useState(true)
  const collection = page.collection
  const [playing, setPlaying] = useState(false)
  const [removing, setRemoving] = useState(false)
  const playRequest = useRef(0)
  const [refresh, setRefresh] = useState(0)
  const showingDetail = page.view === 'collection' && !!collection

  useEffect(() => {
    let disposed = false
    setSummaryError(undefined)
    setSummaryBusy(false)
    if (!account || !isTauri()) {
      setSummary(undefined)
      return
    }
    if (showingDetail) return
    const cached = peekMusicLibrary(account.id, account.source)
    const current = cached ?? (summary?.profile.userId === account.id ? summary : undefined)
    setSummary(current)
    setSummaryBusy(!current)
    const version = summaryVersion.current
    void getMusicLibrary(account.id)
      .then((value) => {
        if (!disposed && version === summaryVersion.current)
          setSummary((previous) => ({
            ...value,
            likedTracks: reconcileTracks(previous?.likedTracks ?? [], value.likedTracks)
          }))
      })
      .catch((cause) => {
        reportCaughtError(diagnosticTag, cause)
        if (!disposed) setSummaryError(errorText(cause))
      })
      .finally(() => {
        if (!disposed) setSummaryBusy(false)
      })
    return () => {
      disposed = true
    }
  }, [account, refresh, collectionRevision, showingDetail, diagnosticTag])

  const listLoader = useCallback(
    async (offset: number) => {
      if (tab === 'history') {
        const value = await getLibraryHistory(week, offset)
        return { items: value.tracks, more: value.more }
      }
      const value = await getLibraryCollections(tab, offset, filter, account?.id)
      return { items: value.items, more: value.more }
    },
    [account, tab, filter, week, refresh, showingDetail, collectionRevision]
  )
  const list = usePagedList<Track | MusicCollection>(
    listLoader,
    tab === 'history' ? 100 : 30,
    !!profile && isTauri() && !showingDetail,
    { cacheKey: presentationKey('library', account, tab, filter, week) }
  )
  const preview =
    profile &&
    tab === 'playlist' &&
    filter === 'all' &&
    !list.items.length &&
    (list.busy || list.error)
      ? peekLibraryCollections(profile.userId, profile.reference?.source)
      : undefined
  const collections = {
    items: mergeLibraryPlaylists(
      (preview?.items ?? list.items) as MusicCollection[],
      tab === 'playlist' && filter !== 'liked' ? aggregate.playlists.map(aggregateCollection) : [],
      replacement
    ),
    more: list.more
  }
  const history = { tracks: list.items as Track[], more: list.more }
  const listBusy = list.busy
  const hasProfile = !!profile

  useEffect(() => {
    if (showingDetail || tab !== 'playlist' || !list.settled) return
    reportCollectionView({
      source: account?.source,
      profile: hasProfile,
      accountLoading,
      filter,
      sourceItems: list.items.length,
      displayedItems: collections.items.length,
      more: list.more,
      busy: listBusy,
      error: !!list.error
    })
  }, [
    account?.source,
    accountLoading,
    collections.items.length,
    filter,
    hasProfile,
    list.error,
    list.items.length,
    list.more,
    list.settled,
    listBusy,
    showingDetail,
    tab
  ])

  const detailLoader = useCallback(
    async (offset: number) => {
      const value = await getLibraryTracks(collection!, offset, account!.id)
      return { items: value.tracks, more: value.more, metadata: value }
    },
    [collection, account, showingDetail]
  )
  const detailList = usePagedList<Track, CollectionTracks>(
    detailLoader,
    100,
    !!collection && !!profile && showingDetail && isTauri(),
    {
      cacheKey: presentationKey('library-detail', account, collection?.reference ?? collection),
      refreshKey: `${refresh}:${collectionRevision}`,
      reconcile: reconcileTracks
    }
  )

  useEffect(() => {
    if (!account) return
    return subscribeFavoriteChanges((change) => {
      if (change.source !== account.source) return
      summaryVersion.current++
      const previous = summaryRef.current
      if (!previous || previous.profile.reference.source !== account.source) {
        setRefresh((value) => value + 1)
        return
      }
      const next = applyFavoriteToSummary(previous, change)
      if (next !== previous) {
        summaryRef.current = next
        setSummary(next)
      }
      const likedPlaylist = previous.likedPlaylist?.reference
      const current = collection?.reference
      if (
        !showingDetail ||
        !current ||
        !likedPlaylist ||
        current.source !== likedPlaylist.source ||
        current.kind !== likedPlaylist.kind ||
        current.id !== likedPlaylist.id
      )
        return
      detailList.update((value) => {
        const present = value.items.some((track) => isFavoriteTrack(track, change.track))
        if (change.liked === present) return {}
        const total = value.metadata?.total
        return {
          items: change.liked
            ? value.items
            : value.items.filter((track) => !isFavoriteTrack(track, change.track)),
          metadata:
            value.metadata && typeof total === 'number'
              ? { ...value.metadata, total: Math.max(0, total + (change.liked ? 1 : -1)) }
              : value.metadata
        }
      })
    })
  }, [account, collection, detailList.update, showingDetail])

  const detail = {
    ...detailList.metadata,
    tracks: detailList.items,
    total: detailList.metadata?.total ?? 0,
    more: detailList.more
  }
  const selection = useTrackBatch(detail.tracks)
  useEffect(() => {
    selection.exit()
  }, [collection?.id, showingDetail])

  const detailBusy = detailList.busy
  const detailId = collection?.id
  const detailKind = collection?.kind ?? 'playlist'
  const detailLiked = !!collection?.liked

  useEffect(() => {
    if (!showingDetail || detailId === undefined) return
    reportCollectionDetailView({
      source: account?.source,
      profile: hasProfile,
      kind: detailKind,
      liked: detailLiked,
      loadedItems: detailList.items.length,
      total: detail.total,
      more: detailList.more,
      busy: detailBusy,
      error: !!detailList.error
    })
  }, [
    account?.source,
    detailBusy,
    detailId,
    detailKind,
    detailLiked,
    detail.total,
    detailList.error,
    detailList.items.length,
    detailList.more,
    hasProfile,
    showingDetail
  ])

  useEffect(() => {
    if (!summary || summary.likedError || !account) return
    confirmLikedTracks(summary.likedTracks)
    const expected = summary.likedPlaylist?.reference
    const actual = collection?.reference
    if (
      showingDetail &&
      !detailBusy &&
      !detailList.error &&
      expected &&
      actual &&
      expected.source === account.source &&
      expected.source === actual.source &&
      expected.kind === actual.kind &&
      expected.id === actual.id
    )
      confirmLikedTracks(detailList.items)
  }, [
    summary,
    account,
    collection,
    showingDetail,
    detailBusy,
    detailList.error,
    detailList.items,
    confirmLikedTracks
  ])

  function openCollection(item: MusicCollection) {
    navigate('collection', '', item)
  }

  async function playCollection(item: MusicCollection, key?: string) {
    if (playing && !key) return
    const request = ++playRequest.current
    setPlaying(true)
    try {
      const truncated = await playLibraryCollection(item, key)
      if (request === playRequest.current && truncated)
        onNotice('已将前 1000 首歌曲加入播放队列。其余歌曲可在收藏详情中继续浏览并播放。')
    } catch (cause) {
      reportCaughtError(diagnosticTag, cause)
      if (request === playRequest.current) onError(cause)
    } finally {
      if (request === playRequest.current) setPlaying(false)
    }
  }

  function playPage(
    tracks: Track[],
    index: number,
    origin?: {
      kind: 'liked' | 'history' | 'playlist'
      entity?: ReturnType<typeof collectionReference>
    }
  ) {
    void nativeCall('play_queue', {
      keys: tracks.map((track) => track.key),
      index,
      origin
    }).catch(onError)
  }

  function append(track: Track) {
    void nativeCall('append_queue', { keys: [track.key] })
      .then(() => onNotice(`已将「${track.title}」设为下一首播放。`))
      .catch(onError)
  }

  async function removeFromPlaylist(item: MusicCollection, track: Track) {
    const reference = onlineReference(track)
    const playlist = collectionReference(item)
    if (!reference || reference.source !== playlist.source) return
    await musicClient.write(playlist.source, {
      operation: 'playlistTrack',
      playlist,
      track: reference,
      add: false
    })
    reloadLikes()
    setRefresh((value) => value + 1)
  }

  async function removeSelected() {
    if (removing || !selection.selectedTracks.length || !collection) return
    const playlist = collectionReference(collection)
    setRemoving(true)
    try {
      let removed = 0
      for (const track of selection.selectedTracks) {
        const reference = onlineReference(track)
        if (!reference || reference.source !== playlist.source) continue
        await musicClient.write(playlist.source, {
          operation: 'playlistTrack',
          playlist,
          track: reference,
          add: false
        })
        removed++
      }
      if (removed) {
        reloadLikes()
        setRefresh((value) => value + 1)
        onNotice(`已从歌单移除 ${removed} 首歌曲。`)
        selection.exit()
      }
    } catch (cause) {
      reportCaughtError(diagnosticTag, cause)
      onError(cause)
    } finally {
      setRemoving(false)
    }
  }

  const triggerRefresh = useCallback(() => {
    setRefresh((value) => value + 1)
  }, [])

  const retrySummary = useCallback(() => {
    invalidateMusicLibrary()
    setRefresh((value) => value + 1)
  }, [])

  const liked = summary?.likedPlaylist
  const featuredTracks = summary?.likedTracks.slice(0, 12) ?? []
  const canEditCollection =
    !readOnly &&
    !!collection &&
    !!profile &&
    collection.kind === 'playlist' &&
    collection.creatorId === profile.userId
  const canEditLiked = !readOnly && !!liked && !!profile && liked.creatorId === profile.userId

  return {
    profile,
    account,
    accountLoading,
    accountError,
    aggregate,
    navigate,
    currentKey,
    summary,
    summaryBusy,
    summaryError,
    tab,
    setTab,
    filter,
    setFilter,
    week,
    setWeek,
    collection,
    showingDetail,
    playing,
    removing,
    list,
    listBusy,
    collections,
    history,
    detailList,
    detail,
    detailBusy,
    selection,
    liked,
    featuredTracks,
    canEditCollection,
    canEditLiked,
    openCollection,
    playCollection,
    playPage,
    append,
    removeFromPlaylist,
    removeSelected,
    triggerRefresh,
    retrySummary
  }
}
