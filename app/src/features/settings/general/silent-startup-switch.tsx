import { isTauri } from '@tauri-apps/api/core'
import { useEffect, useRef, useState, useSyncExternalStore } from 'react'
import { ErrorNotice } from '@/components/error-notice'
import { Switch } from '@/components/ui/switch'
import { reportCaughtError } from '@/lib/diagnostics'
import { errorText, nativeCall } from '@/lib/player'
import { SettingsCard } from '../shell/settings-card'
import { getAutostartEnabled, subscribeAutostartEnabled } from './autostart-status'

export function SilentStartupSwitch() {
  const autostartEnabled = useSyncExternalStore(subscribeAutostartEnabled, getAutostartEnabled)
  return autostartEnabled ? <SilentStartupSwitchCard /> : null
}

function SilentStartupSwitchCard() {
  const [enabled, setEnabled] = useState<boolean>()
  const [error, setError] = useState<string>()
  const [saving, setSaving] = useState(false)
  const busy = useRef(false)

  useEffect(() => {
    if (!isTauri()) return
    let disposed = false
    void nativeCall<boolean>('silent_startup')
      .then((value) => {
        if (!disposed) setEnabled(value)
      })
      .catch((cause) => {
        reportCaughtError('app/src/features/settings/general/silent-startup-switch.tsx', cause)
        if (!disposed) setError(errorText(cause))
      })
    return () => {
      disposed = true
    }
  }, [])

  async function change(value: boolean) {
    if (busy.current) return
    busy.current = true
    setSaving(true)
    setError(undefined)
    try {
      setEnabled(await nativeCall<boolean>('set_silent_startup', { enabled: value }))
    } catch (cause) {
      reportCaughtError('app/src/features/settings/general/silent-startup-switch.tsx', cause)
      setError(errorText(cause))
    } finally {
      busy.current = false
      setSaving(false)
    }
  }

  return (
    <SettingsCard
      searchId="silent-startup"
      title="静默启动"
      description="开机自启时隐藏主窗口，仅在托盘运行；手动启动仍显示主窗口。"
    >
      <div className="flex flex-col items-end gap-2">
        <Switch
          aria-label="静默启动"
          checked={enabled ?? false}
          disabled={enabled === undefined || saving}
          onCheckedChange={(value) => void change(value)}
        />
        {!isTauri() && <p className="text-xs text-muted-foreground">仅桌面应用支持。</p>}
        {error && <ErrorNotice error={error} />}
      </div>
    </SettingsCard>
  )
}
