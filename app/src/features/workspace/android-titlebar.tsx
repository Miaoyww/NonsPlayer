import { SettingsDialog } from '@/features/settings/shell/settings-dialog'
import { useMusicNavigation } from '@/features/workspace/music-navigation'
import { usePrimaryMusicPage } from './use-primary-music-page'

/**
 * Reserves status-bar safe-area clearance and keeps the settings drawer
 * mounted for left-edge swipes on primary tabs without showing a top header bar.
 */
export function AndroidTitlebar({ playerMode = false }: { playerMode?: boolean }) {
  const primaryPage = usePrimaryMusicPage()
  const { navigate } = useMusicNavigation()
  return (
    <header className="android-titlebar">
      {!playerMode && primaryPage && (
        <SettingsDialog
          onOpenPage={(section = '') =>
            section === 'accounts' ? navigate('accounts') : navigate('settings', section)
          }
          onOpenRecognition={() => navigate('recognize')}
          trigger={<span hidden aria-hidden="true" />}
        />
      )}
    </header>
  )
}
