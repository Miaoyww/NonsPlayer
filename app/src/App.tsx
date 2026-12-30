import { AggregateLibraryProvider } from '@/features/aggregate/aggregate-library'
import { MotionPolicyProvider } from '@/motion'
import { Titlebar } from '@/features/workspace/titlebar'
import { DesktopRail } from '@/features/workspace/desktop-rail'
import { LibraryViewProvider } from '@/features/library/music-library/library-view-state'
import { AndroidTitlebar } from '@/features/workspace/android-titlebar'
import { WelcomeTitlebar } from '@/features/onboarding/welcome-titlebar'
import { MusicWorkspace } from '@/features/workspace/music-workspace'
import { MusicOptionsProvider } from '@/features/playback/now-playing/music-options'
import { MusicNavigationProvider } from '@/features/workspace/music-navigation'
import { useState } from 'react'
import { PluginProvider, PluginSlot } from '@/plugins/host'
import { PluginDialogHost } from '@/plugins/plugin-dialog-host'
import { useAndroidWindowLayout } from '@/features/workspace/use-android-window-layout'
import { AndroidMediaLyrics } from '@/features/lyrics/android-media-lyrics'
import { isAndroid } from '@/lib/platform'
import { UpdateProvider } from '@/features/updates/update-provider'
import { DownloadProvider } from '@/features/downloads/download-provider'
import { WelcomePage } from '@/features/onboarding/welcome-page'
import {
  openWelcomeEvent,
  shouldOpenWelcome,
  subscribeWelcomeState
} from '@/features/onboarding/welcome-state'
import { useEffect } from 'react'
import { CloseBehaviorDialog } from '@/features/settings/general/close-behavior-dialog'
import { GlobalSettingsScrim } from '@/features/settings/shell/global-settings-scrim'
import { useAppBootstrap } from '@/lib/app-bootstrap'

function App() {
  useAppBootstrap()
  const [welcomeOpen, setWelcomeOpen] = useState(() => shouldOpenWelcome())
  const [playerPhase, setPlayerPhase] = useState<'closed' | 'entering' | 'open' | 'closing'>(
    'closed'
  )
  const nowPlaying = playerPhase === 'entering' || playerPhase === 'open'
  const playerCovered = playerPhase === 'open'
  useAndroidWindowLayout(playerPhase !== 'closed')
  const setNowPlaying = (value: boolean) =>
    setPlayerPhase((phase) =>
      value ? (phase === 'open' ? 'open' : 'entering') : phase === 'closed' ? 'closed' : 'closing'
    )
  useEffect(() => {
    const open = () => {
      setWelcomeOpen(true)
      setPlayerPhase('closed')
    }
    const syncWelcome = () => {
      setWelcomeOpen(shouldOpenWelcome())
    }
    syncWelcome()
    const stopSetting = subscribeWelcomeState(syncWelcome)
    window.addEventListener(openWelcomeEvent, open)
    return () => {
      stopSetting()
      window.removeEventListener(openWelcomeEvent, open)
    }
  }, [])

  const completeWelcome = () => {
    setWelcomeOpen(false)
    setPlayerPhase('closed')
  }

  return (
    <MotionPolicyProvider>
      <UpdateProvider>
        <CloseBehaviorDialog />
        <PluginDialogHost />
        {isAndroid() && <AndroidMediaLyrics />}
        <MusicOptionsProvider>
          <AggregateLibraryProvider>
            <MusicNavigationProvider>
              <LibraryViewProvider>
                <PluginProvider>
                  <DownloadProvider>
                    <div
                      className={`app-shell relative flex h-dvh overflow-hidden text-foreground ${welcomeOpen ? 'welcome-app-shell flex-col' : isAndroid() ? 'flex-col bg-background' : 'flex-row bg-background'}`}
                    >
                      {welcomeOpen ? (
                        <>
                          <WelcomeTitlebar />
                          <WelcomePage onComplete={completeWelcome} />
                        </>
                      ) : isAndroid() ? (
                        <>
                          <AndroidTitlebar playerMode={nowPlaying} />
                          <MusicWorkspace
                            nowPlaying={nowPlaying}
                            playerVisible={playerPhase !== 'closed'}
                            playerCovered={playerCovered}
                            onNowPlayingChange={setNowPlaying}
                            onPlayerEnterComplete={() =>
                              setPlayerPhase((phase) => (phase === 'entering' ? 'open' : phase))
                            }
                            onPlayerExitComplete={() =>
                              setPlayerPhase((phase) => (phase === 'closing' ? 'closed' : phase))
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
                      ) : (
                        <>
                          <DesktopRail hidden={playerCovered} />
                          <div className="relative flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
                            <Titlebar playerMode={playerCovered} playerActive={nowPlaying} />
                            <MusicWorkspace
                              nowPlaying={nowPlaying}
                              playerVisible={playerPhase !== 'closed'}
                              playerCovered={playerCovered}
                              onNowPlayingChange={setNowPlaying}
                              onPlayerEnterComplete={() =>
                                setPlayerPhase((phase) => (phase === 'entering' ? 'open' : phase))
                              }
                              onPlayerExitComplete={() =>
                                setPlayerPhase((phase) => (phase === 'closing' ? 'closed' : phase))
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
                          </div>
                        </>
                      )}
                    </div>
                    {isAndroid() && !welcomeOpen && <GlobalSettingsScrim />}
                  </DownloadProvider>
                </PluginProvider>
              </LibraryViewProvider>
            </MusicNavigationProvider>
          </AggregateLibraryProvider>
        </MusicOptionsProvider>
      </UpdateProvider>
    </MotionPolicyProvider>
  )
}

export default App
