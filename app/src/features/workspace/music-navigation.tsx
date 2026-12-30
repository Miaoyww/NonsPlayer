import {
  useAggregateReplacement,
  aggregateCollection
} from '@/features/aggregate/aggregate-library'
import { isAndroid } from '@/lib/platform'
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode
} from 'react'

export type SimpleMusicView =
  | 'accounts'
  | 'library'
  | 'discover'
  | 'local'
  | 'recognize'
  | 'search'
  | 'settings'
  | 'queue'
  | 'downloads'
  | 'tools'
  | 'plugin'

export type CollectionMusicView =
  | 'collection'
  | 'artist'
  | 'artist-choice'
  | 'album'
  | 'local-artist'
  | 'local-album'
  | 'local-playlist'
  | 'aggregate-playlist'
  | 'streaming-playlist'

export type MusicView = SimpleMusicView | CollectionMusicView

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

export type CollectionRoute =
  | { view: 'collection'; query: string; collection: MusicCollection }
  | { view: 'artist'; query: string; collection: MusicCollection }
  | { view: 'artist-choice'; query: string; collection: MusicCollection }
  | { view: 'album'; query: string; collection: MusicCollection }
  | { view: 'local-artist'; query: string; collection: MusicCollection }
  | { view: 'local-album'; query: string; collection: MusicCollection }
  | { view: 'local-playlist'; query: string; collection: MusicCollection }
  | { view: 'aggregate-playlist'; query: string; collection: MusicCollection }
  | { view: 'streaming-playlist'; query: string; collection: MusicCollection }

export type SimpleRoute =
  | { view: 'accounts'; query: string }
  | { view: 'library'; query: string }
  | { view: 'discover'; query: string }
  | { view: 'local'; query: string }
  | { view: 'recognize'; query: string }
  | { view: 'search'; query: string }
  | { view: 'settings'; query: string }
  | { view: 'queue'; query: string }
  | { view: 'downloads'; query: string }
  | { view: 'tools'; query: string }
  | { view: 'plugin'; query: string }

export type Route = SimpleRoute | CollectionRoute

export type RouteEntry = Route & { entryKey: number }

/** Structural view of a navigation entry for callers migrating from untyped `Page`. */
export interface Page {
  entryKey: number
  view: MusicView
  query: string
  collection?: MusicCollection
}

export function isCollectionRoute(route: Route): route is CollectionRoute {
  return 'collection' in route && route.collection !== undefined
}

export function routeCollection(route: Route): MusicCollection | undefined {
  return isCollectionRoute(route) ? route.collection : undefined
}

const COLLECTION_VIEWS = new Set<MusicView>([
  'collection',
  'artist',
  'artist-choice',
  'album',
  'local-artist',
  'local-album',
  'local-playlist',
  'aggregate-playlist',
  'streaming-playlist'
])

export function toRoute(view: MusicView, query = '', collection?: MusicCollection): Route {
  if (collection && COLLECTION_VIEWS.has(view)) {
    return { view: view as CollectionMusicView, query, collection }
  }
  if (!COLLECTION_VIEWS.has(view)) {
    return { view: view as SimpleMusicView, query }
  }
  return { view: 'library', query: '' }
}

export type NavigationDirection = 'push' | 'pop' | 'replace'

export interface NavigationState {
  route: RouteEntry
  page: Page
  direction: NavigationDirection
  canBack: boolean
  canForward: boolean
}

export interface NavigationActions {
  navigate: (view: MusicView, query?: string, collection?: MusicCollection) => void
  navigateRoute: (route: Route) => void
  /** Returns false when the history is already at its first entry. */
  back: () => boolean
  forward: () => void
}

export const NavigationStateContext = createContext<NavigationState | null>(null)
export const NavigationActionsContext = createContext<NavigationActions | null>(null)

type NavigationHistory = {
  entries: RouteEntry[]
  index: number
  nextEntryKey: number
  direction: NavigationDirection
}

/**
 * The pages the Android bottom tab bar represents: the four tab roots plus their
 * in-tab sub state (discover sub-tab, search keyword, media library keyword). Collection
 * pages and the discover "daily" page are detail pages opened above a tab root.
 */
function isMobileTabRoot(route: Route) {
  if (isCollectionRoute(route)) return false
  if (route.view === 'discover') return route.query !== 'daily'
  return route.view === 'library' || route.view === 'search' || route.view === 'local'
}

function sameRoute(current: Route, next: Route) {
  const currentCollection = routeCollection(current)
  const nextCollection = routeCollection(next)
  return (
    current.view === next.view &&
    current.query === next.query &&
    currentCollection?.id === nextCollection?.id &&
    currentCollection?.kind === nextCollection?.kind &&
    currentCollection?.localId === nextCollection?.localId &&
    currentCollection?.playlistType === nextCollection?.playlistType &&
    currentCollection?.bypassAggregate === nextCollection?.bypassAggregate &&
    JSON.stringify(currentCollection?.reference) === JSON.stringify(nextCollection?.reference) &&
    currentCollection?.name === nextCollection?.name
  )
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
  const replacementRef = useRef(replacement)
  replacementRef.current = replacement
  const historyIndexRef = useRef(history.index)
  historyIndexRef.current = history.index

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
        if (index === previous.index) return previous
        historyIndexRef.current = index
        return { ...previous, index, direction: delta < 0 ? 'pop' : 'push' }
      })
    }
    const events = ['mousedown', 'mouseup', 'auxclick'] as const
    events.forEach((type) => window.addEventListener(type, sideButton, true))
    return () => {
      events.forEach((type) => window.removeEventListener(type, sideButton, true))
    }
  }, [])

  const navigate = useCallback((view: MusicView, query = '', collection?: MusicCollection) => {
    let resolvedView = view
    let resolvedCollection = collection
    if (resolvedCollection && resolvedView === 'collection') {
      const aggregate = replacementRef.current?.(resolvedCollection)
      if (aggregate) {
        resolvedView = 'aggregate-playlist'
        resolvedCollection = aggregateCollection(aggregate)
      } else if (resolvedCollection.kind === 'artist') resolvedView = 'artist'
      else if (resolvedCollection.kind === 'album') resolvedView = 'album'
      else if (resolvedCollection.kind === 'playlist' && resolvedCollection.reference)
        resolvedView = 'streaming-playlist'
    }
    if (
      resolvedView === 'local-playlist' &&
      resolvedCollection?.playlistType === 'aggregate' &&
      resolvedCollection.localId
    )
      resolvedView = 'aggregate-playlist'
    const route = toRoute(resolvedView, query, resolvedCollection)
    setHistory((previous) => {
      const current = previous.entries[previous.index]
      if (sameRoute(current, route)) return previous
      // Bound history; navigating after going back discards the forward branch.
      const entryKey = previous.nextEntryKey
      const entry: RouteEntry = { ...route, entryKey }
      // Android tabs are not part of the back history: entering a tab root drops the
      // previous tab and its pages, so back from any tab root returns to the library
      // root and only detail pages are popped one by one.
      if (isAndroid() && isMobileTabRoot(entry)) {
        if (entry.view === 'library') {
          historyIndexRef.current = 0
          return { entries: [entry], index: 0, nextEntryKey: entryKey + 1, direction: 'push' }
        }
        historyIndexRef.current = 1
        return {
          entries: [{ entryKey: entryKey + 1, view: 'library', query: '' }, entry],
          index: 1,
          nextEntryKey: entryKey + 2,
          direction: 'push'
        }
      }
      const entries = [...previous.entries.slice(0, previous.index + 1), entry].slice(-100)
      historyIndexRef.current = entries.length - 1
      return { entries, index: entries.length - 1, nextEntryKey: entryKey + 1, direction: 'push' }
    })
  }, [])

  const navigateRoute = useCallback(
    (route: Route) => {
      navigate(route.view, route.query, routeCollection(route))
    },
    [navigate]
  )

  const back = useCallback(() => {
    if (historyIndexRef.current <= 0) return false
    setHistory((previous) => {
      if (previous.index <= 0) return previous
      const index = previous.index - 1
      historyIndexRef.current = index
      return { ...previous, index, direction: 'pop' }
    })
    return true
  }, [])

  const forward = useCallback(() => {
    setHistory((previous) => {
      const index = Math.min(previous.entries.length - 1, previous.index + 1)
      if (index === previous.index) return previous
      historyIndexRef.current = index
      return { ...previous, index, direction: 'push' }
    })
  }, [])

  const actions = useMemo<NavigationActions>(
    () => ({ navigate, navigateRoute, back, forward }),
    [navigate, navigateRoute, back, forward]
  )

  const state = useMemo<NavigationState>(() => {
    const route = history.entries[history.index]
    return {
      route,
      page: route,
      direction: history.direction,
      canBack: history.index > 0,
      canForward: history.index < history.entries.length - 1
    }
  }, [history])

  return (
    <NavigationActionsContext.Provider value={actions}>
      <NavigationStateContext.Provider value={state}>{children}</NavigationStateContext.Provider>
    </NavigationActionsContext.Provider>
  )
}

export function useNavigationActions(): NavigationActions {
  const value = useContext(NavigationActionsContext)
  if (!value) throw new Error('MusicNavigationProvider is required')
  return value
}

export function useNavigationState(): NavigationState {
  const value = useContext(NavigationStateContext)
  if (!value) throw new Error('MusicNavigationProvider is required')
  return value
}

export function useMusicNavigation(): NavigationState & NavigationActions {
  const state = useNavigationState()
  const actions = useNavigationActions()
  return useMemo(() => ({ ...state, ...actions }), [state, actions])
}

/**
 * Keeps a mounted tab page from reading the *global* page while a scroll-snap pager
 * has several tab roots alive at once. Navigation still goes through the real global
 * history (so opening a collection pushes a detail page and the pager steps aside),
 * but `route` / `page` is frozen to the tab's own root view.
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
  const state = useNavigationState()
  const rawQuery = query ?? (state.route.view === view ? state.route.query : '')
  // 'daily' is rendered as a secondary detail page above the pager, never inside the root slot.
  const effectiveQuery = view === 'discover' && rawQuery === 'daily' ? '' : rawQuery
  const route = useMemo<RouteEntry>(
    () => ({
      ...toRoute(view, effectiveQuery),
      entryKey: 0
    }),
    [effectiveQuery, view]
  )
  const providerValue = useMemo<NavigationState>(
    () => ({ ...state, route, page: route }),
    [route, state]
  )
  return (
    <NavigationStateContext.Provider value={providerValue}>
      {children}
    </NavigationStateContext.Provider>
  )
}
