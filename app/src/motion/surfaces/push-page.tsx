import { AnimatePresence, motion } from 'motion/react'
import type { ReactNode } from 'react'
import { OVERLAY_PRIORITY, useOverlayLayer } from '../coordinator/use-overlay-layer'
import { useMotionPolicy } from '../policy'
import { MOTION_EASE } from '../tokens'

export interface PushPageSurfaceProps {
  id: string
  open: boolean
  className?: string
  ariaLabel?: string
  priority?: number
  onDismiss: () => void
  children: ReactNode
}

/**
 * L2: Standardized full-screen push-pop page overlay (S-Tier transform only).
 * Automatically registers with the global LIFO OverlayStack.
 */
export function PushPageSurface({
  id,
  open,
  className,
  ariaLabel,
  priority = OVERLAY_PRIORITY.pushPage,
  onDismiss,
  children
}: PushPageSurfaceProps) {
  const { mode, tokens } = useMotionPolicy()

  useOverlayLayer({
    id,
    active: open,
    priority,
    onDismiss
  })

  return (
    <AnimatePresence>
      {open && (
        <motion.section
          role="dialog"
          aria-modal="true"
          aria-label={ariaLabel}
          className={className}
          initial={mode === 'off' ? false : { x: '100%' }}
          animate={{ x: 0 }}
          exit={mode === 'off' ? { opacity: 0 } : { x: '100%' }}
          transition={
            mode === 'off'
              ? { duration: 0 }
              : {
                  type: 'tween',
                  duration: tokens.pushMs / 1000,
                  ease: MOTION_EASE.push
                }
          }
          style={{ willChange: mode === 'off' ? undefined : 'transform' }}
        >
          {children}
        </motion.section>
      )}
    </AnimatePresence>
  )
}
