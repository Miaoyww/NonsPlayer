import { MorphingText } from '@animate-ui/react/primitives/texts/morphing'
import type { LyricLine } from '@applemusic-like-lyrics/core'
import { motion } from 'motion/react'
import { useMotionPolicy } from '@/motion'
import { useMemo } from 'react'
import { lyricText } from '@/features/desktop-lyrics/lyric-display'
import { currentPosition, useProgress } from '@/lib/player'
import { findLyricLine } from './mv-lyric-line'

export function MvLyricCard({
  lines,
  offsetMs = 0,
  showTranslation
}: {
  lines: LyricLine[]
  offsetMs?: number
  showTranslation: boolean
}) {
  const progress = useProgress()
  const { mode: motionMode, speedScale } = useMotionPolicy()
  const reduced = motionMode === 'off'
  const position =
    (progress.status === 'playing' ? currentPosition() : progress.positionMs) - offsetMs
  const line = useMemo(() => findLyricLine(lines, position), [lines, position])
  if (!line) return null
  const translation = showTranslation ? line.translatedLyric.trim() : ''
  return (
    <div className="mv-lyric-overlay">
      <div className="mv-lyric-card" role="status" aria-live="polite">
        <motion.div
          className="mv-lyric-card-surface"
          aria-hidden="true"
          layout={reduced ? false : 'size'}
          transition={{ layout: { duration: reduced ? 0 : 0.28 * speedScale, ease: [0.22, 1, 0.36, 1] } }}
        />
        <MorphingText className="mv-lyric-original" text={lyricText(line)} />
        {translation && <MorphingText className="mv-lyric-auxiliary" text={translation} />}
      </div>
    </div>
  )
}
