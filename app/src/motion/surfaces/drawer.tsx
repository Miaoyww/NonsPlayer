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
  /** True while an external edge gesture owns `channel` (suppresses the open animation). */
  dragging?: boolean
  /** Optional selector for a background layer that indents on the GPU compositor with progress. */
  linkedSelector?: string
  /** Disable the built-in backdrop when an external global scrim owns it. */
  disableBackdrop?: boolean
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
  dragging = false,
  linkedSelector,
  disableBackdrop = false,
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
  const backdropRef = useRef<HTMLDivElement | null>(null)
  const backdropSwipedRef = useRef(false)
  const [hidden, setHidden] = useState(!open)
  const [animating, setAnimating] = useState(false)
  const openRef = useRef(open)
  openRef.current = open
  const draggingRef = useRef(dragging)
  draggingRef.current = dragging

  const fallbackProgress = useMotionValue(open ? 1 : 0)
  const progress = channel ? channel.value : fallbackProgress
  const x = useTransform(progress, (p) =>
    side === 'left' ? `${(p - 1) * 100}%` : `${(1 - p) * 100}%`
  )
  const backdropOpacity = useTransform(progress, (p) => p)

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
    if (Math.abs(progress.get() - target) < 0.001) {
      setAnimating(false)
      if (!open) setHidden(true)
      return
    }
    // An external edge gesture owns the channel while it drags and then settles
    // through `channel.animateTo`. Only mount the DOM here; never start a
    // competing tween/spring on the same MotionValue.
    if (open && (draggingRef.current || channel?.isAnimatingTo?.(target))) {
      return
    }
    // From here the surface owns the transition. Cancel any superseded settle
    // animation so its completion callback cannot dismiss the new state.
    channel?.stop()
    if (mode === 'off') {
      progress.jump(target)
      setAnimating(false)
      if (!open) setHidden(true)
      return
    }
    setAnimating(true)
    const onComplete = () => {
      setAnimating(false)
      if (!openRef.current) setHidden(true)
    }
    if (channel) {
      return channel.animateTo(
        target,
        {
          type: 'tween',
          duration: tokens.drawerMs / 1000,
          ease: open ? [0.22, 1, 0.36, 1] : [0.32, 0.72, 0, 1]
        },
        { onComplete }
      )
    }
    const controls = animate(progress, target, {
      type: 'tween',
      duration: tokens.drawerMs / 1000,
      ease: open ? [0.22, 1, 0.36, 1] : [0.32, 0.72, 0, 1],
      onComplete
    })
    return () => controls.stop()
  }, [open, mode, progress, tokens.drawerMs, channel])

  const springBack = () => {
    const onComplete = () => setAnimating(false)
    if (channel) {
      channel.animateTo(1, { type: 'spring', stiffness: 420, damping: 34 }, { onComplete })
      return
    }
    animate(progress, 1, {
      type: 'spring',
      stiffness: 420,
      damping: 34,
      onComplete
    })
  }

  useGesture({
    ownerId: `drawer:${id}`,
    target: ref,
    enabled: open && !hidden,
    axis: 'x',
    ignoreSelector: '[data-swipe-ignore], input, textarea, [role="slider"]',
    onStart: () => {
      if (channel) channel.stop()
      else progress.stop()
      setAnimating(true)
    },
    onMove: ({ dx }) => {
      const width = Math.max(1, ref.current?.offsetWidth || 320)
      const delta = side === 'left' ? -dx : dx
      progress.set(1 - Math.max(0, Math.min(1, delta / width)))
    },
    onEnd: ({ dx, velocity, cancelled }) => {
      if (cancelled) {
        springBack()
        return
      }
      const delta = side === 'left' ? -dx : dx
      const speed = side === 'left' ? -velocity : velocity
      if (delta >= 80 || speed >= 0.35) {
        onClose()
      } else {
        springBack()
      }
    }
  })

  useGesture({
    ownerId: `drawer-backdrop:${id}`,
    target: backdropRef,
    enabled: !disableBackdrop && open && !hidden,
    axis: 'x',
    onStart: () => {
      backdropSwipedRef.current = true
      if (channel) channel.stop()
      else progress.stop()
      setAnimating(true)
    },
    onMove: ({ dx }) => {
      const width = Math.max(1, ref.current?.offsetWidth || 320)
      const delta = side === 'left' ? -dx : dx
      progress.set(1 - Math.max(0, Math.min(1, delta / width)))
    },
    onEnd: ({ dx, velocity, cancelled }) => {
      window.setTimeout(() => {
        backdropSwipedRef.current = false
      }, 0)
      if (cancelled) {
        springBack()
        return
      }
      const delta = side === 'left' ? -dx : dx
      const speed = side === 'left' ? -velocity : velocity
      if (delta >= 80 || speed >= 0.35) {
        onClose()
      } else {
        springBack()
      }
    }
  })

  if (!open && hidden) return null

  const content = (
    <>
      {!disableBackdrop && (
        <motion.div
          ref={backdropRef}
          aria-hidden="true"
          className={backdropClassName}
          style={{
            opacity: backdropOpacity,
            pointerEvents: open ? 'auto' : 'none',
            willChange: animating ? 'opacity' : undefined
          }}
          onClick={() => {
            if (backdropSwipedRef.current) return
            onClose()
          }}
        />
      )}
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
