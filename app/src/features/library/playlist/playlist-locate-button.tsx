import { LoaderCircle, LocateFixed } from 'lucide-react'
import { ActionButton } from '@/components/music/action-button'
import { scrollParent } from '@/components/music/infinite-load'
import { useCollectionSearchClear } from '@/features/library/collection/collection-content'
import { useCallback, useEffect, useRef, useState } from 'react'

export function PlaylistLocateButton({
  visible,
  locating,
  onLocate
}: {
  visible: boolean
  locating: boolean
  onLocate: () => void | Promise<void>
}) {
  const clearSearch = useCollectionSearchClear()
  const anchor = useRef<HTMLSpanElement>(null)
  const [scrolling, setScrolling] = useState(false)
  const scrollingRef = useRef(false)
  const pointerHeld = useRef(false)
  const focusHeld = useRef(false)
  const setScrollingState = useCallback((value: boolean) => {
    if (scrollingRef.current === value) return
    scrollingRef.current = value
    setScrolling(value)
  }, [])
  useEffect(() => {
    if (visible) return
    pointerHeld.current = false
    focusHeld.current = false
    setScrollingState(false)
  }, [setScrollingState, visible])
  useEffect(() => {
    const parent = anchor.current ? scrollParent(anchor.current) : null
    if (!parent) return
    let timer: number | undefined
    const show = () => {
      setScrollingState(true)
      window.clearTimeout(timer)
      timer = window.setTimeout(() => {
        if (pointerHeld.current || focusHeld.current) return
        setScrollingState(false)
      }, 2000)
    }
    parent.addEventListener('scroll', show, { passive: true })
    return () => {
      window.clearTimeout(timer)
      parent.removeEventListener('scroll', show)
    }
  }, [setScrollingState])
  const shown = visible && (scrolling || locating)
  return (
    <>
      <span ref={anchor} hidden aria-hidden="true" />
      <ActionButton
        variant="ghost"
        size="sm"
        className={`playlist-locate-button glass-surface${shown ? ' playlist-locate-button-visible' : ''}`}
        disabled={locating}
        aria-label="定位当前播放歌曲"
        title="定位当前播放歌曲"
        onPointerEnter={() => {
          pointerHeld.current = true
          setScrollingState(true)
        }}
        onPointerLeave={() => {
          pointerHeld.current = false
          if (!focusHeld.current) setScrollingState(false)
        }}
        onFocus={() => {
          focusHeld.current = true
          setScrollingState(true)
        }}
        onBlur={() => {
          focusHeld.current = false
          if (!pointerHeld.current) setScrollingState(false)
        }}
        onClick={() => {
          clearSearch?.()
          void onLocate()
        }}
      >
        {locating ? (
          <LoaderCircle className="size-5 animate-spin" aria-hidden="true" />
        ) : (
          <LocateFixed className="size-5" aria-hidden="true" />
        )}
      </ActionButton>
    </>
  )
}
