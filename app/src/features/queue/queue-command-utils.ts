import type { Track } from '@/lib/player'

export interface QueueMatch {
  track: Track
  index: number
}

export function filterQueueEntries(queue: readonly Track[], query: string): QueueMatch[] {
  const keyword = query.trim().toLocaleLowerCase()
  const matches: QueueMatch[] = []
  for (let index = 0; index < queue.length; index++) {
    const track = queue[index]
    if (
      !keyword ||
      [track.title, ...(track.aliases ?? []), track.artist, track.album].some((text) =>
        text.toLocaleLowerCase().includes(keyword)
      )
    ) {
      matches.push({ track, index })
    }
  }
  return matches
}

/**
 * Convert a pre-removal insertion slot into the post-removal target index
 * expected by `move_queue_track(from, to, key)`.
 */
export function computeReorderTargetIndex(from: number, insertSlot: number, total: number): number {
  if (total <= 1) return from
  const clampedSlot = Math.max(0, Math.min(insertSlot, total))
  const target = from < clampedSlot ? clampedSlot - 1 : clampedSlot
  return Math.max(0, Math.min(target, total - 1))
}

export function nextFocusedIndex(current: number, delta: number, count: number): number {
  if (count <= 0) return 0
  const base = current < 0 || current >= count ? 0 : current
  return (base + delta + count) % count
}

export function formatQueueDuration(queue: readonly Track[]): string {
  const totalSec = Math.floor(
    queue.reduce(
      (sum, track) => sum + (Number.isFinite(track.durationMs) ? track.durationMs : 0),
      0
    ) / 1000
  )
  const totalMinutes = Math.floor(totalSec / 60)
  if (totalMinutes >= 60) {
    const hours = Math.floor(totalMinutes / 60)
    const minutes = totalMinutes % 60
    return minutes > 0 ? `${hours} 小时 ${minutes} 分钟` : `${hours} 小时`
  }
  return totalMinutes > 0 ? `${totalMinutes} 分钟` : `${Math.max(0, totalSec)} 秒`
}
