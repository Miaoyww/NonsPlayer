import type { AudioDspOptions, AudioDspOptions_Serialize } from '@/bindings'
import { reportCaughtError } from '@/lib/diagnostics'
import { errorText, nativeCall } from '@/lib/player'
import { isTauri } from '@tauri-apps/api/core'
import { useEffect, useRef, useState } from 'react'
import { normalizeDspOptions } from './equalizer-presets'

const DEFAULT_DSP_OPTIONS: AudioDspOptions_Serialize = {
  enabled: false,
  preampDb: 0,
  bands: [],
  limiterEnabled: true,
  limiterCeilingDb: -0.5,
  loudness: {
    mode: 'off',
    targetLufs: -14,
    preampDb: 0,
    preventClipping: true
  }
}

const DSP_THROTTLE_MS = 60

export function useDspOptions() {
  const [dspOptions, setDspOptions] = useState<AudioDspOptions_Serialize>(DEFAULT_DSP_OPTIONS)
  const [loadingDsp, setLoadingDsp] = useState(isTauri())
  const [dspError, setDspError] = useState<string>()
  const dspSeqRef = useRef(0)
  const pendingDspRef = useRef<AudioDspOptions_Serialize | null>(null)
  const dspTimerRef = useRef<number | null>(null)
  const bypassActiveRef = useRef(false)
  const disposedRef = useRef(false)

  function sendDspOptions(next: AudioDspOptions_Serialize) {
    const seq = ++dspSeqRef.current
    setDspError(undefined)
    void nativeCall<AudioDspOptions>('set_player_dsp', { options: next })
      .then((saved) => {
        if (!disposedRef.current && seq === dspSeqRef.current)
          setDspOptions(normalizeDspOptions(saved))
      })
      .catch((cause) => {
        reportCaughtError('app/src/features/settings/playback/use-dsp-options.ts', cause)
        if (!disposedRef.current && seq === dspSeqRef.current) {
          setDspError(errorText(cause))
          void nativeCall<AudioDspOptions>('player_dsp')
            .then((current) => {
              if (!disposedRef.current && seq === dspSeqRef.current)
                setDspOptions(normalizeDspOptions(current))
            })
            .catch((reloadCause) => {
              reportCaughtError(
                'app/src/features/settings/playback/use-dsp-options.ts',
                reloadCause
              )
            })
        }
      })
  }

  function updateDspOptions(next: AudioDspOptions_Serialize, commit: boolean) {
    if (!isTauri() || loadingDsp) return
    setDspOptions(next)
    pendingDspRef.current = next
    if (commit) {
      if (dspTimerRef.current !== null) {
        window.clearTimeout(dspTimerRef.current)
        dspTimerRef.current = null
      }
      const payload = pendingDspRef.current
      pendingDspRef.current = null
      if (payload) sendDspOptions(payload)
      return
    }
    if (dspTimerRef.current !== null) return
    dspTimerRef.current = window.setTimeout(() => {
      dspTimerRef.current = null
      const payload = pendingDspRef.current
      pendingDspRef.current = null
      if (payload) sendDspOptions(payload)
    }, DSP_THROTTLE_MS)
  }

  function setDspBypass(bypass: boolean) {
    if (!isTauri() || bypassActiveRef.current === bypass) return
    bypassActiveRef.current = bypass
    void nativeCall('set_player_dsp_bypass', { bypass }).catch((cause) => {
      reportCaughtError('app/src/features/settings/playback/use-dsp-options.ts', cause)
      if (!disposedRef.current) setDspError(errorText(cause))
    })
  }

  useEffect(() => {
    disposedRef.current = false
    if (!isTauri()) {
      setLoadingDsp(false)
      return
    }
    setLoadingDsp(true)
    const seq = ++dspSeqRef.current
    void nativeCall<AudioDspOptions>('player_dsp')
      .then((value) => {
        if (!disposedRef.current && seq === dspSeqRef.current)
          setDspOptions(normalizeDspOptions(value))
      })
      .catch((cause) => {
        reportCaughtError('app/src/features/settings/playback/use-dsp-options.ts', cause)
        if (!disposedRef.current) setDspError(errorText(cause))
      })
      .finally(() => {
        if (!disposedRef.current) setLoadingDsp(false)
      })
    return () => {
      disposedRef.current = true
      if (dspTimerRef.current !== null) {
        window.clearTimeout(dspTimerRef.current)
        dspTimerRef.current = null
      }
      const pending = pendingDspRef.current
      pendingDspRef.current = null
      if (pending) {
        void nativeCall<AudioDspOptions>('set_player_dsp', { options: pending }).catch((cause) => {
          reportCaughtError('app/src/features/settings/playback/use-dsp-options.ts', cause)
        })
      }
      if (bypassActiveRef.current) {
        bypassActiveRef.current = false
        void nativeCall('set_player_dsp_bypass', { bypass: false }).catch((cause) => {
          reportCaughtError('app/src/features/settings/playback/use-dsp-options.ts', cause)
        })
      }
    }
  }, [])

  return { dspOptions, loadingDsp, dspError, updateDspOptions, setDspBypass }
}
