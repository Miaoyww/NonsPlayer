import { SettingsDialog } from '@/features/settings/shell/settings-dialog'
import { useMusicNavigation } from '@/features/workspace/music-navigation'
import { usePrimaryMusicPage } from './use-primary-music-page'

/**
 * Reserves status-bar safe-area clearance and keeps the settings drawer
 * mounted across page changes so it can finish its exit transition on subpages.
 * Edge-swipe opening is disabled while a player surface owns the workspace or
 * while a non-primary page is active.
 */
export function AndroidTitlebar({ playerMode = false }: { playerMode?: boolean }) {
  const primaryPage = usePrimaryMusicPage()
  const { navigate } = useMusicNavigation()
  return (
    <header className="android-titlebar">
      <SettingsDialog
        openEnabled={!playerMode && primaryPage}
        onOpenPage={(section = '') => navigate('settings', section)}
        trigger={<span hidden aria-hidden="true" />}
      />
    </header>
  )
}
