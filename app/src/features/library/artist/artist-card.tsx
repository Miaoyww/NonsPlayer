import { Cover } from '@/components/music/cover'
import { LibraryCoverCard } from '@/components/music/library-cover-card'
import type { ReactNode } from 'react'
import { ContextMenu } from '@base-ui/react/context-menu'
import { isAndroid } from '@/lib/platform'

export function ArtistCard({
  name,
  cover,
  meta,
  onOpen,
  menu
}: {
  name: string
  cover?: import('@/features/music/types').CoverInput
  meta?: string
  onOpen: () => void
  menu?: ReactNode
}) {
  const card = (
    <LibraryCoverCard
      className="library-artist-card"
      cover={<Cover cover={cover} className="aspect-square w-full" />}
      title={name}
      openLabel={`打开 ${name}`}
      onOpen={onOpen}
      round
      subtitle={
        meta && (
          <p className="library-cover-subtitle" title={meta}>
            {meta}
          </p>
        )
      }
    />
  )
  if (!menu) return card
  return (
    <ContextMenu.Root disabled={isAndroid()}>
      <ContextMenu.Trigger render={card} />
      <ContextMenu.Portal>
        <ContextMenu.Positioner className="z-[70]" sideOffset={4}>
          <ContextMenu.Popup className="song-context-menu" aria-label={`${name} 的菜单`}>
            {menu}
          </ContextMenu.Popup>
        </ContextMenu.Positioner>
      </ContextMenu.Portal>
    </ContextMenu.Root>
  )
}
