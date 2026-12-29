import { useEffect, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { RefreshCw } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Switch } from '@/components/ui/switch'
import { ErrorNotice } from '@/components/error-notice'
import { NumberSlider } from '@/components/ui/number-slider'
import { SettingsCard } from '@/features/settings/shell/settings-card'
import { reportCaughtError } from '@/lib/diagnostics'
import { errorText, nativeCall } from '@/lib/player'

interface CacheOptions {
  enabled: boolean
  maxMb: number
}

interface CacheStatus {
  options: CacheOptions
  usedBytes: number
  entries: number
}

export function LyricsCacheSettings() {
  const [status, setStatus] = useState<CacheStatus>()
  const [limit, setLimit] = useState(64)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string>()
  const [notice, setNotice] = useState<string>()
  const desktop = isTauri()

  async function reload() {
    if (!desktop) return
    const value = await nativeCall<CacheStatus>('local_cache_status')
    setStatus(value)
    setLimit(value.options.maxMb)
  }

  useEffect(() => {
    if (!desktop) return
    let disposed = false
    void nativeCall<CacheStatus>('local_cache_status')
      .then((value) => {
        if (!disposed) {
          setStatus(value)
          setLimit(value.options.maxMb)
        }
      })
      .catch((cause) => {
        reportCaughtError('app/src/features/settings/cache/lyrics-cache-settings.tsx', cause)
        if (!disposed) setError(errorText(cause))
      })
    return () => {
      disposed = true
    }
  }, [desktop])

  async function perform(action: () => Promise<unknown>, message?: string) {
    if (busy) return
    setBusy(true)
    setError(undefined)
    setNotice(undefined)
    try {
      await action()
      await reload()
      if (message) setNotice(message)
    } catch (cause) {
      reportCaughtError('app/src/features/settings/cache/lyrics-cache-settings.tsx', cause)
      setError(errorText(cause))
      await reload().catch((reloadCause) => {
        reportCaughtError('app/src/features/settings/cache/lyrics-cache-settings.tsx', reloadCause)
      })
    } finally {
      setBusy(false)
    }
  }

  const options = status?.options
  const disabled = busy || !desktop || !options

  return (
    <>
      <SettingsCard
        searchId="local-cache-enabled"
        title="保存歌词缓存"
        description="保存歌词正文，加快加载并支持离线读取。"
      >
        <Switch
          aria-label="保存歌词缓存"
          checked={options?.enabled ?? true}
          disabled={disabled}
          onCheckedChange={(checked) => {
            const enabled = checked
            void perform(() =>
              nativeCall('set_local_cache_options', { options: { ...options, enabled } })
            )
          }}
        />
      </SettingsCard>
      <SettingsCard
        searchId="cache-limit"
        title="歌词缓存大小上限"
        description="范围 1–10240 MB（10 GB），超出时清理最久未使用的歌词。"
      >
        <NumberSlider
          label="歌词缓存大小上限"
          min={1}
          max={10240}
          unit="MB"
          disabled={disabled}
          value={limit}
          onCommit={(maxMb) => {
            setLimit(maxMb)
            void perform(
              () => nativeCall('set_local_cache_options', { options: { ...options, maxMb } }),
              '歌词缓存上限已保存。'
            )
          }}
        />
      </SettingsCard>
      <SettingsCard searchId="cache-cleanup" title="歌词缓存占用与清理">
        <div className="flex items-center gap-2">
          <span className="text-xs text-muted-foreground">
            {status
              ? `${(status.usedBytes / 1024 / 1024).toFixed(2)} MB`
              : desktop
                ? '正在统计占用…'
                : '0 MB'}
          </span>
          <Button
            variant="ghost"
            size="icon-sm"
            aria-label="刷新歌词缓存占用"
            title="刷新歌词缓存占用"
            disabled={busy || !desktop}
            onClick={() => void perform(async () => {})}
          >
            <RefreshCw aria-hidden="true" />
          </Button>
          <Button
            variant="outline"
            className="text-destructive"
            disabled={disabled || status?.entries === 0}
            onClick={() => void perform(() => nativeCall('clear_local_cache'), '歌词缓存已清空。')}
          >
            清空
          </Button>
        </div>
      </SettingsCard>
      {busy && (
        <p role="status" className="text-sm text-muted-foreground">
          正在更新…
        </p>
      )}
      {error && <ErrorNotice error={error} />}
      {notice && (
        <p role="status" className="text-sm text-muted-foreground">
          {notice}
        </p>
      )}
    </>
  )
}
