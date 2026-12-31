import { reportCaughtError } from '@/lib/diagnostics'
import { ErrorNotice } from '@/components/error-notice'
import { hasPersonalPages } from '@/features/music/source-capabilities'
import { TextSkeleton } from '@/components/music/loading'
import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { Check, LogOut, PowerOff, QrCode, RefreshCw, Settings2, UserPlus, X } from 'lucide-react'
import { MusicPage, MusicPageHeader } from '@/components/music/music-page'
import { ActionButton } from '@/components/music/action-button'
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Spinner } from '@/components/ui/spinner'
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue
} from '@/components/ui/select'
import { musicClient } from '@/features/music/client'
import type { ConnectionPresentation } from '@/features/music/types'
import { sourcePreferences } from '@/features/music/source-preferences'
import { useMusicSources } from '@/features/music/use-music-sources'
import { AdapterSettingsPage } from '@/features/settings/adapters/adapter-settings-page'
import { useMusicNavigation } from '@/features/workspace/music-navigation'
import { errorText } from '@/lib/player'
import { cn } from '@/lib/utils'
import { AccountAvatar } from './account-avatar'
import { ListeningHistorySection } from './listening-history-section'
import { NonsAccountSection } from './nons-account-section'
import { useAccountAdapters, type AccountAdapter } from './use-account-adapters'

const noLoginMethods: { id: string; label: string }[] = []
type LoginForm = Extract<ConnectionPresentation, { type: 'form' }>['data']
const sourceQueues = new Map<string, Promise<unknown>>()

// Serialize cancelLogin and begin calls per source across remounts and retries.
function runForSource<T>(source: string, task: () => Promise<T>): Promise<T> {
  const previous = sourceQueues.get(source)
  const next = previous ? previous.then(task, task) : task()
  sourceQueues.set(source, next)
  void next.then(
    () => {
      if (sourceQueues.get(source) === next) sourceQueues.delete(source)
    },
    () => {
      if (sourceQueues.get(source) === next) sourceQueues.delete(source)
    }
  )
  return next
}

function cancelLoginQueued(source: string, key: string): Promise<void> {
  return runForSource(source, () =>
    musicClient.cancelLogin(source, key).catch((cause) => {
      reportCaughtError('app/src/features/account/account-login-page.tsx', cause)
    })
  )
}

const isStaleContext = (cause: unknown): boolean =>
  Boolean(
    cause &&
    typeof cause === 'object' &&
    'code' in cause &&
    (cause as { code?: unknown }).code === 'staleContext'
  )

const MAX_AUTO_RETRY_MS = 10_000
const MAX_AUTO_RETRIES = 2

const retryAfterMs = (cause: unknown): number | undefined => {
  if (!cause || typeof cause !== 'object') return undefined
  const error = cause as { code?: unknown; retryAfterMs?: unknown }
  if (error.code !== 'rateLimited') return undefined
  if (
    typeof error.retryAfterMs !== 'number' ||
    !Number.isFinite(error.retryAfterMs) ||
    error.retryAfterMs <= 0
  )
    return undefined
  return Math.ceil(error.retryAfterMs)
}

export function AdapterLoginCard({
  adapter,
  onChanged,
  embedded = false,
  headerActions
}: {
  adapter: AccountAdapter
  onChanged: () => void
  embedded?: boolean
  headerActions?: ReactNode
}) {
  const { source, displayName } = adapter.descriptor
  const connectionMethods = adapter.connectionMethods ?? noLoginMethods
  const useConnectionApi = connectionMethods.length > 0
  const methods = useConnectionApi
    ? connectionMethods
    : (adapter.descriptor.loginMethods ?? noLoginMethods)
  const personalPages = hasPersonalPages(adapter.descriptor)
  const [method, setMethod] = useState(methods[0]?.id)
  const methodLabel = methods.find((item) => item.id === method)?.label ?? displayName
  const [qr, setQr] = useState<{ key: string; image: string }>()
  const [form, setForm] = useState<LoginForm>()
  const [formValues, setFormValues] = useState<Record<string, string>>({})
  const [message, setMessage] = useState('')
  const [busy, setBusy] = useState(false)
  const needsLogin = !adapter.current || !!adapter.accountExpired
  const initialLogin = useRef(needsLogin)
  const previousAccount = useRef(adapter.current?.reference.id)
  const generation = useRef(0)
  const intent = useRef<number | undefined>(undefined)
  const acceptForm = useCallback((next: LoginForm) => {
    setForm(next)
    setQr(undefined)
    setFormValues((previous) =>
      Object.fromEntries(
        next.fields.map((field) => [
          field.id,
          previous[field.id] || (field.kind === 'select' ? (field.options[0]?.value ?? '') : '')
        ])
      )
    )
  }, [])
  const challenge = useRef<string | undefined>(undefined)
  const retryTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined)
  const generateRef = useRef<(retryAttempt?: number) => Promise<void>>(async () => {})
  const onChangedRef = useRef(onChanged)
  onChangedRef.current = onChanged
  const clearRetryTimer = useCallback(() => {
    if (retryTimer.current !== undefined) {
      clearTimeout(retryTimer.current)
      retryTimer.current = undefined
    }
  }, [])
  const cancel = useCallback(() => {
    clearRetryTimer()
    const key = challenge.current
    challenge.current = undefined
    if (key) void cancelLoginQueued(source, key)
  }, [source, clearRetryTimer])
  const generate = useCallback(
    async (retryAttempt = 0) => {
      const serial = ++generation.current
      cancel()
      setBusy(true)
      setQr(undefined)
      setForm(undefined)
      setMessage(useConnectionApi ? '正在准备连接…' : '正在生成二维码…')
      await runForSource(source, async () => {
        if (serial !== generation.current) return
        try {
          const nextIntent = personalPages ? await sourcePreferences.beginIntent() : undefined
          if (serial !== generation.current) return
          intent.current = nextIntent
          const result = useConnectionApi
            ? await musicClient.connection(source, { operation: 'begin', method })
            : await musicClient.account(source, { operation: 'beginLogin', method })
          if (result.type !== 'challenge' && result.type !== 'form')
            throw new Error('此来源暂未提供可展示的登录方式。')
          if (serial === generation.current) {
            challenge.current = result.data.key
            if (result.type === 'challenge') setQr(result.data)
            else acceptForm(result.data)
            setMessage(result.type === 'form' ? '' : `使用${methodLabel}，并确认登录。`)
          } else {
            await musicClient.cancelLogin(source, result.data.key).catch((cause) => {
              reportCaughtError('app/src/features/account/account-login-page.tsx', cause)
            })
          }
        } catch (cause) {
          reportCaughtError('app/src/features/account/account-login-page.tsx', cause)

          if (serial !== generation.current) return
          const waitMs = retryAfterMs(cause)
          if (
            waitMs !== undefined &&
            waitMs <= MAX_AUTO_RETRY_MS &&
            retryAttempt < MAX_AUTO_RETRIES
          ) {
            clearRetryTimer()
            let remaining = waitMs + 50
            const updateMessage = () => {
              const seconds = Math.max(1, Math.ceil(remaining / 1000))
              setMessage(`操作过于频繁，${seconds} 秒后自动重试…`)
            }
            const tick = () => {
              if (serial !== generation.current) {
                retryTimer.current = undefined
                return
              }
              const step = remaining > 1000 ? remaining % 1000 || 1000 : remaining
              retryTimer.current = setTimeout(() => {
                retryTimer.current = undefined
                if (serial !== generation.current) return
                remaining -= step
                if (remaining <= 0) {
                  void generateRef.current(retryAttempt + 1)
                  return
                }
                updateMessage()
                tick()
              }, step)
            }
            updateMessage()
            tick()
            return
          }
          setMessage(errorText(cause))
        } finally {
          if (serial === generation.current) setBusy(false)
        }
      })
    },
    [
      source,
      method,
      methodLabel,
      personalPages,
      cancel,
      clearRetryTimer,
      acceptForm,
      useConnectionApi
    ]
  )
  generateRef.current = generate

  useEffect(() => {
    if (adapter.enabled && isTauri() && initialLogin.current) void generate()
    return () => {
      generation.current++
      cancel()
    }
  }, [adapter.enabled, generate, cancel])

  useEffect(() => {
    if (!qr || !adapter.enabled) return
    let disposed = false
    const serial = generation.current
    let timer: ReturnType<typeof setTimeout>
    const poll = async () => {
      try {
        const result = useConnectionApi
          ? await musicClient.connection(source, { operation: 'poll', key: qr.key })
          : await musicClient.account(source, { operation: 'pollLogin', key: qr.key })
        if (disposed || serial !== generation.current) return
        if (result.type !== 'progress') throw new Error('登录状态响应无效。')
        setMessage(result.data.message)
        if (result.data.code === 803) {
          try {
            if (personalPages) await sourcePreferences.use(source, intent.current!)
          } catch (cause) {
            reportCaughtError('app/src/features/account/account-login-page.tsx', cause)

            if (!disposed && serial === generation.current)
              setMessage(`登录成功，切换来源失败：${errorText(cause)}`)
          }
          if (disposed || serial !== generation.current) return
          challenge.current = undefined
          setQr(undefined)
          onChangedRef.current()
          return
        }
        if (result.data.code === 800) {
          setQr(undefined)
          return
        }
      } catch (cause) {
        reportCaughtError('app/src/features/account/account-login-page.tsx', cause)

        if (!disposed && serial === generation.current) {
          setMessage(errorText(cause))
          setQr(undefined)
        }
        return
      }
      if (!disposed && serial === generation.current) timer = setTimeout(() => void poll(), 4000)
    }
    timer = setTimeout(() => void poll(), 4000)
    return () => {
      disposed = true
      clearTimeout(timer)
    }
  }, [qr, adapter.enabled, personalPages, source, useConnectionApi])

  const submit = useCallback(async () => {
    if (!form || busy) return
    const missing = form.fields.find((field) => field.required && !formValues[field.id]?.trim())
    if (missing) {
      setMessage(`请填写${missing.label}。`)
      return
    }
    const serial = generation.current
    setBusy(true)
    setMessage('')
    try {
      const result = await musicClient.connection(source, {
        operation: 'submit',
        key: form.key,
        values: formValues
      })
      if (serial !== generation.current) return
      if (result.type === 'form') {
        challenge.current = result.data.key
        acceptForm(result.data)
        setMessage(result.data.description)
        return
      }
      if (result.type === 'challenge') {
        challenge.current = result.data.key
        setForm(undefined)
        setQr(result.data)
        setMessage('请完成二维码确认。')
        return
      }
      if (result.type !== 'progress') throw new Error('登录状态响应无效。')
      setMessage(result.data.message)
      if (result.data.code !== 803) return
      try {
        if (hasPersonalPages(adapter.descriptor))
          await sourcePreferences.use(source, intent.current!)
      } catch (cause) {
        reportCaughtError('app/src/features/account/account-login-page.tsx', cause)
        setMessage(`登录成功，切换来源失败：${errorText(cause)}`)
      }
      if (serial !== generation.current) return
      challenge.current = undefined
      setForm(undefined)
      onChanged()
    } catch (cause) {
      reportCaughtError('app/src/features/account/account-login-page.tsx', cause)
      if (serial !== generation.current) return
      if (isStaleContext(cause)) {
        cancel()
        try {
          const restartedOutcome = await runForSource(source, async () => {
            if (serial !== generation.current) return undefined
            const nextIntent = hasPersonalPages(adapter.descriptor)
              ? await sourcePreferences.beginIntent()
              : undefined
            if (serial !== generation.current) return undefined
            intent.current = nextIntent
            const restarted = await musicClient.connection(source, { operation: 'begin', method })
            if (serial !== generation.current) {
              if (restarted.type === 'challenge' || restarted.type === 'form') {
                await musicClient.cancelLogin(source, restarted.data.key).catch((cancelCause) => {
                  reportCaughtError('app/src/features/account/account-login-page.tsx', cancelCause)
                })
              }
              return undefined
            }
            return restarted
          })
          if (!restartedOutcome) return
          if (restartedOutcome.type === 'form') {
            challenge.current = restartedOutcome.data.key
            acceptForm(restartedOutcome.data)
            setMessage('连接会话已过期，已重新准备连接，请重试。')
            return
          }
          if (restartedOutcome.type === 'challenge') {
            challenge.current = restartedOutcome.data.key
            setForm(undefined)
            setQr(restartedOutcome.data)
            setMessage('连接会话已过期，请重新扫码确认。')
            return
          }
        } catch (restartCause) {
          reportCaughtError('app/src/features/account/account-login-page.tsx', restartCause)
          if (serial === generation.current) setMessage(errorText(restartCause))
          return
        }
      }
      setMessage(errorText(cause))
    } finally {
      if (serial === generation.current) setBusy(false)
    }
  }, [form, formValues, busy, source, method, adapter.descriptor, onChanged, acceptForm, cancel])

  // An account change from the host ends any in-progress login state.
  useEffect(() => {
    if (adapter.current?.reference.id === previousAccount.current) return
    previousAccount.current = adapter.current?.reference.id
    if (challenge.current) return
    clearRetryTimer()
    generation.current++
    setQr(undefined)
    setForm(undefined)
    setBusy(false)
    setMessage('')
  }, [adapter.current?.reference.id, clearRetryTimer])

  const body = !adapter.enabled ? (
    <div className="flex flex-1 flex-col">
      <div className="my-auto w-full py-6">
        <div className="flex items-start gap-3 rounded-2xl border border-dashed border-border bg-muted/30 p-4 text-sm leading-relaxed text-muted-foreground">
          <PowerOff aria-hidden="true" className="mt-0.5 size-4 shrink-0" />
          <p>此适配器已停用。请在适配器设置中启用后登录，保存的账号仍会保留。</p>
        </div>
      </div>
    </div>
  ) : !needsLogin ? (
    adapter.settings ? (
      <div className="flex flex-1 flex-col py-2">
        <AdapterSettingsPage
          source={source}
          name={displayName}
          definition={adapter.settings}
          embedded
        />
        {message && <ErrorNotice error={message} />}
      </div>
    ) : (
      <div className="flex flex-1 flex-col">
        <div className="my-auto flex flex-col items-center gap-3 py-6 text-center">
          <p className="text-sm text-muted-foreground">当前平台已登录</p>
          {message && <ErrorNotice error={message} />}
        </div>
      </div>
    )
  ) : (
    <div className="flex flex-1 flex-col">
      <div className="my-auto flex flex-col items-center gap-3 py-4 text-center">
        {adapter.accountExpired && (
          <p className="text-sm text-destructive">登录已失效，请重新登录。</p>
        )}
        {methods.length > 1 && (
          <div
            role="group"
            aria-label="登录方式"
            className="inline-flex items-center gap-0.5 rounded-full bg-muted/70 p-1"
          >
            {methods.map((item) => (
              <ActionButton
                key={item.id}
                variant="ghost"
                size="sm"
                aria-pressed={method === item.id}
                disabled={busy || !isTauri()}
                className={`rounded-full px-4 text-xs ${
                  method === item.id
                    ? 'bg-card text-foreground shadow-xs hover:bg-card'
                    : 'text-muted-foreground hover:text-foreground'
                }`}
                onClick={() => {
                  if (method === item.id) return
                  generation.current++
                  cancel()
                  setQr(undefined)
                  setForm(undefined)
                  setMessage('')
                  setMethod(item.id)
                }}
              >
                {item.label}
              </ActionButton>
            ))}
          </div>
        )}
        {form ? (
          <form
            className="w-full max-w-sm space-y-4 text-left"
            onSubmit={(event) => {
              event.preventDefault()
              void submit()
            }}
          >
            <div className="text-center">
              <h3 className="text-base font-semibold">{form.title}</h3>
              {form.description && (
                <p className="mt-1 text-sm text-muted-foreground">{form.description}</p>
              )}
            </div>
            {form.fields.map((field) => (
              <label key={field.id} className="block space-y-1.5 text-sm">
                <span>
                  {field.label}
                  {field.required && <span aria-hidden="true"> *</span>}
                </span>
                {field.kind === 'select' ? (
                  <Select
                    items={field.options}
                    value={formValues[field.id] ?? ''}
                    disabled={busy}
                    onValueChange={(value) => {
                      if (value === null) return
                      setFormValues((current) => ({
                        ...current,
                        [field.id]: String(value)
                      }))
                    }}
                  >
                    <SelectTrigger className="w-full" aria-label={field.label}>
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      {field.options.map((option) => (
                        <SelectItem key={option.value} value={option.value}>
                          {option.label}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                ) : (
                  <Input
                    type={
                      field.kind === 'password' ? 'password' : field.kind === 'url' ? 'url' : 'text'
                    }
                    value={formValues[field.id] ?? ''}
                    placeholder={field.placeholder}
                    autoComplete={
                      field.kind === 'password'
                        ? 'current-password'
                        : field.kind === 'url'
                          ? 'url'
                          : 'off'
                    }
                    disabled={busy}
                    required={field.required}
                    onChange={(event) =>
                      setFormValues((current) => ({
                        ...current,
                        [field.id]: event.target.value
                      }))
                    }
                  />
                )}
              </label>
            ))}
            <ActionButton
              type="submit"
              variant="outline"
              className="w-full"
              disabled={busy || !isTauri()}
            >
              {form.submitLabel}
            </ActionButton>
          </form>
        ) : qr || !useConnectionApi ? (
          <div className="flex size-48 items-center justify-center rounded-3xl border border-border/70 bg-background p-2.5 shadow-sm">
            {qr ? (
              <img
                src={qr.image}
                width={160}
                height={160}
                alt={`${displayName}登录二维码`}
                className="size-40 rounded-xl bg-white object-contain"
              />
            ) : (
              <QrCode className="size-12 text-muted-foreground/40" aria-hidden="true" />
            )}
          </div>
        ) : busy ? (
          <Spinner role={undefined} aria-hidden="true" className="size-6 text-muted-foreground" />
        ) : null}
        <p role="status" className="max-w-xs text-sm leading-relaxed text-muted-foreground">
          {!isTauri()
            ? '请在桌面应用中登录。'
            : message ||
              (form
                ? '填写连接信息后继续。'
                : useConnectionApi
                  ? '准备连接后继续。'
                  : '生成二维码后扫码登录。')}
        </p>
      </div>
    </div>
  )

  return (
    <section
      aria-label={`${displayName}账号登录`}
      className={cn(
        'flex flex-1 flex-col text-card-foreground',
        !embedded && 'rounded-2xl border border-border bg-card p-5 shadow-sm'
      )}
    >
      <header className="flex items-center justify-between gap-4">
        <div className="min-w-0">
          <p className="text-sm text-muted-foreground">账号登录</p>
          <h2 className="mt-1 truncate text-lg font-semibold">{displayName}</h2>
        </div>
        {(headerActions || (adapter.enabled && (needsLogin || adapter.current))) && (
          <div className="flex shrink-0 items-center gap-1">
            {adapter.enabled && needsLogin && (
              <ActionButton
                variant="ghost"
                size="icon-sm"
                className="shrink-0 rounded-full"
                aria-label={qr || form ? '重新开始登录' : '开始登录'}
                title={qr || form ? '重新开始登录' : '开始登录'}
                disabled={busy || !isTauri()}
                onClick={() => void generate()}
              >
                <RefreshCw
                  aria-hidden="true"
                  className={busy ? 'animate-spin motion-reduce:animate-none' : undefined}
                />
              </ActionButton>
            )}
            {adapter.enabled && adapter.current && (
              <ActionButton
                variant="ghost"
                size="icon-sm"
                className="shrink-0 rounded-full"
                aria-label="退出账号"
                title="退出账号"
                disabled={busy}
                onClick={() => {
                  if (busy) return
                  setBusy(true)
                  void musicClient
                    .account(source, { operation: 'logout' })
                    .then((result) => {
                      if (result.type !== 'logout' || !result.data.localCleared)
                        throw new Error('退出当前账号失败，请重试。')
                      onChanged()
                    })
                    .catch((cause) => {
                      reportCaughtError('app/src/features/account/account-login-page.tsx', cause)
                      return setMessage(errorText(cause))
                    })
                    .finally(() => setBusy(false))
                }}
              >
                <LogOut aria-hidden="true" />
              </ActionButton>
            )}
            {headerActions}
          </div>
        )}
      </header>
      {body}
    </section>
  )
}

function AdapterSourceCard({
  adapter,
  personal,
  isCurrent,
  highlighted,
  switching,
  loggingOut,
  logoutError,
  onUseSource,
  onLogout,
  onLogin,
  onSettings
}: {
  adapter: AccountAdapter
  personal: boolean
  isCurrent: boolean
  highlighted: boolean
  switching: boolean
  loggingOut: boolean
  logoutError?: string
  onUseSource: () => void
  onLogout: () => void
  onLogin: () => void
  onSettings: () => void
}) {
  const { displayName } = adapter.descriptor
  const needsLogin = !adapter.current || !!adapter.accountExpired
  const hasSettings = !!adapter.settings
  const statusText = !adapter.enabled
    ? '已停用'
    : adapter.accountExpired
      ? '登录已失效'
      : adapter.current
        ? adapter.current.displayName
        : '未登录'
  const loginLabel = personal ? '登录' : '连接'

  return (
    <article
      aria-label={displayName}
      className={cn(
        'flex flex-col gap-3 rounded-2xl border bg-card p-4 text-card-foreground shadow-sm transition-colors',
        highlighted || isCurrent ? 'border-primary/60' : 'border-border'
      )}
    >
      <div className="flex flex-wrap items-center gap-3">
        <AccountAvatar avatar={adapter.current?.avatar} className="size-10" />
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <h3 className="truncate text-sm font-semibold">{displayName}</h3>
            {isCurrent && (
              <span className="inline-flex items-center gap-1 rounded-full bg-primary/10 px-2 py-0.5 text-xs font-medium text-primary">
                <Check className="size-3" aria-hidden="true" />
                当前来源
              </span>
            )}
          </div>
          <p
            className={cn(
              'mt-0.5 truncate text-xs',
              adapter.accountExpired ? 'text-destructive' : 'text-muted-foreground'
            )}
          >
            {statusText}
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {personal && adapter.enabled && !isCurrent && (
            <ActionButton variant="outline" size="sm" disabled={switching} onClick={onUseSource}>
              设为当前来源
            </ActionButton>
          )}
          {!needsLogin && hasSettings && (
            <ActionButton variant="outline" size="sm" onClick={onSettings}>
              <Settings2 className="size-3.5" aria-hidden="true" />
              设置
            </ActionButton>
          )}
          {needsLogin ? (
            <ActionButton variant="default" size="sm" onClick={onLogin}>
              <UserPlus className="size-3.5" aria-hidden="true" />
              {loginLabel}
            </ActionButton>
          ) : (
            <ActionButton
              variant="outline"
              size="sm"
              disabled={!adapter.enabled || loggingOut}
              onClick={onLogout}
            >
              <LogOut className="size-3.5" aria-hidden="true" />
              登出
            </ActionButton>
          )}
        </div>
      </div>
      {logoutError && <ErrorNotice error={logoutError} />}
    </article>
  )
}

export default function AccountLoginPage() {
  const { page, navigate } = useMusicNavigation()
  const { adapters: allAdapters, loading, error, refresh } = useAccountAdapters()
  const { preferences, error: sourceError, refresh: refreshSources } = useMusicSources()
  const currentSource = preferences?.current
  const highlightSource = page.view === 'accounts' ? page.query : ''
  const [dialogSource, setDialogSource] = useState<string | null>(null)
  const [switchingSource, setSwitchingSource] = useState<string | null>(null)
  const [switchError, setSwitchError] = useState('')
  const [loggingOutSource, setLoggingOutSource] = useState<string | null>(null)
  const [logoutErrors, setLogoutErrors] = useState<Record<string, string>>({})

  const adapters = allAdapters.filter(
    (item) => item.descriptor.capabilities.includes('account') || !!item.connectionMethods?.length
  )
  const personalAdapters = adapters.filter((item) => hasPersonalPages(item.descriptor))
  const connectionAdapters = adapters.filter((item) => !hasPersonalPages(item.descriptor))
  const dialogAdapter = dialogSource
    ? adapters.find((item) => item.descriptor.source === dialogSource)
    : undefined

  const onChanged = useCallback(() => {
    void refresh()
    void refreshSources()
  }, [refresh, refreshSources])

  const useSource = useCallback(
    async (source: string) => {
      if (switchingSource) return
      setSwitchingSource(source)
      setSwitchError('')
      try {
        const intent = await sourcePreferences.beginIntent()
        await sourcePreferences.use(source, intent)
        onChanged()
      } catch (cause) {
        reportCaughtError('app/src/features/account/account-login-page.tsx', cause)
        setSwitchError(`切换来源失败：${errorText(cause)}`)
      } finally {
        setSwitchingSource(null)
      }
    },
    [switchingSource, onChanged]
  )

  const logoutSource = useCallback(
    async (source: string) => {
      if (loggingOutSource) return
      setLoggingOutSource(source)
      setLogoutErrors((previous) => {
        if (!(source in previous)) return previous
        const next = { ...previous }
        delete next[source]
        return next
      })
      try {
        const result = await musicClient.account(source, { operation: 'logout' })
        if (result.type !== 'logout' || !result.data.localCleared)
          throw new Error('退出当前账号失败，请重试。')
        onChanged()
      } catch (cause) {
        reportCaughtError('app/src/features/account/account-login-page.tsx', cause)
        setLogoutErrors((previous) => ({ ...previous, [source]: errorText(cause) }))
      } finally {
        setLoggingOutSource(null)
      }
    },
    [loggingOutSource, onChanged]
  )

  return (
    <MusicPage aria-label="账号" className="account-login-page">
      <MusicPageHeader title="账号">
        <p>管理 Nons 账号、音乐来源与听歌记录。</p>
      </MusicPageHeader>

      <div className="mt-6 flex flex-col gap-8">
        <NonsAccountSection />

        <section aria-label="音乐来源" className="flex flex-col gap-4">
          <div className="flex flex-wrap items-baseline justify-between gap-2">
            <h2 className="text-lg font-semibold">音乐来源</h2>
            <p className="text-xs text-muted-foreground">
              切换音乐库与发现使用的当前来源，或管理各平台账号。
            </p>
          </div>
          {(error || sourceError || switchError) && (
            <div className="flex flex-wrap items-center gap-3 text-sm text-destructive">
              <ErrorNotice error={switchError || error || sourceError} />
              {(error || sourceError) && (
                <ActionButton variant="ghost" size="sm" onClick={onChanged}>
                  重试
                </ActionButton>
              )}
            </div>
          )}
          {loading && !adapters.length ? (
            <TextSkeleton />
          ) : !personalAdapters.length ? (
            <p className="rounded-2xl border border-dashed border-border p-4 text-sm text-muted-foreground">
              暂无支持账号或作为当前来源的音乐适配器。
            </p>
          ) : (
            <div className="flex flex-col gap-3">
              {personalAdapters.map((item) => {
                const source = item.descriptor.source
                return (
                  <AdapterSourceCard
                    key={source}
                    adapter={item}
                    personal
                    isCurrent={currentSource === source}
                    highlighted={highlightSource === source}
                    switching={switchingSource !== null}
                    loggingOut={loggingOutSource === source}
                    logoutError={logoutErrors[source]}
                    onUseSource={() => void useSource(source)}
                    onLogout={() => void logoutSource(source)}
                    onLogin={() => setDialogSource(source)}
                    onSettings={() => navigate('settings', `adapters/${source}`)}
                  />
                )
              })}
            </div>
          )}
        </section>

        {connectionAdapters.length > 0 && (
          <section aria-label="其他连接" className="flex flex-col gap-4">
            <div className="flex flex-wrap items-baseline justify-between gap-2">
              <h2 className="text-lg font-semibold">其他连接</h2>
              <p className="text-xs text-muted-foreground">
                媒体库或音源连接适配器，不影响当前音乐来源。
              </p>
            </div>
            <div className="flex flex-col gap-3">
              {connectionAdapters.map((item) => {
                const source = item.descriptor.source
                return (
                  <AdapterSourceCard
                    key={source}
                    adapter={item}
                    personal={false}
                    isCurrent={false}
                    highlighted={highlightSource === source}
                    switching={switchingSource !== null}
                    loggingOut={loggingOutSource === source}
                    logoutError={logoutErrors[source]}
                    onUseSource={() => {}}
                    onLogout={() => void logoutSource(source)}
                    onLogin={() => setDialogSource(source)}
                    onSettings={() => navigate('settings', `adapters/${source}`)}
                  />
                )
              })}
            </div>
          </section>
        )}

        <ListeningHistorySection />
      </div>

      <Dialog
        open={!!dialogAdapter}
        onOpenChange={(open) => {
          if (!open) setDialogSource(null)
        }}
      >
        <DialogContent
          showCloseButton={false}
          className="max-h-[85dvh] overflow-y-auto rounded-3xl p-5 sm:max-w-lg sm:p-6"
        >
          {dialogAdapter && (
            <>
              <DialogHeader className="sr-only">
                <DialogTitle>{dialogAdapter.descriptor.displayName}</DialogTitle>
                <DialogDescription>登录或连接适配器账号。</DialogDescription>
              </DialogHeader>
              <AdapterLoginCard
                key={dialogAdapter.descriptor.source}
                adapter={dialogAdapter}
                onChanged={onChanged}
                embedded
                headerActions={
                  <DialogClose
                    render={
                      <ActionButton
                        variant="ghost"
                        size="icon-sm"
                        className="shrink-0 rounded-full"
                        aria-label="关闭"
                        title="关闭"
                      />
                    }
                  >
                    <X aria-hidden="true" />
                  </DialogClose>
                }
              />
            </>
          )}
        </DialogContent>
      </Dialog>
    </MusicPage>
  )
}
