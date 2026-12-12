import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { openUrl } from '@tauri-apps/plugin-opener'
import { BookOpen } from 'lucide-react'
import { useCallback, useEffect, useRef, useState } from 'react'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Switch } from '@/components/ui/switch'
import { SettingsCard } from '@/features/settings/shell/settings-card'
import { reportCaughtError } from '@/lib/diagnostics'
import { errorText, nativeCall } from '@/lib/player'

type OpenApiConfig = {
  enabled: boolean
  port: number
  lan: boolean
}

type OpenApiStatus = {
  config: OpenApiConfig
  running: boolean
  addresses: string[]
  error: string | null
}

const defaultConfig: OpenApiConfig = {
  enabled: false,
  port: 46321,
  lan: false
}

function httpAddress(address: string) {
  const normalized = address.replace(/\/+$/, '')
  return /^https?:\/\//.test(normalized) ? normalized : `http://${normalized}`
}

export function NetworkServicePage() {
  const [status, setStatus] = useState<OpenApiStatus>()
  const [port, setPort] = useState(String(defaultConfig.port))
  const [lan, setLan] = useState(defaultConfig.lan)
  const [loadingError, setLoadingError] = useState<string>()
  const [saveError, setSaveError] = useState<string>()
  const [actionError, setActionError] = useState<string>()
  const [loading, setLoading] = useState(false)
  const [saving, setSaving] = useState(false)
  const busy = useRef(false)
  const mounted = useRef(true)
  const dirtyRef = useRef(false)

  const acceptStatus = useCallback((value: OpenApiStatus) => {
    setStatus(value)
    if (!dirtyRef.current) {
      setPort(String(value.config.port))
      setLan(value.config.lan)
    }
  }, [])

  const loadStatus = useCallback(async () => {
    if (!isTauri()) {
      setStatus({
        config: defaultConfig,
        running: false,
        addresses: [],
        error: null
      })
      return
    }
    setLoading(true)
    setLoadingError(undefined)
    try {
      const value = await nativeCall<OpenApiStatus>('open_api_status')
      if (mounted.current) acceptStatus(value)
    } catch (cause) {
      reportCaughtError('app/src/features/settings/network-service/network-service-page.tsx', cause)
      if (mounted.current) setLoadingError(errorText(cause))
    } finally {
      if (mounted.current) setLoading(false)
    }
  }, [acceptStatus])

  useEffect(() => {
    mounted.current = true
    void loadStatus()
    let stop: (() => void) | undefined
    if (isTauri())
      void listen<OpenApiStatus>('open-api-status-changed', ({ payload }) => {
        if (mounted.current) acceptStatus(payload)
      })
        .then((unlisten) => {
          if (mounted.current) stop = unlisten
          else unlisten()
        })
        .catch((cause) =>
          reportCaughtError(
            'app/src/features/settings/network-service/network-service-page.tsx',
            cause
          )
        )
    return () => {
      mounted.current = false
      stop?.()
    }
  }, [acceptStatus, loadStatus])

  const portNumber = Number(port)
  const portError =
    !Number.isInteger(portNumber) || portNumber < 1 || portNumber > 65535
      ? '请输入 1–65535 之间的端口号。'
      : undefined
  const dirty = !!status && (portNumber !== status.config.port || lan !== status.config.lan)
  dirtyRef.current = dirty

  async function configure(patch: Partial<OpenApiConfig>) {
    if (!status || busy.current) return
    const usesDraft = patch.port !== undefined
    const config = usesDraft
      ? {
          ...status.config,
          ...patch,
          port: patch.port ?? Number(port),
          lan: patch.lan ?? lan
        }
      : { ...status.config, ...patch }
    if (!Number.isInteger(config.port) || config.port < 1 || config.port > 65535) return
    busy.current = true
    setSaving(true)
    setSaveError(undefined)
    try {
      const value = await nativeCall<OpenApiStatus>('open_api_configure', { config })
      setStatus(value)
      setPort(String(value.config.port))
      setLan(value.config.lan)
    } catch (cause) {
      reportCaughtError('app/src/features/settings/network-service/network-service-page.tsx', cause)
      setSaveError(errorText(cause))
    } finally {
      busy.current = false
      setSaving(false)
    }
  }

  async function openDocs() {
    const address = status?.addresses[0]
    if (!address) return
    const url = `${httpAddress(address)}/v1/docs`
    setActionError(undefined)
    try {
      if (isTauri()) await openUrl(url)
      else window.open(url, '_blank', 'noopener,noreferrer')
    } catch (cause) {
      reportCaughtError('app/src/features/settings/network-service/network-service-page.tsx', cause)
      setActionError(errorText(cause))
    }
  }

  return (
    <div className="flex flex-col gap-8">
      <div>
        <h2 className="text-xl font-bold">网络与服务</h2>
        <p className="mt-2 text-sm text-muted-foreground">
          无需身份验证，允许连接的应用可读取信息并控制播放。
        </p>
      </div>
      {(status?.error || loadingError) && (
        <div className="flex flex-col gap-3">
          {status?.error && <ErrorNotice error={status.error} />}
          {loadingError && (
            <div className="flex flex-wrap items-center justify-between gap-3">
              <ErrorNotice error={loadingError} />
              <Button
                variant="outline"
                size="sm"
                disabled={loading}
                onClick={() => void loadStatus()}
              >
                重试
              </Button>
            </div>
          )}
        </div>
      )}
      <section aria-labelledby="network-service-heading" className="flex flex-col gap-8">
        <h3 id="network-service-heading" className="text-base font-semibold">
          开放 API
        </h3>
        <SettingsCard
          searchId="open-api-enabled"
          title="启用开放 API"
          description="启动本机 HTTP 与 WebSocket 服务。"
        >
          <Switch
            aria-label="启用开放 API"
            checked={status?.config.enabled ?? false}
            disabled={!status || saving}
            onCheckedChange={(value) => void configure({ enabled: value })}
          />
        </SettingsCard>
        <SettingsCard
          searchId="open-api-docs"
          title="协议文档"
          description="在浏览器中查看接口说明。"
        >
          <div className="flex flex-col items-end gap-2">
            <Button
              variant="outline"
              size="sm"
              disabled={!status?.running || !status.addresses.length}
              onClick={() => void openDocs()}
            >
              <BookOpen aria-hidden="true" />
              打开文档
            </Button>
            {actionError && <ErrorNotice error={actionError} />}
          </div>
        </SettingsCard>
        <SettingsCard searchId="open-api-port" title="监听端口" description="服务监听的本机端口。">
          <div className="flex w-full flex-col gap-2 lg:w-auto">
            <div className="flex flex-wrap items-center gap-3">
              <label htmlFor="open-api-port" className="text-xs font-medium">
                端口
              </label>
              <Input
                id="open-api-port"
                type="number"
                className="w-24"
                min={1}
                max={65535}
                step={1}
                value={port}
                disabled={!status || saving}
                aria-invalid={!!portError}
                aria-describedby={portError ? 'open-api-port-error' : undefined}
                onChange={(event) => setPort(event.currentTarget.value)}
              />
              <Button
                size="sm"
                disabled={!status || saving || !!portError || !dirty}
                onClick={() => void configure({ port: portNumber, lan })}
              >
                {saving ? '保存中…' : '应用更改'}
              </Button>
            </div>
            {portError && (
              <p id="open-api-port-error" className="text-xs text-destructive">
                {portError}
              </p>
            )}
            {saveError && <ErrorNotice error={saveError} />}
          </div>
        </SettingsCard>
        <SettingsCard
          searchId="open-api-lan"
          title="允许局域网访问"
          description="同一网络中的设备也能连接。"
        >
          <Switch
            aria-label="允许局域网访问"
            checked={status?.config.lan ?? lan}
            disabled={!status || saving}
            onCheckedChange={(value) => void configure({ lan: value })}
          />
        </SettingsCard>
      </section>
    </div>
  )
}
