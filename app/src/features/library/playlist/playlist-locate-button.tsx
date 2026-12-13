import { LoaderCircle, LocateFixed } from 'lucide-react'
import { ActionButton } from '@/components/music/action-button'
import { scrollParent } from '@/components/music/infinite-load'
import { useCollectionSearchClear } from '@/features/library/collection/collection-content'
import { useEffect, useRef, useState } from 'react'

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
  const pointerHeld = useRef(false)
  const focusHeld = useRef(false)
  useEffect(() => {
    if (visible) return
    pointerHeld.current = false
    focusHeld.current = false
    setScrolling(false)
  }, [visible])
  useEffect(() => {
    const parent = anchor.current ? scrollParent(anchor.current) : null
    if (!parent) return
    let showing = false
    let timer: number | undefined
    const show = () => {
      if (!showing) {
        showing = true
        setScrolling(true)
      }
      window.clearTimeout(timer)
      timer = window.setTimeout(() => {
        if (pointerHeld.current || focusHeld.current) return
        showing = false
        setScrolling(false)
      }, 2000)
    }
    parent.addEventListener('scroll', show, { passive: true })
    return () => {
      window.clearTimeout(timer)
      parent.removeEventListener('scroll', show)
    }
  }, [])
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
          setScrolling(true)
        }}
        onPointerLeave={() => {
          pointerHeld.current = false
          if (!focusHeld.current) setScrolling(false)
        }}
        onFocus={() => {
          focusHeld.current = true
          setScrolling(true)
        }}
        onBlur={() => {
          focusHeld.current = false
          if (!pointerHeld.current) setScrolling(false)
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
