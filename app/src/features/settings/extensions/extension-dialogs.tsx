import { useEffect, useState } from 'react'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { ErrorNotice } from '@/components/error-notice'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle
} from '@/components/ui/dialog'
import { cn } from '@/lib/utils'

export interface ExtensionPermissionItem {
  key: string
  label: string
  sensitive?: boolean
}

export function ExtensionPermissionDialog({
  open,
  identityKey,
  title,
  description,
  summary,
  permissions,
  emptyPermissionText,
  permissionHeading = '请求的权限',
  changes,
  warnings = [],
  note,
  trustLabel,
  trustAriaLabel,
  confirmLabel,
  busyLabel,
  error,
  busy,
  onClose,
  onConfirm
}: {
  open: boolean
  identityKey?: string
  title: string
  description: string
  summary?: {
    name: string
    id: string
    version: string
    installedVersion?: string | null
    description?: string
  }
  permissions: readonly ExtensionPermissionItem[]
  emptyPermissionText: string
  permissionHeading?: string
  changes?: readonly string[]
  warnings?: readonly string[]
  note?: string
  trustLabel: string
  trustAriaLabel?: string
  confirmLabel: string
  busyLabel?: string
  error?: string
  busy: boolean
  onClose: () => void
  onConfirm: () => void
}) {
  const [trusted, setTrusted] = useState(false)
  useEffect(() => {
    setTrusted(false)
  }, [open, identityKey])

  return (
    <Dialog
      open={open}
      onOpenChange={(nextOpen) => {
        if (!nextOpen && !busy) onClose()
      }}
    >
      <DialogContent showCloseButton={!busy} className="max-h-[85dvh] overflow-y-auto sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription>{description}</DialogDescription>
        </DialogHeader>
        <ErrorNotice error={error} />
        <div className="space-y-3 text-sm">
          {summary && (
            <div>
              <p className="font-medium">{summary.name}</p>
              <p className="mt-1 break-all text-xs text-muted-foreground">
                {summary.id} · v{summary.version}
                {summary.installedVersion ? ` · 当前 v${summary.installedVersion}` : ''}
              </p>
              {summary.description && (
                <p className="mt-2 whitespace-pre-line text-sm text-muted-foreground">
                  {summary.description}
                </p>
              )}
            </div>
          )}
          <section aria-label={permissionHeading} className="space-y-2">
            <h4 className="font-medium">{permissionHeading}</h4>
            {permissions.length ? (
              <ul className="list-disc space-y-1 pl-5 text-muted-foreground">
                {permissions.map((permission) => (
                  <li
                    key={permission.key}
                    className={cn(permission.sensitive && 'font-semibold text-destructive')}
                  >
                    {permission.label}
                  </li>
                ))}
              </ul>
            ) : (
              <p className="text-muted-foreground">{emptyPermissionText}</p>
            )}
            {changes && changes.length > 0 && (
              <p className="text-amber-600 dark:text-amber-400">
                新增或变化的权限：{changes.join('、')}
              </p>
            )}
          </section>
          {warnings.map((warning, index) => (
            <p
              key={index}
              role="alert"
              className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 whitespace-pre-wrap break-words text-destructive"
            >
              {warning}
            </p>
          ))}
          {note && <p className="leading-relaxed text-muted-foreground">{note}</p>}
          <label className="flex cursor-pointer items-start gap-2 leading-normal">
            <Checkbox
              aria-label={trustAriaLabel}
              className="mt-0.5 shrink-0"
              checked={trusted}
              disabled={busy}
              onCheckedChange={(checked) => setTrusted(checked === true)}
            />
            <span>{trustLabel}</span>
          </label>
        </div>
        <DialogFooter>
          <Button variant="outline" disabled={busy} onClick={onClose}>
            取消
          </Button>
          <Button disabled={!trusted || busy} onClick={onConfirm}>
            {busy && busyLabel ? busyLabel : confirmLabel}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

export function ExtensionUninstallDialog({
  open,
  identityKey,
  title,
  description,
  keepDataLabel,
  keepDataAriaLabel,
  error,
  busy,
  onClose,
  onConfirm
}: {
  open: boolean
  identityKey?: string
  title: string
  description: string
  keepDataLabel: string
  keepDataAriaLabel?: string
  error?: string
  busy: boolean
  onClose: () => void
  onConfirm: (keepData: boolean) => void
}) {
  const [keepData, setKeepData] = useState(true)
  useEffect(() => {
    setKeepData(true)
  }, [open, identityKey])

  return (
    <Dialog
      open={open}
      onOpenChange={(nextOpen) => {
        if (!nextOpen && !busy) onClose()
      }}
    >
      <DialogContent showCloseButton={!busy} className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription>{description}</DialogDescription>
        </DialogHeader>
        <ErrorNotice error={error} />
        <label className="flex cursor-pointer items-start gap-2 text-sm leading-normal">
          <Checkbox
            aria-label={keepDataAriaLabel}
            className="mt-0.5 shrink-0"
            checked={keepData}
            disabled={busy}
            onCheckedChange={(checked) => setKeepData(checked === true)}
          />
          <span>{keepDataLabel}</span>
        </label>
        <DialogFooter>
          <Button variant="outline" disabled={busy} onClick={onClose}>
            取消
          </Button>
          <Button variant="destructive" disabled={busy} onClick={() => onConfirm(keepData)}>
            确认卸载
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
