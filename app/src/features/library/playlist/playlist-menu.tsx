import { Dialog } from '@base-ui/react/dialog'
import { Menu } from '@base-ui/react/menu'
import { Ellipsis } from 'lucide-react'
import { Fragment, useEffect, useId, useRef, useState } from 'react'
import { ActionButton } from '@/components/music/action-button'
import { Cover } from '@/components/music/cover'
import { MobileSheetMenuItem } from '@/components/music/mobile-sheet-menu-item'
import { useAccountProfile } from '@/features/account/account'
import { aggregateCollection, useAggregateLibrary } from '@/features/aggregate/aggregate-library'
import { derivePlaylist } from '@/features/aggregate/playlist-targets'
import {
  CollectionMenuIcon,
  collectionMenuItems,
  useCollectionActions,
  type CollectionMenuItem
} from '@/features/library/collection/collection-actions'
import { musicClient } from '@/features/music/client'
import { optionalCollectionReference } from '@/features/music/references'
import { useMusicSources } from '@/features/music/use-music-sources'
import { useMusicNavigation, type MusicCollection } from '@/features/workspace/music-navigation'
import { reportCaughtError } from '@/lib/diagnostics'
import { isAndroid } from '@/lib/platform'
import { OVERLAY_PRIORITY, useOverlayLayer } from '@/motion'

export function PlaylistActionMenu({
  collection,
  items,
  disabled = false,
  compact = false
}: {
  collection: MusicCollection
  items: CollectionMenuItem[]
  disabled?: boolean
  compact?: boolean
}) {
  const [open, setOpen] = useState(false)
  const overlayId = useId()
  useOverlayLayer({
    id: `playlist-menu-sheet-${overlayId}`,
    active: isAndroid() && open,
    priority: OVERLAY_PRIORITY.sheet,
    onDismiss: () => setOpen(false)
  })
  if (!items.length) return null
  const trigger = (
    <ActionButton
      variant="ghost"
      size={compact ? 'icon-sm' : 'icon'}
      className={compact ? 'library-cover-more' : undefined}
      aria-label="歌单菜单"
      aria-busy={disabled}
      title="歌单菜单"
      disabled={disabled}
    />
  )
  if (isAndroid()) {
    return (
      <Dialog.Root open={open} onOpenChange={setOpen}>
        <Dialog.Trigger render={trigger}>
          <Ellipsis aria-hidden="true" />
        </Dialog.Trigger>
        <Dialog.Portal>
          <Dialog.Backdrop className="song-sheet-backdrop" />
          <Dialog.Popup className="song-bottom-sheet" aria-label={`${collection.name} 的歌单操作`}>
            <div className="song-sheet-handle" aria-hidden="true" />
            <div className="song-sheet-track">
              <Cover cover={collection.cover} className="song-sheet-cover" />
              <div className="song-sheet-track-info">
                <p className="song-sheet-track-title" title={collection.name}>
                  {collection.name}
                </p>
                <p className="song-sheet-track-artist">
                  {collection.subtitle || '歌单'} · {collection.trackCount} 首
                </p>
              </div>
            </div>
            <div className="song-sheet-menu" role="menu" aria-label="歌单操作">
              {items.map((entry) => (
                <Fragment key={entry.id}>
                  {entry.separatorBefore && <div role="separator" />}
                  <MobileSheetMenuItem
                    className={entry.destructive ? 'song-menu-remove' : undefined}
                    disabled={entry.disabled}
                    onClick={() => {
                      setOpen(false)
                      entry.onClick()
                    }}
                  >
                    <CollectionMenuIcon icon={entry.icon} />
                    {entry.label}
                  </MobileSheetMenuItem>
                </Fragment>
              ))}
            </div>
          </Dialog.Popup>
        </Dialog.Portal>
      </Dialog.Root>
    )
  }
  return (
    <Menu.Root>
      <Menu.Trigger disabled={disabled} render={trigger}>
        <Ellipsis aria-hidden="true" />
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner className="z-[70]" side="bottom" align="end" sideOffset={6}>
          <Menu.Popup className="song-context-menu" aria-label="歌单操作">
            {items.map((entry) => (
              <Fragment key={entry.id}>
                {entry.separatorBefore && <Menu.Separator />}
                <Menu.Item
                  className={entry.destructive ? 'song-menu-remove' : undefined}
                  disabled={entry.disabled}
                  onClick={entry.onClick}
                >
                  <CollectionMenuIcon icon={entry.icon} />
                  {entry.label}
                </Menu.Item>
              </Fragment>
            ))}
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  )
}

export function PlaylistMenu({
  collection,
  busy = false,
  batch = false,
  onBatch,
  onError,
  compact = false
}: {
  collection: MusicCollection
  busy?: boolean
  batch?: boolean
  onBatch?: () => void
  onError?: (cause: unknown) => void
  compact?: boolean
}) {
  const actions = useCollectionActions()
  const profile = useAccountProfile(collection.reference?.source)
  const { statuses } = useMusicSources()
  const { reload } = useAggregateLibrary()
  const { navigate } = useMusicNavigation()
  const [deriveBusy, setDeriveBusy] = useState(false)
  const mounted = useRef(true)
  useEffect(() => {
    mounted.current = true
    return () => {
      mounted.current = false
    }
  }, [])
  const reference = optionalCollectionReference(collection)
  const account = profile?.reference
  const eligible =
    !!reference &&
    !!account &&
    account.source === reference.source &&
    collection.creatorId === account.id &&
    !collection.liked
  async function derive() {
    if (!eligible || !reference || deriveBusy) return
    setDeriveBusy(true)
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
      const report = onError ?? actions.onError
      if (mounted.current) report?.(cause)
    } finally {
      if (mounted.current) setDeriveBusy(false)
    }
  }
  const items = collectionMenuItems({
    item: collection,
    busy,
    actions,
    profile,
    statuses,
    batch: onBatch ? { active: batch, onBatch } : undefined,
    derive: eligible ? { busy: deriveBusy, onDerive: () => void derive() } : undefined
  })
  return (
    <PlaylistActionMenu
      collection={collection}
      items={items}
      disabled={deriveBusy}
      compact={compact}
    />
  )
}
