import { reportCaughtError } from '@/lib/diagnostics'
import { lazy, Suspense, useEffect, useRef, useState, type ComponentType } from 'react'
import type { PlaybackNoticeMessage } from '@/features/playback/bar/playback-notice'

interface FullscreenPlayerProps {
  open: boolean
  onQueue: () => void
  notice?: PlaybackNoticeMessage
  onClose: () => void
  onEnterComplete?: () => void
  onExitComplete: () => void
}

type LyricsViewComponent = ComponentType<FullscreenPlayerProps>

let resolvedLyricsView: LyricsViewComponent | null = null
let loadingLyricsView: Promise<{ default: LyricsViewComponent }> | null = null

export const loadLyricsView = () => {
  if (!loadingLyricsView) {
    loadingLyricsView = import('./lyrics-view').then(
      (module) => {
        resolvedLyricsView = module.default
        return module
      },
      (error) => {
        loadingLyricsView = null
        throw error
      }
    )
  }
  return loadingLyricsView
}
const LazyLyricsView = lazy(loadLyricsView)

let fullscreenPreloaded = false
export function preloadFullscreenPlayer() {
  if (fullscreenPreloaded) return
  fullscreenPreloaded = true
  void loadLyricsView().catch((error) => reportCaughtError('fullscreen_player.preload', error))
}

function PlayerLoadingFallback({
  open,
  onExitComplete
}: {
  open: boolean
  onExitComplete: () => void
}) {
  useEffect(() => {
    if (!open) onExitComplete()
  }, [open, onExitComplete])
  return null
}

function MountedFullscreenPlayer(props: FullscreenPlayerProps) {
  const readyViewRef = useRef<LyricsViewComponent | null | undefined>(undefined)
  if (readyViewRef.current === undefined) {
    readyViewRef.current = resolvedLyricsView
  }
  const ReadyView = readyViewRef.current
  if (ReadyView) {
    return <ReadyView {...props} />
  }
  return (
    <Suspense
      fallback={<PlayerLoadingFallback open={props.open} onExitComplete={props.onExitComplete} />}
    >
      <LazyLyricsView {...props} />
    </Suspense>
  )
}

export function FullscreenPlayer(props: FullscreenPlayerProps) {
  const [visited, setVisited] = useState(props.open)
  useEffect(() => {
    if (props.open) setVisited(true)
  }, [props.open])
  if (!props.open && !visited) return null
  return <MountedFullscreenPlayer {...props} />
}
