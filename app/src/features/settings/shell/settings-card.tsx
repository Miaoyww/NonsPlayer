import type { ReactNode } from 'react'
import { cn } from 'cn'

type SettingsCardProps = {
  searchId?: string
  titleId?: string
  descriptionId?: string
  title?: string
  description?: string
  className?: string
  children: ReactNode
}

export function SettingsCard({
  searchId,
  titleId,
  descriptionId,
  title,
  description,
  className,
  children
}: SettingsCardProps) {
  return (
    <div
      data-setting-id={searchId}
      tabIndex={searchId ? -1 : undefined}
      className={cn(
        'settings-card scroll-my-6 flex flex-col justify-between gap-4 rounded-lg bg-muted/40 px-6 py-4 outline-none data-[search-highlighted]:ring-2 data-[search-highlighted]:ring-ring data-[search-highlighted]:ring-offset-2 data-[search-highlighted]:ring-offset-background focus-visible:ring-2 focus-visible:ring-ring lg:flex-row lg:items-center',
        className
      )}
    >
      <div className="min-w-0 flex-1">
        {title && (
          <h3 id={titleId} className="text-sm font-semibold">
            {title}
          </h3>
        )}
        {description && (
          <p
            id={descriptionId}
            className="settings-card-description mt-1 text-xs leading-relaxed whitespace-pre-line text-muted-foreground [overflow-wrap:anywhere]"
          >
            {description}
          </p>
        )}
      </div>
      <div className="shrink-0">{children}</div>
    </div>
  )
}
