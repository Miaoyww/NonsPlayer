export * from './host.js'
export * from './music.js'
export * from './manifest.js'

import type { DiagnosticReportPayload, HostHttpRequest, QuickJsEntry } from './host.js'
import type {
  AccountPresentation,
  AccountRequest,
  AdapterRequestEnvelope,
  AdapterResponseEnvelope,
  BusinessRequest,
  BusinessResponse,
  ConnectionPresentation,
  ConnectionRequest,
  CoverImage,
  CoverRequest,
  CoverResource,
  EntityRef,
  ErrorCode,
  LyricMatchRequest,
  LyricMatchSubject,
  LyricRequest,
  Lyrics,
  MusicError,
  MusicTrack,
  MvCandidate,
  MvResolveRequest,
  MvSearchRequest,
  Page,
  PlaybackReportRequest,
  ResolveRequest,
  ResourceProviderDescriptor,
  ResourceRequest,
  ResourceSearchRequest,
  RuntimeEvent,
  SourceDescriptor,
  WireResource
} from './music.js'

export declare const CONTRACT_VERSION: 3
export declare const ERROR_CODES: ReadonlySet<ErrorCode>

export declare class AdapterError extends Error {
  readonly code: ErrorCode
  readonly retryAfterMs: number | null
  constructor(code: ErrorCode, message?: string, retryAfterMs?: number | null)
}

export declare function ok<T>(data: T): AdapterResponseEnvelope<T>
export declare function err(
  code: ErrorCode | string,
  retryAfterMs?: number | null
): AdapterResponseEnvelope<never>
export declare function normalizeErrorCode(error: unknown): ErrorCode
export declare function parseEnvelope<T = unknown>(rawArgs: unknown): AdapterRequestEnvelope<T>
export declare function createCoverImage(url: string): CoverImage

export interface AdapterCallContext<T = unknown> {
  request: T
  session: AdapterRequestEnvelope<T>['session']
  adapterGeneration: number
  configuration: Record<string, unknown>
}

export interface MusicAdapterHandlers {
  descriptor: SourceDescriptor
  initialize?(): void | Promise<void>
  shutdown?(): void | Promise<void>
  readTrack(ctx: AdapterCallContext<EntityRef>): MusicTrack | Promise<MusicTrack>
  resolvePlayback(ctx: AdapterCallContext<ResolveRequest>): WireResource | Promise<WireResource>
  resolveResource?(ctx: AdapterCallContext<ResourceRequest>): WireResource | Promise<WireResource>
  business?(ctx: AdapterCallContext<BusinessRequest>): BusinessResponse | Promise<BusinessResponse>
  resolveCover?(ctx: AdapterCallContext<CoverRequest>): CoverResource | Promise<CoverResource>
  reportPlayback?(ctx: AdapterCallContext<PlaybackReportRequest>): void | Promise<void>
  searchMvs?(
    ctx: AdapterCallContext<MvSearchRequest>
  ): Page<MvCandidate> | Promise<Page<MvCandidate>>
  resolveMv?(ctx: AdapterCallContext<MvResolveRequest>): WireResource | Promise<WireResource>
  getLyrics?(ctx: AdapterCallContext<LyricRequest>): Lyrics | null | Promise<Lyrics | null>
  lyricMatch?(
    ctx: AdapterCallContext<LyricMatchRequest>
  ): LyricMatchSubject | Promise<LyricMatchSubject>
  prepareLogin?(ctx: AdapterCallContext<unknown>): void | Promise<void>
  account?(
    ctx: AdapterCallContext<AccountRequest>
  ): AccountPresentation | Promise<AccountPresentation>
  connection?(
    ctx: AdapterCallContext<ConnectionRequest>
  ): ConnectionPresentation | Promise<ConnectionPresentation>
  onRuntimeEvent?(event: RuntimeEvent): void | Promise<void>
}

export interface ResourceProviderHandlers {
  descriptor: ResourceProviderDescriptor
  initialize?(): void | Promise<void>
  shutdown?(): void | Promise<void>
  resolveResource(ctx: AdapterCallContext<ResourceRequest>): WireResource | Promise<WireResource>
  searchResources?(
    ctx: AdapterCallContext<ResourceSearchRequest>
  ): Page<MusicTrack> | Promise<Page<MusicTrack>>
}

export declare function defineMusicAdapter(handlers: MusicAdapterHandlers): QuickJsEntry
export declare function defineResourceProvider(handlers: ResourceProviderHandlers): QuickJsEntry

export interface SimpleHttpResponse {
  status: number
  url: string
  headers: Record<string, string>
  setCookies: string[]
  bytes: Uint8Array
  text(): string
  json<T = unknown>(): T
}

export declare function hostHttpRequest(request: HostHttpRequest): Promise<SimpleHttpResponse>

export interface ChunkedStateOptions {
  maxChunkBytes?: number
  maxChunks?: number
}

export declare function readChunkedState<T = unknown>(
  prefix: string,
  options?: ChunkedStateOptions
): Promise<T | null>
export declare function writeChunkedState(
  prefix: string,
  value: unknown,
  options?: ChunkedStateOptions
): Promise<boolean>

export declare function reportDiagnostic(stage: string, code: string, cls?: string): Promise<void>
export declare function reportDiagnosticEvent(entry: DiagnosticReportPayload): Promise<void>
export declare function invalidateCache(paths?: string[]): Promise<void>
