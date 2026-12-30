import { LyricPlayer, type LyricPlayerRef } from '@applemusic-like-lyrics/react'
import type { LyricLine } from '@applemusic-like-lyrics/core'
import '@applemusic-like-lyrics/core/style.css'
import { ContextMenu } from '@base-ui/react/context-menu'
import { Copy } from 'lucide-react'
import { useCallback, useEffect, useMemo, useRef, useState, type CSSProperties } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { useMotionPolicy } from '@/motion'
import { useSongActions } from '@/components/music/song-actions'
import { isAndroid } from '@/lib/platform'
import { currentPosition, nativeCall, useProgress } from '@/lib/player'
import { useFontSettings } from '@/features/settings/appearance/use-font-settings'
import { lyricLineText, lyricsText } from './lyric-copy'
import { ManualLyricPlayer } from './manual-lyric-player'
import { useLyricsSettings } from './use-lyrics-settings'

export default function LyricRenderer({
  lines,
  offsetMs = 0,
  showTranslation = true,
  showPronunciation = true,
  onError,
  active = true,
  settling = false,
  retainWhenHidden = false
}: {
  lines: LyricLine[]
  offsetMs?: number
  showTranslation?: boolean
  showPronunciation?: boolean
  onError: (cause: unknown) => void
  active?: boolean
  settling?: boolean
  retainWhenHidden?: boolean
}) {
  const { fonts } = useFontSettings()
  const { autoBlur, fontWeight, fontScale } = useLyricsSettings()
  const songActions = useSongActions()
  const lyricFont = fonts.lyrics || fonts.app
  // AMLL consumes immutable lyric lines; retain the original auxiliary lyrics for restoring them.
  const displayedLines = useMemo(
    () =>
      showTranslation && showPronunciation
        ? lines
        : lines.map((line) => ({
            ...line,
            translatedLyric: showTranslation ? line.translatedLyric : '',
            romanLyric: showPronunciation ? line.romanLyric : '',
            words: showPronunciation
              ? line.words
              : line.words.map((word) => ({ ...word, romanWord: undefined, ruby: undefined }))
          })),
    [lines, showTranslation, showPronunciation]
  )
  const allLyricsText = useMemo(() => lyricsText(displayedLines), [displayedLines])
  const [menu, setMenu] = useState<{ x: number; y: number; text: string }>()
  const menuAnchor = useMemo(
    () => (menu ? { getBoundingClientRect: () => new DOMRect(menu.x, menu.y) } : undefined),
    [menu]
  )
  const [visible, setVisible] = useState(document.visibilityState !== 'hidden')
  const enabled = visible && active
  const progress = useProgress(enabled)
  const [renderer, setRenderer] = useState<LyricPlayerRef | null>(null)
  const retainRenderer = useCallback((value: LyricPlayerRef | null) => setRenderer(value), [])
  const [layoutVersion, setLayoutVersion] = useState(0)
  const { mode } = useMotionPolicy()
  const reduced = mode === 'off'
  const playing = progress.status === 'playing'
  const pausedPosition = playing ? 0 : progress.positionMs
  const lastFont = useRef<string | undefined>(undefined)
  const fontSignature = `${lyricFont}:${fontWeight}:${fontScale}`
  useEffect(() => {
    const player = renderer?.lyricPlayer
    if (!enabled || settling || !player || lastFont.current === fontSignature) return
    let disposed = false
    let frame = 0
    // Font metrics affect word masks as well as line positions, including while paused.
    void document.fonts.ready.then(() => {
      if (disposed) return
      frame = requestAnimationFrame(() => {
        player.rebuildLyricView()
        lastFont.current = fontSignature
        setLayoutVersion((version) => version + 1)
      })
    })
    return () => {
      disposed = true
      cancelAnimationFrame(frame)
    }
  }, [fontSignature, renderer, enabled, settling])
  useEffect(() => {
    const changed = () => setVisible(document.visibilityState !== 'hidden')
    document.addEventListener('visibilitychange', changed)
    return () => document.removeEventListener('visibilitychange', changed)
  }, [])
  useEffect(() => {
    if (!renderer?.wrapperEl || !enabled || settling) return
    const observer = new ResizeObserver(() => setLayoutVersion((version) => version + 1))
    observer.observe(renderer.wrapperEl)
    return () => observer.disconnect()
  }, [renderer, enabled, settling])
  useEffect(() => {
    const player = renderer?.lyricPlayer
    if (!enabled || !player) return
    if (settling) {
      // Position the lyric view once without running the continuous blur/spring loop during sheet slide-in.
      player.setCurrentTime(
        (playing ? currentPosition(performance.now()) : pausedPosition) - offsetMs
      )
      player.update(0)
      return
    }
    let frame = 0
    let previous = performance.now()
    const started = previous
    const tick = (now: number) => {
      player.setCurrentTime((playing ? currentPosition(now) : pausedPosition) - offsetMs)
      player.update(Math.min(50, now - previous))
      previous = now
      // Let initial/seek/resize layout settle even when entering a paused song.
      if (playing || now - started < 1000) frame = requestAnimationFrame(tick)
    }
    frame = requestAnimationFrame(tick)
    return () => cancelAnimationFrame(frame)
  }, [
    enabled,
    settling,
    playing,
    pausedPosition,
    offsetMs,
    renderer,
    displayedLines,
    layoutVersion,
    autoBlur,
    reduced
  ])
  // AMLL's automatic frame loop is disabled; only the visible lyric subtree
  // receives an interpolated clock. React does not render on every frame.
  return (
    <>
      {(retainWhenHidden || visible) && (
        <LyricPlayer
          ref={retainRenderer}
          className="lyric-renderer h-full w-full"
          style={
            {
              fontWeight,
              '--nons-lyrics-font-scale': String(fontScale)
            } as CSSProperties
          }
          lyricLines={displayedLines}
          lyricPlayer={ManualLyricPlayer}
          disabled
          playing={enabled && playing}
          currentTime={progress.positionMs - offsetMs}
          onLyricLineClick={(event) => {
            const manualPlayer = renderer?.lyricPlayer as ManualLyricPlayer | undefined
            manualPlayer?.releaseManualScroll?.()
            if (!isTauri()) return
            void nativeCall('player_seek', {
              positionMs: Math.max(0, event.line.getLine().startTime + offsetMs)
            }).catch(onError)
          }}
          onLyricLineContextMenu={(event) => {
            event.preventDefault()
            if (isAndroid()) return
            const text = lyricLineText(event.line.getLine())
            if (text) setMenu({ x: event.clientX, y: event.clientY, text })
          }}
          enableBlur={autoBlur && !reduced}
          enableScale={!reduced}
          enableSpring={!reduced}
          alignPosition={0.4}
        />
      )}
      {menu && (
        <ContextMenu.Root
          open
          disabled={isAndroid()}
          onOpenChange={(open) => {
            if (!open) setMenu(undefined)
          }}
        >
          <ContextMenu.Portal>
            <ContextMenu.Positioner anchor={menuAnchor} className="z-[70]" sideOffset={4}>
              <ContextMenu.Popup className="song-context-menu" aria-label="歌词菜单">
                <ContextMenu.Item onClick={() => songActions.copy(menu.text)}>
                  <Copy aria-hidden="true" />
                  复制此句歌词
                </ContextMenu.Item>
                <ContextMenu.Item
                  disabled={!allLyricsText}
                  onClick={() => songActions.copy(allLyricsText)}
                >
                  <Copy aria-hidden="true" />
                  复制全部歌词
                </ContextMenu.Item>
              </ContextMenu.Popup>
            </ContextMenu.Positioner>
          </ContextMenu.Portal>
        </ContextMenu.Root>
      )}
    </>
  )
}
