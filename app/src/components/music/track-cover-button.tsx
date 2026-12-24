import { Play } from 'lucide-react'
import { Cover } from '@/components/music/cover'
import { cn } from '@/lib/utils'
import type { Track } from '@/lib/player'

export function TrackCoverButton({
  track,
  disabled,
  onClick,
  className,
  playClassName,
  coverSize
}: {
  track: Track
  disabled?: boolean
  onClick: () => void
  className: string
  playClassName: string
  coverSize?: number
}) {
  return (
    <button
      type="button"
      className={cn(
        className,
        'focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring'
      )}
      disabled={disabled}
      aria-label={`播放 ${track.title}`}
      onClick={onClick}
    >
      <Cover
        size="small"
        cover={track.cover}
        width={coverSize}
        height={coverSize}
        className="track-identity-cover"
      />
      <span className={playClassName}>
        <Play aria-hidden="true" />
      </span>
    </button>
  )
}
