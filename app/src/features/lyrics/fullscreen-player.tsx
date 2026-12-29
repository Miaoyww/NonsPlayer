import { reportCaughtError } from '@/lib/diagnostics'
import { lazy, Suspense, useEffect, useState } from 'react'
import type { PlaybackNoticeMessage } from '@/features/playback/bar/playback-notice'

export const loadLyricsView = () => import('./lyrics-view')
const LyricsView = lazy(loadLyricsView)

let fullscreenPreloaded = false
export function preloadFullscreenPlayer() {
  if (fullscreenPreloaded) return
  fullscreenPreloaded = true
  void loadLyricsView().catch((error) => reportCaughtError('fullscreen_player.preload', error))
}

function PlayerLoading({ open, onExitComplete }: { open: boolean; onExitComplete: () => void }) {
  useEffect(() => {
    if (!open) onExitComplete()
  }, [open, onExitComplete])
  return open ? (
    <div
      className="now-playing fixed inset-0 z-[35] flex items-center justify-center"
      role="status"
      aria-label="正在加载播放器"
    >
      <span>正在加载播放器…</span>
    </div>
  ) : null
}

export function FullscreenPlayer({
  open,
  onQueue,
  notice,
  onClose,
  onEnterComplete,
  onExitComplete
}: {
  open: boolean
  onQueue: () => void
  notice?: PlaybackNoticeMessage
  onClose: () => void
  onEnterComplete?: () => void
  onExitComplete: () => void
}) {
  const [visited, setVisited] = useState(open)
  useEffect(() => {
    if (open) setVisited(true)
  }, [open])
  if (!open && !visited) return null
  return (
    <Suspense fallback={<PlayerLoading open={open} onExitComplete={onExitComplete} />}>
      <LyricsView
        open={open}
        onQueue={onQueue}
        notice={notice}
        onClose={onClose}
        onEnterComplete={onEnterComplete}
        onExitComplete={onExitComplete}
      />
    </Suspense>
  )
}
