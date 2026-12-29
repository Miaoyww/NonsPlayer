import { reportCaughtError } from '@/lib/diagnostics'
import { ErrorNotice } from '@/components/error-notice'
import { Switch } from '@/components/ui/switch'
import { useEffect, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import {
  errorText,
  nativeCall,
  usePlayer,
  type AudioOutputStatus,
  type OutputDevice
} from '@/lib/player'
import { isAndroid, isWindows } from '@/lib/platform'
import { qualities, useMusicOptions } from '@/features/playback/now-playing/music-options'
import {
  Select,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectTrigger,
  SelectValue
} from '@/components/ui/select'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { SettingsCard } from '@/features/settings/shell/settings-card'
import { useTrackDoubleClickSettings } from '@/features/playback/track/use-track-double-click'

type LoudnessMode = 'off' | 'track' | 'album'

const loudnessModes: { value: LoudnessMode; label: string }[] = [
  { value: 'off', label: '关闭' },
  { value: 'track', label: '单曲' },
  { value: 'album', label: '专辑' }
]

function formatSampleRate(rate: number): string {
  const khz = rate / 1000
  return Number.isInteger(khz) ? `${khz} kHz` : `${Number(khz.toFixed(1))} kHz`
}

function outputStatusLabel(status?: AudioOutputStatus): string | null {
  if (!status) return null
  const details: string[] = []
  if (status.sampleRate) details.push(formatSampleRate(status.sampleRate))
  if (status.sampleFormat) details.push(status.sampleFormat)
  else if (status.bitDepth) details.push(`${status.bitDepth}-bit`)
  const detailText = details.length ? ` · ${details.join(' / ')}` : ''
  if (status.mode === 'wasapiExclusive') {
    return `当前输出：WASAPI 独占${detailText}`
  }
  if (status.fallbackReason) {
    return `当前输出：共享模式${detailText}（已临时回退：${status.fallbackReason}）`
  }
  if (details.length) {
    return `当前输出：共享模式${detailText}`
  }
  return null
}

export function PlaybackPage() {
  const state = usePlayer('deviceId', 'playbackOptions', 'outputStatus')
  const [doubleClick, updateDoubleClick] = useTrackDoubleClickSettings()
  const android = isAndroid()
  const windows = isWindows()
  const { options, busy, error: optionsError, update } = useMusicOptions()
  const [devices, setDevices] = useState<OutputDevice[]>([])
  const [loudnessMode, setLoudnessMode] = useState<LoudnessMode>('off')
  const [loadingLoudness, setLoadingLoudness] = useState(isTauri())
  const [savingLoudness, setSavingLoudness] = useState(false)
  const [error, setError] = useState<string>()
  const [switching, setSwitching] = useState(false)
  const [savingOptions, setSavingOptions] = useState(false)
  function updatePlaybackOptions(patch: Partial<typeof state.playbackOptions>) {
    if (savingOptions) return
    setSavingOptions(true)
    setError(undefined)
    void nativeCall('set_playback_options', { options: { ...state.playbackOptions, ...patch } })
      .catch((cause) => {
        reportCaughtError('app/src/features/settings/pages/playback.tsx', cause)
        return setError(errorText(cause))
      })
      .finally(() => setSavingOptions(false))
  }
  function updateLoudnessMode(mode: LoudnessMode) {
    if (savingLoudness || loadingLoudness || mode === loudnessMode) return
    setSavingLoudness(true)
    setError(undefined)
    void nativeCall<LoudnessMode>('set_player_loudness_mode', { mode })
      .then((saved) => setLoudnessMode(saved))
      .catch((cause) => {
        reportCaughtError('app/src/features/settings/pages/playback.tsx', cause)
        setError(errorText(cause))
      })
      .finally(() => setSavingLoudness(false))
  }
  useEffect(() => {
    if (!isTauri()) {
      setLoadingLoudness(false)
      return
    }
    let disposed = false
    setLoadingLoudness(true)
    void nativeCall<LoudnessMode>('player_loudness_mode')
      .then((value) => {
        if (!disposed) setLoudnessMode(value)
      })
      .catch((cause) => {
        reportCaughtError('app/src/features/settings/pages/playback.tsx', cause)
        if (!disposed) setError(errorText(cause))
      })
      .finally(() => {
        if (!disposed) setLoadingLoudness(false)
      })
    return () => {
      disposed = true
    }
  }, [])
  useEffect(() => {
    if (!isTauri() || android) {
      setDevices([])
      return
    }
    let disposed = false
    void nativeCall<OutputDevice[]>('player_devices')
      .then((value) => {
        if (!disposed) setDevices(value)
      })
      .catch((cause) => {
        reportCaughtError('app/src/features/settings/pages/playback.tsx', cause)

        if (!disposed) setError(errorText(cause))
      })
    return () => {
      disposed = true
    }
  }, [android])
  const items = [
    { value: null, label: '跟随系统默认' },
    ...devices.map((device) => ({ value: device.id, label: device.name }))
  ]
  return (
    <div className="flex flex-col gap-8">
      <div>
        <h2 className="text-xl font-bold">播放设置</h2>
        <p className="mt-2 text-sm text-muted-foreground">管理输出设备、播放控制与歌曲操作。</p>
      </div>
      {!android && (
        <section aria-labelledby="playback-output-heading" className="flex flex-col gap-8">
          <h3 id="playback-output-heading" className="text-base font-semibold">
            输出设备
          </h3>
          <SettingsCard
            searchId="output-device"
            title="输出设备"
            description="选择播放设备，或跟随系统默认输出。"
          >
            <Select
              items={items}
              value={state.deviceId}
              disabled={!isTauri() || switching}
              onOpenChange={(open) => {
                if (open)
                  void nativeCall<OutputDevice[]>('player_devices')
                    .then(setDevices)
                    .catch((cause) => {
                      reportCaughtError('app/src/features/settings/pages/playback.tsx', cause)
                      return setError(errorText(cause))
                    })
              }}
              onValueChange={(deviceId) => {
                setSwitching(true)
                setError(undefined)
                void nativeCall('player_device', { deviceId })
                  .catch((cause) => {
                    reportCaughtError('app/src/features/settings/pages/playback.tsx', cause)
                    return setError(errorText(cause))
                  })
                  .finally(() => setSwitching(false))
              }}
            >
              <SelectTrigger className="w-60" aria-label="输出设备">
                <SelectValue>
                  {state.deviceId
                    ? (devices.find((d) => d.id === state.deviceId)?.name ?? '当前输出设备')
                    : '跟随系统默认'}
                </SelectValue>
              </SelectTrigger>
              <SelectContent alignItemWithTrigger={false}>
                <SelectGroup>
                  {items.map(({ value, label }) => (
                    <SelectItem key={value ?? 'default'} value={value}>
                      {label}
                    </SelectItem>
                  ))}
                </SelectGroup>
              </SelectContent>
            </Select>
          </SettingsCard>
          {windows && (
            <SettingsCard
              searchId="output-exclusive"
              title="WASAPI 独占模式"
              description="绕过系统混音器并自动匹配歌曲采样率；暂停或识曲时自动释放设备，不可用时临时回退共享模式。"
            >
              <Switch
                aria-label="WASAPI 独占模式"
                checked={state.playbackOptions.exclusiveMode}
                disabled={!isTauri() || savingOptions || switching}
                onCheckedChange={(checked) => updatePlaybackOptions({ exclusiveMode: checked })}
              />
            </SettingsCard>
          )}
          {windows && outputStatusLabel(state.outputStatus) && (
            <p role="status" className="text-xs text-muted-foreground">
              {outputStatusLabel(state.outputStatus)}
            </p>
          )}
        </section>
      )}
      <section aria-labelledby="playback-controls-heading" className="flex flex-col gap-8">
        <h3 id="playback-controls-heading" className="text-base font-semibold">
          播放控制
        </h3>
        <SettingsCard
          searchId="autoplay"
          title="自动播放"
          description="进入 Nons 后自动播放当前音乐。"
        >
          <Switch
            aria-label="自动播放"
            checked={state.playbackOptions.autoplay}
            disabled={!isTauri() || savingOptions}
            onCheckedChange={(checked) => updatePlaybackOptions({ autoplay: checked })}
          />
        </SettingsCard>
        <SettingsCard
          searchId="quality-preference"
          title="音质偏好"
          description="流媒体优先请求该音质，不可用时按下方设置处理。"
        >
          <Select
            items={qualities}
            value={options.quality}
            disabled={!isTauri() || busy}
            onValueChange={(quality) => {
              if (quality) void update({ quality })
            }}
          >
            <SelectTrigger className="w-40" aria-label="音质偏好">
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
        <SettingsCard
          searchId="quality-downgrade"
          title="允许音质降级"
          description="所选音质不可用时自动降级。"
        >
          <Switch
            aria-label="允许音质降级"
            checked={options.allowDowngrade}
            disabled={!isTauri() || busy}
            onCheckedChange={(checked) => update({ allowDowngrade: checked })}
          />
        </SettingsCard>
        <SettingsCard
          searchId="playback-fades"
          title="播放/暂停渐变"
          description="播放、继续与暂停使用 200 毫秒渐变。"
        >
          <Switch
            aria-label="播放/暂停渐变"
            checked={state.playbackOptions.fades}
            disabled={!isTauri() || savingOptions}
            onCheckedChange={(checked) => updatePlaybackOptions({ fades: checked })}
          />
        </SettingsCard>
        <SettingsCard
          searchId="crossfade"
          title="交叉淡入淡出"
          description="自动切歌时重叠播放两首歌曲。"
        >
          <Switch
            aria-label="交叉淡入淡出"
            checked={state.playbackOptions.crossfade}
            disabled={!isTauri() || savingOptions}
            onCheckedChange={(checked) => updatePlaybackOptions({ crossfade: checked })}
          />
        </SettingsCard>
        <SettingsCard
          searchId="playback-loudness"
          title="响度均衡"
          description="统一调整不同曲目的播放音量，减少音量忽大忽小。"
        >
          <Select
            items={loudnessModes}
            value={loudnessMode}
            disabled={!isTauri() || loadingLoudness || savingLoudness}
            onValueChange={(value) => {
              if (value === 'off' || value === 'track' || value === 'album') {
                updateLoudnessMode(value)
              }
            }}
          >
            <SelectTrigger className="w-40" aria-label="响度均衡">
              <SelectValue />
            </SelectTrigger>
            <SelectContent alignItemWithTrigger={false}>
              <SelectGroup>
                {loudnessModes.map(({ value, label }) => (
                  <SelectItem key={value} value={value}>
                    {label}
                  </SelectItem>
                ))}
              </SelectGroup>
            </SelectContent>
          </Select>
        </SettingsCard>
        <SettingsCard
          searchId="stream-system-proxy"
          title="在线音频使用系统代理"
          description="关闭后在线音频流直连，避免代理节点抖动导致卡顿；新播放的歌曲生效。"
        >
          <Switch
            aria-label="在线音频使用系统代理"
            checked={state.playbackOptions.streamUseSystemProxy}
            disabled={!isTauri() || savingOptions}
            onCheckedChange={(checked) => updatePlaybackOptions({ streamUseSystemProxy: checked })}
          />
        </SettingsCard>
      </section>
      <section aria-labelledby="playback-song-actions-heading" className="flex flex-col gap-8">
        <h3 id="playback-song-actions-heading" className="text-base font-semibold">
          歌曲操作
        </h3>
        <SettingsCard
          searchId="track-double-click-action"
          title="双击播放行为"
          description="将双击歌曲加入下一曲，或插入下一曲并立即播放；保留已有播放队列。"
        >
          <ToggleGroup
            aria-label="双击播放行为"
            value={[doubleClick.action]}
            onValueChange={(values) => {
              const action = values[0]
              if (action === 'next' || action === 'play') updateDoubleClick({ action })
            }}
          >
            <ToggleGroupItem value="next">加入下一曲</ToggleGroupItem>
            <ToggleGroupItem value="play">立即播放</ToggleGroupItem>
          </ToggleGroup>
        </SettingsCard>
        <SettingsCard
          searchId="track-double-click-scope"
          title="双击播放范围"
          description="改变双击播放的范围"
        >
          <ToggleGroup
            aria-label="双击播放范围"
            value={[doubleClick.scope]}
            onValueChange={(values) => {
              const scope = values[0]
              if (scope === 'queue' || scope === 'single') updateDoubleClick({ scope })
            }}
          >
            <ToggleGroupItem value="queue">播放此队列</ToggleGroupItem>
            <ToggleGroupItem value="single">仅播放这一首</ToggleGroupItem>
          </ToggleGroup>
        </SettingsCard>
      </section>
      {savingOptions && (
        <p role="status" className="text-sm text-muted-foreground">
          正在保存播放设置…
        </p>
      )}
      {(error || optionsError) && <ErrorNotice error={error ?? optionsError} />}
    </div>
  )
}
