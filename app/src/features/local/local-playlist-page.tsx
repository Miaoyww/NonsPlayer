import { presentationKey } from '@/lib/runtime-cache'
import { reportCaughtError } from '@/lib/diagnostics'
import { ErrorNotice } from '@/components/error-notice'
import { TrackListSkeleton } from '@/components/music/loading'
import { CollectionHeader } from '@/features/library/collection/collection-header'
import { PlaylistPageShell } from '@/features/library/playlist/playlist-page-shell'
import { PlaylistTrackList } from '@/features/library/playlist/playlist-track-list'
import { usePlaylistLocate } from '@/features/library/playlist/use-playlist-locate'
import { useCallback, useEffect, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { Pencil, Trash2 } from 'lucide-react'
import { errorText, nativeCall, usePlayer, type Track } from '@/lib/player'
import { localCollection, playLocalEntity, type LocalEntity } from '@/features/local/local-library'
import { usePagedList } from '@/lib/use-paged-list'
import { Input } from '@/components/ui/input'
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription
} from '@/components/ui/dialog'
import { useMusicNavigation, type MusicCollection } from '@/features/workspace/music-navigation'
import { ActionButton } from '@/components/music/action-button'
import { BatchMenuButton, BatchToolbar, useTrackBatch } from '@/components/music/batch-toolbar'
import { Cover } from '@/components/music/cover'
import { InfiniteLoad } from '@/components/music/infinite-load'
import { aggregateContainsTracks } from '@/features/aggregate/aggregate-library'

export default function LocalPlaylistPage({
  collection: initial,
  refresh,
  onError,
  onNotice
}: {
  collection: MusicCollection
  refresh: number
  onError: (cause: unknown) => void
  onNotice: (message: string) => void
}) {
  const { navigate } = useMusicNavigation()
  const id = initial.localId!
  const identity = `playlist:${id}`
  const [revision, setRevision] = useState(0)
  const [detail, setDetail] = useState<{ identity: string; item: LocalEntity }>()
  const [editing, setEditing] = useState<'rename' | 'delete'>()
  const [name, setName] = useState('')
  const [saving, setSaving] = useState(false)
  const [dialogError, setDialogError] = useState<string>()
  const [playing, setPlaying] = useState(false)
  const [removing, setRemoving] = useState(false)
  const [reordering, setReordering] = useState(false)
  useEffect(() => setDialogError(undefined), [editing])
  useEffect(() => {
    if (!isTauri() || editing === 'delete') return
    let disposed = false
    void nativeCall<LocalEntity>('local_entity_detail', { kind: 'playlist', id })
      .then((item) => {
        if (!disposed) setDetail({ identity, item })
      })
      .catch(onError)
    return () => {
      disposed = true
    }
  }, [editing, id, identity, refresh, revision, onError])
  const collection = detail?.identity === identity ? localCollection(detail.item) : initial
  const loader = useCallback(
    (offset: number) =>
      nativeCall<{ items: Track[]; more: boolean }>('local_entity_tracks', {
        kind: 'playlist',
        id,
        keyword: '',
        offset
      }),
    [id]
  )
  const list = usePagedList<Track>(loader, 100, isTauri(), {
    cacheKey: presentationKey('local-detail', 'playlist', id),
    refreshKey: `${refresh}:${revision}`
  })
  const selection = useTrackBatch(list.items)
  const player = usePlayer('index', 'queue')
  const currentKey = player.index === null ? undefined : player.queue[player.index]?.key
  const containsCurrent = useCallback(async () => {
    if (!currentKey) return false
    const [included] = await aggregateContainsTracks(id, [currentKey])
    return included === true
  }, [currentKey, id, refresh, revision])
  const locate = usePlaylistLocate({
    tracks: list.items,
    more: list.more,
    busy: list.busy,
    currentKey,
    loadMore: list.loadMore,
    contains: containsCurrent,
    onError,
    onNotice
  })
  async function play() {
    if (playing) return
    setPlaying(true)
    try {
      if (await playLocalEntity('playlist', id)) onNotice('已将前 1000 首歌曲加入播放队列。')
    } catch (cause) {
      reportCaughtError('app/src/features/local/local-playlist-page.tsx', cause)

      onError(cause)
    } finally {
      setPlaying(false)
    }
  }
  async function removeSelected() {
    if (removing || !selection.selectedTracks.length) return
    setRemoving(true)
    try {
      for (const track of selection.selectedTracks)
        await nativeCall('remove_local_playlist_track', { id, key: track.key })
      setRevision((value) => value + 1)
      onNotice(`已从歌单移除 ${selection.selectedTracks.length} 首歌曲。`)
      selection.exit()
    } catch (cause) {
      reportCaughtError('app/src/features/local/local-playlist-page.tsx', cause)
      onError(cause)
    } finally {
      setRemoving(false)
    }
  }
  async function reorderTracks(nextLoadedKeys: string[]) {
    if (reordering) return
    setReordering(true)
    try {
      const all: string[] = []
      for (let offset = 0; offset <= 10000; offset += 100) {
        const page = await nativeCall<{ items: Track[]; more: boolean }>('local_entity_tracks', {
          kind: 'playlist',
          id,
          keyword: '',
          offset
        })
        all.push(...page.items.map((track) => track.key))
        if (!page.more) break
      }
      const loaded = new Set(list.items.map((track) => track.key))
      let cursor = 0
      const merged = all.map((key) => (loaded.has(key) ? (nextLoadedKeys[cursor++] ?? key) : key))
      await nativeCall('reorder_local_playlist', { id, keys: merged })
      setRevision((value) => value + 1)
    } catch (cause) {
      reportCaughtError('app/src/features/local/local-playlist-page.tsx', cause)
      onError(cause)
    } finally {
      setReordering(false)
    }
  }
  async function save() {
    if (saving || !editing) return
    setSaving(true)
    setDialogError(undefined)
    try {
      if (editing === 'rename') {
        await nativeCall('rename_local_playlist', { id, name })
        setRevision((value) => value + 1)
        navigate('local-playlist', '', { ...collection, name: name.trim() })
      } else {
        await nativeCall('delete_local_playlist', { id })
        navigate('local')
      }
      setEditing(undefined)
    } catch (cause) {
      reportCaughtError('app/src/features/local/local-playlist-page.tsx', cause)

      setDialogError(errorText(cause))
    } finally {
      setSaving(false)
    }
  }
  return (
    <>
      <PlaylistPageShell
        hasMore={list.more}
        searchable={!selection.active}
        locate={locate}
        header={
          <CollectionHeader
            collection={collection}
            total={collection.trackCount}
            busy={playing}
            disabled={playing || !isTauri() || !list.items.length}
            onPlay={() => void play()}
            cover={
              <Cover
                cover={collection.cover || list.items[0]?.cover}
                className="library-detail-cover rounded-xl"
              />
            }
            actions={
              <>
                <BatchMenuButton
                  batch={selection.active}
                  onBatch={() => (selection.active ? selection.exit() : selection.enter())}
                />
                <ActionButton
                  variant="ghost"
                  disabled={!isTauri()}
                  onClick={() => {
                    setName(collection.name)
                    setEditing('rename')
                  }}
                >
                  <Pencil aria-hidden="true" />
                  改名
                </ActionButton>
                <ActionButton
                  variant="ghost"
                  disabled={!isTauri()}
                  onClick={() => setEditing('delete')}
                >
                  <Trash2 aria-hidden="true" />
                  删除歌单
                </ActionButton>
              </>
            }
          />
        }
      >
        {selection.active && (
          <BatchToolbar
            tracks={selection.selectedTracks}
            busy={!isTauri() || removing || reordering}
            onInvert={selection.invert}
            onDone={selection.exit}
            onError={onError}
            onNotice={onNotice}
            onRemove={removeSelected}
            removeLabel="从歌单移除"
            removeDisabled={removing || !selection.selectedCount}
          />
        )}
        {list.busy && !list.items.length ? (
          <TrackListSkeleton online={false} />
        ) : list.items.length > 0 ? (
          <PlaylistTrackList
            tracks={list.items}
            searchable={!selection.active}
            hasMore={list.more}
            busy={!isTauri()}
            selection={selection.active ? selection.selection : undefined}
            batch={{
              active: selection.active,
              onToggle: () => (selection.active ? selection.exit() : selection.enter())
            }}
            reorder={{ busy: reordering || !isTauri(), onReorder: reorderTracks }}
            currentKey={currentKey}
            locateKey={currentKey}
            locateRequest={locate.locateRequest}
            onPlay={(index, tracks) => {
              const start = index >= 1000 ? index : 0
              void nativeCall('play_queue', {
                keys: tracks.slice(start, start + 1000).map((t) => t.key),
                index: index - start
              }).catch(onError)
            }}
            onAppend={(track) =>
              void nativeCall('append_queue', { keys: [track.key] }).catch(onError)
            }
            onRemove={async (track) => {
              await nativeCall('remove_local_playlist_track', { id, key: track.key })
              setRevision((value) => value + 1)
            }}
            removeLabel="从歌单移除"
          />
        ) : (
          !list.error && (
            <div className="library-empty">
              {list.busy ? '正在读取…' : '还没有歌曲，在本地歌曲的右键菜单中添加到此歌单。'}
            </div>
          )
        )}
        <InfiniteLoad more={list.more} busy={list.busy} error={list.error} onLoad={list.loadMore} />
      </PlaylistPageShell>
      <Dialog
        open={!!editing}
        onOpenChange={(open) => {
          if (!open && !saving) setEditing(undefined)
        }}
      >
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{editing === 'rename' ? '修改歌单名称' : '删除歌单'}</DialogTitle>
            <DialogDescription>
              {editing === 'delete' ? '删除歌单会保留曲库中的歌曲和原始文件。' : '改变歌单的名称。'}
            </DialogDescription>
          </DialogHeader>
          <form
            onSubmit={(event) => {
              event.preventDefault()
              void save()
            }}
            className="flex flex-col gap-4"
          >
            {editing === 'rename' && (
              <Input
                autoFocus
                aria-label="歌单名称"
                value={name}
                maxLength={100}
                onChange={(event) => setName(event.target.value)}
              />
            )}
            {dialogError && <ErrorNotice error={dialogError} />}
            <ActionButton type="submit" disabled={saving || (editing === 'rename' && !name.trim())}>
              {saving ? '正在保存…' : editing === 'delete' ? '删除歌单' : '保存'}
            </ActionButton>
          </form>
        </DialogContent>
      </Dialog>
    </>
  )
}
