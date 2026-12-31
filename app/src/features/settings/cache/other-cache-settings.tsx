import { useEffect, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { RefreshCw } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { ErrorNotice } from '@/components/error-notice'
import { reportCaughtError } from '@/lib/diagnostics'
import { errorText } from '@/lib/player'
import { SettingsCard } from '../shell/settings-card'
import {
  clearOtherCache,
  otherCacheStatus,
  type OtherCacheKind,
  type OtherCacheStatus
} from './cache-management'

type ManagedCacheKind = Exclude<OtherCacheKind, 'logs'>

const cacheItems: {
  kind: ManagedCacheKind
  title: string
  description: string
}[] = [
  { kind: 'covers', title: '在线封面', description: '本机最多保存 256 MiB，清理后按需重新加载。' },
  {
    kind: 'queries',
    title: '查询与展示结果',
    description: '清理页面查询结果与音乐库启动预览。'
  },
  {
    kind: 'collections',
    title: '在线歌单曲目列表',
    description: '清理本机保存的在线歌单列表，保留曲库、播放队列和本地歌单。'
  },
  { kind: 'metadata', title: '歌曲信息', description: '清理插件共享的歌曲信息。' },
  {
    kind: 'waveforms',
    title: '波形峰值',
    description: '清理本机保存的整曲波形峰值，下次播放按需重新计算。'
  },
  {
    kind: 'loudness',
    title: '响度分析缓存',
    description: '清理本机保存的响度分析结果，不影响当前播放，下次加载按需重新分析。'
  },
  {
    kind: 'compiled',
    title: '插件编译缓存',
    description: '下次加载插件或适配器时重新编译，已加载的实例继续运行。'
  }
]

export function OtherCacheSettings() {
  const desktop = isTauri()
  const [status, setStatus] = useState<OtherCacheStatus>()
  const [busy, setBusy] = useState<ManagedCacheKind | 'refresh'>()
  const [error, setError] = useState<string>()
  const [notice, setNotice] = useState<string>()
  useEffect(() => {
    if (!desktop) return
    let disposed = false
    void otherCacheStatus()
      .then((value) => {
        if (!disposed) setStatus(value)
      })
      .catch((cause) => {
        reportCaughtError('settings.cache.status', cause)
        if (!disposed) setError(errorText(cause))
      })
    return () => {
      disposed = true
    }
  }, [desktop])

  async function perform(kind: ManagedCacheKind | 'refresh') {
    if (busy) return
    setBusy(kind)
    setError(undefined)
    setNotice(undefined)
    let cleared = false
    try {
      if (kind !== 'refresh') {
        await clearOtherCache(kind)
        cleared = true
        setNotice(`${cacheItems.find((item) => item.kind === kind)!.title}已清理。`)
      }
      setStatus(await otherCacheStatus())
    } catch (cause) {
      reportCaughtError('settings.cache.manage', cause)
      setError(`${cleared ? '清理已完成，占用刷新失败：' : ''}${errorText(cause)}`)
    } finally {
      setBusy(undefined)
    }
  }

  return (
    <section aria-labelledby="other-cache-heading" className="flex flex-col gap-8">
      <div className="flex items-center justify-between gap-4">
        <h3 id="other-cache-heading" className="text-base font-semibold">
          其它缓存
        </h3>
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label="刷新其它缓存占用"
          title="刷新其它缓存占用"
          disabled={!!busy || !desktop}
          onClick={() => void perform('refresh')}
        >
          <RefreshCw aria-hidden="true" />
        </Button>
      </div>
      {cacheItems.map((item) => {
        const usage = status?.[item.kind]
        return (
          <SettingsCard
            key={item.kind}
            searchId={`other-cache-${item.kind}`}
            title={item.title}
            description={item.description}
          >
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-xs text-muted-foreground">
                {usage
                  ? `${(usage.usedBytes / 1024 / 1024).toFixed(2)} MB`
                  : desktop
                    ? '正在统计占用…'
                    : '请在应用中管理。'}
              </span>
              <Button
                variant="outline"
                className="text-destructive"
                disabled={!!busy || !desktop || !usage}
                onClick={() => void perform(item.kind)}
                aria-label={`清理${item.title}`}
              >
                {busy === item.kind ? '正在清理…' : '清理'}
              </Button>
            </div>
          </SettingsCard>
        )
      })}
      {error && <ErrorNotice error={error} />}
      {notice && (
        <p role="status" className="text-sm text-muted-foreground">
          {notice}
        </p>
      )}
    </section>
  )
}
