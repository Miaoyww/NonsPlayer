import { useCallback, useEffect, useRef, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { ArrowLeft, RotateCw } from 'lucide-react'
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

export function AdapterSettingsPage({
  source,
  name,
  back,
  definition,
  embedded = false
}: {
  source: string
  name: string
  back?: () => void
  definition: AdapterSettingsDefinition
  embedded?: boolean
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
      reportCaughtError('app/src/features/settings/adapters/adapter-settings-page.tsx', cause)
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
          reportCaughtError('app/src/features/settings/adapters/adapter-settings-page.tsx', cause)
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
    <div className={embedded ? 'space-y-5' : 'space-y-6'} aria-label={`${name}设置`}>
      {!embedded && (
        <div>
          {back && (
            <Button variant="ghost" size="sm" className="-ml-3 mb-4" disabled={busy} onClick={back}>
              <ArrowLeft aria-hidden="true" />
              返回适配器列表
            </Button>
          )}
          <h2 className="text-xl font-bold">{name} · 设置</h2>
          <p className="mt-2 text-sm text-muted-foreground">修改后自动保存，仅包含非敏感偏好。</p>
        </div>
      )}
      {error && <ErrorNotice error={error} />}
      {!snapshot && !error && <TextSkeleton />}
      {snapshot && (
        <div className="space-y-5">
          <div className="flex items-center justify-between gap-3">
            <div>
              <h3 className="text-sm font-semibold">适配器设置</h3>
              {embedded && (
                <p className="mt-1 text-xs text-muted-foreground">
                  修改后自动保存，仅包含非敏感偏好。
                </p>
              )}
            </div>
            <Button
              variant="outline"
              size="sm"
              disabled={busy}
              onClick={() => {
                void change({ reset: definition.fields.map((field) => field.key) })
                  .then(() => setResetEpoch((value) => value + 1))
                  .catch(() => {})
              }}
            >
              全部恢复默认
            </Button>
          </div>
          {groups.map((group) => (
            <div key={group} className="rounded-xl border border-border px-5">
              {group && (
                <h3 className="border-b border-border py-4 text-sm font-semibold">{group}</h3>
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
        </div>
      )}
      {snapshot?.pendingReload && (
        <div className="flex items-center justify-between gap-3 rounded-xl border border-border bg-muted/30 p-4 text-sm">
          <span>配置已保存，重新加载适配器后生效。</span>
          <Button variant="outline" size="sm" onClick={() => void load()}>
            <RotateCw aria-hidden="true" />
            刷新
          </Button>
        </div>
      )}
    </div>
  )
}
