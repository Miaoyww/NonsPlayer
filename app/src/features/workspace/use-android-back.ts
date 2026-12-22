import { globalOverlayStack } from '@/motion'
import { reportCaughtError } from '@/lib/diagnostics'
import { useEffect, useRef } from 'react'
import { onBackButtonPress } from '@tauri-apps/api/app'
import { isTauri, type PluginListener } from '@tauri-apps/api/core'
import { isAndroid } from '@/lib/platform'
import { requestAppExit } from '@/lib/app-exit'

export function useAndroidBack(options: {
  nowPlaying: boolean
  closePlayer: () => void
  /** Returns false when the active tab is already at its first page. */
  back: () => boolean | void
  onNotice?: (message: string) => void
}) {
  const current = useRef(options)
  current.current = options
  useEffect(() => {
    if (!isTauri() || !isAndroid()) return
    let disposed = false
    let listener: PluginListener | undefined
    void onBackButtonPress(() => {
      if (disposed) return
      // LIFO overlay stack arbitration (highest priority & top-most wins).
      if (globalOverlayStack.dismissTop()) return
      const { nowPlaying, closePlayer, back, onNotice } = current.current
      if (nowPlaying) {
        closePlayer()
        return
      }
      // `back()` reports whether it consumed the press; a false result means the
      // active tab sits on its root page, which is where Android expects to leave.
      if (back() !== false) return
      void requestAppExit()
        .then((message) => {
          if (message && !disposed) onNotice?.(message)
        })
        .catch((cause) =>
          reportCaughtError('app/src/features/workspace/use-android-back.ts', cause)
        )
    })
      .then((registered) => {
        if (disposed) void registered.unregister()
        else listener = registered
      })
      .catch((cause) => reportCaughtError('app/src/features/workspace/use-android-back.ts', cause))
    return () => {
      disposed = true
      void listener?.unregister()
    }
  }, [])
}
