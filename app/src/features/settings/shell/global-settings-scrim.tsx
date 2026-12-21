import { useEffect, useRef } from 'react'
import { useMusicNavigation } from '@/features/workspace/music-navigation'
import {
  dismissSettingsSheet,
  isSettingsDrawerDragging,
  settingsDrawerChannel
} from '@/features/settings/shell/settings-sheet-state'

/**
 * Global scrim for the Android settings drawer.
 * Stays at z-index 59 (below the drawer at 60) while the drawer is active,
 * and drops to opacity 0 with pointer-events none while a settings subpage
 * is pushed so it never covers WorkspacePageLayer (z-index 10/20).
 * The subpage's underlying dimming is owned by `pagerScrim` (z-index 5).
 */
export function GlobalSettingsScrim() {
  const { page } = useMusicNavigation()
  const isSettingsSubpage = page.view === 'settings'
  const ref = useRef<HTMLDivElement | null>(null)
  const subpageRef = useRef(isSettingsSubpage)
  subpageRef.current = isSettingsSubpage

  useEffect(() => {
    const sync = (drawerProgress: number) => {
      const node = ref.current
      if (!node) return
      const dragging = isSettingsDrawerDragging()
      node.style.transition = dragging ? 'none' : 'opacity 180ms ease'
      const opacity = subpageRef.current ? 0 : drawerProgress
      node.style.opacity = String(opacity)
      node.style.pointerEvents =
        drawerProgress > 0.001 && !subpageRef.current ? 'auto' : 'none'
    }
    sync(settingsDrawerChannel.value.get())
    return settingsDrawerChannel.value.on('change', sync)
  }, [isSettingsSubpage])

  return (
    <div
      ref={ref}
      aria-hidden="true"
      className="settings-sheet-backdrop"
      style={{ opacity: 0, pointerEvents: 'none' }}
      onClick={() => {
        if (!subpageRef.current) dismissSettingsSheet()
      }}
    />
  )
}
