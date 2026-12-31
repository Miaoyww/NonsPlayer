import { reportCaughtError } from '@/lib/diagnostics'
import { ErrorNotice } from '@/components/error-notice'
import { TextSkeleton } from '@/components/music/loading'
import { useCallback, useEffect, useRef, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { open } from '@tauri-apps/plugin-dialog'
import { Blocks, RefreshCw } from 'lucide-react'
import { Button } from '@/components/ui/button'
import {
  ExtensionDropBanner,
  ExtensionInstallPage,
  ExtensionInstalledCard,
  ExtensionListHeader,
  ExtensionListSection,
  ExtensionListToolbar,
  ExtensionStoreFeedback,
  ExtensionTabs,
  openExtensionUrl
} from '../extensions/extension-list'
import {
  ExtensionPermissionDialog,
  ExtensionUninstallDialog
} from '../extensions/extension-dialogs'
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
  useExtensionStore,
  useExtensionUpdateAction
} from '../extensions/extension-store'
import { permissionLabels as sharedPermissionLabels } from '../extensions/extension-store-state'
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

function adapterPermissionItems(permissions: AdapterPermissions) {
  return [
    permissions.credentials ? 'credentials' : undefined,
    permissions.state ? 'state' : undefined
  ]
    .filter((value): value is string => !!value)
    .map((key) => ({ key, label: sharedPermissionLabels[key] ?? key }))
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
  const [removing, setRemoving] = useState<InstalledAdapterPackage>()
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
  const renderUpdate = useExtensionUpdateAction(store, 'adapter', busy || loading || !!review)
  const renderUpdateButton = (id: string, name: string, pending = false) =>
    mobile ? null : renderUpdate(id, name, pending)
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
    if (!review || running.current) return
    running.current = true
    setBusy(true)
    setError(undefined)
    try {
      await nativeCall('adapter_install', { path: review.path, authorized: true })
      setReview(undefined)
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

  const uninstall = async (keepData: boolean) => {
    if (!removing || running.current) return
    running.current = true
    setBusy(true)
    setError(undefined)
    try {
      await nativeCall('adapter_uninstall', {
        source: removing.id,
        removeData: !keepData
      })
      setRemoving(undefined)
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
      {dragging && <ExtensionDropBanner message="松开即可预览适配器安装包" />}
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
        <ExtensionStoreFeedback
          error={store.state.error}
          notice={store.state.notice}
          showError={tab === 'installed' && !store.state.review}
        />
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
          <ExtensionListSection ariaLabel="等待处理的适配器包">
            {installedPackages
              .filter((item) => !rows.some((row) => row.id === item.id))
              .map((item) => (
                <ExtensionInstalledCard
                  key={`package/${item.id}`}
                  name={item.name}
                  id={item.id}
                  version={item.version}
                  statusLabel={item.authorized ? '未加载' : '需要授权'}
                  statusTone={item.loadError ? 'error' : 'default'}
                  diagnostics={{
                    disabled: busy,
                    onClick: () => setDiagnosticsAdapter({ id: item.id, name: item.name })
                  }}
                  uninstall={{
                    title: '卸载',
                    disabled: busy || loading,
                    onClick: () => {
                      setError(undefined)
                      setRemoving(item)
                    }
                  }}
                  updateAction={renderUpdateButton(item.id, item.name)}
                  error={item.loadError ?? undefined}
                />
              ))}
          </ExtensionListSection>
        )}
        <ExtensionListSection
          ariaLabel="已安装的音乐适配器"
          empty={!loading && !filtered.length}
          emptyMessage={
            rows.length
              ? '没有符合条件的适配器。'
              : error
                ? '适配器列表加载失败，请刷新重试。'
                : '暂无音乐适配器。'
          }
          onClearFilters={
            query || statusFilter !== 'all' || capability !== 'all'
              ? () => {
                  setQuery('')
                  setStatusFilter('all')
                  setCapability('all')
                }
              : undefined
          }
          note="停用会停止该适配器的新查询和播放解析，保存的账号与播放队列仍会保留。"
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
              <ExtensionInstalledCard
                key={row.key}
                name={row.name}
                id={row.id}
                version={installed?.version}
                statusLabel={
                  pending ? '加载中' : loadError ? '加载失败' : enabled ? '已启用' : '已停用'
                }
                statusTone={loadError ? 'error' : 'default'}
                meta={
                  <>
                    {installed && !installed.authorized && <span>· 待授权</span>}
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
                  </>
                }
                repositoryUrl={repositoryUrl}
                onOpenRepository={(url) =>
                  void openExtensionUrl(url).catch((cause) =>
                    reportCaughtError('app/src/features/settings/pages/adapters.tsx', cause)
                  )
                }
                description={row.description}
                tags={row.capabilities.map((cap) => capabilityLabels[cap] ?? cap)}
                tagsAriaLabel="支持的能力"
                settings={
                  row.settings && !row.provider
                    ? {
                        title: '适配器设置',
                        disabled: busy || !!pending,
                        onClick: () => setSettingsSource(row.key)
                      }
                    : undefined
                }
                diagnostics={{
                  disabled: busy,
                  onClick: () => setDiagnosticsAdapter({ id: row.id, name: row.name })
                }}
                uninstall={{
                  title: installed ? '卸载' : '内置适配器无法卸载',
                  disabled: busy || loading || !!pending || !installed,
                  onClick: () => {
                    if (!installed) return
                    setError(undefined)
                    setRemoving(installed)
                  }
                }}
                toggle={{
                  checked: enabled,
                  disabled: busy || loading || !!pending || !!loadError,
                  onCheckedChange: (next) => void run(row, next)
                }}
                updateAction={renderUpdateButton(row.id, row.name, pending)}
                pendingMessage={pending ? '正在加载适配器，请稍候。' : undefined}
                error={loadError ?? undefined}
              />
            )
          })}
        </ExtensionListSection>
      </ExtensionTabs>
      <ExtensionPermissionDialog
        open={!!review}
        identityKey={review ? `${review.path}:${review.package.version}` : undefined}
        title={review?.package.installedVersion ? '升级适配器' : '安装适配器'}
        description="安装前请确认来源和权限。适配器将在受控 WASM 环境中运行。"
        summary={
          review
            ? {
                name: review.package.name,
                id: review.package.id,
                version: review.package.version,
                installedVersion: review.package.installedVersion,
                description: review.package.description
              }
            : undefined
        }
        permissions={review ? adapterPermissionItems(review.package.permissions) : []}
        emptyPermissionText="不请求额外 Host 权限。"
        changes={review?.package.permissionChanges}
        trustLabel="我已阅读权限范围，并信任此适配器的来源。"
        trustAriaLabel="同意适配器权限"
        confirmLabel={review?.package.installedVersion ? '确认升级' : '确认安装'}
        error={error}
        busy={busy}
        onClose={() => setReview(undefined)}
        onConfirm={() => void installReviewed()}
      />
      <ExtensionUninstallDialog
        open={!!removing}
        identityKey={removing?.id}
        title="卸载适配器"
        description={`${removing?.name ?? ''} 将停止接收新的请求。已交付的播放资源可以继续使用。`}
        keepDataLabel="保留账号凭据和适配器专属状态，重新安装时恢复。"
        keepDataAriaLabel="保留适配器数据"
        error={error}
        busy={busy}
        onClose={() => setRemoving(undefined)}
        onConfirm={(keepData) => void uninstall(keepData)}
      />
      <ExtensionStoreReviewDialog kind="adapter" controller={store.controller} />
    </div>
  )
}
