import { motion } from 'motion/react'
import type { CSSProperties, ReactNode } from 'react'
import { useMotionPolicy } from '../policy'
import { SURFACE_Z } from '../tokens'

export interface FloatingChromeSurfaceProps {
  as?: 'div' | 'nav' | 'footer'
  visible: boolean
  offsetY?: number
  hiddenX?: number
  hiddenY?: number
  hiddenScale?: number
  centerX?: boolean
  centerY?: boolean
  dataSwipeIgnore?: boolean
  className?: string
  style?: CSSProperties
  ariaLabel?: string
  dataMobileExpanded?: boolean
  children: ReactNode
}

/**
 * L2: Shared Dynamic Island surface for bottom navigation and floating playback chrome.
 * All consumers inherit the exact same `islandSpring` from MotionPolicyProvider.
 */
export function FloatingChromeSurface({
  as = 'div',
  visible,
  offsetY = 0,
  hiddenX = 0,
  hiddenY = 24,
  hiddenScale = 0.9,
  centerX = false,
  centerY = false,
  dataSwipeIgnore = false,
  className,
  style,
  ariaLabel,
  dataMobileExpanded,
  children
}: FloatingChromeSurfaceProps) {
  const { mode, tokens } = useMotionPolicy()
  const baseX = centerX ? '-50%' : 0
  const baseY = centerY ? '-50%' : offsetY
  const hiddenTargetX =
    mode === 'off' ? baseX : centerX ? baseX : hiddenX
  const hiddenTargetY =
    mode === 'off' ? baseY : centerY ? baseY : hiddenY
  const Element = as === 'nav' ? motion.nav : as === 'footer' ? motion.footer : motion.div
  return (
    <Element
      className={className}
      data-mobile-expanded={dataMobileExpanded ? '' : undefined}
      data-swipe-ignore={dataSwipeIgnore ? '' : undefined}
      aria-label={ariaLabel}
      aria-hidden={!visible}
      inert={!visible}
      initial={false}
      animate={
        visible
          ? { x: baseX, y: baseY, scale: 1, opacity: 1 }
          : {
              x: hiddenTargetX,
              y: hiddenTargetY,
              scale: mode === 'off' ? 1 : hiddenScale,
              opacity: 0
            }
      }
      transition={tokens.islandSpring}
      style={{
        zIndex: SURFACE_Z.floatingChrome,
        ...style,
        pointerEvents: visible ? 'auto' : 'none',
        willChange: mode === 'off' ? undefined : 'transform, opacity'
      }}
    >
      {children}
    </Element>
  )
}
