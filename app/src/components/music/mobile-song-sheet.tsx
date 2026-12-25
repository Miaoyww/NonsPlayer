import { Dialog } from '@base-ui/react/dialog'
import { isTauri } from '@tauri-apps/api/core'
import {
  Copy,
  Disc3,
  Download,
  Ellipsis,
  FolderPlus,
  Heart,
  Info,
  Link2Off,
  ListMinus,
  ListPlus,
  LocateFixed,
  RefreshCw,
  Trash2,
  UserRound
} from 'lucide-react'
import { useId, useState, type ButtonHTMLAttributes } from 'react'
import { useAccount } from '@/features/account/account'
import { useDownloads } from '@/features/downloads/download-provider'
import { useLocalPreferences } from '@/features/local/use-local-preferences'
import type { EntityRef } from '@/features/music/types'
import { favoriteId, favoriteNotificationMeta, onlineReference } from '@/features/music/references'
import { useMusicNavigation } from '@/features/workspace/music-navigation'
import { isAndroid } from '@/lib/platform'
import { nativeCall, type Track } from '@/lib/player'
import { OVERLAY_PRIORITY, useOverlayLayer } from '@/motion'
import { ActionButton } from './action-button'
import { Cover } from './cover'
import { MobileSheetMenuItem } from './mobile-sheet-menu-item'
import { TrackArtists } from './music-links'
import { songCopyName, useSongActions } from './song-actions'
import { TrackSourceLabel } from './track-identity'
import { TrackTitle, trackDisplayTitle } from './track-title'

function SheetAction(props: ButtonHTMLAttributes<HTMLButtonElement>) {
  return <MobileSheetMenuItem {...props} />
}

interface ArtistChoice {
  name: string
  reference: EntityRef | null
  local: boolean
}

function trackArtistChoices(track: Track, separators: string[]): ArtistChoice[] {
  let choices: ArtistChoice[]
  if (track.source.kind === 'local') {
    let names = [track.artist]
    for (const separator of separators) {
      if (separator) names = names.flatMap((name) => name.split(separator))
    }
    choices = [...new Set(names.map((name) => name.trim()).filter(Boolean))].map((name) => ({
      name,
      reference: null,
      local: true
    }))
  } else {
    const credits: { name: string; reference?: EntityRef | null }[] = track.source.track.artists
      ?.length
      ? track.source.track.artists
      : track.artist.split(' / ').map((name) => ({ name }))
    choices = credits
      .map((artist) => ({
        name: artist.name.trim(),
        reference: artist.reference ?? null,
        local: false
      }))
      .filter((artist) => artist.name)
  }
  const seen = new Set<string>()
  return choices.filter((artist) => {
    const key = `${artist.local ? 'local' : (artist.reference?.source ?? '')}:${artist.reference?.id ?? artist.name}`
    if (seen.has(key)) return false
    seen.add(key)
    return true
  })
}

export function MobileSongMenuSheet({
  track,
  busy = false,
  loading = false,
  onRefresh,
  mvLinked = false,
  mvBusy = false,
  onMvMenuOpen,
  onUnlinkMv,
  onRemove,
  removeLabel = '从列表删除',
  onRemoveFromSource,
  removeFromSourceLabel = '从原歌单删除',
  onLocate
}: {
  track: Track
  busy?: boolean
  loading?: boolean
  onRefresh?: () => void
  mvLinked?: boolean
  mvBusy?: boolean
  onMvMenuOpen?: () => void
  onUnlinkMv?: () => void
  onRemove?: () => void | Promise<unknown>
  removeLabel?: string
  onRemoveFromSource?: () => void | Promise<unknown>
  removeFromSourceLabel?: string
  onLocate?: () => void
}) {
  const [open, setOpen] = useState(false)
  const sheetId = useId()
  const actions = useSongActions()
  const downloads = useDownloads()
  const { navigate } = useMusicNavigation()
  const { options } = useLocalPreferences()
  const {
    profile,
    favoriteStatus,
    likesRefreshing,
    likesStale,
    likesError,
    reloadLikes,
    pendingLikes,
    toggleLike,
    canToggleLike
  } = useAccount(onlineReference(track)?.source)
  const id = favoriteId(track, profile?.reference)
  const status = id === undefined ? 'unknown' : favoriteStatus(id)
  const liked = status === 'liked'
  const unavailable = busy || !isTauri()
  const localSource = track.source.kind === 'local' ? track.source : undefined
  const shareLink = track.source.kind === 'online' ? actions.songLink(track) : ''
  const albumReference = track.source.kind === 'online' ? track.source.track.albumReference : null
  const showAlbum = !!track.album && (Boolean(localSource) || albumReference !== null)
  const artistChoices = trackArtistChoices(track, options.artistSeparators)
  const artistLabel = artistChoices.map((artist) => artist.name).join(' / ')
  const showArtists = artistChoices.some((artist) => artist.local || artist.reference)
  const showFavorite =
    !unavailable && canToggleLike !== false && id !== undefined && profile !== undefined
  const favoriteTitle =
    status === 'unknown' && likesRefreshing
      ? '正在读取收藏状态'
      : likesError
        ? `${status === 'unknown' ? '收藏状态待确认；' : ''}收藏状态读取失败：${likesError}；可重新读取。`
        : status === 'unknown'
          ? '收藏状态待确认，可重新读取。'
          : likesStale
            ? '收藏状态可能已过期'
            : undefined
  const close = () => setOpen(false)
  useOverlayLayer({
    id: `song-menu-sheet-${sheetId}`,
    active: isAndroid() && open,
    priority: OVERLAY_PRIORITY.sheet,
    onDismiss: close
  })
  const openArtist = (artist: ArtistChoice) => {
    if (artist.local) {
      navigate('local-artist', '', {
        id: 0,
        localId: artist.name,
        reference: null,
        kind: 'artist',
        name: artist.name,
        cover: track.cover,
        subtitle: '',
        trackCount: 0
      })
      return
    }
    if (!artist.reference) return
    navigate('artist', '', {
      id: artist.reference.id,
      reference: artist.reference,
      kind: 'artist',
      name: artist.name,
      cover: '',
      subtitle: '',
      trackCount: 0
    })
  }
  const run = (
    work: () => void | Promise<unknown>,
    notice?: string | ((result: unknown) => string | undefined)
  ) => {
    close()
    actions.run(work, notice)
  }
  return (
    <Dialog.Root
      open={open}
      onOpenChange={(next) => {
        setOpen(next)
        if (next) onMvMenuOpen?.()
      }}
    >
      <Dialog.Trigger
        render={
          <ActionButton
            variant="ghost"
            size="icon-sm"
            className="track-menu-button"
            aria-label={`${track.title} 的操作菜单`}
            disabled={busy}
          />
        }
      >
        <Ellipsis aria-hidden="true" />
      </Dialog.Trigger>
      <Dialog.Portal>
        <Dialog.Backdrop className="song-sheet-backdrop" />
        <Dialog.Popup className="song-bottom-sheet" aria-label={`${track.title} 的歌曲菜单`}>
          <div className="song-sheet-handle" aria-hidden="true" />
          <div className="song-sheet-track">
            <Cover size="small" cover={track.cover} className="song-sheet-cover" />
            <div className="song-sheet-track-info">
              <p className="song-sheet-track-title" title={trackDisplayTitle(track)}>
                <TrackTitle track={track} />
              </p>
              <p
                className="song-sheet-track-artist"
                title={[track.artist, track.album].filter(Boolean).join(' · ')}
              >
                <TrackArtists track={track} />
                {track.album && ` · ${track.album}`}
              </p>
              <div className="song-sheet-source">
                <span>来源</span>
                <TrackSourceLabel track={track} />
              </div>
            </div>
          </div>
          <div className="song-sheet-menu" role="menu" aria-label={`${track.title} 的歌曲操作`}>
            {!unavailable && (
              <div className="song-sheet-quick-actions">
                <SheetAction
                  onClick={() =>
                    run(
                      () => nativeCall('append_queue', { keys: [track.key] }),
                      `已将「${track.title}」设为下一首播放。`
                    )
                  }
                >
                  <ListPlus aria-hidden="true" />
                  下一首播放
                </SheetAction>
                {showFavorite && (
                  <SheetAction
                    disabled={status === 'unknown' || pendingLikes.has(id)}
                    aria-pressed={status === 'unknown' ? undefined : liked}
                    title={favoriteTitle}
                    onClick={() => {
                      if (id !== undefined)
                        run(() => toggleLike(id, favoriteNotificationMeta(track)))
                    }}
                  >
                    {status === 'unknown' ? (
                      <Ellipsis aria-hidden="true" />
                    ) : (
                      <Heart aria-hidden="true" />
                    )}
                    {status === 'unknown' ? '待确认' : liked ? '取消收藏' : '收藏'}
                  </SheetAction>
                )}
                <SheetAction
                  onClick={() => {
                    close()
                    actions.collectAggregate(track)
                  }}
                >
                  <FolderPlus aria-hidden="true" />
                  添加到歌单
                </SheetAction>
                {track.source.kind === 'online' && (
                  <SheetAction
                    onClick={() =>
                      run(
                        () => downloads.start(track),
                        (result) => (typeof result === 'string' ? result.slice(0, 512) : undefined)
                      )
                    }
                  >
                    <Download aria-hidden="true" />
                    下载
                  </SheetAction>
                )}
              </div>
            )}
            {showAlbum && (
              <SheetAction
                onClick={() => {
                  close()
                  if (localSource) {
                    navigate('local-album', '', {
                      id: 0,
                      localId: track.key,
                      reference: null,
                      kind: 'album',
                      name: track.album,
                      cover: track.cover,
                      subtitle: track.artist,
                      trackCount: 0
                    })
                  } else if (albumReference) {
                    navigate('album', '', {
                      id: albumReference.id,
                      reference: albumReference,
                      kind: 'album',
                      name: track.album,
                      cover: track.cover,
                      subtitle: track.artist,
                      trackCount: 0
                    })
                  }
                }}
              >
                <Disc3 aria-hidden="true" />
                <span className="song-sheet-entity-label">专辑 {track.album}</span>
              </SheetAction>
            )}
            {showArtists && (
              <SheetAction
                onClick={() => {
                  close()
                  if (artistChoices.length === 1) {
                    openArtist(artistChoices[0])
                    return
                  }
                  navigate('artist-choice', '', {
                    id: track.key,
                    localId: localSource ? track.key : undefined,
                    reference: null,
                    kind: 'artist',
                    name: '选择艺术家',
                    cover: track.cover,
                    subtitle: artistLabel,
                    trackCount: artistChoices.length,
                    artists: artistChoices.map(({ name, reference }) => ({ name, reference }))
                  })
                }}
              >
                <UserRound aria-hidden="true" />
                <span className="song-sheet-entity-label">艺术家 {artistLabel}</span>
              </SheetAction>
            )}
            {onLocate && (
              <SheetAction
                onClick={() => {
                  close()
                  onLocate()
                }}
              >
                <LocateFixed aria-hidden="true" />
                定位到
              </SheetAction>
            )}
            {!unavailable &&
              id !== undefined &&
              (status === 'unknown' || likesStale || likesError) && (
                <SheetAction disabled={likesRefreshing} onClick={reloadLikes}>
                  <RefreshCw aria-hidden="true" />
                  {likesRefreshing ? '正在读取收藏状态…' : '重新读取收藏状态'}
                </SheetAction>
              )}
            {localSource ? (
              <>
                <SheetAction onClick={() => run(() => actions.copy(localSource.path))}>
                  <Copy aria-hidden="true" />
                  复制文件路径
                </SheetAction>
                <SheetAction
                  onClick={() => {
                    close()
                    actions.details(track)
                  }}
                >
                  <Info aria-hidden="true" />
                  更多信息
                </SheetAction>
                {!unavailable && !localSource.cue && !localSource.path.startsWith('nons-saf') && (
                  <SheetAction
                    className="song-menu-remove"
                    onClick={() => {
                      close()
                      actions.confirmDeleteLocal(track)
                    }}
                  >
                    <Trash2 aria-hidden="true" />
                    删除本地文件
                  </SheetAction>
                )}
              </>
            ) : (
              <>
                {shareLink && (
                  <SheetAction onClick={() => run(() => actions.copy(shareLink))}>
                    <Copy aria-hidden="true" />
                    复制歌曲链接
                  </SheetAction>
                )}
                <SheetAction onClick={() => run(() => actions.copy(songCopyName(track)))}>
                  <Copy aria-hidden="true" />
                  复制歌曲名称
                </SheetAction>
                <SheetAction
                  onClick={() => {
                    close()
                    actions.details(track)
                  }}
                >
                  <Info aria-hidden="true" />
                  更多信息
                </SheetAction>
              </>
            )}
            {mvLinked && onUnlinkMv && (
              <SheetAction
                disabled={mvBusy}
                onClick={() => {
                  close()
                  onUnlinkMv()
                }}
              >
                <Link2Off aria-hidden="true" />
                {mvBusy ? '正在解除 MV 绑定…' : '解除 MV 绑定'}
              </SheetAction>
            )}
            {onRefresh && (
              <SheetAction
                disabled={loading}
                onClick={() => {
                  close()
                  onRefresh()
                }}
              >
                <RefreshCw aria-hidden="true" />
                {loading ? '正在获取歌词…' : '刷新歌词'}
              </SheetAction>
            )}
            {onRemoveFromSource && !unavailable && (
              <SheetAction
                className="song-menu-remove"
                onClick={() => run(onRemoveFromSource, '已从原歌单删除。')}
              >
                <Trash2 aria-hidden="true" />
                {removeFromSourceLabel}
              </SheetAction>
            )}
            {onRemove && !unavailable && (
              <SheetAction
                className="song-menu-remove"
                onClick={() => run(onRemove, '已移除歌曲。')}
              >
                <ListMinus aria-hidden="true" />
                {removeLabel}
              </SheetAction>
            )}
          </div>
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  )
}
