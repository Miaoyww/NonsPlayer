import { reportDiagnostic } from '@/lib/diagnostics'

const kinds = new Set(['playlist', 'album', 'artist'])
const filters = new Set(['all', 'mine', 'liked'])
const providerFilters = new Set(['all', 'created', 'collected'])
const summarySteps = new Set(['library_summary', 'liked_tracks'])

function safeKind(value: string) {
  return kinds.has(value) ? value : 'other'
}
function safeFilter(value: string) {
  return filters.has(value) ? value : 'other'
}
function safeProviderFilter(value: string) {
  return providerFilters.has(value) ? value : 'other'
}
function safeErrorCode(value: string | null | undefined) {
  if (!value) return 'none'
  return /^[A-Za-z][A-Za-z0-9]*$/.test(value) ? value : 'other'
}
function causeCode(cause: unknown) {
  if (cause && typeof cause === 'object') {
    const code = (cause as { code?: unknown }).code
    if (typeof code === 'string' && code) return safeErrorCode(code)
  }
  return cause instanceof Error && safeErrorCode(cause.name) !== 'other'
    ? safeErrorCode(cause.name)
    : 'exception'
}
function base(
  command: string,
  operation: string,
  source: string | undefined,
  code: string,
  stage: string,
  message: string,
  level: 'info' | 'warn' = 'info'
) {
  reportDiagnostic({
    level,
    command,
    operation,
    source,
    code,
    stage,
    message,
    concise: true
  })
}
export function reportCollectionRequest(
  source: string | undefined,
  kind: string,
  filter: string,
  providerFilter: string,
  offset: number
) {
  base(
    'music_query',
    'libraryCollections',
    source,
    'pending',
    'request',
    `kind=${safeKind(kind)}; filter=${safeFilter(filter)}; provider_filter=${safeProviderFilter(providerFilter)}; offset=${offset}; limit=30`
  )
}
export function reportCollectionComplete(
  source: string | undefined,
  kind: string,
  filter: string,
  providerFilter: string,
  offset: number,
  items: number,
  more: boolean
) {
  base(
    'music_query',
    'libraryCollections',
    source,
    'ok',
    'complete',
    `kind=${safeKind(kind)}; filter=${safeFilter(filter)}; provider_filter=${safeProviderFilter(providerFilter)}; offset=${offset}; limit=30; items=${items}; more=${more}`
  )
}
export function reportCollectionFailed(
  source: string | undefined,
  kind: string,
  filter: string,
  providerFilter: string,
  offset: number,
  cause: unknown
) {
  base(
    'music_query',
    'libraryCollections',
    source,
    causeCode(cause),
    'failed',
    `kind=${safeKind(kind)}; filter=${safeFilter(filter)}; provider_filter=${safeProviderFilter(providerFilter)}; offset=${offset}; limit=30`,
    'warn'
  )
}
export function reportSummaryRequest(source: string | undefined) {
  base('music_query', 'librarySummary', source, 'pending', 'request', 'limit=30')
}
export function reportSummaryComplete(
  source: string | undefined,
  likedPlaylist: boolean,
  likedTracks: number,
  likedError: string | null
) {
  base(
    'music_query',
    'librarySummary',
    source,
    'ok',
    'complete',
    `liked_playlist=${likedPlaylist ? 'present' : 'absent'}; liked_preview=${likedTracks}; liked_error=${safeErrorCode(likedError)}`
  )
}
export function reportSummaryFailed(source: string | undefined, step: string, cause: unknown) {
  base(
    'music_query',
    'librarySummary',
    source,
    causeCode(cause),
    'failed',
    `step=${summarySteps.has(step) ? step : 'other'}`,
    'warn'
  )
}
export function reportTracksRequest(source: string | undefined, kind: string, offset: number) {
  base(
    'music_query',
    'tracks',
    source,
    'pending',
    'request',
    `kind=${safeKind(kind)}; offset=${offset}; limit=100`
  )
}
export function reportTracksComplete(
  source: string | undefined,
  kind: string,
  offset: number,
  items: number,
  total: number,
  more: boolean
) {
  base(
    'music_query',
    'tracks',
    source,
    'ok',
    'complete',
    `kind=${safeKind(kind)}; offset=${offset}; limit=100; items=${items}; total=${total}; more=${more}`
  )
}
export function reportTracksFailed(
  source: string | undefined,
  kind: string,
  offset: number,
  cause: unknown
) {
  base(
    'music_query',
    'tracks',
    source,
    causeCode(cause),
    'failed',
    `kind=${safeKind(kind)}; offset=${offset}; limit=100`,
    'warn'
  )
}
export function reportCollectionView(value: {
  source?: string
  profile: boolean
  accountLoading: boolean
  filter: string
  sourceItems: number
  displayedItems: number
  more: boolean
  busy: boolean
  error: boolean
}) {
  base(
    'music_library',
    'libraryCollections',
    value.source,
    value.error ? 'error' : value.busy ? 'loading' : 'ok',
    'view',
    `profile=${value.profile ? 'present' : 'absent'}; account_loading=${value.accountLoading}; filter=${safeFilter(value.filter)}; source_items=${value.sourceItems}; displayed_items=${value.displayedItems}; more=${value.more}; busy=${value.busy}; error=${value.error ? 'present' : 'none'}`
  )
}
export function reportCollectionDetailView(value: {
  source?: string
  profile: boolean
  kind: string
  liked: boolean
  loadedItems: number
  total: number
  more: boolean
  busy: boolean
  error: boolean
}) {
  base(
    'music_library',
    'tracks',
    value.source,
    value.error ? 'error' : value.busy ? 'loading' : 'ok',
    'detail_view',
    `profile=${value.profile ? 'present' : 'absent'}; kind=${safeKind(value.kind)}; liked=${value.liked}; loaded_items=${value.loadedItems}; total=${value.total}; more=${value.more}; busy=${value.busy}; error=${value.error ? 'present' : 'none'}`
  )
}
