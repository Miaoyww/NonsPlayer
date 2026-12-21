import { useEffect, useRef, useSyncExternalStore } from 'react'
import { globalOverlayStack, OVERLAY_PRIORITY } from './overlay-stack'

export { globalOverlayStack, OVERLAY_PRIORITY, OverlayStack } from './overlay-stack'

/**
 * Register a mounted overlay/sheet/dialog in the global LIFO stack.
 * Automatically removes itself on unmount and keeps `onDismiss` fresh via ref.
 */
export function useOverlayLayer({
  id,
  active,
  priority = OVERLAY_PRIORITY.dialog,
  onDismiss
}: {
  id: string
  active: boolean
  priority?: number
  onDismiss: () => void
}) {
  const dismissRef = useRef(onDismiss)
  dismissRef.current = onDismiss

  useEffect(() => {
    if (!active) return
    return globalOverlayStack.push({
      id,
      priority,
      onDismiss: () => dismissRef.current()
    })
  }, [id, active, priority])
}

/** Returns true when `id` is currently the top-most active overlay layer. */
export function useIsTopOverlay(id: string): boolean {
  return useSyncExternalStore(
    (cb) => globalOverlayStack.subscribe(cb),
    () => globalOverlayStack.isTop(id),
    () => false
  )
}
