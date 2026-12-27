import { reportCaughtError } from '@/lib/diagnostics'
import { useCallback, useEffect, useRef, useSyncExternalStore, type ReactNode } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { errorText, nativeCall, type Track } from '@/lib/player'
import {
  loadFavoritesSnapshot,
  replaceFavoritesSnapshot,
  setFavoriteTrackState,
  subscribeFavoritesChanged
} from '@/lib/favorites-store'
import { invalidateNativeCache } from '@/lib/runtime-cache'
import { resetAccountCache, setLibraryAccount } from '@/features/library/shared/library-api'
import { patchLibraryPreviewFavorite } from '@/features/library/shared/library-preview'
import {
  publishFavoriteChange,
  type FavoriteChange,
  type MusicWriteChange
} from '@/features/music/change-events'
import { musicClient } from '@/features/music/client'
import {
  getMusicSourcesSnapshot,
  subscribeMusicSources,
  useMusicSources,
  type SourceStatus
} from '@/features/music/use-music-sources'
import type { FavoriteNotificationMeta } from '@/features/music/references'
import type { AccountRecord, AccountRef, EntityRef, MusicReadRequest } from '@/features/music/types'

type SourceDescriptor = SourceStatus['descriptor']

export interface AccountProfile {
  reference: AccountRef
  userId: string
  nickname: string
  avatarUrl: import('@/features/music/types').CoverInput
}

export const accountProfile = (record: AccountRecord): AccountProfile => ({
  reference: record.reference,
  userId: record.reference.id,
  nickname: record.displayName,
  avatarUrl: record.avatar
})

function reconcileProfile(previous: AccountProfile | null, next: AccountProfile | null) {
  if (
    !previous ||
    !next ||
    previous.reference.source !== next.reference.source ||
    previous.reference.id !== next.reference.id
  )
    return next
  if (
    previous.nickname === next.nickname &&
    JSON.stringify(previous.avatarUrl) === JSON.stringify(next.avatarUrl)
  )
    return previous
  // Display metadata can change without changing the account's query identity.
  return { ...next, reference: previous.reference }
}

export interface AccountState {
  profile: AccountProfile | null
  loading: boolean
  error?: string
  setProfile: (profile: AccountProfile | null) => void
  likedIds: ReadonlySet<string>
  likesReady: boolean
  likesRefreshing: boolean
  likesStale: boolean
  favoriteStatus: (id: string) => 'liked' | 'unliked' | 'unknown'
  confirmLikedTracks: (tracks: readonly Track[]) => void
  canToggleLike: boolean
  likesError?: string
  pendingLikes: ReadonlySet<string>
  reloadLikes: () => void
  toggleLike: (id: string, notification?: FavoriteNotificationMeta) => Promise<void>
}

export interface TrackFavoriteState {
  signedIn: boolean
  status: 'liked' | 'unliked' | 'unknown'
  pending: boolean
  canToggle: boolean
  refreshing: boolean
  stale: boolean
  error?: string
  toggle: (notification?: FavoriteNotificationMeta) => Promise<void>
}

const LIKES_TTL = 10 * 60 * 1000
const LIKES_RETRY_BASE = 30 * 1000
const LIKES_RETRY_MAX = 10 * 60 * 1000
/** 需要用户操作或来源状态变化才可能恢复的错误码，不参与自动轮询。 */
const LIKES_NON_RETRYABLE = new Set([
  'sourceUnavailable',
  'unauthenticated',
  'permissionDenied',
  'regionRestricted',
  'unsupported',
  'notFound'
])
const likesRetryDelay = (failures: number) =>
  Math.min(LIKES_RETRY_MAX, LIKES_RETRY_BASE * 2 ** Math.max(0, failures - 1))

const errorCode = (cause: unknown): string | undefined => {
  if (cause && typeof cause === 'object' && 'code' in cause) {
    const code = (cause as { code?: unknown }).code
    if (typeof code === 'string') return code
  }
  return undefined
}

function dropLegacyLikesStorage(source: string) {
  try {
    globalThis.localStorage?.removeItem(`nons:music:favorites:v2:${source}`)
  } catch (cause) {
    reportCaughtError('account.favorites.legacy.remove', cause, {
      level: 'warn',
      includeDetails: false
    })
  }
}

function notifyFavorite(notification: FavoriteNotificationMeta, liked: boolean) {
  const message = liked ? `已收藏「${notification.title}」` : `已取消收藏「${notification.title}」`
  if (
    typeof window !== 'undefined' &&
    typeof window.dispatchEvent === 'function' &&
    typeof CustomEvent !== 'undefined'
  )
    window.dispatchEvent(new CustomEvent('playback-notice', { detail: message }))
  if (!isTauri() || (typeof navigator !== 'undefined' && /Android/i.test(navigator.userAgent)))
    return
  void nativeCall('favorite_notification', {
    title: notification.title,
    artist: notification.artist,
    cover: notification.cover ?? null,
    liked
  }).catch((cause) => reportCaughtError('account.favorite.notification', cause))
}

const unavailableAccount: AccountState = {
  profile: null,
  loading: false,
  setProfile() {},
  likedIds: new Set(),
  likesReady: false,
  likesRefreshing: false,
  likesStale: true,
  favoriteStatus: () => 'unknown',
  confirmLikedTracks() {},
  canToggleLike: false,
  pendingLikes: new Set(),
  reloadLikes() {},
  async toggleLike() {}
}

const unavailableTrackFavorite: TrackFavoriteState = {
  signedIn: false,
  status: 'unknown',
  pending: false,
  canToggle: false,
  refreshing: false,
  stale: true,
  error: undefined,
  async toggle() {}
}

class SourceAccountController {
  readonly source: string
  private readonly notify: () => void
  private readonly isCurrentSource: () => boolean
  private descriptor?: SourceDescriptor
  private available = false
  private canToggleLike = false
  private hasFavoritesRead = false
  private canReadLikes = false
  private profile: AccountProfile | null = null
  private loading = isTauri()
  private error?: string
  private globalLikesReady: boolean
  private likedIds: Set<string>
  private knownUnliked = new Set<string>()
  private lastSuccess: number
  private lastAttempt = 0
  private lastReadFailed = false
  private activeRead = false
  private refreshQueued = false
  private favoriteEvents = 0
  private editRevision = 0
  private edits = new Map<string, { revision: number; liked: boolean }>()
  private pending = new Set<string>()
  private pendingLiked = new Map<string, boolean>()
  private pendingLikes = new Set<string>()
  private likesReady: boolean
  private likesRefreshing = false
  private likesStale = true
  private likesError?: string
  private forceLikesRefresh = false
  private likesFailureCount = 0
  private likesRetryAllowed = true
  private likesAutoRefresh = false
  private generation = 0
  private likesGeneration = 0
  private likesPending = false
  private started = false
  private disposed = false
  private eventCleanups: (() => void)[] = []
  private revalidationCleanup?: () => void
  private snapshot: AccountState

  constructor(
    source: string,
    descriptor: SourceDescriptor | undefined,
    notify: () => void,
    isCurrentSource: () => boolean
  ) {
    this.source = source
    this.notify = notify
    this.isCurrentSource = isCurrentSource
    dropLegacyLikesStorage(source)
    this.globalLikesReady = false
    this.likedIds = new Set()
    this.lastSuccess = 0
    this.likesReady = false
    this.applyDescriptorFields(descriptor)
    this.snapshot = this.buildSnapshot()
  }

  getSnapshot(): AccountState {
    return this.snapshot
  }

  private applyDescriptorFields(descriptor?: SourceDescriptor) {
    this.descriptor = descriptor
    this.available = !!descriptor
    this.canToggleLike = !!descriptor?.capabilities.includes('favorites')
    this.hasFavoritesRead = !!descriptor?.capabilities.includes('favoritesRead')
    const canUseLikedPlaylist =
      !!descriptor?.capabilities.includes('userLibrary') &&
      !!descriptor?.capabilities.includes('browse')
    this.canReadLikes = this.canToggleLike || this.hasFavoritesRead || canUseLikedPlaylist
  }

  private buildSnapshot(): AccountState {
    const likedIds = this.likedIds
    const likesReady = this.likesReady
    const knownUnliked = this.knownUnliked
    return {
      profile: this.profile,
      loading: this.loading,
      error: this.error,
      setProfile: this.setProfile,
      likedIds,
      likesReady,
      likesRefreshing: this.likesRefreshing,
      likesStale: this.likesStale,
      favoriteStatus: (id: string) =>
        likedIds.has(id) ? 'liked' : likesReady || knownUnliked.has(id) ? 'unliked' : 'unknown',
      confirmLikedTracks: this.confirmLikedTracks,
      canToggleLike: this.canToggleLike,
      likesError: this.likesError,
      pendingLikes: this.pendingLikes,
      reloadLikes: this.reloadLikes,
      toggleLike: this.toggleLike
    }
  }

  private emit() {
    if (this.disposed) return
    this.snapshot = this.buildSnapshot()
    this.notify()
  }

  start() {
    if (this.started || this.disposed) return
    this.started = true
    this.setupListeners()
    this.hydrateStoredFavorites()
    this.loadProfile()
    this.syncRevalidation()
  }

  private hydrateStoredFavorites() {
    if (!isTauri()) return
    const snapshotRevision = this.editRevision
    void loadFavoritesSnapshot(this.source).then((stored) => {
      if (this.disposed || !stored || this.globalLikesReady) return
      if (this.editRevision !== snapshotRevision) return
      this.likedIds = stored.ids
      this.lastSuccess = stored.syncedAt
      this.globalLikesReady = stored.complete
      this.likesReady = stored.complete || stored.ids.size > 0
      this.emit()
    })
  }

  syncDescriptor(descriptor?: SourceDescriptor) {
    if (this.disposed) return
    const prevAvailable = this.available
    const prevCanReadLikes = this.canReadLikes
    const prevCanToggleLike = this.canToggleLike
    const prevHasFavoritesRead = this.hasFavoritesRead
    this.applyDescriptorFields(descriptor)
    const capsChanged =
      prevCanReadLikes !== this.canReadLikes ||
      prevCanToggleLike !== this.canToggleLike ||
      prevHasFavoritesRead !== this.hasFavoritesRead
    if (!this.started) {
      if (capsChanged || prevAvailable !== this.available) this.snapshot = this.buildSnapshot()
      return
    }
    if (prevAvailable !== this.available) {
      this.loadProfile()
    } else if (capsChanged) {
      this.emit()
      this.loadLikes()
    }
    if (prevCanReadLikes !== this.canReadLikes) this.syncRevalidation()
  }

  dispose() {
    if (this.disposed) return
    this.disposed = true
    this.generation++
    this.likesGeneration++
    this.activeRead = false
    this.revalidationCleanup?.()
    this.revalidationCleanup = undefined
    this.eventCleanups.splice(0).forEach((stop) => stop())
  }

  private setupListeners() {
    if (!isTauri()) return
    const retain = (promise: Promise<() => void>) => {
      void promise.then((stop) => {
        if (this.disposed) stop()
        else this.eventCleanups.push(stop)
      })
    }
    for (const event of ['music-account-changed', 'adapters-changed']) {
      retain(
        listen<string>(event, ({ payload }) => {
          // Bulk startup completion is reflected by each source's availability.
          // Only explicit changes to this source invalidate its account state.
          if (!this.disposed && payload === this.source) this.loadProfile()
        })
      )
    }
    this.eventCleanups.push(
      subscribeFavoritesChanged((event) => {
        if (this.disposed || event.source !== this.source) return
        if (event.replaced) {
          void loadFavoritesSnapshot(this.source).then((stored) => {
            if (this.disposed || !stored) return
            this.likedIds = stored.ids
            this.lastSuccess = stored.syncedAt
            this.globalLikesReady = stored.complete
            this.likesReady = stored.complete || stored.ids.size > 0
            this.emit()
          })
          return
        }
        if (event.trackId === null || event.liked === null) return
        const next = new Set(this.likedIds)
        if (event.liked) {
          next.add(event.trackId)
          this.knownUnliked.delete(event.trackId)
        } else {
          next.delete(event.trackId)
          this.knownUnliked.add(event.trackId)
        }
        this.likedIds = next
        this.emit()
      })
    )
    retain(
      listen<MusicWriteChange>('music-write', ({ payload }) => {
        if (this.disposed || payload.source !== this.source) return
        if (payload.operation === 'setFavorite') {
          const id = payload.track.id
          if (
            this.pendingLiked.get(id) === payload.liked ||
            this.likedIds.has(id) === payload.liked
          )
            return
          this.favoriteEvents++
          this.edits.set(id, { revision: ++this.editRevision, liked: payload.liked })
          const next = new Set(this.likedIds)
          if (payload.liked) {
            next.add(id)
            this.knownUnliked.delete(id)
          } else {
            next.delete(id)
            this.knownUnliked.add(id)
          }
          this.likedIds = next
          void setFavoriteTrackState(this.source, id, payload.liked)
          this.emit()
          const change: FavoriteChange = {
            source: this.source,
            track: payload.track,
            liked: payload.liked
          }
          publishFavoriteChange(change)
          patchLibraryPreviewFavorite(this.source, change)
          return
        }
        this.favoriteEvents++
        this.likesStale = true
        this.emit()
        if (
          payload.operation === 'playlistTrack' ||
          payload.operation === 'updatePlaylist' ||
          payload.operation === 'deletePlaylist'
        ) {
          if (this.activeRead) this.refreshQueued = true
          else this.reloadLikes()
        }
      })
    )
  }

  private syncRevalidation() {
    this.revalidationCleanup?.()
    this.revalidationCleanup = undefined
    if (
      this.disposed ||
      !this.profile?.reference ||
      !this.canReadLikes ||
      !isTauri() ||
      !globalThis.window
    )
      return
    const revalidate = () => {
      if (document.visibilityState === 'hidden' || this.activeRead) return
      if (this.lastReadFailed && !this.likesRetryAllowed) return
      const now = Date.now()
      const deadline = this.lastReadFailed
        ? this.lastAttempt + likesRetryDelay(this.likesFailureCount)
        : this.lastSuccess + LIKES_TTL
      if (now < deadline) return
      this.likesAutoRefresh = true
      this.reloadLikes()
    }
    window.addEventListener('focus', revalidate)
    document.addEventListener('visibilitychange', revalidate)
    const timer = window.setInterval(revalidate, LIKES_RETRY_BASE)
    this.revalidationCleanup = () => {
      window.removeEventListener('focus', revalidate)
      document.removeEventListener('visibilitychange', revalidate)
      window.clearInterval(timer)
    }
  }

  flushPendingLikes(): boolean {
    if (!this.likesPending || this.disposed) return false
    this.likesPending = false
    this.loadLikes()
    return true
  }

  private scheduleLikes(defer: boolean) {
    if (defer) {
      this.likesPending = true
      this.emit()
    } else {
      this.likesPending = false
      this.loadLikes()
    }
  }

  private updateProfileState(
    next: AccountProfile | null,
    extra?: { loading?: boolean; error?: string; clearError?: boolean }
  ) {
    const prevReference = this.profile?.reference
    this.profile = next
    if (extra?.loading !== undefined) this.loading = extra.loading
    if (extra?.clearError) this.error = undefined
    else if (extra?.error !== undefined) this.error = extra.error
    const nextReference = this.profile?.reference
    if (prevReference !== nextReference) {
      this.syncRevalidation()
      // Defer the active source's favorite read until AccountStore has
      // invalidated the previous account's native cache and updated library-api.
      this.scheduleLikes(this.isCurrentSource())
    } else {
      this.emit()
    }
  }

  private loadProfile() {
    const serial = ++this.generation
    const hasAccountCap = Boolean(
      this.source && this.descriptor?.capabilities.includes('account') && isTauri()
    )
    this.updateProfileState(null, { loading: hasAccountCap, clearError: true })
    if (!hasAccountCap) return
    void (async () => {
      const saved = await musicClient.currentAccount(this.source)
      if (this.disposed || serial !== this.generation) return
      const snapshot = saved ? accountProfile(saved) : null
      this.updateProfileState(reconcileProfile(this.profile, snapshot), { loading: false })
      const result = await musicClient.account(this.source, { operation: 'profile' })
      if (this.disposed || serial !== this.generation) return
      if (result.type !== 'profile') throw new Error('账号资料响应无效')
      const current = result.data ? accountProfile(result.data) : null
      this.updateProfileState(reconcileProfile(this.profile, current))
    })()
      .catch((cause) => {
        reportCaughtError('app/src/features/account/account-state.tsx', cause)
        if (!this.disposed && serial === this.generation) {
          this.error = errorText(cause)
          this.loading = false
          this.emit()
        }
      })
      .finally(() => {
        if (!this.disposed && serial === this.generation && this.loading) {
          this.loading = false
          this.emit()
        }
      })
  }

  private loadLikes() {
    const serial = ++this.likesGeneration
    const autoRefresh = this.likesAutoRefresh
    this.likesAutoRefresh = false
    if (!autoRefresh) {
      this.likesFailureCount = 0
      this.likesRetryAllowed = true
      this.likesError = undefined
    }
    const reference = this.profile?.reference
    if (!reference || !this.canReadLikes || !isTauri()) {
      this.activeRead = false
      this.likesRefreshing = false
      this.likesReady = this.globalLikesReady
      this.emit()
      return
    }
    const forceRefresh = this.forceLikesRefresh || this.globalLikesReady
    this.forceLikesRefresh = false
    const revision = this.editRevision
    const eventRevision = this.favoriteEvents
    const currentRead = () =>
      !this.disposed && serial === this.likesGeneration && eventRevision === this.favoriteEvents
    this.refreshQueued = false
    this.activeRead = true
    this.lastAttempt = Date.now()
    this.likesRefreshing = true
    this.likesStale = true
    this.emit()

    const query = (request: MusicReadRequest) =>
      forceRefresh && (!('page' in request) || !request.page.cursor)
        ? musicClient.refresh(reference.source, request)
        : musicClient.query(reference.source, request)

    const confirmPage = (items: readonly EntityRef[]) => {
      if (!currentRead()) return
      const next = new Set(this.likedIds)
      for (const item of items) {
        const edit = this.edits.get(item.id)
        if ((!edit || edit.revision <= revision || edit.liked) && next.size < 100_000)
          next.add(item.id)
      }
      if (next.size !== this.likedIds.size) {
        this.likedIds = next
        this.emit()
      }
    }

    const canToggleLike = this.canToggleLike
    const hasFavoritesRead = this.hasFavoritesRead
    const source = this.source

    void (async () => {
      if (canToggleLike) {
        const result = await query({ operation: 'favorites' })
        if (result.type !== 'favorites') throw new Error('收藏状态响应无效')
        if (
          result.data.length > 100_000 ||
          result.data.some((item) => item.source !== source || item.kind !== 'track')
        )
          throw new Error('收藏歌曲引用无效或超过数量上限')
        return result.data
      }
      let playlist: EntityRef | undefined
      if (!hasFavoritesRead) {
        const result = await query({ operation: 'librarySummary' })
        if (!currentRead()) return []
        if (result.type !== 'summary') throw new Error('音乐库摘要响应无效')
        if (result.data.likedError && !result.data.likedPlaylist)
          throw new Error('无法读取喜欢的音乐歌单')
        playlist = result.data.likedPlaylist?.reference
        if (!playlist) return []
        if (playlist.source !== reference.source || playlist.kind !== 'playlist')
          throw new Error('喜欢的音乐歌单引用无效')
      }
      const items: EntityRef[] = []
      let cursor: string | null = null
      const seen = new Set<string>()
      let pages = 0
      do {
        if (++pages > 4000) throw new Error('收藏状态超过分页上限')
        const result = await query({
          ...(playlist
            ? { operation: 'tracks' as const, entity: playlist }
            : { operation: 'favoritesPage' as const }),
          page: { cursor, limit: 100 }
        })
        if (!currentRead()) return []
        if (result.type !== 'favoritesPage' && result.type !== 'tracks')
          throw new Error('收藏状态响应无效')
        const references =
          result.type === 'tracks'
            ? result.data.items.map((item) => item.reference)
            : result.data.items
        if (references.some((item) => item.source !== reference.source || item.kind !== 'track'))
          throw new Error('收藏歌曲引用无效')
        items.push(...references)
        cursor = result.data.nextCursor
        if (items.length > 100_000 || (cursor && seen.has(cursor)))
          throw new Error('收藏状态超过数量上限或返回重复游标')
        confirmPage(references)
        if (cursor) seen.add(cursor)
      } while (cursor)
      return items
    })()
      .then((items) => {
        if (!currentRead()) return
        const next = new Set(items.map((value) => value.id))
        for (const [id, edit] of this.edits) {
          if (edit.revision > revision) {
            if (edit.liked) next.add(id)
            else next.delete(id)
          } else if (!this.pending.has(id)) this.edits.delete(id)
        }
        for (const id of this.pending) {
          if (this.likedIds.has(id)) next.add(id)
          else next.delete(id)
        }
        this.globalLikesReady = true
        for (const id of this.knownUnliked) {
          if (next.has(id)) this.knownUnliked.delete(id)
        }
        this.lastSuccess = Date.now()
        this.lastReadFailed = false
        this.likesFailureCount = 0
        this.likesRetryAllowed = true
        this.likesError = undefined
        this.likedIds = next
        this.likesReady = true
        this.likesStale = false
        void replaceFavoritesSnapshot(this.source, next, this.lastSuccess, true)
        this.emit()
      })
      .catch((cause) => {
        reportCaughtError('app/src/features/account/account-state.tsx', cause)
        if (currentRead()) {
          this.lastReadFailed = true
          this.likesFailureCount += 1
          const code = errorCode(cause)
          this.likesRetryAllowed = !code || !LIKES_NON_RETRYABLE.has(code)
          this.likesError = errorText(cause)
          this.likesStale = true
          this.emit()
        }
      })
      .finally(() => {
        if (!this.disposed && serial === this.likesGeneration) {
          this.activeRead = false
          this.likesRefreshing = false
          this.emit()
          if (this.refreshQueued) {
            this.refreshQueued = false
            this.forceLikesRefresh = true
            this.loadLikes()
          }
        }
      })
  }

  readonly setProfile = (value: AccountProfile | null) => {
    invalidateNativeCache(undefined, 'context', 'account-state.setProfile')
    this.generation++
    this.likesGeneration++
    this.updateProfileState(value, { loading: false, clearError: true })
  }

  readonly confirmLikedTracks = (tracks: readonly Track[]) => {
    const next = new Set(this.likedIds)
    for (const track of tracks) {
      if (track.source.kind !== 'online') continue
      const ref = track.source.track.reference
      if (
        ref.source !== this.source ||
        ref.kind !== 'track' ||
        this.edits.has(ref.id) ||
        this.knownUnliked.has(ref.id)
      )
        continue
      if (next.size < 100_000) next.add(ref.id)
    }
    if (next.size === this.likedIds.size) return
    this.likedIds = next
    this.emit()
  }

  readonly reloadLikes = () => {
    if (this.activeRead) return
    this.forceLikesRefresh = true
    this.loadLikes()
  }

  readonly toggleLike = async (id: string, notification?: FavoriteNotificationMeta) => {
    if (
      !this.profile ||
      (!this.globalLikesReady && !this.likedIds.has(id) && !this.knownUnliked.has(id)) ||
      !this.canToggleLike ||
      this.pending.has(id)
    )
      return
    const nextLiked = !this.likedIds.has(id)
    const source = this.profile.reference.source
    this.pending.add(id)
    this.pendingLiked.set(id, nextLiked)
    this.pendingLikes = new Set(this.pending)
    this.emit()
    try {
      await musicClient.write(source, {
        operation: 'setFavorite',
        track: { source, kind: 'track', id },
        liked: nextLiked
      })
      this.edits.set(id, { revision: ++this.editRevision, liked: nextLiked })
      const next = new Set(this.likedIds)
      if (nextLiked) {
        next.add(id)
        this.knownUnliked.delete(id)
      } else {
        next.delete(id)
        this.knownUnliked.add(id)
      }
      this.likedIds = next
      void setFavoriteTrackState(this.source, id, nextLiked)
      this.emit()
      const change: FavoriteChange = {
        source: this.source,
        track: { source: this.source, kind: 'track', id } satisfies EntityRef,
        liked: nextLiked
      }
      publishFavoriteChange(change)
      patchLibraryPreviewFavorite(this.source, change)
      if (notification) notifyFavorite(notification, nextLiked)
    } finally {
      this.pending.delete(id)
      this.pendingLiked.delete(id)
      this.pendingLikes = new Set(this.pending)
      this.emit()
    }
  }
}

class AccountStore {
  private controllers = new Map<string, SourceAccountController>()
  private listeners = new Map<string, Set<() => void>>()
  private currentSource = ''
  private libraryAccountInitialized = false
  private lastLibraryAccount: AccountRef | null = null

  private syncLibraryAccount(): boolean {
    const next = this.currentSource
      ? (this.controllers.get(this.currentSource)?.getSnapshot().profile?.reference ?? null)
      : null
    if (this.libraryAccountInitialized && this.lastLibraryAccount === next) return false
    this.libraryAccountInitialized = true
    this.lastLibraryAccount = next
    resetAccountCache()
    setLibraryAccount(next)
    return true
  }

  setCurrentSource(source: string) {
    if (this.currentSource === source) return
    this.currentSource = source
    if (this.libraryAccountInitialized && this.syncLibraryAccount()) {
      this.flushPendingLikes()
    }
  }

  flushPendingLikes(): boolean {
    let flushed = false
    for (const controller of this.controllers.values()) {
      if (controller.flushPendingLikes()) flushed = true
    }
    return flushed
  }

  subscribe = (source: string, listener: () => void): (() => void) => {
    let set = this.listeners.get(source)
    if (!set) {
      set = new Set()
      this.listeners.set(source, set)
    }
    set.add(listener)
    return () => {
      const current = this.listeners.get(source)
      if (!current) return
      current.delete(listener)
      if (current.size === 0) this.listeners.delete(source)
    }
  }

  private notifySource(source: string) {
    if (source === this.currentSource && this.syncLibraryAccount()) {
      if (this.flushPendingLikes()) return
    }
    const set = this.listeners.get(source)
    if (!set) return
    for (const listener of [...set]) listener()
  }

  getSnapshot = (source: string): AccountState => {
    return this.controllers.get(source)?.getSnapshot() ?? unavailableAccount
  }

  prepareSources(statuses: readonly SourceStatus[]) {
    for (const item of statuses) {
      const source = item.descriptor.source
      if (!this.controllers.has(source)) {
        const descriptor = statuses.find(
          (value) => value.descriptor.source === source && value.enabled
        )?.descriptor
        this.controllers.set(
          source,
          new SourceAccountController(
            source,
            descriptor,
            () => this.notifySource(source),
            () => this.currentSource === source
          )
        )
      }
    }
  }

  syncSources(statuses: readonly SourceStatus[]) {
    const activeSources = new Set(statuses.map((item) => item.descriptor.source))
    for (const [source, controller] of [...this.controllers]) {
      if (!activeSources.has(source)) {
        controller.dispose()
        this.controllers.delete(source)
        this.notifySource(source)
      }
    }
    for (const source of [...activeSources].sort()) {
      const descriptor = statuses.find(
        (value) => value.descriptor.source === source && value.enabled
      )?.descriptor
      let controller = this.controllers.get(source)
      if (!controller) {
        controller = new SourceAccountController(
          source,
          descriptor,
          () => this.notifySource(source),
          () => this.currentSource === source
        )
        this.controllers.set(source, controller)
        controller.start()
      } else {
        controller.syncDescriptor(descriptor)
        controller.start()
      }
    }
    if (this.syncLibraryAccount()) {
      this.flushPendingLikes()
    }
  }

  reset() {
    this.libraryAccountInitialized = false
    this.lastLibraryAccount = null
    for (const [source, controller] of [...this.controllers]) {
      controller.dispose()
      this.controllers.delete(source)
      this.notifySource(source)
    }
  }
}

const accountStore = new AccountStore()

export function startAccountStoreSync(): () => void {
  const sync = () => {
    const { statuses, preferences } = getMusicSourcesSnapshot()
    accountStore.setCurrentSource(preferences?.current ?? '')
    accountStore.syncSources(statuses)
  }
  const stop = subscribeMusicSources(sync)
  sync()
  return () => {
    stop()
    accountStore.reset()
  }
}

export function AccountProvider({ children }: { children: ReactNode }) {
  const { statuses, preferences } = useMusicSources()
  accountStore.setCurrentSource(preferences?.current ?? '')
  // Seed initial snapshots (e.g. stored favorites) without side effects before first paint.
  accountStore.prepareSources(statuses)
  useEffect(() => {
    accountStore.syncSources(statuses)
  }, [statuses])
  useEffect(
    () => () => {
      accountStore.reset()
    },
    []
  )
  return children
}

const noopSubscribe = () => () => {}

function useResolvedSource(source?: string): string {
  const subscribe = source !== undefined ? noopSubscribe : subscribeMusicSources
  const getSnapshot = useCallback(
    () => (source !== undefined ? source : (getMusicSourcesSnapshot().preferences?.current ?? '')),
    [source]
  )
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot)
}

export function getAccountSnapshot(source?: string): AccountState {
  const target = source ?? getMusicSourcesSnapshot().preferences?.current ?? ''
  return target ? accountStore.getSnapshot(target) : unavailableAccount
}

export function useSourceAccount(source: string): AccountState {
  const subscribe = useCallback(
    (listener: () => void) => (source ? accountStore.subscribe(source, listener) : () => {}),
    [source]
  )
  const getSnapshot = useCallback(
    () => (source ? accountStore.getSnapshot(source) : unavailableAccount),
    [source]
  )
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot)
}

export function useAccountProfile(source?: string): AccountProfile | null {
  const target = useResolvedSource(source)
  const subscribe = useCallback(
    (listener: () => void) => (target ? accountStore.subscribe(target, listener) : () => {}),
    [target]
  )
  const getSnapshot = useCallback(
    () => (target ? accountStore.getSnapshot(target).profile : null),
    [target]
  )
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot)
}

export function useTrackFavorite(
  source: string | undefined,
  trackId: string | undefined
): TrackFavoriteState {
  const target = source ?? ''
  const subscribe = useCallback(
    (listener: () => void) =>
      target && trackId !== undefined ? accountStore.subscribe(target, listener) : () => {},
    [target, trackId]
  )
  const cached = useRef<{
    source: string
    trackId: string
    toggleLike: AccountState['toggleLike']
    state: TrackFavoriteState
  } | null>(null)
  const getSnapshot = useCallback((): TrackFavoriteState => {
    if (!target || trackId === undefined) return unavailableTrackFavorite
    const account = accountStore.getSnapshot(target)
    const signedIn = Boolean(account.profile)
    const status = account.favoriteStatus(trackId)
    const pending = account.pendingLikes.has(trackId)
    const canToggle = account.canToggleLike
    const refreshing = account.likesRefreshing
    const stale = account.likesStale
    const error = account.likesError
    const prev = cached.current
    if (
      prev &&
      prev.source === target &&
      prev.trackId === trackId &&
      prev.toggleLike === account.toggleLike &&
      prev.state.signedIn === signedIn &&
      prev.state.status === status &&
      prev.state.pending === pending &&
      prev.state.canToggle === canToggle &&
      prev.state.refreshing === refreshing &&
      prev.state.stale === stale &&
      prev.state.error === error
    )
      return prev.state
    const state: TrackFavoriteState = {
      signedIn,
      status,
      pending,
      canToggle,
      refreshing,
      stale,
      error,
      toggle: (notification?: FavoriteNotificationMeta) => account.toggleLike(trackId, notification)
    }
    cached.current = { source: target, trackId, toggleLike: account.toggleLike, state }
    return state
  }, [target, trackId])
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot)
}

const getAccount = (target: string) => accountStore.getSnapshot(target)

export function useAccount(source?: string) {
  const target = useResolvedSource(source)
  const state = useSourceAccount(target)
  return { ...state, getAccount }
}
