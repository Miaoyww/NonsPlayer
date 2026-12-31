import { Tabs, TabsList, TabsTrigger, TabsContent } from '@/components/ui/tabs'
import type { ReactNode } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { openUrl } from '@tauri-apps/plugin-opener'
import {
  ExternalLink,
  FolderOpen,
  RefreshCw,
  ScrollText,
  Search,
  Settings,
  Trash2,
  Upload
} from 'lucide-react'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Switch } from '@/components/ui/switch'
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue
} from '@/components/ui/select'
import { cn } from '@/lib/utils'

export async function openExtensionUrl(rawUrl: string) {
  const url = new URL(rawUrl)
  if (url.protocol !== 'https:' && url.protocol !== 'http:')
    throw new Error('仓库链接须使用 HTTP 或 HTTPS')
  if (isTauri()) await openUrl(url.href)
  else window.open(url.href, '_blank', 'noopener,noreferrer')
}

export function ExtensionListHeader({
  title,
  description,
  icon,
  busy,
  onRefresh,
  children
}: {
  title: string
  description: string
  icon: ReactNode
  busy: boolean
  onRefresh?: () => void
  children?: ReactNode
}) {
  return (
    <div className="flex flex-wrap items-start justify-between gap-4">
      <div>
        <h2 className="flex items-center gap-2 text-xl font-bold">
          {icon}
          {title}
        </h2>
        <p className="mt-2 text-sm text-muted-foreground">{description}</p>
      </div>
      {(children || onRefresh) && (
        <div className="flex flex-wrap items-center gap-2">
          {children}
          {onRefresh && (
            <Button
              variant="outline"
              size="sm"
              disabled={busy}
              aria-label={`刷新${title}`}
              onClick={onRefresh}
            >
              <RefreshCw aria-hidden="true" />
              刷新
            </Button>
          )}
        </div>
      )}
    </div>
  )
}

export function ExtensionTabs({
  noun,
  value,
  onValueChange,
  installation,
  action,
  children
}: {
  noun: string
  value: string
  onValueChange: (value: string) => void
  installation: ReactNode
  action?: ReactNode
  children: ReactNode
}) {
  const tabsList = (
    <TabsList aria-label={`${noun}页面`}>
      <TabsTrigger value="installed">已安装</TabsTrigger>
      <TabsTrigger value="install">
        <Upload aria-hidden="true" />
        安装{noun}
      </TabsTrigger>
    </TabsList>
  )
  return (
    <Tabs value={value} onValueChange={onValueChange} className="gap-4">
      {action ? (
        <div className="flex flex-wrap items-center justify-between gap-2">
          {tabsList}
          {action}
        </div>
      ) : (
        tabsList
      )}
      <TabsContent value="installed" className="space-y-4">
        {children}
      </TabsContent>
      <TabsContent value="install">{installation}</TabsContent>
    </Tabs>
  )
}

export function ExtensionInstallPage({
  noun,
  available = false,
  busy = false,
  onZip,
  onDirectory,
  children
}: {
  noun: string
  available?: boolean
  busy?: boolean
  onZip?: () => void
  onDirectory?: () => void
  children?: ReactNode
}) {
  return (
    <div className="space-y-4">
      <section
        aria-label={`本地安装${noun}`}
        className="rounded-xl border border-dashed border-border p-4"
      >
        <h3 className="text-sm font-semibold">从本地安装</h3>
        <p className="mt-1 text-xs leading-normal text-muted-foreground">
          {available
            ? `选择 ZIP 文件或${noun}目录。安装前会显示权限范围并要求确认。`
            : `${noun}本地安装暂未开放，当前仅支持随包提供的${noun}。`}
        </p>
        <div className="mt-3 flex flex-wrap gap-2">
          <Button size="sm" disabled={!available || busy} onClick={onZip}>
            <Upload aria-hidden="true" />
            选择 ZIP
          </Button>
          <Button size="sm" variant="outline" disabled={!available || busy} onClick={onDirectory}>
            <FolderOpen aria-hidden="true" />
            选择目录
          </Button>
        </div>
      </section>
      {children}
    </div>
  )
}

export function ExtensionListToolbar({
  noun,
  query,
  onQueryChange,
  filter,
  onFilterChange,
  options,
  status,
  onStatusChange,
  statuses,
  count,
  total
}: {
  noun: string
  query: string
  onQueryChange: (value: string) => void
  filter?: string
  onFilterChange?: (value: string) => void
  options?: { value: string; label: string }[]
  status: string
  onStatusChange: (value: string) => void
  statuses: readonly (readonly [string, string])[]
  count: number
  total: number
}) {
  const label = options?.find((option) => option.value === filter)?.label ?? filter
  return (
    <div className="space-y-3">
      <div className="flex flex-wrap items-center gap-3">
        <div className="relative min-w-0 flex-1 basis-48">
          <Search
            aria-hidden="true"
            className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-muted-foreground"
          />
          <Input
            type="search"
            aria-label={`搜索${noun}`}
            placeholder="搜索名称、ID 或描述"
            value={query}
            onChange={(event) => onQueryChange(event.target.value)}
            className="pl-9"
          />
        </div>
        {options && onFilterChange && (
          <Select value={filter} onValueChange={(value) => onFilterChange(value ?? 'all')}>
            <SelectTrigger aria-label={`筛选${noun}能力`} className="w-40">
              <SelectValue>{label}</SelectValue>
            </SelectTrigger>
            <SelectContent>
              {options.map((option) => (
                <SelectItem key={option.value} value={option.value}>
                  {option.label}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        )}
      </div>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap gap-1" role="group" aria-label={`按状态筛选${noun}`}>
          {statuses.map(([value, text]) => (
            <Button
              key={value}
              variant={status === value ? 'secondary' : 'ghost'}
              size="sm"
              aria-pressed={status === value}
              onClick={() => onStatusChange(value)}
            >
              {text}
            </Button>
          ))}
        </div>
        <p role="status" className="text-xs tabular-nums text-muted-foreground">
          显示 {count} / {total} 个{noun}
        </p>
      </div>
    </div>
  )
}

export function ExtensionDropBanner({ message }: { message: string }) {
  return (
    <div
      role="status"
      className="rounded-lg border border-dashed border-primary bg-primary/5 p-3 text-sm font-medium"
    >
      {message}
    </div>
  )
}

export function ExtensionStoreFeedback({
  error,
  notice,
  showError
}: {
  error?: string
  notice?: string
  showError: boolean
}) {
  return (
    <>
      {showError && error && <ErrorNotice error={error} />}
      {notice && (
        <p role="status" className="text-sm">
          {notice}
        </p>
      )}
    </>
  )
}

export function ExtensionListSection({
  ariaLabel,
  empty = false,
  emptyMessage,
  onClearFilters,
  note,
  children
}: {
  ariaLabel: string
  empty?: boolean
  emptyMessage?: string
  onClearFilters?: () => void
  note?: string
  children: ReactNode
}) {
  return (
    <>
      <section
        aria-label={ariaLabel}
        className="divide-y divide-border rounded-xl border border-border"
      >
        {children}
        {empty && emptyMessage && (
          <div className="space-y-2 p-8 text-center">
            <p className="text-sm text-muted-foreground">{emptyMessage}</p>
            {onClearFilters && (
              <Button size="sm" variant="ghost" onClick={onClearFilters}>
                清除筛选
              </Button>
            )}
          </div>
        )}
      </section>
      {note && <p className="text-xs leading-relaxed text-muted-foreground">{note}</p>}
    </>
  )
}

export function ExtensionInstalledCard({
  name,
  id,
  version,
  statusLabel,
  statusTone = 'default',
  meta,
  repositoryUrl,
  repositoryDisabled = false,
  onOpenRepository,
  description,
  tags,
  tagsAriaLabel,
  settings,
  diagnostics,
  uninstall,
  toggle,
  updateAction,
  pendingMessage,
  error
}: {
  name: string
  id: string
  version?: string
  statusLabel: string
  statusTone?: 'default' | 'error'
  meta?: ReactNode
  repositoryUrl?: string
  repositoryDisabled?: boolean
  onOpenRepository?: (url: string) => void
  description?: string
  tags?: readonly string[]
  tagsAriaLabel?: string
  settings?: {
    title: string
    disabled: boolean
    onClick: () => void
  }
  diagnostics?: {
    disabled: boolean
    onClick: () => void
  }
  uninstall?: {
    title: string
    disabled: boolean
    onClick: () => void
  }
  toggle?: {
    checked: boolean
    disabled: boolean
    onCheckedChange: (checked: boolean) => void
  }
  updateAction?: ReactNode
  pendingMessage?: string
  error?: string
}) {
  return (
    <section className="min-w-0 p-4">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <h3 className="text-sm font-semibold [overflow-wrap:anywhere]">{name}</h3>
            <span
              className={cn(
                'rounded-md px-1.5 py-0.5 text-xs',
                statusTone === 'error'
                  ? 'bg-destructive/10 text-destructive'
                  : 'bg-muted text-muted-foreground'
              )}
            >
              {statusLabel}
            </span>
          </div>
          <div className="mt-1 flex flex-wrap items-center gap-x-2 text-xs text-muted-foreground">
            <span className="break-all">{id}</span>
            {version && <span className="tabular-nums">· v{version}</span>}
            {meta}
            {repositoryUrl && onOpenRepository && (
              <Button
                variant="link"
                size="xs"
                className="h-auto gap-1 p-0 text-xs"
                disabled={repositoryDisabled}
                aria-label={`打开 ${name} 的代码仓库`}
                title={repositoryUrl}
                onClick={() => onOpenRepository(repositoryUrl)}
              >
                <ExternalLink aria-hidden="true" />
                代码仓库
              </Button>
            )}
          </div>
        </div>
        <div className="ml-auto flex flex-wrap items-center gap-1">
          {settings && (
            <Button
              variant="ghost"
              size="icon-sm"
              disabled={settings.disabled}
              aria-label={`设置 ${name}`}
              title={settings.title}
              onClick={settings.onClick}
            >
              <Settings aria-hidden="true" />
            </Button>
          )}
          {diagnostics && (
            <Button
              variant="ghost"
              size="icon-sm"
              disabled={diagnostics.disabled}
              aria-label={`诊断日志 ${name}`}
              title="诊断日志"
              onClick={diagnostics.onClick}
            >
              <ScrollText aria-hidden="true" />
            </Button>
          )}
          {uninstall && (
            <Button
              variant="ghost"
              size="icon-sm"
              className="text-muted-foreground hover:bg-destructive/10 hover:text-destructive"
              aria-label={`卸载 ${name}`}
              title={uninstall.title}
              disabled={uninstall.disabled}
              onClick={uninstall.onClick}
            >
              <Trash2 aria-hidden="true" />
            </Button>
          )}
          {toggle && (
            <Switch
              checked={toggle.checked}
              disabled={toggle.disabled}
              aria-label={`启用${name}`}
              onCheckedChange={toggle.onCheckedChange}
            />
          )}
          {updateAction}
        </div>
      </div>
      {description && (
        <p className="mt-1.5 whitespace-pre-line text-xs leading-normal text-muted-foreground [overflow-wrap:anywhere]">
          {description}
        </p>
      )}
      {tags && tags.length > 0 && (
        <div className="mt-3 flex flex-wrap gap-1.5" aria-label={tagsAriaLabel}>
          {tags.map((tag) => (
            <span
              key={tag}
              className="rounded-md bg-muted/60 px-2 py-1 text-xs text-muted-foreground"
            >
              {tag}
            </span>
          ))}
        </div>
      )}
      {pendingMessage && (
        <p role="status" className="mt-2 text-xs text-muted-foreground">
          {pendingMessage}
        </p>
      )}
      {error && <ErrorNotice error={error} />}
    </section>
  )
}
