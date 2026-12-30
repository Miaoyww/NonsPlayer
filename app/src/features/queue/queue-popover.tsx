import { Dialog as DialogPrimitive } from '@base-ui/react/dialog'
import { useVirtualizer } from '@tanstack/react-virtual'
import { ArrowRight, GripVertical, ListMusic, LocateFixed, Search, Trash2, X } from 'lucide-react'
import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type PointerEvent as ReactPointerEvent,
  type RefObject
} from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { formatTime, nativeCall, usePlayer, type Track } from '@/lib/player'
import { ActionButton } from '@/components/music/action-button'
import { TrackCoverButton } from '@/components/music/track-cover-button'
import { PlayingIndicator } from '@/components/music/playing-indicator'
import { SongContextMenu } from '@/components/music/song-actions'
import { trackDisplayTitle } from '@/components/music/track-title'
import { TrackIdentity } from '@/components/music/track-identity'
import { Kbd } from '@/components/ui/kbd'
import {
  Dialog,
  DialogClose,
  DialogOverlay,
  DialogPortal,
  DialogTrigger
} from '@/components/ui/dialog'
import { useInterfaceDensity } from '@/features/settings/appearance/use-interface-density'
import {
  computeReorderTargetIndex,
  filterQueueEntries,
  formatQueueDuration,
  nextFocusedIndex
} from './queue-command-utils'

interface DragState {
  from: number
  key: string
  to: number
  indicatorIndex: number
  indicatorPosition: 'before' | 'after'
}

const QueueCommandRow = memo(function QueueCommandRow({
  track,
  queueIndex,
  current,
  focused,
  pulsing,
  dragging,
  dropPosition,
  canReorder,
  onPlay,
  onRemove,
  onDragStart
}: {
  track: Track
  queueIndex: number
  current: boolean
  focused: boolean
  pulsing: boolean
  dragging: boolean
  dropPosition: 'before' | 'after' | null
  canReorder: boolean
  onPlay: () => void
  onRemove: () => Promise<unknown>
  onDragStart: (event: ReactPointerEvent<HTMLButtonElement>, index: number, key: string) => void
}) {
  const [density] = useInterfaceDensity()
  return (
    <SongContextMenu
      track={track}
      onPlay={onPlay}
      onRemove={onRemove}
      render={
        <div
          role="group"
          data-queue-index={queueIndex}
          data-mode={density}
          data-current={current}
          data-focused={focused}
          data-pulse={pulsing || undefined}
          data-dragging={dragging || undefined}
          data-drop-position={dropPosition ?? undefined}
          className="queue-command-row"
          aria-current={current ? 'true' : undefined}
          aria-label={`${current ? '当前播放：' : '播放：'}${trackDisplayTitle(track)}，${track.artist}`}
          onClick={(event) => {
            if (isTauri() && !(event.target as HTMLElement).closest('button')) onPlay()
          }}
          onKeyDown={(event) => {
            if (
              isTauri() &&
              event.target === event.currentTarget &&
              ['Enter', ' '].includes(event.key)
            ) {
              event.preventDefault()
              onPlay()
            }
          }}
        />
      }
    >
      {canReorder && (
        <button
          type="button"
          className="queue-command-drag"
          aria-label={`拖动排序：${trackDisplayTitle(track)}`}
          title="拖动排序"
          disabled={!isTauri()}
          onPointerDown={(event) => onDragStart(event, queueIndex, track.key)}
          onClick={(event) => event.stopPropagation()}
        >
          <GripVertical className="size-3.5" aria-hidden="true" />
        </button>
      )}
      <span className="queue-command-index" aria-hidden="true">
        {current ? <PlayingIndicator /> : queueIndex + 1}
      </span>
      <div className="min-w-0 flex-1 text-left text-sm">
        <TrackIdentity
          track={track}
          mode={density}
          showSource
          cover={
            <TrackCoverButton
              track={track}
              disabled={!isTauri()}
              onClick={onPlay}
              className="queue-track-cover"
              playClassName="queue-track-cover-play"
            />
          }
        />
      </div>
      <span className="shrink-0 text-xs tabular-nums text-muted-foreground">
        {formatTime(track.durationMs)}
      </span>
      <button
        type="button"
        className="queue-command-remove"
        aria-label={`从播放列表移除：${trackDisplayTitle(track)}`}
        title="从播放列表移除"
        disabled={!isTauri()}
        onClick={(event) => {
          event.stopPropagation()
          void onRemove()
        }}
      >
        <X className="size-3.5" aria-hidden="true" />
      </button>
    </SongContextMenu>
  )
})

function QueueCommandContent({
  searchInputRef,
  onError,
  onPage,
  onClose
}: {
  searchInputRef: RefObject<HTMLInputElement | null>
  onError: (error: unknown) => void
  onPage: () => void
  onClose: () => void
}) {
  const state = usePlayer('index', 'queue')
  const [density] = useInterfaceDensity()
  const [query, setQuery] = useState('')
  const [focusedPos, setFocusedPos] = useState(() => Math.max(0, state.index ?? 0))
  const [locateTick, setLocateTick] = useState(0)
  const [pulseIndex, setPulseIndex] = useState<number | null>(null)
  const [drag, setDrag] = useState<DragState | null>(null)

  const scrollRef = useRef<HTMLDivElement>(null)
  const listBodyRef = useRef<HTMLDivElement>(null)
  const dragCleanupRef = useRef<(() => void) | null>(null)
  const suppressClickRef = useRef(false)
  const pulseTimerRef = useRef<number | null>(null)

  const matches = useMemo(() => filterQueueEntries(state.queue, query), [state.queue, query])
  const isFiltering = query.trim().length > 0
  const canReorder = !isFiltering && state.queue.length > 1 && isTauri()
  const totalDuration = useMemo(() => formatQueueDuration(state.queue), [state.queue])

  const rowHeight = density === 'compact' ? 50 : density === 'mobile' ? 58 : 64
  const virtualizer = useVirtualizer({
    count: matches.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => rowHeight,
    overscan: 6
  })

  useLayoutEffect(() => {
    virtualizer.measure()
  }, [density, virtualizer])

  useLayoutEffect(() => {
    if (state.index === null || isFiltering) return
    const pos = matches.findIndex((item) => item.index === state.index)
    if (pos >= 0) virtualizer.scrollToIndex(pos, { align: 'center' })
  }, [locateTick, density, virtualizer])

  useEffect(() => {
    if (focusedPos >= matches.length) {
      setFocusedPos(Math.max(0, matches.length - 1))
    }
  }, [matches.length, focusedPos])

  useEffect(
    () => () => {
      dragCleanupRef.current?.()
      if (pulseTimerRef.current !== null) window.clearTimeout(pulseTimerRef.current)
    },
    []
  )

  useEffect(() => {
    if (!canReorder && dragCleanupRef.current) {
      dragCleanupRef.current()
      setDrag(null)
    }
  }, [canReorder])

  const handlePlay = useCallback(
    (index: number) => {
      if (suppressClickRef.current || !isTauri()) return
      void nativeCall('player_jump', { index }).catch(onError)
    },
    [onError]
  )

  const handleLocate = useCallback(() => {
    if (state.index === null) return
    setQuery('')
    setFocusedPos(state.index)
    setLocateTick((value) => value + 1)
    setPulseIndex(state.index)
    if (pulseTimerRef.current !== null) window.clearTimeout(pulseTimerRef.current)
    pulseTimerRef.current = window.setTimeout(() => setPulseIndex(null), 950)
  }, [state.index])

  const measureDrop = useCallback((pointerY: number, from: number, total: number) => {
    const body = listBodyRef.current
    if (!body || total === 0) {
      return { to: from, indicatorIndex: -1, indicatorPosition: 'before' as const }
    }
    const rows = Array.from(body.querySelectorAll<HTMLElement>('[data-queue-index]'))
      .map((el) => ({ index: Number(el.dataset.queueIndex), rect: el.getBoundingClientRect() }))
      .sort((a, b) => a.index - b.index)
    if (!rows.length) {
      return { to: from, indicatorIndex: -1, indicatorPosition: 'before' as const }
    }
    let insertSlot = rows[rows.length - 1].index + 1
    let indicatorIndex = rows[rows.length - 1].index
    let indicatorPosition: 'before' | 'after' = 'after'
    for (const row of rows) {
      if (pointerY < row.rect.top + row.rect.height / 2) {
        insertSlot = row.index
        indicatorIndex = row.index
        indicatorPosition = 'before'
        break
      }
    }
    return {
      to: computeReorderTargetIndex(from, insertSlot, total),
      indicatorIndex,
      indicatorPosition
    }
  }, [])

  const handleDragStart = useCallback(
    (event: ReactPointerEvent<HTMLButtonElement>, from: number, key: string) => {
      if (!canReorder || event.button !== 0 || dragCleanupRef.current) return
      event.preventDefault()
      event.stopPropagation()
      const total = state.queue.length
      let lastY = event.clientY
      let lastDrop = measureDrop(lastY, from, total)
      let rafId: number | null = null

      suppressClickRef.current = true
      setDrag({ from, key, ...lastDrop })

      const updateDrop = () => {
        lastDrop = measureDrop(lastY, from, total)
        setDrag({ from, key, ...lastDrop })
      }

      const tickAutoScroll = () => {
        const container = scrollRef.current
        if (container) {
          const rect = container.getBoundingClientRect()
          const threshold = 40
          if (lastY < rect.top + threshold && container.scrollTop > 0) {
            container.scrollTop -= 10
            updateDrop()
          } else if (
            lastY > rect.bottom - threshold &&
            container.scrollTop < container.scrollHeight - container.clientHeight
          ) {
            container.scrollTop += 10
            updateDrop()
          }
        }
        rafId = window.requestAnimationFrame(tickAutoScroll)
      }
      rafId = window.requestAnimationFrame(tickAutoScroll)

      const onMove = (moveEvent: PointerEvent) => {
        lastY = moveEvent.clientY
        updateDrop()
      }

      const cleanup = () => {
        if (rafId !== null) window.cancelAnimationFrame(rafId)
        window.removeEventListener('pointermove', onMove)
        window.removeEventListener('pointerup', onUp)
        window.removeEventListener('pointercancel', onCancel)
        dragCleanupRef.current = null
        window.setTimeout(() => {
          suppressClickRef.current = false
        }, 0)
      }

      const onUp = () => {
        const finalDrop = lastDrop
        cleanup()
        setDrag(null)
        if (finalDrop.to !== from) {
          void nativeCall('move_queue_track', { from, to: finalDrop.to, key }).catch(onError)
        }
      }

      const onCancel = () => {
        cleanup()
        setDrag(null)
      }

      dragCleanupRef.current = cleanup
      window.addEventListener('pointermove', onMove)
      window.addEventListener('pointerup', onUp)
      window.addEventListener('pointercancel', onCancel)
    },
    [canReorder, measureDrop, onError, state.queue.length]
  )

  const handleKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (event.nativeEvent.isComposing || matches.length === 0) return
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault()
      const delta = event.key === 'ArrowDown' ? 1 : -1
      const next = nextFocusedIndex(focusedPos, delta, matches.length)
      setFocusedPos(next)
      virtualizer.scrollToIndex(next, { align: 'auto' })
      return
    }
    if (event.key === 'Enter') {
      const target = event.target as HTMLElement
      if (target.closest('button')) return
      const entry = matches[focusedPos]
      if (!entry || !isTauri()) return
      event.preventDefault()
      handlePlay(entry.index)
    }
  }

  return (
    <div className="queue-command-shell" onKeyDown={handleKeyDown}>
      <DialogPrimitive.Title className="sr-only">播放列表</DialogPrimitive.Title>
      <header className="queue-command-header">
        <Search className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
        <input
          ref={searchInputRef}
          type="search"
          className="queue-command-search-input"
          aria-label="搜索当前播放列表"
          placeholder="跳到播放列表中的歌曲、歌手、专辑…"
          value={query}
          onChange={(event) => {
            setQuery(event.target.value)
            setFocusedPos(0)
          }}
        />
        <div className="flex shrink-0 items-center gap-1">
          <ActionButton
            variant="ghost"
            size="sm"
            disabled={state.index === null}
            onClick={handleLocate}
            title="定位当前播放"
          >
            <LocateFixed aria-hidden="true" />
            <span>当前</span>
          </ActionButton>
          <ActionButton
            variant="ghost"
            size="sm"
            disabled={!state.queue.length || !isTauri()}
            onClick={() => void nativeCall('player_action', { action: 'clear' }).catch(onError)}
            title="清空播放列表"
            aria-label="清空播放列表"
          >
            <Trash2 aria-hidden="true" />
          </ActionButton>
          <DialogClose
            render={
              <ActionButton
                variant="ghost"
                size="icon-sm"
                aria-label="打开完整播放列表"
                title="打开完整播放列表"
                onClick={() => {
                  onClose()
                  onPage()
                }}
              />
            }
          >
            <ArrowRight aria-hidden="true" />
          </DialogClose>
        </div>
      </header>

      <div className="queue-command-meta">
        <span>{isFiltering ? '筛选结果' : '当前队列'}</span>
        <span className="tabular-nums">
          {isFiltering ? `${matches.length} / ${state.queue.length}` : state.queue.length} 首
          {state.queue.length > 0 && ` · ${totalDuration}`}
        </span>
      </div>

      <div ref={scrollRef} className="queue-command-scroll">
        {matches.length ? (
          <div
            ref={listBodyRef}
            role="list"
            style={{ height: virtualizer.getTotalSize(), position: 'relative' }}
          >
            {virtualizer.getVirtualItems().map((row) => {
              const entry = matches[row.index]
              const isDropTarget =
                drag !== null && drag.indicatorIndex === entry.index && drag.from !== entry.index
              return (
                <div
                  key={`${entry.index}:${entry.track.key}`}
                  role="listitem"
                  style={{
                    position: 'absolute',
                    top: 0,
                    left: 0,
                    width: '100%',
                    height: row.size,
                    transform: `translateY(${row.start}px)`
                  }}
                >
                  <QueueCommandRow
                    track={entry.track}
                    queueIndex={entry.index}
                    current={entry.index === state.index}
                    focused={row.index === focusedPos}
                    pulsing={pulseIndex === entry.index}
                    dragging={drag?.from === entry.index}
                    dropPosition={isDropTarget ? drag.indicatorPosition : null}
                    canReorder={canReorder}
                    onPlay={() => handlePlay(entry.index)}
                    onRemove={() =>
                      nativeCall('remove_queue_track', {
                        index: entry.index,
                        key: entry.track.key
                      }).catch(onError)
                    }
                    onDragStart={handleDragStart}
                  />
                </div>
              )
            })}
          </div>
        ) : (
          <p className="py-16 text-center text-sm text-muted-foreground">
            {state.queue.length ? '没有找到匹配的歌曲' : '播放列表还是空的'}
          </p>
        )}
      </div>

      <footer className="queue-command-footer">
        <div className="queue-command-hints">
          <span>
            <Kbd>↑</Kbd>
            <Kbd>↓</Kbd>
            选择
          </span>
          <span>
            <Kbd>Enter</Kbd>
            播放
          </span>
          <span>
            <Kbd>Esc</Kbd>
            关闭
          </span>
        </div>
        <span>{isFiltering ? '清空搜索后可拖拽排序' : '拖拽左侧手柄排序'}</span>
      </footer>
    </div>
  )
}

export function QueuePopover({
  onPage,
  onError
}: {
  onPage: () => void
  onError: (error: unknown) => void
}) {
  const [open, setOpen] = useState(false)
  const searchInputRef = useRef<HTMLInputElement>(null)
  return (
    <Dialog open={open} onOpenChange={setOpen}>
      <DialogTrigger
        render={
          <ActionButton
            variant="ghost"
            size="icon-sm"
            aria-label="显示播放列表"
            aria-pressed={open}
          />
        }
      >
        <ListMusic aria-hidden="true" />
      </DialogTrigger>
      <DialogPortal>
        <DialogOverlay className="queue-command-overlay" />
        <DialogPrimitive.Popup
          initialFocus={searchInputRef}
          className="queue-command-dialog"
          aria-label="播放列表"
        >
          {open && (
            <QueueCommandContent
              searchInputRef={searchInputRef}
              onError={onError}
              onPage={onPage}
              onClose={() => setOpen(false)}
            />
          )}
        </DialogPrimitive.Popup>
      </DialogPortal>
    </Dialog>
  )
}
