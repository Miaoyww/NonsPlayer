/**
 * L0: Single source of truth for mobile motion tokens across JS (motion/react)
 * and CSS (:root custom properties synced by MotionPolicyProvider).
 */

export type MotionMode = 'full' | 'low' | 'off'
export type MotionSpeed = 'slow' | 'medium' | 'fast'

/**
 * Single source of truth for visual stacking order across mobile surfaces.
 * Invariant: all page-level transitions stay within [0, 20], strictly below
 * `floatingChrome` (40).
 */
export const SURFACE_Z = {
  pager: 0,
  pagerScrim: 5,
  pageBase: 10,
  pageExit: 20,
  floatingChrome: 40,
  pluginOverlay: 50,
  drawerBackdrop: 55,
  drawer: 60,
  fullscreenPlayer: 70,
  dialog: 80,
  toast: 100
} as const

export const MOTION_MODE_STORAGE_KEY = 'nons-motion-mode'
export const MOTION_MODE_EVENT = 'nons-motion-mode-change'
export const MOTION_SPEED_STORAGE_KEY = 'nons-motion-speed'
export const MOTION_SPEED_EVENT = 'nons-motion-speed-change'

/** Duration multiplier per user speed tier (larger = slower, smaller = faster). */
export const MOTION_SPEED_SCALE: Record<MotionSpeed, number> = {
  slow: 1.45,
  medium: 1,
  fast: 0.65
}

export function isMotionSpeed(value: unknown): value is MotionSpeed {
  return value === 'slow' || value === 'medium' || value === 'fast'
}

/** Curves shared by JS tweens and CSS transitions. */
export const MOTION_EASE = {
  push: [0.22, 1, 0.36, 1] as const,
  pop: [0.25, 0.9, 0.3, 1] as const,
  standard: [0.2, 0, 0, 1] as const,
  exit: [0.4, 0, 1, 1] as const
}

export const MOTION_EASE_CSS = {
  push: 'cubic-bezier(0.22, 1, 0.36, 1)',
  pop: 'cubic-bezier(0.25, 0.9, 0.3, 1)',
  standard: 'cubic-bezier(0.2, 0, 0, 1)',
  exit: 'cubic-bezier(0.4, 0, 1, 1)'
} as const

export interface MotionTimingMatrix {
  fastMs: number
  baseMs: number
  pushMs: number
  popMs: number
  sheetMs: number
  drawerMs: number
  /** Horizontal parallax offset for the underlying layer on push-pop. */
  parallaxX: string
  /** Spring config for interactive surfaces (full mode only; low/off degrade to tween). */
  islandSpring: {
    type: 'spring' | 'tween'
    stiffness?: number
    damping?: number
    mass?: number
    duration?: number
    ease?: readonly [number, number, number, number]
  }
  sheetSpring: {
    type: 'spring' | 'tween'
    stiffness?: number
    damping?: number
    mass?: number
    duration?: number
    ease?: readonly [number, number, number, number]
  }
  noticeTransition: {
    type: 'spring' | 'tween'
    stiffness?: number
    damping?: number
    mass?: number
    duration?: number
    ease?: readonly [number, number, number, number]
  }
  /** Micro-interaction tap scale (undefined when off). */
  tapScale: number | undefined
}

export const MOTION_MATRIX: Record<MotionMode, MotionTimingMatrix> = {
  full: {
    fastMs: 140,
    baseMs: 180,
    pushMs: 240,
    popMs: 240,
    sheetMs: 300,
    drawerMs: 260,
    parallaxX: '-26%',
    islandSpring: { type: 'spring', stiffness: 460, damping: 34, mass: 0.72 },
    sheetSpring: { type: 'spring', stiffness: 360, damping: 36, mass: 0.9 },
    noticeTransition: { type: 'spring', stiffness: 460, damping: 32, mass: 0.7 },
    tapScale: 0.92
  },
  low: {
    fastMs: 110,
    baseMs: 140,
    pushMs: 160,
    popMs: 140,
    sheetMs: 180,
    drawerMs: 160,
    parallaxX: '-10%',
    islandSpring: { type: 'tween', duration: 0.16, ease: MOTION_EASE.push },
    sheetSpring: { type: 'tween', duration: 0.18, ease: MOTION_EASE.push },
    noticeTransition: { type: 'tween', duration: 0.14, ease: MOTION_EASE.push },
    tapScale: 0.95
  },
  off: {
    fastMs: 0,
    baseMs: 0,
    pushMs: 0,
    popMs: 0,
    sheetMs: 0,
    drawerMs: 0,
    parallaxX: '0%',
    islandSpring: { type: 'tween', duration: 0 },
    sheetSpring: { type: 'tween', duration: 0 },
    noticeTransition: { type: 'tween', duration: 0 },
    tapScale: undefined
  }
}

function scaleTransition(
  config: MotionTimingMatrix['islandSpring'],
  scale: number
): MotionTimingMatrix['islandSpring'] {
  if (scale === 1) return config
  if (config.type === 'spring') {
    const stiffness =
      config.stiffness !== undefined
        ? Math.round((config.stiffness / (scale * scale)) * 10) / 10
        : undefined
    const damping =
      config.damping !== undefined ? Math.round((config.damping / scale) * 10) / 10 : undefined
    return {
      ...config,
      stiffness,
      damping
    }
  }
  return {
    ...config,
    duration:
      config.duration !== undefined
        ? Math.round(config.duration * scale * 1000) / 1000
        : undefined
  }
}

export function resolveMotionTokens(
  mode: MotionMode,
  speed: MotionSpeed = 'medium'
): MotionTimingMatrix {
  const base = MOTION_MATRIX[mode]
  const scale = MOTION_SPEED_SCALE[speed]
  if (mode === 'off' || scale === 1) return base
  return {
    ...base,
    fastMs: Math.round(base.fastMs * scale),
    baseMs: Math.round(base.baseMs * scale),
    pushMs: Math.round(base.pushMs * scale),
    popMs: Math.round(base.popMs * scale),
    sheetMs: Math.round(base.sheetMs * scale),
    drawerMs: Math.round(base.drawerMs * scale),
    islandSpring: scaleTransition(base.islandSpring, scale),
    sheetSpring: scaleTransition(base.sheetSpring, scale),
    noticeTransition: scaleTransition(base.noticeTransition, scale)
  }
}

export function pagePushTransition(
  mode: MotionMode,
  isPop = false,
  speed: MotionSpeed = 'medium'
) {
  if (mode === 'off') return { duration: 0 }
  const t = resolveMotionTokens(mode, speed)
  return {
    type: 'tween' as const,
    duration: (isPop ? t.popMs : t.pushMs) / 1000,
    ease: isPop ? MOTION_EASE.pop : MOTION_EASE.push
  }
}

/** Mirror the active motion tier and speed scale to :root CSS custom properties. */
export function applyMotionTokensToRoot(mode: MotionMode, speed: MotionSpeed = 'medium') {
  if (typeof document === 'undefined') return
  const t = resolveMotionTokens(mode, speed)
  const speedScale = mode === 'off' ? 0 : MOTION_SPEED_SCALE[speed]
  const root = document.documentElement
  root.dataset.motionMode = mode
  root.dataset.motionSpeed = speed
  root.style.setProperty('--motion-speed-scale', String(speedScale))
  root.style.setProperty('--motion-dur-fast', `${t.fastMs}ms`)
  root.style.setProperty('--motion-dur-base', `${t.baseMs}ms`)
  root.style.setProperty('--motion-dur-push', `${t.pushMs}ms`)
  root.style.setProperty('--motion-dur-pop', `${t.popMs}ms`)
  root.style.setProperty('--motion-dur-sheet', `${t.sheetMs}ms`)
  root.style.setProperty('--motion-dur-drawer', `${t.drawerMs}ms`)
  root.style.setProperty('--motion-ease-push', MOTION_EASE_CSS.push)
  root.style.setProperty('--motion-ease-pop', MOTION_EASE_CSS.pop)
  root.style.setProperty('--motion-ease-standard', MOTION_EASE_CSS.standard)
  root.style.setProperty('--motion-ease-exit', MOTION_EASE_CSS.exit)
  root.style.setProperty('--z-drawer-backdrop', String(SURFACE_Z.drawerBackdrop))
  root.style.setProperty('--z-drawer', String(SURFACE_Z.drawer))
}
