/**
 * Music adapter & resource provider contract types (mirrors `nons-music-adapter-sdk` contract v3).
 */

export type SourceId = string
export type OpaqueId = string
export type Cursor = string

export type EntityKind = 'track' | 'playlist' | 'album' | 'artist'

export interface EntityRef {
  source: SourceId
  kind: EntityKind
  id: OpaqueId
}

export type CoverSize = 'small' | 'normal' | 'large' | 'exlarge' | 'original'

export interface CoverVariants {
  original: string
  small: string
  normal: string
  large: string
  exlarge: string
}

export interface CoverReference {
  reference: string
}

export type CoverImage = CoverVariants | CoverReference

export interface MusicCredit {
  name: string
  reference: EntityRef | null
}

export interface LyricIdentifier {
  kind: string
  id: OpaqueId
}

export type ErrorCode =
  | 'unauthenticated'
  | 'notFound'
  | 'permissionDenied'
  | 'regionRestricted'
  | 'rateLimited'
  | 'network'
  | 'unsupported'
  | 'sourceUnavailable'
  | 'cancelled'
  | 'deadlineExceeded'
  | 'staleContext'
  | 'invalidData'
  | 'internal'

export interface MusicError {
  code: ErrorCode
  retryAfterMs: number | null
}

export interface MusicTrack {
  reference: EntityRef
  title: string
  aliases: string[]
  artist: string
  artists: MusicCredit[]
  album: string
  albumReference: EntityRef | null
  durationMs: number
  cover: CoverImage
  associations: EntityRef[]
  lyricIdentifiers?: LyricIdentifier[]
  unavailableReason?: ErrorCode | null
}

export type Capability =
  | 'search'
  | 'browse'
  | 'account'
  | 'userLibrary'
  | 'mediaLibrary'
  | 'favorites'
  | 'favoritesRead'
  | 'playlistWrite'
  | 'recommendations'
  | 'privateFm'
  | 'lyrics'
  | 'lyricMatch'
  | 'mv'
  | 'download'
  | 'playbackReport'

export interface LoginMethod {
  id: string
  label: string
}

export type ShareLinkTemplates = Partial<Record<EntityKind, string>>

export interface SourceDescriptor {
  source: SourceId
  displayName: string
  description?: string | null
  platforms?: SourceId[]
  lyricPlatforms?: string[]
  contractVersion: 2 | 3
  loginMethods?: LoginMethod[]
  capabilities: Capability[]
  shareLinkTemplates?: ShareLinkTemplates
}

export interface ResourceProviderDescriptor {
  id: SourceId
  displayName: string
  description?: string | null
  contractVersion: 2 | 3
  platforms: SourceId[]
  searchPlatforms?: SourceId[]
}

export interface PageRequest {
  cursor: Cursor | null
  limit: number
}

export interface Page<T> {
  items: T[]
  nextCursor: Cursor | null
}

export interface TrackPage extends Page<MusicTrack> {
  total: number | null
  description: string | null
}

export interface AccountRef {
  source: SourceId
  id: OpaqueId
}

export interface AccountRecord {
  reference: AccountRef
  displayName: string
  avatar: CoverImage
}

export interface SessionContext {
  source: SourceId
  account: OpaqueId | null
  generation: number
}

export interface MusicEntity {
  reference: EntityRef
  name: string
  cover: CoverImage
  subtitle: string
  trackCount: number
  creator: AccountRef | null
  liked: boolean
  playCount: number | null
  publishedAt: number | null
  artists: MusicCredit[]
}

export interface EntityDetail {
  item: MusicEntity
  description: string | null
  albumCount: number | null
}

export interface TrackInformation {
  artists: MusicCredit[]
  albumReference: EntityRef | null
  publishedAt: number | null
}

export interface LibrarySummary {
  account: AccountRecord
  likedPlaylist: MusicEntity | null
  likedTracks: MusicTrack[]
  likedError: MusicError | null
}

export interface Category {
  name: string
  group: string
}

export interface WriteImpact {
  operations: string[]
  entities: EntityRef[]
}

export type BusinessRequest =
  | { operation: 'search'; keyword: string; kind: EntityKind; page: PageRequest }
  | { operation: 'suggestions'; keyword: string }
  | { operation: 'detail'; entity: EntityRef }
  | { operation: 'tracks'; entity: EntityRef; page: PageRequest }
  | { operation: 'artistAlbums'; artist: EntityRef; page: PageRequest }
  | { operation: 'artistTracks'; artist: EntityRef; page: PageRequest }
  | { operation: 'trackInformation'; track: EntityRef }
  | { operation: 'librarySummary' }
  | { operation: 'libraryCollections'; kind: EntityKind; filter: string; page: PageRequest }
  | { operation: 'libraryTracks'; page: PageRequest }
  | { operation: 'history'; week: boolean; page: PageRequest }
  | { operation: 'favorites' }
  | { operation: 'favoritesPage'; page: PageRequest }
  | { operation: 'favoritesTracks'; page: PageRequest }
  | { operation: 'setFavorite'; track: EntityRef; liked: boolean }
  | { operation: 'createPlaylist'; name: string; private: boolean }
  | { operation: 'updatePlaylist'; playlist: EntityRef; name: string; description: string }
  | { operation: 'deletePlaylist'; playlist: EntityRef }
  | { operation: 'playlistTrack'; playlist: EntityRef; track: EntityRef; add: boolean }
  | {
      operation: 'recommendedPlaylists'
      section: string
      category: string
      order: string
      page: PageRequest
    }
  | { operation: 'categories' }
  | { operation: 'radar' }
  | { operation: 'recommendedTracks'; kind: string }
  | { operation: 'dislike'; track: EntityRef }

export type BusinessResponse =
  | { type: 'tracks'; data: TrackPage }
  | { type: 'entities'; data: Page<MusicEntity> }
  | { type: 'detail'; data: EntityDetail }
  | { type: 'entity'; data: MusicEntity }
  | { type: 'summary'; data: LibrarySummary }
  | { type: 'favorites'; data: EntityRef[] }
  | { type: 'favoritesPage'; data: Page<EntityRef> }
  | { type: 'suggestions'; data: string[] }
  | { type: 'information'; data: TrackInformation }
  | { type: 'categories'; data: Category[] }
  | { type: 'write'; data: WriteImpact }

export type AccountRequest =
  | { operation: 'beginLogin'; method?: string | null }
  | { operation: 'pollLogin'; key: string }
  | { operation: 'profile' }
  | { operation: 'logout' }

export interface LogoutReport {
  localCleared: boolean
  localError: MusicError | null
  remoteError: MusicError | null
}

export type AccountPresentation =
  | { type: 'challenge'; data: { key: string; image: string } }
  | { type: 'progress'; data: { code: number; message: string } }
  | { type: 'profile'; data: AccountRecord | null }
  | { type: 'logout'; data: LogoutReport }

export type ConnectionRequest =
  | { operation: 'begin'; method?: string | null }
  | { operation: 'submit'; key: string; values: Record<string, string> }
  | { operation: 'poll'; key: string }

export type ConnectionFormFieldKind = 'text' | 'password' | 'url' | 'select'

export interface ConnectionFormOption {
  label: string
  value: string
}

export interface ConnectionFormField {
  id: string
  label: string
  kind: ConnectionFormFieldKind
  required?: boolean
  placeholder?: string
  options?: ConnectionFormOption[]
}

export type ConnectionPresentation =
  | { type: 'challenge'; data: { key: string; image: string } }
  | {
      type: 'form'
      data: {
        key: string
        title: string
        description: string
        submitLabel: string
        fields: ConnectionFormField[]
      }
    }
  | { type: 'progress'; data: { code: number; message: string } }

export interface ResolveRequest {
  track: EntityRef
  preferredQuality: string
  allowDowngrade: boolean
}

export type PlaybackExtent = { kind: 'full' } | { kind: 'preview'; startMs: number; endMs: number }

export interface ResourceLoudness {
  integratedLufs?: number | null
  gainDb?: number | null
  referenceLufs?: number | null
  albumGainDb?: number | null
  truePeakDb?: number | null
  peak?: number | null
  albumPeak?: number | null
}

export interface ResourceMetadata {
  actualQuality: string
  extent: PlaybackExtent
  expiresAtMs: number | null
  loudness?: ResourceLoudness | null
}

export interface WireResource {
  metadata: ResourceMetadata
  url: string
  headers: Array<[string, string]>
  backupUrls?: string[]
}

export interface ResourceRequest {
  track: MusicTrack
  preferredQuality: string
  allowDowngrade: boolean
}

export interface ResourceSearchRequest {
  platform: SourceId
  keyword: string
  page: PageRequest
}

export interface CoverRequest {
  reference: string
  size: CoverSize
}

export interface CoverResource {
  url: string
  headers: Array<[string, string]>
}

export interface MvTrackQuery {
  title: string
  artists?: string[]
  durationMs?: number
}

export interface MvSearchRequest {
  track: MvTrackQuery
  query: string
  page: PageRequest
}

export interface MvCandidate {
  reference: EntityRef
  title: string
  uploader: string
  durationMs: number
  cover: CoverImage
}

export interface MvResolveRequest {
  mv: EntityRef
}

export type LyricFormat = 'ttml' | 'yrc' | 'qrc' | 'lrc' | 'eslrc' | 'lys' | 'lqe'

export interface Lyrics {
  matchScore?: number | null
  source: SourceId
  format: LyricFormat
  content: string
  translation?: string | null
  romanization?: string | null
}

export interface LyricRequest {
  track: MusicTrack | null
  subject: LyricMatchSubject
}

export interface LyricMatchRequest {
  track: MusicTrack
}

export interface LyricMatchSubject {
  title: string
  artists?: string[]
  album?: string | null
  durationMs?: number | null
}

export type PlaybackEventKind = 'started' | 'ended'
export type PlaybackEndReason = 'natural' | 'userStop' | 'trackSwitch' | 'error' | 'interrupted'
export type PlaybackPlayMode = 'sequence' | 'repeatAll' | 'repeatOne' | 'shuffle' | 'privateFm'
export type PlaybackDelivery = 'stream' | 'cache' | 'localDownload' | 'alternateProvider'
export type PlaybackOriginKind =
  | 'playlist'
  | 'album'
  | 'artist'
  | 'liked'
  | 'dailyRecommendation'
  | 'privateFm'
  | 'search'
  | 'history'
  | 'direct'
  | 'other'

export interface PlaybackOrigin {
  kind: PlaybackOriginKind
  entity?: EntityRef | null
}

export interface PlaybackReportRequest {
  event: PlaybackEventKind
  playSessionId: string
  track: EntityRef
  durationMs: number
  playedMs: number
  wallMs: number
  endReason?: PlaybackEndReason | null
  actualQuality?: string | null
  playMode: PlaybackPlayMode
  delivery: PlaybackDelivery
  windowFocused?: boolean | null
  isPreview?: boolean
  origin?: PlaybackOrigin | null
  occurredAtMs: number
  errorCode?: string | null
}

export type AdapterSettingEditorKind =
  'text' | 'textarea' | 'number' | 'slider' | 'switch' | 'select' | 'multiselect' | 'color'

export interface AdapterSettingOption {
  label: string
  value: unknown
}

export interface AdapterSettingEditor {
  kind: AdapterSettingEditorKind
  min?: number
  max?: number
  step?: number
  unit?: string
  options?: AdapterSettingOption[]
}

export interface AdapterSettingField {
  key: string
  title: string
  description?: string
  schema: Record<string, unknown>
  default: unknown
  apply?: 'live'
  group?: string | null
  editor: AdapterSettingEditor
}

export interface AdapterSettingsDefinition {
  version: 1
  fields: AdapterSettingField[]
}

export interface AdapterRequestEnvelope<T = unknown> {
  request: T
  session: SessionContext
  adapterGeneration: number
  configuration?: Record<string, unknown>
}

export type AdapterResponseEnvelope<T = unknown> =
  { status: 'ok'; data: T } | { status: 'error'; data: MusicError }

export type RuntimeEvent =
  | { kind: 'binary'; socket: number; data: number[] | Uint8Array }
  | { kind: 'closed'; socket: number }
  | { kind: 'tick' }
