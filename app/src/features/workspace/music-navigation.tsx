import {
  useAggregateReplacement,
  aggregateCollection
} from '@/features/aggregate/aggregate-library'
import { isAndroid } from '@/lib/platform'
import { createContext, useContext, useEffect, useMemo, useState, type ReactNode } from 'react'

export type MusicView =
  | 'accounts'
  | 'library'
  | 'discover'
  | 'local'
  | 'recognize'
  | 'search'
  | 'settings'
  | 'queue'
  | 'collection'
  | 'artist'
  | 'artist-choice'
  | 'album'
  | 'tools'
  | 'plugin'
  | 'local-artist'
  | 'local-album'
  | 'local-playlist'
  | 'aggregate-playlist'
  | 'streaming-playlist'
export interface MusicCollection {
  bypassAggregate?: boolean

  reference: import('@/features/music/types').EntityRef | null
  localId?: string
  playlistType?: 'local' | 'aggregate'
  id: number | string
  kind: 'playlist' | 'album' | 'artist'
  name: string
  cover: import('@/features/music/types').CoverInput
  subtitle: string
  trackCount: number
  creatorId?: number | string
  liked?: boolean
  playCount?: number | null
  publishedAt?: number | null
  artists?: import('@/lib/player').MusicCredit[]
}
interface Page {
  entryKey: number
  view: MusicView
  query: string
  collection?: MusicCollection
}
export type NavigationDirection = 'push' | 'pop' | 'replace'
const NavigationContext = createContext<{
  page: Page
  direction: NavigationDirection
  canBack: boolean
  canForward: boolean
  navigate: (view: MusicView, query?: string, collection?: MusicCollection) => void
  /** Returns false when the history is already at its first entry. */
  back: () => boolean
  forward: () => void
} | null>(null)

type NavigationHistory = {
  entries: Page[]
  index: number
  nextEntryKey: number
  direction: NavigationDirection
}
/**
 * The pages the Android bottom tab bar represents: the four tab roots plus their
 * in-tab sub state (discover sub-tab, search keyword, media library keyword). Collection
 * pages and the discover "daily" page are detail pages opened above a tab root.
 */
function isMobileTabRoot(page: Pick<Page, 'view' | 'query' | 'collection'>) {
  if (page.collection) return false
  if (page.view === 'discover') return page.query !== 'daily'
  return page.view === 'library' || page.view === 'search' || page.view === 'local'
}
export function MusicNavigationProvider({ children }: { children: ReactNode }) {
  const replacement = useAggregateReplacement()
  return (
    <MusicNavigationStateProvider replacement={replacement}>
      {children}
    </MusicNavigationStateProvider>
  )
}

export function MusicNavigationStateProvider({
  children,
  replacement
}: {
  children: ReactNode
  replacement?: ReturnType<typeof useAggregateReplacement>
}) {
  const [history, setHistory] = useState<NavigationHistory>({
    entries: [{ entryKey: 0, view: 'library', query: '' }],
    index: 0,
    nextEntryKey: 1,
    direction: 'replace'
  })
  useEffect(() => {
    // Application history is independent of the WebView's document history.
    // Capture side buttons before card/menu handlers and suppress browser navigation.
    const sideButton = (event: MouseEvent) => {
      if (event.button !== 3 && event.button !== 4) return
      event.preventDefault()
      event.stopPropagation()
      if (event.type !== 'mousedown') return
      const delta = event.button === 3 ? -1 : 1
      setHistory((previous) => {
        const index = Math.max(0, Math.min(previous.entries.length - 1, previous.index + delta))
        return index === previous.index
          ? previous
          : { ...previous, index, direction: delta < 0 ? 'pop' : 'push' }
      })
    }
    const events = ['mousedown', 'mouseup', 'auxclick'] as const
    events.forEach((type) => window.addEventListener(type, sideButton, true))
    return () => {
      events.forEach((type) => window.removeEventListener(type, sideButton, true))
    }
  }, [])
  function navigate(view: MusicView, query = '', collection?: MusicCollection) {
    if (collection && view === 'collection') {
      const aggregate = replacement?.(collection)
      if (aggregate) {
        view = 'aggregate-playlist'
        collection = aggregateCollection(aggregate)
      } else if (collection.kind === 'artist') view = 'artist'
      else if (collection.kind === 'album') view = 'album'
      else if (collection.kind === 'playlist' && collection.reference) view = 'streaming-playlist'
    }
    if (view === 'local-playlist' && collection?.playlistType === 'aggregate' && collection.localId)
      view = 'aggregate-playlist'
    setHistory((previous) => {
      const current = previous.entries[previous.index]
      if (
        current.view === view &&
        current.query === query &&
        current.collection?.id === collection?.id &&
        current.collection?.kind === collection?.kind &&
        current.collection?.localId === collection?.localId &&
        current.collection?.playlistType === collection?.playlistType &&
        current.collection?.bypassAggregate === collection?.bypassAggregate &&
        JSON.stringify(current.collection?.reference) === JSON.stringify(collection?.reference) &&
        current.collection?.name === collection?.name
      )
        return previous
      // Bound history; navigating after going back discards the forward branch.
      const entryKey = previous.nextEntryKey
      const entry: Page = { entryKey, view, query, collection }
      // Android tabs are not part of the back history: entering a tab root drops the
      // previous tab and its pages, so back from any tab root returns to the library
      // root and only detail pages are popped one by one.
      if (isAndroid() && isMobileTabRoot(entry)) {
        return view === 'library'
          ? { entries: [entry], index: 0, nextEntryKey: entryKey + 1, direction: 'push' }
          : {
              entries: [{ entryKey: entryKey + 1, view: 'library', query: '' }, entry],
              index: 1,
              nextEntryKey: entryKey + 2,
              direction: 'push'
            }
      }
      const entries = [...previous.entries.slice(0, previous.index + 1), entry].slice(-100)
      return { entries, index: entries.length - 1, nextEntryKey: entryKey + 1, direction: 'push' }
    })
  }
  const move = (delta: number) =>
    setHistory((previous) => ({
      ...previous,
      index: Math.max(0, Math.min(previous.entries.length - 1, previous.index + delta)),
      direction: delta < 0 ? 'pop' : 'push'
    }))
  return (
    <NavigationContext.Provider
      value={{
        page: history.entries[history.index],
        direction: history.direction,
        canBack: history.index > 0,
        canForward: history.index < history.entries.length - 1,
        navigate,
        // A root-page press is reported so the Android back handler can ask to exit.
        back: () => {
          if (history.index <= 0) return false
          move(-1)
          return true
        },
        forward: () => move(1)
      }}
    >
      {children}
    </NavigationContext.Provider>
  )
}

export function useMusicNavigation() {
  const value = useContext(NavigationContext)
  if (!value) throw new Error('MusicNavigationProvider is required')
  return value
}

/**
 * Keeps a mounted tab page from reading the *global* page while a scroll-snap pager
 * has several tab roots alive at once. Navigation still goes through the real global
 * history (so opening a collection pushes a detail page and the pager steps aside),
 * but `page` is frozen to the tab's own root view.
 *
 * Without this, all three pager slots would observe the same `page.view` and e.g.
 * `MobileMusicLibrary` would think it is showing a collection in every slot.
 *
 * The query carries tab-local state — the discover sub-tab ("daily" / "square") and
 * the local library's search keyword. A pager therefore passes the query it
 * remembers for that tab in `query`; without it every tab would share one global
 * query and switching tabs would reset the discover sub-tab.
 */
export function ScopedMusicPage({
  view,
  query,
  children
}: {
  view: MusicView
  /** The query this tab should show. Falls back to the global one while it belongs here. */
  query?: string
  children: ReactNode
}) {
  const value = useMusicNavigation()
  const scoped = useContext(NavigationContext)!
  const rawQuery = query ?? (scoped.page.view === view ? scoped.page.query : '')
  // 'daily' is rendered as a secondary detail page above the pager, never inside the root slot.
  const effectiveQuery = view === 'discover' && rawQuery === 'daily' ? '' : rawQuery
  const page = useMemo(
    () => ({
      entryKey: 0,
      view,
      query: effectiveQuery,
      collection: undefined
    }),
    [effectiveQuery, view]
  )
  const providerValue = useMemo(() => ({ ...value, page }), [page, value])
  return <NavigationContext.Provider value={providerValue}>{children}</NavigationContext.Provider>
}
