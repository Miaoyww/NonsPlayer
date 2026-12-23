import { reportCaughtError } from '@/lib/diagnostics'
import { MotionConfig, useReducedMotion } from 'motion/react'
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
  type ReactNode
} from 'react'
import {
  applyMotionTokensToRoot,
  isMotionSpeed,
  MOTION_MATRIX,
  MOTION_MODE_EVENT,
  MOTION_MODE_STORAGE_KEY,
  MOTION_SPEED_EVENT,
  MOTION_SPEED_SCALE,
  MOTION_SPEED_STORAGE_KEY,
  resolveMotionTokens,
  type MotionMode,
  type MotionSpeed,
  type MotionTimingMatrix
} from './tokens'

function readStoredMotionMode(): MotionMode {
  if (typeof window === 'undefined') return 'full'
  try {
    const raw = window.localStorage.getItem(MOTION_MODE_STORAGE_KEY)
    if (raw === 'full' || raw === 'low' || raw === 'off') return raw
  } catch (error) {
    reportCaughtError('motion.policy.read_storage', error)
  }
  return 'full'
}

function readStoredMotionSpeed(): MotionSpeed {
  if (typeof window === 'undefined') return 'medium'
  try {
    const raw = window.localStorage.getItem(MOTION_SPEED_STORAGE_KEY)
    if (isMotionSpeed(raw)) return raw
  } catch (error) {
    reportCaughtError('motion.policy.read_speed_storage', error)
  }
  return 'medium'
}

export function setMotionMode(mode: MotionMode) {
  if (typeof window === 'undefined') return
  try {
    window.localStorage.setItem(MOTION_MODE_STORAGE_KEY, mode)
  } catch (error) {
    reportCaughtError('motion.policy.write_storage', error)
  }
  applyMotionTokensToRoot(mode, readStoredMotionSpeed())
  window.dispatchEvent(new CustomEvent<MotionMode>(MOTION_MODE_EVENT, { detail: mode }))
}

export function setMotionSpeed(speed: MotionSpeed) {
  if (typeof window === 'undefined') return
  try {
    window.localStorage.setItem(MOTION_SPEED_STORAGE_KEY, speed)
  } catch (error) {
    reportCaughtError('motion.policy.write_speed_storage', error)
  }
  const activeMode =
    typeof document !== 'undefined' &&
    (document.documentElement.dataset.motionMode === 'full' ||
      document.documentElement.dataset.motionMode === 'low' ||
      document.documentElement.dataset.motionMode === 'off')
      ? (document.documentElement.dataset.motionMode as MotionMode)
      : readStoredMotionMode()
  applyMotionTokensToRoot(activeMode, speed)
  window.dispatchEvent(new CustomEvent<MotionSpeed>(MOTION_SPEED_EVENT, { detail: speed }))
}

export interface MotionPolicyValue {
  /** Effective tier after combining user preference with system reduced-motion. */
  mode: MotionMode
  /** Raw user-selected tier persisted in localStorage. */
  storedMode: MotionMode
  /** User-selected animation speed tier persisted in localStorage. */
  speed: MotionSpeed
  /** Effective duration multiplier (0 when mode is off). */
  speedScale: number
  /** Resolved timing & spring matrix for the active tier and speed. */
  tokens: MotionTimingMatrix
  setMode: (mode: MotionMode) => void
  setSpeed: (speed: MotionSpeed) => void
}

const MotionPolicyContext = createContext<MotionPolicyValue>({
  mode: 'full',
  storedMode: 'full',
  speed: 'medium',
  speedScale: MOTION_SPEED_SCALE.medium,
  tokens: MOTION_MATRIX.full,
  setMode: setMotionMode,
  setSpeed: setMotionSpeed
})

/**
 * L0 root provider wrapping the entire application above <MotionConfig>.
 * Synchronizes both React context and :root CSS custom properties from one source.
 */
export function MotionPolicyProvider({ children }: { children: ReactNode }) {
  const systemReduced = useReducedMotion()
  const [storedMode, setStoredMode] = useState<MotionMode>(() => readStoredMotionMode())
  const [speed, setStoredSpeed] = useState<MotionSpeed>(() => readStoredMotionSpeed())
  const effectiveMode: MotionMode = systemReduced ? 'off' : storedMode

  const setMode = useCallback((next: MotionMode) => {
    setStoredMode(next)
    setMotionMode(next)
  }, [])

  const setSpeed = useCallback((next: MotionSpeed) => {
    setStoredSpeed(next)
    setMotionSpeed(next)
  }, [])

  useEffect(() => {
    applyMotionTokensToRoot(effectiveMode, speed)
  }, [effectiveMode, speed])

  useEffect(() => {
    const onChange = (event: Event) => {
      const next = (event as CustomEvent<MotionMode>).detail
      if (next === 'full' || next === 'low' || next === 'off') setStoredMode(next)
      else setStoredMode(readStoredMotionMode())
    }
    const onSpeedChange = (event: Event) => {
      const next = (event as CustomEvent<MotionSpeed>).detail
      if (isMotionSpeed(next)) setStoredSpeed(next)
      else setStoredSpeed(readStoredMotionSpeed())
    }
    const onStorage = (event: StorageEvent) => {
      if (event.key === MOTION_MODE_STORAGE_KEY) setStoredMode(readStoredMotionMode())
      if (event.key === MOTION_SPEED_STORAGE_KEY) setStoredSpeed(readStoredMotionSpeed())
    }
    window.addEventListener(MOTION_MODE_EVENT, onChange)
    window.addEventListener(MOTION_SPEED_EVENT, onSpeedChange)
    window.addEventListener('storage', onStorage)
    return () => {
      window.removeEventListener(MOTION_MODE_EVENT, onChange)
      window.removeEventListener(MOTION_SPEED_EVENT, onSpeedChange)
      window.removeEventListener('storage', onStorage)
    }
  }, [])

  const value = useMemo<MotionPolicyValue>(
    () => ({
      mode: effectiveMode,
      storedMode,
      speed,
      speedScale: effectiveMode === 'off' ? 0 : MOTION_SPEED_SCALE[speed],
      tokens: resolveMotionTokens(effectiveMode, speed),
      setMode,
      setSpeed
    }),
    [effectiveMode, storedMode, speed, setMode, setSpeed]
  )

  return (
    <MotionPolicyContext.Provider value={value}>
      <MotionConfig reducedMotion={effectiveMode === 'off' ? 'always' : 'user'}>
        {children}
      </MotionConfig>
    </MotionPolicyContext.Provider>
  )
}

export function useMotionPolicy(): MotionPolicyValue {
  return useContext(MotionPolicyContext)
}

export function useMotionMode(): MotionMode {
  return useContext(MotionPolicyContext).mode
}

export function useMotionSpeed(): MotionSpeed {
  return useContext(MotionPolicyContext).speed
}
