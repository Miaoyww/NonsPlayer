import type { LyricLine } from '@applemusic-like-lyrics/core'

export interface MediaLyricLine {
  startTime: number
  endTime: number
  text: string
  translation: string
  romanization: string
}

export function mediaLyricLines(lines: LyricLine[]): MediaLyricLine[] {
  return lines
    .filter((line) => !line.isBG)
    .map((line) => ({
      startTime: Math.floor(line.startTime),
      endTime: Math.floor(line.endTime),
      text: line.words
        .map((word) => word.word)
        .join('')
        .trim(),
      translation: line.translatedLyric.trim(),
      romanization: line.romanLyric.trim()
    }))
    .filter((line) => line.text)
    .sort((a, b) => a.startTime - b.startTime)
}

/**
 * Returns the lyric text active at `positionMs` after applying `offsetMs` (with the same
 * zero-clamping as `offsetLyrics`). When `interludeGapMs` is positive, short pauses between
 * lines (or right after the last line) keep the previous line instead of flickering to empty.
 */
export function findLyricTextAt(
  lines: readonly Pick<MediaLyricLine, 'startTime' | 'endTime' | 'text'>[],
  positionMs: number,
  offsetMs = 0,
  interludeGapMs = 0
): string {
  if (!Number.isFinite(positionMs) || lines.length === 0) return ''
  let low = 0
  let high = lines.length - 1
  let index = -1
  while (low <= high) {
    const middle = (low + high) >> 1
    const line = lines[middle]
    const start = Math.max(0, line.startTime + offsetMs)
    if (start <= positionMs) {
      index = middle
      low = middle + 1
    } else {
      high = middle - 1
    }
  }
  if (index < 0) return ''
  const candidate = lines[index]
  const end = Math.max(0, candidate.endTime + offsetMs)
  if (positionMs < end) return candidate.text
  if (interludeGapMs > 0) {
    const next = lines[index + 1]
    if (next) {
      const nextStart = Math.max(0, next.startTime + offsetMs)
      if (nextStart - end < interludeGapMs) return candidate.text
    } else if (positionMs - end < interludeGapMs) {
      return candidate.text
    }
  }
  return ''
}
