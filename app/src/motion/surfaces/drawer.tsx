import { animate, motion, useMotionValue, useTransform } from 'motion/react'
import { useEffect, useRef, useState, type ReactNode } from 'react'
import { createPortal } from 'react-dom'
import { OVERLAY_PRIORITY, useOverlayLayer } from '../coordinator/use-overlay-layer'
import { useGesture } from '../gesture/use-gesture'
import { useMotionPolicy } from '../policy'
import type { ProgressChannel } from './progress-channel'

export interface DrawerSurfaceProps {
  id: string
  open: boolean
  /** Optional shared progress channel driven externally (e.g. by an edge swipe in TabPager). */
  channel?: ProgressChannel
  /** Optional selector for a background layer that indents on the GPU compositor with progress. */
  linkedSelector?: string
  /** Hold backdrop opacity steady while exiting into a pushed sub-page so the page scrim takes over seamlessly. */
  keepBackdropOnExit?: boolean
  /** Render the backdrop + drawer into `document.body` via a React portal. */
  portal?: boolean
  className?: string
  backdropClassName?: string
  ariaLabel?: string
  side?: 'left' | 'right'
  onClose: () => void
  onProgress?: (value: number) => void
  children: ReactNode
}

/**
 * L2: Compositor-only side drawer backed by a single MotionValue(0..1).
 * Drives the drawer, backdrop, and optional linked background indent from one
 * progress channel without React re-renders during drag frames.
 */
export function DrawerSurface({
  id,
  open,
  channel,
  linkedSelector,
  keepBackdropOnExit = false,
  portal = false,
  className,
  backdropClassName,
  ariaLabel,
  side = 'left',
  onClose,
  onProgress,
  children
}: DrawerSurfaceProps) {
  const { mode, tokens } = useMotionPolicy()
  const ref = useRef<HTMLDivElement | null>(null)
  const [hidden, setHidden] = useState(!open)
  const [animating, setAnimating] = useState(false)
  const openRef = useRef(open)
  openRef.current = open

  const fallbackProgress = useMotionValue(open ? 1 : 0)
  const progress = channel ? channel.value : fallbackProgress
  const x = useTransform(progress, (p) =>
    side === 'left' ? `${(p - 1) * 100}%` : `${(1 - p) * 100}%`
  )
  const backdropOpacity = useTransform(progress, (p) => (!openRef.current && keepBackdropOnExit ? 1 : p))

  useEffect(() => {
    const syncDom = (p: number) => {
      onProgress?.(p)
      if (typeof document === 'undefined') return
      const root = document.documentElement
      if (root) {
        const active = p > 0.001 || openRef.current ? 'true' : 'false'
        root.dataset.drawerActive = active
        root.dataset.drawerOpen = p >= 0.999 ? 'true' : 'false'
      }
      if (linkedSelector) {
        const linked = document.querySelector<HTMLElement>(linkedSelector)
        if (linked) {
          if (p <= 0.001) {
            linked.style.transform = ''
          } else {
            const offset = (side === 'left' ? 24 : -24) * p
            const scale = 1 - 0.06 * p
            linked.style.transform = `translate3d(${offset}px, 0, 0) scale(${scale})`
          }
        }
      }
    }
    syncDom(progress.get())
    const unsub = progress.on('change', syncDom)
    return () => {
      unsub()
      if (typeof document !== 'undefined') {
        const root = document.documentElement
        if (root) {
          root.dataset.drawerActive = 'false'
          root.dataset.drawerOpen = 'false'
        }
        if (linkedSelector) {
          const linked = document.querySelector<HTMLElement>(linkedSelector)
          if (linked) linked.style.transform = ''
        }
      }
    }
  }, [progress, onProgress, linkedSelector, side])

  useOverlayLayer({
    id,
    active: open,
    priority: OVERLAY_PRIORITY.drawer,
    onDismiss: onClose
  })

  useEffect(() => {
    if (open) setHidden(false)
    const target = open ? 1 : 0
    if (mode === 'off') {
      progress.jump(target)
      setAnimating(false)
      if (!open) setHidden(true)
      return
    }
    setAnimating(true)
    const controls = animate(progress, target, {
      type: 'tween',
      duration: tokens.drawerMs / 1000,
      ease: open ? [0.22, 1, 0.36, 1] : [0.32, 0.72, 0, 1],
      onComplete: () => {
        setAnimating(false)
        if (!openRef.current) setHidden(true)
      }
    })
    return () => controls.stop()
  }, [open, mode, progress, tokens.drawerMs])

  useGesture({
    ownerId: `drawer:${id}`,
    target: ref,
    enabled: open && !hidden,
    axis: 'x',
    ignoreSelector: '[data-swipe-ignore], input, textarea, [role="slider"]',
    onStart: () => {
      progress.stop()
      setAnimating(true)
    },
    onMove: ({ dx }) => {
      const width = Math.max(1, ref.current?.offsetWidth || 320)
      const delta = side === 'left' ? -dx : dx
      progress.set(1 - Math.max(0, Math.min(1, delta / width)))
    },
    onEnd: ({ dx, velocity, cancelled }) => {
      if (cancelled) {
        animate(progress, 1, { type: 'spring', stiffness: 420, damping: 34 })
        return
      }
      const delta = side === 'left' ? -dx : dx
      const speed = side === 'left' ? -velocity : velocity
      if (delta >= 80 || speed >= 0.35) {
        onClose()
      } else {
        animate(progress, 1, {
          type: 'spring',
          stiffness: 420,
          damping: 34,
          onComplete: () => setAnimating(false)
        })
      }
    }
  })

  if (!open && hidden) return null

  const content = (
    <>
      <motion.div
        aria-hidden="true"
        className={backdropClassName}
        style={{
          opacity: backdropOpacity,
          pointerEvents: open ? 'auto' : 'none',
          willChange: animating ? 'opacity' : undefined
        }}
        onClick={onClose}
      />
      <motion.div
        ref={ref}
        role="dialog"
        aria-modal="true"
        aria-label={ariaLabel}
        className={className}
        style={{
          x,
          pointerEvents: open ? 'auto' : 'none',
          willChange: animating ? 'transform' : undefined
        }}
      >
        {children}
      </motion.div>
    </>
  )

  if (portal && typeof document !== 'undefined' && document.body) {
    return createPortal(content, document.body)
  }
  return content
}
