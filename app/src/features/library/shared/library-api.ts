import { peekLibraryPreview, saveLibraryPreview, clearLibraryPreviews } from './library-preview'
import {
  reportCollectionComplete,
  reportCollectionFailed,
  reportCollectionRequest,
  reportSummaryComplete,
  reportSummaryFailed,
  reportSummaryRequest,
  reportTracksComplete,
  reportTracksFailed,
  reportTracksRequest
} from './library-diagnostics'
import { invalidateNativeCache } from '@/lib/runtime-cache'
import { nativeCall, type Track } from '@/lib/player'
import { accountProfile, type AccountProfile } from '@/features/account/account'
import type { MusicCollection } from '@/features/workspace/music-navigation'
import { musicClient } from '@/features/music/client'
import { collectionReference } from '@/features/music/references'
import {
  clearContinuations,
  queryMusic,
  queryPage,
  tracksForCollection
} from '@/features/music/queries'
import { musicCollection } from '@/features/music/entities'
import type { AccountRef } from '@/features/music/types'
export type LibraryTab = 'playlist' | 'album' | 'artist' | 'history'
export type PlaylistFilter = 'all' | 'mine' | 'liked'
export interface LibrarySummary {
  profile: AccountProfile
  likedPlaylist: MusicCollection | null
  likedTracks: Track[]
  likedError: string | null
}
export interface CollectionPage {
  items: MusicCollection[]
  more: boolean
}
export interface CollectionTracks {
  description?: string | null
  tracks: Track[]
  total: number
  more: boolean
}
export function invalidateMusicLibrary() {
  clearLibraryPreviews()
  clearContinuations()
  invalidateNativeCache(['music_query'], 'refresh', 'library-api.invalidateMusicLibrary')
}
function sameAccount(a: AccountRef | null | undefined, b: AccountRef | null | undefined) {
  return !!a && !!b && a.source === b.source && a.id === b.id
}
export function peekMusicLibrary(account: AccountRef | null | undefined) {
  if (!account) return undefined
  return peekLibraryPreview(JSON.stringify(account))?.summary
}
export async function getMusicLibrary(owner: AccountRef): Promise<LibrarySummary> {
  reportSummaryRequest(owner.source)
  let step = 'library_summary'
  try {
    const response = await queryMusic({ operation: 'librarySummary' }, owner.source)
    if (response.type !== 'summary') throw new Error('音乐库摘要响应无效')
    if (!sameAccount(response.data.account.reference, owner))
      throw Object.assign(new Error('账号上下文已变化'), { code: 'staleContext' })
    step = 'liked_tracks'
    const value = {
      profile: accountProfile(response.data.account),
      likedPlaylist: response.data.likedPlaylist
        ? musicCollection(response.data.likedPlaylist)
        : null,
      likedTracks: await musicClient.queueTracks(owner.source, response.data.likedTracks),
      likedError: response.data.likedError?.code ?? null
    }
    if (!value.likedError) saveLibraryPreview(JSON.stringify(owner), { summary: value })
    reportSummaryComplete(
      owner.source,
      !!value.likedPlaylist,
      value.likedTracks.length,
      value.likedError
    )
    return value
  } catch (cause) {
    reportSummaryFailed(owner.source, step, cause)
    throw cause
  }
}
export function peekLibraryCollections(account: AccountRef | null | undefined) {
  if (!account) return undefined
  return peekLibraryPreview(JSON.stringify(account))?.collections
}
export function getLibraryCollections(
  kind: LibraryTab,
  offset: number,
  filter: PlaylistFilter,
  owner: AccountRef
): Promise<CollectionPage> {
  if (!owner || kind === 'history') throw new Error('收藏查询缺少账号或类型无效')
  const providerFilter = filter === 'mine' ? 'created' : filter === 'liked' ? 'collected' : filter
  reportCollectionRequest(owner.source, kind, filter, providerFilter, offset)
  return queryPage(
    {
      operation: 'libraryCollections',
      kind,
      filter: providerFilter,
      page: { cursor: null, limit: 30 }
    },
    offset,
    30,
    owner.source
  )
    .then((response) => {
      if (response.type !== 'entities') throw new Error('收藏列表响应无效')
      const value = {
        items: response.data.items.map(musicCollection),
        more: response.data.nextCursor !== null
      }
      if (kind === 'playlist' && offset === 0 && filter === 'all')
        saveLibraryPreview(JSON.stringify(owner), { collections: value })
      reportCollectionComplete(
        owner.source,
        kind,
        filter,
        providerFilter,
        offset,
        value.items.length,
        value.more
      )
      return value
    })
    .catch((cause) => {
      reportCollectionFailed(owner.source, kind, filter, providerFilter, offset, cause)
      throw cause
    })
}
export function getLibraryTracks(
  collection: MusicCollection,
  offset: number
): Promise<CollectionTracks> {
  const source = collectionReference(collection).source
  reportTracksRequest(source, collection.kind, offset)
  return tracksForCollection(collection, offset)
    .then((value) => {
      reportTracksComplete(
        source,
        collection.kind,
        offset,
        value.tracks.length,
        value.total,
        value.more
      )
      return value
    })
    .catch((cause) => {
      reportTracksFailed(source, collection.kind, offset, cause)
      throw cause
    })
}
export async function getLibraryHistory(
  week: boolean,
  offset: number,
  owner: AccountRef
): Promise<CollectionTracks> {
  if (!owner) throw new Error('账号上下文已变化')
  const response = await queryPage(
    { operation: 'history', week, page: { cursor: null, limit: 100 } },
    offset,
    100,
    owner.source
  )
  if (response.type !== 'tracks') throw new Error('播放历史响应无效')
  return {
    tracks: await musicClient.queueTracks(owner.source, response.data.items),
    more: response.data.nextCursor !== null,
    total: response.data.total ?? response.data.items.length
  }
}
export const playMusicCollection = (collection: MusicCollection, next = false, key?: string) =>
  collection.localId
    ? nativeCall<number>('aggregate_play', { id: collection.localId, key, next }).then(() => false)
    : nativeCall<boolean>('music_play_collection', {
        entity: collectionReference(collection),
        next,
        key: key ?? null
      })
export const playLibraryCollection = (collection: MusicCollection, key?: string) =>
  playMusicCollection(collection, false, key)
