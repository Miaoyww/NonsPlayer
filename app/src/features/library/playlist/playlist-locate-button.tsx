import { LoaderCircle, Locate } from 'lucide-react'
import { ActionButton } from '@/components/music/action-button'
import { useCollectionSearchClear } from '@/features/library/collection/collection-content'

export function PlaylistLocateButton({
  visible,
  locating,
  onLocate
}: {
  visible: boolean
  locating: boolean
  onLocate: () => void | Promise<void>
}) {
  const clearSearch = useCollectionSearchClear()
  if (!visible) return null
  return (
    <ActionButton
      variant="secondary"
      size="icon-lg"
      className="playlist-locate-button"
      disabled={locating}
      aria-label="定位当前播放歌曲"
      title="定位当前播放歌曲"
      onClick={() => {
        clearSearch?.()
        void onLocate()
      }}
    >
      {locating ? (
        <LoaderCircle className="animate-spin" aria-hidden="true" />
      ) : (
        <Locate aria-hidden="true" />
      )}
    </ActionButton>
  )
}
