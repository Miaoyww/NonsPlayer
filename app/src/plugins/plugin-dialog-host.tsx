import { useCallback, useEffect, useRef, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle
} from '@/components/ui/dialog'
import { isAndroid } from '@/lib/platform'
import { reportCaughtError } from '@/lib/diagnostics'
import { nativeCall } from '@/lib/player'

interface PluginDialogView {
  id: number
  pluginId: string
  pluginName: string
  title: string
  message?: string | null
  confirmText?: string | null
  cancelText?: string | null
  danger: boolean
}

export function PluginDialogHost() {
  const [dialog, setDialog] = useState<PluginDialogView | null>(null)
  const [busy, setBusy] = useState(false)
  const submitting = useRef(false)

  const sync = useCallback(async () => {
    try {
      const current = await nativeCall<PluginDialogView | null>('plugin_dialog_current')
      setDialog(current)
    } catch (cause) {
      reportCaughtError('plugins.dialog.sync', cause)
    }
  }, [])

  useEffect(() => {
    if (!isTauri() || isAndroid()) return
    let disposed = false
    let stop: (() => void) | undefined
    void listen('plugin-dialog-changed', () => {
      if (!disposed) void sync()
    })
      .then((unlisten) => {
        if (disposed) {
          unlisten()
          return
        }
        stop = unlisten
        void sync()
      })
      .catch((cause) => reportCaughtError('plugins.dialog.listen', cause))
    return () => {
      disposed = true
      stop?.()
    }
  }, [sync])

  async function respond(confirmed: boolean) {
    if (!dialog || submitting.current) return
    submitting.current = true
    setBusy(true)
    try {
      await nativeCall('plugin_dialog_respond', { id: dialog.id, confirmed })
    } catch (cause) {
      reportCaughtError('plugins.dialog.respond', cause)
    } finally {
      submitting.current = false
      setBusy(false)
    }
  }

  return (
    <Dialog
      open={!!dialog}
      onOpenChange={(open) => {
        if (!open && dialog && !submitting.current) void respond(false)
      }}
    >
      <DialogContent showCloseButton={!busy}>
        {dialog && (
          <>
            <DialogHeader>
              <p className="text-xs text-muted-foreground">来自插件：{dialog.pluginName}</p>
              <DialogTitle>{dialog.title}</DialogTitle>
              {dialog.message && (
                <DialogDescription className="whitespace-pre-wrap break-words">
                  {dialog.message}
                </DialogDescription>
              )}
            </DialogHeader>
            <DialogFooter>
              <Button variant="outline" disabled={busy} onClick={() => void respond(false)}>
                {dialog.cancelText || '取消'}
              </Button>
              <Button
                variant={dialog.danger ? 'destructive' : 'default'}
                disabled={busy}
                onClick={() => void respond(true)}
              >
                {dialog.confirmText || '确认'}
              </Button>
            </DialogFooter>
          </>
        )}
      </DialogContent>
    </Dialog>
  )
}
