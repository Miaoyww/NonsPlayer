import { nativeCall, type Track } from '@/lib/player'
import { invalidateNativeCache, presentationKey } from '@/lib/runtime-cache'
import { musicClient } from '@/features/music/client'
import { musicCollection } from '@/features/music/entities'
import { queryPage } from '@/features/music/queries'
import { playLibraryCollection } from '@/features/library/shared/library-api'
import { localCollection, playLocalEntity, type LocalEntity } from '@/features/local/local-library'
import type { MusicCollection } from '@/features/workspace/music-navigation'
import type { MediaLibraryProvider } from './providers'
import { providerIdentity } from './providers'

export type { MediaLibraryTab } from './providers'
export interface MediaPage<T> {
  items: T[]
  more: boolean
}

export function mediaLibraryCacheKey(provider: MediaLibraryProvider, ...parts: unknown[]) {
  return presentationKey('media-library', providerIdentity(provider), ...parts)
}

async function adapterTracks(
  provider: Extract<MediaLibraryProvider, { kind: 'adapter' }>,
  items: import('@/features/music/types').MusicTrack[]
) {
  return items.length ? musicClient.queueTracks(provider.source, items) : []
}

export async function loadMediaTracks(
  provider: MediaLibraryProvider,
  keyword: string,
  offset: number
): Promise<MediaPage<Track>> {
  const trimmed = keyword.trim()
  if (provider.kind === 'local')
    return nativeCall<MediaPage<Track>>('local_entity_tracks', {
      kind: 'song',
      id: '',
      keyword: trimmed,
      offset
    })
  const response = await queryPage(
    trimmed
      ? { operation: 'search', keyword: trimmed, kind: 'track', page: { cursor: null, limit: 100 } }
      : { operation: 'libraryTracks', page: { cursor: null, limit: 100 } },
    offset,
    100,
    provider.source
  )
  if (response.type !== 'tracks') throw new Error('媒体库歌曲响应无效')
  return {
    items: await adapterTracks(provider, response.data.items),
    more: response.data.nextCursor !== null
  }
}

export async function loadMediaEntities(
  provider: MediaLibraryProvider,
  kind: 'artist' | 'album' | 'playlist',
  keyword: string,
  offset: number
): Promise<MediaPage<MusicCollection>> {
  const trimmed = keyword.trim()
  if (provider.kind === 'local') {
    const page = await nativeCall<MediaPage<LocalEntity>>('local_entities', {
      kind,
      keyword: trimmed,
      offset
    })
    return { items: page.items.map(localCollection), more: page.more }
  }
  const response = await queryPage(
    trimmed
      ? {
          operation: 'search',
          keyword: trimmed,
          kind,
          page: { cursor: null, limit: 30 }
        }
      : {
          operation: 'libraryCollections',
          kind,
          filter: 'all',
          page: { cursor: null, limit: 30 }
        },
    offset,
    30,
    provider.source
  )
  if (response.type !== 'entities') throw new Error('媒体库列表响应无效')
  return {
    items: response.data.items.map(musicCollection),
    more: response.data.nextCursor !== null
  }
}

export async function loadMediaFavorites(
  provider: MediaLibraryProvider,
  offset: number
): Promise<MediaPage<Track>> {
  if (provider.kind === 'local' || !provider.capabilities.includes('favoritesRead'))
    throw new Error('当前媒体库不支持读取喜欢的歌曲')
  const response = await queryPage(
    { operation: 'favoritesTracks', page: { cursor: null, limit: 100 } },
    offset,
    100,
    provider.source
  )
  if (response.type !== 'tracks') throw new Error('媒体库收藏响应无效')
  return {
    items: await adapterTracks(provider, response.data.items),
    more: response.data.nextCursor !== null
  }
}

export async function playMediaCollection(provider: MediaLibraryProvider, item: MusicCollection) {
  if (provider.kind === 'local') {
    if (!item.localId) throw new Error('本地歌单引用无效')
    return item.kind === 'playlist'
      ? playLocalEntity('playlist', item.localId)
      : playLocalEntity(item.kind, item.localId)
  }
  if (!item.reference) throw new Error('媒体库条目缺少来源引用')
  return playLibraryCollection(item)
}

export function refreshMediaLibrary(provider: MediaLibraryProvider) {
  if (provider.kind === 'adapter')
    invalidateNativeCache(['music_query'], 'refresh', 'media-library.refresh')
  else
    invalidateNativeCache(
      ['local_entities', 'local_entity_detail', 'local_entity_tracks', 'local_music'],
      'refresh',
      'media-library.refresh'
    )
}
