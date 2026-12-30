import { reportCaughtError } from '@/lib/diagnostics'
import { ErrorNotice } from '@/components/error-notice'
import { useEffect, useState, type MouseEvent } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { getCurrentWindow } from '@tauri-apps/api/window'
import type { UnlistenFn } from '@tauri-apps/api/event'
import { Copy, Maximize, Minus, Square, X } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { useMusicNavigation } from '@/features/workspace/music-navigation'
import { MusicSearch } from '@/features/search/music-search'
import { isAndroid, isMacos } from '@/lib/platform'
import { LibraryCapsuleBar } from './library-capsule-bar'

export function Titlebar({
  playerMode = false,
  playerActive
}: {
  playerMode?: boolean
  playerActive?: boolean
}) {
  const shortcutsActive = playerActive ?? playerMode
  const native = isTauri() && !isAndroid()
  const macos = native && isMacos()
  const { page } = useMusicNavigation()
  const showLibraryCapsule = !playerMode && !isAndroid() && page.view === 'library'
  const [maximized, setMaximized] = useState(false)
  const [fullscreen, setFullscreen] = useState(false)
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
    if (!native || (!shortcutsActive && !fullscreen)) return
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
        shortcutsActive &&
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
  }, [fullscreen, native, shortcutsActive])

  if (playerMode && isAndroid()) return null

  return (
    <>
      <header
        className={`titlebar absolute inset-x-0 top-0 h-14 shrink-0 select-none items-center ${playerMode ? 'z-[40] flex bg-transparent' : 'z-[25] grid grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)] bg-transparent'}`}
        data-focused={focused}
        data-player-mode={playerMode}
      >
        <div className={`flex h-full min-w-0 ${playerMode ? 'flex-1' : 'items-center'}`}>
          <div
            className={`flex h-full min-w-0 items-center gap-2.5 ${
              playerMode ? 'flex-1' : macos ? 'pl-4' : 'pl-5'
            }`}
            onMouseDown={playerMode ? drag : undefined}
          />
          {!playerMode && (
            <>
              <MusicSearch />
              <div className="h-full min-w-2 flex-1" onMouseDown={drag} />
            </>
          )}
        </div>

        <div className="flex h-full shrink-0 items-center justify-center">
          {showLibraryCapsule && <LibraryCapsuleBar />}
        </div>

        <div className="flex h-full min-w-0 items-center justify-end pl-3">
          {!playerMode && <div className="h-full min-w-0 flex-1" onMouseDown={drag} />}
          <div className="flex h-full shrink-0 items-center gap-1 pr-2">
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
