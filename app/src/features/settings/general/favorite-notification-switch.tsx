import { isTauri } from '@tauri-apps/api/core'
import { useEffect, useRef, useState } from 'react'
import { ErrorNotice } from '@/components/error-notice'
import { Switch } from '@/components/ui/switch'
import { reportCaughtError } from '@/lib/diagnostics'
import { errorText, nativeCall } from '@/lib/player'
import { SettingsCard } from '../shell/settings-card'

export function FavoriteNotificationSwitch() {
  const [enabled, setEnabled] = useState<boolean>()
  const [error, setError] = useState<string>()
  const [saving, setSaving] = useState(false)
  const busy = useRef(false)

  useEffect(() => {
    if (!isTauri()) return
    let disposed = false
    void nativeCall<boolean>('favorite_notifications_enabled')
      .then((value) => {
        if (!disposed) setEnabled(value)
      })
      .catch((cause) => {
        reportCaughtError(
          'app/src/features/settings/general/favorite-notification-switch.tsx',
          cause
        )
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
      setEnabled(
        await nativeCall<boolean>('set_favorite_notifications_enabled', { enabled: value })
      )
    } catch (cause) {
      reportCaughtError('app/src/features/settings/general/favorite-notification-switch.tsx', cause)
      setError(errorText(cause))
    } finally {
      busy.current = false
      setSaving(false)
    }
  }

  return (
    <SettingsCard
      searchId="favorite-notification"
      title="收藏通知"
      description="默认开启。收藏或取消收藏歌曲时显示系统通知，包含歌曲、歌手与封面；安装版点击通知可打开应用。"
    >
      <div className="flex flex-col items-end gap-2">
        <Switch
          aria-label="收藏通知"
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
