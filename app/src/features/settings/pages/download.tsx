import { reportCaughtError } from '@/lib/diagnostics'
import { useEffect, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { FolderOpen } from 'lucide-react'
import { open } from '@tauri-apps/plugin-dialog'
import { Button } from '@/components/ui/button'
import { Switch } from '@/components/ui/switch'
import { ErrorNotice } from '@/components/error-notice'
import { SettingsCard } from '@/features/settings/shell/settings-card'
import {
  Select,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectTrigger,
  SelectValue
} from '@/components/ui/select'
import { errorText, nativeCall } from '@/lib/player'
import { isAndroid } from '@/lib/platform'
import { useDownloads } from '@/features/downloads/download-provider'
import { SongCacheSettings } from '@/features/settings/cache/song-cache-settings'
import { LyricsCacheSettings } from '@/features/settings/cache/lyrics-cache-settings'
import { OtherCacheSettings } from '@/features/settings/cache/other-cache-settings'

const qualities = [
  { value: 'standard', label: '标准' },
  { value: 'higher', label: '较高' },
  { value: 'exhigh', label: '极高' },
  { value: 'lossless', label: '无损' },
  { value: 'hires', label: 'Hi-Res' }
]

const filenameFormats = [
  { value: 'title-artist', label: '歌曲名 - 歌手' },
  { value: 'title', label: '歌曲名' },
  { value: 'artist-title', label: '歌手 - 歌曲名' }
]

interface DownloadSettings {
  directory: string
  quality: string
  filenameFormat: string
}

interface MvSaveSettings {
  directory: string
  enabled: boolean
}

export function DownloadPage() {
  const downloads = useDownloads()
  const [settings, setSettings] = useState<DownloadSettings>()
  const [mvSettings, setMvSettings] = useState<MvSaveSettings>()
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string>()
  useEffect(() => {
    if (!isTauri()) return
    let disposed = false
    void nativeCall<DownloadSettings>('download_settings')
      .then((value) => {
        if (!disposed) setSettings(value)
      })
      .catch((cause) => {
        reportCaughtError('app/src/features/settings/pages/download.tsx', cause)
        if (!disposed) setError(errorText(cause))
      })
    return () => {
      disposed = true
    }
  }, [])
  useEffect(() => {
    if (!isTauri()) return
    let disposed = false
    void nativeCall<MvSaveSettings>('mv_save_settings')
      .then((value) => {
        if (!disposed) setMvSettings(value)
      })
      .catch((cause) => {
        reportCaughtError('app/src/features/settings/pages/download.tsx', cause)
        if (!disposed) setError(errorText(cause))
      })
    return () => {
      disposed = true
    }
  }, [])
  async function updateQuality(quality: string) {
    if (busy) return
    setBusy(true)
    setError(undefined)
    try {
      setSettings(await nativeCall<DownloadSettings>('set_download_quality', { quality }))
    } catch (cause) {
      reportCaughtError('app/src/features/settings/pages/download.tsx', cause)
      setError(errorText(cause))
    } finally {
      setBusy(false)
    }
  }
  async function updateFilenameFormat(format: string) {
    if (busy) return
    setBusy(true)
    setError(undefined)
    try {
      setSettings(await nativeCall<DownloadSettings>('set_download_filename_format', { format }))
    } catch (cause) {
      reportCaughtError('app/src/features/settings/pages/download.tsx', cause)
      setError(errorText(cause))
    } finally {
      setBusy(false)
    }
  }
  async function openDirectory() {
    if (busy) return
    setBusy(true)
    setError(undefined)
    try {
      await nativeCall('open_download_directory')
    } catch (cause) {
      reportCaughtError('app/src/features/settings/pages/download.tsx', cause)
      setError(errorText(cause))
    } finally {
      setBusy(false)
    }
  }
  async function chooseDirectory() {
    if (busy || !settings) return
    setBusy(true)
    setError(undefined)
    try {
      const path = await open({
        directory: true,
        multiple: false,
        title: '选择下载位置',
        defaultPath: settings.directory
      })
      if (typeof path === 'string') {
        setSettings(await nativeCall<DownloadSettings>('set_download_directory', { path }))
      }
    } catch (cause) {
      reportCaughtError('app/src/features/settings/pages/download.tsx', cause)
      setError(errorText(cause))
    } finally {
      setBusy(false)
    }
  }
  async function updateMvSaving(enabled: boolean) {
    if (busy) return
    setBusy(true)
    setError(undefined)
    try {
      setMvSettings(await nativeCall<MvSaveSettings>('set_mv_save_enabled', { enabled }))
    } catch (cause) {
      reportCaughtError('app/src/features/settings/pages/download.tsx', cause)
      setError(errorText(cause))
    } finally {
      setBusy(false)
    }
  }
  async function openMvDirectory() {
    if (busy) return
    setBusy(true)
    setError(undefined)
    try {
      await nativeCall('open_mv_directory')
    } catch (cause) {
      reportCaughtError('app/src/features/settings/pages/download.tsx', cause)
      setError(errorText(cause))
    } finally {
      setBusy(false)
    }
  }
  return (
    <div className="flex flex-col gap-8">
      <div>
        <h2 className="text-xl font-bold">下载与缓存</h2>
        <p className="mt-2 text-sm text-muted-foreground">
          管理下载、MV 保存、缓存与运行日志；歌曲下载会自动加入本地音乐库。
        </p>
      </div>
      <SettingsCard
        searchId="download-directory"
        title="下载目录"
        description={settings?.directory ?? '正在读取…'}
      >
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <Button
            variant="outline"
            size="sm"
            disabled={!isTauri()}
            onClick={() => downloads.setOpen(true)}
          >
            打开下载管理
          </Button>
          {!isAndroid() && (
            <>
              <Button
                variant="outline"
                size="icon-sm"
                disabled={busy || !isTauri()}
                aria-label="打开下载目录"
                title="打开下载目录"
                onClick={() => void openDirectory()}
              >
                <FolderOpen aria-hidden="true" />
              </Button>
              <Button
                variant="outline"
                size="sm"
                disabled={busy || !isTauri() || !settings}
                onClick={() => void chooseDirectory()}
              >
                选择位置
              </Button>
            </>
          )}
        </div>
      </SettingsCard>
      <SettingsCard
        searchId="download-filename-format"
        title="文件名格式"
        description="选择下载文件的命名方式；重名时自动追加序号，不覆盖已有文件。"
      >
        <Select
          items={filenameFormats}
          value={settings?.filenameFormat ?? 'title-artist'}
          disabled={busy || !isTauri()}
          onValueChange={(format) => {
            if (format) void updateFilenameFormat(format)
          }}
        >
          <SelectTrigger className="w-56" aria-label="文件名格式">
            <SelectValue />
          </SelectTrigger>
          <SelectContent alignItemWithTrigger={false}>
            <SelectGroup>
              {filenameFormats.map(({ value, label }) => (
                <SelectItem key={value} value={value}>
                  {label}
                </SelectItem>
              ))}
            </SelectGroup>
          </SelectContent>
        </Select>
      </SettingsCard>
      <SettingsCard
        searchId="download-quality"
        title="下载音质"
        description="账号不支持所选音质时，自动使用可用的较低音质。"
      >
        <Select
          items={qualities}
          value={settings?.quality ?? 'lossless'}
          disabled={busy || !isTauri()}
          onValueChange={(quality) => {
            if (quality) void updateQuality(quality)
          }}
        >
          <SelectTrigger className="w-48" aria-label="下载音质">
            <SelectValue />
          </SelectTrigger>
          <SelectContent alignItemWithTrigger={false}>
            <SelectGroup>
              {qualities.map(({ value, label }) => (
                <SelectItem key={value} value={value}>
                  {label}
                </SelectItem>
              ))}
            </SelectGroup>
          </SelectContent>
        </Select>
      </SettingsCard>
      <section aria-labelledby="mv-download-heading" className="flex flex-col gap-8">
        <h3 id="mv-download-heading" className="text-base font-semibold">
          MV
        </h3>
        <SettingsCard
          searchId="mv-save-enabled"
          title="保存在线 MV"
          description="保存后优先使用本地文件"
        >
          <Switch
            aria-label="保存在线 MV"
            checked={mvSettings?.enabled ?? !isAndroid()}
            disabled={busy || !isTauri() || !mvSettings}
            onCheckedChange={(checked) => void updateMvSaving(checked)}
          />
        </SettingsCard>
        <SettingsCard
          searchId="mv-save-directory"
          title="MV 保存目录"
          description="设置MV的保存目录"
        >
          <div className="flex min-w-0 flex-wrap items-center gap-2">
            <code className="min-w-0 break-all rounded-lg bg-muted px-3 py-2 text-xs">
              {mvSettings?.directory ?? '正在读取…'}
            </code>
            {!isAndroid() && (
              <Button
                variant="outline"
                size="sm"
                disabled={busy || !isTauri()}
                onClick={() => void openMvDirectory()}
              >
                <FolderOpen aria-hidden="true" />
                打开目录
              </Button>
            )}
          </div>
        </SettingsCard>
      </section>
      {error && <ErrorNotice error={error} />}
      <section aria-labelledby="song-cache-heading" className="flex flex-col gap-8">
        <h3 id="song-cache-heading" className="text-base font-semibold">
          歌曲缓存
        </h3>
        <SongCacheSettings />
      </section>
      <section aria-labelledby="cache-heading" className="flex flex-col gap-8">
        <h3 id="cache-heading" className="text-base font-semibold">
          歌词缓存
        </h3>
        <LyricsCacheSettings />
      </section>
      <OtherCacheSettings />
    </div>
  )
}
