import { useCallback, useEffect, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { writeText } from '@tauri-apps/plugin-clipboard-manager'
import { Copy, RefreshCw, Trash2 } from 'lucide-react'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogDescription,
  DialogTitle
} from '@/components/animate-ui/components/base/dialog'
import { WorkspaceDialogShell } from '@/components/workspace-dialog'
import { ErrorNotice } from '@/components/error-notice'
import { reportCaughtError } from '@/lib/diagnostics'
import { errorText, nativeCall } from '@/lib/player'

export interface ExtensionDiagnosticEntry {
  timestampMs: number
  kind: string
  level: string
  operation: string
  durationMs?: number | null
  ok: boolean
  message: string
  count: number
}

function formatTime(timestampMs: number) {
  const date = new Date(timestampMs)
  const pad = (value: number, len = 2) => String(value).padStart(len, '0')
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}.${pad(date.getMilliseconds(), 3)}`
}

export function formatExtensionDiagnostics(entries: readonly ExtensionDiagnosticEntry[]) {
  return entries
    .map((entry) => {
      const duration = entry.durationMs != null ? ` ${entry.durationMs}ms` : ''
      const repeat = entry.count > 1 ? ` ×${entry.count}` : ''
      const header = `${formatTime(entry.timestampMs)} [${entry.kind}/${entry.level}] ${entry.operation}${duration} ${entry.ok ? 'ok' : 'failed'}${repeat}`
      return entry.message ? `${header}\n  ${entry.message}` : header
    })
    .join('\n')
}

export function ExtensionDiagnosticsDialog({
  target,
  listCommand,
  clearCommand,
  logScope,
  onClose
}: {
  target?: { id: string; name: string }
  listCommand: 'plugin_diagnostics_list' | 'adapter_diagnostics_list'
  clearCommand: 'plugin_diagnostics_clear' | 'adapter_diagnostics_clear'
  logScope: string
  onClose: () => void
}) {
  const [entries, setEntries] = useState<ExtensionDiagnosticEntry[]>([])
  const [loading, setLoading] = useState(false)
  const [error, setError] = useState<string>()
  const [copied, setCopied] = useState(false)

  const load = useCallback(
    async (id: string) => {
      setLoading(true)
      setError(undefined)
      try {
        const result = await nativeCall<ExtensionDiagnosticEntry[]>(listCommand, { id })
        setEntries(result)
      } catch (cause) {
        reportCaughtError(`${logScope}.load`, cause)
        setError(errorText(cause))
      } finally {
        setLoading(false)
      }
    },
    [listCommand, logScope]
  )

  useEffect(() => {
    if (!target) return
    setCopied(false)
    void load(target.id)
  }, [target, load])

  const formatted = formatExtensionDiagnostics(entries)

  async function copyAll() {
    if (!formatted) return
    try {
      if (isTauri()) await writeText(formatted)
      else await navigator.clipboard.writeText(formatted)
      setCopied(true)
      window.setTimeout(() => setCopied(false), 1800)
    } catch (cause) {
      reportCaughtError(`${logScope}.copy`, cause)
      setError(errorText(cause))
    }
  }

  async function clearAll() {
    if (!target) return
    setLoading(true)
    setError(undefined)
    try {
      await nativeCall(clearCommand, { id: target.id })
      setEntries([])
    } catch (cause) {
      reportCaughtError(`${logScope}.clear`, cause)
      setError(errorText(cause))
    } finally {
      setLoading(false)
    }
  }

  const title = target ? `${target.name} · 诊断日志` : '诊断日志'

  return (
    <Dialog open={!!target} onOpenChange={(open) => !open && onClose()}>
      <WorkspaceDialogShell title={title}>
        <div className="flex h-full min-h-0 flex-col gap-4 bg-background p-6">
          <div className="flex flex-wrap items-start justify-between gap-3 pr-10">
            <div className="min-w-0 space-y-1">
              <DialogTitle className="text-xl font-bold leading-7">{title}</DialogTitle>
              <DialogDescription>
                仅保存在本次运行内存中（上限 300 条 / 256KiB），不记录调用参数或返回值。
              </DialogDescription>
            </div>
            <div className="flex flex-wrap items-center gap-2">
              <Button
                size="sm"
                variant="outline"
                disabled={loading || !target}
                onClick={() => target && void load(target.id)}
              >
                <RefreshCw aria-hidden="true" />
                刷新
              </Button>
              <Button
                size="sm"
                variant="outline"
                disabled={!formatted}
                onClick={() => void copyAll()}
              >
                <Copy aria-hidden="true" />
                {copied ? '已复制' : '复制全部'}
              </Button>
              <Button
                size="sm"
                variant="ghost"
                disabled={loading || !entries.length}
                onClick={() => void clearAll()}
              >
                <Trash2 aria-hidden="true" />
                清空
              </Button>
            </div>
          </div>
          <ErrorNotice error={error} />
          <div className="min-h-0 flex-1 overflow-auto rounded-lg border border-border bg-muted/40 p-4">
            {entries.length ? (
              <pre className="select-text whitespace-pre-wrap break-words font-mono text-xs leading-5 text-foreground">
                {formatted}
              </pre>
            ) : (
              <p className="text-xs text-muted-foreground">
                {loading ? '正在加载诊断日志…' : '暂无诊断记录。'}
              </p>
            )}
          </div>
        </div>
      </WorkspaceDialogShell>
    </Dialog>
  )
}
