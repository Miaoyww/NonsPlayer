import { reportCaughtError } from '@/lib/diagnostics'
import { useCallback, useEffect, useMemo, useState } from 'react'
import { Plus, Trash2, ArrowUpDown } from 'lucide-react'
import { isTauri } from '@tauri-apps/api/core'
import { MusicPage } from '@/components/music/music-page'
import { PlaylistPageShell } from '@/features/library/playlist/playlist-page-shell'
import { PlaylistTrackList } from '@/features/library/playlist/playlist-track-list'
import { usePlaylistLocate } from '@/features/library/playlist/use-playlist-locate'
import { ActionButton } from '@/components/music/action-button'
import { BatchDownloadButton, BatchToolbar, useTrackBatch } from '@/components/music/batch-toolbar'
import { InfiniteLoad } from '@/components/music/infinite-load'
import { ErrorNotice } from '@/components/error-notice'
import {
  Dialog,
  DialogContent,
  DialogTitle,
  DialogDescription,
  DialogHeader
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { useMusicNavigation } from '@/features/workspace/music-navigation'
import { useMusicSources } from '@/features/music/use-music-sources'
import { usePagedList } from '@/lib/use-paged-list'
import { nativeCall, usePlayer, type Track } from '@/lib/player'
import { musicClient } from '@/features/music/client'
import { onlineReference } from '@/features/music/references'
import { AggregateHeader } from './aggregate-header'
import { PlaylistCard } from '@/features/library/playlist/playlist-card'
import {
  aggregateCollection,
  aggregateContainsTracks,
  allAggregateTracks,
  playAggregate,
  useAggregateLibrary,
  writeAggregate,
  type AggregateMember
} from './aggregate-library'

export function CreateAggregatePlaylist({
  onError,
  variant = 'ghost',
  iconOnly = false
}: {
  onError: (cause: unknown) => void
  variant?: 'ghost' | 'outline'
  iconOnly?: boolean
}) {
  const { reload } = useAggregateLibrary()
  const { navigate } = useMusicNavigation()
  const [create, setCreate] = useState(false)
  const [name, setName] = useState('')
  const [busy, setBusy] = useState(false)
  return (
    <>
      <ActionButton
        variant={variant}
        size={iconOnly ? 'icon' : 'default'}
        aria-label="创建聚合歌单"
        disabled={!isTauri()}
        onClick={() => setCreate(true)}
      >
        <Plus aria-hidden="true" />
        {!iconOnly && '创建聚合歌单'}
      </ActionButton>
      <Dialog
        open={create}
        onOpenChange={(open) => {
          if (!busy) setCreate(open)
        }}
      >
        <DialogContent>
          <DialogHeader>
            <DialogTitle>创建聚合歌单</DialogTitle>
            <DialogDescription>
              给喜欢的音乐一个名字。可以添加本地音乐以及不同平台的音乐。
            </DialogDescription>
          </DialogHeader>
          <form
            className="flex flex-col gap-3"
            onSubmit={(event) => {
              event.preventDefault()
              if (busy) return
              setBusy(true)
              void writeAggregate({ operation: 'create', name })
                .then(async (id) => {
                  await reload()
                  setCreate(false)
                  setName('')
                  navigate('aggregate-playlist', '', {
                    id,
                    localId: id,
                    reference: null,
                    kind: 'playlist',
                    playlistType: 'aggregate',
                    name,
                    cover: '',
                    subtitle: '聚合歌单',
                    trackCount: 0
                  })
                })
                .catch(onError)
                .finally(() => setBusy(false))
            }}
          >
            <Input
              aria-label="歌单名称"
              maxLength={100}
              value={name}
              onChange={(e) => setName(e.target.value)}
            />
            <ActionButton type="submit" disabled={busy || !name.trim()}>
              创建
            </ActionButton>
          </form>
        </DialogContent>
      </Dialog>
    </>
  )
}
// Used when the selected source cannot display its own library.
export function AggregateSection({ onError }: { onError: (cause: unknown) => void }) {
  const { playlists, error } = useAggregateLibrary()
  const { navigate } = useMusicNavigation()
  return (
    <section aria-label="全部歌单">
      <div className="library-tabs-row">
        <h2>全部歌单</h2>
        <CreateAggregatePlaylist onError={onError} />
      </div>
      <ErrorNotice error={error} />
      <div className="discover-playlist-grid">
        {playlists.map((p) => (
          <PlaylistCard
            key={p.id}
            item={aggregateCollection(p)}
            busy={false}
            onOpen={(item) => navigate('local-playlist', '', item)}
            onPlay={() => void playAggregate(p.id).catch(onError)}
          />
        ))}
      </div>
    </section>
  )
}
export default function AggregatePage({
  id,
  onError,
  onNotice
}: {
  id: string
  onError: (cause: unknown) => void
  onNotice: (message: string) => void
}) {
  const { playlists, revision, reload } = useAggregateLibrary()
  const playlist = playlists.find((p) => p.id === id)
  const { navigate } = useMusicNavigation()
  const { statuses } = useMusicSources()
  const [busy, setBusy] = useState(false)
  const [playing, setPlaying] = useState(false)
  const [edit, setEdit] = useState<'rename' | 'delete' | 'unlink' | 'order'>()
  const [name, setName] = useState('')
  const [position, setPosition] = useState('1')
  const player = usePlayer('queue', 'index')
  const currentKey = player.index === null ? undefined : player.queue[player.index]?.key
  const loader = useCallback(
    (offset: number) =>
      nativeCall<{ items: AggregateMember[]; more: boolean }>('aggregate_tracks', {
        id,
        offset
      }),
    [id]
  )
  const list = usePagedList(loader, 100, isTauri(), { refreshKey: revision })
  const tracks = useMemo(() => list.items.map((member) => member.track), [list.items])
  const loadMoreTracks = useCallback(async () => {
    const page = await list.loadMore()
    return page && { items: page.items.map((member) => member.track), more: page.more }
  }, [list.loadMore])
  const containsCurrent = useCallback(async () => {
    if (!currentKey) return false
    const [included] = await aggregateContainsTracks(id, [currentKey])
    return included === true
  }, [currentKey, id, revision])
  const locate = usePlaylistLocate({
    tracks,
    more: list.more,
    busy: list.busy,
    currentKey,
    loadMore: loadMoreTracks,
    contains: containsCurrent,
    onError,
    onNotice
  })
  const members = useMemo(() => new Map(list.items.map((m) => [m.track.key, m])), [list.items])
  const selection = useTrackBatch(tracks)
  useEffect(() => {
    selection.exit()
  }, [id, revision])
  const toggleBatch = () => (selection.active ? selection.exit() : selection.enter())
  async function playHeader() {
    if (playing) return
    setPlaying(true)
    try {
      await playAggregate(id)
    } catch (cause) {
      onError(cause)
    } finally {
      setPlaying(false)
    }
  }
  async function run(work: () => Promise<unknown>, message?: string) {
    if (busy) return
    setBusy(true)
    try {
      await work()
      await reload()
      if (message) onNotice(message)
    } catch (cause) {
      reportCaughtError('aggregate.playlist.action', cause)
      onError(cause)
    } finally {
      setBusy(false)
    }
  }
  const mutate = (operation: 'remove', keys = [...selection.selected]) =>
    run(() => writeAggregate({ operation, id, keys }))
  if (!playlist)
    return (
      <MusicPage>
        <p role="status">歌单不存在或正在读取。</p>
        <ActionButton onClick={() => navigate('library')}>返回音乐库</ActionButton>
      </MusicPage>
    )
  async function removeFromAggregate(track: Track) {
    if (busy) throw new Error('正在处理歌单操作，请稍候。')
    setBusy(true)
    try {
      await writeAggregate({ operation: 'remove', id, keys: [track.key] })
      await reload()
    } finally {
      setBusy(false)
    }
  }
  async function removeFromSource(track: Track) {
    if (busy) throw new Error('正在处理歌单操作，请稍候。')
    const link = playlist?.link
    if (!link) throw new Error('这个歌单未关联原歌单')
    const reference = onlineReference(track)
    if (!reference || reference.source !== link.reference.source)
      throw new Error('歌曲不属于关联的原歌单来源')
    setBusy(true)
    try {
      const current = (await musicClient.currentAccount(link.account.source))?.reference
      if (current?.source !== link.account.source || current.id !== link.account.id)
        throw new Error('请先选择关联账号，再从原歌单删除')
      await musicClient.write(link.reference.source, {
        operation: 'playlistTrack',
        playlist: link.reference,
        track: reference,
        add: false
      })
      try {
        await writeAggregate({ operation: 'remove', id, keys: [track.key] })
      } catch (cause) {
        throw new Error(`已从原歌单删除，但本机聚合歌单更新失败，请从原歌单更新：${String(cause)}`)
      }
      await reload()
    } finally {
      setBusy(false)
    }
  }
  const sourceName = (m: AggregateMember) =>
    m.track.source.kind === 'local'
      ? '本地'
      : (statuses.find(
          (s) =>
            s.descriptor.source ===
            (m.track.source.kind === 'online' ? m.track.source.track.reference.source : '')
        )?.descriptor.displayName ?? '在线来源')
  const reason = (m: AggregateMember) => {
    if (m.unavailable) return m.unavailable
    const source = m.track.source.kind === 'online' ? m.track.source.track.reference.source : null
    if (source && !statuses.some((s) => s.enabled && s.descriptor.source === source))
      return '来源不可用'
    if (m.track.source.kind === 'online' && m.track.source.track.unavailableReason)
      return `不可用：${m.track.source.track.unavailableReason}`
    return ''
  }
  return (
    <>
      <PlaylistPageShell
        key={id}
        hasMore={list.more}
        searchable={!selection.active}
        locate={locate}
        header={
          <AggregateHeader
            key={id}
            playlist={playlist}
            batch={selection.active}
            onBatch={toggleBatch}
            busy={busy || playing}
            onPlay={() => void playHeader()}
            onEdit={(operation) => {
              setName(playlist.name)
              setEdit(operation)
            }}
          />
        }
      >
        {selection.active && (
          <BatchToolbar
            tracks={selection.selectedTracks}
            busy={busy}
            onInvert={selection.invert}
            onDone={selection.exit}
          >
            <ActionButton
              disabled={busy || !selection.selectedCount}
              variant="outline"
              title="从聚合歌单移除"
              onClick={() => void mutate('remove')}
            >
              <Trash2 aria-hidden="true" />
              移除
            </ActionButton>
            <ActionButton
              disabled={busy || !selection.selectedCount}
              variant="outline"
              onClick={() => setEdit('order')}
            >
              <ArrowUpDown aria-hidden="true" />
              移动到位置
            </ActionButton>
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
          busy={busy}
          currentKey={currentKey}
          locateKey={currentKey}
          locateRequest={locate.locateRequest}
          searchable={!selection.active}
          hasMore={list.more}
          selection={selection.active ? selection.selection : undefined}
          onPlay={(index, items) => {
            void playAggregate(id, items[index]?.key).catch(onError)
          }}
          onAppend={(track) => {
            void nativeCall('append_queue', { keys: [track.key] }).catch(onError)
          }}
          onRemove={removeFromAggregate}
          onRemoveFromSource={removeFromSource}
          canRemoveFromSource={(track) => !!members.get(track.key)?.remote}
          removeLabel="从聚合歌单删除"
          removeFromSourceLabel="从原歌单删除"
          renderSource={(track) => {
            const m = members.get(track.key)!
            return (
              <span title={reason(m)}>
                {sourceName(m)}
                {reason(m) ? ` · ${reason(m)}` : ''}
              </span>
            )
          }}
        />
        <InfiniteLoad more={list.more} busy={list.busy} error={list.error} onLoad={list.loadMore} />
        {!list.busy && !list.items.length && (
          <p className="py-8 text-muted-foreground">还没有歌曲，可从歌曲菜单添加。</p>
        )}
      </PlaylistPageShell>
      <Dialog
        open={!!edit}
        onOpenChange={(open) => {
          if (!open && !busy) setEdit(undefined)
        }}
      >
        <DialogContent>
          <DialogTitle>
            {
              {
                rename: '修改歌单名称',
                delete: '删除本机歌单',
                unlink: '解除同步关联',
                order: '移动选中歌曲'
              }[edit ?? 'rename']
            }
          </DialogTitle>
          <DialogDescription>
            {edit === 'delete'
              ? '只删除本机歌单和同步关联，原平台歌单及音频文件保留。'
              : edit === 'unlink'
                ? '保留当前歌曲，转为独立聚合歌单并恢复原平台入口。'
                : edit === 'order'
                  ? '选中歌曲按当前歌单顺序整体移动，位置从 1 开始。'
                  : '名称需要 1–100 个字符。'}
          </DialogDescription>
          <form
            className="flex flex-col gap-3"
            onSubmit={(e) => {
              e.preventDefault()
              void run(async () => {
                if (edit === 'order') {
                  const all = (await allAggregateTracks(id)).map((m) => m.track.key)
                  const moving = all.filter((k) => selection.selected.has(k))
                  const rest = all.filter((k) => !selection.selected.has(k))
                  const target = Number(position)
                  if (!Number.isInteger(target) || target < 1 || target > rest.length + 1)
                    throw new Error(`位置需要为 1–${rest.length + 1}`)
                  rest.splice(target - 1, 0, ...moving)
                  await writeAggregate({ operation: 'reorder', id, keys: rest })
                } else if (edit === 'rename')
                  await writeAggregate({ operation: 'rename', id, name })
                else if (edit) await writeAggregate({ operation: edit, id })
                setEdit(undefined)
                if (edit === 'delete') navigate('library')
              })
            }}
          >
            {edit === 'rename' && (
              <Input
                aria-label="歌单名称"
                maxLength={100}
                value={name}
                onChange={(e) => setName(e.target.value)}
              />
            )}
            {edit === 'order' && (
              <Input
                aria-label="目标位置"
                type="number"
                min={1}
                max={playlist.trackCount}
                value={position}
                onChange={(e) => setPosition(e.target.value)}
              />
            )}
            <ActionButton type="submit" disabled={busy || (edit === 'rename' && !name.trim())}>
              {busy ? '正在保存…' : '确认'}
            </ActionButton>
          </form>
        </DialogContent>
      </Dialog>
    </>
  )
}
