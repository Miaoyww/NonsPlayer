import type { ReactNode } from 'react'
import { MusicPage } from '@/components/music/music-page'
import { CollectionContent } from '../collection/collection-content'
import { PlaylistLocateButton } from './playlist-locate-button'

export function PlaylistPageShell({
  header,
  children,
  hasMore = false,
  searchable = true,
  locate
}: {
  header: ReactNode
  children: ReactNode
  hasMore?: boolean
  searchable?: boolean
  locate?: {
    visible: boolean
    locating: boolean
    onLocate: () => void | Promise<void>
  }
}) {
  return (
    <MusicPage aria-label="歌单详情">
      <CollectionContent hasMore={hasMore} searchable={searchable}>
        {header}
        {children}
        {locate && <PlaylistLocateButton {...locate} />}
      </CollectionContent>
    </MusicPage>
  )
}
