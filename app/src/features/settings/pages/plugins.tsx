import { reportCaughtError } from '@/lib/diagnostics'
import { ErrorNotice } from '@/components/error-notice'
import { Switch } from '@/components/ui/switch'
import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { open } from '@tauri-apps/plugin-dialog'
import { openUrl } from '@tauri-apps/plugin-opener'
import { ExternalLink, FolderOpen, Package, ScrollText, Settings, Trash2 } from 'lucide-react'
import { Button } from '@/components/ui/button'
import {
  ExtensionInstallPage,
  ExtensionTabs,
  ExtensionListHeader,
  ExtensionListToolbar
} from '../extensions/extension-list'
import { errorText, nativeCall } from '@/lib/player'
import { usePlugins } from '@/plugins/host'
import type { PluginDescriptor, PluginManifest } from '@/plugins/types'
import { PluginConfigurationPage } from '../plugins/configuration-page'
import { ExtensionDiagnosticsDialog } from '../extensions/diagnostics-dialog'
import {
  ExtensionAutoUpdateToggle,
  ExtensionStore,
  ExtensionStoreReviewDialog,
  ExtensionStoreUpdateButton,
  useExtensionStore,
  type StoreEntry
} from '../extensions/extension-store'
import { unavailableReason } from '../extensions/extension-store-state'
import { LocalPluginUpgrade } from '../extensions/local-plugin-upgrade'

const permissionLabels: Record<string, string> = {
  'clipboard:read': '读取剪贴板文本及监听变化',
  secrets: '管理插件自己的系统凭据',
  'account:credentials': '敏感权限：读取 NonsPlayer 的网易云账户凭证',
  'music:metadata': '读取音乐来源的公开音乐信息',
  'music:library': '读取当前账号的音乐库、收藏和听歌记录',
  'music:write': '敏感权限：更改当前账号的收藏、歌单和推荐',
  'player:read': '读取播放状态',
  'player:control': '控制播放',
  'audio:analyze': '敏感权限：读取当前或队列曲目的离线音频分析流（可能触发在线下载）',
  'lyrics:read': '读取当前播放曲目的歌词及变化事件',
  'process:spawn': '敏感权限：启动白名单内的本机程序并管理其输入输出',
  'ipc:connect': '连接白名单内的本机应用通道（IPC）',
  'window:manage': '创建和管理插件独立窗口（含置顶、透明和鼠标穿透）',
  storage: '保存独立插件数据',
  ui: '运行受信任的界面代码',
  config: '管理独立插件配置',
  'files:data': '读写插件专属数据目录',
  'files:selected': '申请访问用户选择的外部目录'
}
const statusFilters = [
  ['all', '全部'],
  ['loaded', '已加载'],
  ['unloaded', '未加载'],
  ['error', '加载异常']
] as const

export function PluginsPage({ initialPluginId }: { initialPluginId?: string } = {}) {
  const { plugins } = usePlugins()
  const [busy, setBusy] = useState(false)
  const [storeBusy, setStoreBusy] = useState(false)
  const [upgrade, setUpgrade] = useState<{ path: string; manifest: PluginManifest }>()
  const [error, setError] = useState<string>()
  const [review, setReview] = useState<PluginDescriptor>()
  const [trusted, setTrusted] = useState(false)
  const [removing, setRemoving] = useState<string>()
  const [keepData, setKeepData] = useState(true)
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
  const updatableEntries = useMemo(() => {
    const map = new Map<string, StoreEntry>()
    for (const entry of store.state.index?.plugins ?? []) {
      if (entry.updateAvailable && !unavailableReason(entry)) map.set(entry.id, entry)
    }
    return map
  }, [store.state.index])
  const renderUpdateButton = (id: string, name: string) => {
    const entry = updatableEntries.get(id)
    const source = store.state.index?.source
    if (!entry || !source) return null
    const preparing = store.state.phase === 'prepare' && store.state.preparingId === entry.id
    return (
      <ExtensionStoreUpdateButton
        entry={entry}
        name={name}
        preparing={preparing}
        disabled={busy || !!upgrade || store.state.busy || store.state.loading}
        onClick={() => void store.controller.prepare(entry, source)}
      />
    )
  }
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
    if (running.current || storeRunning.current) return
    running.current = true
    setBusy(true)
    setError(undefined)
    try {
      await work()
    } catch (error) {
      reportCaughtError('app/src/features/settings/pages/plugins.tsx', error)

      setError(errorText(error))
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
    setTrusted(false)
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
      {dragging && (
        <div
          role="status"
          className="rounded-lg border border-dashed border-primary bg-primary/5 p-3 text-sm font-medium"
        >
          松开即可安装插件
        </div>
      )}
      {error && <ErrorNotice error={error} />}
      <LocalPluginUpgrade
        packageInfo={upgrade?.manifest}
        installedVersion={
          plugins.find((plugin) => plugin.manifest.id === upgrade?.manifest.id)?.manifest.version
        }
        busy={busy}
        error={error}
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
        {tab === 'installed' && store.state.error && !store.state.review && (
          <ErrorNotice error={store.state.error} />
        )}
        {tab === 'installed' && store.state.notice && (
          <p role="status" className="text-sm">
            {store.state.notice}
          </p>
        )}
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
        <section
          aria-label="已安装的插件"
          className="divide-y divide-border rounded-xl border border-border"
        >
          {filteredPlugins.length === 0 && (
            <div className="space-y-2 p-8 text-center">
              <p className="text-sm text-muted-foreground">
                {plugins.length ? '没有符合条件的插件。' : '暂无已安装的插件。'}
              </p>
              {(query || statusFilter !== 'all') && (
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() => {
                    setQuery('')
                    setStatusFilter('all')
                    resetReview()
                  }}
                >
                  清除筛选
                </Button>
              )}
            </div>
          )}
          {filteredPlugins.map((plugin) => (
            <section key={plugin.manifest.id} className="min-w-0 p-4">
              <div className="flex flex-wrap items-start justify-between gap-3">
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <h3 className="break-words text-sm font-semibold">{plugin.manifest.name}</h3>
                    <span
                      className={`rounded-md px-1.5 py-0.5 text-xs ${plugin.error ? 'bg-destructive/10 text-destructive' : 'bg-muted text-muted-foreground'}`}
                    >
                      {plugin.error
                        ? '发生错误'
                        : plugin.loaded
                          ? '已加载'
                          : plugin.enabled
                            ? '待加载'
                            : '已停用'}
                    </span>
                  </div>
                  <div className="mt-1 flex flex-wrap items-center gap-x-2 text-xs text-muted-foreground">
                    <span className="break-all">{plugin.manifest.id}</span>
                    <span className="tabular-nums">· v{plugin.manifest.version}</span>
                    {plugin.manifest.authors?.length ? (
                      <span className="break-words">
                        · {plugin.manifest.authors.map((author) => author.name).join('、')}
                      </span>
                    ) : null}
                    {plugin.manifest.repository && (
                      <Button
                        variant="link"
                        size="xs"
                        className="h-auto gap-1 p-0 text-xs"
                        disabled={busy}
                        aria-label={`打开 ${plugin.manifest.name} 的代码仓库`}
                        title={plugin.manifest.repository}
                        onClick={() =>
                          void run(() =>
                            isTauri()
                              ? openUrl(plugin.manifest.repository!)
                              : Promise.resolve(
                                  window.open(
                                    plugin.manifest.repository!,
                                    '_blank',
                                    'noopener,noreferrer'
                                  )
                                )
                          )
                        }
                      >
                        <ExternalLink aria-hidden="true" />
                        代码仓库
                      </Button>
                    )}
                  </div>
                </div>
                <div className="ml-auto flex flex-wrap items-center gap-1">
                  <Button
                    variant="ghost"
                    size="icon-sm"
                    disabled={busy}
                    aria-label={`诊断日志 ${plugin.manifest.name}`}
                    title="诊断日志"
                    onClick={() =>
                      setDiagnosticsPlugin({ id: plugin.manifest.id, name: plugin.manifest.name })
                    }
                  >
                    <ScrollText aria-hidden="true" />
                  </Button>
                  <Button
                    variant="ghost"
                    size="icon-sm"
                    disabled={
                      busy ||
                      !(
                        plugin.manifest.configuration ||
                        plugin.manifest.permissions.some(
                          (p) => p === 'files:data' || p === 'files:selected'
                        )
                      )
                    }
                    aria-label={`设置 ${plugin.manifest.name}`}
                    title="插件设置"
                    onClick={() => setConfiguring(plugin.manifest.id)}
                  >
                    <Settings aria-hidden="true" />
                  </Button>
                  <Button
                    disabled={busy}
                    variant="ghost"
                    size="icon-sm"
                    className="text-muted-foreground hover:bg-destructive/10 hover:text-destructive"
                    aria-label={`卸载 ${plugin.manifest.name}`}
                    title="卸载插件"
                    onClick={() => {
                      setRemoving(plugin.manifest.id)
                      setKeepData(true)
                      setReview(undefined)
                    }}
                  >
                    <Trash2 aria-hidden="true" />
                  </Button>
                  <Switch
                    aria-label={`启用${plugin.manifest.name}`}
                    checked={plugin.enabled}
                    disabled={busy}
                    onCheckedChange={(enabled) => {
                      if (!enabled) void action(plugin.manifest.id, 'disable')
                      else {
                        setReview(plugin)
                        setTrusted(false)
                        setRemoving(undefined)
                      }
                    }}
                  />
                  {renderUpdateButton(plugin.manifest.id, plugin.manifest.name)}
                </div>
              </div>
              {plugin.manifest.description && (
                <p className="mt-1.5 whitespace-pre-line text-xs leading-normal text-muted-foreground [overflow-wrap:anywhere]">
                  {plugin.manifest.description}
                </p>
              )}
              {plugin.error && <ErrorNotice error={plugin.error} />}
              {review?.manifest.id === plugin.manifest.id && (
                <div className="mt-4 rounded-lg bg-muted/50 p-4 text-sm">
                  <h4 className="font-semibold">启用前确认</h4>
                  <ul className="my-3 list-disc space-y-1 pl-5">
                    {plugin.manifest.permissions.map((p) => (
                      <li
                        key={p}
                        className={
                          p === 'account:credentials' ||
                          p === 'process:spawn' ||
                          p === 'audio:analyze' ||
                          p === 'music:write' ||
                          (p === 'files:selected' && plugin.manifest.fileRoots?.includes('*'))
                            ? 'font-semibold text-destructive'
                            : undefined
                        }
                      >
                        {p === 'files:selected' && plugin.manifest.fileRoots?.includes('*')
                          ? '敏感权限：读写任意文件'
                          : p === 'process:spawn' && plugin.manifest.processPrograms?.length
                            ? `${permissionLabels[p]}（${plugin.manifest.processPrograms.join('、')}）`
                            : p === 'ipc:connect' && plugin.manifest.ipcChannels?.length
                              ? `${permissionLabels[p]}（${plugin.manifest.ipcChannels.join('、')}）`
                              : (permissionLabels[p] ?? p)}
                      </li>
                    ))}
                  </ul>
                  {plugin.manifest.permissions.includes('process:spawn') && (
                    <p
                      role="alert"
                      className="mb-3 rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-destructive"
                    >
                      {plugin.manifest.processPrograms?.includes('*')
                        ? '此插件的程序白名单包含 *，可启动任意本机程序。'
                        : `此插件可启动白名单内的本机程序（${plugin.manifest.processPrograms?.join('、') ?? ''}）。`}
                      程序拥有当前系统用户的文件和网络访问能力，不受插件目录和域名授权限制。停用插件或退出应用时结束其进程树。请仅授权你信任的插件。
                    </p>
                  )}
                  {plugin.manifest.permissions.includes('audio:analyze') && (
                    <p
                      role="alert"
                      className="mb-3 rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-destructive"
                    >
                      此插件可读取当前或队列曲目的解码音频采样（不含本地路径与播放地址）。对未缓存在线曲目发起分析时，可能产生额外的网络下载与流量消耗。
                    </p>
                  )}
                  {plugin.manifest.permissions.includes('account:credentials') && (
                    <p
                      role="alert"
                      className="mb-3 rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-destructive"
                    >
                      此插件可以读取当前账号的登录
                      Cookie，并以你的账号身份请求网易云服务。请仅授权你信任的插件。
                    </p>
                  )}
                  <p
                    role="alert"
                    className="mb-3 rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-destructive"
                  >
                    此插件可访问任意网络地址，发送其可读取的数据。若同时授权账户凭证，登录 Cookie
                    也可能被发送到其他网站。请仅授权你信任的插件。
                  </p>
                  {plugin.manifest.fileRoots?.includes('*') && (
                    <p
                      role="alert"
                      className="mb-3 rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-destructive"
                    >
                      此插件可读取、创建、修改和删除当前用户能够访问的任意文件，不受已授权目录限制。
                      若同时授予网络权限，它也可能发送文件内容。请仅授权你信任的插件。
                    </p>
                  )}
                  <p className="leading-6 text-muted-foreground">
                    前端插件与播放器运行在同一界面环境，能够执行代码。只启用你信任的插件；WASM
                    权限限制不代表前端沙箱。
                  </p>
                  <label className="my-3 flex items-center gap-2">
                    <Switch
                      aria-label="同意插件权限"
                      checked={trusted}
                      onCheckedChange={setTrusted}
                    />
                    我信任此插件并同意以上权限
                  </label>
                  <div className="flex gap-2">
                    <Button
                      disabled={!trusted || busy}
                      onClick={() => {
                        void action(plugin.manifest.id, 'enable', true)
                        setReview(undefined)
                      }}
                    >
                      确认启用
                    </Button>
                    <Button variant="ghost" onClick={() => setReview(undefined)}>
                      取消
                    </Button>
                  </div>
                </div>
              )}
              {removing === plugin.manifest.id && (
                <div className="mt-4 rounded-lg bg-muted/50 p-4 text-sm">
                  <p>
                    默认保留插件配置、独立存储和专属数据目录，重新安装时恢复；关闭下方选项后清理这些数据。外部授权目录不会被清理。
                  </p>
                  <label className="mt-3 flex items-center gap-2">
                    <Switch
                      aria-label="保留插件数据"
                      checked={keepData}
                      onCheckedChange={setKeepData}
                      disabled={busy}
                    />
                    保留插件数据，重新安装时恢复
                  </label>
                  <div className="mt-3 flex gap-2">
                    <Button
                      variant="destructive"
                      disabled={busy}
                      onClick={() => {
                        void action(
                          plugin.manifest.id,
                          keepData ? 'uninstall-keep-data' : 'uninstall'
                        )
                        setRemoving(undefined)
                      }}
                    >
                      确认卸载
                    </Button>
                    <Button variant="ghost" onClick={() => setRemoving(undefined)}>
                      取消
                    </Button>
                  </div>
                </div>
              )}
            </section>
          ))}
        </section>
        <p className="text-xs leading-relaxed text-muted-foreground">
          停用会停止插件运行，已保存的数据仍会保留。
        </p>
      </ExtensionTabs>
      <ExtensionStoreReviewDialog kind="plugin" controller={store.controller} />
    </div>
  )
}
