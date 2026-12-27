import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { listen } from '@tauri-apps/api/event'
import { isTauri } from '@tauri-apps/api/core'
import type { LyricLine } from '@applemusic-like-lyrics/core'
import { reportCaughtError } from '@/lib/diagnostics'
import { ipc, type ParsedLyrics } from '@/lib/ipc'
import { useLocalPreferences } from '@/features/local/use-local-preferences'
import { errorText, getPlayer, nativeCall, usePlayer, type Lyrics, type Track } from '@/lib/player'
import {
  getLyricSources,
  useLyricSources,
  type LyricSources
} from '@/features/lyrics/use-lyric-sources'
import {
  loadParsedLyrics,
  lyricTrackVersion,
  parsedLyricsToLines
} from '@/features/lyrics/load-lyrics'
import { requestCache, RUNTIME_TTL } from '@/lib/runtime-cache'
import { automaticLyrics, type LyricCorrection } from './correction'
import { useLyricsSettings } from './use-lyrics-settings'

const EMPTY_LYRIC_LINES: LyricLine[] = []

function isCurrentPlayback(key: string, revision: number, version: string) {
  const active = getPlayer()
  return (
    active.revision === revision &&
    active.index !== null &&
    active.queue[active.index]?.key === key &&
    lyricTrackVersion(active.queue[active.index]) === version
  )
}

export function useLyricsPlayback(isPresent: boolean) {
  const openRef = useRef(isPresent)
  openRef.current = isPresent

  const state = usePlayer(
    'actualQuality',
    'playbackMode',
    'error',
    'index',
    'mediaError',
    'queue',
    'revision',
    'status'
  )
  const track = state.index !== null ? state.queue[state.index] : undefined
  const trackVersion = useMemo(() => lyricTrackVersion(track), [track])
  const aliasText = track
    ? [...new Set(track.aliases?.map((alias) => alias.trim()) ?? [])]
        .filter((alias) => alias && alias !== track.title)
        .join(' / ')
    : ''
  const { sources } = useLyricSources()
  const { lyricsOffsetMs } = useLyricsSettings()
  const { options: localPreferences } = useLocalPreferences()

  const [display, setDisplay] = useState<{
    key: string
    revision: number
    lines: LyricLine[]
    offsetMs: number
    format?: Lyrics['format']
    selection: LyricSources
    version: string
    preferences: typeof localPreferences
  }>()
  const currentDisplay =
    display?.key === track?.key &&
    display?.revision === state.revision &&
    display?.selection === sources &&
    display?.version === trackVersion &&
    display?.preferences === localPreferences
      ? display
      : undefined
  const staleDisplay = !!display && !currentDisplay
  const lines = currentDisplay?.lines ?? EMPTY_LYRIC_LINES
  const offsetMs = lyricsOffsetMs + (currentDisplay?.offsetMs ?? 0)
  const staleOffsetMs = lyricsOffsetMs + (display?.offsetMs ?? 0)
  const [offsetSaving, setOffsetSaving] = useState(false)
  const offsetBusy = useRef(false)
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState<string>()

  const hasTranslation = lines.some((line) => !!line.translatedLyric.trim())
  const hasPronunciation = lines.some(
    (line) =>
      !!line.romanLyric.trim() ||
      line.words.some((word) => !!word.romanWord?.trim() || !!word.ruby?.length)
  )

  const generation = useRef(0)
  const appliedSource = useRef<string | undefined>(undefined)
  const correction = useRef<LyricCorrection>(automaticLyrics)
  const offsetRevision = useRef(0)
  const reusable = useRef<
    | {
        version: string
        revision: number
        sources: LyricSources
        preferences: typeof localPreferences
        local: boolean
        cacheRevision: number
        updatedAt: number
      }
    | undefined
  >(undefined)

  const applyParsed = useCallback(
    (value: ParsedLyrics | null, key: string, revision: number) => {
      const parsed = parsedLyricsToLines(value)
      appliedSource.current = value?.source
      reusable.current = value
        ? {
            version: trackVersion,
            revision,
            sources,
            preferences: localPreferences,
            local: value.source === 'local',
            cacheRevision: requestCache.revision,
            updatedAt: Date.now()
          }
        : undefined
      setDisplay({
        key,
        revision,
        selection: sources,
        version: trackVersion,
        preferences: localPreferences,
        lines: parsed,
        offsetMs: correction.current.offsetMs ?? 0,
        format: value?.format as Lyrics['format'] | undefined
      })
    },
    [sources, trackVersion, localPreferences]
  )

  const requestLyrics = useCallback(
    async (refresh = false, reuse = false) => {
      if (!openRef.current) return
      if (getLyricSources() !== sources) return
      if (track && !isCurrentPlayback(track.key, state.revision, trackVersion)) return
      const previous = reusable.current
      if (
        reuse &&
        !refresh &&
        previous &&
        !(track?.source.kind === 'local' && sources.localSource === 'local') &&
        previous.version === trackVersion &&
        previous.revision === state.revision &&
        previous.sources === sources &&
        previous.preferences === localPreferences &&
        !previous.local &&
        previous.cacheRevision === requestCache.revision &&
        Date.now() - previous.updatedAt < RUNTIME_TTL
      ) {
        setLoading(false)
        return
      }
      const serial = ++generation.current
      reusable.current = undefined
      appliedSource.current = undefined
      setError(undefined)
      setLoading(false)
      if (!track || !isTauri()) return
      setLoading(true)
      // Native playback can switch before React's passive-effect cleanup runs.
      const isCurrent = () =>
        generation.current === serial &&
        openRef.current &&
        getLyricSources() === sources &&
        isCurrentPlayback(track.key, state.revision, trackVersion)
      try {
        const readingOffsetRevision = offsetRevision.current
        const selected = await nativeCall<LyricCorrection>('lyric_correction', { key: track.key })
        if (!isCurrent()) return
        correction.current = {
          ...selected,
          offsetMs:
            readingOffsetRevision === offsetRevision.current
              ? selected.offsetMs
              : correction.current.offsetMs
        }
        const value = await loadParsedLyrics(
          track,
          refresh || !!selected.localTtml,
          sources,
          isCurrent,
          !!(selected.candidate || selected.localTtml || selected.source),
          selected.source
        )
        if (!isCurrent()) return
        if (!value && (selected.candidate || selected.localTtml || selected.source))
          throw new Error('已选歌词版本暂不可用，请刷新重试或在歌词来源中恢复自动匹配。')
        applyParsed(value, track.key, state.revision)
      } catch (cause) {
        reportCaughtError('app/src/features/lyrics/use-lyrics-playback.ts', cause)
        if (isCurrent()) {
          const message = errorText(cause)
          const isBackgroundNetwork =
            !refresh &&
            (message === '音乐请求失败，请检查网络后重试' ||
              message === '音乐请求超时，请重试' ||
              message === '音乐来源繁忙，请稍后重试')
          if (!isBackgroundNetwork) setError(message)
        }
      } finally {
        if (isCurrent()) setLoading(false)
      }
    },
    [trackVersion, state.revision, applyParsed, sources, localPreferences]
  )

  useEffect(() => {
    if (isPresent) void requestLyrics(false, true)
    return () => {
      generation.current++
    }
  }, [requestLyrics, isPresent])

  useEffect(() => {
    if (!isTauri() || !track) return
    let disposed = false
    let stop: (() => void) | undefined
    void listen<{ key: string; lyrics: Lyrics; track?: Track }>('lyrics-updated', ({ payload }) => {
      if (
        !disposed &&
        openRef.current &&
        !correction.current.candidate &&
        (!correction.current.source || payload.lyrics.source === correction.current.source) &&
        getLyricSources() === sources &&
        !(
          track.source.kind === 'local' &&
          sources.localSource === 'local' &&
          !correction.current.source
        ) &&
        payload.lyrics.source !== 'local' &&
        isCurrentPlayback(track.key, state.revision, trackVersion) &&
        appliedSource.current === payload.lyrics.source &&
        payload.key === track.key &&
        (!payload.track || lyricTrackVersion(payload.track) === trackVersion) &&
        (payload.lyrics.source !== 'amll' || sources.amll) &&
        (payload.lyrics.source !== 'qq' || sources.qq || correction.current.source === 'qq')
      ) {
        void ipc
          .trackParsedLyrics(
            track.key,
            false,
            !!correction.current.source || !sources.amll,
            correction.current.source ? correction.current.source !== 'qq' : !sources.qq,
            false,
            correction.current.source === 'qq'
          )
          .then((parsed) => {
            if (
              !disposed &&
              openRef.current &&
              parsed &&
              isCurrentPlayback(track.key, state.revision, trackVersion)
            )
              applyParsed(parsed, track.key, state.revision)
          })
          .catch((cause) => {
            reportCaughtError('app/src/features/lyrics/use-lyrics-playback.ts', cause)
            /* Retain the last usable lyrics. */
          })
      }
    })
      .then((unlisten) => {
        if (disposed) unlisten()
        else stop = unlisten
      })
      .catch((cause) => {
        reportCaughtError('app/src/features/lyrics/use-lyrics-playback.ts', cause)
        if (!disposed && isCurrentPlayback(track.key, state.revision, trackVersion))
          setError(errorText(cause))
      })
    return () => {
      disposed = true
      stop?.()
    }
  }, [trackVersion, state.revision, applyParsed, sources, localPreferences])

  useEffect(() => {
    if (!isTauri()) return
    let disposed = false
    let stop: (() => void) | undefined
    void listen<string>('lyric-correction-changed', ({ payload }) => {
      if (!disposed && payload === track?.key) {
        reusable.current = undefined
        void requestLyrics()
      }
    })
      .then((cleanup) => {
        if (disposed) cleanup()
        else stop = cleanup
      })
      .catch((cause) => {
        reportCaughtError('lyrics.correction.listen', cause)
        if (!disposed) setError(errorText(cause))
      })
    return () => {
      disposed = true
      stop?.()
    }
  }, [requestLyrics, track?.key])

  useEffect(() => {
    if (!isTauri() || !track) return
    let disposed = false
    let stop: (() => void) | undefined
    void listen<{ key: string; offsetMs: number }>('lyric-offset-changed', ({ payload }) => {
      if (
        disposed ||
        payload.key !== track.key ||
        !isCurrentPlayback(track.key, state.revision, trackVersion)
      )
        return
      offsetRevision.current++
      correction.current = { ...correction.current, offsetMs: payload.offsetMs }
      setDisplay((previous) =>
        previous?.key === track.key &&
        previous.revision === state.revision &&
        previous.offsetMs !== payload.offsetMs
          ? { ...previous, offsetMs: payload.offsetMs }
          : previous
      )
    })
      .then((cleanup) => {
        if (disposed) cleanup()
        else stop = cleanup
      })
      .catch((cause) => {
        reportCaughtError('lyrics.offset.listen', cause)
        if (!disposed) setError(errorText(cause))
      })
    return () => {
      disposed = true
      stop?.()
    }
  }, [trackVersion, state.revision])

  const saveOffset = useCallback(
    async (nextOffsetMs: number) => {
      if (
        !track ||
        !currentDisplay ||
        nextOffsetMs === currentDisplay.offsetMs ||
        offsetBusy.current ||
        !isCurrentPlayback(track.key, state.revision, trackVersion)
      )
        return
      offsetBusy.current = true
      setOffsetSaving(true)
      try {
        await nativeCall('set_lyric_offset', { key: track.key, offsetMs: nextOffsetMs })
        if (!isCurrentPlayback(track.key, state.revision, trackVersion)) return
        offsetRevision.current++
        correction.current = { ...correction.current, offsetMs: nextOffsetMs }
        setDisplay((previous) =>
          previous?.key === track.key &&
          previous.revision === state.revision &&
          previous.offsetMs !== nextOffsetMs
            ? { ...previous, offsetMs: nextOffsetMs }
            : previous
        )
        setError(undefined)
      } catch (cause) {
        reportCaughtError('lyrics.offset.save', cause)
        if (isCurrentPlayback(track.key, state.revision, trackVersion)) setError(errorText(cause))
      } finally {
        offsetBusy.current = false
        setOffsetSaving(false)
      }
    },
    [currentDisplay, state.revision, track, trackVersion]
  )

  return {
    state,
    track,
    aliasText,
    currentDisplay,
    staleDisplay,
    lines,
    emptyLines: EMPTY_LYRIC_LINES,
    offsetMs,
    staleOffsetMs,
    offsetSaving,
    loading,
    error,
    setError,
    hasTranslation,
    hasPronunciation,
    requestLyrics,
    saveOffset
  }
}
