import { useCallback, useEffect, useRef, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { RotateCcw } from 'lucide-react'
import { AudioLines } from '@/components/animate-ui/icons/audio-lines'
import { ErrorNotice } from '@/components/error-notice'
import { ActionButton } from '@/components/music/action-button'
import { MusicPage, MusicPageHeader } from '@/components/music/music-page'
import { TrackList } from '@/components/music/track-list'
import { musicClient } from '@/features/music/client'
import type { MusicTrack } from '@/features/music/types'
import { reportCaughtError } from '@/lib/diagnostics'
import { errorText, nativeCall, usePlayer, type Track } from '@/lib/player'
import { isAndroid } from '@/lib/platform'

type Phase =
  | 'checking'
  | 'capturing'
  | 'fingerprinting'
  | 'matching'
  | 'done'
  | 'error'
  | 'idle'
  | 'unsupported'

interface RecognitionGroup {
  source: string
  displayName: string
  tracks: MusicTrack[]
}

interface RecognitionResult {
  groups: RecognitionGroup[]
}

interface RecognitionTick {
  phase: 'capturing' | 'fingerprinting' | 'matching'
  level?: number
}

const phaseText = {
  capturing: '正在监听系统声音',
  fingerprinting: '正在识别',
  matching: '正在匹配歌曲'
} as const

const busy = (phase: Phase) =>
  phase === 'capturing' || phase === 'fingerprinting' || phase === 'matching'

export default function RecognitionPage({ onError }: { onError: (cause: unknown) => void }) {
  const [phase, setPhase] = useState<Phase>('checking')
  const [error, setError] = useState<string | null>(null)
  const [tracks, setTracks] = useState<Track[]>([])
  const [sources, setSources] = useState<ReadonlyMap<string, string>>(() => new Map())
  const generation = useRef(0)
  const running = useRef(false)
  const player = usePlayer('index', 'queue')

  useEffect(() => {
    if (!isTauri()) return
    let alive = true
    let unlisten: UnlistenFn | null = null
    void listen<RecognitionTick>('recognition-event', ({ payload }) => {
      if (!alive || !running.current || payload.phase === undefined) return
      setPhase(payload.phase)
    }).then((fn) => {
      if (alive) unlisten = fn
      else fn()
    })
    return () => {
      alive = false
      unlisten?.()
    }
  }, [])

  const start = useCallback(async () => {
    if (!isTauri() || running.current) return
    const mine = ++generation.current
    running.current = true
    setPhase('capturing')
    setError(null)
    setTracks([])
    setSources(new Map())
    try {
      const result = await nativeCall<RecognitionResult>('recognize_start')
      if (mine !== generation.current) return
      const nextTracks: Track[] = []
      const nextSources = new Map<string, string>()
      for (const group of result.groups) {
        const converted = await musicClient.queueTracks(group.source, group.tracks)
        if (mine !== generation.current) return
        for (const track of converted) {
          nextTracks.push(track)
          nextSources.set(track.key, group.displayName)
        }
      }
      setTracks(nextTracks)
      setSources(nextSources)
      setPhase('done')
    } catch (cause) {
      if (mine !== generation.current) return
      const message = errorText(cause)
      if (message.includes('取消')) {
        setPhase('idle')
        return
      }
      setError(message)
      setPhase('error')
    } finally {
      if (mine === generation.current) running.current = false
    }
  }, [])

  useEffect(() => {
    if (!isTauri()) {
      setPhase('unsupported')
      return
    }
    let alive = true
    void nativeCall<boolean>('recognize_supported')
      .then((supported) => {
        if (!alive) return
        if (!supported) {
          setPhase('unsupported')
          return
        }
        void start()
      })
      .catch((cause) => {
        if (!alive) return
        reportCaughtError('app/src/features/recognition/recognition-page.tsx', cause)
        setError(errorText(cause))
        setPhase('error')
      })
    return () => {
      alive = false
      generation.current += 1
      running.current = false
      if (isTauri()) {
        void nativeCall('recognize_cancel').catch((cause) => {
          reportCaughtError('app/src/features/recognition/recognition-page.tsx', cause)
        })
      }
    }
  }, [start])

  const cancel = useCallback(() => {
    generation.current += 1
    running.current = false
    setPhase('idle')
    void nativeCall('recognize_cancel').catch((cause) => {
      reportCaughtError('app/src/features/recognition/recognition-page.tsx', cause)
    })
  }, [])

  const play = useCallback(
    (index: number, values: Track[]) => {
      const start = Math.max(0, index - 999)
      void nativeCall('play_queue', {
        keys: values.slice(start, start + 1000).map((track) => track.key),
        index: index - start
      }).catch(onError)
    },
    [onError]
  )

  return (
    <MusicPage className="recognition-page" aria-label="听歌识曲">
      {!isAndroid() && <MusicPageHeader title="听歌识曲" />}
      {phase === 'checking' ? null : phase === 'unsupported' ? (
        <p className="text-sm text-muted-foreground">当前系统不支持听歌识曲</p>
      ) : busy(phase) ? (
        <div className="flex flex-col items-center gap-4 py-12">
          <AudioLines animate size={32} className="text-primary" aria-hidden="true" />
          <p role="status" className="text-sm text-muted-foreground">
            {phaseText[phase]}
          </p>
          <ActionButton variant="secondary" onClick={cancel}>
            取消
          </ActionButton>
        </div>
      ) : (
        <>
          <div className="mb-4 flex items-center gap-2">
            <ActionButton variant="secondary" onClick={() => void start()}>
              <RotateCcw aria-hidden="true" />
              重试
            </ActionButton>
          </div>
          {phase === 'error' && <ErrorNotice error={error} />}
          {phase === 'done' &&
            (tracks.length ? (
              <TrackList
                doubleClickMode="primary"
                showHeader={false}
                fitContainer
                tracks={tracks}
                busy={false}
                showLikes={false}
                searchable={false}
                sortable={false}
                currentKey={player.index === null ? undefined : player.queue[player.index]?.key}
                getRowKey={(track) => track.key}
                renderSource={(track) => (
                  <span className="text-xs text-muted-foreground">
                    {sources.get(track.key) ?? ''}
                  </span>
                )}
                onPlay={play}
              />
            ) : (
              <p className="text-sm text-muted-foreground">没有找到可播放的匹配结果</p>
            ))}
        </>
      )}
    </MusicPage>
  )
}
