import { ErrorNotice } from '@/components/error-notice'
import { isTauri } from '@tauri-apps/api/core'
import { EqualizerSettings } from '@/features/settings/playback/equalizer-settings'
import { useDspOptions } from '@/features/settings/playback/use-dsp-options'

export function EqualizerPage() {
  const { dspOptions, loadingDsp, dspError, updateDspOptions, setDspBypass } = useDspOptions()

  return (
    <div className="flex flex-col gap-8">
      <div>
        <h2 className="text-xl font-bold">均衡器与音效</h2>
        <p className="mt-2 text-sm text-muted-foreground">
          调整均衡器、预设、前置增益与峰值限制器。
        </p>
      </div>
      <EqualizerSettings
        options={dspOptions}
        disabled={!isTauri() || loadingDsp}
        onChange={updateDspOptions}
        onBypassChange={setDspBypass}
      />
      {dspError && <ErrorNotice error={dspError} />}
    </div>
  )
}
