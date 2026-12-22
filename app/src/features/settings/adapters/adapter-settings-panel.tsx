import { useCallback, useEffect, useRef, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { RotateCw } from 'lucide-react'
import { ErrorNotice } from '@/components/error-notice'
import { TextSkeleton } from '@/components/music/loading'
import { Button } from '@/components/ui/button'
import { ConfigurationField } from '@/features/settings/plugins/configuration-field'
import type { AdapterSettingsDefinition } from '@/features/music/types'
import { errorText, nativeCall } from '@/lib/player'
import { reportCaughtError } from '@/lib/diagnostics'

interface PreferenceSnapshot {
  values: Record<string, unknown>
  revision: number
  diagnostics: Record<string, string>
  pendingReload: boolean
}

export function AdapterSettingsPanel({
  source,
  definition
}: {
  source: string
  definition: AdapterSettingsDefinition
}) {
  const [snapshot, setSnapshot] = useState<PreferenceSnapshot>()
  const [error, setError] = useState<string>()
  const [busy, setBusy] = useState(false)
  const [resetEpoch, setResetEpoch] = useState(0)
  const current = useRef<PreferenceSnapshot | undefined>(undefined)
  const mounted = useRef(true)
  const tail = useRef(Promise.resolve())
  const accept = useCallback((next: PreferenceSnapshot) => {
    if (current.current && next.revision < current.current.revision) return
    current.current = next
    setSnapshot(next)
  }, [])
  const load = useCallback(async () => {
    setBusy(true)
    try {
      const next = await nativeCall<PreferenceSnapshot>('adapter_preferences_snapshot', { source })
      if (mounted.current) {
        accept(next)
        setError(undefined)
      }
    } catch (cause) {
      reportCaughtError('app/src/features/settings/adapters/adapter-settings-panel.tsx', cause)
      if (mounted.current) setError(errorText(cause))
    } finally {
      if (mounted.current) setBusy(false)
    }
  }, [accept, source])
  useEffect(() => {
    mounted.current = true
    if (isTauri()) void load()
    else setError('请在桌面应用中管理适配器设置。')
    return () => {
      mounted.current = false
    }
  }, [load])
  function change(args: { patch?: Record<string, unknown>; reset?: string[] }) {
    const work = tail.current
      .catch(() => {})
      .then(async () => {
        if (!mounted.current) return
        setBusy(true)
        try {
          const next = await nativeCall<PreferenceSnapshot>('adapter_preferences_change', {
            source,
            revision: current.current?.revision,
            ...args
          })
          if (mounted.current) {
            accept(next)
            setError(undefined)
          }
        } catch (cause) {
          reportCaughtError('app/src/features/settings/adapters/adapter-settings-panel.tsx', cause)
          if (mounted.current) setError(errorText(cause))
          throw cause
        } finally {
          if (mounted.current) setBusy(false)
        }
      })
    tail.current = work
    return work
  }
  const groups = [...new Set(definition.fields.map((field) => field.group ?? ''))]
  return (
    <section
      aria-label="适配器设置"
      className="mt-4 rounded-xl border border-border bg-muted/20 p-4"
    >
      <div className="mb-3 flex items-center justify-between gap-3">
        <div>
          <h3 className="text-sm font-semibold">适配器设置</h3>
          <p className="mt-1 text-xs text-muted-foreground">修改后自动保存，仅包含非敏感偏好。</p>
        </div>
        <Button
          variant="outline"
          size="sm"
          disabled={busy || !snapshot}
          onClick={() => {
            void change({ reset: definition.fields.map((field) => field.key) })
              .then(() => setResetEpoch((value) => value + 1))
              .catch(() => {})
          }}
        >
          全部恢复默认
        </Button>
      </div>
      {error && <ErrorNotice error={error} />}
      {!snapshot && !error && <TextSkeleton />}
      {snapshot &&
        groups.map((group) => (
          <div key={group} className="overflow-hidden rounded-lg border border-border bg-card">
            {group && (
              <h4 className="border-b border-border px-4 py-2.5 text-xs font-semibold">{group}</h4>
            )}
            {definition.fields
              .filter((field) => (field.group ?? '') === group)
              .map((field) => (
                <ConfigurationField
                  key={`${resetEpoch}:${field.key}`}
                  field={field}
                  value={snapshot.values[field.key]}
                  diagnostic={snapshot.diagnostics[field.key]}
                  disabled={busy}
                  save={(key, value) => change({ patch: { [key]: value } }).then(() => {})}
                  reset={(key) => change({ reset: [key] }).then(() => {})}
                />
              ))}
          </div>
        ))}
      {snapshot?.pendingReload && (
        <div className="mt-3 flex items-center justify-between gap-3 rounded-lg bg-muted px-3 py-2 text-xs">
          <span>配置已保存，重新加载适配器后生效。</span>
          <Button variant="outline" size="sm" onClick={() => void load()}>
            <RotateCw aria-hidden="true" />
            刷新
          </Button>
        </div>
      )}
    </section>
  )
}
