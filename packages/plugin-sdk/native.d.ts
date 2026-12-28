/** Controlled cross-platform local IPC (Windows Named Pipes / Unix Domain Sockets). */
export interface PluginIpcReadOptions {
  maxBytes?: number
  timeoutMs?: number
}
export interface PluginIpcReadResult {
  /** Base64-encoded bytes read from the channel. */
  data: string
  eof: boolean
}
export interface PluginIpc {
  connect(name: string): Promise<{ id: number }>
  read(id: number, options?: PluginIpcReadOptions): Promise<PluginIpcReadResult>
  write(id: number, data: string): Promise<{ bytes: number }>
  close(id: number): Promise<void>
}
export interface PluginRuntimeInfo {
  platform: 'windows' | 'macos' | 'linux' | 'android' | string
  arch: string
  pid: number
}
export interface PluginRuntime {
  info(): Promise<PluginRuntimeInfo>
}
/** Desktop capabilities explicitly authorized per plugin (window:manage is Windows-only). */
export interface PluginProcessOptions {
  program: string
  args?: string[]
  cwd?: string
}
export interface PluginProcessStatus {
  id: number
  pid: number
  state: 'running' | 'exited' | 'terminated'
  exitCode: number | null
}
export interface PluginProcessOutput {
  data: string
  cursor: number
  nextCursor: number
  total: number
  dropped: number
  eof: boolean
  error: string | null
}
export interface PluginProcesses {
  spawn(options: PluginProcessOptions): Promise<{ id: number; pid: number }>
  get(id: number): Promise<PluginProcessStatus>
  read(
    id: number,
    stream: 'stdout' | 'stderr',
    cursor?: number,
    maxBytes?: number
  ): Promise<PluginProcessOutput>
  write(id: number, data: string): Promise<{ queuedBytes: number }>
  closeStdin(id: number): Promise<void>
  terminate(id: number): Promise<void>
  dispose(id: number): Promise<void>
}
export interface PluginWindowUpdate {
  title?: string
  width?: number
  height?: number
  x?: number
  y?: number
  alwaysOnTop?: boolean
  ignoreCursorEvents?: boolean
}
export interface PluginWindowOptions extends PluginWindowUpdate {
  transparent?: boolean
  decorations?: boolean
  /** Initial visibility; defaults to true. */
  visible?: boolean
}
export interface PluginWindows {
  open(id: string, options?: PluginWindowOptions): Promise<{ id: string; label: string }>
  update(id: string, options: PluginWindowUpdate): Promise<void>
  show(id: string): Promise<void>
  hide(id: string): Promise<void>
  close(id: string): Promise<void>
  startDragging(id: string): Promise<void>
}
