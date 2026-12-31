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
export interface PluginPublicTrack {
  key: string
  title: string
  artist: string
  artists: string[]
  album: string
  durationMs: number
  cover: string
  source: string
  reference?: import('./music').EntityRef
}
export interface PluginPlayerChanged {
  status: string
  playing: boolean
  positionMs: number
  durationMs: number
  updatedAt: number
  revision: number
  track: PluginPublicTrack | null
}
export interface PluginNowPlaying {
  track: PluginPublicTrack
  startedAt: string
}
export interface PluginListeningReport {
  track: PluginPublicTrack
  startedAt: string
  playedMs: number
}
export type PluginRepeatMode = 'off' | 'all' | 'one'
export type PluginPlaybackMode = 'local' | 'stream'
export type PluginCrossfadeCurve = 'linear' | 'equalPower' | 'sCurve'
export type PluginLoudnessMode = 'off' | 'track' | 'album'
export type PluginFilterKind =
  'peak' | 'lowShelf' | 'highShelf' | 'lowPass' | 'highPass' | 'bandPass' | 'notch'
export interface PluginLoudnessOptions {
  mode: PluginLoudnessMode
  targetLufs: number
  preampDb: number
  preventClipping: boolean
}
export interface PluginFilterBand {
  enabled: boolean
  kind: PluginFilterKind
  freqHz: number
  q: number
  gainDb: number
}
export interface PluginAudioDspOptions {
  enabled: boolean
  preampDb?: number
  bands: PluginFilterBand[]
  limiterEnabled: boolean
  limiterCeilingDb: number
  loudness: PluginLoudnessOptions
}
export interface PluginDspSnapshot {
  options: PluginAudioDspOptions
  graphicEq10FreqsHz: number[]
  graphicEq10Q: number
}
export interface PluginLoudnessMetadata {
  key: string
  status: 'ready' | 'unavailable'
  source: 'tag' | 'ebur128' | 'provider' | 'none'
  lufs: number | null
  truePeakDb: number | null
  replayGainDb: number | null
  referenceLufs?: number | null
  albumGainDb: number | null
  trackPeak: number | null
  albumPeak: number | null
}
export interface PluginTransitionEqEnvelope {
  lowCutDb: number
  midCutDb: number
  highCutDb: number
}
export interface PluginTransitionPlan {
  queueRevision: number
  currentKey: string
  nextKey: string
  targetMs: number
  cueMs: number
  overlapMs: number
  curve?: PluginCrossfadeCurve
  outGainDb?: number
  inGainDb?: number
  outEq?: PluginTransitionEqEnvelope | null
  inEq?: PluginTransitionEqEnvelope | null
}
export interface PluginPlaybackOptions {
  fades: boolean
  crossfade: boolean
  crossfadeMs: number
  crossfadeCurve: PluginCrossfadeCurve
  taskbarCover: boolean
  autoplay: boolean
  streamUseSystemProxy: boolean
}
export interface PluginPlayerState {
  sequence: number
  queueRevision: number
  revision: number
  status: string
  index: number | null
  queueLength: number
  positionMs: number
  durationMs: number
  volume: number
  shuffle: boolean
  repeatMode: PluginRepeatMode
  actualQuality: string | null
  playbackMode: PluginPlaybackMode | null
  deviceId: string | null
  playbackOptions: PluginPlaybackOptions
  error: string | null
  track: PluginPublicTrack | null
  upNext: PluginPublicTrack | null
}
export interface PluginQueueChanged {
  sequence: number
  queueRevision: number
  queueLength: number
  index: number | null
  shuffle: boolean
  repeatMode: PluginRepeatMode
  upNext: PluginPublicTrack | null
}
export interface PluginQueueOptions {
  offset?: number
  limit?: number
  includeShuffleOrder?: boolean
}
export interface PluginQueuePage {
  sequence: number
  queueRevision: number
  index: number | null
  total: number
  offset: number
  limit: number
  nextOffset: number | null
  shuffle: boolean
  repeatMode: PluginRepeatMode
  shuffleOrder: number[] | null
  upNext: PluginPublicTrack | null
  items: PluginPublicTrack[]
}
export interface PluginOutputDevice {
  id: string
  name: string
}
export interface PluginOutputDevices {
  deviceId: string | null
  devices: PluginOutputDevice[]
}
export interface PluginWaveformOptions {
  key?: string
  quality?: string
}
export interface PluginWaveformResult {
  key: string
  status: 'ready' | 'unavailable'
  peaks: number[]
}
export type PluginPlayerControlAction =
  | { action: 'pause' | 'resume' | 'toggle' | 'next' | 'previous' | 'stop' }
  | { action: 'seek'; positionMs: number }
  | { action: 'volume'; volume: number }
  | { action: 'shuffle'; queueRevision: number; shuffle: boolean }
  | { action: 'repeat'; queueRevision: number; repeatMode: PluginRepeatMode }
  | { action: 'jump'; queueRevision: number; key?: string; index?: number }
  | { action: 'remove'; queueRevision: number; index: number; key: string }
  | { action: 'clear'; queueRevision: number }
export interface PluginPlayQueueOptions {
  references: import('./music').EntityRef[]
  startIndex?: number
  mode?: 'replace' | 'next'
}
export interface PluginPlayback {
  read(): Promise<PluginPlayerState>
  queue(options?: PluginQueueOptions): Promise<PluginQueuePage>
  devices(): Promise<PluginOutputDevices>
  waveform(options?: PluginWaveformOptions): Promise<PluginWaveformResult>
  dsp(): Promise<PluginDspSnapshot>
  setDsp(options: PluginAudioDspOptions): Promise<PluginAudioDspOptions>
  loudness(key?: string): Promise<PluginLoudnessMetadata>
  transition(): Promise<PluginTransitionPlan | null>
  setTransition(plan: PluginTransitionPlan): Promise<PluginTransitionPlan>
  clearTransition(): Promise<void>
  control(action: PluginPlayerControlAction): Promise<void>
  setDevice(deviceId: string | null): Promise<{ deviceId: string | null }>
  setOptions(patch: Partial<PluginPlaybackOptions>): Promise<PluginPlaybackOptions>
  playQueue(options: PluginPlayQueueOptions): Promise<void>
}
export type PluginAnalysisFormat = 'f32' | 'i16'
export interface PluginAudioAnalysisOpenOptions {
  key?: string
  sampleRate?: 16000 | 22050 | 44100 | 48000
  channels?: 1 | 2
  format?: PluginAnalysisFormat
  startMs?: number
  endMs?: number
  quality?: string
}
export interface PluginAudioAnalysisSession {
  id: number
  key: string
  sampleRate: number
  channels: number
  format: PluginAnalysisFormat
  durationMs: number
  source: 'local' | 'cache' | 'stream'
}
export interface PluginAudioAnalysisChunk {
  id: number
  /** Base64-encoded little-endian PCM frames. */
  data: string
  frames: number
  eof: boolean
}
export interface PluginAudioAnalysis {
  open(options?: PluginAudioAnalysisOpenOptions): Promise<PluginAudioAnalysisSession>
  read(id: number, maxBytes?: number): Promise<PluginAudioAnalysisChunk>
  close(id: number): Promise<void>
}
export interface PluginPlayerEvents {
  subscribePlayerChanged(callback: (event: PluginPlayerChanged) => void): Promise<() => void>
  subscribeNowPlaying(callback: (event: PluginNowPlaying) => void): Promise<() => void>
  subscribeScrobble(callback: (event: PluginListeningReport) => void): Promise<() => void>
  subscribePlayEnded(callback: (event: PluginListeningReport) => void): Promise<() => void>
  subscribeQueueChanged(callback: (event: PluginQueueChanged) => void): Promise<() => void>
}
export interface PluginLyricsData {
  matchScore?: number
  source: string
  format: string
  content: string
  translation: string | null
  romanization?: string | null
}
export interface PluginLyricsSnapshot {
  track: PluginPublicTrack | null
  loading: boolean
  lyrics: PluginLyricsData | null
}
export interface PluginLyrics {
  current(): Promise<PluginLyricsSnapshot>
  subscribe(callback: (snapshot: PluginLyricsSnapshot) => void): Promise<() => void>
}
export interface PluginDialogOptions {
  title: string
  message?: string
  confirmText?: string
  cancelText?: string
  danger?: boolean
}
export interface PluginUi {
  toast(text: string): Promise<void>
  dialog(options: PluginDialogOptions): Promise<boolean>
  openUrl(url: string): Promise<void>
}
export interface PluginCacheInvalidateOptions {
  /** Optional adapter source ID; omit to invalidate the shared plugin track metadata cache. */
  source?: string
  /** Optional logical paths (e.g. 'playlist/123', ['home', 'library']); omit for full source invalidation. */
  paths?: string | string[]
}
export interface PluginCache {
  invalidate(options?: PluginCacheInvalidateOptions): Promise<void>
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
