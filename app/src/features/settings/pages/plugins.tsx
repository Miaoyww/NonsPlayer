import { reportCaughtError } from '@/lib/diagnostics'
import { ErrorNotice } from '@/components/error-notice'
import { useCallback, useEffect, useRef, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { open } from '@tauri-apps/plugin-dialog'
import { FolderOpen, Package } from 'lucide-react'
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
  ExtensionUninstallDialog,
  type ExtensionPermissionItem
} from '../extensions/extension-dialogs'
import { errorText, nativeCall } from '@/lib/player'
import { usePlugins } from '@/plugins/host'
import type { PluginDescriptor, PluginManifest } from '@/plugins/types'
import { PluginConfigurationPage } from '../plugins/configuration-page'
import { ExtensionDiagnosticsDialog } from '../extensions/diagnostics-dialog'
import {
  ExtensionAutoUpdateToggle,
  ExtensionStore,
  ExtensionStoreReviewDialog,
  useExtensionStore,
  useExtensionUpdateAction
} from '../extensions/extension-store'
import { permissionLabels } from '../extensions/extension-store-state'

const statusFilters = [
  ['all', '全部'],
  ['loaded', '已加载'],
  ['unloaded', '未加载'],
  ['error', '加载异常']
] as const

function pluginEnablePermissions(manifest: PluginManifest): ExtensionPermissionItem[] {
  return manifest.permissions.map((permission) => {
    const wildcardFiles = permission === 'files:selected' && manifest.fileRoots?.includes('*')
    const sensitive =
      permission === 'account:credentials' ||
      permission === 'process:spawn' ||
      permission === 'audio:analyze' ||
      permission === 'music:write' ||
      wildcardFiles
    const label = wildcardFiles
      ? '敏感权限：读写任意文件'
      : permission === 'account:credentials'
        ? '敏感权限：读取 NonsPlayer 的网易云账户凭证'
        : permission === 'process:spawn' && manifest.processPrograms?.length
          ? `${permissionLabels[permission] ?? permission}（${manifest.processPrograms.join('、')}）`
          : permission === 'ipc:connect' && manifest.ipcChannels?.length
            ? `${permissionLabels[permission] ?? permission}（${manifest.ipcChannels.join('、')}）`
            : (permissionLabels[permission] ?? permission)
    return { key: permission, label, sensitive }
  })
}

function pluginEnableWarnings(manifest: PluginManifest): string[] {
  const warnings: string[] = []
  if (manifest.permissions.includes('process:spawn')) {
    warnings.push(
      `${
        manifest.processPrograms?.includes('*')
          ? '此插件的程序白名单包含 *，可启动任意本机程序。'
          : `此插件可启动白名单内的本机程序（${manifest.processPrograms?.join('、') ?? ''}）。`
      }程序拥有当前系统用户的文件和网络访问能力，不受插件目录和域名授权限制。停用插件或退出应用时结束其进程树。请仅授权你信任的插件。`
    )
  }
  if (manifest.permissions.includes('audio:analyze')) {
    warnings.push(
      '此插件可读取当前或队列曲目的解码音频采样（不含本地路径与播放地址）。对未缓存在线曲目发起分析时，可能产生额外的网络下载与流量消耗。'
    )
  }
  if (manifest.permissions.includes('account:credentials')) {
    warnings.push(
      '此插件可以读取当前账号的登录 Cookie，并以你的账号身份请求网易云服务。请仅授权你信任的插件。'
    )
  }
  warnings.push(
    '此插件可访问任意网络地址，发送其可读取的数据。若同时授权账户凭证，登录 Cookie 也可能被发送到其他网站。请仅授权你信任的插件。'
  )
  if (manifest.fileRoots?.includes('*')) {
    warnings.push(
      '此插件可读取、创建、修改和删除当前用户能够访问的任意文件，不受已授权目录限制。若同时授予网络权限，它也可能发送文件内容。请仅授权你信任的插件。'
    )
  }
  return warnings
}

function pluginUpgradePermissions(manifest: PluginManifest): ExtensionPermissionItem[] {
  const items: ExtensionPermissionItem[] = manifest.permissions.map((permission) => ({
    key: permission,
    label: permissionLabels[permission] ?? permission
  }))
  if (manifest.fileRoots?.length)
    items.push({ key: 'fileRoots', label: `文件范围：${manifest.fileRoots.join('、')}` })
  if (manifest.ipcChannels?.length)
    items.push({
      key: 'ipcChannels',
      label: `本地通道白名单：${manifest.ipcChannels.join('、')}`
    })
  if (manifest.processPrograms?.length)
    items.push({
      key: 'processPrograms',
      label: `程序白名单：${manifest.processPrograms.join('、')}`
    })
  return items
}

export function PluginsPage({ initialPluginId }: { initialPluginId?: string } = {}) {
  const { plugins } = usePlugins()
  const [busy, setBusy] = useState(false)
  const [storeBusy, setStoreBusy] = useState(false)
  const [upgrade, setUpgrade] = useState<{ path: string; manifest: PluginManifest }>()
  const [error, setError] = useState<string>()
  const [review, setReview] = useState<PluginDescriptor>()
  const [removing, setRemoving] = useState<PluginDescriptor>()
  const [configuring, setConfiguring] = useState<string | undefined>(initialPluginId)
  const [diagnosticsPlugin, setDiagnosticsPlugin] = useState<{ id: string; name: string }>()
  useEffect(() => {
    if (initialPluginId) setConfiguring(initialPluginId)
  }, [initialPluginId])
  const [statusFilter, setStatusFilter] = useState('all')
  const [tab, setTab] = useState('installed')
  const [query, setQuery] = useState('')
  const [dragging, setDragging] = useState(false)
  const pageRef = useRef<HTMLDivElement>(null)
  const running = useRef(false)
  const storeRunning = useRef(false)
  const installed = useRef(plugins)
  installed.current = plugins
  const handleStoreBusyChange = useCallback((value: boolean) => {
    storeRunning.current = value
    setStoreBusy(value)
  }, [])
  const handleStoreInstalled = useCallback(() => {
    setQuery('')
    setStatusFilter('all')
    setTab('installed')
  }, [])
  const store = useExtensionStore('plugin', {
    enabled: isTauri(),
    onBusyChange: handleStoreBusyChange,
    onInstalled: handleStoreInstalled
  })
  const renderUpdateButton = useExtensionUpdateAction(store, 'plugin', busy || !!upgrade)
  const installPath = useCallback(async (path: string, multiple = false) => {
    if (installed.current.length) {
      const manifest = await nativeCall<PluginManifest>('plugin_package_preview', { path })
      if (installed.current.some((plugin) => plugin.manifest.id === manifest.id)) {
        if (multiple) throw new Error('升级插件时请一次选择一个安装包。')
        setUpgrade({ path, manifest })
        return
      }
    }
    await nativeCall('plugin_install', { path })
    setQuery('')
    setStatusFilter('unloaded')
    setTab('installed')
  }, [])
  const run = useCallback(async (work: () => Promise<unknown>) => {
    if (running.current || storeRunning.current) return false
    running.current = true
    setBusy(true)
    setError(undefined)
    try {
      await work()
      return true
    } catch (error) {
      reportCaughtError('app/src/features/settings/pages/plugins.tsx', error)

      setError(errorText(error))
      return false
    } finally {
      running.current = false
      setBusy(false)
    }
  }, [])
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
        const surface =
          pageRef.current?.closest('section[aria-label="插件设置"]') ?? pageRef.current
        const bounds = surface?.getBoundingClientRect()
        const x = payload.position.x / window.devicePixelRatio
        const y = payload.position.y / window.devicePixelRatio
        const inside =
          !!bounds && x >= bounds.left && x <= bounds.right && y >= bounds.top && y <= bounds.bottom
        setDragging(inside && payload.type !== 'drop' && !running.current && !storeRunning.current)
        if (payload.type !== 'drop' || !inside || running.current || storeRunning.current) return
        void run(async () => {
          if (!payload.paths.length || payload.paths.some((path) => !/\.zip$/i.test(path)))
            throw new Error('请拖入 .zip 格式的插件安装包。')
          const failures: string[] = []
          for (const path of new Set(payload.paths)) {
            try {
              await installPath(path, payload.paths.length > 1)
            } catch (error) {
              reportCaughtError('app/src/features/settings/pages/plugins.tsx', error)

              failures.push(`${path.split(/[\\/]/).pop()}：${errorText(error)}`)
            }
          }
          if (failures.length) throw new Error(failures.join('\n'))
        })
      })
      .then((cleanup) => {
        if (disposed) cleanup()
        else unlisten = cleanup
      })
      .catch((error) => {
        reportCaughtError('app/src/features/settings/pages/plugins.tsx', error)

        if (!disposed) setError(errorText(error))
      })
    return () => {
      disposed = true
      unlisten?.()
    }
  }, [run, installPath])
  const search = query.trim().toLocaleLowerCase()
  const filteredPlugins = plugins.filter((plugin) => {
    const matchesStatus =
      statusFilter === 'all' ||
      (statusFilter === 'error' ? !!plugin.error : plugin.loaded === (statusFilter === 'loaded'))
    return (
      matchesStatus &&
      `${plugin.manifest.name} ${plugin.manifest.id} ${plugin.manifest.description ?? ''}`
        .toLocaleLowerCase()
        .includes(search)
    )
  })
  function resetReview() {
    setReview(undefined)
    setRemoving(undefined)
  }
  const selectedPlugin = plugins.find((plugin) => plugin.manifest.id === configuring)
  const action = (id: string, action: string, confirmed = false) =>
    run(() => nativeCall('plugin_action', { id, action, confirmed }))
  function install(directory: boolean) {
    void run(async () => {
      const path = await open({
        directory,
        multiple: false,
        title: directory ? '选择插件目录' : '选择插件 ZIP',
        filters: directory ? undefined : [{ name: '插件包', extensions: ['zip'] }]
      })
      if (typeof path === 'string') {
        await installPath(path)
      }
    })
  }
  if (selectedPlugin)
    return (
      <PluginConfigurationPage
        key={`${selectedPlugin.manifest.id}:${selectedPlugin.generation}`}
        plugin={selectedPlugin}
        back={() => setConfiguring(undefined)}
      />
    )
  return (
    <div ref={pageRef} className="flex flex-col gap-4" aria-busy={busy}>
      <ExtensionListHeader
        title="插件设置"
        description="管理播放器扩展，从商店或本地安装插件。"
        icon={<Package aria-hidden="true" className="size-5" />}
        busy={busy || storeBusy || !isTauri()}
        onRefresh={() => {
          void run(() => nativeCall('plugin_discover'))
          if (!store.state.busy) void store.controller.load()
        }}
      >
        <Button
          variant="ghost"
          size="sm"
          disabled={busy || storeBusy || !isTauri()}
          onClick={() => void run(() => nativeCall('plugin_open_folder'))}
        >
          <FolderOpen aria-hidden="true" />
          打开文件夹
        </Button>
      </ExtensionListHeader>
      {dragging && <ExtensionDropBanner message="松开即可安装插件" />}
      {error && !upgrade && !review && !removing && <ErrorNotice error={error} />}
      <ExtensionPermissionDialog
        open={!!upgrade}
        identityKey={upgrade ? `${upgrade.path}:${upgrade.manifest.version}` : undefined}
        title="升级插件"
        description={
          upgrade
            ? `${upgrade.manifest.name}：${
                plugins.find((plugin) => plugin.manifest.id === upgrade.manifest.id)?.manifest
                  .version ?? ''
              } → ${upgrade.manifest.version}。保留配置和数据。`
            : ''
        }
        permissionHeading="请确认新版本的权限范围"
        permissions={upgrade ? pluginUpgradePermissions(upgrade.manifest) : []}
        emptyPermissionText="未请求额外权限"
        warnings={[
          '前端代码与播放器共享界面环境。任意网络地址、文件、账号凭据或程序执行权限可能允许访问或发送个人数据。请仅升级你信任的插件。'
        ]}
        trustLabel="我已阅读并同意新版本的权限，信任此插件。"
        trustAriaLabel="同意升级插件权限"
        confirmLabel="确认升级"
        busyLabel="正在升级…"
        error={error}
        busy={busy}
        onClose={() => setUpgrade(undefined)}
        onConfirm={() =>
          void run(async () => {
            if (!upgrade) return
            await nativeCall('plugin_install', {
              path: upgrade.path,
              confirmed: true,
              expectedManifest: upgrade.manifest
            })
            setUpgrade(undefined)
            setQuery('')
            setStatusFilter('all')
            setTab('installed')
          })
        }
      />
      <ExtensionPermissionDialog
        open={!!review}
        identityKey={review ? `${review.manifest.id}:${review.manifest.version}` : undefined}
        title="启用前确认"
        description={review ? `${review.manifest.name} · v${review.manifest.version}` : ''}
        permissions={review ? pluginEnablePermissions(review.manifest) : []}
        emptyPermissionText="未请求额外权限"
        warnings={review ? pluginEnableWarnings(review.manifest) : []}
        note="前端插件与播放器运行在同一界面环境，能够执行代码。只启用你信任的插件；WASM 权限限制不代表前端沙箱。"
        trustLabel="我信任此插件并同意以上权限"
        trustAriaLabel="同意插件权限"
        confirmLabel="确认启用"
        error={error}
        busy={busy}
        onClose={() => setReview(undefined)}
        onConfirm={() => {
          if (!review) return
          const id = review.manifest.id
          void action(id, 'enable', true).then((ok) => {
            if (ok) setReview(undefined)
          })
        }}
      />
      <ExtensionUninstallDialog
        open={!!removing}
        identityKey={removing?.manifest.id}
        title="卸载插件"
        description={`${removing?.manifest.name ?? ''} 将停止运行。外部授权目录不会被清理。`}
        keepDataLabel="保留插件配置、独立存储和专属数据目录，重新安装时恢复。"
        keepDataAriaLabel="保留插件数据"
        error={error}
        busy={busy}
        onClose={() => setRemoving(undefined)}
        onConfirm={(keepData) => {
          if (!removing) return
          const id = removing.manifest.id
          void action(id, keepData ? 'uninstall-keep-data' : 'uninstall').then((ok) => {
            if (ok) setRemoving(undefined)
          })
        }}
      />
      <ExtensionDiagnosticsDialog
        target={diagnosticsPlugin}
        listCommand="plugin_diagnostics_list"
        clearCommand="plugin_diagnostics_clear"
        logScope="settings.plugins.diagnostics"
        onClose={() => setDiagnosticsPlugin(undefined)}
      />
      <ExtensionTabs
        noun="插件"
        value={tab}
        onValueChange={(value) => {
          setTab(value)
          resetReview()
        }}
        action={
          <ExtensionAutoUpdateToggle
            disabled={busy || storeBusy || !isTauri()}
            value={store.state.index?.autoUpdate}
          />
        }
        installation={
          <ExtensionInstallPage
            noun="插件"
            available
            busy={busy || storeBusy || !isTauri()}
            onZip={() => install(false)}
            onDirectory={() => install(true)}
          >
            <ExtensionStore
              kind="plugin"
              controller={store.controller}
              busy={busy || !!upgrade}
              onBusyChange={handleStoreBusyChange}
              onInstalled={handleStoreInstalled}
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
          noun="插件"
          query={query}
          onQueryChange={(value) => {
            setQuery(value)
            resetReview()
          }}
          status={statusFilter}
          onStatusChange={(value) => {
            setStatusFilter(value)
            resetReview()
          }}
          statuses={statusFilters}
          count={filteredPlugins.length}
          total={plugins.length}
        />
        <ExtensionListSection
          ariaLabel="已安装的插件"
          empty={filteredPlugins.length === 0}
          emptyMessage={plugins.length ? '没有符合条件的插件。' : '暂无已安装的插件。'}
          onClearFilters={
            query || statusFilter !== 'all'
              ? () => {
                  setQuery('')
                  setStatusFilter('all')
                  resetReview()
                }
              : undefined
          }
          note="停用会停止插件运行，已保存的数据仍会保留。"
        >
          {filteredPlugins.map((plugin) => (
            <ExtensionInstalledCard
              key={plugin.manifest.id}
              name={plugin.manifest.name}
              id={plugin.manifest.id}
              version={plugin.manifest.version}
              statusLabel={
                plugin.error
                  ? '发生错误'
                  : plugin.loaded
                    ? '已加载'
                    : plugin.enabled
                      ? '待加载'
                      : '已停用'
              }
              statusTone={plugin.error ? 'error' : 'default'}
              meta={
                plugin.manifest.authors?.length ? (
                  <span className="break-words">
                    · {plugin.manifest.authors.map((author) => author.name).join('、')}
                  </span>
                ) : undefined
              }
              repositoryUrl={plugin.manifest.repository ?? undefined}
              repositoryDisabled={busy}
              onOpenRepository={(url) => void run(() => openExtensionUrl(url))}
              description={plugin.manifest.description ?? undefined}
              settings={{
                title: '插件设置',
                disabled:
                  busy ||
                  !(
                    plugin.manifest.configuration ||
                    plugin.manifest.permissions.some(
                      (p) => p === 'files:data' || p === 'files:selected'
                    )
                  ),
                onClick: () => setConfiguring(plugin.manifest.id)
              }}
              diagnostics={{
                disabled: busy,
                onClick: () =>
                  setDiagnosticsPlugin({ id: plugin.manifest.id, name: plugin.manifest.name })
              }}
              uninstall={{
                title: '卸载插件',
                disabled: busy,
                onClick: () => {
                  setError(undefined)
                  setRemoving(plugin)
                  setReview(undefined)
                }
              }}
              toggle={{
                checked: plugin.enabled,
                disabled: busy,
                onCheckedChange: (enabled) => {
                  if (!enabled) void action(plugin.manifest.id, 'disable')
                  else {
                    setError(undefined)
                    setReview(plugin)
                    setRemoving(undefined)
                  }
                }
              }}
              updateAction={renderUpdateButton(plugin.manifest.id, plugin.manifest.name)}
              error={plugin.error ?? undefined}
            />
          ))}
        </ExtensionListSection>
      </ExtensionTabs>
      <ExtensionStoreReviewDialog kind="plugin" controller={store.controller} />
    </div>
  )
}
