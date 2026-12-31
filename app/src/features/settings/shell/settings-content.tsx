import { GeneralPage } from '../pages/general'
import { PersonalizationPage } from '../pages/personalization'
import { PlaybackPage } from '../pages/playback'
import { EqualizerPage } from '../pages/equalizer'
import { DownloadPage } from '../pages/download'
import { DownloadManagerContent } from '@/features/downloads/download-dialog'
import { LyricsPage } from '../pages/lyrics'
import { LocalLibraryPage } from '../pages/local-library'
import { AdaptersPage } from '../pages/adapters'
import { PluginsPage } from '../pages/plugins'
import { ShortcutsPage } from '../pages/shortcuts'
import { AboutPage } from '../pages/about'
import { NetworkServicePage } from '../network-service/network-service-page'
import { LogsPage } from '../pages/logs'
import type { Theme } from '../appearance/use-theme'
import type { SettingsSection } from './settings-sections'
import { version } from '../../../../package.json'

export function SettingsContent({
  section,
  theme,
  onThemeChange,
  pluginId,
  adapterSource
}: {
  section: SettingsSection
  theme: Theme
  onThemeChange: (theme: Theme) => void
  pluginId?: string
  adapterSource?: string
}) {
  switch (section) {
    case 'general':
      return <GeneralPage />
    case 'personalization':
      return <PersonalizationPage theme={theme} onThemeChange={onThemeChange} />
    case 'playback':
      return <PlaybackPage />
    case 'equalizer':
      return <EqualizerPage />
    case 'network-services':
      return <NetworkServicePage />
    case 'download-manager':
      return <DownloadManagerContent embedded />
    case 'download':
      return <DownloadPage />
    case 'lyrics':
      return <LyricsPage />
    case 'local-library':
      return <LocalLibraryPage />
    case 'adapters':
      return <AdaptersPage initialAdapterSource={adapterSource} />
    case 'plugins':
      return <PluginsPage initialPluginId={pluginId} />
    case 'shortcuts':
      return <ShortcutsPage />
    case 'logs':
      return <LogsPage />
    case 'about':
      return <AboutPage version={version} />
  }
}
