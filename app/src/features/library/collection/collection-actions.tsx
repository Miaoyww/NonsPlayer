import { playAggregate, useAggregateReplacement } from '@/features/aggregate/aggregate-library'
import { reportCaughtError } from '@/lib/diagnostics'
import { ErrorNotice } from '@/components/error-notice'
import { collectionShareLink } from '@/features/music/share-links'
import { musicClient } from '@/features/music/client'
import { collectionReference } from '@/features/music/references'
import { useMusicSources } from '@/features/music/use-music-sources'
import { TextSkeleton } from '@/components/music/loading'
import { ContextMenu } from '@base-ui/react/context-menu'
import {
  Copy,
  ExternalLink,
  FolderOpen,
  GitBranch,
  ListChecks,
  ListPlus,
  Pencil,
  Play,
  RefreshCw,
  Trash2,
  X
} from 'lucide-react'
import {
  cloneElement,
  createContext,
  Fragment,
  useContext,
  useEffect,
  useRef,
  useState,
  type ReactElement,
  type ReactNode
} from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { writeText } from '@tauri-apps/plugin-clipboard-manager'
import { isAndroid } from '@/lib/platform'
import { errorText } from '@/lib/player'
import { getLibraryTracks, playMusicCollection } from '@/features/library/shared/library-api'
import {
  Dialog,
  DialogClose,
  DialogDescription,
  DialogContent,
  DialogTitle
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Textarea } from '@/components/ui/textarea'
import { Button as ActionButton } from '@/components/ui/button'
import { useAccount } from '@/features/account/account'
import { useMusicNavigation, type MusicCollection } from '@/features/workspace/music-navigation'

export type CollectionActionsValue = {
  link: (item: MusicCollection) => string
  revision: number
  changed: () => void
  edit: (item: MusicCollection) => void
  remove: (item: MusicCollection) => void
  play: (item: MusicCollection, next?: boolean) => void
  manageAggregate: (item: MusicCollection) => void
  copy: (item: MusicCollection) => void
  busy: boolean
  onError: (error: unknown) => void
  onNotice: (message: string) => void
}
const CollectionActions = createContext<CollectionActionsValue | null>(null)
export function useCollectionActions() {
  const value = useContext(CollectionActions)
  if (!value) throw new Error('CollectionActionsProvider is required')
  return value
}
export function CollectionActionsProvider({
  children,
  onError,
  onNotice
}: {
  children: ReactNode
  onError: (error: unknown) => void
  onNotice: (message: string) => void
}) {
  const { statuses } = useMusicSources()
  const sources = statuses.filter((status) => status.enabled).map((status) => status.descriptor)
  const link = (item: MusicCollection) => collectionShareLink(item, sources)
  const { profile } = useAccount()
  const { page, navigate } = useMusicNavigation()
  const [revision, setRevision] = useState(0)
  const replacement = useAggregateReplacement()
  const [target, setTarget] = useState<{ item: MusicCollection; deleting: boolean }>()
  const [name, setName] = useState('')
  const [description, setDescription] = useState('')
  const [ready, setReady] = useState(false)
  const [loading, setLoading] = useState(false)
  const [busy, setBusy] = useState(false)
  const pending = useRef(false)
  const [error, setError] = useState<string>()
  const changed = () => setRevision((v) => v + 1)
  useEffect(() => {
    setTarget(undefined)
  }, [profile?.userId])
  useEffect(() => {
    let disposed = false
    setReady(false)
    setError(undefined)
    setName(target?.item.name ?? '')
    setDescription('')
    setLoading(!!target && !target.deleting)
    if (target && !target.deleting && profile)
      void getLibraryTracks(target.item, 0, profile.userId)
        .then((value) => {
          if (!disposed) {
            setDescription(value.description ?? '')
            setReady(true)
          }
        })
        .catch((cause) => {
          reportCaughtError('app/src/features/library/collection/collection-actions.tsx', cause)

          if (!disposed) setError(errorText(cause))
        })
        .finally(() => {
          if (!disposed) setLoading(false)
        })
    return () => {
      disposed = true
    }
  }, [target, profile?.userId])
  async function play(item: MusicCollection, next = false) {
    if (pending.current) return
    pending.current = true
    setBusy(true)
    try {
      const local = replacement(item)
      if (local || item.localId) {
        const skipped = await playAggregate(local?.id ?? item.localId!, undefined, next)
        onNotice(
          skipped
            ? `已准备聚合歌单，跳过 ${skipped} 首已退出曲库的歌曲。`
            : '已准备聚合歌单播放队列。'
        )
        return
      }
      const truncated = await playMusicCollection(item, next)
      onNotice(
        `${next ? '已按顺序加入下一首播放' : '已替换播放列表'}${truncated ? '（前 1000 首）' : ''}。`
      )
    } catch (cause) {
      reportCaughtError('app/src/features/library/collection/collection-actions.tsx', cause)

      onError(cause)
    } finally {
      pending.current = false
      setBusy(false)
    }
  }
  async function save() {
    if (!target || pending.current || !profile) return
    pending.current = true
    setBusy(true)
    setError(undefined)
    try {
      const playlist = collectionReference(target.item)
      await musicClient.write(
        playlist.source,
        target.deleting
          ? { operation: 'deletePlaylist', playlist }
          : { operation: 'updatePlaylist', playlist, name: name.trim(), description }
      )
      changed()
      setTarget(undefined)
      if (page.collection?.id === target.item.id && page.collection.kind === 'playlist')
        navigate(
          target.deleting ? 'library' : 'collection',
          '',
          target.deleting ? undefined : { ...target.item, name: name.trim() }
        )
      onNotice(target.deleting ? '已删除歌单。' : '已保存歌单信息。')
    } catch (cause) {
      reportCaughtError('app/src/features/library/collection/collection-actions.tsx', cause)

      setError(errorText(cause))
    } finally {
      pending.current = false
      setBusy(false)
    }
  }
  return (
    <CollectionActions.Provider
      value={{
        link,
        manageAggregate: (item) => navigate('local-playlist', '', item),
        revision,
        changed,
        edit: (item) => setTarget({ item, deleting: false }),
        remove: (item) => setTarget({ item, deleting: true }),
        play: (item, next) => {
          void play(item, next)
        },
        busy,
        onError,
        onNotice,
        copy: (item) => {
          const url = link(item)
          if (!url) return
          void writeText(url).then(() => onNotice('已复制分享链接。'), onError)
        }
      }}
    >
      {children}
      <Dialog
        open={!!target}
        onOpenChange={(open) => {
          if (!open && !busy) setTarget(undefined)
        }}
      >
        <DialogContent showCloseButton={!busy}>
          <DialogTitle>{target?.deleting ? '删除歌单' : '编辑歌单信息'}</DialogTitle>
          <DialogDescription>
            {target?.deleting
              ? `确定删除「${target.item.name}」吗？删除后无法恢复。`
              : '修改歌单名称和简介。'}
          </DialogDescription>
          <form
            className="flex flex-col gap-4"
            onSubmit={(event) => {
              event.preventDefault()
              void save()
            }}
          >
            {!target?.deleting && (
              <>
                <label className="flex flex-col gap-2 text-sm">
                  歌单名称
                  <Input
                    value={name}
                    maxLength={40}
                    required
                    disabled={busy || loading}
                    onChange={(event) => setName(event.target.value)}
                  />
                </label>
                <label className="flex flex-col gap-2 text-sm">
                  简介
                  <Textarea
                    className="min-h-28"
                    value={description}
                    maxLength={1000}
                    disabled={busy || loading}
                    onChange={(event) => setDescription(event.target.value)}
                  />
                </label>
              </>
            )}
            {loading && <TextSkeleton />}
            {error && (
              <div className="text-sm text-destructive">
                <ErrorNotice error={error} />
                {!ready && !target?.deleting && (
                  <ActionButton
                    variant="ghost"
                    size="sm"
                    onClick={() => setTarget((value) => (value ? { ...value } : value))}
                  >
                    重试读取
                  </ActionButton>
                )}
              </div>
            )}
            <div className="flex justify-end gap-2">
              <DialogClose render={<ActionButton variant="outline" disabled={busy} />}>
                取消
              </DialogClose>
              <ActionButton
                type="submit"
                variant={target?.deleting ? 'destructive' : 'default'}
                disabled={busy || loading || (!target?.deleting && (!name.trim() || !ready))}
              >
                {busy ? '正在处理…' : target?.deleting ? '删除' : '保存'}
              </ActionButton>
            </div>
          </form>
        </DialogContent>
      </Dialog>
    </CollectionActions.Provider>
  )
}

export type CollectionMenuIconName =
  | 'play'
  | 'next'
  | 'batch'
  | 'copy'
  | 'derive'
  | 'manage'
  | 'edit'
  | 'delete'
  | 'external'
  | 'refresh'
  | 'cancel'

export interface CollectionMenuItem {
  id: string
  label: string
  icon: CollectionMenuIconName
  onClick: () => void
  separatorBefore?: boolean
  disabled?: boolean
  destructive?: boolean
}

type CollectionMenuProfile = {
  userId: string
  reference: { source: string }
}

type CollectionMenuSource = {
  enabled: boolean
  descriptor: { source: string; capabilities: readonly string[] }
}

export function collectionMenuItems({
  item,
  busy,
  actions,
  profile,
  statuses,
  onPlay,
  onNext,
  batch,
  derive
}: {
  item?: MusicCollection
  busy: boolean
  actions: Pick<
    CollectionActionsValue,
    'busy' | 'link' | 'play' | 'copy' | 'manageAggregate' | 'edit' | 'remove'
  >
  profile?: CollectionMenuProfile | null
  statuses: readonly CollectionMenuSource[]
  onPlay?: () => void
  onNext?: () => void
  batch?: { active: boolean; onBatch: () => void }
  derive?: { busy?: boolean; onDerive: () => void }
}): CollectionMenuItem[] {
  const unavailable = busy || actions.busy || !isTauri()
  const editable =
    !!item &&
    !item.localId &&
    !!profile &&
    item.reference?.source === profile.reference.source &&
    statuses.some(
      (value) =>
        value.enabled &&
        value.descriptor.source === item.reference?.source &&
        value.descriptor.capabilities.includes('playlistWrite')
    ) &&
    item.creatorId === profile.userId &&
    !item.liked
  const items: CollectionMenuItem[] = []
  let separator = false
  if (!unavailable && (item || onPlay)) {
    items.push({
      id: 'play',
      label: '播放',
      icon: 'play',
      onClick: () => {
        if (onPlay) onPlay()
        else if (item) actions.play(item)
      }
    })
  }
  if (!unavailable && (item || onNext)) {
    items.push({
      id: 'next',
      label: '下一首播放',
      icon: 'next',
      onClick: () => {
        if (onNext) onNext()
        else if (item) actions.play(item, true)
      }
    })
  }
  if (batch) {
    items.push({
      id: 'batch',
      label: batch.active ? '完成批量操作' : '批量操作',
      icon: 'batch',
      onClick: batch.onBatch
    })
  }
  if (!unavailable && item) separator = items.length > 0
  const push = (entry: CollectionMenuItem) => {
    if (separator) {
      entry.separatorBefore = true
      separator = false
    }
    items.push(entry)
  }
  if (item && actions.link(item)) {
    push({
      id: 'copy',
      label: '复制链接',
      icon: 'copy',
      onClick: () => actions.copy(item)
    })
  }
  if (derive) {
    push({
      id: 'derive',
      label: '派生为聚合歌单',
      icon: 'derive',
      disabled: derive.busy,
      onClick: derive.onDerive
    })
  }
  if (item?.localId && !unavailable) {
    push({
      id: 'manage',
      label: item.playlistType === 'local' ? '管理本地歌单' : '管理聚合歌单',
      icon: 'manage',
      onClick: () => actions.manageAggregate(item)
    })
  }
  if (item?.kind === 'playlist' && editable && !unavailable) {
    push({
      id: 'edit',
      label: '编辑歌单信息',
      icon: 'edit',
      onClick: () => actions.edit(item)
    })
    push({
      id: 'delete',
      label: '删除歌单',
      icon: 'delete',
      destructive: true,
      onClick: () => actions.remove(item)
    })
  }
  return items
}

export function CollectionMenuIcon({ icon }: { icon: CollectionMenuIconName }) {
  switch (icon) {
    case 'play':
      return <Play aria-hidden="true" />
    case 'next':
      return <ListPlus aria-hidden="true" />
    case 'batch':
      return <ListChecks aria-hidden="true" />
    case 'copy':
      return <Copy aria-hidden="true" />
    case 'derive':
      return <GitBranch aria-hidden="true" />
    case 'manage':
      return <FolderOpen aria-hidden="true" />
    case 'edit':
      return <Pencil aria-hidden="true" />
    case 'delete':
      return <Trash2 aria-hidden="true" />
    case 'external':
      return <ExternalLink aria-hidden="true" />
    case 'refresh':
      return <RefreshCw aria-hidden="true" />
    case 'cancel':
      return <X aria-hidden="true" />
  }
}

export function CollectionContextMenu({
  item,
  name,
  busy,
  render,
  children,
  onPlay,
  onNext
}: {
  item?: MusicCollection
  name?: string
  busy: boolean
  render: ReactElement
  children: ReactNode
  onPlay?: () => void
  onNext?: () => void
}) {
  const actions = useCollectionActions()
  const { profile } = useAccount()
  const { statuses } = useMusicSources()
  const items = collectionMenuItems({ item, busy, actions, profile, statuses, onPlay, onNext })
  if (item?.kind === 'artist' || !items.length) return cloneElement(render, undefined, children)
  return (
    <ContextMenu.Root disabled={isAndroid()}>
      <ContextMenu.Trigger render={render} tabIndex={0}>
        {children}
      </ContextMenu.Trigger>
      <ContextMenu.Portal>
        <ContextMenu.Positioner className="z-[70]" sideOffset={4}>
          <ContextMenu.Popup
            className="song-context-menu"
            aria-label={`${name ?? item?.name} 的菜单`}
          >
            {items.map((entry) => (
              <Fragment key={entry.id}>
                {entry.separatorBefore && <ContextMenu.Separator />}
                <ContextMenu.Item
                  className={entry.destructive ? 'song-menu-remove' : undefined}
                  disabled={entry.disabled}
                  onClick={entry.onClick}
                >
                  <CollectionMenuIcon icon={entry.icon} />
                  {entry.label}
                </ContextMenu.Item>
              </Fragment>
            ))}
          </ContextMenu.Popup>
        </ContextMenu.Positioner>
      </ContextMenu.Portal>
    </ContextMenu.Root>
  )
}
