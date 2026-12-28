import { reportCaughtError } from '@/lib/diagnostics'
import { trackShareLink } from '@/features/music/share-links'
import { favoriteId, favoriteNotificationMeta, onlineReference } from '@/features/music/references'
import { getMusicSourcesSnapshot } from '@/features/music/use-music-sources'
import { PluginSongMenuItems, useHiddenSongMenuItems } from '@/plugins/song-menu'
import { AggregatePlaylistPicker } from '@/features/aggregate/aggregate-playlist-picker'
import { ContextMenu } from '@base-ui/react/context-menu'
import {
  ChevronRight,
  Copy,
  Download,
  Ellipsis,
  FolderOpen,
  FolderPlus,
  Heart,
  Info,
  ListMinus,
  ListPlus,
  LocateFixed,
  Play,
  RefreshCw,
  Share2,
  Tags,
  Trash2
} from 'lucide-react'
import {
  createContext,
  useCallback,
  useContext,
  useMemo,
  useRef,
  useState,
  type ReactElement,
  type ReactNode
} from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { writeText } from '@tauri-apps/plugin-clipboard-manager'
import { nativeCall, type Track } from '@/lib/player'
import { isAndroid } from '@/lib/platform'
import {
  Dialog,
  DialogDescription,
  DialogContent,
  DialogHeader,
  DialogTitle
} from '@/components/ui/dialog'
import { useAccount } from '@/features/account/account'
import { LocalTagEditorDialog } from '@/features/local/tag-editor-dialog'
import { useDownloads } from '@/features/downloads/download-provider'
import { ActionButton } from '@/components/music/action-button'
import { SongInformationContent } from './song-information'
export function songCopyName(track: Track) {
  return `${track.title} - ${track.artist}`
}

type SongActionsValue = {
  songLink: (track: Track) => string
  collectAggregate: (track: Track) => void
  collect: (track: Track) => void
  collectGroup: (tracks: Track[]) => void
  details: (track: Track) => void
  edit: (track: Track) => void
  confirmDeleteLocal: (track: Track) => void
  run: (
    operation: () => void | Promise<unknown>,
    notice?: string | ((result: unknown) => string | undefined)
  ) => void
  copy: (text: string) => void
}

const SongActionsContext = createContext<SongActionsValue | null>(null)

export function useSongActions() {
  const actions = useContext(SongActionsContext)
  if (!actions) throw new Error('SongActionsProvider is required')
  return actions
}

export function SongActionsProvider({
  children,
  onError,
  onNotice
}: {
  children: ReactNode
  onError: (error: unknown) => void
  onNotice: (message: string) => void
}) {
  const [collectTrack, setCollectTrack] = useState<Track>()
  const [aggregateTrack, setAggregateTrack] = useState<Track>()
  const [collectGroup, setCollectGroup] = useState<Track[]>()
  const [track, setTrack] = useState<Track>()
  const [editTrack, setEditTrack] = useState<Track>()
  const [deleteTrack, setDeleteTrack] = useState<Track>()
  const [deleting, setDeleting] = useState(false)
  const copying = useRef(false)
  const callbacksRef = useRef({ onError, onNotice })
  callbacksRef.current = { onError, onNotice }

  const songLink = useCallback((item: Track) => {
    const sources = getMusicSourcesSnapshot()
      .statuses.filter((status) => status.enabled)
      .map((status) => status.descriptor)
    return trackShareLink(item, sources)
  }, [])

  const run = useCallback(
    (
      operation: () => void | Promise<unknown>,
      notice?: string | ((result: unknown) => string | undefined)
    ) => {
      void Promise.resolve()
        .then(operation)
        .then((result) => {
          const message = typeof notice === 'function' ? notice(result) : notice
          if (message) callbacksRef.current.onNotice(message)
        })
        .catch((cause) => {
          reportCaughtError('songActions.run', cause)
          callbacksRef.current.onError(cause)
        })
    },
    []
  )

  const copyText = useCallback(async (text: string) => {
    if (!text || copying.current) return
    copying.current = true
    try {
      await writeText(text)
      callbacksRef.current.onNotice('已复制到剪贴板。')
    } catch (cause) {
      reportCaughtError('app/src/components/music/song-actions.tsx', cause)

      callbacksRef.current.onError(cause)
    } finally {
      copying.current = false
    }
  }, [])

  const value = useMemo<SongActionsValue>(
    () => ({
      songLink,
      collect: setCollectTrack,
      collectAggregate: setAggregateTrack,
      collectGroup: setCollectGroup,
      details: setTrack,
      edit: setEditTrack,
      confirmDeleteLocal: setDeleteTrack,
      run,
      copy: (text) => {
        void copyText(text)
      }
    }),
    [songLink, run, copyText]
  )

  return (
    <SongActionsContext.Provider value={value}>
      {children}
      <AggregatePlaylistPicker
        track={aggregateTrack ?? collectTrack}
        tracks={collectGroup}
        onClose={() => {
          setCollectTrack(undefined)
          setCollectGroup(undefined)
          setAggregateTrack(undefined)
        }}
        onNotice={onNotice}
      />
      <Dialog
        open={!!track}
        onOpenChange={(open) => {
          if (!open) setTrack(undefined)
        }}
      >
        <DialogContent className="song-information-dialog" style={{ width: 560 }}>
          <DialogHeader>
            <DialogTitle>歌曲详情</DialogTitle>
            <DialogDescription>查看歌曲信息与文件元数据。</DialogDescription>
          </DialogHeader>
          {track && <SongInformationContent key={track.key} track={track} songLink={songLink} />}
        </DialogContent>
      </Dialog>
      {editTrack && (
        <LocalTagEditorDialog
          key={editTrack.key}
          track={editTrack}
          onClose={() => setEditTrack(undefined)}
          onSaved={(updated) => {
            setEditTrack(undefined)
            onNotice(`已更新「${updated.title}」的标签。`)
          }}
        />
      )}
      {deleteTrack && (
        <Dialog
          open
          onOpenChange={(open) => {
            if (!open && !deleting) setDeleteTrack(undefined)
          }}
        >
          <DialogContent>
            <DialogHeader>
              <DialogTitle>删除本地文件</DialogTitle>
              <DialogDescription>
                「{deleteTrack.title}」{deleteTrack.artist ? `（${deleteTrack.artist}）` : ''}
                ：此操作将永久删除磁盘上的本地音频文件并从本地曲库移除，无法恢复。
              </DialogDescription>
            </DialogHeader>
            <div className="flex justify-end gap-2">
              <ActionButton
                variant="outline"
                disabled={deleting}
                onClick={() => setDeleteTrack(undefined)}
              >
                取消
              </ActionButton>
              <ActionButton
                variant="destructive"
                disabled={deleting}
                onClick={() => {
                  if (deleting) return
                  const target = deleteTrack
                  setDeleting(true)
                  void nativeCall('delete_local_track', { key: target.key })
                    .then(() => {
                      setDeleteTrack(undefined)
                      onNotice('已删除本地文件。')
                    })
                    .catch((cause) => {
                      reportCaughtError('app/src/components/music/song-actions.tsx', cause)
                      onError(cause)
                    })
                    .finally(() => {
                      setDeleting(false)
                    })
                }}
              >
                确认删除
              </ActionButton>
            </div>
          </DialogContent>
        </Dialog>
      )}
    </SongActionsContext.Provider>
  )
}

function SongMenuItems({
  track,
  onPlay,
  busy = false,
  onRemove,
  removeLabel = '从列表删除',
  onRemoveFromSource,
  removeFromSourceLabel = '从原歌单删除',
  onLocate
}: {
  track: Track
  onPlay: () => void
  busy?: boolean
  onRemove?: () => void | Promise<unknown>
  removeLabel?: string
  onRemoveFromSource?: () => void | Promise<unknown>
  removeFromSourceLabel?: string
  onLocate?: () => void
}) {
  const Part = ContextMenu
  const actions = useSongActions()
  const downloads = useDownloads()
  const hidden = useHiddenSongMenuItems ? useHiddenSongMenuItems() : new Set<string>()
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
  const editableLocal =
    track.source.kind === 'local' &&
    !track.source.cue &&
    !track.source.path.toLowerCase().endsWith('.ncm')
  return (
    <>
      {onLocate && !hidden.has('locate') && (
        <Part.Item onClick={onLocate}>
          <LocateFixed aria-hidden="true" />
          定位到
        </Part.Item>
      )}
      {!unavailable && !hidden.has('play') && (
        <Part.Item onClick={() => actions.run(onPlay)}>
          <Play aria-hidden="true" />
          播放
        </Part.Item>
      )}
      {!unavailable && !hidden.has('next') && (
        <Part.Item
          onClick={() =>
            actions.run(
              () => nativeCall('append_queue', { keys: [track.key] }),
              `已将「${track.title}」设为下一首播放。`
            )
          }
        >
          <ListPlus aria-hidden="true" />
          下一首播放
        </Part.Item>
      )}
      {!unavailable && track.source.kind === 'online' && !hidden.has('download') && (
        <Part.Item
          onClick={() =>
            actions.run(
              () => downloads.start(track),
              (result) => (typeof result === 'string' ? result.slice(0, 512) : undefined)
            )
          }
        >
          <Download aria-hidden="true" />
          下载
        </Part.Item>
      )}
      {!unavailable &&
        !hidden.has('like') &&
        canToggleLike !== false &&
        id !== undefined &&
        profile && (
          <Part.Item
            disabled={status === 'unknown' || pendingLikes.has(id)}
            title={
              status === 'unknown' && likesRefreshing
                ? '正在读取收藏状态'
                : likesError
                  ? `${status === 'unknown' ? '收藏状态待确认；' : ''}收藏状态读取失败：${likesError}；可重新读取。`
                  : status === 'unknown'
                    ? '收藏状态待确认，可重新读取。'
                    : likesStale
                      ? '收藏状态可能已过期'
                      : undefined
            }
            onClick={() => {
              if (id !== undefined)
                actions.run(() => toggleLike(id, favoriteNotificationMeta(track)))
            }}
          >
            {status === 'unknown' ? <Ellipsis aria-hidden="true" /> : <Heart aria-hidden="true" />}
            {status === 'unknown' ? '收藏状态待确认' : liked ? '取消收藏' : '收藏'}
          </Part.Item>
        )}
      {!unavailable &&
        !hidden.has('like') &&
        id !== undefined &&
        (status === 'unknown' || likesStale || likesError) && (
          <Part.Item disabled={likesRefreshing} onClick={reloadLikes}>
            <RefreshCw aria-hidden="true" />
            {likesRefreshing ? '正在读取收藏状态…' : '重新读取收藏状态'}
          </Part.Item>
        )}
      <PluginSongMenuItems track={track} run={(work, notice) => actions.run(work, notice)} />
      {!unavailable && <Part.Separator />}
      {!unavailable && !hidden.has('add-to-playlist') && (
        <Part.Item onClick={() => actions.collectAggregate(track)}>
          <FolderPlus aria-hidden="true" />
          添加到歌单
        </Part.Item>
      )}
      {track.source.kind === 'local' ? (
        <>
          {!isAndroid() && !hidden.has('open-folder') && (
            <Part.Item
              onClick={() =>
                actions.run(() => nativeCall('open_local_track_folder', { key: track.key }))
              }
            >
              <FolderOpen aria-hidden="true" />
              打开文件所在位置
            </Part.Item>
          )}
          {!hidden.has('copy-path') && (
            <Part.Item
              onClick={() => actions.copy(track.source.kind === 'local' ? track.source.path : '')}
            >
              <Copy aria-hidden="true" />
              复制文件路径
            </Part.Item>
          )}
          {editableLocal && !isAndroid() && !unavailable && !hidden.has('edit-tags') && (
            <Part.Item onClick={() => actions.edit(track)}>
              <Tags aria-hidden="true" />
              编辑标签
            </Part.Item>
          )}
          {!hidden.has('details') && (
            <Part.Item onClick={() => actions.details(track)}>
              <Info aria-hidden="true" />
              更多信息
            </Part.Item>
          )}
          {!unavailable &&
            !hidden.has('delete-local') &&
            !track.source.cue &&
            !track.source.path.startsWith('nons-saf') && (
              <Part.Item
                className="song-menu-remove"
                onClick={() => actions.confirmDeleteLocal(track)}
              >
                <Trash2 aria-hidden="true" />
                删除本地文件
              </Part.Item>
            )}
        </>
      ) : (
        !hidden.has('share') && (
          <Part.SubmenuRoot>
            <Part.SubmenuTrigger>
              <Share2 aria-hidden="true" />
              分享
              <ChevronRight className="ml-auto" aria-hidden="true" />
            </Part.SubmenuTrigger>
            <Part.Portal>
              <Part.Positioner className="z-[71]" sideOffset={4}>
                <Part.Popup className="song-context-menu">
                  {actions.songLink(track) && (
                    <Part.Item onClick={() => actions.copy(actions.songLink(track))}>
                      <Copy aria-hidden="true" />
                      复制歌曲链接
                    </Part.Item>
                  )}
                  <Part.Item onClick={() => actions.copy(songCopyName(track))}>
                    <Copy aria-hidden="true" />
                    复制歌曲名称
                  </Part.Item>
                  {!hidden.has('details') && (
                    <Part.Item onClick={() => actions.details(track)}>
                      <Info aria-hidden="true" />
                      更多信息
                    </Part.Item>
                  )}
                </Part.Popup>
              </Part.Positioner>
            </Part.Portal>
          </Part.SubmenuRoot>
        )
      )}
      {onRemoveFromSource && !unavailable && !hidden.has('remove') && (
        <Part.Item
          className="song-menu-remove"
          onClick={() => actions.run(onRemoveFromSource, '已从原歌单删除。')}
        >
          <Trash2 aria-hidden="true" />
          {removeFromSourceLabel}
        </Part.Item>
      )}
      {onRemove && !unavailable && !hidden.has('remove') && (
        <Part.Item
          className="song-menu-remove"
          onClick={() => {
            if (onRemove) actions.run(onRemove, '已移除歌曲。')
          }}
        >
          <ListMinus aria-hidden="true" />
          {removeLabel}
        </Part.Item>
      )}
    </>
  )
}

export function SongContextMenu({
  track,
  render,
  children,
  onPlay,
  busy = false,
  onRemove,
  removeLabel = '从列表删除',
  onRemoveFromSource,
  removeFromSourceLabel,
  onLocate,
  onOpenChange
}: {
  track: Track
  render: ReactElement
  children: ReactNode
  onPlay: () => void
  busy?: boolean
  onRemove?: () => void | Promise<unknown>
  removeLabel?: string
  onRemoveFromSource?: () => void | Promise<unknown>
  removeFromSourceLabel?: string
  onLocate?: () => void
  /** Touch screens open this menu from a long press, which still delivers a click on release. */
  onOpenChange?: (open: boolean) => void
}) {
  return (
    <ContextMenu.Root disabled={isAndroid()} onOpenChange={onOpenChange}>
      <ContextMenu.Trigger render={render} tabIndex={isAndroid() ? undefined : 0}>
        {children}
      </ContextMenu.Trigger>
      <ContextMenu.Portal>
        <ContextMenu.Positioner className="z-[70]" sideOffset={4}>
          <ContextMenu.Popup className="song-context-menu" aria-label={`${track.title} 的歌曲菜单`}>
            <SongMenuItems
              track={track}
              onPlay={onPlay}
              busy={busy}
              onRemove={onRemove}
              removeLabel={removeLabel}
              onRemoveFromSource={onRemoveFromSource}
              removeFromSourceLabel={removeFromSourceLabel}
              onLocate={onLocate}
            />
          </ContextMenu.Popup>
        </ContextMenu.Positioner>
      </ContextMenu.Portal>
    </ContextMenu.Root>
  )
}
