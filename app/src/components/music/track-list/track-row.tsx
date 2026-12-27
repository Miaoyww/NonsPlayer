import { memo, useCallback, useMemo, type ReactNode } from 'react'
import { Ellipsis, Heart, ListPlus } from 'lucide-react'
import { reportCaughtError } from '@/lib/diagnostics'
import { errorNotices } from '@/features/playback/recovery/error-notices'
import { Checkbox } from '@/components/ui/checkbox'
import { favoriteNotificationMeta, onlineReference } from '@/features/music/references'
import { TrackAlbum } from '@/components/music/music-links'
import { errorText, formatTime, type Track } from '@/lib/player'
import { ActionButton } from '@/components/music/action-button'
import { TrackCoverButton } from '@/components/music/track-cover-button'
import { PlayingIndicator } from '@/components/music/playing-indicator'
import { useTrackFavorite } from '@/features/account/account'
import { SongContextMenu } from '@/components/music/song-actions'
import { MobileSongMenuSheet } from '@/components/music/mobile-song-sheet'
import { TrackIdentity, TrackSourceLabel } from '@/components/music/track-identity'
import type { useInterfaceDensity } from '@/features/settings/appearance/use-interface-density'

export interface TrackExtraColumn {
  label: string
  className?: string
  render: (track: Track, index: number) => ReactNode
}

export interface TrackSelection {
  keys: ReadonlySet<string>
  onToggle: (key: string, checked: boolean) => void
  onToggleAll: (keys: string[], checked: boolean) => void
  onVisibleChange?: (keys: string[]) => void
}

export interface TrackRowProps {
  track: Track
  index: number
  rowIndex: number
  rowKey: string
  offset: number
  mobile: boolean
  cardMode: ReturnType<typeof useInterfaceDensity>[0]
  busy: boolean
  current: boolean
  showLikes: boolean
  showDuration: boolean
  selection?: TrackSelection
  extraColumns: TrackExtraColumn[]
  renderSource?: (track: Track) => ReactNode
  hasRemove: boolean
  hasRemoveFromSource: boolean
  removeLabel?: string
  removeFromSourceLabel?: string
  hasAppend: boolean
  dragSource: boolean
  dragEdge?: 'before' | 'after'
  dragOffset?: number
  measureRow?: (node: HTMLTableRowElement | null) => void
  onPlayIndex: (playIndex: number) => void
  onDoubleClickIndex: (playIndex: number) => void
  onMenuOpenChange: (open: boolean) => void
  onRemoveTrack?: (track: Track, index: number) => void | Promise<unknown>
  onRemoveTrackFromSource?: (track: Track, index: number) => void | Promise<unknown>
  onAppendTrack?: (track: Track) => void
  isRowClickSuppressed: () => boolean
}

export const TrackRow = memo(function TrackRow({
  track,
  index,
  rowIndex,
  offset,
  mobile,
  cardMode,
  busy,
  current,
  showLikes,
  showDuration,
  selection,
  extraColumns,
  renderSource,
  hasRemove,
  hasRemoveFromSource,
  removeLabel,
  removeFromSourceLabel,
  hasAppend,
  dragSource,
  dragEdge,
  dragOffset,
  measureRow,
  onPlayIndex,
  onDoubleClickIndex,
  onMenuOpenChange,
  onRemoveTrack,
  onRemoveTrackFromSource,
  onAppendTrack,
  isRowClickSuppressed
}: TrackRowProps) {
  const reference = onlineReference(track)
  const favorite = useTrackFavorite(
    showLikes ? reference?.source : undefined,
    showLikes ? reference?.id : undefined
  )
  const showLikeButton = Boolean(showLikes && reference && favorite.signedIn)
  const coverSize = cardMode === 'compact' ? 36 : mobile || cardMode === 'mobile' ? 40 : 44
  const handlePlay = useCallback(() => onPlayIndex(rowIndex), [onPlayIndex, rowIndex])
  const handleRemove = useMemo(
    () => (hasRemove && onRemoveTrack ? () => onRemoveTrack(track, index) : undefined),
    [hasRemove, onRemoveTrack, track, index]
  )
  const handleRemoveFromSource = useMemo(
    () =>
      hasRemoveFromSource && onRemoveTrackFromSource
        ? () => onRemoveTrackFromSource(track, index)
        : undefined,
    [hasRemoveFromSource, onRemoveTrackFromSource, track, index]
  )
  const handleDoubleClick = useCallback(
    (event: React.MouseEvent<HTMLTableRowElement>) => {
      if (mobile) return
      const control = (event.target as HTMLElement).closest(
        'button, a, input, select, textarea, [role="button"], [role="checkbox"]'
      )
      if (event.button !== 0 || (control && control !== event.currentTarget)) return
      event.preventDefault()
      onDoubleClickIndex(rowIndex)
    },
    [mobile, onDoubleClickIndex, rowIndex]
  )
  const handleClick = useCallback(
    (event: React.MouseEvent<HTMLTableRowElement>) => {
      if (
        (event.target as HTMLElement).closest(
          'button, a, input, [role="button"], [role="checkbox"], .track-menu-cell'
        )
      )
        return
      if (isRowClickSuppressed()) return
      // On a finger a tap means "play this row from this list"; the
      // double-click queue semantics stay desktop-only.
      if (mobile) onPlayIndex(rowIndex)
    },
    [isRowClickSuppressed, mobile, onPlayIndex, rowIndex]
  )
  const handleKeyDown = useCallback(
    (event: React.KeyboardEvent<HTMLTableRowElement>) => {
      if (event.target !== event.currentTarget) return
      if (event.key === 'Enter') {
        event.preventDefault()
        onDoubleClickIndex(rowIndex)
      }
    },
    [onDoubleClickIndex, rowIndex]
  )
  const handleToggleLike = useCallback(() => {
    if (showLikeButton) {
      void favorite.toggle(favoriteNotificationMeta(track)).catch((cause) => {
        reportCaughtError('app/src/components/music/track-list.tsx:toggleLike', cause)
        errorNotices.push(errorText(cause))
      })
    }
  }, [favorite, showLikeButton, track])

  return (
    <SongContextMenu
      track={track}
      onOpenChange={onMenuOpenChange}
      onPlay={handlePlay}
      busy={busy}
      onRemove={handleRemove}
      onRemoveFromSource={handleRemoveFromSource}
      removeLabel={removeLabel}
      removeFromSourceLabel={removeFromSourceLabel}
      render={
        <tr
          ref={measureRow}
          data-index={rowIndex}
          onDoubleClick={handleDoubleClick}
          onClick={handleClick}
          onKeyDown={handleKeyDown}
          className="track-row group"
          data-current={current}
          aria-current={current ? 'true' : undefined}
          data-drag-source={dragSource ? 'true' : undefined}
          data-drag-edge={dragEdge}
          style={
            dragSource && dragOffset !== undefined
              ? { transform: `translate3d(0, ${dragOffset}px, 0)` }
              : undefined
          }
        />
      }
    >
      {(!mobile || selection) && (
        <td className="text-center tabular-nums text-muted-foreground">
          {selection ? (
            <Checkbox
              aria-label={`选择 ${track.title}`}
              className="mx-auto"
              disabled={busy}
              checked={selection.keys.has(track.key)}
              onClick={(event) => event.stopPropagation()}
              onCheckedChange={(checked) => selection.onToggle(track.key, checked)}
            />
          ) : current ? (
            <PlayingIndicator />
          ) : (
            offset + rowIndex + 1
          )}
        </td>
      )}
      <td className="track-identity-cell pr-4">
        <TrackIdentity
          track={track}
          mode={cardMode}
          cover={
            <TrackCoverButton
              track={track}
              disabled={busy}
              onClick={handlePlay}
              className="track-cover"
              playClassName="track-cover-play"
              coverSize={coverSize}
            />
          }
        />
      </td>
      {!mobile && (
        <td className="pr-4 text-muted-foreground" title={track.album}>
          <div className="track-album-text">
            <TrackAlbum track={track} />
          </div>
        </td>
      )}
      {!mobile && (
        <td className="pr-3">
          {renderSource ? renderSource(track) : <TrackSourceLabel track={track} />}
        </td>
      )}
      {showLikes && (
        <td>
          {showLikeButton && (
            <ActionButton
              variant="ghost"
              size="icon-sm"
              className="track-like"
              data-liked={favorite.status === 'liked'}
              aria-pressed={favorite.status === 'unknown' ? undefined : favorite.status === 'liked'}
              aria-busy={favorite.pending || favorite.refreshing}
              disabled={
                busy ||
                !favorite.signedIn ||
                favorite.status === 'unknown' ||
                favorite.pending ||
                favorite.canToggle === false
              }
              aria-label={
                favorite.status === 'unknown'
                  ? `收藏状态待确认 ${track.title}`
                  : `${favorite.status === 'liked' ? '取消喜欢' : '喜欢'} ${track.title}`
              }
              title={
                !favorite.signedIn
                  ? '登录后收藏歌曲'
                  : favorite.status === 'unknown' && favorite.refreshing
                    ? '正在读取收藏状态'
                    : favorite.error
                      ? `${favorite.status === 'unknown' ? '收藏状态待确认；' : ''}收藏状态读取失败：${favorite.error}；可在歌曲菜单重新读取。`
                      : favorite.status === 'unknown'
                        ? '收藏状态待确认，可在歌曲菜单重新读取。'
                        : favorite.stale
                          ? '收藏状态可能已过期，可在歌曲菜单重新读取。'
                          : favorite.canToggle === false
                            ? '收藏状态（此来源仅支持读取）'
                            : '喜欢 / 取消喜欢'
              }
              onClick={handleToggleLike}
            >
              {favorite.status === 'unknown' ? (
                <Ellipsis aria-hidden="true" />
              ) : (
                <Heart aria-hidden="true" />
              )}
            </ActionButton>
          )}
        </td>
      )}
      {showDuration && (
        <td className="tabular-nums text-muted-foreground">
          {track.durationMs > 0 ? formatTime(track.durationMs) : '—'}
        </td>
      )}
      {extraColumns.map((column) => (
        <td key={column.label} className="tabular-nums text-muted-foreground">
          {column.render(track, index)}
        </td>
      ))}
      {hasAppend && onAppendTrack && (
        <td>
          <ActionButton
            variant="ghost"
            size="icon-sm"
            disabled={busy}
            aria-label={`下一首播放 ${track.title}`}
            title="下一首播放"
            onClick={() => onAppendTrack(track)}
          >
            <ListPlus aria-hidden="true" />
          </ActionButton>
        </td>
      )}
      {mobile && (
        <td
          className="track-menu-cell"
          onClick={(event) => event.stopPropagation()}
          onDoubleClick={(event) => event.stopPropagation()}
          onPointerDown={(event) => event.stopPropagation()}
        >
          <MobileSongMenuSheet
            track={track}
            busy={busy}
            onRemove={handleRemove}
            removeLabel={removeLabel}
            onRemoveFromSource={handleRemoveFromSource}
            removeFromSourceLabel={removeFromSourceLabel}
          />
        </td>
      )}
    </SongContextMenu>
  )
})
