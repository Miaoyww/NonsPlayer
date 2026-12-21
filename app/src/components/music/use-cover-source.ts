import { reportCaughtError } from '@/lib/diagnostics'
import { afterFirstPaint } from '@/lib/after-first-paint'
import {
  enqueueCoverRequest,
  isCoverRequestCancelled,
  type CoverPriority
} from '@/components/music/cover-queue'
import { coverCandidates, type CoverInput, type CoverSize } from '@/features/music/cover-image'
import { useEffect, useMemo, useRef, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { coverSource, nativeCall } from '@/lib/player'
import { coverCache, requestKey } from '@/lib/runtime-cache'
import { useLocalOptions } from '@/features/local/use-local-options'
import { subscribeOnlineCover } from '@/features/music/online-cover-updates'

const remoteRecoveries = new Map<string, Promise<string>>()
function recoverOnlineCover(url: string, failedSource: string) {
  const current = remoteRecoveries.get(url)
  if (current) return current
  coverCache.delete(requestKey('runtime_cover', { url }))
  const recovery = nativeCall<string>('runtime_cover', { url })
    .then((latest) => {
      if (latest !== failedSource) return latest
      return nativeCall('runtime_cover_invalidate', { url }).then(() =>
        nativeCall<string>('runtime_cover', { url })
      )
    })
    .finally(() => {
      if (remoteRecoveries.get(url) === recovery) remoteRecoveries.delete(url)
    })
  remoteRecoveries.set(url, recovery)
  return recovery
}

export function useCoverSource(
  cover?: CoverInput,
  enabled = true,
  size: CoverSize = 'normal',
  priority: CoverPriority = 'normal'
) {
  return useCoverImageSource(cover, enabled, size, priority).source
}
interface LoadedCover {
  identity: string
  url: string
  source?: string
  cached: boolean
  pending?: boolean
}
export function useCoverImageSource(
  cover?: CoverInput,
  enabled = true,
  size: CoverSize = 'normal',
  priority: CoverPriority = 'normal'
) {
  const candidates = useMemo(() => coverCandidates(cover, size), [cover, size])
  const identity = useMemo(() => candidates.join('\0'), [candidates])
  const [attempt, setAttempt] = useState<{ identity: string; index: number }>()
  const index = attempt?.identity === identity ? attempt.index : 0
  const url = candidates[index] ?? ''
  const { showCovers } = useLocalOptions()
  const remote = /^https?:\/\//.test(url)
  const visible = enabled && !!url && (remote || showCovers)
  const [loaded, setLoaded] = useState<LoadedCover>()
  const [refresh, setRefresh] = useState(0)
  // Note: `player.ts` stores `{ access, data }` entries in `coverCache` so live host
  // authorization still validates on cache hints; `skipAnimation` still hits synchronously.
  const cachedEntry =
    remote && url && refresh === 0
      ? coverCache.peekFresh<unknown>(requestKey('runtime_cover', { url }))
      : undefined
  const cachedSource = typeof cachedEntry === 'string' ? cachedEntry : undefined
  const animation = useRef<{ url: string; cached: boolean } | undefined>(undefined)
  if (animation.current?.url !== url)
    animation.current = {
      url,
      cached: cachedEntry !== undefined
    }
  const requestRevision = useRef(0)
  const localRecovery = useRef<
    { identity: string; url: string; status?: 'pending' | 'done' } | undefined
  >(undefined)
  useEffect(() => {
    const recovery = { identity, url }
    localRecovery.current = visible ? recovery : undefined
    return () => {
      if (localRecovery.current === recovery) localRecovery.current = undefined
    }
  }, [identity, url, visible])
  useEffect(() => {
    if (!visible) {
      setAttempt(undefined)
      setLoaded(undefined)
      return
    }
    if (!remote || !isTauri()) return
    // Cache hit fast path: skip afterFirstPaint and IPC queue.
    if (cachedSource !== undefined) return
    let disposed = false
    const revision = requestRevision.current
    let cancelPaint: (() => void) | undefined
    let cancelQueue: (() => void) | undefined
    const subscription = subscribeOnlineCover(url, () => {
      localRecovery.current = { identity, url }
      requestRevision.current++
      setRefresh((value) => value + 1)
    })
    void subscription.ready.then(() => {
      if (disposed || revision !== requestRevision.current) return
      const dispatch = () => {
        if (disposed || revision !== requestRevision.current) return
        const request = enqueueCoverRequest(
          () => nativeCall<string>('runtime_cover', { url }),
          priority
        )
        cancelQueue = request.cancel
        void request.promise
          .then((source) => {
            if (!disposed && revision === requestRevision.current)
              setLoaded({ identity, url, source, cached: true })
          })
          .catch((cause) => {
            if (isCoverRequestCancelled(cause)) return
            reportCaughtError('app/src/components/music/use-cover-source.ts', cause)

            if (disposed || revision !== requestRevision.current) return
            if (index + 1 < candidates.length) setAttempt({ identity, index: index + 1 })
            else setLoaded({ identity, url, source: undefined, cached: false })
          })
      }
      if (priority === 'high') {
        dispatch()
      } else {
        cancelPaint = afterFirstPaint(dispatch)
      }
    })
    return () => {
      disposed = true
      cancelPaint?.()
      cancelQueue?.()
      subscription.stop()
    }
  }, [identity, url, index, visible, remote, refresh, cachedSource, priority, candidates.length])
  const current =
    loaded?.identity === identity && loaded.url === url
      ? loaded
      : cachedSource !== undefined
        ? { identity, url, source: cachedSource, cached: true }
        : undefined
  const source = !visible
    ? undefined
    : current
      ? current.source
      : remote && isTauri()
        ? undefined
        : coverSource(url)
  const onError = () => {
    if (!source || !url) return
    if (!remote && isTauri()) {
      const recovery = localRecovery.current
      if (!recovery || recovery.identity !== identity || recovery.url !== url) return
      if (recovery.status === 'pending') return
      if (!recovery.status) {
        recovery.status = 'pending'
        setLoaded({ identity, url, source: undefined, cached: false, pending: true })
        void nativeCall<string>('local_cover_repair', { url })
          .then((repaired) => {
            if (localRecovery.current !== recovery) return
            recovery.status = 'done'
            const repairedSource = coverSource(repaired)
            setLoaded({
              identity,
              url,
              source: repairedSource
                ? `${repairedSource}?local-cover-repair=${Date.now()}`
                : undefined,
              cached: false
            })
          })
          .catch((cause) => {
            reportCaughtError('app/src/components/music/use-cover-source.ts', cause)
            if (localRecovery.current !== recovery) return
            recovery.status = 'done'
            setLoaded({ identity, url, source: undefined, cached: false })
          })
        return
      }
    }
    if (remote && isTauri() && current?.cached) {
      const recovery = localRecovery.current
      if (!recovery || recovery.identity !== identity || recovery.url !== url) return
      if (recovery.status === 'pending') return
      if (!recovery.status) {
        recovery.status = 'pending'
        setLoaded({ identity, url, source: undefined, cached: false, pending: true })
        void recoverOnlineCover(url, source)
          .then((repaired) => {
            if (localRecovery.current !== recovery) return
            recovery.status = 'done'
            setLoaded({
              identity,
              url,
              source: `${repaired}?runtime-cover-repair=${Date.now()}`,
              cached: true
            })
          })
          .catch((cause) => {
            reportCaughtError('music.online-cover.repair', cause)
            if (localRecovery.current !== recovery) return
            recovery.status = 'done'
            if (index + 1 < candidates.length) setAttempt({ identity, index: index + 1 })
            else setLoaded({ identity, url, source: undefined, cached: false })
          })
        return
      }
      coverCache.delete(requestKey('runtime_cover', { url }))
      void nativeCall('runtime_cover_invalidate', { url }).catch((cause) => {
        reportCaughtError('app/src/components/music/use-cover-source.ts', cause)
      })
    }
    if (index + 1 < candidates.length) setAttempt({ identity, index: index + 1 })
    else setLoaded({ identity, url, source: undefined, cached: false })
  }
  return {
    source,
    onError,
    skipAnimation: animation.current.cached,
    pending: visible && ((remote && isTauri() && !current) || !!current?.pending)
  }
}
