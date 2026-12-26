import { useCallback, useEffect, useRef, useState, type RefObject } from 'react'
import type { Track } from '@/lib/player'
import { scrollParent } from '@/components/music/infinite-load'

export interface TrackListEntry {
  track: Track
  index: number
  rowKey: string
}

export interface TrackReorderState {
  keys: string[]
  beforeVirtual: number
  afterVirtual: number
  startY: number
  pointerY: number
}

export interface TrackReorderConfig {
  busy?: boolean
  onReorder: (orderedKeys: string[]) => void | Promise<unknown>
}

export interface TrackSelectionKeys {
  keys: ReadonlySet<string>
}

export function useTrackReorder({
  bodyRef,
  entriesRef,
  tracks,
  reorder,
  selection,
  reorderEnabled,
  suppressRowClick
}: {
  bodyRef: RefObject<HTMLTableSectionElement | null>
  entriesRef: RefObject<TrackListEntry[]>
  tracks: Track[]
  reorder?: TrackReorderConfig
  selection?: TrackSelectionKeys
  reorderEnabled: boolean
  suppressRowClick: () => void
}) {
  const [drag, setDrag] = useState<TrackReorderState | null>(null)
  const dragCleanup = useRef<(() => void) | null>(null)

  useEffect(
    () => () => {
      dragCleanup.current?.()
    },
    []
  )

  useEffect(() => {
    if (reorderEnabled) return
    dragCleanup.current?.()
    setDrag(null)
  }, [reorderEnabled])

  const measureDrop = useCallback(
    (pointerY: number, dragged: Set<string>) => {
      const tbody = bodyRef.current
      if (!tbody) return { insertIndex: 0, beforeVirtual: -1, afterVirtual: -1 }
      const list = entriesRef.current
      const remainingBefore = (virtualIndex: number) => {
        let count = 0
        for (let index = 0; index < virtualIndex && index < list.length; index++) {
          const item = list[index]
          if (item && !dragged.has(item.track.key)) count++
        }
        return count
      }
      let insertIndex: number | undefined
      let beforeVirtual = -1
      let lastVirtual = -1
      for (const row of tbody.querySelectorAll<HTMLTableRowElement>('tr[data-index]')) {
        const virtualIndex = Number(row.dataset.index)
        const entry = list[virtualIndex]
        if (!entry || dragged.has(entry.track.key)) continue
        const rect = row.getBoundingClientRect()
        if (insertIndex === undefined && pointerY < rect.top + rect.height / 2) {
          insertIndex = remainingBefore(virtualIndex)
          beforeVirtual = virtualIndex
        }
        lastVirtual = virtualIndex
      }
      const afterLast = lastVirtual < 0 ? 0 : remainingBefore(lastVirtual) + 1
      if (insertIndex === undefined) insertIndex = afterLast
      return {
        insertIndex,
        beforeVirtual,
        afterVirtual: beforeVirtual < 0 ? lastVirtual : -1
      }
    },
    [bodyRef, entriesRef]
  )

  const applyReorder = useCallback(
    (keys: string[], insertIndex: number) => {
      if (!reorder) return
      const dragged = new Set(keys)
      const ordered = tracks.filter((track) => dragged.has(track.key)).map((track) => track.key)
      const remaining = tracks.filter((track) => !dragged.has(track.key)).map((track) => track.key)
      const at = Math.max(0, Math.min(insertIndex, remaining.length))
      remaining.splice(at, 0, ...ordered)
      if (remaining.every((key, index) => key === tracks[index]?.key)) return
      void reorder.onReorder(remaining)
    },
    [reorder, tracks]
  )

  const beginDrag = useCallback(
    (keys: string[], startY: number, pointerY: number, pointerId: number) => {
      const dragged = new Set(keys)
      let lastY = pointerY
      let lastDrop = measureDrop(pointerY, dragged)
      suppressRowClick()
      setDrag({ keys, ...lastDrop, startY, pointerY })
      const move = (event: PointerEvent) => {
        if (event.pointerId !== pointerId) return
        lastY = event.clientY
        lastDrop = measureDrop(lastY, dragged)
        setDrag((previous) =>
          previous
            ? {
                ...previous,
                pointerY: lastY,
                beforeVirtual: lastDrop.beforeVirtual,
                afterVirtual: lastDrop.afterVirtual
              }
            : previous
        )
      }
      let frame = 0
      const autoScroll = () => {
        const container = bodyRef.current?.closest<HTMLElement>('.track-table-container')
        const scroll = container ? scrollParent(container) : null
        if (scroll) {
          const rect = scroll.getBoundingClientRect()
          let delta = 0
          if (lastY < rect.top + 56) delta = -14
          else if (lastY > rect.bottom - 56) delta = 14
          if (delta) {
            scroll.scrollTop += delta
            lastDrop = measureDrop(lastY, dragged)
            setDrag((previous) =>
              previous
                ? {
                    ...previous,
                    beforeVirtual: lastDrop.beforeVirtual,
                    afterVirtual: lastDrop.afterVirtual
                  }
                : previous
            )
          }
        }
        frame = requestAnimationFrame(autoScroll)
      }
      frame = requestAnimationFrame(autoScroll)
      const preventScroll = (event: TouchEvent) => {
        if (event.cancelable) event.preventDefault()
      }
      const finish = (event: PointerEvent) => {
        if (event.pointerId !== pointerId) return
        cleanup()
        suppressRowClick()
        setDrag(null)
        if (event.type === 'pointerup') applyReorder(keys, lastDrop.insertIndex)
      }
      const cleanup = () => {
        window.removeEventListener('pointermove', move)
        window.removeEventListener('pointerup', finish)
        window.removeEventListener('pointercancel', finish)
        window.removeEventListener('touchmove', preventScroll)
        cancelAnimationFrame(frame)
        dragCleanup.current = null
      }
      window.addEventListener('pointermove', move)
      window.addEventListener('pointerup', finish)
      window.addEventListener('pointercancel', finish)
      window.addEventListener('touchmove', preventScroll, { passive: false })
      dragCleanup.current = cleanup
    },
    [applyReorder, bodyRef, measureDrop, suppressRowClick]
  )

  const handleTablePointerDown = useCallback(
    (event: React.PointerEvent<HTMLDivElement>) => {
      if (!reorderEnabled || dragCleanup.current) return
      if (event.pointerType === 'mouse' && event.button !== 0) return
      if (event.isPrimary === false) return
      const target = event.target as HTMLElement
      if (
        target.closest(
          'button, a, input, select, textarea, [role="button"], [role="checkbox"], [role="menuitem"]'
        )
      )
        return
      const row = target.closest<HTMLTableRowElement>('tr[data-index]')
      if (!row) return
      const virtualIndex = Number(row.dataset.index)
      const entry = entriesRef.current[virtualIndex]
      if (!entry || !selection) return
      const keys = selection.keys.has(entry.track.key)
        ? entriesRef.current
            .filter((item) => selection.keys.has(item.track.key))
            .map((item) => item.track.key)
        : [entry.track.key]
      if (!keys.length) return
      const pointerType = event.pointerType
      const pointerId = event.pointerId
      const startX = event.clientX
      const startY = event.clientY
      let started = false
      let timer: number | undefined
      let listening = true
      const cleanupPending = () => {
        if (!listening) return
        listening = false
        if (timer !== undefined) window.clearTimeout(timer)
        window.removeEventListener('pointermove', onMove)
        window.removeEventListener('pointerup', onUp)
        window.removeEventListener('pointercancel', onUp)
      }
      const start = (clientY: number) => {
        if (started) return
        started = true
        cleanupPending()
        beginDrag(keys, startY, clientY, pointerId)
      }
      const onMove = (moveEvent: PointerEvent) => {
        if (moveEvent.pointerId !== pointerId) return
        const distance = Math.hypot(moveEvent.clientX - startX, moveEvent.clientY - startY)
        if (pointerType === 'mouse') {
          if (distance > 6) start(moveEvent.clientY)
        } else if (distance > 10) {
          cleanupPending()
        }
      }
      const onUp = (upEvent: PointerEvent) => {
        if (upEvent.pointerId !== pointerId) return
        cleanupPending()
      }
      window.addEventListener('pointermove', onMove)
      window.addEventListener('pointerup', onUp)
      window.addEventListener('pointercancel', onUp)
      if (pointerType !== 'mouse') timer = window.setTimeout(() => start(startY), 420)
    },
    [beginDrag, entriesRef, reorderEnabled, selection]
  )

  return { drag, handleTablePointerDown }
}
