import type { AudioDspOptions_Serialize } from '@/bindings'
import { Button } from '@/components/ui/button'
import {
  Select,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectTrigger,
  SelectValue
} from '@/components/ui/select'
import { Slider } from '@/components/ui/slider'
import { Switch } from '@/components/ui/switch'
import { SettingsCard } from '@/features/settings/shell/settings-card'
import { reportCaughtError } from '@/lib/diagnostics'
import { setSetting, useSetting } from '@/lib/settings-store'
import { RotateCcw } from 'lucide-react'
import { useEffect, useMemo, useRef, useState } from 'react'
import {
  EQ_BAND_LABELS,
  EQ_CUSTOM_SETTING_KEY,
  EQ_GAIN_MAX_DB,
  EQ_GAIN_MIN_DB,
  EQ_GAIN_STEP_DB,
  EQ_LIMITER_MAX_DB,
  EQ_LIMITER_MIN_DB,
  EQ_LIMITER_STEP_DB,
  EQ_PREAMP_MAX_DB,
  EQ_PREAMP_MIN_DB,
  EQ_PREAMP_STEP_DB,
  EQ_PRESETS,
  buildGraphicEq10Bands,
  detectEqPreset,
  extractGraphicEq10Gains,
  formatCompactDb,
  formatDb,
  hasNonGraphicEqBands,
  parseCustomEqProfile,
  presetGains,
  serializeCustomEqProfile,
  type EqPresetId
} from './equalizer-presets'

interface EqualizerSettingsProps {
  options: AudioDspOptions_Serialize
  disabled?: boolean
  onChange: (next: AudioDspOptions_Serialize, commit: boolean) => void
  onBypassChange?: (bypass: boolean) => void
}

const presetItems = EQ_PRESETS.map(({ id, label }) => ({ value: id, label }))

export function EqualizerSettings({
  options,
  disabled = false,
  onChange,
  onBypassChange
}: EqualizerSettingsProps) {
  const rawCustomProfile = useSetting(EQ_CUSTOM_SETTING_KEY)
  const customProfile = useMemo(() => parseCustomEqProfile(rawCustomProfile), [rawCustomProfile])
  const [bypassing, setBypassing] = useState(false)
  const bypassingRef = useRef(false)
  const bypassCallbackRef = useRef(onBypassChange)
  bypassCallbackRef.current = onBypassChange

  function setBypassState(next: boolean) {
    if (bypassingRef.current === next) return
    bypassingRef.current = next
    setBypassing(next)
    bypassCallbackRef.current?.(next)
  }

  useEffect(() => {
    const release = () => setBypassState(false)
    window.addEventListener('blur', release)
    return () => {
      window.removeEventListener('blur', release)
      if (bypassingRef.current) {
        bypassingRef.current = false
        bypassCallbackRef.current?.(false)
      }
    }
  }, [])

  useEffect(() => {
    if (disabled || !options.enabled) setBypassState(false)
  }, [disabled, options.enabled])
  const preampDb = options.preampDb ?? 0
  const limiterCeilingDb = options.limiterCeilingDb ?? -0.5
  const gains = useMemo(() => extractGraphicEq10Gains(options.bands), [options.bands])
  const hasCustomParametricBands = useMemo(
    () => hasNonGraphicEqBands(options.bands),
    [options.bands]
  )
  const activePreset = useMemo<EqPresetId>(
    () => (hasCustomParametricBands ? 'custom' : detectEqPreset(gains)),
    [gains, hasCustomParametricBands]
  )

  function persistCustomProfile(nextGains: number[], nextPreampDb: number) {
    void setSetting(
      EQ_CUSTOM_SETTING_KEY,
      serializeCustomEqProfile({ gains: nextGains, preampDb: nextPreampDb })
    ).catch((cause) => {
      reportCaughtError('settings.equalizer.save_custom', cause, { level: 'warn' })
    })
  }

  function applyGains(nextGains: number[], commit: boolean, nextPreampDb = preampDb) {
    const next: AudioDspOptions_Serialize = {
      ...options,
      preampDb: nextPreampDb,
      bands: buildGraphicEq10Bands(nextGains)
    }
    onChange(next, commit)
    if (commit && detectEqPreset(nextGains) === 'custom') {
      persistCustomProfile(nextGains, nextPreampDb)
    }
  }

  function handleToggle(enabled: boolean) {
    if (disabled) return
    const next: AudioDspOptions_Serialize = {
      ...options,
      enabled,
      bands: enabled && options.bands.length === 0 ? buildGraphicEq10Bands(gains) : options.bands
    }
    onChange(next, true)
  }

  function handlePresetChange(presetId: EqPresetId) {
    if (disabled) return
    if (presetId === 'custom') {
      applyGains(customProfile.gains, true, customProfile.preampDb)
      return
    }
    const target = presetGains(presetId)
    if (!target) return
    applyGains([...target], true)
  }

  function handleReset() {
    if (disabled) return
    const flat = presetGains('flat')!
    applyGains([...flat], true, 0)
  }

  function handleBandChange(index: number, value: number, commit: boolean) {
    if (disabled) return
    const nextGains = [...gains]
    nextGains[index] = value
    applyGains(nextGains, commit)
  }

  function handlePreampChange(nextPreampDb: number, commit: boolean) {
    if (disabled) return
    const next: AudioDspOptions_Serialize = { ...options, preampDb: nextPreampDb }
    onChange(next, commit)
    if (commit && activePreset === 'custom') {
      persistCustomProfile(gains, nextPreampDb)
    }
  }

  function handleLimiterToggle(limiterEnabled: boolean) {
    if (disabled) return
    onChange({ ...options, limiterEnabled }, true)
  }

  function handleLimiterCeilingChange(limiterCeilingDb: number, commit: boolean) {
    if (disabled) return
    onChange({ ...options, limiterCeilingDb }, commit)
  }

  const controlsDisabled = disabled || !options.enabled
  const limiterControlsDisabled = disabled || !options.limiterEnabled

  return (
    <div className="flex flex-col gap-8">
      <SettingsCard
        searchId="playback-equalizer"
        title="均衡器"
        description="实时调整各频段增益与前置增益，支持共享模式与 WASAPI 独占模式。"
        className="lg:flex-col lg:items-stretch"
      >
        <div className="flex flex-col gap-5">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="flex items-center gap-3">
              <Switch
                aria-label="启用均衡器"
                checked={options.enabled}
                disabled={disabled}
                onCheckedChange={handleToggle}
              />
              <span className="text-sm text-muted-foreground">
                {options.enabled ? '已启用' : '已关闭'}
              </span>
            </div>

            <div className="flex items-center gap-2">
              <Select
                items={presetItems}
                value={activePreset}
                disabled={controlsDisabled}
                onValueChange={(value) => {
                  if (value) handlePresetChange(value as EqPresetId)
                }}
              >
                <SelectTrigger className="w-36" aria-label="均衡器预设">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent alignItemWithTrigger={false}>
                  <SelectGroup>
                    {presetItems.map(({ value, label }) => (
                      <SelectItem key={value} value={value}>
                        {label}
                      </SelectItem>
                    ))}
                  </SelectGroup>
                </SelectContent>
              </Select>

              <Button
                variant={bypassing ? 'secondary' : 'outline'}
                size="sm"
                className="touch-none select-none"
                disabled={controlsDisabled}
                aria-label="按住原声"
                aria-pressed={bypassing}
                title="按住暂时关闭均衡器以试听原声"
                onPointerDown={(event) => {
                  if (controlsDisabled || event.button !== 0) return
                  event.currentTarget.setPointerCapture?.(event.pointerId)
                  setBypassState(true)
                }}
                onPointerUp={(event) => {
                  if (event.currentTarget.hasPointerCapture?.(event.pointerId)) {
                    event.currentTarget.releasePointerCapture?.(event.pointerId)
                  }
                  setBypassState(false)
                }}
                onPointerCancel={() => setBypassState(false)}
                onLostPointerCapture={() => setBypassState(false)}
                onKeyDown={(event) => {
                  if (controlsDisabled || event.repeat) return
                  if (event.key === ' ' || event.key === 'Enter') {
                    event.preventDefault()
                    setBypassState(true)
                  }
                }}
                onKeyUp={(event) => {
                  if (event.key === ' ' || event.key === 'Enter') {
                    event.preventDefault()
                    setBypassState(false)
                  }
                }}
                onBlur={() => setBypassState(false)}
              >
                按住原声
              </Button>

              <Button
                variant="ghost"
                size="sm"
                disabled={controlsDisabled}
                onClick={handleReset}
                aria-label="重置均衡器"
              >
                <RotateCcw className="size-4" aria-hidden="true" />
                重置
              </Button>
            </div>
          </div>

          {hasCustomParametricBands && (
            <p role="status" className="text-xs text-muted-foreground">
              当前由外部插件设置了自定义参数频段，切换预设或调整滑块后将替换为均衡器。
            </p>
          )}

          <div className="flex flex-col gap-2">
            <div className="flex items-center justify-between gap-4 text-sm">
              <span className="font-medium">前置增益</span>
              <div className="flex items-center gap-2">
                <span className="w-16 text-right text-xs text-muted-foreground tabular-nums">
                  {formatDb(preampDb)}
                </span>
                <Button
                  variant="ghost"
                  size="sm"
                  className="h-7 px-2 text-xs"
                  disabled={controlsDisabled || Math.abs(preampDb) < 0.01}
                  onClick={() => handlePreampChange(0, true)}
                >
                  归零
                </Button>
              </div>
            </div>
            <Slider
              aria-label="前置增益"
              aria-valuetext={formatDb(preampDb)}
              min={EQ_PREAMP_MIN_DB}
              max={EQ_PREAMP_MAX_DB}
              step={EQ_PREAMP_STEP_DB}
              value={preampDb}
              disabled={controlsDisabled}
              thumbProps={{ className: 'opacity-100' }}
              onValueChange={(value) => handlePreampChange(Number(value), false)}
              onValueCommitted={(value) => handlePreampChange(Number(value), true)}
            />
          </div>

          <div className="-mx-2 overflow-x-auto px-2 pb-1">
            <div className="relative flex min-w-130 items-stretch justify-between gap-2 pt-1">
              <div
                aria-hidden="true"
                className="pointer-events-none absolute inset-x-0 top-1/2 h-px -translate-y-1/2 bg-border/70"
              />
              {EQ_BAND_LABELS.map((label, index) => {
                const value = gains[index] ?? 0
                return (
                  <div
                    key={label}
                    className="relative flex min-w-11 flex-1 flex-col items-center gap-2"
                  >
                    <span
                      className="text-[11px] text-muted-foreground tabular-nums select-none"
                      title="双击归零"
                      onDoubleClick={() => handleBandChange(index, 0, true)}
                    >
                      {formatCompactDb(value)}
                    </span>
                    <div className="flex h-40 items-center justify-center py-1">
                      <Slider
                        orientation="vertical"
                        aria-label={`${label} Hz 增益`}
                        aria-valuetext={formatDb(value)}
                        min={EQ_GAIN_MIN_DB}
                        max={EQ_GAIN_MAX_DB}
                        step={EQ_GAIN_STEP_DB}
                        value={value}
                        disabled={controlsDisabled}
                        thumbProps={{ className: 'opacity-100' }}
                        onValueChange={(next) => handleBandChange(index, Number(next), false)}
                        onValueCommitted={(next) => handleBandChange(index, Number(next), true)}
                      />
                    </div>
                    <span
                      className="text-[11px] font-medium text-muted-foreground tabular-nums select-none"
                      title="双击归零"
                      onDoubleClick={() => handleBandChange(index, 0, true)}
                    >
                      {label}
                    </span>
                  </div>
                )
              })}
            </div>
          </div>

          <div className="flex items-center justify-between text-[11px] text-muted-foreground tabular-nums">
            <span>
              范围 {formatCompactDb(EQ_GAIN_MIN_DB)} dB ~ {formatCompactDb(EQ_GAIN_MAX_DB)} dB
            </span>
            <span>双击频点文字可归零</span>
          </div>
        </div>
      </SettingsCard>

      <SettingsCard
        searchId="playback-limiter"
        title="峰值限制器"
        description="抑制高增益或突发瞬态造成的削波爆音。"
        className="lg:flex-col lg:items-stretch"
      >
        <div className="flex flex-col gap-4">
          <div className="flex items-center justify-between gap-4">
            <span className="text-sm text-muted-foreground">
              {options.limiterEnabled ? '已启用' : '已关闭'}
            </span>
            <Switch
              aria-label="峰值限制器"
              checked={options.limiterEnabled}
              disabled={disabled}
              onCheckedChange={handleLimiterToggle}
            />
          </div>
          <div className="flex flex-col gap-2">
            <div className="flex items-center justify-between text-sm">
              <span className="font-medium">限制上限</span>
              <span className="text-xs text-muted-foreground tabular-nums">
                {formatDb(limiterCeilingDb)}
              </span>
            </div>
            <Slider
              aria-label="限制器上限"
              aria-valuetext={formatDb(limiterCeilingDb)}
              min={EQ_LIMITER_MIN_DB}
              max={EQ_LIMITER_MAX_DB}
              step={EQ_LIMITER_STEP_DB}
              value={limiterCeilingDb}
              disabled={limiterControlsDisabled}
              thumbProps={{ className: 'opacity-100' }}
              onValueChange={(value) => handleLimiterCeilingChange(Number(value), false)}
              onValueCommitted={(value) => handleLimiterCeilingChange(Number(value), true)}
            />
          </div>
        </div>
      </SettingsCard>
    </div>
  )
}
