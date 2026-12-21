import { animate, motion, useMotionValue, useTransform } from 'motion/react'
import { useEffect, useRef, useState, type ReactNode } from 'react'
import { OVERLAY_PRIORITY, useOverlayLayer } from '../coordinator/use-overlay-layer'
import { useGesture } from '../gesture/use-gesture'
import { useMotionPolicy } from '../policy'
import { SURFACE_Z } from '../tokens'

export interface DismissibleSheetSurfaceProps {
  id: string
  open: boolean
  className?: string
  ariaLabel?: string
  ignoreSelector?: string
  /** Called when user requests dismiss (drag past threshold or back button). */
  onClose: () => void
  /** Called when open animation has fully settled on the single MotionValue. */
  onEnterComplete?: () => void
  /** Called when exit animation has fully settled on the single MotionValue. */
  onExitComplete?: () => void
  /** Optional horizontal flick handler (e.g. cover <-> lyrics). */
  onHorizontalSwipe?: (dx: number) => void
  children: ReactNode
}

const DISMISS_DISTANCE = 120
const DISMISS_VELOCITY = 0.45
const HORIZONTAL_FLIP_DISTANCE = 56

/**
 * L2: Single-node, single-MotionValue vertical dismissible sheet.
 * Open, close, drag-to-dismiss, and spring-back all drive the exact same `progress`
 * value (0 = closed off-screen, 1 = open). Eliminates nested transform fights and
 * hardcoded `setTimeout(170)` timers.
 */
export function DismissibleSheetSurface({
  id,
  open,
  className,
  ariaLabel,
  ignoreSelector,
  onClose,
  onEnterComplete,
  onExitComplete,
  onHorizontalSwipe,
  children
}: DismissibleSheetSurfaceProps) {
  const { mode, tokens } = useMotionPolicy()
  const ref = useRef<HTMLDivElement | null>(null)
  const [animating, setAnimating] = useState(false)
  const [hidden, setHidden] = useState(!open)
  const openRef = useRef(open)
  openRef.current = open
  const enterCompleteRef = useRef(onEnterComplete)
  enterCompleteRef.current = onEnterComplete
  const exitCompleteRef = useRef(onExitComplete)
  exitCompleteRef.current = onExitComplete

  // 0 = closed (100% down), 1 = fully open (0% down).
  const progress = useMotionValue(open ? 1 : 0)
  const y = useTransform(progress, (p) => `${(1 - p) * 100}%`)

  useOverlayLayer({
    id,
    active: open,
    priority: OVERLAY_PRIORITY.sheet,
    onDismiss: onClose
  })

  useEffect(() => {
    if (open) setHidden(false)
    const target = open ? 1 : 0
    if (mode === 'off') {
      progress.jump(target)
      setAnimating(false)
      if (open) {
        enterCompleteRef.current?.()
      } else {
        setHidden(true)
        exitCompleteRef.current?.()
      }
      return
    }
    setAnimating(true)
    const controls = animate(progress, target, {
      ...(tokens.sheetSpring.type === 'spring'
        ? {
            type: 'spring' as const,
            stiffness: tokens.sheetSpring.stiffness,
            damping: tokens.sheetSpring.damping,
            mass: tokens.sheetSpring.mass
          }
        : {
            type: 'tween' as const,
            duration: tokens.sheetSpring.duration,
            ease: tokens.sheetSpring.ease
          }),
      onComplete: () => {
        setAnimating(false)
        if (openRef.current) {
          enterCompleteRef.current?.()
        } else {
          setHidden(true)
          exitCompleteRef.current?.()
        }
      }
    })
    return () => controls.stop()
  }, [open, mode, progress, tokens.sheetSpring])

  useGesture({
    ownerId: `sheet:${id}`,
    target: ref,
    enabled: open && !hidden,
    ignoreSelector,
    onStart: () => {
      progress.stop()
      setAnimating(true)
    },
    onMove: ({ axis, dy }) => {
      if (axis === 'y') {
        const height = Math.max(1, ref.current?.offsetHeight || window.innerHeight)
        const clampedY = Math.max(0, dy)
        progress.set(1 - Math.min(1, clampedY / height))
      }
    },
    onEnd: ({ axis, dx, dy, velocity, cancelled }) => {
      if (cancelled) {
        animate(progress, 1, { type: 'spring', stiffness: 420, damping: 34 })
        return
      }
      if (axis === 'y') {
        const clampedY = Math.max(0, dy)
        if (clampedY >= DISMISS_DISTANCE || velocity >= DISMISS_VELOCITY) {
          onClose()
          return
        }
        animate(progress, 1, {
          type: 'spring',
          stiffness: 420,
          damping: 34,
          onComplete: () => setAnimating(false)
        })
        return
      }
      setAnimating(false)
      if (axis === 'x' && Math.abs(dx) >= HORIZONTAL_FLIP_DISTANCE) {
        onHorizontalSwipe?.(dx)
      }
    }
  })

  return (
    <motion.div
      ref={ref}
      className={className}
      aria-label={ariaLabel}
      aria-hidden={!open && hidden}
      inert={!open && hidden}
      style={{
        y,
        zIndex: SURFACE_Z.fullscreenPlayer,
        visibility: !open && hidden ? 'hidden' : undefined,
        pointerEvents: open ? 'auto' : 'none',
        willChange: animating ? 'transform' : undefined
      }}
    >
      {children}
    </motion.div>
  )
}
