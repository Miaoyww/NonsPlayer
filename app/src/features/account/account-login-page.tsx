import { reportCaughtError } from '@/lib/diagnostics'
import { ErrorNotice } from '@/components/error-notice'
import { hasPersonalPages } from '@/features/music/source-capabilities'
import { TextSkeleton } from '@/components/music/loading'
import { useCallback, useEffect, useRef, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { ChevronRight, LogOut, PowerOff, QrCode, RefreshCw } from 'lucide-react'
import { MusicPage, MusicPageHeader } from '@/components/music/music-page'
import { ActionButton } from '@/components/music/action-button'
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
import { AdapterSettingsPage } from '@/features/settings/adapters/adapter-settings-page'
import { useMusicNavigation } from '@/features/workspace/music-navigation'
import { errorText } from '@/lib/player'
import { AccountAvatar } from './account-avatar'
import { useAccountAdapters, type AccountAdapter } from './use-account-adapters'
const noLoginMethods: { id: string; label: string }[] = []
type LoginForm = Extract<ConnectionPresentation, { type: 'form' }>['data']
const isStaleContext = (cause: unknown): boolean =>
  Boolean(
    cause &&
    typeof cause === 'object' &&
    'code' in cause &&
    (cause as { code?: unknown }).code === 'staleContext'
  )

export function AdapterLoginCard({
  adapter,
  onChanged
}: {
  adapter: AccountAdapter
  onChanged: () => void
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
  const inFlightBegin = useRef<Promise<void> | null>(null)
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
  const cancel = useCallback(() => {
    const key = challenge.current
    challenge.current = undefined
    if (key)
      void musicClient.cancelLogin(source, key).catch((cause) => {
        reportCaughtError('app/src/features/account/account-login-page.tsx', cause)
      })
  }, [source])
  const generate = useCallback(async () => {
    const serial = ++generation.current
    const previous = inFlightBegin.current
    cancel()
    setBusy(true)
    setQr(undefined)
    setForm(undefined)
    setMessage(useConnectionApi ? '正在准备连接…' : '正在生成二维码…')
    const run = (async () => {
      if (previous) await previous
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

        if (serial === generation.current) setMessage(errorText(cause))
      } finally {
        if (serial === generation.current) setBusy(false)
      }
    })()
    inFlightBegin.current = run
    try {
      await run
    } finally {
      if (inFlightBegin.current === run) inFlightBegin.current = null
    }
  }, [source, method, methodLabel, personalPages, cancel, acceptForm, useConnectionApi])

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
            if (hasPersonalPages(adapter.descriptor))
              await sourcePreferences.use(source, intent.current!)
          } catch (cause) {
            reportCaughtError('app/src/features/account/account-login-page.tsx', cause)

            if (!disposed && serial === generation.current)
              setMessage(`登录成功，切换来源失败：${errorText(cause)}`)
          }
          if (disposed || serial !== generation.current) return
          challenge.current = undefined
          setQr(undefined)
          onChanged()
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
  }, [qr, adapter.enabled, source, onChanged, useConnectionApi])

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
          const nextIntent = hasPersonalPages(adapter.descriptor)
            ? await sourcePreferences.beginIntent()
            : undefined
          if (serial !== generation.current) return
          intent.current = nextIntent
          const restarted = await musicClient.connection(source, { operation: 'begin', method })
          if (serial !== generation.current) {
            if (restarted.type === 'challenge' || restarted.type === 'form') {
              void musicClient.cancelLogin(source, restarted.data.key).catch((cancelCause) => {
                reportCaughtError('app/src/features/account/account-login-page.tsx', cancelCause)
              })
            }
            return
          }
          if (restarted.type === 'form') {
            challenge.current = restarted.data.key
            acceptForm(restarted.data)
            setMessage('连接会话已过期，已重新准备连接，请重试。')
            return
          }
          if (restarted.type === 'challenge') {
            challenge.current = restarted.data.key
            setForm(undefined)
            setQr(restarted.data)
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
    generation.current++
    setQr(undefined)
    setForm(undefined)
    setBusy(false)
    setMessage('')
  }, [adapter.current?.reference.id])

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
      className="flex flex-1 flex-col rounded-2xl border border-border bg-card p-5 text-card-foreground shadow-sm"
    >
      <header className="flex items-center justify-between gap-4">
        <div className="min-w-0">
          <p className="text-sm text-muted-foreground">账号登录</p>
          <h2 className="mt-1 truncate text-lg font-semibold">{displayName}</h2>
        </div>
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
      </header>
      {body}
    </section>
  )
}

export default function AccountLoginPage() {
  const { page } = useMusicNavigation()
  const { adapters: allAdapters, loading, error, refresh } = useAccountAdapters()
  const adapters = allAdapters.filter((item) => item.descriptor.capabilities.includes('account'))
  const [source, setSource] = useState(page.view === 'accounts' ? page.query : '')
  const selected = adapters.find((item) => item.descriptor.source === source) ?? adapters[0]
  useEffect(() => {
    if (page.view === 'accounts' && page.query) setSource(page.query)
  }, [page.view, page.query])
  const onChanged = useCallback(() => {
    void refresh()
  }, [refresh])
  return (
    <MusicPage aria-label="音乐账号登录" className="account-login-page">
      <MusicPageHeader title="连接你的音乐">
        <p>选择音乐来源，登录或切换保存的账号。</p>
      </MusicPageHeader>
      {error && (
        <div className="mt-6 flex items-center gap-3 text-sm text-destructive">
          <ErrorNotice error={error} />
          <ActionButton variant="ghost" onClick={() => void refresh()}>
            重试
          </ActionButton>
        </div>
      )}
      {loading && !adapters.length ? (
        <TextSkeleton />
      ) : !adapters.length ? (
        <p className="py-6 text-sm text-muted-foreground">暂无支持账号登录的音乐适配器。</p>
      ) : (
        <>
          <div className="mt-6 flex w-full flex-1 flex-col gap-4">
            <nav aria-label="音乐账号来源" className="flex shrink-0 gap-2 overflow-x-auto pb-1">
              {adapters.map((item) => (
                <ActionButton
                  key={item.descriptor.source}
                  variant="ghost"
                  aria-pressed={selected?.descriptor.source === item.descriptor.source}
                  onClick={() => setSource(item.descriptor.source)}
                  className={`h-auto min-w-44 shrink-0 justify-start gap-2 whitespace-normal rounded-xl border bg-card p-3 text-left font-normal transition-colors ${selected?.descriptor.source === item.descriptor.source ? 'border-primary bg-primary/5 hover:bg-primary/5' : 'border-border hover:bg-accent'}`}
                >
                  <AccountAvatar
                    avatar={item.current?.avatar}
                    className="size-8"
                    showPlaceholder={false}
                  />
                  <span className="min-w-0 flex-1">
                    <span className="block truncate text-sm font-semibold">
                      {item.descriptor.displayName}
                    </span>
                    <span className="mt-1 block truncate text-xs text-muted-foreground">
                      {!item.enabled
                        ? '已停用'
                        : item.accountExpired
                          ? '登录已失效'
                          : item.current
                            ? item.current.displayName
                            : '未登录'}
                    </span>
                  </span>
                  <ChevronRight
                    className="size-4 shrink-0 text-muted-foreground"
                    aria-hidden="true"
                  />
                </ActionButton>
              ))}
            </nav>
            <div className="flex min-w-0 flex-1 flex-col">
              {selected && (
                <AdapterLoginCard
                  key={`${selected.descriptor.source}:${page.view}:${page.query}`}
                  adapter={selected}
                  onChanged={onChanged}
                />
              )}
            </div>
          </div>
        </>
      )}
    </MusicPage>
  )
}
