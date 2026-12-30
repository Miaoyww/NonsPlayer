import { useEffect, useState, type MouseEvent } from 'react'
import { Popover } from '@base-ui/react/popover'
import { Tooltip } from '@base-ui/react/tooltip'
import { isTauri } from '@tauri-apps/api/core'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { Compass, HardDrive, Library, Search } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { AccountAvatar } from '@/features/account/account-avatar'
import { useAccountAdapters } from '@/features/account/use-account-adapters'
import { preloadTabRoot } from '@/features/mobile/tab-root-slot'
import { hasPersonalPages, supportsMusicPage } from '@/features/music/source-capabilities'
import { useMusicSources } from '@/features/music/use-music-sources'
import { MusicSearch } from '@/features/search/music-search'
import { SettingsNavButton } from '@/features/settings/shell/settings-nav-button'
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
  const [searchOpen, setSearchOpen] = useState(false)
  const currentSource = sources.preferences?.current
  const currentStatus = sources.statuses.find(
    (item) => item.descriptor.source === currentSource && item.enabled
  )
  const adapter = adapters.find((item) => item.descriptor.source === currentSource)
  const native = isTauri()
  const macos = native && isMacos()
  const accountsSelected = page.view === 'accounts'
  const searchSelected = page.view === 'search'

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
          'desktop-rail relative z-[26] flex h-full w-16 shrink-0 select-none flex-col items-center border-r border-border/50 bg-background pb-4',
          macos ? 'pt-12' : 'pt-3',
          hidden && 'hidden'
        )}
      >
        <div
          className="flex w-full shrink-0 flex-col items-center gap-2.5"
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

          <Popover.Root open={searchOpen} onOpenChange={setSearchOpen}>
            <Tooltip.Root>
              <Tooltip.Trigger
                render={
                  <Popover.Trigger
                    render={
                      <Button
                        variant="ghost"
                        size="icon"
                        aria-label="搜索音乐"
                        aria-current={searchSelected ? 'page' : undefined}
                        className={cn(
                          'size-10 cursor-pointer rounded-xl transition-colors',
                          searchSelected || searchOpen
                            ? 'bg-accent text-[var(--music-accent)] hover:bg-accent hover:text-[var(--music-accent)]'
                            : 'text-muted-foreground hover:text-foreground'
                        )}
                      />
                    }
                  >
                    <Search className="size-5" aria-hidden="true" />
                  </Popover.Trigger>
                }
              />
              <Tooltip.Portal>
                <Tooltip.Positioner side="right" sideOffset={10} className="z-50">
                  <Tooltip.Popup className="rounded-lg border border-border bg-popover px-2.5 py-1 text-xs font-medium text-popover-foreground shadow-md outline-none">
                    搜索音乐
                  </Tooltip.Popup>
                </Tooltip.Positioner>
              </Tooltip.Portal>
            </Tooltip.Root>
            <Popover.Portal>
              <Popover.Positioner side="right" align="start" sideOffset={12} className="z-50">
                <Popover.Popup className="glass-surface w-80 max-w-[calc(100vw-6rem)] rounded-2xl p-2 outline-none">
                  <MusicSearch
                    className="ml-0 w-full! max-w-none!"
                    autoFocus
                    onSearched={() => setSearchOpen(false)}
                  />
                </Popover.Popup>
              </Popover.Positioner>
            </Popover.Portal>
          </Popover.Root>
        </div>

        <nav
          aria-label="音乐导航"
          className="flex w-full flex-1 flex-col items-center justify-center gap-2.5"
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

        <div className="flex shrink-0 flex-col items-center gap-2.5">
          <RailTooltip label="设置">
            <span className="flex">
              <SettingsNavButton />
            </span>
          </RailTooltip>
          <RailTooltip label="连接你的音乐">
            <button
              type="button"
              aria-label="连接你的音乐"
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
              <AccountAvatar avatar={adapter?.current?.avatar} className="size-7" />
            </button>
          </RailTooltip>
        </div>
      </aside>
    </Tooltip.Provider>
  )
}
