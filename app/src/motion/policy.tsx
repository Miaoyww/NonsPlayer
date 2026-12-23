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
  MOTION_MATRIX,
  MOTION_MODE_EVENT,
  MOTION_MODE_STORAGE_KEY,
  type MotionMode,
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

export function setMotionMode(mode: MotionMode) {
  if (typeof window === 'undefined') return
  try {
    window.localStorage.setItem(MOTION_MODE_STORAGE_KEY, mode)
  } catch (error) {
    reportCaughtError('motion.policy.write_storage', error)
  }
  applyMotionTokensToRoot(mode)
  window.dispatchEvent(new CustomEvent<MotionMode>(MOTION_MODE_EVENT, { detail: mode }))
}

export interface MotionPolicyValue {
  /** Effective tier after combining user preference with system reduced-motion. */
  mode: MotionMode
  /** Raw user-selected tier persisted in localStorage. */
  storedMode: MotionMode
  /** Resolved timing & spring matrix for the active tier. */
  tokens: MotionTimingMatrix
  setMode: (mode: MotionMode) => void
}

const MotionPolicyContext = createContext<MotionPolicyValue>({
  mode: 'full',
  storedMode: 'full',
  tokens: MOTION_MATRIX.full,
  setMode: setMotionMode
})

/**
 * L0 root provider wrapping the entire application above <MotionConfig>.
 * Synchronizes both React context and :root CSS custom properties from one source.
 */
export function MotionPolicyProvider({ children }: { children: ReactNode }) {
  const systemReduced = useReducedMotion()
  const [storedMode, setStoredMode] = useState<MotionMode>(() => readStoredMotionMode())
  const effectiveMode: MotionMode = systemReduced ? 'off' : storedMode

  const setMode = useCallback((next: MotionMode) => {
    setStoredMode(next)
    setMotionMode(next)
  }, [])

  useEffect(() => {
    applyMotionTokensToRoot(effectiveMode)
  }, [effectiveMode])

  useEffect(() => {
    const onChange = (event: Event) => {
      const next = (event as CustomEvent<MotionMode>).detail
      if (next === 'full' || next === 'low' || next === 'off') setStoredMode(next)
      else setStoredMode(readStoredMotionMode())
    }
    const onStorage = (event: StorageEvent) => {
      if (event.key === MOTION_MODE_STORAGE_KEY) setStoredMode(readStoredMotionMode())
    }
    window.addEventListener(MOTION_MODE_EVENT, onChange)
    window.addEventListener('storage', onStorage)
    return () => {
      window.removeEventListener(MOTION_MODE_EVENT, onChange)
      window.removeEventListener('storage', onStorage)
    }
  }, [])

  const value = useMemo<MotionPolicyValue>(
    () => ({
      mode: effectiveMode,
      storedMode,
      tokens: MOTION_MATRIX[effectiveMode],
      setMode
    }),
    [effectiveMode, storedMode, setMode]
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
