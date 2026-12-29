import type { HostHttpRequest, HostHttpResponse, NonsHost, NonsHostError } from '../types/host.js'

export interface TestHostOptions {
  permissions?: {
    state?: boolean
    credentials?: boolean
  }
  state?: Map<string, string>
  credential?: string | Uint8Array | ArrayBuffer
  http?: (request: HostHttpRequest) => Promise<HostHttpResponse> | HostHttpResponse
  call?: (operation: string, argsJson: string) => Promise<string> | string
}

export interface AdapterTestHost {
  nonsHost: NonsHost
  state: Map<string, string>
  httpCalls: HostHttpRequest[]
  stateCalls: Array<[string, ...string[]]>
  hostCalls: Array<{ operation: string; args: string }>
  publishedCredentials: Array<{ metadata: unknown; data: Uint8Array }>
  activeTimerCount(): number
  clearTimers(): void
  installGlobal(): () => void
}

export declare class MockNonsHostError extends Error implements NonsHostError {
  readonly name: 'NonsHostError'
  readonly code: any
  constructor(code: string, message?: string)
}

export declare function jsonResponse(
  body: unknown,
  extra?: { status?: number; url?: string; headers?: Record<string, string> }
): HostHttpResponse

export declare function binaryResponse(
  bytes: string | Uint8Array | ArrayBuffer,
  extra?: { status?: number; url?: string; contentType?: string; headers?: Record<string, string> }
): HostHttpResponse

export declare function createAdapterTestHost(options?: TestHostOptions): AdapterTestHost

export interface SandboxHandle {
  api: {
    initialize(): Promise<void>
    shutdown(): Promise<void>
    call<T = any>(method: string, args?: unknown): Promise<T>
  }
  host: AdapterTestHost
  context: Record<string, unknown>
  leakedTimerCount(): number
  dispose(): void
}

export declare function loadAdapterInSandbox(
  scriptSource: string,
  options?: TestHostOptions & { host?: AdapterTestHost; filename?: string }
): SandboxHandle
