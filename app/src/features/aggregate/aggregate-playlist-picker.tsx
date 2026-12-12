import { CreatePlaylist } from '@/features/library/playlist/create-playlist'
import { collectionReference, onlineReference } from '@/features/music/references'
import {
  ownedPlaylistTargets,
  addToPlaylist,
  addToAggregatePlaylist,
  playlistContains,
  type PlaylistAddResult,
  type PlaylistMembershipQuery,
  type PlaylistTarget
} from './playlist-targets'
import { useMusicSources } from '@/features/music/use-music-sources'
import { useAggregateReplacement } from './aggregate-library'
import { writeAggregate, useAggregateLibrary } from '@/features/aggregate/aggregate-library'
import { presentationKey } from '@/lib/runtime-cache'
import { reportCaughtError } from '@/lib/diagnostics'
import { ErrorNotice } from '@/components/error-notice'
import { useCallback, useEffect, useRef, useState } from 'react'
import { useVirtualizer } from '@tanstack/react-virtual'
import { useCollectionActions } from '@/features/library/collection/collection-actions'
import { nativeCall, errorText, type Track } from '@/lib/player'
import { localCollection, type LocalEntity } from '@/features/local/local-library'
import type { CoverInput } from '@/features/music/types'
import { usePagedList } from '@/lib/use-paged-list'
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { ActionButton } from '@/components/music/action-button'
import { Cover } from '@/components/music/cover'
import { InfiniteLoad } from '@/components/music/infinite-load'

interface PickerRow {
  id: string
  name: string
  cover: CoverInput
  subtitle: string
  membership: PlaylistMembershipQuery
  run: (contains?: boolean[]) => Promise<void> | void
}

type MembershipState =
  | { status: 'checking' }
  | { status: 'ready'; contains: boolean[] }
  | { status: 'error'; message: string }

function createLimit(limit: number) {
  let active = 0
  const waiting: (() => void)[] = []
  return async <T,>(work: () => Promise<T>): Promise<T> => {
    if (active >= limit) await new Promise<void>((resolve) => waiting.push(resolve))
    active++
    try {
      return await work()
    } finally {
      active--
      waiting.shift()?.()
    }
  }
}

function addMessage(name: string, selected: Track[], result: PlaylistAddResult) {
  if (!result.skipped) return `已添加到「${name}」。`
  if (!result.added)
    return selected.length === 1
      ? `《${selected[0].title}》已在「${name}」中。`
      : `所选歌曲均已在「${name}」中。`
  return `已添加 ${result.added} 首；${result.skipped} 首已在「${name}」中。`
}

function PlaylistPickerRow({
  row,
  top,
  height,
  selectedCount,
  selectedSignature,
  busy,
  check
}: {
  row: PickerRow
  top: number
  height: number
  selectedCount: number
  selectedSignature: string
  busy: boolean
  check: (row: PickerRow) => Promise<boolean[]>
}) {
  const [state, setState] = useState<MembershipState>({ status: 'checking' })
  useEffect(() => {
    let current = true
    setState({ status: 'checking' })
    void check(row)
      .then((contains) => {
        if (current) setState({ status: 'ready', contains })
      })
      .catch((cause) => {
        reportCaughtError('aggregate.playlistPicker.membership', cause)
        if (current) setState({ status: 'error', message: errorText(cause) })
      })
    return () => {
      current = false
    }
  }, [check, row.id, selectedSignature])
  const containsCount = state.status === 'ready' ? state.contains.filter(Boolean).length : 0
  const allContained = state.status === 'ready' && containsCount === selectedCount
  const detail =
    state.status === 'checking'
      ? '正在检测'
      : state.status === 'error'
        ? '无法检测'
        : allContained
          ? '已包含'
          : containsCount
            ? `已包含 ${containsCount} 首`
            : undefined
  async function open() {
    if (busy || allContained) return
    let contains = state.status === 'ready' ? state.contains : undefined
    if (!contains) {
      try {
        contains = await check(row)
        setState({ status: 'ready', contains })
      } catch (cause) {
        setState({ status: 'error', message: errorText(cause) })
      }
    }
    await row.run(contains)
  }
  return (
    <ActionButton
      variant="ghost"
      className="absolute left-0 w-full justify-start gap-3"
      style={{ top, height }}
      disabled={busy || allContained}
      aria-busy={state.status === 'checking'}
      aria-label={`${row.name}${detail ? `，${detail}` : ''}`}
      title={
        allContained ? '所选歌曲已在歌单中' : state.status === 'error' ? state.message : undefined
      }
      onClick={() => void open()}
    >
      <Cover cover={row.cover} className="size-10 shrink-0" />
      <span className="min-w-0 truncate">{row.name}</span>
      <span className="ml-auto shrink-0 text-xs text-muted-foreground">
        {detail ? `${row.subtitle} · ${detail}` : row.subtitle}
      </span>
    </ActionButton>
  )
}

export function AggregatePlaylistPicker({
  track,
  tracks,
  onClose,
  onNotice
}: {
  track?: Track
  tracks?: Track[]
  onClose: () => void
  onNotice: (message: string) => void
}) {
  const { reload } = useAggregateLibrary()
  const { changed } = useCollectionActions()
  const replacement = useAggregateReplacement()
  const { statuses, revision, preferences } = useMusicSources()
  const [query, setQuery] = useState('')
  const [retry, setRetry] = useState(0)
  const [targets, setTargets] = useState<PlaylistTarget[]>([])
  const [targetError, setTargetError] = useState<string>()
  const [loadingTargets, setLoadingTargets] = useState(false)
  const selected = tracks ?? (track ? [track] : [])
  const selectedSignature = selected.map((item) => item.key).join('\u0000')
  const membershipChecks = useRef(new Map<string, Promise<boolean[]>>())
  const membershipLimit = useRef(createLimit(3))
  const open = !!track || !!tracks?.length
  useEffect(() => {
    let disposed = false
    setTargets([])
    setTargetError(undefined)
    if (!track && !tracks?.length) return
    setLoadingTargets(true)
    void (async () => {
      const results = await Promise.allSettled(
        statuses
          .filter(
            (s) =>
              s.enabled &&
              s.descriptor.capabilities.includes('userLibrary') &&
              s.descriptor.capabilities.includes('browse')
          )
          .map((s) =>
            ownedPlaylistTargets(
              s.descriptor.source,
              s.descriptor.capabilities.includes('playlistWrite')
            )
          )
      )
      if (disposed) return
      setTargets(results.flatMap((result) => (result.status === 'fulfilled' ? result.value : [])))
      setTargetError(
        results
          .filter((result) => result.status === 'rejected')
          .map((result) => errorText((result as PromiseRejectedResult).reason))
          .join('；') || undefined
      )
      setLoadingTargets(false)
    })()
    return () => {
      disposed = true
    }
  }, [track, tracks, revision, retry])
  useEffect(() => {
    if (!open) membershipChecks.current.clear()
  }, [open])
  const checkMembership = useCallback(
    (row: PickerRow) => {
      const key = `${row.id}\u0000${selectedSignature}`
      const cached = membershipChecks.current.get(key)
      if (cached) return cached
      const promise = membershipLimit
        .current(() => playlistContains(row.membership, tracks ?? (track ? [track] : [])))
        .catch((cause) => {
          membershipChecks.current.delete(key)
          throw cause
        })
      membershipChecks.current.set(key, promise)
      return promise
    },
    [selectedSignature, track, tracks]
  )
  async function addPlatform(target: PlaylistTarget, contains?: boolean[]) {
    if (busy) return
    setBusy(true)
    setError(undefined)
    try {
      const result = await addToPlaylist(target, selected, replacement(target.item)?.id, contains)
      await reload()
      changed()
      onNotice(addMessage(target.item.name, selected, result))
      onClose()
    } catch (cause) {
      reportCaughtError('aggregate.playlistPicker.add', cause)
      setError(errorText(cause))
    } finally {
      setBusy(false)
    }
  }
  const [name, setName] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string>()
  useEffect(() => {
    setName('')
    setQuery('')
    setError(undefined)
  }, [track, tracks])
  const loader = useCallback(
    (offset: number) =>
      nativeCall<{ items: LocalEntity[]; more: boolean }>('local_entities', {
        kind: 'playlist',
        keyword: '',
        offset
      }),
    [track, tracks]
  )
  const list = usePagedList<LocalEntity>(loader, 30, open, {
    cacheKey: presentationKey('aggregate-playlist-picker')
  })
  const rows: PickerRow[] = [
    ...targets
      .filter(
        (target) =>
          !target.item.liked ||
          selected.every((t) => onlineReference(t)?.source === target.account.source)
      )
      .map((target) => ({
        id: `${target.account.source}:${target.item.id}`,
        name: target.item.name,
        cover: target.item.cover,
        subtitle: replacement(target.item)
          ? '聚合歌单'
          : (statuses.find((s) => s.descriptor.source === target.account.source)?.descriptor
              .displayName ?? target.account.source),
        membership: {
          platform: {
            source: target.item.reference!.source,
            playlist: collectionReference(target.item)
          }
        },
        run: (contains?: boolean[]) => addPlatform(target, contains)
      })),
    ...list.items
      .filter((item) => !targets.some((target) => replacement(target.item)?.id === item.id))
      .filter(
        (item) =>
          item.playlistType !== 'local' || selected.every((track) => track.source.kind === 'local')
      )
      .map((item) => {
        const aggregate = replacement(localCollection(item))
        const linked = aggregate?.link?.reference
        return {
          id: item.id,
          name: item.name,
          cover: item.cover,
          subtitle: `${item.playlistType === 'local' ? '本地歌单' : '聚合歌单'} · ${item.trackCount} 首`,
          membership: linked
            ? { platform: { source: linked.source, playlist: linked } }
            : { aggregateId: aggregate?.id ?? item.id },
          run: (contains?: boolean[]) => add(item.id, item.name, contains)
        }
      })
  ].filter((item) => item.name.toLocaleLowerCase().includes(query.trim().toLocaleLowerCase()))
  const scroll = useRef<HTMLDivElement>(null)
  const virtual = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scroll.current,
    estimateSize: () => 64,
    overscan: 5
  })
  useEffect(() => {
    scroll.current?.scrollTo({ top: 0 })
  }, [query])
  async function add(id?: string, targetName?: string, contains?: boolean[]) {
    if ((!track && !tracks?.length) || busy) return
    setBusy(true)
    setError(undefined)
    try {
      let result: PlaylistAddResult
      if (id) result = await addToAggregatePlaylist(id, selected, contains)
      else {
        await writeAggregate({ operation: 'create', name, keys: selected.map((item) => item.key) })
        result = { added: selected.length, skipped: 0 }
      }
      await reload()
      onNotice(addMessage(targetName ?? name.trim(), selected, result))
      onClose()
    } catch (cause) {
      reportCaughtError('app/src/features/aggregate/aggregate-playlist-picker.tsx', cause)
      setError(errorText(cause))
    } finally {
      setBusy(false)
    }
  }
  return (
    <Dialog
      open={open}
      onOpenChange={(value) => {
        if (!value && !busy) onClose()
      }}
    >
      <DialogContent className="max-h-[80dvh] overflow-auto">
        <DialogHeader>
          <DialogTitle>添加到歌单</DialogTitle>
          <DialogDescription>
            {tracks?.length ? `${tracks[0].album} · ${tracks.length} 首` : track?.title}
          </DialogDescription>
        </DialogHeader>
        <form
          className="flex gap-2"
          onSubmit={(event) => {
            event.preventDefault()
            void add()
          }}
        >
          <Input
            aria-label="新歌单名称"
            placeholder="新聚合歌单名称"
            value={name}
            maxLength={100}
            disabled={busy}
            onChange={(event) => setName(event.target.value)}
          />
          <ActionButton type="submit" variant="outline" disabled={busy || !name.trim()}>
            创建并添加
          </ActionButton>
        </form>
        <div className="flex items-center gap-2">
          <Input
            aria-label="搜索歌单"
            placeholder="搜索歌单"
            value={query}
            onChange={(event) => setQuery(event.target.value)}
          />
          {preferences &&
            targets.some(
              (target) => target.account.source === preferences.current && target.writable
            ) && (
              <CreatePlaylist
                iconOnly
                source={preferences.current}
                disabled={busy}
                onCreated={() => {
                  setRetry((v) => v + 1)
                  changed()
                }}
              />
            )}
        </div>
        {loadingTargets && <p role="status">正在读取平台歌单…</p>}
        {busy && <p role="status">正在添加…</p>}
        {targetError && (
          <div className="flex gap-2">
            <ErrorNotice error={targetError} />
            <ActionButton
              variant="ghost"
              disabled={busy || loadingTargets}
              onClick={() => setRetry((v) => v + 1)}
            >
              重试
            </ActionButton>
          </div>
        )}
        <div ref={scroll} className="h-80 overflow-auto" aria-label="选择目标歌单" aria-busy={busy}>
          <div style={{ height: virtual.getTotalSize(), position: 'relative' }}>
            {virtual.getVirtualItems().map((row) => {
              const item = rows[row.index]
              return (
                <PlaylistPickerRow
                  key={item.id}
                  row={item}
                  top={row.start}
                  height={row.size}
                  selectedCount={selected.length}
                  selectedSignature={selectedSignature}
                  busy={busy}
                  check={checkMembership}
                />
              )
            })}
          </div>
          <InfiniteLoad
            more={list.more}
            busy={list.busy}
            error={list.error}
            onLoad={list.loadMore}
          />
        </div>
        {!list.busy && !list.items.length && (
          <p className="text-sm text-muted-foreground">还没有本机歌单，可以在上方创建。</p>
        )}
        {error && <ErrorNotice error={error} />}
      </DialogContent>
    </Dialog>
  )
}
