import { useCallback, useEffect, useMemo, useState } from 'react'
import { reportCaughtError } from '@/lib/diagnostics'
import { useAccountAdapters, type AccountAdapter } from '@/features/account/use-account-adapters'
import type { AccountRecord, SourceDescriptor } from '@/features/music/types'

export interface LocalMediaLibraryProvider {
  key: 'local'
  kind: 'local'
  id: 'local'
  name: string
}

export interface AdapterMediaLibraryProvider {
  key: string
  kind: 'adapter'
  id: string
  source: string
  name: string
  descriptor: SourceDescriptor
  account: AccountRecord | null
  capabilities: readonly string[]
}

export type MediaLibraryProvider = LocalMediaLibraryProvider | AdapterMediaLibraryProvider
export type MediaLibraryTab = 'song' | 'favorite' | 'artist' | 'album' | 'playlist'

export const LOCAL_MEDIA_LIBRARY_PROVIDER: LocalMediaLibraryProvider = {
  key: 'local',
  kind: 'local',
  id: 'local',
  name: '本机'
}

const selectionKey = 'nons-media-library-provider-v1'

function readSelection() {
  try {
    return globalThis.localStorage?.getItem(selectionKey) || 'local'
  } catch (cause) {
    reportCaughtError('media-library.provider.read', cause, { level: 'warn' })
    return 'local'
  }
}

function writeSelection(key: string) {
  try {
    globalThis.localStorage?.setItem(selectionKey, key)
  } catch (cause) {
    reportCaughtError('media-library.provider.write', cause, { level: 'warn' })
  }
}

export function providerIdentity(provider: MediaLibraryProvider) {
  return provider.kind === 'local'
    ? 'local'
    : `${provider.key}:${provider.account?.reference.id ?? ''}`
}

export function mediaLibraryTabKinds(provider: MediaLibraryProvider) {
  if (provider.kind === 'local')
    return ['song', 'artist', 'album', 'playlist'] as const satisfies readonly MediaLibraryTab[]
  return [
    'song',
    ...(provider.capabilities.includes('favoritesRead') ? (['favorite'] as const) : []),
    'artist',
    'album',
    'playlist'
  ] as const satisfies readonly MediaLibraryTab[]
}

export function mediaLibraryProviders(adapters: AccountAdapter[]): MediaLibraryProvider[] {
  const list: MediaLibraryProvider[] = [LOCAL_MEDIA_LIBRARY_PROVIDER]
  for (const item of adapters) {
    const { descriptor } = item
    if (!descriptor.capabilities.includes('mediaLibrary')) continue
    if (!item.enabled) continue
    if (descriptor.capabilities.includes('account') && !item.current) continue
    list.push({
      key: `adapter:${descriptor.source}`,
      kind: 'adapter',
      id: descriptor.source,
      source: descriptor.source,
      name: descriptor.displayName,
      descriptor,
      account: item.current,
      capabilities: descriptor.capabilities
    })
  }
  return list
}

export function useMediaLibraryProviders() {
  const { adapters, loading, error } = useAccountAdapters()
  const providers = useMemo(() => mediaLibraryProviders(adapters), [adapters])
  return { providers, loading, error }
}

export function useMediaLibraryProvider(providers: MediaLibraryProvider[], loading: boolean) {
  const [selectedKey, setSelectedKey] = useState(readSelection)
  useEffect(() => {
    if (!loading && selectedKey !== 'local' && !providers.some((item) => item.key === selectedKey))
      setSelectedKey('local')
  }, [loading, providers, selectedKey])
  const selected = providers.find((item) => item.key === selectedKey)
  const pending = !selected && selectedKey !== 'local' && loading
  const provider = selected ?? (pending ? null : LOCAL_MEDIA_LIBRARY_PROVIDER)
  const select = useCallback((next: MediaLibraryProvider) => {
    setSelectedKey(next.key)
    writeSelection(next.key)
  }, [])
  return { provider, select, pending }
}
