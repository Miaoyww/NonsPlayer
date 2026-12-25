import type { ComponentProps, ReactNode } from 'react'
import { cn } from '@/lib/utils'

// One spacing surface for music pages; tune --music-page-* in styles/layout/workspace.css.
export function MusicPage({ className, ...props }: ComponentProps<'section'>) {
  return <section className={cn('music-library music-page', className)} {...props} />
}

export function MusicPageHeader({
  title,
  action,
  children
}: {
  title: ReactNode
  action?: ReactNode
  children?: ReactNode
}) {
  return (
    <header className="music-page-heading">
      <div className="flex flex-wrap items-center gap-3">
        <h1 className="library-heading">{title}</h1>
        {action}
      </div>
      {children}
    </header>
  )
}
