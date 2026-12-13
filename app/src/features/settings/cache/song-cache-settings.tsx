import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Switch } from '@/components/ui/switch'
import { SettingsCard } from '@/features/settings/shell/settings-card'
import { errorText, nativeCall } from '@/lib/player'
import { reportCaughtError } from '@/lib/diagnostics'
import { isTauri } from '@tauri-apps/api/core'
import { RefreshCw } from 'lucide-react'
import { useEffect, useState } from 'react'

interface SongCacheOptions {
  enabled: boolean
  maxMb: number
}

interface SongCacheStatus {
  options: SongCacheOptions
  usedBytes: number
  entries: number
}

export function SongCacheSettings() {
  const [status, setStatus] = useState<SongCacheStatus>()
  const [limit, setLimit] = useState('1536')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string>()
  const [notice, setNotice] = useState<string>()
  const desktop = isTauri()

  async function reload() {
    if (!desktop) return
    const value = await nativeCall<SongCacheStatus>('song_cache_status')
    setStatus(value)
    setLimit(String(value.options.maxMb))
  }

  useEffect(() => {
    if (!desktop) return
    let disposed = false
    void nativeCall<SongCacheStatus>('song_cache_status')
      .then((value) => {
        if (!disposed) {
          setStatus(value)
          setLimit(String(value.options.maxMb))
        }
      })
      .catch((cause) => {
        reportCaughtError('app/src/features/settings/cache/song-cache-settings.tsx', cause)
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
      reportCaughtError('app/src/features/settings/cache/song-cache-settings.tsx', cause)
      setError(errorText(cause))
    } finally {
      setBusy(false)
    }
  }

  const options = status?.options
  const disabled = busy || !desktop || !options

  return (
    <>
      <SettingsCard
        searchId="song-cache-enabled"
        title="缓存在线歌曲"
        description="播放 20 秒后保存当前歌曲，并提前缓存下一首；再次播放时优先读取本地缓存，最多同时缓存两首。"
      >
        <label className="flex items-center gap-2 text-sm">
          <Switch
            checked={options?.enabled ?? true}
            disabled={disabled}
            onCheckedChange={(checked) => {
              void perform(() =>
                nativeCall('set_song_cache_options', {
                  options: { ...options, enabled: checked }
                })
              )
            }}
          />
          缓存在线歌曲
        </label>
      </SettingsCard>
      <SettingsCard
        searchId="song-cache-limit"
        title="歌曲缓存大小上限"
        description="范围 256–8192 MB，默认 1536 MB；超出时清理最久未使用的歌曲。"
      >
        <form
          className="flex items-center gap-2"
          onSubmit={(event) => {
            event.preventDefault()
            const maxMb = Number(limit)
            if (!Number.isInteger(maxMb) || maxMb < 256 || maxMb > 8192) {
              setError('请输入 256–8192 之间的整数容量。')
              return
            }
            void perform(
              () => nativeCall('set_song_cache_options', { options: { ...options, maxMb } }),
              '歌曲缓存上限已保存。'
            )
          }}
        >
          <input
            type="number"
            min={256}
            max={8192}
            step={1}
            aria-label="歌曲缓存大小上限（MB）"
            className="music-input w-24"
            disabled={disabled}
            value={limit}
            onChange={(event) => setLimit(event.target.value)}
          />
          <span className="text-sm text-muted-foreground">MB</span>
          <Button
            variant="outline"
            size="sm"
            disabled={disabled || Number(limit) === options?.maxMb}
          >
            保存
          </Button>
        </form>
      </SettingsCard>
      <SettingsCard
        searchId="song-cache-cleanup"
        title="歌曲缓存占用与清理"
        description={
          status
            ? `歌曲缓存占用 ${(status.usedBytes / 1024 / 1024).toFixed(2)} MB · ${status.entries} 首歌曲`
            : desktop
              ? '正在统计歌曲缓存占用…'
              : '歌曲缓存占用 0 MB'
        }
      >
        <div className="flex gap-2">
          <Button
            variant="ghost"
            size="icon-sm"
            aria-label="刷新歌曲缓存占用"
            title="刷新歌曲缓存占用"
            disabled={busy || !desktop}
            onClick={() => void perform(async () => {})}
          >
            <RefreshCw aria-hidden="true" />
          </Button>
          <Button
            variant="outline"
            className="text-destructive"
            disabled={disabled || status?.entries === 0}
            onClick={() => void perform(() => nativeCall('clear_song_cache'), '歌曲缓存已清空。')}
          >
            清空歌曲缓存
          </Button>
        </div>
      </SettingsCard>
      {error && <ErrorNotice error={error} />}
      {notice && (
        <p role="status" className="text-sm text-muted-foreground">
          {notice}
        </p>
      )}
    </>
  )
}
