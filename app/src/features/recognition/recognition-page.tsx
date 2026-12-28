import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { motion } from 'motion/react'
import { ChevronLeft, ChevronRight, Disc3, Play, RotateCcw } from 'lucide-react'
import { cn } from 'cn'
import { AudioLines } from '@/components/animate-ui/icons/audio-lines'
import { ErrorNotice } from '@/components/error-notice'
import { ActionButton } from '@/components/music/action-button'
import { Cover } from '@/components/music/cover'
import { MusicPage, MusicPageHeader } from '@/components/music/music-page'
import { Card, CardContent } from '@/components/ui/card'
import { musicClient } from '@/features/music/client'
import type { CoverInput, MusicTrack } from '@/features/music/types'
import { MOTION_EASE, useMotionPolicy } from '@/motion'
import { reportCaughtError } from '@/lib/diagnostics'
import { errorText, nativeCall, type Track } from '@/lib/player'
import { isAndroid } from '@/lib/platform'
import { useMediaQuery } from '@/lib/use-media-query'

type Phase =
  | 'checking'
  | 'capturing'
  | 'fingerprinting'
  | 'matching'
  | 'done'
  | 'error'
  | 'idle'
  | 'unsupported'

interface RecognizedMetadata {
  title: string
  artist: string
  album: string
  cover?: string
}

interface RecognitionGroup {
  source: string
  displayName: string
  tracks: MusicTrack[]
}

interface RecognitionResult {
  recognized: RecognizedMetadata
  groups: RecognitionGroup[]
}

interface RecognitionTick {
  phase: 'capturing' | 'fingerprinting' | 'matching'
  level?: number
}

interface RecognitionCardItem {
  key: string
  track: Track
  platform: string
}

const phaseText = {
  capturing: '正在监听系统声音',
  fingerprinting: '正在识别',
  matching: '正在匹配歌曲'
} as const

const busy = (phase: Phase) =>
  phase === 'capturing' || phase === 'fingerprinting' || phase === 'matching'

function RecognitionCard({
  cover,
  title,
  artist,
  platform,
  onPlay,
  tabbable = true
}: {
  cover?: CoverInput
  title: string
  artist: string
  platform?: string
  onPlay?: () => void
  tabbable?: boolean
}) {
  const compact = useMediaQuery('(max-width: 700px)')
  return (
    <Card
      size="sm"
      className={cn(
        'max-w-full',
        compact ? 'w-[min(36vh,78vw,468px)]' : 'w-[clamp(140px,min(36vh,30vw),468px)]'
      )}
    >
      <CardContent className="flex flex-col gap-3">
        <Cover
          cover={cover}
          loading="eager"
          priority="high"
          size="exlarge"
          className="aspect-square w-full rounded-xl"
        />
        <div className="min-w-0">
          <h2 className="truncate text-base font-semibold">{title}</h2>
          <p className="truncate text-sm text-muted-foreground">{artist}</p>
        </div>
        {(platform || onPlay) && (
          <div className="flex min-h-9 items-center justify-between gap-2">
            <span className="flex min-w-0 items-center gap-1.5 text-xs text-muted-foreground">
              {platform && (
                <>
                  <Disc3 aria-hidden="true" className="size-3.5 shrink-0" />
                  <span className="truncate">{platform}</span>
                </>
              )}
            </span>
            {onPlay && (
              <ActionButton
                size="icon"
                variant="secondary"
                aria-label="播放识别结果"
                title="播放"
                tabIndex={tabbable ? undefined : -1}
                onClick={onPlay}
              >
                <Play aria-hidden="true" />
              </ActionButton>
            )}
          </div>
        )}
      </CardContent>
    </Card>
  )
}

/**
 * 手动切换的识别结果卡片：当前卡片居中，右侧是下一张，左侧是上一张（首张左侧直接是最后一张）。
 * 只响应手动点击/箭头切换，不自动轮播。
 */
function RecognitionCards({
  cards,
  onPlay
}: {
  cards: RecognitionCardItem[]
  onPlay: (tracks: Track[], index: number) => void
}) {
  const { mode, tokens } = useMotionPolicy()
  const compact = useMediaQuery('(max-width: 700px)')
  const [index, setIndex] = useState(0)
  const count = cards.length
  const active = count > 0 ? ((index % count) + count) % count : 0
  const tracks = useMemo(() => cards.map((card) => card.track), [cards])

  useEffect(() => {
    setIndex(0)
  }, [cards])

  const step = (delta: number) => {
    if (count < 2) return
    setIndex((current) => ((((current % count) + count) % count) + delta + count) % count)
  }
  const deltaOf = (position: number) => {
    const delta = (position - active + count) % count
    return delta > count / 2 ? delta - count : delta
  }
  const transition =
    mode === 'off' ? { duration: 0 } : { duration: tokens.baseMs / 1000, ease: MOTION_EASE.push }
  const swipe = compact && count > 1

  return (
    <div className="flex w-full flex-col items-center gap-4">
      <div className="w-full overflow-hidden">
        <motion.div
          className="relative grid w-full place-items-center py-2"
          role="group"
          aria-label="识别结果"
          drag={swipe ? 'x' : false}
          dragConstraints={{ left: 0, right: 0 }}
          dragElastic={0.5}
          onDragEnd={(_, info) => {
            if (info.offset.x <= -60 || info.velocity.x <= -400) step(1)
            else if (info.offset.x >= 60 || info.velocity.x >= 400) step(-1)
          }}
        >
          {cards.map((card, position) => {
            const delta = deltaOf(position)
            const current = delta === 0
            const visible = compact ? current : Math.abs(delta) <= 1
            return (
              <motion.div
                key={card.key}
                className={`col-start-1 row-start-1 ${current || compact ? '' : 'cursor-pointer'}`}
                style={{ zIndex: visible ? (current ? 2 : 1) : 0 }}
                initial={false}
                animate={{
                  x: `${delta * 62}%`,
                  scale: current ? 1 : 0.82,
                  opacity: visible ? (current ? 1 : 0.55) : 0
                }}
                transition={transition}
                aria-hidden={!current}
                onClick={current || compact ? undefined : () => setIndex(position)}
              >
                <RecognitionCard
                  cover={card.track.cover}
                  title={card.track.title}
                  artist={card.track.artist}
                  platform={card.platform}
                  tabbable={current}
                  onPlay={() => onPlay(tracks, position)}
                />
              </motion.div>
            )
          })}
        </motion.div>
      </div>
      {count > 1 && (
        <div className="flex items-center gap-1">
          <ActionButton size="icon-sm" variant="ghost" aria-label="上一张" onClick={() => step(-1)}>
            <ChevronLeft aria-hidden="true" />
          </ActionButton>
          <span className="min-w-10 text-center text-xs tabular-nums text-muted-foreground">
            {active + 1} / {count}
          </span>
          <ActionButton size="icon-sm" variant="ghost" aria-label="下一张" onClick={() => step(1)}>
            <ChevronRight aria-hidden="true" />
          </ActionButton>
        </div>
      )}
    </div>
  )
}

export default function RecognitionPage({ onError }: { onError: (cause: unknown) => void }) {
  const [phase, setPhase] = useState<Phase>('checking')
  const [error, setError] = useState<string | null>(null)
  const [recognized, setRecognized] = useState<RecognizedMetadata | null>(null)
  const [cards, setCards] = useState<RecognitionCardItem[]>([])
  const generation = useRef(0)
  const running = useRef(false)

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
    setRecognized(null)
    setCards([])
    try {
      const result = await nativeCall<RecognitionResult>('recognize_start')
      if (mine !== generation.current) return
      const nextCards: RecognitionCardItem[] = []
      for (const group of result.groups) {
        const converted = await musicClient.queueTracks(group.source, group.tracks)
        if (mine !== generation.current) return
        for (const track of converted) {
          nextCards.push({ key: track.key, track, platform: group.displayName })
        }
      }
      setRecognized(result.recognized)
      setCards(nextCards)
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
    (tracks: Track[], index: number) => {
      const start = Math.max(0, index - 999)
      void nativeCall('play_queue', {
        keys: tracks.slice(start, start + 1000).map((track) => track.key),
        index: index - start,
        origin: { kind: 'other' }
      }).catch(onError)
    },
    [onError]
  )

  const retry = (
    <ActionButton variant="secondary" onClick={() => void start()}>
      <RotateCcw aria-hidden="true" />
      重试
    </ActionButton>
  )
  const idle = (
    <div className="flex flex-col items-center gap-4 py-16">
      <AudioLines size={40} className="text-primary" aria-hidden="true" />
      <p className="text-sm text-muted-foreground">识别设备内的歌曲</p>
      {phase === 'error' && <ErrorNotice error={error} />}
      <ActionButton variant="secondary" onClick={() => void start()}>
        开始
      </ActionButton>
    </div>
  )

  return (
    <MusicPage className="recognition-page flex flex-col" aria-label="听歌识曲">
      {!isAndroid() && (
        <MusicPageHeader title="听歌识曲" action={phase === 'done' ? retry : undefined} />
      )}
      <div className="mx-auto my-auto flex w-full max-w-2xl flex-col items-center gap-6">
        {phase === 'unsupported' ? (
          <p className="py-12 text-sm text-muted-foreground">当前系统不支持听歌识曲</p>
        ) : busy(phase) ? (
          <div className="flex flex-col items-center gap-4 py-16">
            <AudioLines animate size={40} className="text-primary" aria-hidden="true" />
            <p role="status" className="text-sm text-muted-foreground">
              {phaseText[phase]}
            </p>
            <ActionButton variant="secondary" onClick={cancel}>
              取消
            </ActionButton>
          </div>
        ) : phase === 'done' ? (
          <>
            {cards.length ? (
              <RecognitionCards cards={cards} onPlay={play} />
            ) : (
              <div className="flex flex-col items-center gap-4">
                {recognized && (
                  <RecognitionCard
                    cover={recognized.cover}
                    title={recognized.title}
                    artist={recognized.artist}
                  />
                )}
                <p className="text-sm text-muted-foreground">没有找到可播放的匹配结果</p>
              </div>
            )}
            {isAndroid() && retry}
          </>
        ) : (
          idle
        )}
      </div>
    </MusicPage>
  )
}
