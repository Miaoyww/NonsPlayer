/**
 * Host QuickJS-NG bridge (`globalThis.nonsHost`) and pre-installed runtime globals.
 */

export type NonsHostErrorCode =
  | 'timeout'
  | 'cancelled'
  | 'network'
  | 'permissionDenied'
  | 'rateLimited'
  | 'staleContext'
  | 'invalidData'
  | 'unauthenticated'
  | 'notFound'
  | 'regionRestricted'
  | 'unsupported'
  | 'sourceUnavailable'
  | 'internal'

export interface NonsHostError extends Error {
  readonly name: 'NonsHostError'
  readonly code: NonsHostErrorCode
}

export interface HostHttpHeaderObject {
  name: string
  value: string
}

export type HostHttpHeadersInput =
  Record<string, string> | Array<[string, string]> | HostHttpHeaderObject[]

export interface HostHttpRequest {
  url: string
  method?: string
  headers?: HostHttpHeadersInput
  body?: string | Uint8Array | ArrayBuffer
  followRedirects?: boolean
  /** 0 waits without a host deadline; positive values set an explicit deadline in ms. */
  timeoutMs?: number
  /** Optional caller-chosen ID used with `nonsHost.httpCancel(requestId)`. */
  requestId?: string
  /** Optional response size cap in bytes (errors unless `truncate: true`). */
  maxBytes?: number
  /** When true with `maxBytes`, stop reading at `maxBytes` and return `truncated: true` instead of failing. */
  truncate?: boolean
}

export interface HostHttpResponse {
  status: number
  url: string
  headers: Array<[string, string]>
  body: Uint8Array
  truncated?: boolean
}

export type HostWebSocketEvent =
  { kind: 'binary'; socket: number; data: Uint8Array } | { kind: 'closed'; socket: number }

export type DiagnosticLevel = 'info' | 'warn' | 'error'

/**
 * Structured payload for `nonsHost.call('diagnostic.report', payload)`.
 * Legacy `{ stage, class, code }` remains accepted by the host.
 * Never include credentials, cookies, URLs, raw payloads, or account/device IDs.
 */
export interface DiagnosticReportPayload {
  level?: DiagnosticLevel
  operation: string
  ok?: boolean
  message?: string
}

export interface NonsHost {
  sleep(ms?: number): Promise<void>
  utf8Encode(text: string): Uint8Array
  utf8Decode(input: Uint8Array | ArrayBuffer | ArrayBufferView | string): string
  /** Secure random bytes (max 65536 bytes per call). */
  randomBytes(length: number): Uint8Array
  /** Monotonic milliseconds since instance start. */
  monotonicMs(): number
  /**
   * High-level host operations (e.g. `diagnostic.report`, `cache.invalidate`).
   * Accepts a JSON string or plain object; returns a JSON string.
   */
  call(operation: string, args?: string | Record<string, unknown>): Promise<string>
  httpRequest(request: HostHttpRequest): Promise<HostHttpResponse>
  /** Cancels an in-flight `httpRequest` registered with the same `requestId`. */
  httpCancel(requestId: string): boolean
  websocketOpen(url: string, protocol?: string, timeoutMs?: number): Promise<number>
  websocketSend(socket: number, data: string | Uint8Array | ArrayBuffer): Promise<void>
  websocketClose(socket: number): Promise<void>
  nextEvent(timeoutMs?: number): Promise<HostWebSocketEvent | null>
  credentialRead(): Promise<Uint8Array>
  credentialInvalidate(): Promise<void>
  credentialReplace(data: string | Uint8Array | ArrayBuffer): Promise<void>
  credentialPublish(metadataJson: string, data: string | Uint8Array | ArrayBuffer): Promise<void>
  stateGet(key: string): Promise<string | null>
  stateSet(key: string, value: string): Promise<void>
}

export interface QuickJsEntry {
  initialize?(): void | Promise<void>
  shutdown?(): void | Promise<void>
  call(method: string, rawArgs: string): unknown | Promise<unknown>
}

declare global {
  // eslint-disable-next-line no-var
  var nonsHost: NonsHost
  // eslint-disable-next-line no-var
  var NonsHostError: {
    new (code: NonsHostErrorCode | string, message?: string): NonsHostError
    prototype: NonsHostError
  }
}
