import { animate, useMotionValue } from 'motion/react'
import { useEffect, useRef } from 'react'
import { useMusicNavigation } from '@/features/workspace/music-navigation'
import {
  dismissSettingsSheet,
  isSettingsDrawerDragging,
  settingsDrawerChannel,
  setSettingsDrawerDragging,
  useSettingsDrawerDragging,
  isOpenedFromDrawer
} from '@/features/settings/shell/settings-sheet-state'
import { MOTION_EASE, useGesture, useMotionPolicy } from '@/motion'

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
  const drawerDragging =
    typeof useSettingsDrawerDragging === 'function' ? useSettingsDrawerDragging() : false
  const ref = useRef<HTMLDivElement | null>(null)
  const subpageRef = useRef(isSettingsSubpage)
  subpageRef.current = isSettingsSubpage
  const draggingRef = useRef(drawerDragging)
  draggingRef.current = drawerDragging
  const swipedRef = useRef(false)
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
      const draggingNow =
        draggingRef.current ||
        (typeof isSettingsDrawerDragging === 'function' && isSettingsDrawerDragging())
      node.style.pointerEvents =
        !draggingNow && drawerProgress > 0.001 && !subpageRef.current ? 'auto' : 'none'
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
  }, [isSettingsSubpage, drawerDragging, mode, opacity, tokens.baseMs])

  useGesture({
    ownerId: 'settings-drawer-scrim',
    target: ref,
    enabled: !isSettingsSubpage,
    axis: 'x',
    onStart: () => {
      if (settingsDrawerChannel.value.get() <= 0.001) return
      swipedRef.current = true
      settingsDrawerChannel.stop()
      setSettingsDrawerDragging(true)
    },
    onMove: ({ dx }) => {
      if (!swipedRef.current) return
      const drawer = document.querySelector<HTMLElement>('.settings-sheet')
      const width = Math.max(1, drawer?.offsetWidth || 320)
      const delta = -dx
      settingsDrawerChannel.value.set(1 - Math.max(0, Math.min(1, delta / width)))
    },
    onEnd: ({ dx, velocity, cancelled }) => {
      if (!swipedRef.current) return
      setSettingsDrawerDragging(false)
      window.setTimeout(() => {
        swipedRef.current = false
      }, 0)
      if (!cancelled && (-dx >= 80 || -velocity >= 0.35)) {
        dismissSettingsSheet()
      } else {
        settingsDrawerChannel.animateTo(1, {
          type: 'spring',
          stiffness: 420,
          damping: 34
        })
      }
    }
  })

  return (
    <div
      ref={ref}
      aria-hidden="true"
      className="settings-sheet-backdrop"
      style={{ opacity: 0, pointerEvents: 'none' }}
      onClick={() => {
        if (swipedRef.current) return
        if (!subpageRef.current) dismissSettingsSheet()
      }}
    />
  )
}
