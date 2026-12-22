import { AggregateLibraryProvider } from '@/features/aggregate/aggregate-library'
import { MotionPolicyProvider } from '@/motion'
import { Titlebar } from '@/features/workspace/titlebar'
import { AndroidTitlebar } from '@/features/workspace/android-titlebar'
import { WelcomeTitlebar } from '@/features/onboarding/welcome-titlebar'
import { MusicWorkspace } from '@/features/workspace/music-workspace'
import { MusicOptionsProvider } from '@/features/playback/now-playing/music-options'
import { MusicNavigationProvider } from '@/features/workspace/music-navigation'
import { AccountProvider } from '@/features/account/account'
import { useState } from 'react'
import { PluginProvider, PluginSlot } from '@/plugins/host'
import { useAndroidWindowLayout } from '@/features/workspace/use-android-window-layout'
import { AndroidMediaLyrics } from '@/features/lyrics/android-media-lyrics'
import { isAndroid } from '@/lib/platform'
import { UpdateProvider } from '@/features/updates/update-provider'
import { DownloadProvider } from '@/features/downloads/download-provider'
import { WelcomePage } from '@/features/onboarding/welcome-page'
import { hasCompletedWelcome, openWelcomeEvent } from '@/features/onboarding/welcome-state'
import { useEffect } from 'react'
import { CloseBehaviorDialog } from '@/features/settings/general/close-behavior-dialog'
import { GlobalSettingsScrim } from '@/features/settings/shell/global-settings-scrim'
import { NonsAccountProvider } from '@/features/account/nons-account-store'
import { NonsSyncProvider } from '@/features/account/nons-sync-store'

function App() {
  const [welcomeOpen, setWelcomeOpen] = useState(() => !hasCompletedWelcome())
  const [playerPhase, setPlayerPhase] = useState<'closed' | 'open' | 'closing'>('closed')
  const nowPlaying = playerPhase === 'open'
  useAndroidWindowLayout(playerPhase !== 'closed')
  const setNowPlaying = (value: boolean) =>
    setPlayerPhase((phase) => (value ? 'open' : phase === 'closed' ? 'closed' : 'closing'))
  useEffect(() => {
    const open = () => {
      setWelcomeOpen(true)
      setPlayerPhase('closed')
    }
    window.addEventListener(openWelcomeEvent, open)
    return () => window.removeEventListener(openWelcomeEvent, open)
  }, [])

  const completeWelcome = () => {
    setWelcomeOpen(false)
    setPlayerPhase('closed')
  }

  return (
    <MotionPolicyProvider>
      <UpdateProvider>
        <CloseBehaviorDialog />
        {isAndroid() && <AndroidMediaLyrics />}
        <NonsAccountProvider>
          <NonsSyncProvider>
            <AccountProvider>
              <MusicOptionsProvider>
                <AggregateLibraryProvider>
                  <MusicNavigationProvider>
                    <PluginProvider>
                      <DownloadProvider>
                        <div
                          className={`app-shell relative flex h-dvh flex-col overflow-hidden text-foreground ${welcomeOpen ? 'welcome-app-shell' : 'bg-background'} ${nowPlaying ? 'now-playing' : ''}`}
                        >
                          {welcomeOpen ? (
                            <>
                              <WelcomeTitlebar />
                              <WelcomePage onComplete={completeWelcome} />
                            </>
                          ) : (
                            <>
                              {isAndroid() ? (
                                <AndroidTitlebar playerMode={nowPlaying} />
                              ) : (
                                <Titlebar
                                  playerMode={nowPlaying}
                                  onBack={() => setNowPlaying(false)}
                                />
                              )}
                              <MusicWorkspace
                                nowPlaying={nowPlaying}
                                playerVisible={playerPhase !== 'closed'}
                                onNowPlayingChange={setNowPlaying}
                                onPlayerExitComplete={() =>
                                  setPlayerPhase((phase) =>
                                    phase === 'closing' ? 'closed' : phase
                                  )
                                }
                              />
                              <div
                                className="pointer-events-none absolute inset-x-0 top-16 z-50 flex flex-col items-center gap-2"
                                aria-hidden={playerPhase !== 'closed'}
                                style={{
                                  visibility: playerPhase !== 'closed' ? 'hidden' : undefined
                                }}
                              >
                                <PluginSlot name="main.overlay" />
                              </div>
                            </>
                          )}
                        </div>
                        {isAndroid() && !welcomeOpen && <GlobalSettingsScrim />}
                      </DownloadProvider>
                    </PluginProvider>
                  </MusicNavigationProvider>
                </AggregateLibraryProvider>
              </MusicOptionsProvider>
            </AccountProvider>
          </NonsSyncProvider>
        </NonsAccountProvider>
      </UpdateProvider>
    </MotionPolicyProvider>
  )
}

export default App
