/**
 * QuickJS functional plugin backend types & runtime helpers (`@nonsplayer/plugin-sdk/backend`).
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

export type HostHttpHeadersInput =
  Record<string, string> | Array<[string, string]> | Array<{ name: string; value: string }>

export interface HostHttpRequest {
  url: string
  method?: string
  headers?: HostHttpHeadersInput
  body?: string | Uint8Array | ArrayBuffer
  followRedirects?: boolean
  timeoutMs?: number
}

export interface HostHttpResponse {
  status: number
  url: string
  headers: Array<[string, string]>
  body: Uint8Array
}

export interface PluginNonsHost {
  sleep(ms?: number): Promise<void>
  utf8Encode(text: string): Uint8Array
  utf8Decode(input: Uint8Array | ArrayBuffer | ArrayBufferView | string): string
  randomBytes(length: number): Uint8Array
  monotonicMs(): number
  /**
   * Invokes any desktop plugin Host Capability (e.g. `storage.get`, `player.read`,
   * `ipc.connect`, `process.spawn`, `events.emit`, `diagnostic.report`).
   * Accepts a JSON string or plain object; returns a JSON string.
   */
  call(operation: string, args?: string | Record<string, unknown>): Promise<string>
  /** Binary HTTP request bridged through the shared host HTTP pool and plugin cancellation scope. */
  httpRequest(request: HostHttpRequest): Promise<HostHttpResponse>
}

export interface QuickJsPluginEntry {
  initialize?(): void | Promise<void>
  shutdown?(): void | Promise<void>
  call(method: string, rawArgs: string): unknown | Promise<unknown>
}

export type PluginMethodHandler<TArgs = unknown, TResult = unknown> = (
  args: TArgs
) => TResult | Promise<TResult>

export interface PluginBackendDefinition {
  initialize?(): void | Promise<void>
  shutdown?(): void | Promise<void>
  /** Custom RPC methods invoked from frontend `usePluginBackend().call(method, args)`. */
  methods?: Record<string, PluginMethodHandler<any, any>>
  /** Host event handlers keyed by event name (with or without `event:` prefix). */
  events?: Record<string, PluginMethodHandler<any, void>>
  /** Fallback handler when a method is not listed in `methods` or `events`. */
  fallback?(method: string, args: unknown): unknown | Promise<unknown>
}

export declare function definePluginBackend(definition: PluginBackendDefinition): QuickJsPluginEntry
export declare function callHost<T = unknown>(
  operation: string,
  args?: Record<string, unknown> | string
): Promise<T>
export declare function emitPluginEvent(event: string, payload?: unknown): Promise<void>
export declare function reportDiagnostic(operation: string, message: string): Promise<void>

declare global {
  // eslint-disable-next-line no-var
  var nonsHost: PluginNonsHost
  // eslint-disable-next-line no-var
  var NonsHostError: {
    new (code: NonsHostErrorCode | string, message?: string): NonsHostError
    prototype: NonsHostError
  }
}
