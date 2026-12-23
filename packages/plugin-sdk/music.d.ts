export type CoverSize = 'small' | 'normal' | 'large' | 'exlarge' | 'original'
export interface CoverImage {
  original: string
  small: string
  normal: string
  large: string
  exlarge: string
}
/** Display helpers also accept direct URLs and local paths. */
export type CoverInput = CoverImage | string
/** ADR 0006 v2 source-neutral music DTOs; IDs and cursors are opaque strings. */
export type EntityKind = 'track' | 'playlist' | 'album' | 'artist'
export interface EntityRef {
  source: string
  kind: EntityKind
  id: string
}
export interface AccountRef {
  source: string
  id: string
}
export interface AccountRecord {
  reference: AccountRef
  displayName: string
  avatar: CoverImage
}
export interface MusicCredit {
  name: string
  reference: EntityRef | null
}
export interface MusicTrack {
  /** A retained catalog entry currently unavailable for playback. */
  unavailableReason?: MusicError['code'] | null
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
  /** Typed IDs within reference.source; at most eight. */
  lyricIdentifiers?: { kind: string; id: string }[]
}

/** Query input derived by an adapter; never a track identity. */
export interface LyricMatchSubject {
  title: string
  artists?: string[]
  album?: string | null
  durationMs?: number | null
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
export interface PageRequest {
  cursor: string | null
  limit: number
}
export interface Page<T> {
  items: T[]
  nextCursor: string | null
}
export type MusicErrorCode =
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
  code: MusicErrorCode
  retryAfterMs: number | null
}
export type MusicReadRequest =
  | { operation: 'search'; keyword: string; kind: EntityKind; page: PageRequest }
  | { operation: 'suggestions'; keyword: string }
  | { operation: 'detail'; entity: EntityRef }
  | { operation: 'tracks'; entity: EntityRef; page: PageRequest }
  | { operation: 'artistAlbums' | 'artistTracks'; artist: EntityRef; page: PageRequest }
  | { operation: 'trackInformation'; track: EntityRef }
  | { operation: 'librarySummary' | 'favorites' | 'categories' | 'radar' }
  | { operation: 'favoritesPage'; page: PageRequest }
  | {
      operation: 'libraryCollections'
      kind: Exclude<EntityKind, 'track'>
      filter: string
      page: PageRequest
    }
  | { operation: 'libraryTracks'; page: PageRequest }
  | { operation: 'favoritesTracks'; page: PageRequest }
  | { operation: 'history'; week: boolean; page: PageRequest }
  | {
      operation: 'recommendedPlaylists'
      section: string
      category: string
      order: string
      page: PageRequest
    }
  | { operation: 'recommendedTracks'; kind: string }
export type MusicWriteRequest =
  | { operation: 'setFavorite'; track: EntityRef; liked: boolean }
  | { operation: 'createPlaylist'; name: string; private: boolean }
  | { operation: 'updatePlaylist'; playlist: EntityRef; name: string; description: string }
  | { operation: 'deletePlaylist'; playlist: EntityRef }
  | { operation: 'playlistTrack'; playlist: EntityRef; track: EntityRef; add: boolean }
  | { operation: 'dislike'; track: EntityRef }
export type MusicRequest = MusicReadRequest | MusicWriteRequest
export interface WriteImpact {
  operations: string[]
  entities: EntityRef[]
}
export type MusicResponse =
  | {
      type: 'tracks'
      data: Page<MusicTrack> & { total: number | null; description: string | null }
    }
  | { type: 'entities'; data: Page<MusicEntity> }
  | { type: 'entity'; data: MusicEntity }
  | {
      type: 'detail'
      data: { item: MusicEntity; description: string | null; albumCount: number | null }
    }
  | {
      type: 'summary'
      data: {
        account: AccountRecord
        likedPlaylist: MusicEntity | null
        likedTracks: MusicTrack[]
        likedError: MusicError | null
      }
    }
  | { type: 'favorites'; data: EntityRef[] }
  | { type: 'favoritesPage'; data: Page<EntityRef> }
  | { type: 'suggestions'; data: string[] }
  | {
      type: 'information'
      data: { artists: MusicCredit[]; albumReference: EntityRef | null; publishedAt: number | null }
    }
  | { type: 'categories'; data: { name: string; group: string }[] }
  | { type: 'write'; data: WriteImpact }
export interface SourceDescriptor {
  source: string
  displayName: string
  description?: string
  /** Original platform identities supported for audio resolution; defaults to source. */
  platforms?: string[]
  contractVersion: number
  loginMethods?: { id: string; label: string }[]
  shareLinkTemplates?: Partial<Record<EntityKind, string>>
  capabilities: string[]
}
export interface AdapterSettingsDefinition {
  version: number
  fields: AdapterSettingField[]
}
export interface AdapterSettingField {
  key: string
  title: string
  description: string
  schema: Record<string, unknown>
  default: unknown
  apply: 'live' | 'reload'
  group?: string | null
  editor: AdapterSettingEditor
}
export interface AdapterSettingEditor {
  kind: 'text' | 'textarea' | 'number' | 'slider' | 'switch' | 'select' | 'multiselect' | 'color'
  min?: number | null
  max?: number | null
  step?: number | null
  unit?: string | null
  options: { label: string; value: unknown }[]
}
export interface MusicSourceClient {
  sources(): Promise<SourceDescriptor[]>
  getTrack(reference: EntityRef): Promise<MusicTrack>
  query(
    source: string,
    request: MusicReadRequest
  ): Promise<Exclude<MusicResponse, { type: 'write' }>>
  write(
    source: string,
    request: MusicWriteRequest
  ): Promise<Extract<MusicResponse, { type: 'write' }>>
}
export interface LogoutReport {
  localCleared: boolean
  localError: MusicError | null
  remoteError: MusicError | null
}
export type AccountRequest =
  | { operation: 'beginLogin'; method?: string }
  | { operation: 'profile' | 'logout' }
  | { operation: 'pollLogin'; key: string }
export type ConnectionRequest =
  | { operation: 'begin'; method?: string }
  | { operation: 'poll'; key: string }
  | { operation: 'submit'; key: string; values: Record<string, string> }
export type ConnectionFormField = {
  id: string
  label: string
  kind: 'text' | 'password' | 'url' | 'select'
  required: boolean
  placeholder: string
  options: { label: string; value: string }[]
}
export type AccountPresentation =
  | { type: 'challenge'; data: { key: string; image: string } }
  | { type: 'progress'; data: { code: number; message: string } }
  | { type: 'profile'; data: AccountRecord | null }
  | { type: 'logout'; data: LogoutReport }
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
