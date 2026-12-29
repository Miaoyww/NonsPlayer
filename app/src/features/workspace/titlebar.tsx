import { reportCaughtError } from '@/lib/diagnostics'
import { ErrorNotice } from '@/components/error-notice'
import { useEffect, useState, type MouseEvent } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { getCurrentWindow } from '@tauri-apps/api/window'
import type { UnlistenFn } from '@tauri-apps/api/event'
import {
  ChevronLeft,
  ChevronRight,
  ChevronDown,
  Copy,
  Mic,
  Maximize,
  Minus,
  PanelRightClose,
  PanelRightOpen,
  Square,
  Search,
  X
} from 'lucide-react'
import { Button } from '@/components/ui/button'
import { SettingsDialog } from '@/features/settings/shell/settings-dialog'
import { ToolsDialog } from '@/features/tools/tools-dialog'
import { DownloadProgressButton } from '@/features/downloads/download-progress-button'
import { AccountMenu } from '@/features/account/account-menu'
import { useMusicNavigation } from '@/features/workspace/music-navigation'
import { MusicSearch } from '@/features/search/music-search'
import { usePlugins } from '@/plugins/host'
import { isAndroid, isMacos } from '@/lib/platform'
import { usePrimaryMusicPage } from './use-primary-music-page'
import { MusicNavigationItems } from './music-navigation-items'
import { globalOverlayStack } from '@/motion'
import { setPanelHidden, usePanelHidden } from '@/features/lyrics/panel-visibility'

export function Titlebar({
  playerMode = false,
  onBack
}: {
  playerMode?: boolean
  onBack?: () => void
}) {
  const { plugins, loaded } = usePlugins()
  const hasTools = plugins.some(
    (plugin) =>
      loaded.has(plugin.manifest.id) &&
      plugin.manifest.contributes.navigation.some((item) => item.category === 'tool')
  )
  const native = isTauri() && !isAndroid()
  const macos = native && isMacos()
  const primaryPage = usePrimaryMusicPage()
  const { navigate, back, forward, canBack, canForward } = useMusicNavigation()
  const [maximized, setMaximized] = useState(false)
  const [fullscreen, setFullscreen] = useState(false)
  const [panelHidden] = usePanelHidden()
  const [focused, setFocused] = useState(true)
  const [error, setError] = useState<string | null>(null)

  useEffect(() => {
    if (!native) return
    const appWindow = getCurrentWindow()
    let disposed = false
    const listeners: UnlistenFn[] = []
    const retain = (unlisten: UnlistenFn) => {
      if (disposed) unlisten()
      else listeners.push(unlisten)
    }
    const updateMaximized = async () => {
      const value = await appWindow.isMaximized()
      if (!disposed) setMaximized(value)
    }
    const updateFullscreen = async () => {
      const value = await appWindow.isFullscreen()
      if (!disposed) setFullscreen(value)
    }
    void updateMaximized().catch((cause) =>
      reportCaughtError('app/src/features/workspace/titlebar.tsx', cause)
    )
    void updateFullscreen().catch((cause) =>
      reportCaughtError('app/src/features/workspace/titlebar.tsx', cause)
    )
    void appWindow
      .isFocused()
      .then((value) => {
        if (!disposed) setFocused(value)
      })
      .catch((cause) => reportCaughtError('app/src/features/workspace/titlebar.tsx', cause))
    void appWindow
      .onResized(() => {
        void updateMaximized().catch((cause) =>
          reportCaughtError('app/src/features/workspace/titlebar.tsx', cause)
        )
        void updateFullscreen().catch((cause) =>
          reportCaughtError('app/src/features/workspace/titlebar.tsx', cause)
        )
      })
      .then(retain)
      .catch((cause) => reportCaughtError('app/src/features/workspace/titlebar.tsx', cause))
    void appWindow
      .onFocusChanged(({ payload }) => {
        if (!disposed) setFocused(payload)
      })
      .then(retain)
      .catch((cause) => reportCaughtError('app/src/features/workspace/titlebar.tsx', cause))
    return () => {
      disposed = true
      listeners.forEach((unlisten) => unlisten())
    }
  }, [native])

  async function windowAction(
    action:
      | 'minimize'
      | 'toggleMaximize'
      | 'toggleFullscreen'
      | 'exitFullscreen'
      | 'close'
      | 'startDragging'
  ) {
    if (!native) return
    try {
      setError(null)
      const appWindow = getCurrentWindow()
      if (action === 'toggleFullscreen' || action === 'exitFullscreen') {
        await appWindow.setFullscreen(action === 'toggleFullscreen' ? !fullscreen : false)
        setFullscreen(await appWindow.isFullscreen())
      } else if (action === 'startDragging') {
        if (fullscreen) {
          await appWindow.setFullscreen(false)
          setFullscreen(await appWindow.isFullscreen())
        }
        await appWindow.startDragging()
      } else {
        await appWindow[action]()
      }
      if (action === 'toggleMaximize') setMaximized(await appWindow.isMaximized())
    } catch (cause) {
      reportCaughtError(`window.${action}`, cause)
      setError('窗口操作失败，请重试。')
    }
  }

  function drag(event: MouseEvent<HTMLDivElement>) {
    if (event.button !== 0) return
    void windowAction(event.detail === 2 ? 'toggleMaximize' : 'startDragging')
  }

  useEffect(() => {
    if (!native || (!playerMode && !fullscreen)) return
    const keydown = (event: KeyboardEvent) => {
      const target = event.target as Element | null
      if (
        typeof target?.closest === 'function' &&
        target.closest('[role="dialog"], [role="alertdialog"]')
      )
        return
      const editing =
        typeof target?.closest === 'function' &&
        target.closest(
          'input, textarea, select, [contenteditable]:not([contenteditable="false"]), [role="textbox"], [role="combobox"], [role="slider"], [role="spinbutton"], [data-shortcut-recorder]'
        )
      const fullscreenShortcut =
        playerMode &&
        event.code === 'KeyF' &&
        !event.isComposing &&
        !event.defaultPrevented &&
        !event.ctrlKey &&
        !event.metaKey &&
        !event.altKey &&
        !editing
      const exitShortcut = fullscreen && event.key === 'Escape'
      if (!exitShortcut && !fullscreenShortcut) return
      event.preventDefault()
      event.stopPropagation()
      void windowAction(fullscreenShortcut ? 'toggleFullscreen' : 'exitFullscreen')
    }
    window.addEventListener('keydown', keydown, true)
    return () => window.removeEventListener('keydown', keydown, true)
  }, [fullscreen, native, playerMode])

  useEffect(() => {
    if (!playerMode) setPanelHidden(false)
  }, [playerMode])

  if (playerMode && isAndroid()) return null

  return (
    <>
      <header
        className={`titlebar relative z-10 shrink-0 select-none items-center ${playerMode ? 'flex h-[68px] bg-transparent' : 'glass-surface grid h-12 grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)]'}`}
        data-focused={focused}
        data-player-mode={playerMode}
        data-subpage={isAndroid() && !primaryPage && !playerMode}
      >
        {isAndroid() && (
          <SettingsDialog
            onOpenPage={(section = '') => navigate('settings', section)}
            onOpenRecognition={() => navigate('recognize')}
          />
        )}
        <div className={`flex h-full min-w-0 ${playerMode ? 'flex-1' : 'items-center'}`}>
          <div
            className={`flex h-full min-w-0 items-center gap-2.5 ${
              playerMode ? 'flex-1' : 'pr-1'
            } ${macos ? 'pl-[78px]' : playerMode ? '' : 'pl-4'}`}
            onMouseDown={playerMode ? drag : undefined}
          >
            {playerMode ? (
              <>
                <Button
                  autoFocus
                  variant="ghost"
                  size="icon-lg"
                  className="now-playing-back"
                  aria-label="返回音乐"
                  title="返回音乐"
                  onMouseDown={(event) => event.stopPropagation()}
                  onClick={() => {
                    if (isAndroid() && globalOverlayStack.dismissTop()) return
                    onBack?.()
                  }}
                >
                  <ChevronDown aria-hidden="true" />
                </Button>
                <Button
                  variant="ghost"
                  size="icon-sm"
                  className="titlebar-control"
                  aria-label={panelHidden ? '显示右侧面板' : '隐藏右侧面板'}
                  aria-pressed={panelHidden}
                  title={panelHidden ? '显示右侧面板' : '隐藏右侧面板'}
                  onMouseDown={(event) => event.stopPropagation()}
                  onClick={() => setPanelHidden(!panelHidden)}
                >
                  {panelHidden ? (
                    <PanelRightOpen aria-hidden="true" />
                  ) : (
                    <PanelRightClose aria-hidden="true" />
                  )}
                </Button>
              </>
            ) : null}
          </div>

          {!playerMode && !isAndroid() && (
            <>
              <div className="flex items-center gap-1">
                {macos && <AccountMenu align="start" />}
                <Button
                  variant="ghost"
                  size="icon-sm"
                  aria-label="后退"
                  disabled={!canBack}
                  onClick={back}
                >
                  <ChevronLeft aria-hidden="true" />
                </Button>
                <Button
                  variant="ghost"
                  size="icon-sm"
                  aria-label="前进"
                  disabled={!canForward}
                  onClick={forward}
                >
                  <ChevronRight aria-hidden="true" />
                </Button>
              </div>
              {!macos && (
                <>
                  <MusicSearch />
                  <Button
                    variant="ghost"
                    size="icon-sm"
                    className="ml-1"
                    aria-label="听歌识曲"
                    title="听歌识曲"
                    onClick={() => navigate('recognize')}
                  >
                    <Mic aria-hidden="true" />
                  </Button>
                </>
              )}
              <div className="h-full min-w-2 flex-1" onMouseDown={drag} />
            </>
          )}
        </div>
        {!playerMode && (
          <nav aria-label="音乐导航" className="flex shrink-0 items-center gap-1">
            <MusicNavigationItems />
          </nav>
        )}
        <div className="flex h-full min-w-0 items-center justify-end pl-3">
          {!playerMode && <div className="h-full min-w-0 flex-1" onMouseDown={drag} />}
          {!playerMode && macos && <MusicSearch className="mr-1" align="end" />}
          <div className="flex h-full shrink-0 items-center gap-1 pr-1.5">
            <div className={playerMode ? 'hidden' : 'flex items-center gap-1'}>
              {!isAndroid() && macos && (
                <Button
                  variant="ghost"
                  size="icon-sm"
                  aria-label="听歌识曲"
                  title="听歌识曲"
                  onClick={() => navigate('recognize')}
                >
                  <Mic aria-hidden="true" />
                </Button>
              )}
              {!isAndroid() && !macos && <AccountMenu />}
              <DownloadProgressButton />
              {isAndroid() && !playerMode && (
                <Button
                  variant="ghost"
                  size="icon-lg"
                  aria-label="搜索音乐"
                  onClick={() => navigate('search')}
                >
                  <Search aria-hidden="true" />
                </Button>
              )}
              {!isAndroid() && hasTools && <ToolsDialog />}
              {!isAndroid() && <SettingsDialog />}
            </div>

            {!playerMode && !macos && (
              <span className="mx-1.5 h-4 w-px bg-border" aria-hidden="true" />
            )}
            {playerMode && (
              <Button
                variant="ghost"
                size="icon-sm"
                className="titlebar-control"
                aria-label={fullscreen ? '退出全屏' : '进入全屏'}
                aria-pressed={fullscreen}
                title={fullscreen ? '退出全屏' : '进入全屏'}
                disabled={!native}
                onClick={() => void windowAction('toggleFullscreen')}
              >
                <Maximize aria-hidden="true" />
              </Button>
            )}
            {!macos && (
              <>
                <Button
                  variant="ghost"
                  size="icon-sm"
                  className="titlebar-control"
                  aria-label="最小化"
                  title="最小化"
                  disabled={!native}
                  onClick={() => void windowAction('minimize')}
                >
                  <Minus aria-hidden="true" />
                </Button>
                <Button
                  variant="ghost"
                  size="icon-sm"
                  className="titlebar-control"
                  aria-label={maximized ? '还原窗口' : '最大化'}
                  title={maximized ? '还原窗口' : '最大化'}
                  disabled={!native}
                  onClick={() => void windowAction('toggleMaximize')}
                >
                  {maximized ? <Copy aria-hidden="true" /> : <Square aria-hidden="true" />}
                </Button>
                <Button
                  variant="ghost"
                  size="icon-sm"
                  className="titlebar-control titlebar-close"
                  aria-label="关闭窗口"
                  title="关闭窗口"
                  disabled={!native}
                  onClick={() => void windowAction('close')}
                >
                  <X aria-hidden="true" />
                </Button>
              </>
            )}
          </div>
        </div>
      </header>
      {error && <ErrorNotice error={error} />}
    </>
  )
}
