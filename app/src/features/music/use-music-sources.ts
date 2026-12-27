import { useCallback, useRef, useSyncExternalStore } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { errorText, nativeCall } from '@/lib/player'
import { sourcePreferences } from './source-preferences'
import { createSourceStore, type SourceSnapshot, type SourceStatus } from './source-store'
export type { SourceSnapshot, SourceStatus } from './source-store'
const sources = createSourceStore(
  () =>
    isTauri()
      ? Promise.all([sourcePreferences.get(), nativeCall<SourceStatus[]>('adapter_list')])
      : Promise.resolve([undefined, []]),
  (event, changed) =>
    isTauri() ? listen(event, ({ payload }) => changed(payload)) : Promise.resolve(() => {}),
  errorText
)
export const subscribeMusicSources = sources.subscribe
export const getMusicSourcesSnapshot = sources.getSnapshot
export const refreshMusicSources = sources.refresh

const getCurrentMusicSource = () => sources.getSnapshot().preferences?.current
const getMusicSourcesError = () => sources.getSnapshot().error

export function useMusicSourcesSelector<T>(selector: (snapshot: SourceSnapshot) => T): T {
  const selectorRef = useRef(selector)
  selectorRef.current = selector
  const getSnapshot = useCallback(() => selectorRef.current(sources.getSnapshot()), [])
  return useSyncExternalStore(sources.subscribe, getSnapshot, getSnapshot)
}

export function useCurrentMusicSource(): string | undefined {
  return useSyncExternalStore(sources.subscribe, getCurrentMusicSource, getCurrentMusicSource)
}

export function useMusicSourcesError(): string {
  return useSyncExternalStore(sources.subscribe, getMusicSourcesError, getMusicSourcesError)
}

export function useMusicSources() {
  return {
    ...useSyncExternalStore(sources.subscribe, sources.getSnapshot),
    refresh: sources.refresh
  }
}
