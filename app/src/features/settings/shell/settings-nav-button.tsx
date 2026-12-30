import { useEffect, useRef } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { Settings } from 'lucide-react'
import { motion } from 'motion/react'
import { Button } from '@/components/ui/button'
import { useMusicNavigation } from '@/features/workspace/music-navigation'
import { reportCaughtError } from '@/lib/diagnostics'
import { nativeCall } from '@/lib/player'
import { cn } from '@/lib/utils'
import { useMotionPolicy } from '@/motion'

export function SettingsNavButton() {
  const { page, navigate } = useMusicNavigation()
  const navigateRef = useRef(navigate)
  navigateRef.current = navigate
  const { mode: motionMode } = useMotionPolicy()
  const reducedMotion = motionMode === 'off'
  const selected = page.view === 'settings'

  useEffect(() => {
    if (!isTauri()) return
    let disposed = false
    let stop: (() => void) | undefined
    const openSettings = () => {
      navigateRef.current('settings', 'general')
    }
    void listen('open-settings', openSettings)
      .then(async (unlisten) => {
        if (disposed) unlisten()
        else {
          stop = unlisten
          const pending = await nativeCall<{ settings: boolean; shortcut: string | null }>(
            'main_webview_ready'
          )
          if (disposed) return
          if (pending.settings) openSettings()
          if (pending.shortcut)
            window.dispatchEvent(
              new CustomEvent('resume-playback-shortcut', { detail: pending.shortcut })
            )
        }
      })
      .catch((cause) =>
        reportCaughtError('app/src/features/settings/shell/settings-nav-button.tsx', cause)
      )
    return () => {
      disposed = true
      stop?.()
    }
  }, [])

  useEffect(() => {
    const handler = (event: Event) => {
      const id = (event as CustomEvent<string>).detail
      if (typeof id !== 'string') return
      navigateRef.current('settings', `plugins/${id}`)
    }
    window.addEventListener('plugin-open-configuration', handler)
    return () => window.removeEventListener('plugin-open-configuration', handler)
  }, [])

  return (
    <Button
      variant="ghost"
      size="icon-sm"
      className={cn(
        'titlebar-settings rounded-lg',
        selected && 'text-[var(--music-accent)] hover:text-[var(--music-accent)]'
      )}
      aria-label="设置"
      aria-current={selected ? 'page' : undefined}
      title="设置"
      onClick={() => {
        if (!selected) navigate('settings', 'general')
      }}
    >
      <motion.span
        className="flex items-center justify-center"
        whileHover={reducedMotion ? undefined : { rotate: 45 }}
        transition={{ duration: 0.2 }}
      >
        <Settings aria-hidden="true" />
      </motion.span>
    </Button>
  )
}
