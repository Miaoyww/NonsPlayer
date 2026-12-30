import { reportCaughtError } from '@/lib/diagnostics'
import { createContext, useContext, useEffect, useRef, useState, type ReactNode } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { Download, RefreshCw } from 'lucide-react'
import { ReleaseNotes } from './release-notes'
import { UpdateDownloadProgress } from './update-download-progress'
import { Button } from '@/components/ui/button'
import { Switch } from '@/components/ui/switch'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle
} from '@/components/ui/dialog'
import { ErrorNotice } from '@/components/error-notice'
import { SettingsCard } from '@/features/settings/shell/settings-card'
import { errorText, nativeCall } from '@/lib/player'
import { isAndroid } from '@/lib/platform'

interface UpdateStatus {
  autoCheck: boolean
  phase: 'idle' | 'checking' | 'current' | 'available' | 'downloading' | 'ready' | 'installing'
  version: string | null
  notes: string | null
  source: 'r2' | 'github'
  portable: boolean
  supported: boolean
  downloaded: number
  total: number | null
  error: string | null
}
const UpdateContext = createContext<{
  status?: UpdateStatus
  busy: boolean
  checking: boolean
  error?: string
  check: () => void
  setAutoCheck: (enabled: boolean) => void
} | null>(null)

export function UpdateProvider({ children }: { children: ReactNode }) {
  const [status, setStatus] = useState<UpdateStatus>()
  const [open, setOpen] = useState(false)
  const [error, setError] = useState<string>()
  const [working, setWorking] = useState<string>()
  const operation = useRef(false)
  const announced = useRef<string | null>(null)
  useEffect(() => {
    if (!isTauri()) return
    let disposed = false
    let revision = 0
    const subscription = listen<UpdateStatus>('app-update', ({ payload }) => {
      revision++
      if (!disposed) {
        if (
          payload.error ||
          ['checking', 'downloading', 'ready', 'current'].includes(payload.phase)
        ) {
          setError(undefined)
        }
        setStatus(payload)
      }
    })
    void subscription
      .then(async () => {
        const current = revision
        const snapshot = await nativeCall<UpdateStatus>('update_status')
        if (!disposed && current === revision) setStatus(snapshot)
      })
      .catch((cause) => {
        reportCaughtError('app/src/features/updates/update-provider.tsx', cause)

        if (!disposed) setError(errorText(cause))
      })
    return () => {
      disposed = true
      void subscription
        .then((unlisten) => unlisten())
        .catch((cause) => {
          reportCaughtError('app/src/features/updates/update-provider.tsx', cause)
        })
    }
  }, [])
  useEffect(() => {
    const shouldAnnounce =
      status?.version &&
      (status.phase === 'ready' ||
        (status.phase === 'available' && (status.portable || Boolean(status.error))))
    if (!shouldAnnounce) return
    const announcement = `${status.version}:${status.phase === 'ready' ? 'ready' : 'available'}`
    if (announcement !== announced.current) {
      announced.current = announcement
      setOpen(true)
    }
  }, [status?.version, status?.phase, status?.portable, status?.error])

  async function run(command: string, args?: { enabled: boolean }) {
    if (operation.current) return
    operation.current = true
    setWorking(command)
    setError(undefined)
    try {
      const snapshot = await nativeCall<UpdateStatus>(command, args)
      if (snapshot) setStatus(snapshot)
      return snapshot
    } catch (cause) {
      reportCaughtError('app/src/features/updates/update-provider.tsx', cause)

      setError(errorText(cause))
    } finally {
      operation.current = false
      setWorking(undefined)
    }
  }
  const busy = !!working || ['checking', 'downloading', 'installing'].includes(status?.phase ?? '')
  const checking = working === 'update_check' || status?.phase === 'checking'
  const check = () => {
    void run('update_check').then((snapshot) => {
      if (snapshot?.version && ['available', 'ready'].includes(snapshot.phase)) setOpen(true)
    })
  }
  const progress = status?.total
    ? Math.min(100, Math.floor((status.downloaded / status.total) * 100))
    : undefined
  const mobile = isAndroid()
  const message =
    status?.phase === 'checking'
      ? '正在检查新版本…'
      : status?.phase === 'current'
        ? '当前已是最新版本。'
        : status?.phase === 'downloading'
          ? `正在下载更新${progress === undefined ? '…' : ` ${progress}%`}`
          : status?.phase === 'ready'
            ? '更新已下载并通过签名验证。重启安装会中断当前播放。'
            : status?.phase === 'installing'
              ? '正在启动安装程序…'
              : status?.version
                ? status.portable
                  ? '便携版请下载新版压缩包，退出应用后解压，并保留原有 data 文件夹。'
                  : '下载完成后，可选择重启并安装更新。'
                : '可以手动检查新版本，或开启自动检查。'

  return (
    <UpdateContext.Provider
      value={{
        status,
        busy,
        checking,
        error,
        check,
        setAutoCheck: (enabled) => void run('set_update_auto_check', { enabled })
      }}
    >
      {children}
      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent className="flex max-h-[85dvh] flex-col overflow-hidden sm:max-w-4xl sm:p-8">
          <DialogHeader className="shrink-0 pr-8">
            <DialogTitle>
              {status?.version ? `发现新版本 v${status.version}` : mobile ? '自动更新' : '版本更新'}
            </DialogTitle>
            <DialogDescription>{message}</DialogDescription>
          </DialogHeader>
          {status?.phase === 'downloading' && (
            <UpdateDownloadProgress downloaded={status.downloaded} total={status.total} />
          )}
          {status?.notes && <ReleaseNotes notes={status.notes} />}
          <p className="sr-only" role="status">
            {message}
          </p>
          {(error || status?.error) && <ErrorNotice error={error || status?.error || ''} />}
          <DialogFooter className="shrink-0">
            <Button variant="outline" onClick={() => setOpen(false)}>
              稍后
            </Button>
            {status?.phase === 'ready' ? (
              <Button disabled={busy} onClick={() => void run('update_install')}>
                重启并安装
              </Button>
            ) : status?.version ? (
              <Button
                disabled={busy}
                onClick={() =>
                  void run(status.portable ? 'update_open_download' : 'update_download')
                }
              >
                <Download aria-hidden="true" />
                {status.portable
                  ? '下载便携版'
                  : status.phase === 'downloading'
                    ? '正在下载…'
                    : '下载更新'}
              </Button>
            ) : (
              <Button disabled={busy || !status?.supported} onClick={check}>
                <RefreshCw aria-hidden="true" />
                {checking ? '正在检查' : '检查更新'}
              </Button>
            )}
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </UpdateContext.Provider>
  )
}

export function UpdateCard() {
  const updates = useContext(UpdateContext)
  const status = updates?.status
  const supported = isTauri() && status?.supported
  const mobile = isAndroid()
  const autoCheckLabel = '自动检查'
  const autoCheckSwitch = (
    <label className="flex items-center gap-2 text-xs">
      <Switch
        data-setting-id="update-auto-check"
        aria-label={autoCheckLabel}
        checked={status?.autoCheck ?? true}
        disabled={!supported || updates?.busy}
        onCheckedChange={(enabled) => updates?.setAutoCheck(enabled)}
      />
      {autoCheckLabel}
    </label>
  )
  return (
    <div className="space-y-2">
      <SettingsCard
        searchId="app-updates"
        title={mobile ? '自动更新' : '版本更新'}
        description={
          supported
            ? '优先使用下载镜像，失败时切换至 GitHub；发现新版本时后台自动下载，下载完成后提示更新。'
            : 'Windows（x64、ARM64）安装版与 Linux AppImage 支持自动更新；Windows 便携版、Linux deb 及其他平台请从 GitHub 下载。'
        }
      >
        {mobile ? (
          autoCheckSwitch
        ) : (
          <div className="flex flex-wrap items-center gap-4">
            {autoCheckSwitch}
            <UpdateCheckButton />
          </div>
        )}
      </SettingsCard>
      <div role="status" aria-live="polite">
        {!updates?.busy && !updates?.error && !status?.error && status?.phase === 'current' && (
          <p className="px-6 text-xs text-muted-foreground">当前已是最新版本。</p>
        )}
        {(updates?.error || status?.error) && (
          <ErrorNotice error={updates?.error || status?.error || ''} />
        )}
      </div>
    </div>
  )
}

export function UpdateCheckButton() {
  const updates = useContext(UpdateContext)
  const status = updates?.status
  const supported = isTauri() && status?.supported
  return (
    <Button
      variant="outline"
      size="sm"
      data-setting-id="update-check"
      disabled={!supported || updates?.busy}
      onClick={updates?.check}
    >
      <RefreshCw
        aria-hidden="true"
        className={updates?.checking ? 'motion-safe:animate-spin' : undefined}
      />
      {updates?.checking
        ? '正在检查'
        : status?.phase === 'downloading'
          ? '正在下载…'
          : status?.phase === 'ready'
            ? '更新已就绪'
            : updates?.busy
              ? '正在处理…'
              : '检查更新'}
    </Button>
  )
}
