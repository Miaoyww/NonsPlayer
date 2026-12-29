import type {
  HostHttpRequest,
  HostHttpResponse,
  NonsHostError,
  PluginNonsHost
} from '../backend.js'

export interface PluginTestHostOptions {
  storage?: Map<string, unknown>
  http?: (request: HostHttpRequest) => Promise<HostHttpResponse> | HostHttpResponse
  call?: (operation: string, argsJson: string) => Promise<string> | string
}

export interface PluginTestHost {
  nonsHost: PluginNonsHost
  storage: Map<string, unknown>
  events: Array<{ event: string; payload: unknown }>
  httpCalls: HostHttpRequest[]
  hostCalls: Array<{ operation: string; args: string }>
  activeTimerCount(): number
  clearTimers(): void
}

export declare class MockNonsHostError extends Error implements NonsHostError {
  readonly name: 'NonsHostError'
  readonly code: any
  constructor(code: string, message?: string)
}

export declare function createPluginTestHost(options?: PluginTestHostOptions): PluginTestHost

export interface PluginSandboxHandle {
  api: {
    initialize(): Promise<void>
    shutdown(): Promise<void>
    call<T = any>(method: string, args?: unknown): Promise<T>
  }
  host: PluginTestHost
  context: Record<string, unknown>
  activeTimerCount(): number
  dispose(): void
}

export declare function loadPluginBackendInSandbox(
  scriptSource: string,
  options?: PluginTestHostOptions & { host?: PluginTestHost; filename?: string }
): PluginSandboxHandle
