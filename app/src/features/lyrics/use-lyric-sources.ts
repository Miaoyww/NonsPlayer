import { reportCaughtError } from '@/lib/diagnostics'
import { useEffect, useSyncExternalStore } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { errorText, nativeCall } from '@/lib/player'

export interface LyricSources {
  localSource: 'online' | 'local'
  amll: boolean
  qq: boolean
  adapters: boolean
  disabledAdapters: string[]
}
function normalizeLyricSources(value: Partial<LyricSources>): LyricSources {
  return {
    localSource: value.localSource === 'local' ? 'local' : 'online',
    amll: value.amll ?? true,
    qq: value.qq ?? true,
    adapters: value.adapters ?? true,
    disabledAdapters: Array.isArray(value.disabledAdapters) ? value.disabledAdapters : []
  }
}
const listeners = new Set<() => void>()
let state = {
  sources: {
    localSource: 'online',
    amll: true,
    qq: true,
    adapters: true,
    disabledAdapters: []
  } as LyricSources,
  ready: false,
  busy: false,
  error: ''
}
let initial: Promise<void> | undefined
export const getLyricSources = () => state.sources
const subscribe = (fn: () => void) => {
  listeners.add(fn)
  return () => {
    listeners.delete(fn)
  }
}
function update(value: Partial<typeof state>) {
  state = { ...state, ...value }
  listeners.forEach((fn) => fn())
}

export async function setLyricSources(sources: LyricSources) {
  if (state.busy || !state.ready || !isTauri()) return
  update({ busy: true, error: '' })
  try {
    await nativeCall('set_lyric_sources', { sources })
    update({ sources })
  } catch (cause) {
    reportCaughtError('app/src/features/lyrics/use-lyric-sources.ts', cause)

    update({ error: errorText(cause) })
  } finally {
    update({ busy: false })
  }
}

export function useLyricSources() {
  const value = useSyncExternalStore(subscribe, () => state)
  useEffect(() => {
    if (!isTauri()) return
    initial ??= nativeCall<LyricSources>('lyric_sources')
      .then((sources) =>
        update({ sources: normalizeLyricSources(sources), ready: true, error: '' })
      )
      .catch((cause) => {
        reportCaughtError('app/src/features/lyrics/use-lyric-sources.ts', cause)

        initial = undefined
        update({ error: errorText(cause) })
      })
  }, [])
  useEffect(() => {
    if (!isTauri()) return
    let disposed = false
    let unlisten: (() => void) | undefined
    void listen<LyricSources>('lyric-sources-changed', ({ payload }) =>
      update({ sources: normalizeLyricSources(payload) })
    )
      .then((fn) => {
        if (disposed) fn()
        else unlisten = fn
      })
      .catch((cause) => reportCaughtError('app/src/features/lyrics/use-lyric-sources.ts', cause))
    return () => {
      disposed = true
      unlisten?.()
    }
  }, [])
  return { ...value, setSources: setLyricSources }
}
