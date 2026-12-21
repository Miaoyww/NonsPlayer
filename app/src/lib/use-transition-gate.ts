import { useEffect, useState } from 'react'
import { afterTransitionGate } from '@/lib/after-first-paint'
import { useMotionPolicy } from '@/motion'

/**
 * Returns true once the page push transition has settled (or immediately when
 * motion mode is 'off'). Use only to defer non-critical secondary widgets;
 * never gate primary data IPC behind this hook.
 */
export function useTransitionGate(resetKey?: string | number): boolean {
  const { mode, tokens } = useMotionPolicy()
  const immediate = mode === 'off' || tokens.pushMs <= 0
  const [openKey, setOpenKey] = useState<string | number | undefined>(() =>
    immediate ? resetKey : undefined
  )
  useEffect(() => {
    if (immediate) {
      setOpenKey(resetKey)
      return
    }
    return afterTransitionGate(() => {
      setOpenKey(resetKey)
    }, tokens.pushMs)
  }, [immediate, resetKey, tokens.pushMs])
  return immediate || openKey === resetKey
}
