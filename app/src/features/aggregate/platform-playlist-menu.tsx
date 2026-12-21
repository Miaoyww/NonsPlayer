import { reportCaughtError } from '@/lib/diagnostics'
import { useEffect, useRef, useState } from 'react'
import { Menu } from '@base-ui/react/menu'
import { Ellipsis, GitBranch } from 'lucide-react'
import { ActionButton } from '@/components/music/action-button'
import { BatchMenuItem } from '@/components/music/batch-toolbar'
import { optionalCollectionReference } from '@/features/music/references'
import { musicClient } from '@/features/music/client'
import { useMusicNavigation, type MusicCollection } from '@/features/workspace/music-navigation'
import { derivePlaylist } from './playlist-targets'
import { aggregateCollection, useAggregateLibrary } from './aggregate-library'
import type { AccountRef } from '@/features/music/types'

export function PlatformPlaylistMenu({
  collection,
  account,
  onError,
  batch = false,
  onBatch
}: {
  collection: MusicCollection
  account?: AccountRef
  onError: (cause: unknown) => void
  batch?: boolean
  onBatch?: () => void
}) {
  const [busy, setBusy] = useState(false)
  const mounted = useRef(true)
  useEffect(() => {
    mounted.current = true
    return () => {
      mounted.current = false
    }
  }, [])
  const { reload } = useAggregateLibrary()
  const { navigate } = useMusicNavigation()
  const reference = optionalCollectionReference(collection)
  const eligible =
    !!reference &&
    !!account &&
    account.source === reference.source &&
    collection.creatorId === account.id &&
    !collection.liked
  async function derive() {
    if (!eligible || !reference || busy) return
    setBusy(true)
    try {
      const id = await derivePlaylist(reference)
      const current = (await musicClient.currentAccount(reference.source))?.reference
      if (current?.source !== account!.source || current.id !== account!.id)
        throw new Error('账号已变化，请从音乐库打开聚合歌单')
      await reload()
      if (!mounted.current) return
      navigate(
        'aggregate-playlist',
        '',
        aggregateCollection({
          id,
          name: collection.name,
          playlistType: 'aggregate',
          covers: [],
          trackCount: collection.trackCount,
          link: null
        })
      )
    } catch (cause) {
      reportCaughtError('aggregate.platformPlaylist.derive', cause)
      if (mounted.current) onError(cause)
    } finally {
      if (mounted.current) setBusy(false)
    }
  }
  if (!eligible && !onBatch) return null
  return (
    <Menu.Root>
      <Menu.Trigger
        disabled={busy}
        render={
          <ActionButton
            variant="ghost"
            size="icon"
            aria-label="歌单菜单"
            aria-busy={busy}
            title={busy ? '正在派生聚合歌单…' : '歌单菜单'}
          />
        }
      >
        <Ellipsis aria-hidden="true" />
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner className="z-[70]" side="bottom" align="end" sideOffset={6}>
          <Menu.Popup className="song-context-menu" aria-label="歌单操作">
            {onBatch && <BatchMenuItem batch={batch} onClick={onBatch} />}
            {eligible && (
              <Menu.Item
                disabled={busy}
                onClick={() => void derive()}
                title="仅支持当前账号自建的普通歌单"
              >
                <GitBranch aria-hidden="true" />
                派生为聚合歌单
              </Menu.Item>
            )}
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  )
}
