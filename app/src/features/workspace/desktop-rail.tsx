import { useEffect, useState, type MouseEvent } from 'react'
import { Tooltip } from '@base-ui/react/tooltip'
import { isTauri } from '@tauri-apps/api/core'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { Compass, HardDrive, Library, Mic, Search } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { AccountAvatar } from '@/features/account/account-avatar'
import { useNonsAccount } from '@/features/account/nons-account-store'
import { useAccountAdapters } from '@/features/account/use-account-adapters'
import { preloadTabRoot } from '@/features/mobile/tab-root-slot'
import { hasPersonalPages, supportsMusicPage } from '@/features/music/source-capabilities'
import { useMusicSources } from '@/features/music/use-music-sources'
import { SearchCommandDialog } from '@/features/search/search-command-dialog'
import { SettingsNavButton } from '@/features/settings/shell/settings-nav-button'
import { ToolsDialog } from '@/features/tools/tools-dialog'
import { useMusicTools } from '@/features/tools/use-music-tools'
import { reportCaughtError } from '@/lib/diagnostics'
import { isMacos } from '@/lib/platform'
import { cn } from '@/lib/utils'
import { BrandLogo } from './brand-logo'
import { useMusicNavigation, type MusicView } from './music-navigation'

const RAIL_ITEMS = [
  { view: 'library', label: '音乐库', icon: Library },
  { view: 'discover', label: '发现', icon: Compass },
  { view: 'local', label: '媒体库', icon: HardDrive }
] as const

function isRailSelected(view: (typeof RAIL_ITEMS)[number]['view'], current: MusicView) {
  return (
    current === view ||
    (view === 'library' && (current === 'collection' || current === 'streaming-playlist')) ||
    (view === 'discover' && current === 'search') ||
    (view === 'local' && (current.startsWith('local-') || current === 'aggregate-playlist'))
  )
}

function RailTooltip({ label, children }: { label: string; children: React.ReactElement }) {
  return (
    <Tooltip.Root>
      <Tooltip.Trigger render={children} />
      <Tooltip.Portal>
        <Tooltip.Positioner side="right" sideOffset={10} className="z-50">
          <Tooltip.Popup className="rounded-lg border border-border bg-popover px-2.5 py-1 text-xs font-medium text-popover-foreground shadow-md outline-none">
            {label}
          </Tooltip.Popup>
        </Tooltip.Positioner>
      </Tooltip.Portal>
    </Tooltip.Root>
  )
}

export function DesktopRail({ hidden = false }: { hidden?: boolean }) {
  const { page, navigate } = useMusicNavigation()
  const sources = useMusicSources()
  const { adapters } = useAccountAdapters()
  const nons = useNonsAccount()
  const hasTools = useMusicTools().length > 0
  const [searchOpen, setSearchOpen] = useState(false)
  const currentSource = sources.preferences?.current
  const currentStatus = sources.statuses.find(
    (item) => item.descriptor.source === currentSource && item.enabled
  )
  const adapter = adapters.find((item) => item.descriptor.source === currentSource)
  const avatar =
    adapter?.current?.avatar ??
    (nons.status === 'authenticated' ? (nons.user.avatar ?? undefined) : undefined)
  const native = isTauri()
  const macos = native && isMacos()
  const accountsSelected = page.view === 'accounts'
  const searchSelected = page.view === 'search'
  const recognizeSelected = page.view === 'recognize'

  useEffect(() => {
    const openSearch = () => setSearchOpen(true)
    window.addEventListener('nons-open-global-search', openSearch)
    return () => window.removeEventListener('nons-open-global-search', openSearch)
  }, [])

  function drag(event: MouseEvent<HTMLDivElement>) {
    if (!native || event.button !== 0 || event.target !== event.currentTarget) return
    const appWindow = getCurrentWindow()
    void (event.detail === 2 ? appWindow.toggleMaximize() : appWindow.startDragging()).catch(
      (cause) => reportCaughtError('app/src/features/workspace/desktop-rail.tsx', cause)
    )
  }

  return (
    <Tooltip.Provider delay={260} closeDelay={80}>
      <aside
        aria-label="主导航"
        aria-hidden={hidden}
        inert={hidden}
        className={cn(
          'desktop-rail relative z-[26] grid h-full w-16 shrink-0 select-none grid-rows-[1fr_auto_1fr] border-r border-border/50 bg-background',
          hidden && 'hidden'
        )}
      >
        <div
          className={cn('flex w-full flex-col items-center gap-2.5', macos ? 'pt-12' : 'pt-3')}
          onMouseDown={drag}
          data-tauri-drag-region=""
        >
          <button
            type="button"
            aria-label="回到音乐库"
            onClick={() => navigate('library')}
            className="flex size-10 cursor-pointer items-center justify-center rounded-xl transition-colors hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring"
          >
            <BrandLogo className="size-6" />
          </button>

          <RailTooltip label="搜索音乐">
            <Button
              variant="ghost"
              size="icon"
              aria-label="搜索音乐"
              aria-current={searchSelected ? 'page' : undefined}
              aria-pressed={searchOpen}
              onClick={() => setSearchOpen(true)}
              className={cn(
                'size-10 cursor-pointer rounded-xl transition-colors',
                searchSelected || searchOpen
                  ? 'bg-accent text-[var(--music-accent)] hover:bg-accent hover:text-[var(--music-accent)]'
                  : 'text-muted-foreground hover:text-foreground'
              )}
            >
              <Search className="size-5" aria-hidden="true" />
            </Button>
          </RailTooltip>
          <SearchCommandDialog open={searchOpen} onOpenChange={setSearchOpen} />

          <RailTooltip label="听歌识曲">
            <Button
              variant="ghost"
              size="icon"
              aria-label="听歌识曲"
              aria-current={recognizeSelected ? 'page' : undefined}
              onClick={() => navigate('recognize')}
              className={cn(
                'size-10 cursor-pointer rounded-xl transition-colors',
                recognizeSelected
                  ? 'bg-accent text-[var(--music-accent)] hover:bg-accent hover:text-[var(--music-accent)]'
                  : 'text-muted-foreground hover:text-foreground'
              )}
            >
              <Mic className="size-5" aria-hidden="true" />
            </Button>
          </RailTooltip>
        </div>

        <nav
          aria-label="音乐导航"
          className="flex w-full flex-col items-center justify-center gap-2.5 py-2"
          onMouseDown={drag}
        >
          {RAIL_ITEMS.map(({ view, label, icon: Icon }) => {
            const supported = view === 'local' || supportsMusicPage(currentStatus?.descriptor, view)
            const selected = isRailSelected(view, page.view)
            return (
              <RailTooltip key={view} label={supported ? label : `此适配器未提供${label}`}>
                <Button
                  variant="ghost"
                  size="icon"
                  disabled={!supported}
                  aria-label={label}
                  aria-current={selected ? 'page' : undefined}
                  onPointerEnter={() => {
                    if (supported) preloadTabRoot(view)
                  }}
                  onPointerDown={() => {
                    if (supported) preloadTabRoot(view)
                  }}
                  onClick={() => navigate(view)}
                  className={cn(
                    'size-10 cursor-pointer rounded-xl transition-colors',
                    selected
                      ? 'bg-accent text-[var(--music-accent)] hover:bg-accent hover:text-[var(--music-accent)]'
                      : 'text-muted-foreground hover:text-foreground'
                  )}
                >
                  <Icon className="size-5" aria-hidden="true" />
                </Button>
              </RailTooltip>
            )
          })}
        </nav>

        <div
          className="flex w-full flex-col items-center justify-end gap-2.5 pb-4"
          onMouseDown={drag}
          data-tauri-drag-region=""
        >
          {hasTools && (
            <RailTooltip label="工具">
              <span className="flex">
                <ToolsDialog />
              </span>
            </RailTooltip>
          )}
          <RailTooltip label="设置">
            <span className="flex">
              <SettingsNavButton />
            </span>
          </RailTooltip>
          <RailTooltip label="账号">
            <button
              type="button"
              aria-label="账号"
              aria-current={accountsSelected ? 'page' : undefined}
              onClick={() =>
                navigate(
                  'accounts',
                  adapter && hasPersonalPages(adapter.descriptor) ? currentSource : undefined
                )
              }
              className={cn(
                'flex size-10 cursor-pointer items-center justify-center rounded-full p-1 transition-all hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring',
                accountsSelected && 'ring-2 ring-[var(--music-accent)]'
              )}
            >
              <AccountAvatar avatar={avatar} className="size-7" />
            </button>
          </RailTooltip>
        </div>
      </aside>
    </Tooltip.Provider>
  )
}
