import { animate, useMotionValue } from 'motion/react'
import { useEffect, useRef } from 'react'
import { useMusicNavigation } from '@/features/workspace/music-navigation'
import {
  dismissSettingsSheet,
  settingsDrawerChannel,
  isOpenedFromDrawer
} from '@/features/settings/shell/settings-sheet-state'
import { MOTION_EASE, useMotionPolicy } from '@/motion'

/**
 * Global scrim for the Android settings drawer.
 * Single driver: opacity is owned purely by Motion (no competing CSS transition).
 * Drops smoothly to 0 with pointer-events none while a settings subpage is pushed
 * so it never covers WorkspacePageLayer; subpage dimming is owned by `pagerScrim`.
 */
export function GlobalSettingsScrim() {
  const { page } = useMusicNavigation()
  const { mode, tokens } = useMotionPolicy()
  const isSettingsSubpage =
    page.view === 'settings' || (page.view === 'accounts' && isOpenedFromDrawer())
  const ref = useRef<HTMLDivElement | null>(null)
  const subpageRef = useRef(isSettingsSubpage)
  subpageRef.current = isSettingsSubpage
  const opacity = useMotionValue(0)

  useEffect(() => {
    return opacity.on('change', (latest) => {
      const node = ref.current
      if (!node) return
      node.style.opacity = String(latest)
    })
  }, [opacity])

  useEffect(() => {
    const syncPointerEvents = (drawerProgress: number) => {
      const node = ref.current
      if (!node) return
      node.style.pointerEvents = drawerProgress > 0.001 && !subpageRef.current ? 'auto' : 'none'
    }
    if (isSettingsSubpage) {
      syncPointerEvents(0)
      if (mode === 'off') {
        opacity.jump(0)
        return
      }
      const controls = animate(opacity, 0, {
        type: 'tween',
        duration: tokens.baseMs / 1000,
        ease: MOTION_EASE.exit
      })
      return () => controls.stop()
    }
    const sync = (drawerProgress: number) => {
      opacity.stop()
      opacity.set(drawerProgress)
      syncPointerEvents(drawerProgress)
    }
    sync(settingsDrawerChannel.value.get())
    return settingsDrawerChannel.value.on('change', sync)
  }, [isSettingsSubpage, mode, opacity, tokens.baseMs])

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
