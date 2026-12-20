import { reportCaughtError } from '@/lib/diagnostics'
import type { Track } from '@/lib/player'
import { useCallback, useEffect, useMemo, useRef, useState } from 'react'

interface TrackPage {
  items: Track[]
  more: boolean
}

export function usePlaylistLocate({
  tracks,
  more,
  busy,
  currentKey,
  loadMore,
  contains,
  onError,
  onNotice
}: {
  tracks: Track[]
  more: boolean
  busy: boolean
  currentKey?: string
  loadMore: () => Promise<TrackPage | undefined>
  contains?: () => Promise<boolean>
  onError: (cause: unknown) => void
  onNotice?: (message: string) => void
}) {
  const [missingKey, setMissingKey] = useState<string>()
  const [membership, setMembership] = useState<{ key: string; included: boolean }>()
  const [locating, setLocating] = useState(false)
  const [locateRequest, setLocateRequest] = useState<number>()
  const currentKeyRef = useRef(currentKey)
  currentKeyRef.current = currentKey
  const loaded = useMemo(
    () => currentKey !== undefined && tracks.some((track) => track.key === currentKey),
    [currentKey, tracks]
  )
  useEffect(() => {
    setMissingKey(undefined)
    setMembership(undefined)
  }, [contains, currentKey])
  useEffect(() => {
    if (
      currentKey === undefined ||
      !contains ||
      loaded ||
      !more ||
      tracks.length === 0 ||
      membership?.key === currentKey
    )
      return
    let disposed = false
    void contains()
      .then((included) => {
        if (!disposed && currentKeyRef.current === currentKey)
          setMembership({ key: currentKey, included })
      })
      .catch((cause) => {
        reportCaughtError('app/src/features/library/playlist/use-playlist-locate.ts', cause)

        if (!disposed && currentKeyRef.current === currentKey)
          setMembership({ key: currentKey, included: false })
      })
    return () => {
      disposed = true
    }
  }, [contains, currentKey, loaded, membership?.key, more, tracks.length])
  const visible =
    currentKey !== undefined &&
    (loaded ||
      (more &&
        tracks.length > 0 &&
        missingKey !== currentKey &&
        membership?.key === currentKey &&
        membership.included))
  const onLocate = useCallback(async () => {
    if (!currentKey || locating) return
    if (loaded) {
      setLocateRequest((value) => (value ?? 0) + 1)
      return
    }
    setLocating(true)
    let items = tracks
    let hasMore = more
    try {
      while (hasMore) {
        const page = await loadMore()
        if (currentKeyRef.current !== currentKey) return
        if (!page) {
          onNotice?.(busy ? '歌单仍在加载，请稍后重试。' : '读取歌单失败，暂时无法定位当前歌曲。')
          return
        }
        items = [...items, ...page.items]
        hasMore = page.more
        if (items.some((track) => track.key === currentKey)) {
          setLocateRequest((value) => (value ?? 0) + 1)
          return
        }
      }
      setMissingKey(currentKey)
      setMembership({ key: currentKey, included: false })
      onNotice?.('当前播放歌曲不在这个歌单中。')
    } catch (cause) {
      reportCaughtError('app/src/features/library/playlist/use-playlist-locate.ts', cause)
      onError(cause)
    } finally {
      setLocating(false)
    }
  }, [busy, currentKey, loaded, locating, loadMore, more, onError, onNotice, tracks])

  return { visible, locating, onLocate, locateRequest }
}
