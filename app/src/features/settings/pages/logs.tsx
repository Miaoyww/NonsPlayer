import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { writeText } from '@tauri-apps/plugin-clipboard-manager'
import { Check, Copy, FolderOpen, RefreshCw } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { ErrorNotice } from '@/components/error-notice'
import { getLiveLogs, reportCaughtError, subscribeLiveLogs } from '@/lib/diagnostics'
import { errorText, nativeCall } from '@/lib/player'
import { isAndroid } from '@/lib/platform'
import { clearOtherCache } from '../cache/cache-management'
import { SettingsCard } from '../shell/settings-card'

export interface LogFileEntry {
  name: string
  sizeBytes: number
  modifiedMs: number | null
  active: boolean
}

export function formatLogSize(bytes: number) {
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`
  return `${(bytes / 1024 / 1024).toFixed(2)} MB`
}

export function formatLogModifiedTime(modifiedMs: number | null) {
  if (modifiedMs == null || !Number.isFinite(modifiedMs)) return '—'
  const date = new Date(modifiedMs)
  const pad = (value: number) => String(value).padStart(2, '0')
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`
}

function LiveLogWindow() {
  const logs = useSyncExternalStore(subscribeLiveLogs, getLiveLogs, getLiveLogs)
  const viewportRef = useRef<HTMLDivElement>(null)
  const stickRef = useRef(true)

  useEffect(() => {
    const el = viewportRef.current
    if (!el || !stickRef.current) return
    el.scrollTop = el.scrollHeight
  }, [logs])

  function handleScroll() {
    const el = viewportRef.current
    if (!el) return
    stickRef.current = el.scrollHeight - el.scrollTop - el.clientHeight < 24
  }

  return (
    <section aria-labelledby="logs-live-heading" className="flex flex-col gap-3">
      <h3 id="logs-live-heading" className="text-base font-semibold">
        实时日志
      </h3>
      <div
        ref={viewportRef}
        onScroll={handleScroll}
        data-setting-id="logs-live"
        tabIndex={-1}
        aria-label="实时日志"
        className="h-40 overflow-x-auto overflow-y-auto rounded-2xl bg-muted/40 p-3 font-mono text-xs leading-5 outline-none data-[search-highlighted]:ring-2 data-[search-highlighted]:ring-ring focus-visible:ring-2 focus-visible:ring-ring"
      >
        {logs.length ? (
          <div className="w-max min-w-full select-text">
            {logs.map((entry) => (
              <div
                key={entry.id}
                className={`whitespace-pre ${
                  entry.level === 'error'
                    ? 'text-destructive'
                    : entry.level === 'warn'
                      ? 'text-amber-600 dark:text-amber-400'
                      : 'text-foreground'
                }`}
              >
                {entry.message}
              </div>
            ))}
          </div>
        ) : (
          <p className="whitespace-nowrap text-muted-foreground">暂无实时日志。</p>
        )}
      </div>
    </section>
  )
}

export function LogsPage() {
  const desktop = isTauri()
  const [files, setFiles] = useState<LogFileEntry[]>()
  const [busy, setBusy] = useState<'load' | 'clear' | 'open'>()
  const [error, setError] = useState<string>()
  const [notice, setNotice] = useState<string>()
  const [copiedName, setCopiedName] = useState<string>()
  const mounted = useRef(true)
  const copyTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined)

  const loadFiles = useCallback(async () => {
    if (!desktop) return
    setBusy('load')
    setError(undefined)
    try {
      const result = await nativeCall<LogFileEntry[]>('list_log_files')
      if (mounted.current) setFiles(result)
    } catch (cause) {
      reportCaughtError('settings.logs.list', cause)
      if (mounted.current) setError(errorText(cause))
    } finally {
      if (mounted.current) setBusy(undefined)
    }
  }, [desktop])

  useEffect(() => {
    mounted.current = true
    void loadFiles()
    return () => {
      mounted.current = false
      if (copyTimer.current) clearTimeout(copyTimer.current)
    }
  }, [loadFiles])

  async function copyEntry(name: string) {
    setError(undefined)
    try {
      if (desktop && !isAndroid()) await nativeCall('copy_log_file', { name })
      else if (desktop) await writeText(name)
      else await navigator.clipboard.writeText(name)
      if (!mounted.current) return
      setCopiedName(name)
      if (copyTimer.current) clearTimeout(copyTimer.current)
      copyTimer.current = setTimeout(() => {
        if (mounted.current) setCopiedName(undefined)
      }, 1800)
    } catch (cause) {
      reportCaughtError('settings.logs.copy', cause)
      if (mounted.current) setError(errorText(cause))
    }
  }

  async function openFolder() {
    if (busy || !desktop) return
    setBusy('open')
    setError(undefined)
    try {
      await nativeCall('open_logs_folder')
    } catch (cause) {
      reportCaughtError('settings.logs.open', cause)
      if (mounted.current) setError(errorText(cause))
    } finally {
      if (mounted.current) setBusy(undefined)
    }
  }

  async function clearLogs() {
    if (busy || !desktop) return
    setBusy('clear')
    setError(undefined)
    setNotice(undefined)
    let cleared = false
    try {
      await clearOtherCache('logs')
      cleared = true
      if (mounted.current) setNotice('运行日志已清理。')
      const result = await nativeCall<LogFileEntry[]>('list_log_files')
      if (mounted.current) setFiles(result)
    } catch (cause) {
      reportCaughtError('settings.logs.clear', cause)
      if (mounted.current) {
        setError(`${cleared ? '清理已完成，列表刷新失败：' : ''}${errorText(cause)}`)
      }
    } finally {
      if (mounted.current) setBusy(undefined)
    }
  }

  const totalBytes = files?.reduce((sum, entry) => sum + entry.sizeBytes, 0) ?? 0
  const summary = files
    ? `共 ${files.length} 个文件，合计 ${formatLogSize(totalBytes)}。`
    : desktop
      ? '正在统计占用…'
      : '请在应用中管理。'

  return (
    <div className="flex flex-col gap-8">
      <div>
        <h2 className="text-xl font-bold">日志</h2>
        <p className="mt-2 text-sm text-muted-foreground">查看运行日志文件列表并管理磁盘占用。</p>
      </div>
      <LiveLogWindow />
      <section aria-labelledby="logs-management-heading" className="flex flex-col gap-3">
        <h3 id="logs-management-heading" className="text-base font-semibold">
          运行日志
        </h3>
        <SettingsCard searchId="logs-management" title="日志文件占用" description={summary}>
          <div className="flex flex-wrap items-center gap-2">
            <Button
              variant="outline"
              size="sm"
              disabled={!!busy || !desktop}
              onClick={() => void loadFiles()}
            >
              <RefreshCw aria-hidden="true" />
              {busy === 'load' ? '正在刷新…' : '刷新'}
            </Button>
            {!isAndroid() && (
              <Button
                variant="outline"
                size="sm"
                disabled={!!busy || !desktop}
                onClick={() => void openFolder()}
              >
                <FolderOpen aria-hidden="true" />
                {busy === 'open' ? '正在打开…' : '打开日志文件夹'}
              </Button>
            )}
            <Button
              variant="outline"
              size="sm"
              className="text-destructive"
              disabled={!!busy || !desktop || !files?.length}
              onClick={() => void clearLogs()}
              aria-label="清理运行日志"
            >
              {busy === 'clear' ? '正在清理…' : '清理'}
            </Button>
          </div>
        </SettingsCard>
        {error && <ErrorNotice error={error} />}
        {notice && (
          <p role="status" className="text-sm text-muted-foreground">
            {notice}
          </p>
        )}
      </section>
      <section aria-labelledby="logs-list-heading" className="flex flex-col gap-3">
        <h3 id="logs-list-heading" className="text-base font-semibold">
          日志文件
        </h3>
        <div
          data-setting-id="logs-list"
          tabIndex={-1}
          className="overflow-x-auto rounded-2xl bg-muted/40 outline-none data-[search-highlighted]:ring-2 data-[search-highlighted]:ring-ring focus-visible:ring-2 focus-visible:ring-ring"
        >
          {files?.length ? (
            <table className="w-full border-collapse text-left text-sm">
              <thead>
                <tr className="border-b border-border/50 text-xs font-medium text-muted-foreground">
                  <th scope="col" className="px-5 py-3 font-medium">
                    文件名
                  </th>
                  <th scope="col" className="whitespace-nowrap px-4 py-3 font-medium">
                    修改时间
                  </th>
                  <th scope="col" className="whitespace-nowrap px-4 py-3 text-right font-medium">
                    大小
                  </th>
                  <th scope="col" className="whitespace-nowrap px-5 py-3 text-right font-medium">
                    操作
                  </th>
                </tr>
              </thead>
              <tbody className="divide-y divide-border/40">
                {files.map((entry) => {
                  const copied = copiedName === entry.name
                  return (
                    <tr key={entry.name} className="transition-colors hover:bg-muted/60">
                      <td className="px-5 py-3">
                        <div className="flex min-w-0 items-center gap-2">
                          <span className="select-text break-all font-mono text-xs text-foreground">
                            {entry.name}
                          </span>
                          {entry.active && (
                            <span className="inline-flex shrink-0 items-center rounded-md bg-muted px-1.5 py-0.5 text-[11px] font-medium text-muted-foreground">
                              当前
                            </span>
                          )}
                        </div>
                      </td>
                      <td className="whitespace-nowrap px-4 py-3 font-mono text-xs text-muted-foreground tabular-nums">
                        {formatLogModifiedTime(entry.modifiedMs)}
                      </td>
                      <td className="whitespace-nowrap px-4 py-3 text-right font-mono text-xs text-muted-foreground tabular-nums">
                        {formatLogSize(entry.sizeBytes)}
                      </td>
                      <td className="whitespace-nowrap px-5 py-2 text-right">
                        <Button
                          variant="ghost"
                          size="icon-sm"
                          aria-label={
                            copied
                              ? `已复制 ${entry.name}`
                              : isAndroid()
                                ? `复制文件名 ${entry.name}`
                                : `复制文件 ${entry.name}`
                          }
                          title={copied ? '已复制' : isAndroid() ? '复制文件名' : '复制文件'}
                          onClick={() => void copyEntry(entry.name)}
                        >
                          {copied ? <Check aria-hidden="true" /> : <Copy aria-hidden="true" />}
                        </Button>
                      </td>
                    </tr>
                  )
                })}
              </tbody>
            </table>
          ) : (
            <p className="px-5 py-6 text-xs text-muted-foreground">
              {!desktop ? '请在应用中查看日志文件。' : files ? '暂无日志文件。' : '正在读取…'}
            </p>
          )}
        </div>
      </section>
    </div>
  )
}
