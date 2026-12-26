import { useCallback, useEffect, useRef, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { reportCaughtError } from '@/lib/diagnostics'
import type { PlaybackNoticeMessage } from '@/features/playback/bar/playback-notice'

export function usePlaybackNotices(onError: (cause: unknown) => void) {
  const [notice, setNotice] = useState<PlaybackNoticeMessage>()
  const noticeSerial = useRef(0)

  const showNotice = useCallback(
    (message: string) => setNotice({ id: ++noticeSerial.current, message }),
    []
  )
  const clearNotice = useCallback(() => setNotice(undefined), [])

  useEffect(() => {
    if (!notice) return
    const timer = window.setTimeout(() => setNotice(undefined), 3000)
    return () => window.clearTimeout(timer)
  }, [notice])

  useEffect(() => {
    if (!isTauri()) return
    let disposed = false
    let stop: (() => void) | undefined
    void listen<string>('playback-notice', ({ payload }) => {
      if (!disposed) showNotice(payload)
    })
      .then((fn) => {
        if (disposed) fn()
        else stop = fn
      })
      .catch((cause) => {
        reportCaughtError('workspace.playbackNotice.listen', cause)
        onError(cause)
      })
    return () => {
      disposed = true
      stop?.()
    }
  }, [onError, showNotice])

  useEffect(() => {
    const receive = (event: Event) => {
      const message = (event as CustomEvent<string>).detail
      if (typeof message === 'string' && message) showNotice(message)
    }
    window.addEventListener('playback-notice', receive)
    return () => window.removeEventListener('playback-notice', receive)
  }, [showNotice])

  return { notice, showNotice, clearNotice }
}
