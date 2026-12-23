import { useRef } from 'react'
import { supportsMusicPage } from '@/features/music/source-capabilities'
import { useMusicSources } from '@/features/music/use-music-sources'
import { useMusicNavigation, type MusicView } from '@/features/workspace/music-navigation'

export type MobileTabId = 'library' | 'discover' | 'search' | 'local'

export interface MobileTab {
  id: MobileTabId
  label: string
  supported: boolean
}

export const mobileTabOrder: readonly { id: MobileTabId; label: string; view: MusicView }[] = [
  { id: 'library', label: '音乐库', view: 'library' },
  { id: 'discover', label: '发现', view: 'discover' },
  { id: 'search', label: '搜索', view: 'search' },
  { id: 'local', label: '媒体库', view: 'local' }
] as const

/**
 * Which bottom tab owns a workspace view. Detail pages belong to the tab they were
 * opened from, which is what makes "back to the tab root" possible.
 */
export function mobileTabOf(view: MusicView): MobileTabId | undefined {
  if (view === 'local' || view.startsWith('local-') || view === 'aggregate-playlist') return 'local'
  if (
    view === 'library' ||
    view === 'collection' ||
    view === 'streaming-playlist' ||
    view === 'artist' ||
    view === 'album' ||
    view === 'accounts'
  )
    return 'library'
  if (view === 'discover') return 'discover'
  if (view === 'search') return 'search'
  return undefined
}

export function useMobileTabs(): { tabs: MobileTab[]; active: MobileTabId } {
  const sources = useMusicSources()
  const { page } = useMusicNavigation()
  const current = sources.statuses.find(
    (item) => item.descriptor.source === sources.preferences?.current && item.enabled
  )
  const supported = (id: MobileTabId) =>
    id === 'local' ||
    id === 'search' ||
    supportsMusicPage(current?.descriptor, id as 'library' | 'discover')
  // Settings and the queue are not tabs; they keep whichever tab is on screen so the
  // bottom bar stays highlighted and back returns to where the user came from.
  const lastTab = useRef<MobileTabId>('library')
  const resolved = mobileTabOf(page.view)
  if (resolved) lastTab.current = resolved
  return {
    tabs: mobileTabOrder.map(({ id, label }) => ({ id, label, supported: supported(id) })),
    active: resolved ?? lastTab.current
  }
}

/** Tabs a swipe may land on, in bar order. */
export function swipeTargets(tabs: MobileTab[]): MobileTabId[] {
  return tabs.filter((tab) => tab.supported).map((tab) => tab.id)
}

/** Views that render a tab root and may therefore be swiped between. */
export function isTabRootView(view: MusicView) {
  return view === 'library' || view === 'discover' || view === 'search' || view === 'local'
}
