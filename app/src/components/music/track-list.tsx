import { reportCaughtError } from '@/lib/diagnostics'
import { errorNotices } from '@/features/playback/recovery/error-notices'
import { useListFind } from './list-find'
import { Skeleton } from '@/components/ui/skeleton'
import { Checkbox } from '@/components/ui/checkbox'
import { favoriteId, favoriteNotificationMeta, onlineReference } from '@/features/music/references'
import { Input } from '@/components/ui/input'
import { TrackAlbum } from '@/components/music/music-links'
import { useVirtualizer } from '@tanstack/react-virtual'
import { scrollParent } from '@/components/music/infinite-load'
import {
  Ellipsis,
  Heart,
  ListPlus,
  Play,
  Search,
  ArrowUpDown,
  ArrowUp,
  ArrowDown
} from 'lucide-react'
import {
  memo,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState
} from 'react'
import { TrackSearchContext } from '@/components/music/track-search-context'
import { errorText, formatTime, type Track } from '@/lib/player'
import { ActionButton } from '@/components/music/action-button'
import { Cover } from '@/components/music/cover'
import { PlayingIndicator } from '@/components/music/playing-indicator'
import { useAccount } from '@/features/account/account'
import { useTrackColumnSizing } from './track-column-sizing'
import { SongContextMenu, useSongActions } from '@/components/music/song-actions'
import { MobileSongMenuSheet } from '@/components/music/mobile-song-sheet'
import { TrackIdentity, TrackSourceLabel } from '@/components/music/track-identity'
import type { ReactNode } from 'react'
import { useInterfaceDensity } from '@/features/settings/appearance/use-interface-density'
import { isAndroid } from '@/lib/platform'
import { isTauri } from '@tauri-apps/api/core'
import { playTrackOnDoubleClick } from '@/features/playback/track/track-double-click'

type SortKey = 'default' | 'title' | 'artist' | 'album' | 'duration'

const EMPTY_EXTRA_COLUMNS: NonNullable<Props['extraColumns']> = []

function SortHeader({
  label,
  active,
  descending,
  detail,
  next,
  onClick,
  compact = false
}: {
  label: string
  active: boolean
  descending: boolean
  detail: string
  next: string
  onClick: () => void
  compact?: boolean
}) {
  const Icon = active ? (descending ? ArrowDown : ArrowUp) : ArrowUpDown
  return (
    <button
      type="button"
      className="track-sort-header"
      data-active={active}
      aria-label={`${label}排序：${next}`}
      onClick={onClick}
    >
      <span>{label}</span>
      <span className="track-sort-hint" data-visible={detail === '按序排列'}>
        <Icon aria-hidden="true" />
        <span className={compact ? 'sr-only' : undefined}>{detail}</span>
      </span>
    </button>
  )
}

interface Props {
  loading?: boolean
  skeletonCount?: number
  showLikes?: boolean
  tracks: Track[]
  currentKey?: string
  busy: boolean
  onPlay: (index: number, tracks: Track[]) => void
  /** Candidate pickers and authorized plugin files use their own primary action. */
  doubleClickMode?: 'playback' | 'primary'
  onAppend?: (track: Track) => void
  offset?: number
  currentIndex?: number
  locateKey?: string
  locateRequest?: number
  onRemove?: (track: Track, index: number) => void | Promise<unknown>
  onRemoveFromSource?: (track: Track, index: number) => void | Promise<unknown>
  canRemove?: (track: Track) => boolean
  canRemoveFromSource?: (track: Track) => boolean
  removeLabel?: string
  removeFromSourceLabel?: string
  extraColumns?: {
    label: string
    className?: string
    render: (track: Track, index: number) => ReactNode
  }[]
  selection?: {
    keys: ReadonlySet<string>
    onToggle: (key: string, checked: boolean) => void
    onToggleAll: (keys: string[], checked: boolean) => void
    onVisibleChange?: (keys: string[]) => void
  }
  sortable?: boolean
  searchable?: boolean
  hasMore?: boolean
  showDuration?: boolean
  renderSource?: (track: Track) => ReactNode
  getRowKey?: (track: Track) => string
  isCurrentTrack?: (track: Track) => boolean
  fitContainer?: boolean
  showHeader?: boolean
}

type AccountSnapshot = ReturnType<ReturnType<typeof useAccount>['getAccount']>

interface TrackRowProps {
  track: Track
  index: number
  rowIndex: number
  rowKey: string
  offset: number
  mobile: boolean
  cardMode: ReturnType<typeof useInterfaceDensity>[0]
  busy: boolean
  current: boolean
  showLikes: boolean
  showDuration: boolean
  selection?: Props['selection']
  account: AccountSnapshot
  extraColumns: NonNullable<Props['extraColumns']>
  renderSource?: Props['renderSource']
  hasRemove: boolean
  hasRemoveFromSource: boolean
  removeLabel?: string
  removeFromSourceLabel?: string
  hasAppend: boolean
  measureRow?: (node: HTMLTableRowElement | null) => void
  onPlayIndex: (playIndex: number) => void
  onDoubleClickIndex: (playIndex: number) => void
  onMenuOpenChange: (open: boolean) => void
  onRemoveTrack?: (track: Track, index: number) => void | Promise<unknown>
  onRemoveTrackFromSource?: (track: Track, index: number) => void | Promise<unknown>
  onAppendTrack?: (track: Track) => void
  isRowClickSuppressed: () => boolean
}

const TrackRow = memo(function TrackRow({
  track,
  index,
  rowIndex,
  offset,
  mobile,
  cardMode,
  busy,
  current,
  showLikes,
  showDuration,
  selection,
  account,
  extraColumns,
  renderSource,
  hasRemove,
  hasRemoveFromSource,
  removeLabel,
  removeFromSourceLabel,
  hasAppend,
  measureRow,
  onPlayIndex,
  onDoubleClickIndex,
  onMenuOpenChange,
  onRemoveTrack,
  onRemoveTrackFromSource,
  onAppendTrack,
  isRowClickSuppressed
}: TrackRowProps) {
  const {
    profile,
    favoriteStatus,
    likesRefreshing,
    likesStale,
    likesError,
    pendingLikes,
    toggleLike,
    canToggleLike
  } = account
  const favorite = favoriteId(track, profile?.reference)
  const favoriteState = favorite === undefined ? 'unknown' : favoriteStatus(favorite)
  const coverSize = cardMode === 'compact' ? 36 : mobile || cardMode === 'mobile' ? 40 : 44
  const handlePlay = useCallback(() => onPlayIndex(rowIndex), [onPlayIndex, rowIndex])
  const handleRemove = useMemo(
    () => (hasRemove && onRemoveTrack ? () => onRemoveTrack(track, index) : undefined),
    [hasRemove, onRemoveTrack, track, index]
  )
  const handleRemoveFromSource = useMemo(
    () =>
      hasRemoveFromSource && onRemoveTrackFromSource
        ? () => onRemoveTrackFromSource(track, index)
        : undefined,
    [hasRemoveFromSource, onRemoveTrackFromSource, track, index]
  )
  const handleDoubleClick = useCallback(
    (event: React.MouseEvent<HTMLTableRowElement>) => {
      if (mobile) return
      const control = (event.target as HTMLElement).closest(
        'button, a, input, select, textarea, [role="button"], [role="checkbox"]'
      )
      if (event.button !== 0 || (control && control !== event.currentTarget)) return
      event.preventDefault()
      onDoubleClickIndex(rowIndex)
    },
    [mobile, onDoubleClickIndex, rowIndex]
  )
  const handleClick = useCallback(
    (event: React.MouseEvent<HTMLTableRowElement>) => {
      if (
        (event.target as HTMLElement).closest(
          'button, a, input, [role="button"], [role="checkbox"], .track-menu-cell'
        )
      )
        return
      if (isRowClickSuppressed()) return
      // On a finger a tap means "play this row from this list"; the
      // double-click queue semantics stay desktop-only.
      if (mobile) onPlayIndex(rowIndex)
    },
    [isRowClickSuppressed, mobile, onPlayIndex, rowIndex]
  )
  const handleKeyDown = useCallback(
    (event: React.KeyboardEvent<HTMLTableRowElement>) => {
      if (event.target !== event.currentTarget) return
      if (event.key === 'Enter') {
        event.preventDefault()
        onDoubleClickIndex(rowIndex)
      }
    },
    [onDoubleClickIndex, rowIndex]
  )
  const handleToggleLike = useCallback(() => {
    if (favorite !== undefined) {
      void toggleLike(favorite, favoriteNotificationMeta(track)).catch((cause) => {
        reportCaughtError('app/src/components/music/track-list.tsx:toggleLike', cause)
        errorNotices.push(errorText(cause))
      })
    }
  }, [favorite, toggleLike, track])

  return (
    <SongContextMenu
      track={track}
      onOpenChange={onMenuOpenChange}
      onPlay={handlePlay}
      busy={busy}
      onRemove={handleRemove}
      onRemoveFromSource={handleRemoveFromSource}
      removeLabel={removeLabel}
      removeFromSourceLabel={removeFromSourceLabel}
      render={
        <tr
          ref={measureRow}
          data-index={rowIndex}
          onDoubleClick={handleDoubleClick}
          onClick={handleClick}
          onKeyDown={handleKeyDown}
          className="track-row group"
          data-current={current}
          aria-current={current ? 'true' : undefined}
        />
      }
    >
      {(!mobile || selection) && (
        <td className="text-center tabular-nums text-muted-foreground">
          {selection ? (
            <Checkbox
              aria-label={`选择 ${track.title}`}
              className="mx-auto"
              disabled={busy}
              checked={selection.keys.has(track.key)}
              onClick={(event) => event.stopPropagation()}
              onCheckedChange={(checked) => selection.onToggle(track.key, checked)}
            />
          ) : current ? (
            <PlayingIndicator />
          ) : (
            offset + rowIndex + 1
          )}
        </td>
      )}
      <td className="track-identity-cell pr-4">
        <TrackIdentity
          track={track}
          mode={cardMode}
          cover={
            <button
              type="button"
              className="track-cover"
              disabled={busy}
              aria-label={`播放 ${track.title}`}
              onClick={handlePlay}
            >
              <Cover
                size="small"
                cover={track.cover}
                width={coverSize}
                height={coverSize}
                className="track-identity-cover"
              />
              <span className="track-cover-play">
                <Play aria-hidden="true" />
              </span>
            </button>
          }
        />
      </td>
      {!mobile && (
        <td className="pr-4 text-muted-foreground" title={track.album}>
          <div className="track-album-text">
            <TrackAlbum track={track} />
          </div>
        </td>
      )}
      {!mobile && (
        <td className="pr-3">
          {renderSource ? renderSource(track) : <TrackSourceLabel track={track} />}
        </td>
      )}
      {showLikes && (
        <td>
          {favorite !== undefined && (
            <ActionButton
              variant="ghost"
              size="icon-sm"
              className="track-like"
              data-liked={favoriteState === 'liked'}
              aria-pressed={favoriteState === 'unknown' ? undefined : favoriteState === 'liked'}
              aria-busy={pendingLikes.has(favorite) || likesRefreshing}
              disabled={
                busy ||
                !profile ||
                favoriteState === 'unknown' ||
                pendingLikes.has(favorite) ||
                canToggleLike === false
              }
              aria-label={
                favoriteState === 'unknown'
                  ? `收藏状态待确认 ${track.title}`
                  : `${favoriteState === 'liked' ? '取消喜欢' : '喜欢'} ${track.title}`
              }
              title={
                !profile
                  ? '登录后收藏歌曲'
                  : favoriteState === 'unknown' && likesRefreshing
                    ? '正在读取收藏状态'
                    : likesError
                      ? `${favoriteState === 'unknown' ? '收藏状态待确认；' : ''}收藏状态读取失败：${likesError}；可在歌曲菜单重新读取。`
                      : favoriteState === 'unknown'
                        ? '收藏状态待确认，可在歌曲菜单重新读取。'
                        : likesStale
                          ? '收藏状态可能已过期，可在歌曲菜单重新读取。'
                          : canToggleLike === false
                            ? '收藏状态（此来源仅支持读取）'
                            : '喜欢 / 取消喜欢'
              }
              onClick={handleToggleLike}
            >
              {favoriteState === 'unknown' ? (
                <Ellipsis aria-hidden="true" />
              ) : (
                <Heart aria-hidden="true" />
              )}
            </ActionButton>
          )}
        </td>
      )}
      {showDuration && (
        <td className="tabular-nums text-muted-foreground">
          {track.durationMs > 0 ? formatTime(track.durationMs) : '—'}
        </td>
      )}
      {extraColumns.map((column) => (
        <td key={column.label} className="tabular-nums text-muted-foreground">
          {column.render(track, index)}
        </td>
      ))}
      {hasAppend && onAppendTrack && (
        <td>
          <ActionButton
            variant="ghost"
            size="icon-sm"
            disabled={busy}
            aria-label={`下一首播放 ${track.title}`}
            title="下一首播放"
            onClick={() => onAppendTrack(track)}
          >
            <ListPlus aria-hidden="true" />
          </ActionButton>
        </td>
      )}
      {mobile && (
        <td
          className="track-menu-cell"
          onClick={(event) => event.stopPropagation()}
          onDoubleClick={(event) => event.stopPropagation()}
          onPointerDown={(event) => event.stopPropagation()}
        >
          <MobileSongMenuSheet
            track={track}
            busy={busy}
            onRemove={handleRemove}
            removeLabel={removeLabel}
            onRemoveFromSource={handleRemoveFromSource}
            removeFromSourceLabel={removeFromSourceLabel}
          />
        </td>
      )}
    </SongContextMenu>
  )
})

export const TrackList = memo(function TrackList({
  tracks,
  loading = false,
  skeletonCount = 8,
  showLikes: likesColumn,
  currentKey,
  busy,
  onPlay,
  doubleClickMode = 'playback',
  onAppend,
  offset = 0,
  currentIndex,
  locateKey,
  locateRequest,
  onRemove,
  onRemoveFromSource,
  removeLabel,
  canRemove,
  canRemoveFromSource,
  removeFromSourceLabel,
  extraColumns = EMPTY_EXTRA_COLUMNS,
  selection,
  sortable = false,
  searchable = false,
  hasMore = false,
  showDuration: durationColumn = true,
  renderSource,
  getRowKey,
  isCurrentTrack,
  fitContainer = false,
  showHeader = true
}: Props) {
  const mobile = isAndroid()
  const showDuration = !mobile && durationColumn
  const findElement = useRef<HTMLDivElement>(null)
  const [findTarget, setFindTarget] = useState<{ index: number; serial: number }>()
  const songActions = useSongActions()
  const doubleClickBusy = useRef(false)
  const [sort, setSort] = useState<SortKey>('default')
  const [descending, setDescending] = useState(false)
  const [query, setQuery] = useState('')
  const externalQuery = useContext(TrackSearchContext)
  const searchQuery = externalQuery ?? query
  const sortCycle = (column: 'title' | 'album' | 'duration') => {
    const keys: SortKey[] = column === 'title' ? ['title', 'artist'] : [column]
    const states = [
      { key: 'default' as SortKey, descending: false },
      ...keys.flatMap((key) => [
        { key, descending: false },
        { key, descending: true }
      ])
    ]
    const current = Math.max(
      0,
      states.findIndex((state) => state.key === sort && state.descending === descending)
    )
    return states[(current + 1) % states.length]
  }
  const nextLabel = (column: 'title' | 'album' | 'duration') => {
    const next = sortCycle(column)
    return next.key === 'default'
      ? '恢复默认排序'
      : `${{ title: '标题', artist: '歌手', album: '专辑', duration: '时长' }[next.key]}${next.descending ? '降序' : '升序'}`
  }
  const cycleSort = (column: 'title' | 'album' | 'duration') => {
    const next = sortCycle(column)
    setSort(next.key)
    setDescending(next.descending)
  }
  const ariaSort = (active: boolean) =>
    active ? (descending ? ('descending' as const) : ('ascending' as const)) : undefined
  const titleActive = sort === 'title' || sort === 'artist'
  const entries = useMemo(() => {
    const keyword = searchQuery.trim().toLocaleLowerCase()
    const occurrences = new Map<string, number>()
    const result = tracks
      .map((track, index) => {
        const identity = getRowKey?.(track) ?? track.key
        const occurrence = occurrences.get(identity) ?? 0
        occurrences.set(identity, occurrence + 1)
        return { track, index, rowKey: `${identity}:${occurrence}` }
      })
      .filter(
        ({ track }) =>
          (!searchable && externalQuery === undefined) ||
          !keyword ||
          [track.title, track.artist, track.album, ...(track.aliases ?? [])].some((value) =>
            value.toLocaleLowerCase().includes(keyword)
          )
      )
    if (sortable && sort !== 'default') {
      const collator = new Intl.Collator('zh-CN', { numeric: true, sensitivity: 'base' })
      result.sort((a, b) => {
        const compare =
          sort === 'duration'
            ? a.track.durationMs - b.track.durationMs
            : collator.compare(
                a.track[sort as 'title' | 'artist' | 'album'],
                b.track[sort as 'title' | 'artist' | 'album']
              )
        return (descending ? -compare : compare) || a.index - b.index
      })
    }
    return result
  }, [tracks, searchQuery, searchable, externalQuery, sortable, sort, descending, getRowKey])
  const visibleTracks = useMemo(() => entries.map(({ track }) => track), [entries])
  useEffect(() => {
    selection?.onVisibleChange?.(visibleTracks.map((track) => track.key))
  }, [selection, visibleTracks])
  const visibleTracksRef = useRef(visibleTracks)
  visibleTracksRef.current = visibleTracks
  const doubleClickPlay = useCallback(
    (index: number) => {
      if (busy || !isTauri() || doubleClickBusy.current) return
      const currentTracks = visibleTracksRef.current
      const track = currentTracks[index]
      if (!track) return
      if (doubleClickMode === 'primary') {
        onPlay(index, currentTracks)
        return
      }
      doubleClickBusy.current = true
      songActions.run(
        () =>
          playTrackOnDoubleClick(track, { tracks: currentTracks, index }).finally(() => {
            doubleClickBusy.current = false
          }),
        (message) => (typeof message === 'string' ? message : undefined)
      )
    },
    [busy, doubleClickMode, onPlay, songActions]
  )
  const onPlayIndex = useCallback(
    (playIndex: number) => onPlay(playIndex, visibleTracksRef.current),
    [onPlay]
  )
  const [cardMode] = useInterfaceDensity()
  // A long press opens the song menu but the browser still delivers a click on release.
  // Suppress clicks inside a short window instead of a boolean flag, so the next genuine
  // tap after the menu closes is never swallowed.
  const suppressClickUntil = useRef(0)
  const suppressRowClick = useCallback(() => {
    // Date.now keeps this working in the plain-JS test sandbox, which has no performance.
    suppressClickUntil.current = Date.now() + 400
  }, [])
  const handleMenuOpenChange = useCallback(
    (open: boolean) => {
      if (open) suppressRowClick()
    },
    [suppressRowClick]
  )
  const rowClickSuppressed = useCallback(() => Date.now() < suppressClickUntil.current, [])
  const { getAccount, likesError, reloadLikes } = useAccount()
  useEffect(() => {
    if (likesError) errorNotices.push(likesError, [{ label: '重试收藏状态', run: reloadLikes }])
  }, [likesError, reloadLikes])
  const body = useRef<HTMLTableSectionElement>(null)
  const [scrollMargin, setScrollMargin] = useState(0)
  const getItemKey = useCallback((index: number) => entries[index].rowKey, [entries])
  const virtualizer = useVirtualizer({
    count: entries.length,
    getScrollElement: () =>
      body.current
        ? scrollParent(body.current.closest<HTMLElement>('.track-table-container')!)
        : null,
    estimateSize: () =>
      mobile ? 66 : cardMode === 'compact' ? 52 : cardMode === 'mobile' ? 62 : 72,
    scrollMargin,
    overscan: mobile ? 3 : 8,
    getItemKey,
    measureElement: mobile ? undefined : (element) => element.getBoundingClientRect().height + 4
  })
  const measureRow = useCallback(
    (node: HTMLTableRowElement | null) => {
      if (!node || mobile) return
      node.dataset.measuredMode = cardMode
      virtualizer.measureElement(node)
    },
    [mobile, cardMode, virtualizer]
  )
  useLayoutEffect(() => {
    if (mobile) return
    virtualizer.measure()
    body.current?.querySelectorAll<HTMLTableRowElement>('tr[data-index]').forEach((row) => {
      row.dataset.measuredMode = cardMode
      virtualizer.measureElement(row)
    })
  }, [mobile, cardMode, virtualizer])
  useLayoutEffect(() => {
    const element = body.current
    const parent = element && scrollParent(element.closest<HTMLElement>('.track-table-container')!)
    if (!element || !parent) return
    const measure = () => {
      const next = Math.round(
        element.getBoundingClientRect().top - parent.getBoundingClientRect().top + parent.scrollTop
      )
      setScrollMargin((prev) => (Math.abs(prev - next) >= 1 ? next : prev))
    }
    measure()
    const observer = new ResizeObserver(measure)
    observer.observe(parent)
    observer.observe(element.closest('section') ?? element.closest('table')!)
    return () => observer.disconnect()
  }, [])
  const handledLocate = useRef<number | undefined>(undefined)
  useLayoutEffect(() => {
    if (locateRequest === undefined || handledLocate.current === locateRequest) return
    const visibleIndex =
      locateKey === undefined
        ? currentIndex === undefined
          ? -1
          : entries.findIndex((entry) => entry.index === currentIndex)
        : entries.findIndex((entry) => entry.track.key === locateKey)
    if (visibleIndex < 0) return
    handledLocate.current = locateRequest
    virtualizer.scrollToIndex(visibleIndex, { align: 'center' })
  }, [locateRequest, locateKey, currentIndex, entries, scrollMargin, virtualizer])
  useListFind(
    useMemo(
      () => ({
        element: findElement,
        entries: loading ? [] : entries.map((entry, index) => ({ track: entry.track, index })),
        hasMore,
        busy,
        play: (index: number) => onPlay(index, visibleTracks),
        locate: (index: number) => {
          setFindTarget({ index, serial: Date.now() })
        },
        remove: onRemove
          ? (index: number) => {
              if (canRemove?.(entries[index].track) !== false)
                return onRemove(entries[index].track, entries[index].index)
            }
          : undefined,
        removeLabel
      }),
      [loading, entries, hasMore, busy, onPlay, visibleTracks, onRemove, canRemove, removeLabel]
    )
  )
  useLayoutEffect(() => {
    if (findTarget) virtualizer.scrollToIndex(findTarget.index, { align: 'center' })
  }, [findTarget, scrollMargin, virtualizer])
  useEffect(() => {
    if (!findTarget) return
    const timer = window.setTimeout(() => setFindTarget(undefined), 2500)
    const frame = requestAnimationFrame(() => {
      findElement.current
        ?.querySelector<HTMLElement>(`tr[data-index="${findTarget.index}"]`)
        ?.focus({ preventScroll: true })
    })
    return () => {
      window.clearTimeout(timer)
      cancelAnimationFrame(frame)
    }
  }, [findTarget])
  const showLikes =
    !mobile && (likesColumn ?? tracks.some((track) => onlineReference(track) !== null))
  const hasSelection = Boolean(selection)
  const hasAppend = Boolean(onAppend)
  const extraColumnKey = extraColumns.map((column) => column.label).join('\0')
  const extraColumnLabels = useMemo(
    () => (extraColumnKey ? extraColumnKey.split('\0') : []),
    [extraColumnKey]
  )
  const sizingSpecs = useMemo(
    () => [
      ...(!mobile || hasSelection ? [{ id: 'index', label: '序号', size: 48, minSize: 36 }] : []),
      { id: 'title', label: '标题', size: 480, minSize: mobile ? 0 : 180 },
      ...(!mobile ? [{ id: 'album', label: '专辑', size: 200, minSize: 100 }] : []),
      ...(!mobile ? [{ id: 'source', label: '来源', size: 104, minSize: 64 }] : []),
      ...(showLikes ? [{ id: 'likes', label: '喜欢', size: 48, minSize: 40 }] : []),
      ...(showDuration ? [{ id: 'duration', label: '时长', size: 80, minSize: 64 }] : []),
      ...extraColumnLabels.map((label, index) => ({
        id: `extra-${index}`,
        label,
        size: 112,
        minSize: 64
      })),
      ...(hasAppend ? [{ id: 'append', label: '加入队列', size: 48, minSize: 40 }] : []),
      ...(mobile ? [{ id: 'menu', label: '操作', size: 48, minSize: 48 }] : [])
    ],
    [mobile, hasSelection, showLikes, showDuration, extraColumnLabels, hasAppend]
  )
  const columnSizing = useTrackColumnSizing(sizingSpecs)
  const columns =
    (mobile ? 1 + Number(!!selection) : 4) +
    Number(showDuration) +
    extraColumns.length +
    Number(showLikes) +
    Number(!!onAppend) +
    Number(mobile)
  const rows = virtualizer.getVirtualItems()
  const top = rows.length ? Math.max(0, rows[0].start - scrollMargin) : 0
  const bottom = rows.length
    ? Math.max(0, virtualizer.getTotalSize() - (rows[rows.length - 1].end - scrollMargin))
    : 0
  return (
    <>
      {searchable && externalQuery === undefined && !mobile && (
        <div className="mb-3 flex flex-wrap items-center justify-end gap-3">
          {hasMore && (
            <span className="text-xs text-muted-foreground">
              搜索已加载歌曲，滚动到底部继续加载
            </span>
          )}
          <label className="relative w-64 max-w-full">
            <span className="sr-only">搜索列表歌曲</span>
            <Search
              aria-hidden="true"
              className="pointer-events-none absolute top-2.5 left-3 size-4 text-muted-foreground"
            />
            <Input
              type="search"
              className="pl-9"
              placeholder="搜索歌曲、艺术家、专辑"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
            />
          </label>
        </div>
      )}
      <div
        ref={(element) => {
          findElement.current = element
          columnSizing.container.current = element
        }}
        className="track-table-container"
        data-mobile={mobile}
      >
        <table
          className="track-list w-full table-fixed text-left text-sm"
          data-mode={cardMode}
          data-mobile={mobile}
          aria-busy={loading}
          style={{ minWidth: mobile || fitContainer ? undefined : columnSizing.total }}
        >
          <colgroup>
            {columnSizing.columns.map((column) => (
              <col
                key={column.id}
                style={{ width: `${(column.size / columnSizing.total) * 100}%` }}
              />
            ))}
          </colgroup>
          <caption className="sr-only">歌曲列表</caption>
          {showHeader && (
            <thead className="bg-background text-xs text-muted-foreground">
              <tr className="border-b border-border">
                {(!mobile || selection) && (
                  <th className="py-3 text-center" scope="col">
                    {selection ? (
                      <Checkbox
                        aria-label="选择全部已加载歌曲"
                        title="选择全部已加载歌曲"
                        className="mx-auto"
                        disabled={busy || !visibleTracks.length}
                        checked={
                          !!visibleTracks.length &&
                          visibleTracks.every((track) => selection.keys.has(track.key))
                        }
                        indeterminate={
                          visibleTracks.some((track) => selection.keys.has(track.key)) &&
                          !visibleTracks.every((track) => selection.keys.has(track.key))
                        }
                        onCheckedChange={(checked) =>
                          selection.onToggleAll(
                            visibleTracks.map((track) => track.key),
                            checked
                          )
                        }
                      />
                    ) : sortable ? (
                      <button
                        type="button"
                        className="track-sequence-header"
                        aria-label="按序排列"
                        title="按序排列"
                        aria-pressed={sort === 'default'}
                        onClick={() => {
                          setSort('default')
                          setDescending(false)
                        }}
                      >
                        #
                      </button>
                    ) : (
                      '#'
                    )}
                    {!mobile && columnSizing.handle('index')}
                  </th>
                )}
                <th className="py-3" scope="col" aria-sort={ariaSort(sortable && titleActive)}>
                  {sortable ? (
                    <SortHeader
                      label="标题"
                      active={titleActive}
                      descending={descending}
                      detail={
                        titleActive
                          ? `${sort === 'artist' ? '歌手' : '标题'}${descending ? '降序' : '升序'}`
                          : sort === 'default'
                            ? '按序排列'
                            : '未排序'
                      }
                      next={nextLabel('title')}
                      onClick={() => cycleSort('title')}
                    />
                  ) : (
                    '标题'
                  )}
                  {!mobile && columnSizing.handle('title')}
                </th>
                {!mobile && (
                  <th
                    className="py-3"
                    scope="col"
                    aria-sort={ariaSort(sortable && sort === 'album')}
                  >
                    {sortable ? (
                      <SortHeader
                        label="专辑"
                        active={sort === 'album'}
                        descending={descending}
                        detail={sort === 'album' ? (descending ? '降序' : '升序') : '默认'}
                        next={nextLabel('album')}
                        onClick={() => cycleSort('album')}
                      />
                    ) : (
                      '专辑'
                    )}
                    {!mobile && columnSizing.handle('album')}
                  </th>
                )}
                {!mobile && (
                  <th className="py-3" scope="col">
                    来源{columnSizing.handle('source')}
                  </th>
                )}
                {showLikes && (
                  <th scope="col">
                    <span className="sr-only">喜欢</span>
                    {!mobile && columnSizing.handle('likes')}
                  </th>
                )}
                {showDuration && (
                  <th
                    className="py-3"
                    scope="col"
                    aria-sort={ariaSort(sortable && sort === 'duration')}
                  >
                    {sortable ? (
                      <SortHeader
                        compact
                        label="时长"
                        active={sort === 'duration'}
                        descending={descending}
                        detail={sort === 'duration' ? (descending ? '降序' : '升序') : '默认'}
                        next={nextLabel('duration')}
                        onClick={() => cycleSort('duration')}
                      />
                    ) : (
                      '时长'
                    )}
                    {!mobile && columnSizing.handle('duration')}
                  </th>
                )}
                {extraColumns.map((column, index) => (
                  <th key={column.label} className="py-3" scope="col">
                    {column.label}
                    {!mobile && columnSizing.handle(`extra-${index}`)}
                  </th>
                ))}
                {onAppend && (
                  <th scope="col">
                    <span className="sr-only">加入队列</span>
                  </th>
                )}
                {mobile && (
                  <th scope="col">
                    <span className="sr-only">操作</span>
                  </th>
                )}
              </tr>
            </thead>
          )}
          <tbody ref={body}>
            {loading &&
              Array.from({ length: skeletonCount }, (_, index) => (
                <tr key={`loading-${index}`} className="track-row" aria-hidden="true">
                  {(!mobile || selection) && (
                    <td className="text-center">
                      <Skeleton className="mx-auto h-3 w-3" />
                    </td>
                  )}
                  <td className="track-identity-cell pr-4">
                    <div className="track-identity flex min-w-0 items-center" data-mode={cardMode}>
                      <Skeleton className="track-identity-cover shrink-0 rounded-lg" />
                      <div className="min-w-0 flex-1">
                        <div className="flex h-5 items-center">
                          <Skeleton className="h-3 w-3/4" />
                        </div>
                        <div className="track-identity-artist flex h-4 items-center">
                          <Skeleton className="h-3 w-2/5" />
                        </div>
                      </div>
                    </div>
                  </td>
                  {!mobile && (
                    <td className="pr-4">
                      <Skeleton className="h-3 w-2/3" />
                    </td>
                  )}
                  {!mobile && (
                    <td>
                      <Skeleton className="h-3 w-12" />
                    </td>
                  )}
                  {showLikes && (
                    <td>
                      <Skeleton className="mx-auto size-4 rounded-full" />
                    </td>
                  )}
                  {showDuration && (
                    <td>
                      <Skeleton className="h-3 w-8" />
                    </td>
                  )}
                  {extraColumns.map((column) => (
                    <td key={column.label}>
                      <Skeleton className="h-3 w-2/3" />
                    </td>
                  ))}
                  {onAppend && (
                    <td>
                      <Skeleton className="mx-auto size-4" />
                    </td>
                  )}
                  {mobile && <td className="track-menu-cell" />}
                </tr>
              ))}
            {top > 0 && (
              <tr aria-hidden="true">
                <td colSpan={columns} style={{ height: top, padding: 0 }} />
              </tr>
            )}
            {!loading &&
              rows.map((row) => {
                const entry = entries[row.index]
                const { index, track, rowKey } = entry
                const account = getAccount(onlineReference(track)?.source ?? '')
                const current = isCurrentTrack
                  ? isCurrentTrack(track)
                  : currentIndex === undefined
                    ? track.key === currentKey
                    : index === currentIndex
                return (
                  <TrackRow
                    key={rowKey}
                    track={track}
                    index={index}
                    rowIndex={row.index}
                    rowKey={rowKey}
                    offset={offset}
                    mobile={mobile}
                    cardMode={cardMode}
                    busy={busy}
                    current={current}
                    showLikes={showLikes}
                    showDuration={showDuration}
                    selection={selection}
                    account={account}
                    extraColumns={extraColumns}
                    renderSource={renderSource}
                    hasRemove={Boolean(onRemove && canRemove?.(track) !== false)}
                    hasRemoveFromSource={Boolean(
                      onRemoveFromSource && canRemoveFromSource?.(track) !== false
                    )}
                    removeLabel={removeLabel}
                    removeFromSourceLabel={removeFromSourceLabel}
                    hasAppend={hasAppend}
                    measureRow={mobile ? undefined : measureRow}
                    onPlayIndex={onPlayIndex}
                    onDoubleClickIndex={doubleClickPlay}
                    onMenuOpenChange={handleMenuOpenChange}
                    onRemoveTrack={onRemove}
                    onRemoveTrackFromSource={onRemoveFromSource}
                    onAppendTrack={onAppend}
                    isRowClickSuppressed={rowClickSuppressed}
                  />
                )
              })}
            {bottom > 0 && (
              <tr aria-hidden="true">
                <td colSpan={columns} style={{ height: bottom, padding: 0 }} />
              </tr>
            )}
          </tbody>
        </table>
      </div>
    </>
  )
})
