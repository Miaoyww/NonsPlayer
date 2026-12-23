import { Unlink } from 'lucide-react'
import { ActionButton } from '@/components/music/action-button'
import { ErrorNotice } from '@/components/error-notice'
import type { CollectionMenuItem } from '@/features/library/collection/collection-actions'
import { CollectionHeader } from '@/features/library/collection/collection-header'
import { PlaylistActionMenu } from '@/features/library/playlist/playlist-menu'
import { useMusicNavigation } from '@/features/workspace/music-navigation'
import { aggregateCollection, type AggregatePlaylist } from './aggregate-library'
import { AggregateCover } from './aggregate-cover'
import { usePlaylistSync } from './sync-control'

export function AggregateHeader({
  playlist,
  busy,
  onPlay,
  onEdit,
  onBatch,
  batch = false
}: {
  playlist: AggregatePlaylist
  busy: boolean
  onPlay: () => void
  onEdit: (operation: 'rename' | 'delete' | 'unlink') => void
  onBatch?: () => void
  batch?: boolean
}) {
  const { navigate } = useMusicNavigation()
  const sync = usePlaylistSync(playlist.id, !!playlist.link)
  const menuItems: CollectionMenuItem[] = []
  if (onBatch) {
    menuItems.push({
      id: 'batch',
      label: batch ? '完成批量操作' : '批量操作',
      icon: 'batch',
      onClick: onBatch
    })
  }
  if (!playlist.link) {
    menuItems.push({
      id: 'rename',
      label: '修改名称',
      icon: 'edit',
      onClick: () => onEdit('rename')
    })
  } else {
    menuItems.push(
      {
        id: 'origin',
        label: '查看原歌单',
        icon: 'external',
        onClick: () =>
          navigate('collection', '', {
            ...aggregateCollection(playlist),
            id: playlist.link!.reference.id,
            localId: undefined,
            reference: playlist.link!.reference,
            bypassAggregate: true
          })
      },
      {
        id: 'refresh',
        label: '从原歌单更新',
        icon: 'refresh',
        disabled: sync.starting || sync.progress?.running,
        onClick: () => void sync.start(true)
      }
    )
    if (sync.progress?.running) {
      menuItems.push({
        id: 'cancel',
        label: '取消更新',
        icon: 'cancel',
        onClick: () => void sync.cancel()
      })
    }
  }
  menuItems.push({
    id: 'delete',
    label: '删除本机歌单',
    icon: 'delete',
    destructive: true,
    separatorBefore: !!playlist.link,
    onClick: () => onEdit('delete')
  })
  return (
    <>
      <CollectionHeader
        collection={{ ...aggregateCollection(playlist), subtitle: '' }}
        kindLabel="聚合歌单"
        total={playlist.trackCount}
        status={
          playlist.link && (
            <span role="status">
              {sync.progress?.running
                ? `正在从原歌单读取 ${sync.progress.count} 首…`
                : playlist.link.lastSuccess
                  ? `${new Date(playlist.link.lastSuccess * 1000).toLocaleString()} 从原歌单更新`
                  : '尚未更新'}
            </span>
          )
        }
        busy={busy}
        disabled={busy || !playlist.trackCount}
        onPlay={onPlay}
        cover={<AggregateCover playlist={playlist} className="library-detail-cover" />}
        actions={
          <>
            {playlist.link && (
              <ActionButton variant="outline" disabled={busy} onClick={() => onEdit('unlink')}>
                <Unlink aria-hidden="true" />
                解除关联
              </ActionButton>
            )}
            <PlaylistActionMenu
              collection={aggregateCollection(playlist)}
              items={menuItems}
              disabled={busy}
            />
          </>
        }
      />
      {playlist.link && (sync.error || playlist.link.error) && (
        <div className="mb-4 text-xs" role="status">
          <ErrorNotice error={sync.error ?? playlist.link.error ?? undefined} />
        </div>
      )}
    </>
  )
}
