import type { ComponentProps, ReactNode } from 'react'
import { Play } from 'lucide-react'
import { ActionButton } from '@/components/music/action-button'
import { cn } from '@/lib/utils'

interface LibraryCoverCardProps {
  cover: ReactNode
  title: string
  openLabel: string
  onOpen: () => void
  busy?: boolean
  onPlay?: () => void
  playLabel?: string
  playTitle?: string
  round?: boolean
  className?: string
  titleClassName?: string
  media?: ReactNode
  menu?: ReactNode
  subtitle?: ReactNode
  children?: ReactNode
}

export function LibraryCoverCard({
  cover,
  title,
  openLabel,
  onOpen,
  busy = false,
  onPlay,
  playLabel,
  playTitle,
  round = false,
  className,
  titleClassName,
  media,
  menu,
  subtitle,
  children,
  ...props
}: LibraryCoverCardProps & Omit<ComponentProps<'article'>, keyof LibraryCoverCardProps>) {
  return (
    <article className={cn('library-cover-card', className)} {...props}>
      <div className="library-cover-art" data-round={round ? 'true' : undefined}>
        <button
          type="button"
          className="library-cover-open"
          onClick={onOpen}
          aria-label={openLabel}
        >
          {cover}
        </button>
        {media}
        {onPlay && (
          <ActionButton
            size="icon-lg"
            className="library-cover-play"
            disabled={busy}
            aria-label={playLabel}
            title={playTitle}
            onClick={onPlay}
          >
            <Play aria-hidden="true" />
          </ActionButton>
        )}
      </div>
      <div className="library-cover-heading">
        <button
          type="button"
          className={cn('library-cover-title', titleClassName)}
          onClick={onOpen}
          title={title}
        >
          {title}
        </button>
        {menu}
      </div>
      {subtitle}
      {children}
    </article>
  )
}
