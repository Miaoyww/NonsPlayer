import { useCallback, useEffect, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { reportCaughtError } from '@/lib/diagnostics'
import { invalidateNativeCache } from '@/lib/runtime-cache'

export function useLocalLibrarySync(onError: (cause: unknown) => void) {
  const [refresh, setRefresh] = useState(0)
  const triggerRefresh = useCallback(() => setRefresh((value) => value + 1), [])

  useEffect(() => {
    if (!isTauri()) return
    let disposed = false
    let stop: (() => void) | undefined
    void listen<{ scanning?: boolean; error?: string }>('local-library-updated', ({ payload }) => {
      if (disposed) return
      if (payload?.error) onError(payload.error)
      if (!payload?.scanning) {
        invalidateNativeCache(
          [
            'local_music',
            'local_entities',
            'local_entity_detail',
            'local_entity_tracks',
            'local_track_information',
            'track_lyrics'
          ],
          'event',
          'local-library-updated'
        )
        setRefresh((value) => value + 1)
      }
    })
      .then((fn) => {
        if (disposed) fn()
        else stop = fn
      })
      .catch((cause) => {
        reportCaughtError('workspace.localLibraryUpdated.listen', cause)
        onError(cause)
      })
    return () => {
      disposed = true
      stop?.()
    }
  }, [onError])

  return { refresh, triggerRefresh }
}
