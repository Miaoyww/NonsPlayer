import { animate, motionValue, type MotionValue } from 'motion/react'
import type { MotionTimingMatrix } from '../tokens'

export interface ProgressChannel {
  /** 0 = closed, 1 = open. Never triggers React re-renders during drag frames. */
  value: MotionValue<number>
  set: (next: number) => void
  jump: (next: number) => void
  stop: () => void
  animateTo: (
    target: number,
    config: MotionTimingMatrix['sheetSpring'] | MotionTimingMatrix['islandSpring'],
    options?: { velocity?: number; onComplete?: () => void }
  ) => () => void
}

/**
 * L2: Single-source progress channel shared between a surface, its backdrop,
 * and any linked background parallax layer (e.g. Drawer + AppShell).
 */
export function createProgressChannel(initial = 0): ProgressChannel {
  const value = motionValue(initial)
  const clamp01 = (v: number) => Math.max(0, Math.min(1, v))
  return {
    value,
    set: (next) => {
      if (!Number.isNaN(next)) value.set(clamp01(next))
    },
    jump: (next) => {
      if (!Number.isNaN(next)) value.jump(clamp01(next))
    },
    stop: () => value.stop(),
    animateTo: (target, config, options) => {
      const clamped = clamp01(target)
      if (config.type === 'tween' && (config.duration ?? 0) === 0) {
        value.jump(clamped)
        options?.onComplete?.()
        return () => {}
      }
      const controls = animate(value, clamped, {
        ...(config.type === 'spring'
          ? {
              type: 'spring' as const,
              stiffness: config.stiffness,
              damping: config.damping,
              mass: config.mass,
              velocity: options?.velocity
            }
          : {
              type: 'tween' as const,
              duration: config.duration,
              ease: config.ease
            }),
        onComplete: options?.onComplete
      })
      return () => controls.stop()
    }
  }
}
