import type { MotionMode } from '../tokens'
import { MOTION_EASE, MOTION_MATRIX } from '../tokens'

export function pageSlideMetrics(mode: MotionMode) {
  if (mode === 'off') {
    return {
      enterY: 0,
      exitY: 0,
      enterDuration: 0,
      exitDuration: 0
    }
  }
  const t = MOTION_MATRIX[mode]
  return {
    enterY: mode === 'low' ? 10 : 18,
    exitY: mode === 'low' ? -8 : -12,
    enterDuration: t.pushMs / 1000,
    exitDuration: t.fastMs / 1000
  }
}

export function pageSlideMotionProps(mode: MotionMode) {
  const m = pageSlideMetrics(mode)
  const off = mode === 'off'
  return {
    initial: off ? false : { opacity: 0, y: m.enterY },
    animate: { opacity: 1, y: 0 },
    exit: off
      ? { opacity: 0, transition: { duration: 0 } }
      : {
          opacity: 0,
          y: m.exitY,
          transition: { duration: m.exitDuration, ease: MOTION_EASE.exit }
        },
    transition: off ? { duration: 0 } : { duration: m.enterDuration, ease: MOTION_EASE.push },
    style: off ? undefined : { willChange: 'transform, opacity' }
  }
}
