import { reportCaughtError } from '@/lib/diagnostics'
import { cloneElement, useEffect, useRef, useState, type ReactElement } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import {
  AudioLines,
  Blocks,
  Download,
  FolderCog,
  Globe2,
  Info,
  Keyboard,
  LayoutGrid,
  Mic2,
  ScrollText,
  SlidersHorizontal,
  Settings,
  Volume2,
  X,
  Menu
} from 'lucide-react'
import { motion } from 'motion/react'
import { Button } from '@/components/ui/button'
import { Dialog, DialogTrigger } from '@/components/animate-ui/components/base/dialog'
import { WorkspaceDialogPopup } from '@/components/workspace-dialog'
import { NonsAccountCard } from '@/features/account/nons-account-card'
import { useTheme } from '@/features/settings/appearance/use-theme'
import { SettingsContent } from './settings-content'
import { nativeCall } from '@/lib/player'
import { isDesktop } from '@/lib/platform'
import { SettingsHome } from './settings-home'
import {
  getLastHandledSettingsSheetRequest,
  recordHandledSettingsSheetRequest,
  resetSettingsDrawer,
  settingsDrawerChannel,
  useSettingsSheetRequest,
  useSettingsSheetDismiss
} from './settings-sheet-state'
import { SettingsSearch } from './settings-search'
import { SettingsSearchDestination, type SettingsSearchTarget } from './settings-search-destination'
import { DrawerSurface, useMotionPolicy } from '@/motion'
import { version } from '../../../../package.json'

export function SettingsDialog({
  onOpenPage,
  onOpenRecognition,
  trigger
}: {
  onOpenPage?: (section?: string) => void
  onOpenRecognition?: () => void
  trigger?: ReactElement
} = {}) {
  const openPage = useRef(onOpenPage)
  openPage.current = onOpenPage
  const sheetRequest = useSettingsSheetRequest()
  const initialOpen =
    Boolean(onOpenPage) &&
    sheetRequest > 0 &&
    sheetRequest > (getLastHandledSettingsSheetRequest?.() ?? sheetRequest)
  const [open, setOpen] = useState(initialOpen)
  if (initialOpen) {
    recordHandledSettingsSheetRequest?.(sheetRequest)
  }
  const [pluginId, setPluginId] = useState<string>()
  const [searchTarget, setSearchTarget] = useState<SettingsSearchTarget>()
  const searchRequest = useRef(0)
  useEffect(() => {
    if (!isTauri()) return
    let disposed = false
    let stop: (() => void) | undefined
    const openSettings = () => {
      setSearchTarget(undefined)
      setPluginId(undefined)
      setSection('general')
      setOpen(true)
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
        reportCaughtError('app/src/features/settings/shell/settings-dialog.tsx', cause)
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
      setSearchTarget(undefined)
      setPluginId(id)
      setSection('plugins')
      if (openPage.current) openPage.current(`plugins/${id}`)
      else setOpen(true)
    }
    window.addEventListener('plugin-open-configuration', handler)
    return () => window.removeEventListener('plugin-open-configuration', handler)
  }, [])
  const [section, setSection] = useState<
    | 'general'
    | 'personalization'
    | 'playback'
    | 'equalizer'
    | 'network-services'
    | 'download-manager'
    | 'download'
    | 'lyrics'
    | 'local-library'
    | 'adapters'
    | 'plugins'
    | 'shortcuts'
    | 'logs'
    | 'about'
  >('general')
  const [theme, setTheme] = useTheme()
  const { mode: motionMode } = useMotionPolicy()
  const reducedMotion = motionMode === 'off'
  // A workspace swipe on the first tab opens this sheet; the state lives outside so the
  // gesture does not have to thread a callback through the header. The request is a
  // monotonic counter, so closing the sheet (by swipe, X, or back) never leaves the
  // store stuck open and every new right-swipe is a fresh request.
  const handledRequest = useRef(
    initialOpen ? sheetRequest : (getLastHandledSettingsSheetRequest?.() ?? sheetRequest)
  )
  useEffect(() => {
    // Only a NEW request from the swipe may open the sheet. `onOpenPage` is an inline
    // arrow and changes identity on every render, so leaving it in the dependency list
    // (or just checking `sheetRequest !== 0`) re-opens the sheet on any unrelated
    // re-render — including the navigate triggered by a tab swipe.
    if (!openPage.current) return
    if (sheetRequest === handledRequest.current) return
    handledRequest.current = sheetRequest
    recordHandledSettingsSheetRequest?.(sheetRequest)
    setOpen(true)
  }, [sheetRequest])
  const sheetDismiss = typeof useSettingsSheetDismiss === 'function' ? useSettingsSheetDismiss() : 0
  const handledDismiss = useRef(sheetDismiss)
  useEffect(() => {
    if (!openPage.current) return
    if (sheetDismiss === handledDismiss.current) return
    handledDismiss.current = sheetDismiss
    setOpen(false)
  }, [sheetDismiss])
  const isMobileSheet = Boolean(onOpenPage)
  useEffect(() => {
    if (!isMobileSheet) return
    return () => {
      resetSettingsDrawer?.()
    }
  }, [isMobileSheet])

  if (onOpenPage)
    return (
      <>
        {trigger ? (
          cloneElement(trigger as ReactElement<{ onClick?: (event: unknown) => void }>, {
            onClick: (event: unknown) => {
              ;(trigger.props as { onClick?: (e: unknown) => void })?.onClick?.(event)
              setOpen(true)
            }
          })
        ) : (
          <Button
            variant="ghost"
            size="icon-lg"
            aria-label="打开菜单"
            className="titlebar-settings"
            tabIndex={-1}
            onClick={(event) => {
              event.currentTarget.blur()
              setOpen(true)
            }}
          >
            <Menu aria-hidden="true" />
          </Button>
        )}
        <DrawerSurface
          id="settings-drawer"
          open={open}
          channel={settingsDrawerChannel}
          linkedSelector=".app-shell"
          disableBackdrop
          portal
          className="settings-sheet"
          backdropClassName="settings-sheet-backdrop"
          ariaLabel="设置"
          onClose={() => setOpen(false)}
        >
          <div className="flex shrink-0 items-center justify-between gap-3 px-4 pb-4 pt-6">
            <div>
              <h2 className="text-xl font-bold">设置</h2>
              <p className="mt-1 text-sm text-muted-foreground">个性化与全局设置</p>
            </div>
            <Button
              variant="ghost"
              size="icon-lg"
              aria-label="关闭菜单"
              onClick={() => setOpen(false)}
            >
              <X aria-hidden="true" />
            </Button>
          </div>
          <SettingsHome
            onSelect={(query) => {
              setOpen(false)
              onOpenPage(query)
            }}
            onRecognize={() => {
              setOpen(false)
              onOpenRecognition?.()
            }}
          />
        </DrawerSurface>
      </>
    )

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        setOpen(next)
        if (next) {
          setSearchTarget(undefined)
          setPluginId(undefined)
          setSection('general')
        }
      }}
    >
      <DialogTrigger
        render={
          <Button
            variant="ghost"
            size="icon-sm"
            className="titlebar-settings rounded-lg"
            aria-label="设置"
            title="设置"
          />
        }
      >
        <motion.span
          className="flex items-center justify-center"
          whileHover={reducedMotion ? undefined : { rotate: 45 }}
          transition={{ duration: 0.2 }}
        >
          <Settings aria-hidden="true" />
        </motion.span>
      </DialogTrigger>
      <WorkspaceDialogPopup
        title="设置"
        titleSuffix={<span className="text-xs font-normal text-muted-foreground">v{version}</span>}
        description="个性化与全局设置"
        className="settings-dialog"
        navigationHeader={
          <div className="flex flex-col gap-3">
            <NonsAccountCard
              onClick={() => {
                setOpen(false)
                openPage.current?.('accounts')
              }}
            />
            <SettingsSearch
              onSelect={(item) => {
                setPluginId(undefined)
                setSection(item.section)
                setSearchTarget({ ...item, request: ++searchRequest.current })
              }}
            />
          </div>
        }
        navigation={
          <>
            <Button
              variant={section === 'general' ? 'secondary' : 'ghost'}
              className="justify-start gap-2.5 rounded-lg px-3"
              aria-current={section === 'general' ? 'page' : undefined}
              onClick={() => {
                setSearchTarget(undefined)
                setSection('general')
              }}
            >
              <Settings aria-hidden="true" />
              <span>常规</span>
            </Button>
            <Button
              variant={section === 'personalization' ? 'secondary' : 'ghost'}
              className="justify-start gap-2.5 rounded-lg px-3"
              aria-current={section === 'personalization' ? 'page' : undefined}
              onClick={() => {
                setSearchTarget(undefined)
                setSection('personalization')
              }}
            >
              <SlidersHorizontal aria-hidden="true" />
              <span>个性化</span>
            </Button>
            <Button
              variant={section === 'playback' ? 'secondary' : 'ghost'}
              className="justify-start gap-2.5 rounded-lg px-3"
              aria-current={section === 'playback' ? 'page' : undefined}
              onClick={() => {
                setSearchTarget(undefined)
                setSection('playback')
              }}
            >
              <Volume2 aria-hidden="true" />
              <span>播放</span>
            </Button>
            <Button
              variant={section === 'equalizer' ? 'secondary' : 'ghost'}
              className="justify-start gap-2.5 rounded-lg px-3"
              aria-current={section === 'equalizer' ? 'page' : undefined}
              onClick={() => {
                setSearchTarget(undefined)
                setSection('equalizer')
              }}
            >
              <AudioLines aria-hidden="true" />
              <span>均衡器与音效</span>
            </Button>
            <Button
              variant={section === 'network-services' ? 'secondary' : 'ghost'}
              className="justify-start gap-2.5 rounded-lg px-3"
              aria-current={section === 'network-services' ? 'page' : undefined}
              onClick={() => {
                setSearchTarget(undefined)
                setSection('network-services')
              }}
            >
              <Globe2 aria-hidden="true" />
              <span>网络与服务</span>
            </Button>
            {isDesktop() && (
              <Button
                variant={section === 'download' ? 'secondary' : 'ghost'}
                className="justify-start gap-2.5 rounded-lg px-3"
                aria-current={section === 'download' ? 'page' : undefined}
                onClick={() => {
                  setSearchTarget(undefined)
                  setSection('download')
                }}
              >
                <Download aria-hidden="true" />
                <span>下载与缓存</span>
              </Button>
            )}
            <Button
              variant={section === 'shortcuts' ? 'secondary' : 'ghost'}
              className="justify-start gap-2.5 rounded-lg px-3"
              aria-current={section === 'shortcuts' ? 'page' : undefined}
              onClick={() => {
                setSearchTarget(undefined)
                setSection('shortcuts')
              }}
            >
              <Keyboard aria-hidden="true" />
              <span>快捷键</span>
            </Button>
            <Button
              variant={section === 'lyrics' ? 'secondary' : 'ghost'}
              className="justify-start gap-2.5 rounded-lg px-3"
              aria-current={section === 'lyrics' ? 'page' : undefined}
              onClick={() => {
                setSearchTarget(undefined)
                setSection('lyrics')
              }}
            >
              <Mic2 aria-hidden="true" />
              <span>歌词</span>
            </Button>
            <Button
              variant={section === 'local-library' ? 'secondary' : 'ghost'}
              className="justify-start gap-2.5 rounded-lg px-3"
              aria-current={section === 'local-library' ? 'page' : undefined}
              onClick={() => {
                setSearchTarget(undefined)
                setSection('local-library')
              }}
            >
              <FolderCog aria-hidden="true" />
              <span>本地媒体库</span>
            </Button>
            <Button
              variant={section === 'logs' ? 'secondary' : 'ghost'}
              className="justify-start gap-2.5 rounded-lg px-3"
              aria-current={section === 'logs' ? 'page' : undefined}
              onClick={() => {
                setSearchTarget(undefined)
                setSection('logs')
              }}
            >
              <ScrollText aria-hidden="true" />
              <span>日志</span>
            </Button>
            <Button
              variant={section === 'about' ? 'secondary' : 'ghost'}
              className="justify-start gap-2.5 rounded-lg px-3"
              aria-current={section === 'about' ? 'page' : undefined}
              onClick={() => {
                setSearchTarget(undefined)
                setSection('about')
              }}
            >
              <Info aria-hidden="true" />
              <span>关于</span>
            </Button>
          </>
        }
        navigationFooter={
          <nav aria-label="扩展" className="grid grid-cols-2 gap-1.5">
            <Button
              variant={section === 'adapters' ? 'secondary' : 'outline'}
              className="min-w-0 justify-center gap-1.5 rounded-lg px-2"
              aria-label="适配器设置"
              title="适配器设置"
              aria-current={section === 'adapters' ? 'page' : undefined}
              onClick={() => {
                setSearchTarget(undefined)
                setSection('adapters')
              }}
            >
              <Blocks aria-hidden="true" />
              <span className="truncate">适配器</span>
            </Button>
            <Button
              variant={section === 'plugins' ? 'secondary' : 'outline'}
              className="min-w-0 justify-center gap-1.5 rounded-lg px-2"
              aria-label="插件设置"
              title="插件设置"
              aria-current={section === 'plugins' ? 'page' : undefined}
              onClick={() => {
                setSearchTarget(undefined)
                setSection('plugins')
              }}
            >
              <LayoutGrid aria-hidden="true" />
              <span className="truncate">插件</span>
            </Button>
          </nav>
        }
        contentLabel={
          section === 'general'
            ? '常规'
            : section === 'personalization'
              ? '个性化'
              : section === 'playback'
                ? '播放'
                : section === 'equalizer'
                  ? '均衡器与音效'
                  : section === 'network-services'
                    ? '网络与服务'
                    : section === 'download'
                      ? '下载与缓存'
                      : section === 'lyrics'
                        ? '歌词'
                        : section === 'local-library'
                          ? '本地媒体库'
                          : section === 'adapters'
                            ? '适配器设置'
                            : section === 'plugins'
                              ? '插件设置'
                              : section === 'shortcuts'
                                ? '快捷键'
                                : section === 'logs'
                                  ? '日志'
                                  : '关于 Nons'
        }
      >
        <motion.div
          key={section}
          className="min-h-full"
          initial={{ opacity: reducedMotion ? 1 : 0, y: reducedMotion ? 0 : 8 }}
          animate={{ opacity: 1, y: 0 }}
          transition={{ duration: 0.2 }}
        >
          <SettingsSearchDestination
            target={searchTarget?.section === section ? searchTarget : undefined}
          >
            <SettingsContent
              section={section}
              theme={theme}
              onThemeChange={setTheme}
              pluginId={pluginId}
            />
          </SettingsSearchDestination>
        </motion.div>
      </WorkspaceDialogPopup>
    </Dialog>
  )
}
