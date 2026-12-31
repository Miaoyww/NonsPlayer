import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { Download, LoaderCircle, RefreshCw, Search, Store } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { Switch } from '@/components/ui/switch'
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue
} from '@/components/ui/select'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle
} from '@/components/ui/dialog'
import { ErrorNotice } from '@/components/error-notice'
import { TextSkeleton } from '@/components/music/loading'
import { InfiniteLoad } from '@/components/music/infinite-load'
import { nativeCall, errorText } from '@/lib/player'
import { reportCaughtError } from '@/lib/diagnostics'
import { cn } from '@/lib/utils'
import { ExtensionStoreCard } from './extension-store-card'
import {
  ExtensionStoreController,
  permissionLines,
  searchEntries,
  sortEntries,
  storeSortOptions,
  unavailableReason,
  type StoreEntry,
  type StoreKind,
  type StoreSort
} from './extension-store-state'

export type { StoreEntry } from './extension-store-state'

export interface ExtensionStoreProps {
  kind: StoreKind
  busy?: boolean
  onInstalled: () => void | Promise<void>
  installed?: readonly { id: string; version?: string }[]
  onBusyChange?: (busy: boolean) => void
  entriesFilter?: (entry: StoreEntry) => boolean
  controller?: ExtensionStoreController
}

export function useExtensionStore(
  kind: StoreKind,
  options: {
    enabled?: boolean
    onInstalled: () => void | Promise<void>
    onBusyChange?: (busy: boolean) => void
  }
) {
  const enabled = options.enabled ?? true
  const callbacks = useRef({
    onInstalled: options.onInstalled,
    onBusyChange: options.onBusyChange
  })
  callbacks.current = {
    onInstalled: options.onInstalled,
    onBusyChange: options.onBusyChange
  }
  const controller = useMemo(
    () =>
      new ExtensionStoreController(kind, nativeCall, {
        onInstalled: () => callbacks.current.onInstalled(),
        onBusyChange: (value) => callbacks.current.onBusyChange?.(value),
        report: (cause) => reportCaughtError('settings.extension-store', cause),
        errorText
      }),
    [kind]
  )
  const state = useSyncExternalStore(controller.subscribe, controller.getSnapshot)
  useEffect(() => {
    if (!enabled) return
    controller.activate()
    return () => controller.dispose()
  }, [controller, enabled])
  return { controller, state }
}

export function ExtensionAutoUpdateToggle({
  disabled = false,
  value
}: {
  disabled?: boolean
  value?: boolean
}) {
  const [autoUpdate, setAutoUpdate] = useState(true)
  const [busy, setBusy] = useState(false)
  const serial = useRef(0)

  useEffect(() => {
    if (typeof value === 'boolean') {
      serial.current++
      setAutoUpdate(value)
    }
  }, [value])

  useEffect(() => {
    if (!isTauri()) return
    let active = true
    const request = ++serial.current
    void nativeCall<boolean>('extension_store_auto_update_get')
      .then((saved) => {
        if (active && serial.current === request) setAutoUpdate(saved)
      })
      .catch((cause) => reportCaughtError('settings.extension-store.auto-update.get', cause))
    return () => {
      active = false
    }
  }, [])

  return (
    <label
      className="flex shrink-0 items-center gap-2 text-xs text-muted-foreground"
      title="后台自动更新已安装的插件与适配器（仅在权限未扩大且空闲时生效）"
    >
      <span>自动更新</span>
      <Switch
        aria-label="扩展后台自动更新"
        checked={autoUpdate}
        disabled={disabled || busy}
        onCheckedChange={(checked) => {
          const next = checked === true
          serial.current++
          setBusy(true)
          void nativeCall<boolean>('extension_store_auto_update_set', { enabled: next })
            .then((saved) => setAutoUpdate(saved))
            .catch((cause) => reportCaughtError('settings.extension-store.auto-update', cause))
            .finally(() => setBusy(false))
        }}
      />
    </label>
  )
}

export function useExtensionUpdateAction(
  store: {
    controller: ExtensionStoreController
    state: ReturnType<ExtensionStoreController['getSnapshot']>
  },
  kind: StoreKind,
  disabled: boolean
) {
  const entries = kind === 'plugin' ? store.state.index?.plugins : store.state.index?.adapters
  const updatable = useMemo(() => {
    const map = new Map<string, StoreEntry>()
    for (const entry of entries ?? []) {
      if (entry.updateAvailable && !unavailableReason(entry)) map.set(entry.id, entry)
    }
    return map
  }, [entries])
  const source = store.state.index?.source
  return (id: string, name: string, pending = false) => {
    const entry = updatable.get(id)
    if (!entry || !source) return null
    const preparing = store.state.phase === 'prepare' && store.state.preparingId === entry.id
    return (
      <ExtensionStoreUpdateButton
        entry={entry}
        name={name}
        preparing={preparing}
        disabled={disabled || store.state.busy || store.state.loading || pending}
        onClick={() => void store.controller.prepare(entry, source)}
      />
    )
  }
}

export function ExtensionStoreUpdateButton({
  entry,
  name,
  preparing,
  disabled,
  onClick
}: {
  entry: StoreEntry
  name: string
  preparing: boolean
  disabled: boolean
  onClick: () => void
}) {
  const Icon = preparing ? LoaderCircle : RefreshCw
  return (
    <Button
      size="sm"
      aria-label={preparing ? `正在下载 ${name} 的更新` : `更新${name}`}
      title={preparing ? '正在下载安装包…' : `更新至 v${entry.version}`}
      className="max-w-full min-w-20 gap-1.5 rounded-lg bg-emerald-600 px-3 text-white hover:bg-emerald-700 dark:bg-emerald-500 dark:text-emerald-950 dark:hover:bg-emerald-400"
      disabled={disabled}
      onClick={onClick}
    >
      <Icon
        aria-hidden="true"
        className={preparing ? 'animate-spin motion-reduce:animate-none' : undefined}
      />
      <span className="truncate">{preparing ? '正在下载安装包…' : '更新'}</span>
    </Button>
  )
}

export function ExtensionStoreReviewDialog({
  kind,
  controller
}: {
  kind: StoreKind
  controller: ExtensionStoreController
}) {
  const state = useSyncExternalStore(controller.subscribe, controller.getSnapshot)
  const noun = kind === 'plugin' ? '插件' : '适配器'
  const preview = state.review?.preview
  const action = preview?.installedVersion ? '升级' : '安装'
  return (
    <Dialog
      open={!!preview}
      onOpenChange={(open) => {
        if (!open && state.phase !== 'install') controller.closeReview()
      }}
    >
      <DialogContent
        showCloseButton={state.phase !== 'install'}
        className="max-h-[85dvh] overflow-y-auto sm:max-w-lg"
      >
        <DialogHeader>
          <DialogTitle>
            确认{action}
            {noun}
          </DialogTitle>
          <DialogDescription>
            {preview?.name} · {preview?.version}。请核对权限并确认信任作者。
          </DialogDescription>
        </DialogHeader>
        {preview && (
          <>
            <p className="break-all text-xs text-muted-foreground">
              {preview.id}
              {preview.installedVersion ? ` · 当前版本 ${preview.installedVersion}` : ''} · 索引：
              {state.review?.source === 'github' ? 'GitHub meta' : 'CDN'} · 安装包：索引声明地址
            </p>
            <div>
              <h4 className="text-sm font-medium">安装包请求的权限</h4>
              {preview.permissions.length ? (
                <ul className="mt-2 list-disc space-y-1 pl-5 text-sm break-words">
                  {preview.permissions.map((permission, index) => (
                    <li key={index}>{permission}</li>
                  ))}
                </ul>
              ) : (
                <p className="mt-1 text-sm text-muted-foreground">未请求额外权限</p>
              )}
            </div>
            {preview.warnings.map((warning, index) => (
              <p key={index} className="whitespace-pre-wrap break-words text-sm text-destructive">
                {warning}
              </p>
            ))}
            <label className="flex cursor-pointer items-start gap-2 text-sm leading-normal">
              <Checkbox
                className="mt-0.5 shrink-0"
                checked={state.trusted}
                disabled={state.phase === 'install'}
                onCheckedChange={(checked) => controller.setTrusted(checked)}
              />
              我已了解以上权限并信任此扩展及其作者，同意{action}。
            </label>
            <ErrorNotice error={state.error} />
            <DialogFooter>
              <Button
                variant="outline"
                disabled={state.phase === 'install'}
                onClick={controller.closeReview}
              >
                取消
              </Button>
              <Button
                disabled={!state.trusted || state.phase !== 'review'}
                onClick={() => void controller.install()}
              >
                {state.phase === 'install' ? `正在${action}…` : `确认${action}`}
              </Button>
            </DialogFooter>
          </>
        )}
      </DialogContent>
    </Dialog>
  )
}

function EntryMetadata({ entry }: { entry: StoreEntry }) {
  const permissions = permissionLines(entry)
  const notes = entry.releaseNotes || entry.release?.description || entry.release?.notes
  return (
    <div className="space-y-4 text-sm">
      <p className="whitespace-pre-wrap break-words text-muted-foreground">
        {entry.description || '暂无描述'}
      </p>
      <dl className="grid min-w-0 grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-2 break-words">
        <dt className="text-muted-foreground">ID</dt>
        <dd>{entry.id}</dd>
        <dt className="text-muted-foreground">作者</dt>
        <dd>{entry.authors?.map((author) => author.name).join('、') || '未提供'}</dd>
        <dt className="text-muted-foreground">许可证</dt>
        <dd>{entry.license || '未提供'}</dd>
        <dt className="text-muted-foreground">版本</dt>
        <dd>{entry.version}</dd>
        {entry.installedVersion && (
          <>
            <dt className="text-muted-foreground">已安装</dt>
            <dd>{entry.installedVersion}</dd>
          </>
        )}
        <dt className="text-muted-foreground">仓库</dt>
        <dd className="break-all">{entry.repository || '未提供'}</dd>
        <dt className="text-muted-foreground">安装包来源</dt>
        <dd>索引声明地址</dd>
      </dl>
      <div>
        <h4 className="font-medium">权限与范围</h4>
        {permissions.length ? (
          <ul className="mt-2 list-disc space-y-1 pl-5 break-words">
            {permissions.map((permission) => (
              <li key={permission}>{permission}</li>
            ))}
          </ul>
        ) : (
          <p className="mt-1 text-muted-foreground">未声明权限</p>
        )}
      </div>
      {entry.labels?.length ? (
        <p className="break-words text-xs text-muted-foreground">标签：{entry.labels.join('、')}</p>
      ) : null}
      {notes && (
        <div>
          <h4 className="font-medium">更新说明</h4>
          <p className="mt-2 whitespace-pre-wrap break-words text-muted-foreground">{notes}</p>
        </div>
      )}
    </div>
  )
}

export function ExtensionStore({
  kind,
  busy = false,
  onInstalled,
  onBusyChange,
  entriesFilter,
  controller: externalController
}: ExtensionStoreProps) {
  const internal = useExtensionStore(kind, {
    enabled: !externalController,
    onInstalled,
    onBusyChange
  })
  const controller = externalController ?? internal.controller
  const state = useSyncExternalStore(controller.subscribe, controller.getSnapshot)
  const [query, setQuery] = useState('')
  const [sort, setSort] = useState<StoreSort>('default')
  const [limit, setLimit] = useState(24)
  const noun = kind === 'plugin' ? '插件' : '适配器'
  useEffect(() => setLimit(24), [query, sort, state.source, kind])
  const entries = sortEntries(
    searchEntries(
      controller.entries().filter((entry) => entriesFilter?.(entry) ?? true),
      query
    ),
    sort
  )
  const detail = state.detail
  const preview = state.review?.preview
  const disabled = busy || state.busy || state.loading

  function installButton(entry: StoreEntry, source = state.index?.source) {
    const reason = unavailableReason(entry)
    const preparing = state.phase === 'prepare' && state.preparingId === entry.id
    const Icon = preparing ? LoaderCircle : entry.updateAvailable ? RefreshCw : Download
    return (
      <div className="min-w-0 space-y-1">
        <Button
          size="sm"
          className={cn(
            'max-w-full min-w-24 gap-1.5 rounded-lg px-3',
            entry.updateAvailable &&
              !reason &&
              'bg-emerald-600 text-white hover:bg-emerald-700 dark:bg-emerald-500 dark:text-emerald-950 dark:hover:bg-emerald-400'
          )}
          disabled={disabled || !!reason}
          onClick={() => {
            if (source) void controller.prepare(entry, source)
          }}
        >
          <Icon
            aria-hidden="true"
            className={preparing ? 'animate-spin motion-reduce:animate-none' : undefined}
          />
          <span className="truncate">
            {reason
              ? entry.bundled
                ? '已随包安装'
                : entry.distribution === 'source'
                  ? '暂不可安装'
                  : entry.installedVersion && !entry.updateAvailable
                    ? '已安装'
                    : '不可安装'
              : preparing
                ? '正在下载安装包…'
                : entry.updateAvailable
                  ? '更新'
                  : '安装'}
          </span>
        </Button>
        {reason && !(kind === 'adapter' && reason === '官方已随包安装') && (
          <p className="max-w-48 text-xs leading-normal break-words text-muted-foreground">
            {reason}
          </p>
        )}
      </div>
    )
  }

  return (
    <section
      aria-label={`${noun}商店`}
      className="min-w-0 space-y-4 rounded-xl border border-border p-4"
    >
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="flex items-start gap-3">
          <Store aria-hidden="true" className="mt-0.5 size-5 shrink-0 text-muted-foreground" />
          <div>
            <h3 className="text-sm font-semibold">{noun}商店</h3>
            <p className="mt-1 text-xs text-muted-foreground">安装包来源：索引声明地址</p>
          </div>
        </div>
        <Button
          size="sm"
          variant="outline"
          disabled={disabled}
          onClick={() => void controller.load()}
        >
          <RefreshCw aria-hidden="true" />
          {state.loading ? '正在检查…' : '检查更新'}
        </Button>
      </div>
      <div className="flex flex-wrap items-end gap-3">
        <label className="min-w-0 flex-1 basis-48 space-y-1.5">
          <span className="text-xs font-medium">搜索{noun}</span>
          <div className="relative">
            <Search
              aria-hidden="true"
              className="pointer-events-none absolute top-2.5 left-3 size-4 text-muted-foreground"
            />
            <Input
              className="pl-9"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              placeholder="名称、ID、描述或标签"
            />
          </div>
        </label>
        <div className="space-y-1.5">
          <span id={`store-sort-${kind}`} className="text-xs font-medium">
            排序方式
          </span>
          <Select
            value={sort}
            disabled={state.phase === 'install'}
            onValueChange={(value) => {
              if (value === 'default' || value === 'updated' || value === 'downloads')
                setSort(value)
            }}
          >
            <SelectTrigger aria-labelledby={`store-sort-${kind}`}>
              <SelectValue>
                {storeSortOptions.find((option) => option.value === sort)?.label ?? '默认顺序'}
              </SelectValue>
            </SelectTrigger>
            <SelectContent>
              {storeSortOptions.map((option) => (
                <SelectItem key={option.value} value={option.value}>
                  {option.label}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
        <div className="space-y-1.5">
          <span id={`store-source-${kind}`} className="text-xs font-medium">
            索引来源
          </span>
          <Select
            value={state.source ?? 'cdn'}
            disabled={state.phase === 'install'}
            onValueChange={(value) => {
              if (value === 'cdn' || value === 'github') void controller.load(value)
            }}
          >
            <SelectTrigger aria-labelledby={`store-source-${kind}`}>
              <SelectValue>{state.source === 'github' ? 'GitHub meta' : 'CDN（默认）'}</SelectValue>
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="cdn">CDN（默认）</SelectItem>
              <SelectItem value="github">GitHub meta</SelectItem>
            </SelectContent>
          </Select>
        </div>
      </div>
      <ErrorNotice error={state.error} />
      {state.error && !state.review && (
        <Button
          size="sm"
          variant="outline"
          disabled={disabled}
          onClick={() => void controller.load()}
        >
          重试加载索引
        </Button>
      )}
      {state.notice && (
        <p role="status" className="text-sm">
          {state.notice}
        </p>
      )}
      <div aria-busy={state.loading} className="extension-store-entries space-y-3">
        {state.loading && !state.index && <TextSkeleton />}
        {entries.slice(0, limit).map((entry) => (
          <ExtensionStoreCard
            key={entry.id}
            entry={entry}
            busy={state.busy}
            onSelect={() => controller.select(entry)}
            action={installButton(entry)}
          />
        ))}
        {!state.loading && state.index && !entries.length && (
          <p className="text-sm text-muted-foreground">
            {query ? '没有匹配的扩展' : `暂无${noun}`}
          </p>
        )}
        {entries.length > limit && (
          <InfiniteLoad more busy={state.loading} onLoad={() => setLimit((value) => value + 24)} />
        )}
      </div>
      <Dialog
        open={!!detail && !preview}
        onOpenChange={(open) => {
          if (!open && !state.busy) controller.select()
        }}
      >
        <DialogContent className="max-h-[85dvh] overflow-y-auto sm:max-w-lg">
          <DialogHeader>
            <DialogTitle>{detail?.entry.name || `${noun}详情`}</DialogTitle>
            <DialogDescription>
              索引来源：{detail?.source === 'github' ? 'GitHub meta' : 'CDN'}；安装包来自 GitHub
              Release。
            </DialogDescription>
          </DialogHeader>
          {detail && (
            <>
              <EntryMetadata entry={detail.entry} />
              <ErrorNotice error={state.error} />
              <DialogFooter>{installButton(detail.entry, detail.source)}</DialogFooter>
            </>
          )}
        </DialogContent>
      </Dialog>
      {!externalController && <ExtensionStoreReviewDialog kind={kind} controller={controller} />}
    </section>
  )
}
