import { reportCaughtError } from '@/lib/diagnostics'
import { ErrorNotice } from '@/components/error-notice'
import { TextSkeleton } from '@/components/music/loading'
import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { open } from '@tauri-apps/plugin-dialog'
import { openUrl } from '@tauri-apps/plugin-opener'
import { Blocks, ExternalLink, RefreshCw, ScrollText, Settings, Trash2 } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle
} from '@/components/ui/dialog'
import {
  ExtensionInstallPage,
  ExtensionTabs,
  ExtensionListHeader,
  ExtensionListToolbar
} from '../extensions/extension-list'
import { Switch } from '@/components/ui/switch'
import type { ResourceProviderStatus } from '@/features/music/resource-providers'
import { sourceLabel } from '@/features/music/source-label'
import type { AdapterSettingsDefinition, SourceDescriptor } from '@/features/music/types'
import { isAndroid } from '@/lib/platform'
import { errorText, nativeCall } from '@/lib/player'
import { invalidateNativeCache } from '@/lib/runtime-cache'
import {
  ExtensionAutoUpdateToggle,
  ExtensionStore,
  ExtensionStoreReviewDialog,
  ExtensionStoreUpdateButton,
  useExtensionStore,
  type StoreEntry
} from '../extensions/extension-store'
import { unavailableReason } from '../extensions/extension-store-state'
import { AdapterSettingsPage } from '../adapters/adapter-settings-page'
import { ExtensionDiagnosticsDialog } from '../extensions/diagnostics-dialog'

interface AdapterStatus {
  descriptor: SourceDescriptor
  settings?: AdapterSettingsDefinition
  enabled: boolean
  loading?: boolean
  loadError?: string | null
}

interface AdapterRow {
  key: string
  id: string
  name: string
  description?: string
  provider: boolean
  capabilities: string[]
  platforms: string[]
  settings?: AdapterSettingsDefinition
  enabled: boolean
  loading?: boolean
  loadError?: string | null
}

interface AdapterPermissions {
  system: boolean
  state: boolean
  credentials: boolean
}

interface AdapterPackagePreview {
  id: string
  name: string
  description?: string
  authors?: { name: string; link?: string }[]
  repository?: string
  version: string
  kind: 'adapter' | 'provider'
  permissions: AdapterPermissions
  installedVersion?: string | null
  permissionChanges: string[]
}

interface InstalledAdapterPackage extends AdapterPackagePreview {
  authorized: boolean
  loaded: boolean
  enabled: boolean
  loadError?: string | null
}

const statusFilters = [
  ['all', '全部'],
  ['enabled', '已启用'],
  ['disabled', '已停用'],
  ['error', '加载异常']
] as const

const capabilityLabels: Record<string, string> = {
  readTrack: '单曲读取',
  resolve: '播放解析',
  search: '搜索',
  browse: '内容浏览',
  account: '账号',
  userLibrary: '曲库',
  mediaLibrary: '媒体库',
  favorites: '收藏',
  favoritesRead: '收藏状态读取',
  playlistWrite: '歌单编辑',
  recommendations: '推荐',
  privateFm: '私人 FM',
  lyrics: '歌词',
  lyricMatch: '歌词匹配',
  mv: 'MV',
  download: '下载'
}

function permissionLabels(permissions: AdapterPermissions) {
  return [
    permissions.credentials ? '读取当前平台账号凭据' : undefined,
    permissions.state ? '保存适配器专属状态' : undefined
  ].filter((value): value is string => !!value)
}

export function AdaptersPage({ initialAdapterSource }: { initialAdapterSource?: string } = {}) {
  const mobile = isAndroid()
  const [storeBusy, setStoreBusy] = useState(false)
  const storeRunning = useRef(false)
  const normalizeSettingsKey = (value?: string) =>
    value ? (value.includes('/') ? value : `platform/${value}`) : undefined
  const [settingsSource, setSettingsSource] = useState<string | undefined>(
    normalizeSettingsKey(initialAdapterSource)
  )
  useEffect(() => {
    if (initialAdapterSource) setSettingsSource(normalizeSettingsKey(initialAdapterSource))
  }, [initialAdapterSource])
  const [diagnosticsAdapter, setDiagnosticsAdapter] = useState<{ id: string; name: string }>()
  const [adapters, setAdapters] = useState<AdapterStatus[]>([])
  const [providers, setProviders] = useState<ResourceProviderStatus[]>([])
  const [installedPackages, setInstalledPackages] = useState<InstalledAdapterPackage[]>([])
  const [query, setQuery] = useState('')
  const [tab, setTab] = useState('installed')
  const [statusFilter, setStatusFilter] = useState('all')
  const [capability, setCapability] = useState('all')
  const [loading, setLoading] = useState(true)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string>()
  const [review, setReview] = useState<{ path: string; package: AdapterPackagePreview }>()
  const [trusted, setTrusted] = useState(false)
  const [removing, setRemoving] = useState<InstalledAdapterPackage>()
  const [removeData, setRemoveData] = useState(false)
  const [dragging, setDragging] = useState(false)
  const pageRef = useRef<HTMLDivElement>(null)
  const running = useRef(false)
  const serial = useRef(0)
  const mounted = useRef(false)
  const refresh = useCallback(async () => {
    const request = ++serial.current
    setLoading(true)
    try {
      if (!isTauri()) throw new Error('请在桌面应用中管理音乐适配器。')
      const [platforms, resources, packages] = await Promise.allSettled([
        nativeCall<AdapterStatus[]>('adapter_list'),
        nativeCall<ResourceProviderStatus[]>('resource_provider_list'),
        nativeCall<InstalledAdapterPackage[]>('adapter_installed_list')
      ])
      if (mounted.current && serial.current === request) {
        if (platforms.status === 'fulfilled') setAdapters(platforms.value)
        if (resources.status === 'fulfilled') setProviders(resources.value)
        if (packages.status === 'fulfilled') setInstalledPackages(packages.value)
        const errors = [platforms, resources]
          .flatMap((result, index) =>
            result.status === 'rejected'
              ? [
                  `${index === 0 ? '平台适配器' : '音源适配器'}加载失败：${errorText(result.reason)}`
                ]
              : []
          )
          .concat(
            packages.status === 'rejected'
              ? [`已安装适配器加载失败：${errorText(packages.reason)}`]
              : []
          )
        setError(errors.length ? errors.join('\n') : undefined)
      }
    } catch (cause) {
      reportCaughtError('app/src/features/settings/pages/adapters.tsx', cause)

      if (mounted.current && serial.current === request) setError(errorText(cause))
    } finally {
      if (mounted.current && serial.current === request) setLoading(false)
    }
  }, [])
  const refreshInstalled = useCallback(async () => {
    invalidateNativeCache()
    await refresh()
    setQuery('')
    setTab('installed')
  }, [refresh])
  const handleStoreBusyChange = useCallback((value: boolean) => {
    storeRunning.current = value
    setStoreBusy(value)
  }, [])
  const store = useExtensionStore('adapter', {
    enabled: !mobile && isTauri(),
    onBusyChange: handleStoreBusyChange,
    onInstalled: refreshInstalled
  })
  const updatableEntries = useMemo(() => {
    const map = new Map<string, StoreEntry>()
    for (const entry of store.state.index?.adapters ?? []) {
      if (entry.updateAvailable && !unavailableReason(entry)) map.set(entry.id, entry)
    }
    return map
  }, [store.state.index])
  const renderUpdateButton = (id: string, name: string, pending = false) => {
    if (mobile) return null
    const entry = updatableEntries.get(id)
    const source = store.state.index?.source
    if (!entry || !source) return null
    const preparing = store.state.phase === 'prepare' && store.state.preparingId === entry.id
    return (
      <ExtensionStoreUpdateButton
        entry={entry}
        name={name}
        preparing={preparing}
        disabled={busy || loading || !!review || store.state.busy || store.state.loading || pending}
        onClick={() => void store.controller.prepare(entry, source)}
      />
    )
  }
  useEffect(() => {
    mounted.current = true
    void refresh()
    let disposed = false
    let stop: (() => void) | undefined
    if (isTauri())
      void listen('adapters-changed', () => {
        void refresh()
      })
        .then((unlisten) => {
          if (disposed) unlisten()
          else stop = unlisten
        })
        .catch((cause) => {
          reportCaughtError('app/src/features/settings/pages/adapters.tsx', cause)

          if (!disposed) setError(errorText(cause))
        })
    return () => {
      disposed = true
      mounted.current = false
      serial.current++
      stop?.()
    }
  }, [refresh])

  const readPackage = useCallback(async (path: string) => {
    const packageInfo = await nativeCall<AdapterPackagePreview>('adapter_package_preview', {
      path
    })
    setReview({ path, package: packageInfo })
    setTrusted(false)
  }, [])

  const previewPackage = useCallback(
    async (path: string) => {
      if (running.current || storeRunning.current) return
      running.current = true
      setBusy(true)
      setError(undefined)
      try {
        await readPackage(path)
      } catch (cause) {
        reportCaughtError('app/src/features/settings/pages/adapters.tsx', cause)
        setError(errorText(cause))
      } finally {
        running.current = false
        setBusy(false)
      }
    },
    [readPackage]
  )

  useEffect(() => {
    if (!isTauri()) return
    let disposed = false
    let unlisten: (() => void) | undefined
    void getCurrentWebview()
      .onDragDropEvent(({ payload }) => {
        if (disposed) return
        if (payload.type === 'leave') {
          setDragging(false)
          return
        }
        const surface = pageRef.current
        const bounds = surface?.getBoundingClientRect()
        const x = payload.position.x / window.devicePixelRatio
        const y = payload.position.y / window.devicePixelRatio
        const inside =
          !!bounds && x >= bounds.left && x <= bounds.right && y >= bounds.top && y <= bounds.bottom
        setDragging(inside && payload.type !== 'drop' && !running.current && !storeRunning.current)
        if (payload.type !== 'drop' || !inside || running.current || storeRunning.current) return
        setDragging(false)
        const paths = [...new Set(payload.paths)]
        if (paths.length !== 1) {
          setError('一次只能拖入一个适配器 ZIP 或目录。')
          return
        }
        void previewPackage(paths[0])
      })
      .then((cleanup) => {
        if (disposed) cleanup()
        else unlisten = cleanup
      })
      .catch((cause) => {
        reportCaughtError('app/src/features/settings/pages/adapters.tsx', cause)
        if (!disposed) setError(errorText(cause))
      })
    return () => {
      disposed = true
      setDragging(false)
      unlisten?.()
    }
  }, [previewPackage])

  const run = async (row: AdapterRow, enabled: boolean) => {
    if (running.current || storeRunning.current) return
    running.current = true
    setBusy(true)
    setError(undefined)
    try {
      await nativeCall(row.provider ? 'resource_provider_set_enabled' : 'adapter_set_enabled', {
        ...(row.provider ? { id: row.id } : { source: row.id }),
        enabled
      })
      invalidateNativeCache()
      if (mounted.current) await refresh()
    } catch (cause) {
      reportCaughtError('app/src/features/settings/pages/adapters.tsx', cause)

      if (mounted.current) setError(errorText(cause))
    } finally {
      running.current = false
      if (mounted.current) setBusy(false)
    }
  }

  const choosePackage = async (directory: boolean) => {
    if (running.current || storeRunning.current) return
    running.current = true
    setBusy(true)
    setError(undefined)
    try {
      const path = await open({
        directory,
        multiple: false,
        title: directory ? '选择适配器目录' : '选择适配器 ZIP',
        filters: directory ? undefined : [{ name: '适配器包', extensions: ['zip'] }]
      })
      if (typeof path !== 'string') return
      await readPackage(path)
    } catch (cause) {
      reportCaughtError('app/src/features/settings/pages/adapters.tsx', cause)
      setError(errorText(cause))
    } finally {
      running.current = false
      setBusy(false)
    }
  }

  const installReviewed = async () => {
    if (!review || !trusted || running.current) return
    running.current = true
    setBusy(true)
    setError(undefined)
    try {
      await nativeCall('adapter_install', { path: review.path, authorized: true })
      setReview(undefined)
      setTrusted(false)
      setTab('installed')
      invalidateNativeCache()
      await refresh()
      if (!mobile) void store.controller.load()
    } catch (cause) {
      reportCaughtError('app/src/features/settings/pages/adapters.tsx', cause)
      setError(errorText(cause))
    } finally {
      running.current = false
      setBusy(false)
    }
  }

  const uninstall = async () => {
    if (!removing || running.current) return
    running.current = true
    setBusy(true)
    setError(undefined)
    try {
      await nativeCall('adapter_uninstall', {
        source: removing.id,
        removeData
      })
      setRemoving(undefined)
      setRemoveData(false)
      invalidateNativeCache()
      await refresh()
      if (!mobile) void store.controller.load()
    } catch (cause) {
      reportCaughtError('app/src/features/settings/pages/adapters.tsx', cause)
      setError(errorText(cause))
    } finally {
      running.current = false
      setBusy(false)
    }
  }

  const rows: AdapterRow[] = [
    ...adapters.map(({ descriptor, ...status }) => ({
      ...status,
      key: `platform/${descriptor.source}`,
      id: descriptor.source,
      name: descriptor.displayName,
      description: descriptor.description,
      provider: false,
      capabilities: ['readTrack', 'resolve', ...descriptor.capabilities],
      settings: status.settings,
      platforms: (descriptor.platforms ?? []).filter((platform) => platform !== descriptor.source)
    })),
    ...providers.map(({ descriptor, ...status }) => ({
      ...status,
      key: `resource/${descriptor.id}`,
      id: descriptor.id,
      name: descriptor.displayName,
      description: descriptor.description,
      provider: true,
      capabilities: ['resolve', ...(descriptor.searchPlatforms.length ? ['search'] : [])],
      settings: status.settings,
      platforms: descriptor.platforms
    }))
  ]
  const availableCapabilities = [...new Set(rows.flatMap((row) => row.capabilities))]
  const keyword = query.trim().toLocaleLowerCase()
  const filtered = rows.filter((row) => {
    const statusMatches =
      statusFilter === 'all' ||
      (statusFilter === 'error'
        ? !!row.loadError
        : !row.loading && !row.loadError && row.enabled === (statusFilter === 'enabled'))
    return (
      statusMatches &&
      (capability === 'all' || row.capabilities.includes(capability)) &&
      `${row.name} ${row.id} ${row.description ?? ''}`.toLocaleLowerCase().includes(keyword)
    )
  })
  const settingsAdapter = rows.find((row) => row.key === settingsSource && row.settings)

  if (settingsAdapter?.settings) {
    return (
      <AdapterSettingsPage
        key={settingsAdapter.key}
        source={settingsAdapter.id}
        name={settingsAdapter.name}
        definition={settingsAdapter.settings}
        back={() => setSettingsSource(undefined)}
      />
    )
  }

  return (
    <div ref={pageRef} className="flex flex-col gap-4" aria-busy={busy}>
      <ExtensionListHeader
        title="音乐适配器"
        description="按能力管理音乐来源与音源。音乐库与发现使用的平台通过账号切换。"
        icon={<Blocks aria-hidden="true" className="size-5" />}
        busy={busy || loading || storeBusy}
        onRefresh={
          mobile
            ? undefined
            : () => {
                void refresh()
                if (!store.state.busy) void store.controller.load()
              }
        }
      />
      {error && !review && !removing && <ErrorNotice error={error} />}
      {dragging && (
        <div
          role="status"
          className="rounded-lg border border-dashed border-primary bg-primary/5 p-3 text-sm font-medium"
        >
          松开即可预览适配器安装包
        </div>
      )}
      {loading && <TextSkeleton />}
      <ExtensionDiagnosticsDialog
        target={diagnosticsAdapter}
        listCommand="adapter_diagnostics_list"
        clearCommand="adapter_diagnostics_clear"
        logScope="settings.adapters.diagnostics"
        onClose={() => setDiagnosticsAdapter(undefined)}
      />
      <ExtensionTabs
        noun="适配器"
        value={tab}
        onValueChange={setTab}
        action={
          mobile ? (
            <Button
              variant="outline"
              size="sm"
              disabled={busy || loading || storeBusy}
              aria-label="刷新音乐适配器"
              onClick={() => void refresh()}
            >
              <RefreshCw aria-hidden="true" />
              刷新
            </Button>
          ) : (
            <ExtensionAutoUpdateToggle
              disabled={busy || loading || storeBusy}
              value={store.state.index?.autoUpdate}
            />
          )
        }
        installation={
          <ExtensionInstallPage
            noun="适配器"
            available={isTauri()}
            busy={busy || loading || storeBusy}
            onZip={() => void choosePackage(false)}
            onDirectory={() => void choosePackage(true)}
          >
            <ExtensionStore
              kind="adapter"
              controller={store.controller}
              busy={busy || loading || !!review}
              onBusyChange={handleStoreBusyChange}
              onInstalled={refreshInstalled}
            />
          </ExtensionInstallPage>
        }
      >
        {tab === 'installed' && store.state.error && !store.state.review && (
          <ErrorNotice error={store.state.error} />
        )}
        {tab === 'installed' && store.state.notice && (
          <p role="status" className="text-sm">
            {store.state.notice}
          </p>
        )}
        <ExtensionListToolbar
          noun="适配器"
          query={query}
          onQueryChange={setQuery}
          filter={capability}
          onFilterChange={setCapability}
          options={[
            { value: 'all', label: '全部能力' },
            ...availableCapabilities.map((value) => ({
              value,
              label: capabilityLabels[value] ?? value
            }))
          ]}
          status={statusFilter}
          onStatusChange={setStatusFilter}
          statuses={statusFilters}
          count={filtered.length}
          total={rows.length}
        />
        {installedPackages.some((item) => !rows.some((row) => row.id === item.id)) && (
          <section
            aria-label="等待处理的适配器包"
            className="divide-y divide-border rounded-xl border border-border"
          >
            {installedPackages
              .filter((item) => !rows.some((row) => row.id === item.id))
              .map((item) => (
                <div
                  key={`package/${item.id}`}
                  className="flex flex-wrap items-center justify-between gap-3 p-4"
                >
                  <div className="min-w-0">
                    <p className="font-medium">{item.name}</p>
                    <p className="mt-1 break-all text-xs text-muted-foreground">
                      {item.id} · v{item.version} · {item.authorized ? '未加载' : '需要授权'}
                    </p>
                    {item.loadError && <ErrorNotice error={item.loadError} />}
                  </div>
                  <div className="flex items-center gap-2">
                    <Button
                      variant="ghost"
                      size="icon-sm"
                      disabled={busy}
                      aria-label={`诊断日志 ${item.name}`}
                      title="诊断日志"
                      onClick={() => setDiagnosticsAdapter({ id: item.id, name: item.name })}
                    >
                      <ScrollText aria-hidden="true" />
                    </Button>
                    <Button
                      variant="ghost"
                      size="icon-sm"
                      aria-label={`卸载${item.name}`}
                      title="卸载"
                      disabled={busy || loading}
                      onClick={() => {
                        setError(undefined)
                        setRemoveData(false)
                        setRemoving(item)
                      }}
                    >
                      <Trash2 aria-hidden="true" />
                    </Button>
                    {renderUpdateButton(item.id, item.name)}
                  </div>
                </div>
              ))}
          </section>
        )}
        <section
          aria-label="已安装的音乐适配器"
          className="divide-y divide-border rounded-xl border border-border"
        >
          {filtered.map((row) => {
            const { enabled, loading: pending, loadError } = row
            const installed = installedPackages.find((item) => item.id === row.id)
            const repositoryUrl =
              installed?.repository ??
              installed?.authors?.find((author) =>
                author.link ? /^https:\/\/github\.com\//i.test(author.link) : false
              )?.link
            return (
              <div key={row.key} className="min-w-0 p-4">
                <div className="flex flex-wrap items-start justify-between gap-3">
                  <div className="min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <h3 className="text-sm font-semibold [overflow-wrap:anywhere]">{row.name}</h3>
                      <span className="rounded bg-muted px-2 py-0.5 text-xs text-muted-foreground">
                        {pending
                          ? '加载中'
                          : loadError
                            ? '加载失败'
                            : enabled
                              ? '已启用'
                              : '已停用'}
                      </span>
                    </div>
                    <div className="mt-1 flex flex-wrap items-center gap-x-2 text-xs text-muted-foreground">
                      <span className="break-all">{row.id}</span>
                      {installed && (
                        <span className="tabular-nums">
                          · v{installed.version}
                          {installed.authorized ? '' : ' · 待授权'}
                        </span>
                      )}
                      {repositoryUrl && (
                        <Button
                          variant="link"
                          size="xs"
                          className="h-auto gap-1 p-0 text-xs"
                          aria-label={`打开${row.name}的代码仓库`}
                          title={repositoryUrl}
                          onClick={() =>
                            void openUrl(repositoryUrl).catch((cause) =>
                              reportCaughtError(
                                'app/src/features/settings/pages/adapters.tsx',
                                cause
                              )
                            )
                          }
                        >
                          <ExternalLink aria-hidden="true" />
                          代码仓库
                        </Button>
                      )}
                      {row.platforms.length > 0 && (
                        <span>
                          · 支持平台：
                          {row.platforms
                            .map((platform) =>
                              sourceLabel(
                                platform,
                                adapters.map((item) => item.descriptor)
                              )
                            )
                            .join('、')}
                        </span>
                      )}
                    </div>
                  </div>
                  <div className="flex items-center gap-2">
                    {row.settings && !row.provider && (
                      <Button
                        variant="ghost"
                        size="icon-sm"
                        disabled={busy || pending}
                        aria-label={`设置${row.name}`}
                        title="适配器设置"
                        onClick={() => setSettingsSource(row.key)}
                      >
                        <Settings aria-hidden="true" />
                      </Button>
                    )}
                    <Button
                      variant="ghost"
                      size="icon-sm"
                      disabled={busy}
                      aria-label={`诊断日志 ${row.name}`}
                      title="诊断日志"
                      onClick={() => setDiagnosticsAdapter({ id: row.id, name: row.name })}
                    >
                      <ScrollText aria-hidden="true" />
                    </Button>
                    <Button
                      variant="ghost"
                      size="icon-sm"
                      className="text-muted-foreground hover:bg-destructive/10 hover:text-destructive"
                      aria-label={`卸载${row.name}`}
                      title={installed ? '卸载' : '内置适配器无法卸载'}
                      disabled={busy || loading || pending || !installed}
                      onClick={() => {
                        if (!installed) return
                        setError(undefined)
                        setRemoveData(false)
                        setRemoving(installed)
                      }}
                    >
                      <Trash2 aria-hidden="true" />
                    </Button>
                    <Switch
                      checked={enabled}
                      disabled={busy || loading || pending || !!loadError}
                      aria-label={`启用${row.name}`}
                      onCheckedChange={(next) => void run(row, next)}
                    />
                    {renderUpdateButton(row.id, row.name, pending)}
                  </div>
                </div>
                {row.description && (
                  <p className="mt-1.5 whitespace-pre-line text-xs leading-normal text-muted-foreground [overflow-wrap:anywhere]">
                    {row.description}
                  </p>
                )}
                <div className="mt-3 flex flex-wrap gap-1.5" aria-label="支持的能力">
                  {row.capabilities.map((capability) => (
                    <span
                      key={capability}
                      className="rounded-md bg-muted/60 px-2 py-1 text-xs text-muted-foreground"
                    >
                      {capabilityLabels[capability] ?? capability}
                    </span>
                  ))}
                </div>
                {pending && (
                  <p role="status" className="mt-2 text-xs text-muted-foreground">
                    正在加载适配器，请稍候。
                  </p>
                )}
                {loadError && <ErrorNotice error={loadError} />}
              </div>
            )
          })}
          {!loading && !filtered.length && (
            <div className="space-y-2 p-8 text-center">
              <p className="text-sm text-muted-foreground">
                {rows.length
                  ? '没有符合条件的适配器。'
                  : error
                    ? '适配器列表加载失败，请刷新重试。'
                    : '暂无音乐适配器。'}
              </p>
              {(query || statusFilter !== 'all' || capability !== 'all') && (
                <Button
                  variant="ghost"
                  size="sm"
                  onClick={() => {
                    setQuery('')
                    setStatusFilter('all')
                    setCapability('all')
                  }}
                >
                  清除筛选
                </Button>
              )}
            </div>
          )}
        </section>
        <p className="text-xs leading-relaxed text-muted-foreground">
          停用会停止该适配器的新查询和播放解析，保存的账号与播放队列仍会保留。
        </p>
      </ExtensionTabs>
      <Dialog
        open={!!review}
        onOpenChange={(open) => {
          if (!open && !busy) {
            setReview(undefined)
            setTrusted(false)
          }
        }}
      >
        <DialogContent className="max-h-[80dvh] overflow-auto">
          <DialogHeader>
            <DialogTitle>
              {review?.package.installedVersion ? '升级适配器' : '安装适配器'}
            </DialogTitle>
            <DialogDescription>
              安装前请确认来源和权限。适配器将在受控 WASM 环境中运行。
            </DialogDescription>
          </DialogHeader>
          {error && <ErrorNotice error={error} />}
          {review && (
            <div className="space-y-4">
              <div>
                <p className="font-medium">{review.package.name}</p>
                <p className="mt-1 break-all text-xs text-muted-foreground">
                  {review.package.id} · v{review.package.version}
                  {review.package.installedVersion
                    ? ` · 当前 v${review.package.installedVersion}`
                    : ''}
                </p>
                {review.package.description && (
                  <p className="mt-2 whitespace-pre-line text-sm text-muted-foreground">
                    {review.package.description}
                  </p>
                )}
              </div>
              <section aria-label="适配器权限" className="space-y-2">
                <h3 className="text-sm font-semibold">请求的权限</h3>
                {permissionLabels(review.package.permissions).length ? (
                  <ul className="list-disc space-y-1 pl-5 text-sm text-muted-foreground">
                    {permissionLabels(review.package.permissions).map((permission) => (
                      <li key={permission}>{permission}</li>
                    ))}
                  </ul>
                ) : (
                  <p className="text-sm text-muted-foreground">不请求额外 Host 权限。</p>
                )}
                {!!review.package.permissionChanges.length && (
                  <p className="text-sm text-amber-600 dark:text-amber-400">
                    新增或变化的权限：{review.package.permissionChanges.join('、')}
                  </p>
                )}
              </section>
              <label className="flex items-start gap-2 text-sm">
                <Checkbox
                  className="mt-0.5"
                  checked={trusted}
                  onCheckedChange={(checked) => setTrusted(checked)}
                />
                <span>我已阅读权限范围，并信任此适配器的来源。</span>
              </label>
            </div>
          )}
          <DialogFooter>
            <DialogClose render={<Button variant="outline" disabled={busy} />}>取消</DialogClose>
            <Button disabled={!trusted || busy} onClick={() => void installReviewed()}>
              {review?.package.installedVersion ? '确认升级' : '确认安装'}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
      <Dialog
        open={!!removing}
        onOpenChange={(open) => {
          if (!open && !busy) {
            setRemoving(undefined)
            setRemoveData(false)
          }
        }}
      >
        <DialogContent>
          <DialogHeader>
            <DialogTitle>卸载适配器</DialogTitle>
            <DialogDescription>
              {removing?.name} 将停止接收新的请求。已交付的播放资源可以继续使用。
            </DialogDescription>
          </DialogHeader>
          {error && <ErrorNotice error={error} />}
          <label className="flex items-start gap-2 text-sm">
            <Checkbox
              className="mt-0.5"
              checked={removeData}
              onCheckedChange={(checked) => setRemoveData(checked)}
            />
            <span>同时删除账号凭据和适配器专属状态（不可恢复）。</span>
          </label>
          <DialogFooter>
            <DialogClose render={<Button variant="outline" disabled={busy} />}>取消</DialogClose>
            <Button variant="destructive" disabled={busy} onClick={() => void uninstall()}>
              确认卸载
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
      <ExtensionStoreReviewDialog kind="adapter" controller={store.controller} />
    </div>
  )
}
